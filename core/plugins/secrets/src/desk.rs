//! Who may use which item, and when Tony's passkey is due. An agent asks through the browser.
//! When a use needs a tap, the desk files it and answers `wait`. The agent sends the same call
//! again once Tony approves, and the desk spends that approval once.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use awm_trust::grant::{payload_digest, verify_grant, Expect};
use awm_trust::mesh::now;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::vault::{Item, Kind, Level, Secret, Vault};

/// The gate a passkey approval names.
pub const GATE: &str = "secret_use";
const MINUTES: i64 = 15;

/// The verbs of awm the desk calls.
pub trait Outside: Send + Sync {
    fn call<'a>(&'a self, node: Option<&'a str>, tool: &'a str, verb: &'a str, args: Value) -> BoxFuture<'a, Result<Value, String>>;
}

/// The session behind a use, as the browser read it from the call's token.
#[derive(Debug, Clone, Deserialize)]
pub struct Asker {
    pub session: String,
    pub node: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// What a purchase charges. Tony approves these words, so a change in any of them needs a new tap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Purchase {
    pub amount: String,
    pub currency: String,
    pub items: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The renewal date and price of a subscription or a trial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renews: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Use {
    pub asker: Asker,
    /// Empty for a purchase on the card a shop already holds.
    #[serde(default)]
    pub item: String,
    /// The host of the page that takes the secret.
    pub host: String,
    #[serde(default)]
    pub purchase: Option<Purchase>,
}

pub enum Answer {
    Secret(Secret),
    /// Tony's tap is due: the request and its page.
    Wait { request: String, url: Option<String> },
    Refused(String),
}

/// What outlives a restart. It holds no secret.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Book {
    /// The open approval of each distinct use, by [`use_key`].
    open: BTreeMap<String, String>,
    /// Each item whose secret a site refused, with the revision that failed.
    refused: BTreeMap<String, String>,
}

pub struct Desk {
    places: Vec<Arc<dyn Vault>>,
    outside: Arc<dyn Outside>,
    grant_key: [u8; 32],
    seat: String,
    seat_node: String,
    dir: PathBuf,
    book: Mutex<Book>,
    /// Held through a whole tap, so two equal calls cannot both spend one approval or file two.
    /// The book stays free meanwhile, for a use that needs no tap.
    taps: Mutex<()>,
}

/// Whether a page on `host` is the item's site: a saved host itself, or a host under it. A saved
/// `www.` counts as the site.
pub fn on_site(host: &str, saved: &[String]) -> bool {
    saved.iter().map(|s| s.strip_prefix("www.").unwrap_or(s)).any(|s| host == s || host.strip_suffix(s).is_some_and(|h| h.ends_with('.')))
}

fn payload(item: &Item, u: &Use) -> Value {
    let mut p = json!({"gate": GATE, "item": item.name, "item_id": item.id, "kind": item.kind, "site": u.host});
    if let Some(b) = &u.purchase {
        p["purchase"] = json!(b);
    }
    p
}

fn reason(item: &Item, u: &Use) -> String {
    let who = u.asker.name.as_deref().unwrap_or("A session");
    match &u.purchase {
        None => format!("{who} wants to sign in to {} with the login \"{}\".", u.host, item.name),
        Some(b) => {
            let more = |k: &str, v: &Option<String>| v.as_ref().map(|v| format!(" {k}: {v}.")).unwrap_or_default();
            format!("{who} wants to buy at {} for {} {} with the card \"{}\": {}.{}{}", u.host, b.amount, b.currency, item.name, b.items, more("Ship to", &b.address), more("Renews", &b.renews))
        }
    }
}

fn use_key(u: &Use, payload: &Value) -> String {
    format!("{}/{} {}", u.asker.node, u.asker.session, payload_digest(payload))
}

impl Desk {
    pub fn new(places: Vec<Arc<dyn Vault>>, outside: Arc<dyn Outside>, grant_key: [u8; 32], seat: String, seat_node: String, dir: &Path) -> anyhow::Result<Desk> {
        let book = match std::fs::read(dir.join("book.json")) {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Book::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Desk { places, outside, grant_key, seat, seat_node, dir: dir.into(), book: Mutex::new(book), taps: Mutex::default() })
    }

    /// Every item of every place that answers, and the reason of each that does not.
    async fn items(&self) -> (Vec<(usize, Item)>, Vec<String>) {
        let (mut items, mut errors) = (vec![], vec![]);
        for (i, got) in futures_util::future::join_all(self.places.iter().map(|p| p.items())).await.into_iter().enumerate() {
            match got {
                Ok(rows) => items.extend(rows.into_iter().map(|r| (i, r))),
                Err(e) => errors.push(e),
            }
        }
        (items, errors)
    }

    pub async fn list(&self, site: Option<&str>) -> Result<Value, String> {
        let (items, errors) = self.items().await;
        if items.is_empty() && !errors.is_empty() {
            return Err(errors.join("; "));
        }
        let book = self.book.lock().await;
        let rows: Vec<Value> = items
            .iter()
            .filter(|(_, i)| site.is_none_or(|s| on_site(s, &i.hosts)))
            .map(|(_, i)| {
                let mut row = json!({"name": i.name, "kind": i.kind, "sites": i.hosts, "level": i.level});
                if book.refused.get(&i.id) == Some(&i.revision) {
                    row["refused"] = json!("The site refused this login. Tony must update it in the vault.");
                }
                row
            })
            .collect();
        Ok(if errors.is_empty() { json!({"items": rows}) } else { json!({"items": rows, "errors": errors}) })
    }

    /// Whether the seat engine records this session in the secretary's seat. The session's own
    /// name decides nothing, because a session can rename itself. A subagent shares its session's id.
    async fn is_secretary(&self, a: &Asker) -> bool {
        if a.node != self.seat_node {
            return false;
        }
        match self.outside.call(Some(&self.seat_node), "channel", "holds_seat", json!({"seat": self.seat, "session": a.session})).await {
            Ok(out) => out["holds"] == json!(true),
            Err(e) => {
                tracing::warn!("the secretary's seat went unchecked, so a tap is due: {e}");
                false
            }
        }
    }

    /// The one item of this name, with its place.
    async fn named(&self, name: &str) -> Result<(usize, Item), String> {
        let (items, errors) = self.items().await;
        let mut hits = items.into_iter().filter(|(_, i)| i.name.eq_ignore_ascii_case(name));
        match (hits.next(), hits.next()) {
            (Some(hit), None) => Ok(hit),
            (None, _) if !errors.is_empty() => Err(format!("the vault did not answer: {}", errors.join("; "))),
            (None, _) => Err(format!("no item named {name:?}: secrets list names them")),
            _ => Err(format!("several items are named {name:?}: Tony must rename one in the vault")),
        }
    }

    pub async fn take(&self, u: &Use) -> Answer {
        self.try_take(u).await.unwrap_or_else(Answer::Refused)
    }

    async fn try_take(&self, u: &Use) -> Result<Answer, String> {
        if u.item.is_empty() && u.purchase.is_some() {
            let item = Item { id: String::new(), revision: String::new(), name: format!("saved at {}", u.host), kind: Kind::Card, level: Level::Ask, hosts: vec![] };
            if let Some(wait) = self.tap(&item, u).await? {
                return Ok(wait);
            }
            self.log(u, &item, "used");
            return Ok(Answer::Secret(Secret(json!({}))));
        }
        let (place, item) = self.named(&u.item).await?;
        match (item.kind, &u.purchase) {
            (Kind::Login, None) if !on_site(&u.host, &item.hosts) => {
                return Err(format!("{:?} belongs to {}, and the page is on {}", item.name, item.hosts.join(", "), u.host));
            }
            (Kind::Login, Some(_)) => return Err(format!("{:?} is a login, not a card", item.name)),
            (Kind::Card, None) => return Err("a card is used only for a purchase, with its amount, currency and items".into()),
            _ => {}
        }
        if self.book.lock().await.refused.get(&item.id) == Some(&item.revision) {
            return Err(format!("the site refused {:?} before, and Tony has not updated it since. He was asked. Do not try again until he has", item.name));
        }
        if item.level == Level::Ask || !self.is_secretary(&u.asker).await {
            if let Some(wait) = self.tap(&item, u).await? {
                return Ok(wait);
            }
        }
        let secret = self.places[place].secret(&item.id).await.map_err(|e| format!("the vault did not hand over {:?}: {e}", item.name))?;
        self.log(u, &item, "used");
        Ok(Answer::Secret(secret))
    }

    /// None once Tony approved this exact use and nobody spent the approval. Else what to answer.
    async fn tap(&self, item: &Item, u: &Use) -> Result<Option<Answer>, String> {
        let payload = payload(item, u);
        let key = use_key(u, &payload);
        let _one = self.taps.lock().await;
        let open = self.book.lock().await.open.get(&key).cloned();
        if let Some(id) = open {
            let r = self.outside.call(None, "operations", "approval_get", json!({"request_id": id})).await?;
            match r["status"].as_str() {
                Some("pending") => return Ok(Some(Answer::Wait { request: id, url: None })),
                Some("approved") => {
                    self.settle(&key, None).await?;
                    let expect = Expect { kind: Some("window"), node: None, subject: None, payload: Some(&payload) };
                    match verify_grant(&r["grant"], &self.grant_key, &expect, now()) {
                        Ok(g) if g["request_id"] == json!(id) => return Ok(None),
                        Ok(_) => return Err("the approval belongs to another request".into()),
                        Err(e) => tracing::info!("the approval {id} does not count, so a new one is due: {e}"),
                    }
                }
                Some("denied") => {
                    self.settle(&key, None).await?;
                    self.log(u, item, "denied");
                    return Err("Tony said no. Do not ask for it again unless he tells you to".into());
                }
                _ => {}
            }
        }
        let filed = self.outside.call(None, "operations", "approval_request", json!({
            "type": "window", "reason": reason(item, u), "minutes": MINUTES, "payload": payload,
            "session_id": u.asker.session, "session_node": u.asker.node,
        })).await?;
        let id = filed["request_id"].as_str().ok_or_else(|| format!("the approval was not filed: {}", filed["error"].as_str().unwrap_or("no reason given")))?.to_string();
        self.settle(&key, Some(&id)).await?;
        self.log(u, item, "asked");
        Ok(Some(Answer::Wait { request: id, url: filed["modal_url"].as_str().map(str::to_string) }))
    }

    /// Whether a page on this host may take the item: a sign-in can move to another of its hosts.
    pub async fn site(&self, u: &Use) -> Result<(), String> {
        let (_, i) = self.named(&u.item).await?;
        if on_site(&u.host, &i.hosts) {
            return Ok(());
        }
        Err(format!("{:?} belongs to {}, and the sign-in moved to {}. Tony can add that address to the login in the vault", i.name, i.hosts.join(", "), u.host))
    }

    /// A site refused the item's secret: hold the item until Tony changes it, and tell him once.
    pub async fn refused(&self, u: &Use) -> Result<(), String> {
        let (_, item) = self.named(&u.item).await?;
        {
            let mut book = self.book.lock().await;
            if book.refused.insert(item.id.clone(), item.revision.clone()).as_ref() == Some(&item.revision) {
                return Ok(());
            }
            self.save(&book)?;
        }
        self.log(u, &item, "refused by the site");
        let reason = format!("{} refused the login \"{}\". Check its password in the Bitwarden app. Agents leave it alone until you change it.", u.host, item.name);
        self.outside.call(None, "operations", "approval_request", json!({"type": "ask", "reason": reason, "session_id": u.asker.session, "session_node": u.asker.node})).await.map(|_| ())
    }

    /// Record the open approval of a use, or that it has none.
    async fn settle(&self, key: &str, open: Option<&str>) -> Result<(), String> {
        let mut book = self.book.lock().await;
        match open {
            Some(id) => book.open.insert(key.into(), id.into()),
            None => book.open.remove(key),
        };
        self.save(&book)
    }

    fn save(&self, book: &Book) -> Result<(), String> {
        let (path, new) = (self.dir.join("book.json"), self.dir.join("book.json.new"));
        let text = serde_json::to_vec(book).map_err(|e| e.to_string())?;
        std::fs::write(&new, text).and_then(|_| std::fs::rename(&new, &path)).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// One line per use in `uses.jsonl`: who, which item and where, never the secret.
    fn log(&self, u: &Use, item: &Item, what: &str) {
        let line = json!({"at": now(), "what": what, "item": item.name, "host": u.host, "session": u.asker.session, "node": u.asker.node, "name": u.asker.name, "purchase": u.purchase});
        let wrote = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(self.dir.join("uses.jsonl")).and_then(|mut f| writeln!(f, "{line}"));
        if let Err(e) = wrote {
            tracing::error!("the use of {:?} went unlogged: {e}", item.name);
        }
    }
}
