//! The `sites` service: the links one node's front serves (DECISIONS § zero-calls/sites).
//!
//! Every node runs it. The public host serves the `public` front, which nginx fronts, and every
//! other node serves its own `portal`, behind the portal login. A binding ties a front and an
//! address to a source and an access. channel's `site` kind is the only caller; its verbs are
//! plugin-facing, and the owner of each binding is the session whose token the call carries.

pub mod glob;
pub mod import;
pub mod mask;
pub mod mime;
mod mime_table;
pub mod registry;
pub mod resolve;
pub mod seal;
pub mod serve;
pub mod store;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_plugin_sdk::{Call, Level, Service, VerbError};
use base64::Engine;
use serde_json::{json, Value};

use mask::Mask;
use mime::MimeDb;
use registry::{Access, Binding, Registry, Source};
use store::{Place, Store};

pub const PUBLIC: &str = "public";
pub const PORTAL: &str = "portal";
/// The owner of the pages imported from the pages plugin.
pub const PAGES_OWNER: &str = "pages";
/// The folder of the public front's static files, as nginx reads it: `pages/` and `sites/`.
pub const PUBLIC_ROOT_ENV: &str = "AWM_SITES_PUBLIC_ROOT";

fn refuse(msg: impl Into<String>) -> VerbError {
    VerbError::value(msg)
}

fn now() -> f64 {
    crate::db::now()
}

/// A site's name, or a named address: letters, digits, `_` and `-`, and `.` in a name.
fn word(s: &str, dots: bool) -> bool {
    (1..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || (dots && c == '.'))
}

pub struct Sites {
    pub node: String,
    pub front: &'static str,
    /// The front's origin, for the links it hands out.
    pub base: String,
    /// The gateway's origin, for a service source named by a gateway path.
    pub gateway: String,
    /// Tony's portal identity.
    pub tony: String,
    pub registry: Registry,
    pub store: Store,
    pub mask: Mask,
    pub mime: MimeDb,
    /// Ticket -> (address, until): what lets a gated site's own pages load its other files.
    tickets: Mutex<HashMap<String, (String, f64)>>,
}

/// Who a call acts for.
struct Who {
    owner: String,
    node: String,
}

impl Sites {
    pub fn new(node: &str, public_root: Option<&Path>, dir: &Path, base: &str, gateway: &str) -> anyhow::Result<Sites> {
        let store = Store { pages: public_root.map(|r| r.join("pages")), sites: public_root.map(|r| r.join("sites")), private: dir.join("store") };
        let sites = Sites {
            node: node.into(),
            front: if public_root.is_some() { PUBLIC } else { PORTAL },
            base: base.trim_end_matches('/').into(),
            gateway: gateway.trim_end_matches('/').into(),
            tony: std::env::var("AWM_SITES_OWNER_SUB").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "tony".into()),
            registry: Registry::open(&dir.join("sites.db"))?,
            store,
            mask: Mask::load(std::env::var("AWM_SITES_MASK_FILE").ok().as_deref(), Path::new("/")),
            mime: MimeDb::system(),
            tickets: Mutex::default(),
        };
        sites.store.write_decoy()?;
        Ok(sites)
    }

    pub fn from_env(env: &awm_plugin_sdk::Env) -> anyhow::Result<Sites> {
        let root = std::env::var_os(PUBLIC_ROOT_ENV).filter(|r| !r.is_empty()).map(PathBuf::from);
        let base = awm_plugin_sdk::config::edge_url().unwrap_or_default();
        Sites::new(&env.node, root.as_deref(), &env.state_dir(), &base, &env.hub_url)
    }

    fn who(&self, call: &Call) -> Result<Who, VerbError> {
        if call.level() < Level::Cooperative {
            return Err(VerbError::permission("an untrusted session may not bind or read sites"));
        }
        let id = call.identity.as_ref();
        let node = id.map(|i| i.node.clone()).unwrap_or_else(|| call.caller_node().to_string());
        let mine = id
            .and_then(|i| i.scope.clone().or_else(|| i.name.clone()).or_else(|| i.session.clone()))
            .or_else(|| call.caller.scope.clone())
            .or_else(|| call.caller.name.clone())
            .or_else(|| call.caller_session().map(str::to_string))
            .filter(|o| !o.is_empty());
        let owner = match call.str_arg("owner").filter(|o| !o.is_empty()) {
            Some(o) if mine.as_deref() != Some(o) && !call.trusted() => return Err(VerbError::permission("only a trusted session acts on another owner's site")),
            Some(o) => o.to_string(),
            None => mine.ok_or_else(|| refuse("a site's owner is the calling session, and this call carries none"))?,
        };
        Ok(Who { owner, node })
    }

    fn named(&self, call: &Call, who: &Who) -> Result<Binding, VerbError> {
        let name: String = call.req("name")?;
        self.registry.get(&who.owner, &name).filter(|b| !b.revoked).ok_or_else(|| refuse(format!("{} has no open site named {name:?} on {}'s {} front", who.owner, self.node, self.front)))
    }

    /// The link a binding answers at.
    pub fn link(&self, b: &Binding) -> String {
        let fragment = match (store::sealed(b), b.access) {
            (true, Access::Link) => b.key.as_deref().map(|k| format!("#{k}")),
            (true, Access::Room) => b.room.as_deref().map(|r| format!("#{r}")),
            (false, Access::Room) => b.room.as_deref().map(|r| format!("?key={r}")),
            _ => None,
        }
        .unwrap_or_default();
        let path = match self.store.place(b) {
            _ if !self.store.on_nginx(b) => format!("/s/sites/{}/", b.address),
            Place::Sealed(_) => format!("/pages/{}", b.address),
            _ => format!("/sites/{}/", b.address),
        };
        format!("{}{path}{fragment}", self.base)
    }

    fn view(&self, b: &Binding) -> Value {
        let mut v = b.view(now());
        v["node"] = json!(self.node);
        v["link"] = json!(self.link(b));
        v["bytes"] = json!(self.store.bytes(b));
        v["static"] = json!(self.store.on_nginx(b));
        v
    }

    /// The access, address and target a bind or patch asks for, checked against the source.
    fn shape(&self, call: &Call, b: &mut Binding) -> Result<(), VerbError> {
        if let Some(a) = call.str_arg("access").filter(|a| !a.is_empty()) {
            b.access = Access::parse(a).ok_or_else(|| refuse(format!("access is one of {}, not {a:?}", Access::ALL.join(", "))))?;
        }
        if let Some(d) = call.str_arg("display").filter(|d| !d.is_empty()) {
            b.display = d.to_string();
        }
        if let Some(room) = call.str_arg("room").filter(|r| !r.is_empty()) {
            b.room = Some(room.to_string());
        }
        if let Some(v) = call.args.get("visitors").filter(|v| !v.is_null()) {
            b.visitors = serde_json::from_value(v.clone()).map_err(|_| refuse("`visitors` is a list of names"))?;
        }
        match crate::frame::number(&call.args, "expires_in_hours")? {
            Some(h) if h > 0 => b.expires = Some(now() + h as f64 * 3600.0),
            Some(_) => b.expires = None,
            None => {}
        }
        match call.str_arg("address") {
            Some("") | None if b.address.is_empty() => {
                b.address = self.fresh()?;
                b.hashed = true;
            }
            Some("hash") if !b.hashed => {
                b.address = self.fresh()?;
                b.hashed = true;
            }
            Some(a) if !a.is_empty() && a != "hash" && a != b.address => {
                if !word(a, false) {
                    return Err(refuse(format!("a named address takes letters, digits, _ and -, at most 64, not {a:?}")));
                }
                b.address = a.to_string();
                b.hashed = false;
            }
            _ => {}
        }
        match b.access {
            Access::Password if b.source != Source::Static => return Err(refuse("password access seals one self-contained page; give the site a static source")),
            Access::Link if b.source != Source::Static && !b.hashed => return Err(refuse("a link site's address is its secret, so it takes a hash address")),
            Access::Room if b.room.is_none() => return Err(refuse("room access names the room whose link key opens the site, with `room`")),
            Access::Visitor if b.visitors.is_empty() => return Err(refuse("visitor access names its `visitors`")),
            Access::Link if b.key.is_none() => b.key = Some(seal::new_key().map_err(VerbError::from_anyhow)?),
            _ => {}
        }
        Ok(())
    }

    /// A hash address no live binding on this front holds.
    fn fresh(&self) -> Result<String, VerbError> {
        for _ in 0..8 {
            let id = seal::new_id().map_err(VerbError::from_anyhow)?;
            if self.registry.at(self.front, &id).is_none() {
                return Ok(id);
            }
        }
        Err(VerbError::runtime("no free hash address"))
    }

    /// A file source's path or a service source's upstream, as the front will reach it.
    fn target(&self, source: Source, raw: &str) -> Result<String, VerbError> {
        match source {
            Source::File => {
                let path = Path::new(raw);
                let real = resolve::realpath(path).filter(|_| path.is_absolute()).ok_or_else(|| refuse(format!("a file site names an absolute path on {}, not {raw:?}", self.node)))?;
                if !real.exists() {
                    return Err(refuse(format!("{} has no {}", self.node, real.display())));
                }
                if self.mask.hides(real.to_string_lossy().trim_start_matches('/')) {
                    return Err(refuse(format!("{} looks like a secret, so no site serves it", real.display())));
                }
                Ok(real.display().to_string())
            }
            Source::Service => {
                let bad = || refuse(format!("a service site names a loopback port, a loopback http URL or a plugin page's /p/<plugin>/<page>/, not {raw:?}"));
                let url = match raw.strip_prefix("port:").unwrap_or(raw).parse::<u16>() {
                    Ok(p) => format!("http://127.0.0.1:{p}"),
                    Err(_) if raw.starts_with("/p/") && !raw.contains("..") => return Ok(format!("{}{}", self.gateway, raw.trim_end_matches('/'))),
                    Err(_) if ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"].iter().any(|p| raw.starts_with(p)) => raw.trim_end_matches('/').to_string(),
                    Err(_) => return Err(bad()),
                };
                let port = |u: &str| u.rsplit_once(':').and_then(|(_, p)| p.split('/').next()?.parse::<u16>().ok());
                if port(&url).is_none() || port(&url) == port(&self.gateway) {
                    return Err(refuse("a service site never fronts the gateway itself; name a plugin page by its /p/<plugin>/<page>/"));
                }
                Ok(url)
            }
            _ => Ok(String::new()),
        }
    }

    fn bind(&self, call: &Call) -> Result<Value, VerbError> {
        let who = self.who(call)?;
        let name: String = call.req("name")?;
        if !word(&name, true) {
            return Err(refuse(format!("a site's name takes letters, digits, . _ and -, at most 64, with no slash, not {name:?}")));
        }
        let front = call.str_arg("front").filter(|f| !f.is_empty()).unwrap_or(self.front);
        if front != self.front {
            return Err(refuse(format!("{} serves the {} front, not {front}", self.node, self.front)));
        }
        if self.front == PORTAL && who.node != self.node {
            return Err(VerbError::permission(format!("{}'s portal takes binds only from its own sessions, not from {}", self.node, who.node)));
        }
        let raw_source: String = call.req("source")?;
        let source = Source::parse(&raw_source).ok_or_else(|| refuse(format!("source is one of {}, not {raw_source:?}", Source::ALL.join(", "))))?;
        if self.front == PUBLIC && matches!(source, Source::File | Source::Service) && !call.trusted() {
            return Err(VerbError::permission(format!("only a trusted session puts a {} source on the public front", source.as_str())));
        }
        let target = self.target(source, call.str_arg("target").unwrap_or_default())?;
        let at = now();
        let mut b = Binding {
            owner: who.owner,
            name: name.clone(),
            display: name,
            front: self.front.into(),
            address: String::new(),
            hashed: true,
            source,
            target,
            access: Access::Link,
            key: None,
            room: None,
            visitors: vec![],
            expires: None,
            revoked: false,
            created: at,
            updated: at,
        };
        self.shape(call, &mut b)?;
        self.registry.insert(&b).map_err(|e| refuse(e.to_string()))?;
        if let Some(file) = call.str_arg("file").filter(|f| !f.is_empty()) {
            let put = std::fs::read(file).map_err(anyhow::Error::from).and_then(|bytes| self.store.put(&b, None, &bytes, call.str_arg("password"), &self.mask));
            if let Err(e) = put {
                let _ = self.store.remove(&b);
                let _ = self.registry.revoke(&b.owner, &b.name, now());
                return Err(refuse(e.to_string()));
            }
        }
        Ok(self.view(&b))
    }

    fn upload(&self, call: &Call) -> Result<Value, VerbError> {
        let who = self.who(call)?;
        let b = self.named(call, &who)?;
        let file: String = call.req("file")?;
        let bytes = std::fs::read(&file).map_err(|e| refuse(format!("cannot read the upload: {e}")))?;
        let rel = call.str_arg("path").filter(|p| !p.is_empty()).map(str::to_string).or_else(|| Path::new(&file).file_name().map(|n| n.to_string_lossy().into_owned()));
        self.store.put(&b, rel.as_deref(), &bytes, call.str_arg("password"), &self.mask).map_err(|e| refuse(e.to_string()))?;
        let mut b = b;
        b.updated = now();
        self.registry.update(&b).map_err(|e| refuse(e.to_string()))?;
        Ok(self.view(&b))
    }

    fn update(&self, call: &Call) -> Result<Value, VerbError> {
        let who = self.who(call)?;
        let old = self.named(call, &who)?;
        let mut new = old.clone();
        self.shape(call, &mut new)?;
        new.updated = now();
        let file = call.str_arg("file").filter(|f| !f.is_empty());
        let password = call.str_arg("password").filter(|p| !p.is_empty());
        if file.is_none() && password.is_some() && new.access == Access::Password {
            return Err(refuse(format!("a new password seals site {} again, so give its content with `file`", old.name)));
        }
        if let Some(clash) = self.registry.at(&new.front, &new.address).filter(|o| (&o.owner, &o.name) != (&new.owner, &new.name)) {
            return Err(refuse(format!("the address {:?} is taken on this front by {}'s {}", new.address, clash.owner, clash.name)));
        }
        match file {
            Some(file) => {
                let bytes = std::fs::read(file).map_err(|e| refuse(format!("cannot read the upload: {e}")))?;
                if self.store.place(&old) != self.store.place(&new) || store::sealed(&new) {
                    self.store.remove(&old).map_err(|e| refuse(e.to_string()))?;
                }
                self.store.put(&new, None, &bytes, password, &self.mask).map_err(|e| refuse(e.to_string()))?;
            }
            None => self.store.relocate(&old, &new, password, &self.mask).map_err(|e| refuse(e.to_string()))?,
        }
        self.registry.update(&new).map_err(|e| refuse(e.to_string()))?;
        Ok(self.view(&new))
    }

    fn unbind(&self, call: &Call) -> Result<Value, VerbError> {
        let who = self.who(call)?;
        let b = self.named(call, &who)?;
        self.close(&b).map_err(|e| VerbError::runtime(e.to_string()))?;
        Ok(json!({"closed": b.name, "owner": b.owner, "front": b.front, "node": self.node, "link": self.link(&b)}))
    }

    /// Take the files down first, so a closed site's link answers 404 at once.
    fn close(&self, b: &Binding) -> anyhow::Result<()> {
        self.store.remove(b)?;
        self.registry.revoke(&b.owner, &b.name, now())?;
        Ok(())
    }

    fn show(&self, call: &Call) -> Result<Value, VerbError> {
        let who = self.who(call)?;
        let name: String = call.req("name")?;
        let b = self.registry.get(&who.owner, &name).ok_or_else(|| refuse(format!("{} has no site named {name:?} on {}'s {} front", who.owner, self.node, self.front)))?;
        Ok(self.view(&b))
    }

    /// `list`'s answer: every open binding, and each plugin page the node's landing shows,
    /// as a binding its plugin owns, with the landing's tags and display name.
    pub fn rows(&self, cards: &Value) -> Value {
        let mut rows: Vec<Value> = self.registry.open_bindings().iter().map(|b| self.view(b)).collect();
        for c in cards["cards"].as_array().into_iter().flatten() {
            let href = c["href"].as_str().unwrap_or_default();
            rows.push(json!({
                "owner": c["plugin"], "name": c["page"], "display": c["display"], "front": self.front, "node": self.node,
                "address": href.trim_matches('/'), "hashed": false, "source": "service", "target": href,
                "access": "members", "state": "live", "link": format!("{}{href}", self.base), "tags": c["tags"], "plugin_page": true,
                "project": c["project"], "scope": c["scope"],
            }));
        }
        json!({"node": self.node, "front": self.front, "sites": rows})
    }

    async fn list(&self, call: &Call) -> Result<Value, VerbError> {
        self.who(call)?;
        let opts = awm_plugin_sdk::CallOpts { timeout: Duration::from_secs(10), ..Default::default() };
        let cards = call.hub().call_with("auth", "landing", json!({}), &opts).await.unwrap_or_else(|e| {
            tracing::debug!("sites: no landing cards: {e}");
            json!({})
        });
        Ok(awm_sight::Sight::of(call).trim(self.rows(&cards), "sites"))
    }

    /// Close every binding whose expiry has passed. nginx keeps serving an expired static site
    /// until this runs, so it runs every minute.
    pub fn sweep(&self) {
        let at = now();
        for b in self.registry.open_bindings().into_iter().filter(|b| !b.live(at)) {
            if let Err(e) = self.close(&b) {
                tracing::warn!("sites: could not close an expired site: {e}");
            }
        }
    }

    /// A new ticket for `address`, as a cookie value.
    fn ticket(&self, address: &str) -> String {
        let t = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 24]>());
        let mut tickets = self.tickets.lock().unwrap_or_else(|p| p.into_inner());
        let at = now();
        if tickets.len() > 4096 {
            tickets.retain(|_, (_, until)| *until > at);
        }
        tickets.insert(t.clone(), (address.to_string(), at + serve::TICKET_S as f64));
        t
    }

    fn ticket_opens(&self, ticket: &str, address: &str) -> bool {
        self.tickets.lock().unwrap_or_else(|p| p.into_inner()).get(ticket).is_some_and(|(a, until)| a == address && *until > now())
    }
}

const ABOUT: &str = "The links this node's front serves: its sites. channel's `site` kind calls these; sessions use `channel`.";

const NAME: &str = r#"{"name": "name", "type": "string", "required": true, "description": "The site, by its owner's name for it."}"#;
const OWNER: &str = r#"{"name": "owner", "type": "string", "description": "Another owner's site, for a trusted session."}"#;
const SHAPE: &str = r#"{"name": "display", "type": "string"}, {"name": "access", "type": "string"}, {"name": "address", "type": "string"}, {"name": "password", "type": "string"}, {"name": "room", "type": "string"}, {"name": "visitors", "type": "array"}, {"name": "expires_in_hours", "type": "number"}, {"name": "file", "type": "string"}"#;

/// The verbs, each with its description and params.
fn verbs() -> Vec<(&'static str, &'static str, String)> {
    vec![
        ("bind", "Bind a site on this front: `source` (static, folder, file, service), `access`, and a named `address` or a hash one.", format!(r#"[{NAME}, {{"name": "front", "type": "string"}}, {{"name": "source", "type": "string", "required": true}}, {{"name": "target", "type": "string"}}, {SHAPE}]"#)),
        ("upload", "Put one file into a site: a static page whole, or a folder's file at `path`.", format!(r#"[{NAME}, {OWNER}, {{"name": "file", "type": "string", "required": true}}, {{"name": "path", "type": "string"}}, {{"name": "password", "type": "string"}}]"#)),
        ("update", "Change a site's content, display name, access, expiry or address; its link stays unless its address or access moves it.", format!(r#"[{NAME}, {OWNER}, {SHAPE}]"#)),
        ("unbind", "Close a site: its files go at once and its link answers 404.", format!(r#"[{NAME}, {OWNER}]"#)),
        ("show", "One site: its link, access and state.", format!(r#"[{NAME}, {OWNER}]"#)),
        ("list", "Every open site on this front, and this node's plugin pages.", "[]".into()),
    ]
}

/// The `sites` tool on `svc`.
pub fn sites_service(svc: Service, sites: Arc<Sites>) -> Service {
    let mut svc = svc.api("description", json!(ABOUT));
    for (verb, about, params) in verbs() {
        let s = sites.clone();
        let params: Value = serde_json::from_str(&params).expect("the sites verbs' params are JSON");
        svc = svc
            .verb("sites", verb, about, params, move |call: Call| {
                let s = s.clone();
                async move {
                    match call.verb.as_str() {
                        "bind" => s.bind(&call),
                        "upload" => s.upload(&call),
                        "update" => s.update(&call),
                        "unbind" => s.unbind(&call),
                        "show" => s.show(&call),
                        "list" => s.list(&call).await,
                        other => Err(refuse(format!("sites has no verb {other}"))),
                    }
                }
            })
            .hidden();
    }
    svc
}

pub async fn run(svc: Service) -> anyhow::Result<()> {
    let sites = Arc::new(Sites::from_env(svc.context().env())?);
    let port = std::env::var("AWM_SITES_PORT").ok().and_then(|p| p.trim().parse().ok()).unwrap_or(0);
    let sweeper = sites.clone();
    sites_service(svc, sites.clone())
        .mount_on(port, serve::router(sites))
        .on_ready(async move {
            tokio::spawn(async move {
                loop {
                    sweeper.sweep();
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            });
        })
        .run()
        .await
}

#[cfg(test)]
mod tests;
