//! The browser backend (DECISIONS § tool-review/channels, § Browsers): every real browser
//! Tony's agents use, in one shape. A browser is one Chrome, a session's share of it is a tab
//! group, and the awm extension drives it. alcor runs a shared Chrome with Tony's profile and the
//! service window, and a fresh container per seat that asks; a desktop runs Tony's own Chrome.
//!
//! Agents reach it only as channel's `browser` kind: its verbs are plugin-facing. The host
//! enforces who may act as Tony, from the identity in the caller's token.

mod chrome;
mod cue;
mod fill;
mod link;
mod login;
mod pay;
mod seats;
mod settings;
mod words;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use awm_cdp::page;
use awm_cdp::seat::{answer, live_sessions, node_service, BookError};
use awm_plugin_sdk::{Call, Level, Service, VerbError};
use serde_json::{json, Value};

use crate::chrome::Chrome;
use crate::link::{Event, Links};
use crate::seats::{OpenAsk, SeatBook, Who};
use crate::settings::Settings as Colors;

const TOOL: &str = "browser";
const DESCRIPTION: &str = "The browser backend: each session drives a tab group of one Chrome through the awm extension. Agents reach it as channel's browser kind.";

/// `<AWM_DIR>/browser.json`, as alcor's cloud role writes it. A desktop has none.
#[derive(Debug, Clone, Default)]
struct Settings {
    viewer: String,
    service_sites: Vec<(String, String)>,
    seat_image: String,
    tony_profile: Option<PathBuf>,
    /// The secrets plugin's socket, on alcor alone.
    secrets_door: Option<PathBuf>,
    /// Latchkey's socket for codes, on alcor alone.
    codes_door: Option<PathBuf>,
    /// alcor's shared Chrome. None on a desktop.
    chrome: Option<chrome::Run>,
}

impl Settings {
    fn load(dir: &Path) -> anyhow::Result<Self> {
        let cfg: Value = match std::fs::read(dir.join("browser.json")) {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
            Err(e) => return Err(e.into()),
        };
        let s = |k: &str, d: &str| cfg.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
        let path = |k: &str| cfg.get(k).and_then(Value::as_str).filter(|p| !p.is_empty()).map(PathBuf::from);
        let sites = cfg.get("service_sites").and_then(Value::as_object).map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|u| (k.clone(), u.to_string()))).collect()).unwrap_or_default();
        Ok(Settings {
            viewer: s("viewer", ""),
            service_sites: sites,
            seat_image: s("seat_image", "awm-browser-seat:latest"),
            tony_profile: path("tony_profile"),
            secrets_door: path("secrets_door"),
            codes_door: path("codes_door"),
            chrome: cfg.get("chrome").and_then(chrome::Run::from_json),
        })
    }
}

/// The calling session, from its token. Only a call that carries one reaches a browser, so a
/// plugin cannot act for a session it does not serve. Any trusted session, on any node, acts as
/// Tony (DECISIONS § Access).
fn who(call: &Call) -> Result<Who, BookError> {
    let Some(id) = &call.identity else {
        return Err(BookError::Usage("a browser call carries the calling session's identity: reach it through channel".into()));
    };
    let session = call.caller_session().ok_or_else(|| BookError::Seat("a browser channel belongs to a session: this call has none".into()))?;
    let node = call.caller_node();
    let level = call.level();
    Ok(Who { key: format!("{node}/{session}"), label: format!("{}@{node}", id.name.as_deref().unwrap_or(session)), level, tony: level == Level::Trusted })
}

fn p(name: &str, ty: &str, required: bool, desc: &str) -> Value {
    json!({"name": name, "type": ty, "required": required, "description": desc})
}

fn usage(r: Result<String, VerbError>) -> Result<String, BookError> {
    r.map_err(|e| BookError::Usage(e.message))
}

fn need(call: &Call, name: &str) -> Result<String, BookError> {
    usage(call.req::<String>(name)).and_then(|v| if v.trim().is_empty() { Err(BookError::Usage(format!("{name} must not be empty"))) } else { Ok(v) })
}

fn yes(call: &Call, name: &str) -> bool {
    matches!(call.args.get(name), Some(v) if v == &json!(true) || v == &json!("true") || v == &json!(1))
}

fn element(call: &Call) -> Result<u64, BookError> {
    call.args.get("ref").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim_matches(['[', ']']).parse().ok()))).ok_or_else(|| BookError::Usage("ref is an element's [n] from the latest snapshot".into()))
}

/// The size of one piece of a download, raw bytes.
const PIECE: u64 = 4 << 20;

/// The file name a download saves as: the caller's, else the server's, else the URL's last segment.
fn download_name(asked: Option<&str>, disposition: &str, url: &str) -> String {
    let served = disposition.split(';').map(str::trim).find_map(|p| p.strip_prefix("filename=")).map(|f| f.trim_matches('"').to_string());
    let from_url = || url.split(['?', '#']).next().and_then(|u| u.rsplit('/').find(|s| !s.is_empty())).map(|s| urlencoding::decode(s).map_or(s.to_string(), |d| d.into_owned()));
    asked.map(str::to_string).or(served).or_else(from_url).unwrap_or_else(|| "download".into())
}

/// One browser host's state, shared by every verb.
struct Host {
    book: SeatBook,
    settings: Settings,
    chrome: Option<Arc<Chrome>>,
    logins: login::Logins,
}

type H = Arc<Host>;

impl Host {
    fn tab<'a>(&self, call: &'a Call) -> Option<&'a str> {
        call.str_arg("tab").filter(|t| !t.is_empty())
    }

    async fn open(&self, call: &Call) -> Result<Value, BookError> {
        let who = who(call)?;
        let opt = |k: &str| call.str_arg(k).filter(|v| !v.is_empty()).map(str::to_string);
        let ask = OpenAsk { tab: opt("tab"), group: opt("group"), blank: yes(call, "blank"), container: yes(call, "container") };
        self.book.open(&who, &ask).await
    }

    async fn post(self: &Arc<Self>, call: &Call) -> Result<Value, BookError> {
        let who = who(call)?;
        let (name, s) = (need(call, "name")?, who.key.as_str());
        let tab = self.tab(call);
        let b = &self.book;
        match need(call, "action")?.as_str() {
            "navigate" => Ok(page::Page::send(&b.page(&name, s, tab).await?, "Page.navigate", json!({"url": need(call, "url")?})).await?),
            "click" => {
                let (pg, r) = (b.page(&name, s, tab).await?, element(call)?);
                b.target(&pg, r, "click").await;
                page::click(&pg, r).await
            }
            "type" => {
                let (pg, r) = (b.page(&name, s, tab).await?, element(call)?);
                b.target(&pg, r, "type").await;
                page::type_text(&pg, r, &usage(call.req::<String>("text"))?, yes(call, "submit")).await
            }
            "key" => page::key(&b.page(&name, s, tab).await?, &need(call, "key")?).await,
            "cdp" => {
                let method = need(call, "method")?;
                if !awm_cdp::page_method_allowed(&method) {
                    return Err(BookError::Seat(format!("{method} is not open to a browser channel: only page-level methods are")));
                }
                let params = call.args.get("params").cloned().filter(|v| !v.is_null()).unwrap_or(json!({}));
                Ok(page::Page::send(&b.page(&name, s, tab).await?, &method, params).await?)
            }
            "tab_open" => b.tab_open(&name, s, &need(call, "url")?).await,
            "tab_close" => b.tab_close(&name, s, tab).await,
            "tab_activate" => b.tab_activate(&name, s, tab).await,
            "publish" => b.publish(&name, s, tab).await,
            "login" => self.login(call, &name, s, tab).await,
            "pay" => self.pay(call, &name, s, tab).await,
            "pick_login" => self.pick_login(call, &name, s, tab).await,
            "signin" => self.signin(call, &name, s, tab).await,
            other => Err(BookError::Usage(format!("post takes action navigate, click, type, key, cdp, tab_open, tab_close, tab_activate, publish, login, pay, pick_login or signin, not {other:?}"))),
        }
    }

    async fn get(&self, call: &Call) -> Result<Value, BookError> {
        let who = who(call)?;
        let (name, s) = (need(call, "name")?, who.key.as_str());
        let tab = self.tab(call);
        let b = &self.book;
        match need(call, "action")?.as_str() {
            "snapshot" => page::snapshot(&b.page(&name, s, tab).await?).await,
            "screenshot" => {
                let pg = b.page(&name, s, tab).await?;
                cue::hide(&pg).await;
                Ok(page::Page::send(&pg, "Page.captureScreenshot", json!({"format": "png"})).await?)
            }
            "tabs" => b.tab_list(&name, s).await,
            "download" => self.download(call, &name, s, tab).await,
            other => Err(BookError::Usage(format!("get takes action snapshot, screenshot, tabs or download, not {other:?}"))),
        }
    }

    /// Fill a login field from the logins Chrome saved, as a person picks one from Chrome's
    /// list. Chrome draws that list outside the page, so only the container's display reaches it.
    async fn pick_login(&self, call: &Call, name: &str, s: &str, tab: Option<&str>) -> Result<Value, BookError> {
        let Some(chrome) = &self.chrome else { return Err(BookError::Seat("pick_login works on alcor's browsers, whose display awm drives".into())) };
        let selector = need(call, "selector")?;
        let choice = call.args.get("choice").and_then(Value::as_u64).unwrap_or(1).clamp(1, 20);
        let (browser, id) = self.book.raise(name, s, tab).await?;
        let pg = self.book.page(name, s, Some(&id.to_string())).await?;
        let sel = serde_json::to_string(&selector).unwrap_or_default();
        let expression = format!(
            "(() => {{ const e = document.querySelector({sel}); if (!e) return null; e.scrollIntoView({{block: 'center'}}); const r = e.getBoundingClientRect(); \
             return [Math.round(screenX + outerWidth - innerWidth + r.x + r.width / 2), Math.round(screenY + outerHeight - innerHeight + r.y + r.height / 2)]; }})()"
        );
        let out = page::Page::send(&pg, "Runtime.evaluate", json!({"expression": expression, "returnByValue": true})).await?;
        let (Some(x), Some(y)) = (out["result"]["value"][0].as_i64(), out["result"]["value"][1].as_i64()) else {
            return Err(BookError::Seat("no element on that tab matches the selector".into()));
        };
        chrome.pick_at(self.book.container_of(&browser).await.as_deref(), x, y, choice).await?;
        let check = format!("document.querySelector({sel}).value.length > 0");
        let filled = page::Page::send(&pg, "Runtime.evaluate", json!({"expression": check, "returnByValue": true})).await?;
        if filled["result"]["value"] != json!(true) {
            return Err(BookError::Seat("Chrome offered no saved login for that field".into()));
        }
        Ok(json!({"filled": true}))
    }

    /// Message Tony now, and answer whether his devices took it.
    async fn tell(&self, hub: &awm_plugin_sdk::hub::Hub, text: &str) -> Result<Value, VerbError> {
        let opts = awm_plugin_sdk::hub::CallOpts { timeout: Duration::from_secs(30), ..Default::default() };
        let v = hub.call_with("operations", "request_human", json!({"kind": "blocked", "reason": text, "urgent": true}), &opts).await?;
        Ok(v.get("notified").cloned().unwrap_or(json!(false)))
    }

    /// Ask Tony to sign in or pass a captcha: raise the tab, and DM him through operations. It
    /// files no approval and does not wait: watch the page.
    async fn signin(&self, call: &Call, name: &str, s: &str, tab: Option<&str>) -> Result<Value, BookError> {
        let (site, reason) = (need(call, "site")?, need(call, "reason")?);
        let (_, id) = self.book.raise(name, s, tab).await?;
        let place = match (self.book.desktop(), self.settings.viewer.as_str()) {
            (true, _) => format!("in your Chrome on {}, tab group {}", self.book.node, name.split_once(':').map_or(name, |(_, w)| w)),
            (false, "") => "in the agent browser".to_string(),
            (false, v) => format!("in the agent browser: {v}"),
        };
        let text = format!("{reason} (sign in to {site} {place})");
        let notified = self.tell(call.hub(), &text).await.map_err(|e| BookError::Seat(format!("the tab is raised, but the ask did not reach Tony: {e}")))?;
        Ok(json!({"asked": true, "tab": id.to_string(), "notified": notified, "next": "Watch the page: it changes once Tony is done."}))
    }

    /// A download as the gateway's files reply: one piece, and the arguments for the next. The
    /// session's gateway writes the pieces into a file on its own node.
    async fn download(&self, call: &Call, name: &str, s: &str, tab: Option<&str>) -> Result<Value, BookError> {
        let tab_url = self.book.tab_url(name, s, tab).await?;
        let browser = self.book.browser_of(name, s).await?;
        let links = self.book.links();
        if let Some(id) = call.str_arg("id") {
            let (offset, size) = (call.args["offset"].as_u64().unwrap_or(0), call.args["total"].as_u64().unwrap_or(0));
            let piece = links.call(&browser, "read", json!({"id": id, "offset": offset, "length": PIECE})).await?;
            let more = (offset + PIECE < size).then(|| json!({"id": id, "offset": offset + PIECE, "total": size}));
            return Ok(json!({"files": [{"b64": piece, "more": more}]}));
        }
        let url = call.str_arg("url").filter(|u| !u.is_empty()).unwrap_or(&tab_url);
        let got = links.call(&browser, "fetch", json!({"url": url})).await?;
        let file = download_name(call.str_arg("filename").filter(|n| !n.is_empty()), got["disposition"].as_str().unwrap_or(""), got["url"].as_str().unwrap_or(url));
        let piece = links.call(&browser, "read", json!({"id": got["id"], "offset": 0, "length": PIECE})).await?;
        let size = got["size"].as_u64().unwrap_or(0);
        let more = (size > PIECE).then(|| json!({"id": got["id"], "offset": PIECE, "total": size}));
        Ok(json!({"files": [{"filename": file, "b64": piece, "total": size, "more": more}], "url": got["url"], "type": got["type"]}))
    }

    fn site(&self, call: &Call) -> Result<(String, String), BookError> {
        let site = need(call, "site")?;
        let url = self.settings.service_sites.iter().find(|(k, _)| *k == site).map(|(_, u)| u.clone()).ok_or_else(|| BookError::Usage(format!("no service site named {site:?}")))?;
        Ok((site, url))
    }
}

fn verb<F, Fut>(svc: Service, host: &H, name: &str, desc: &str, params: Value, f: F) -> Service
where
    F: Fn(H, Call) -> Fut + Send + Sync + Clone + 'static,
    Fut: std::future::Future<Output = Result<Value, BookError>> + Send + 'static,
{
    let host = host.clone();
    svc.verb(TOOL, name, desc, params, move |call: Call| {
        let (h, f) = (host.clone(), f.clone());
        async move { answer(f(h, call).await) }
    })
}

fn service(svc: Service, host: H, colors: Arc<Colors>) -> Service {
    let name = || p("name", "string", true, "The channel `open` answered, `<node>:<word>`.");
    let action = || p("action", "string", true, "What to do.");
    let tab = || p("tab", "string", false, "A tab id of the channel's group. Defaults to its active tab.");
    let site = || p("site", "string", true, "A site the browser config names, such as slack, teams or discord.");
    let svc = svc.api("description", json!(DESCRIPTION)).api("emitters", json!([])).api("sessions", json!([])).api("config", colors.fragment());
    let svc = verb(svc, &host, "open", "Open a browser channel: a new tab group around a new tab, Tony's tab `tab`, or the group `group` that nobody holds. `blank` or `container` asks alcor for a fresh container.",
        json!([p("tab", "string", false, "A tab id, or the URL of one open tab, to join."), p("group", "string", false, "A tab group's title or id to join."),
               p("blank", "boolean", false, "A fresh container with a blank profile."), p("container", "boolean", false, "A fresh container with a copy of Tony's profile.")]),
        // Its own task, so a caller that gives up mid-launch cannot leave a half-made seat behind.
        |h, call| async move { tokio::spawn(async move { h.open(&call).await }).await.map_err(|e| BookError::Other(e.into()))? });
    let svc = verb(svc, &host, "close", "Close a browser channel: its tab group's tabs close.", json!([name()]), |h, call| async move {
        let who = who(&call)?;
        let name = need(&call, "name")?;
        h.drop_login(&name, &who.key).await;
        h.book.close(&name, &who.key).await
    });
    let svc = verb(svc, &host, "list", "Each browser here the caller can reach, with its tab groups and the session holding each, or nobody.", json!([]), |h, call| async move {
        let who = who(&call)?;
        Ok(json!({"browsers": h.book.list(&who).await}))
    });
    let svc = verb(svc, &host, "post", "Act on a channel's tab: navigate, click, type, key, cdp, tab_open, tab_close, tab_activate, publish, login, pay, pick_login, signin.",
        json!([name(), action(), tab(), p("url", "string", false, ""), p("ref", "integer", false, "An element's [n] from the latest snapshot."), p("text", "string", false, ""),
               p("submit", "boolean", false, ""), p("key", "string", false, ""), p("method", "string", false, ""), p("params", "object", false, ""),
               p("selector", "string", false, ""), p("choice", "integer", false, ""),
               p("item", "string", false, "The login's or card's name, from secrets list."), p("code", "string", false, "The code a sign-in under way waits for."),
               p("purchase", "object", false, "What pay orders: {amount, currency, items, address?, renews?}."), p("postcode", "string", false, "The card's billing postal code."), p("button", "string", false, "The order button's exact label."), p("site", "string", false, ""), p("reason", "string", false, "")]),
        |h, call| async move { h.post(&call).await })
    .timeout(Duration::from_secs(300));
    let svc = verb(svc, &host, "get", "Read a channel's tab: snapshot, screenshot, tabs, download.",
        json!([name(), action(), tab(), p("url", "string", false, "The file's URL."), p("filename", "string", false, "The file name to save as."),
               p("id", "string", false, "Set by the gateway for the next piece."), p("offset", "integer", false, "Set by the gateway for the next piece."),
               p("total", "integer", false, "Set by the gateway for the next piece.")]),
        |h, call| async move { h.get(&call).await })
    .timeout(Duration::from_secs(300));
    let svc = verb(svc, &host, "sessions_live", "A node's reflection names its live sessions: the browser closes that node's channels whose session is not named.",
        json!([p("live", "array", true, "The session ids and names live on the calling node.")]),
        |h, call| async move {
            let node = node_service(&call)?;
            let closed = h.book.close_orphans(&node, &live_sessions(&call)?).await;
            if !closed.is_empty() {
                tracing::info!(%node, channels = ?closed, "closed the browser channels of retired sessions");
            }
            Ok(json!({"closed": closed}))
        });
    let svc = verb(svc, &host, "service_cdp", "Run a page-level DevTools method on the site's tab in alcor's service window, opening the tab first.",
        json!([site(), p("method", "string", true, ""), p("params", "object", false, "")]),
        |h, call| async move {
            let (site, url) = h.site(&call)?;
            h.book.service_send(&site, &url, &need(&call, "method")?, call.args.get("params").cloned().unwrap_or(Value::Null)).await
        });
    let svc = verb(svc, &host, "service_cookies", "The cookies of the site's service tab for the site's own URL.", json!([site()]), |h, call| async move {
        let (site, url) = h.site(&call)?;
        h.book.service_cookies(&site, &url).await
    });
    let svc = verb(svc, &host, "service_close", "Close the site's tab in the service window.", json!([site()]), |h, call| async move {
        Ok(json!({"closed": h.book.service_close(&need(&call, "site")?).await?}))
    });
    let svc = verb(svc, &host, "viewer", "The one viewer that shows alcor's shared Chrome. Starts it when it is stopped.", json!([]), |h, _call| async move {
        if let Some(c) = &h.chrome {
            c.ensure().await?;
        }
        Ok(json!({"viewer": h.settings.viewer}))
    });
    colors.verbs(svc)
}

fn absent(node: &str) -> String {
    format!(
        "Chrome on {node} has no awm extension connected. Is Chrome running? To install it once: open chrome://extensions, turn on Developer mode, \
         choose Load unpacked and pick %LOCALAPPDATA%\\awm\\chrome-extension."
    )
}

async fn follow(host: H, mut events: tokio::sync::mpsc::UnboundedReceiver<Event>) {
    while let Some(Event::Detached { browser, tab, reason }) = events.recv().await {
        host.book.detached(&browser, tab, &reason).await;
    }
}

/// Stop the shared Chrome once no seat sits on it and nothing has used it for the idle period.
async fn idle_stop(host: H, chrome: Arc<Chrome>) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        chrome.stop_if_idle(host.book.shared_seats().await).await;
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let awm_dir = awm_plugin_sdk::config::awm_dir();
    awm_statecheck::cli::state_subcommand("browser", include_str!("../state.toml"), &awm_plugin_sdk::config::service_dir("browser"), &awm_dir)?;
    let svc = Service::from_env()?;
    let ctx = svc.context();
    let node = ctx.env().node.clone();
    let dir = ctx.env().awm_dir.clone();
    let settings = Settings::load(&dir)?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let links = Links::new(link::code_hash(), tx);
    let colors_dir = awm_plugin_sdk::config::service_dir(TOOL);
    std::fs::create_dir_all(&colors_dir)?;
    let colors = Arc::new(Colors::new(colors_dir.join("settings.json")));
    let chrome = match &settings.chrome {
        Some(run) => {
            link::unpack(&dir.join("extension"))?;
            Some(Arc::new(Chrome::new(Some(run.clone()), &node, links.clone(), &dir, &settings.seat_image, settings.tony_profile.clone())))
        }
        None => None,
    };
    let tcp = match &chrome {
        Some(_) => None,
        None => Some(std::net::TcpListener::bind(("127.0.0.1", link::PORT))?),
    };
    let book = SeatBook::new(&node, links.clone(), chrome.clone(), colors.clone());
    let host: H = Arc::new(Host { book, settings, chrome: chrome.clone(), logins: Default::default() });
    let h = host.clone();
    service(svc, host, colors)
        .on_ready(async move {
            if let Some(c) = &chrome {
                if let Err(e) = links.serve_unix(&c.link_socket(), &node) {
                    tracing::error!(error = %e, "could not listen for the shared Chrome's extension");
                }
                let c2 = c.clone();
                ctx.spawn("reap", async move { c2.reap().await });
                let (h2, c3) = (h.clone(), c.clone());
                ctx.spawn("idle_stop", async move {
                    idle_stop(h2, c3).await;
                    Ok(())
                });
            } else if let Some(listener) = tcp {
                let l = links.clone();
                ctx.spawn("extension", async move { l.serve_tcp(listener, node.clone(), absent(&node)).await });
            }
            ctx.spawn("detaches", async move {
                follow(h, rx).await;
                Ok(())
            });
        })
        .run()
        .await
}

#[cfg(test)]
mod tests;
