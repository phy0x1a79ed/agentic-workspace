//! The `login` and `pay` actions: a vault login or card goes from the secrets plugin's door into
//! a sealed tab, and the agent gets the tab once the secret is gone from it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use awm_cdp::page::Page;
use awm_cdp::seat::BookError;
use awm_plugin_sdk::hub::Hub;
use awm_plugin_sdk::Call;
use futures_util::future::BoxFuture;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::fill::{self, End, Login, Site};
use crate::pay::{self, Card, Order};
use crate::seats::Sealed;
use crate::{need, Host};

/// How long a sealed tab waits for its code.
const CODE_WAIT: Duration = Duration::from_secs(600);
const DOOR: Duration = Duration::from_secs(45);
const WAIT: &str = "Tony was asked for his passkey. Send this same call again once he approves.";

/// How long Tony has to confirm a code on his phone, which is as long as Latchkey keeps a request.
const CONFIRM: u64 = 55;

/// How long a shop may take to confirm before Tony is told his bank may want him, and after that.
const CONFIRMS: Duration = Duration::from_secs(20);
const BANK: Duration = Duration::from_secs(150);

/// One JSON line to a door, and its one-line answer.
async fn talk(path: &Path, line: Value, wait: Duration) -> Result<Value, String> {
    let said = async {
        let mut s = tokio::net::UnixStream::connect(path).await?;
        s.write_all(format!("{line}\n").as_bytes()).await?;
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).await?;
        Ok::<Value, std::io::Error>(serde_json::from_str(&out)?)
    };
    match tokio::time::timeout(wait, said).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(format!("{} does not answer: {e}", path.display())),
        Err(_) => Err(format!("{} did not answer in time", path.display())),
    }
}

/// The code of the login `name` from Tony's phone, by Latchkey. None when the phone gives none.
async fn phone_code(door: &Path, name: &str) -> Option<String> {
    let got = async {
        let asked = talk(door, json!({"do": "request", "site": name}), DOOR).await?;
        talk(door, json!({"do": "result", "request": asked["request"], "wait_s": CONFIRM}), Duration::from_secs(CONFIRM + 10)).await
    };
    match got.await {
        Ok(v) => v["code"].as_str().map(str::to_string),
        Err(e) => {
            tracing::warn!("no code from the phone: {e}");
            None
        }
    }
}

/// The secrets plugin's door, for one session and one item.
#[derive(Clone)]
struct Door {
    path: PathBuf,
    asker: Value,
    item: String,
    purchase: Value,
}

impl Door {
    async fn ask(&self, op: &str, host: &str) -> Result<Value, String> {
        let mut line = json!({"op": op, "asker": self.asker, "item": self.item, "host": host});
        if !self.purchase.is_null() {
            line["purchase"] = self.purchase.clone();
        }
        let v = talk(&self.path, line, DOOR).await?;
        v["refused"].as_str().map_or(Ok(v.clone()), |e| Err(e.to_string()))
    }
}

impl Site for Door {
    fn check<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.ask("site", host).await.map(|_| ()) })
    }
}

/// A sign-in in its sealed tab.
struct Run {
    tab: Sealed,
    door: Door,
    host: String,
    login: Login,
}

/// The sign-ins that wait for a code, by channel.
#[derive(Default)]
pub struct Logins {
    waiting: Mutex<HashMap<String, Run>>,
    /// Every sealed tab in use, a running one included.
    live: std::sync::Mutex<Vec<i64>>,
}

impl Logins {
    fn live(&self) -> std::sync::MutexGuard<'_, Vec<i64>> {
        self.live.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn seat(e: impl Into<String>) -> BookError {
    BookError::Seat(e.into())
}

/// The card as the vault holds it, or what is wrong with it.
fn card(v: &Value) -> Result<Card, BookError> {
    let field = |k: &str| v[k].as_str().unwrap_or_default().trim().to_string();
    let digits = |k: &str| field(k).chars().filter(char::is_ascii_digit).collect::<String>();
    let (month, year) = (digits("exp_month").parse().unwrap_or(0), digits("exp_year").parse::<u32>().unwrap_or(0));
    let number = digits("number");
    if number.len() < 12 || !(1..=12).contains(&month) || year == 0 {
        return Err(seat("that card has no full number or expiry date in the vault: tell Tony"));
    }
    Ok(Card { holder: field("holder"), number, month, year: if year < 100 { 2000 + year } else { year }, code: digits("code") })
}

impl Host {
    /// The door for one call's item, and the host of the page it is for.
    async fn door(&self, call: &Call, name: &str, s: &str, tab: Option<&str>, item: String, purchase: Value) -> Result<(Door, String), BookError> {
        let path = self.settings.secrets_door.clone().ok_or_else(|| seat("this works on alcor's browsers, where the vault is"))?;
        let url = self.book.tab_url(name, s, tab).await?;
        let host = url.strip_prefix("https://").and_then(|r| r.split(['/', '?', '#']).next()).and_then(|h| h.rsplit('@').next()).map(|h| h.split(':').next().unwrap_or(h).to_lowercase());
        let host = host.ok_or_else(|| seat("open the site's page first: a login or a card goes only into an https page"))?;
        let asker = json!({"session": call.caller_session(), "node": call.caller_node(), "name": call.identity.as_ref().and_then(|i| i.name.clone())});
        Ok((Door { path, asker, item, purchase }, host))
    }

    /// Open the seat's page again in a sealed tab.
    async fn sealed(&self, name: &str, s: &str, tab: Option<&str>) -> Result<Sealed, BookError> {
        let browser = self.book.browser_of(name, s).await?;
        let live = self.logins.live().clone();
        self.book.sweep_sealed(&browser, &live).await?;
        let (tab, url) = self.book.seal(name, s, tab).await?;
        self.logins.live().push(tab.page.tab);
        let opened = async {
            fill::prepare(&tab.page).await?;
            pay::prepare(&tab.page).await?;
            tab.page.send("Page.navigate", json!({"url": url})).await?;
            Ok::<(), BookError>(())
        };
        if let Err(e) = opened.await {
            self.close_sealed(&tab).await;
            return Err(e);
        }
        Ok(tab)
    }

    /// Give a sealed tab with no secret left in it to its seat.
    async fn hand_over(&self, tab: &Sealed) -> Result<String, BookError> {
        tab.page.send("Page.resetNavigationHistory", json!({})).await?;
        let id = self.book.unseal(tab).await?;
        self.logins.live().retain(|t| *t != tab.page.tab);
        Ok(id)
    }

    async fn close_sealed(&self, tab: &Sealed) {
        self.book.discard(tab).await;
        self.logins.live().retain(|t| *t != tab.page.tab);
    }

    /// Place the order on the seat's page once Tony approved its words with his passkey.
    pub async fn pay(self: &Arc<Self>, call: &Call, name: &str, s: &str, tab: Option<&str>) -> Result<Value, BookError> {
        let opt = |k: &str| call.str_arg(k).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        let purchase = call.args.get("purchase").cloned().unwrap_or(Value::Null);
        let word = |k: &str| purchase[k].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        let (Some(amount), Some(currency), Some(_)) = (word("amount"), word("currency"), word("items")) else {
            return Err(BookError::Usage("purchase is {amount, currency, items, address?, renews?}, each a string, such as amount 45.20 and currency CAD".into()));
        };
        let (door, host) = self.door(call, name, s, tab, opt("item").unwrap_or_default(), purchase).await?;
        if let Some(why) = pay::asks_for(&self.book.page(name, s, tab).await?, &host, &amount, &currency).await? {
            return Err(seat(format!("{why}. Go to the payment page and give its exact total. Tony was not asked")));
        }
        let got = door.ask("take", &host).await.map_err(seat)?;
        if let Some(request) = got.get("wait") {
            return Ok(json!({"wait": request, "url": got["url"], "next": WAIT}));
        }
        let card = if door.item.is_empty() { None } else { Some(card(&got["secret"])?) };
        let order = Order { host, amount, currency, card, postcode: opt("postcode"), button: opt("button") };
        let tab = self.sealed(name, s, tab).await?;
        // Its own task, so a caller that gives up cannot cut an order in half.
        let (me, hub) = (self.clone(), call.hub().clone());
        tokio::spawn(async move { me.order(tab, order, hub).await }).await.map_err(|e| BookError::Other(e.into()))?
    }

    async fn order(&self, tab: Sealed, order: Order, hub: Hub) -> Result<Value, BookError> {
        let pressed = match pay::place(&tab.page, &order).await {
            Ok(Ok(p)) => p,
            other => {
                self.close_sealed(&tab).await;
                let why = match other {
                    Ok(Err(pay::End::Stuck(why))) => why,
                    Err(BookError::Cdp(e)) => e.to_string(),
                    _ => "the browser failed".into(),
                };
                let why = order.card.as_ref().map_or(why.clone(), |c| pay::redact(&why, c));
                return Err(seat(format!("nothing was ordered: {why}. Your tab is as you left it. Another try needs Tony's approval again")));
            }
        };
        let mut end = pay::outcome(&tab.page, &pressed, CONFIRMS).await;
        if end.is_none() {
            let shown = self.book.show(&tab).await.is_ok();
            let place = if shown { format!(" or in the agent browser: {}", self.settings.viewer) } else { String::new() };
            let text = format!("{} has not confirmed the order for {} {} yet. Your bank may want you to approve it, on your phone{place}. It waits two minutes.", order.host, order.amount, order.currency);
            if let Err(e) = self.tell(&hub, &text).await {
                tracing::warn!("Tony was not told that his bank may ask: {e}");
            }
            end = pay::outcome(&tab.page, &pressed, BANK).await;
        }
        let page = fill::text(&tab.page).await.unwrap_or_default();
        let clean = |t: &str| order.card.as_ref().map_or(t.to_string(), |c| pay::redact(t, c));
        let page = clean(&page);
        match end {
            Some(pay::End::Placed) => {
                let dirty = match &order.card {
                    Some(c) => pay::traces(&tab.page, c).await.unwrap_or(true),
                    None => false,
                };
                let handed = if dirty { None } else { self.hand_over(&tab).await.ok() };
                if handed.is_none() {
                    self.close_sealed(&tab).await;
                }
                Ok(json!({"placed": true, "page": page, "tab": handed, "next": "The order is placed: do not send it again. Tell Tony, with the order number."}))
            }
            Some(pay::End::Refused(why)) | Some(pay::End::Stuck(why)) => {
                self.close_sealed(&tab).await;
                Err(seat(format!("the shop answered the order with: {}. Check the shop's order list before another try, which needs Tony's approval again", clean(&why))))
            }
            None => {
                self.close_sealed(&tab).await;
                Ok(json!({"placed": "unknown", "page": page, "next": "The shop never confirmed, and the order may still have gone through. Do not send it again. Check the shop's order list and Tony's mail, then tell him what you found."}))
            }
        }
    }

    pub async fn login(self: &Arc<Self>, call: &Call, name: &str, s: &str, tab: Option<&str>) -> Result<Value, BookError> {
        let item = need(call, "item")?;
        let code = call.str_arg("code").map(str::trim).filter(|c| !c.is_empty()).map(str::to_string);
        let run = match &code {
            Some(_) => {
                let mut waiting = self.logins.waiting.lock().await;
                match waiting.remove(name) {
                    Some(r) if r.tab.session == s && r.door.item == item => r,
                    other => {
                        waiting.extend(other.map(|r| (name.to_string(), r)));
                        return Err(seat("no sign-in with that login waits for a code here: call login without `code`"));
                    }
                }
            }
            None => {
                self.drop_login(name, s).await;
                let (door, host) = self.door(call, name, s, tab, item, Value::Null).await?;
                let got = door.ask("take", &host).await.map_err(seat)?;
                if let Some(request) = got.get("wait") {
                    return Ok(json!({"wait": request, "url": got["url"], "next": WAIT}));
                }
                let field = |k: &str| got["secret"][k].as_str().unwrap_or_default().to_string();
                let login = Login { username: field("username"), password: field("password") };
                if login.password.is_empty() {
                    return Err(seat("the vault gave no password for that item"));
                }
                Run { tab: self.sealed(name, s, tab).await?, door, host, login }
            }
        };
        // Its own task, so a caller that gives up cannot leave a filled tab behind.
        let me = self.clone();
        tokio::spawn(async move { me.run(run, code).await }).await.map_err(|e| BookError::Other(e.into()))?
    }

    async fn run(self: Arc<Self>, run: Run, code: Option<String>) -> Result<Value, BookError> {
        let page = &run.tab.page;
        let signed = async {
            let end = fill::sign_in(page, &run.door, &run.login, code.as_deref()).await?;
            // One try: a code the site refuses ends the sign-in, so it never asks the phone again.
            if let (End::Code, None, Some(door)) = (&end, &code, &self.settings.codes_door) {
                if let Some(c) = phone_code(door, &run.door.item).await {
                    return fill::sign_in(page, &run.door, &run.login, Some(&c)).await;
                }
            }
            Ok(end)
        };
        let end = match signed.await {
            Ok(e) => e,
            Err(e) => {
                self.end(run).await;
                return Err(e);
            }
        };
        let said = |why: String| why.replace(&run.login.password, "…");
        match end {
            End::In => {
                let handed = async {
                    if fill::traces(page, &run.login.password).await? {
                        return Err(seat("the page still holds the password, so its tab was closed. The sign-in may have worked: open the site again and look"));
                    }
                    self.hand_over(&run.tab).await
                };
                match handed.await {
                    Ok(tab) => Ok(json!({"signed_in": true, "tab": tab, "next": "This tab replaces the one you named. Take a snapshot to check that the site let you in."})),
                    Err(e) => {
                        self.end(run).await;
                        Err(e)
                    }
                }
            }
            End::Code => {
                let text = said(fill::text(page).await.unwrap_or_default());
                let (name, id) = (run.tab.name.clone(), run.tab.page.tab);
                let old = self.logins.waiting.lock().await.insert(name.clone(), run);
                if let Some(old) = old {
                    self.end(old).await;
                }
                let me = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(CODE_WAIT).await;
                    let late = {
                        let mut w = me.logins.waiting.lock().await;
                        if w.get(&name).is_some_and(|r| r.tab.page.tab == id) { w.remove(&name) } else { None }
                    };
                    if let Some(r) = late {
                        me.end(r).await;
                    }
                });
                Ok(json!({"needs": "code", "page": text, "next": "Tony's phone gave no code. If the site sent one by email, read it there and send this same call with `code`. Otherwise use signin to ask Tony. The sign-in waits 10 minutes."}))
            }
            End::Refused(why) => {
                let told = run.door.ask("refused", &run.host).await;
                let why = said(why);
                self.end(run).await;
                let asked = if told.is_ok() { "Tony was asked to check it in the vault" } else { "Tony could not be told: tell him" };
                Err(seat(format!("the site refused this login: {why}. {asked}. Do not try it again until he has.")))
            }
            End::Stuck(why) => {
                let why = said(why);
                self.end(run).await;
                Err(seat(format!("the sign-in stopped: {why}. Your tab is as you left it. Use signin to ask Tony.")))
            }
        }
    }

    async fn end(&self, run: Run) {
        self.close_sealed(&run.tab).await;
    }

    /// End the sign-in that waits on this channel, as when the channel closes or starts another.
    pub async fn drop_login(&self, name: &str, s: &str) {
        let run = {
            let mut w = self.logins.waiting.lock().await;
            if w.get(name).is_some_and(|r| r.tab.session == s) { w.remove(name) } else { None }
        };
        if let Some(r) = run {
            self.end(r).await;
        }
    }
}
