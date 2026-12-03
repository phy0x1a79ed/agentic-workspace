//! The browser-desktop provider: desktop seats in Tony's own Chrome on this node.
//!
//! An agent reaches it through the `browser` tool with `desktop=<node>`, which the caller's
//! gateway routes here. A small extension in Tony's everyday profile holds a loopback socket to
//! this service and relays tabs, tab groups and the debugger. Not to be confused with
//! `rlm-browser`'s `attached` mode, which drives a debug-port Chrome and is out of service.

mod link;
mod seats;

use std::sync::Arc;

use awm_cdp::page;
use awm_cdp::seat::{answer, live_sessions, node_service, owner, BookError};
use awm_plugin_sdk::{Call, Level, Service, VerbError};
use awm_trust::session_grant::{Approval, Approver, Kind, SessionGrants};
use serde_json::{json, Value};

use crate::link::{Event, Link};
use crate::seats::SeatBook;

const TOOL: &str = "browser-desktop";
const DESCRIPTION: &str = "Desktop seats: a session drives its own tab group of Tony's own Chrome on this node. Reached through browser with desktop=<node>.";
const WHEN_DONE: &str = "Call seat_close with this seat when you are done: it detaches, and the group and its tabs stay open. The seat also detaches when this session ends.";
const GRANT_KIND: &str = "browser_desktop_session";

fn grants(approver: Arc<dyn Approver>, store: Option<std::path::PathBuf>) -> SessionGrants {
    SessionGrants::load(Kind { kind: GRANT_KIND, minutes: 24 * 60, what: "your own desktop Chrome, signed in as you" }, approver, store)
}

fn p(name: &str, ty: &str, required: bool, desc: &str) -> Value {
    json!({"name": name, "type": ty, "required": required, "description": desc})
}

/// A trusted session passes. A cooperative one passes once Tony approves that session. An
/// untrusted one never does. `Ok(Some)` is the pending answer.
async fn admit(grants: &SessionGrants, call: &Call, who: &(String, String)) -> Result<Option<Value>, BookError> {
    match call.caller_trust().map(|_| call.level()) {
        Some(Level::Trusted) => Ok(None),
        Some(Level::Cooperative) => {
            let (node, session) = who.0.split_once('/').ok_or_else(|| BookError::Seat("a desktop seat belongs to a session".into()))?;
            match grants.check(node, session, true).await? {
                Approval::Live => Ok(None),
                Approval::Pending(rid) => Ok(Some(json!({"pending": true, "request_id": rid,
                    "why": format!("this session is cooperative, so Tony approves its use of his own Chrome. Request {rid} waits for him; call again once he approves.")}))),
                Approval::None => Err(BookError::Seat("Tony did not approve this session's use of his Chrome".into())),
            }
        }
        _ => Err(BookError::Seat("an untrusted session gets no desktop seat".into())),
    }
}

fn arg(call: &Call, name: &str) -> Result<String, BookError> {
    call.req::<String>(name).map_err(|e: VerbError| BookError::Usage(e.message))
}

fn element(call: &Call) -> Result<u64, BookError> {
    call.args.get("ref").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim_matches(['[', ']']).parse().ok()))).ok_or_else(|| BookError::Usage("ref is an element's [n] from the latest snapshot".into()))
}

type Book = Arc<SeatBook>;

macro_rules! verb {
    ($svc:expr, $book:expr, $grants:expr, $name:literal, $desc:expr, $params:expr, |$b:ident, $call:ident, $who:ident| $body:expr) => {{
        let (book, grants) = ($book.clone(), $grants.clone());
        $svc.verb(TOOL, $name, $desc, $params, move |$call: Call| {
            let ($b, grants) = (book.clone(), grants.clone());
            async move {
                let $who = owner(&$call);
                let out: Result<Value, BookError> = async {
                    if let Some(pending) = admit(&grants, &$call, &$who).await? {
                        return Ok(pending);
                    }
                    $body
                }
                .await;
                answer(out)
            }
        })
    }};
}

fn service(svc: Service, book: Book, grants: Arc<SessionGrants>) -> Service {
    let seat = || p("seat", "string", true, "The seat id that seat_open returned.");
    let tab = || p("tab", "string", true, "A tab id of this seat's group.");
    let elem = || p("ref", "integer", true, "An element's [n] from the latest snapshot.");
    let svc = svc.api("description", json!(DESCRIPTION)).api("emitters", json!([])).api("sessions", json!([]));
    let svc = verb!(svc, book, grants, "desktop_tabs", "Every tab of Tony's Chrome on this desktop, with the seat that holds it. Ask Tony to confirm the tab you mean before seat_open.", json!([]), |b, _call, _who| b.desktop_tabs().await);
    let svc = verb!(svc, book, grants, "seat_open", &format!("Attach this session to a tab of Tony's Chrome, which joins a new tab group that is this seat. Name the tab by its id from desktop_tabs or by its URL, after Tony confirms it. With no tab, a new blank tab starts the group. {WHEN_DONE}"),
        json!([p("tab", "string", false, "A tab id from desktop_tabs, or the URL of exactly one open tab.")]),
        |b, call, who| {
            let mut view = b.open(&who.0, &who.1, call.str_arg("tab")).await?;
            view["when_done"] = json!(WHEN_DONE);
            Ok(view)
        });
    let svc = verb!(svc, book, grants, "seat_close", "Detach this seat. Its group and tabs stay open.", json!([seat()]), |b, call, who| {
        let id = arg(&call, "seat")?;
        b.close(&id, &who.0).await.map(|_| json!({"closed": id}))
    });
    let svc = verb!(svc, book, grants, "seats", "This session's desktop seats.", json!([]), |b, _call, who| Ok(Value::Array(b.list(&who.0).await)));
    let svc = verb!(svc, book, grants, "tab_open", "Open a tab in this seat's group.", json!([seat(), p("url", "string", true, "")]), |b, call, who| {
        b.tab_open(&arg(&call, "seat")?, &who.0, &arg(&call, "url")?).await.map(|t| json!({"tab": t}))
    });
    let svc = verb!(svc, book, grants, "tab_close", "Close a tab of this seat's group.", json!([seat(), tab()]), |b, call, who| {
        let t = arg(&call, "tab")?;
        b.tab_close(&arg(&call, "seat")?, &who.0, &t).await.map(|_| json!({"closed": t}))
    });
    let svc = verb!(svc, book, grants, "tab_activate", "Switch to a tab of this seat's group.", json!([seat(), tab()]), |b, call, who| {
        let t = arg(&call, "tab")?;
        b.tab_activate(&arg(&call, "seat")?, &who.0, &t).await.map(|_| json!({"active": t}))
    });
    let svc = verb!(svc, book, grants, "tab_list", "This seat's tabs.", json!([seat()]), |b, call, who| b.tab_list(&arg(&call, "seat")?, &who.0).await);
    let svc = verb!(svc, book, grants, "navigate", "Load a URL in a tab of this seat.", json!([seat(), tab(), p("url", "string", true, "")]), |b, call, who| {
        let pg = b.page(&arg(&call, "seat")?, &who.0, &arg(&call, "tab")?).await?;
        Ok(page::Page::send(&pg, "Page.navigate", json!({"url": arg(&call, "url")?})).await?)
    });
    let svc = verb!(svc, book, grants, "cdp", "Run a page-level DevTools method on a tab of this seat. Target, Browser, Storage and cookie-wide methods are refused.",
        json!([seat(), tab(), p("method", "string", true, ""), p("params", "object", false, "")]),
        |b, call, who| {
            let method = arg(&call, "method")?;
            if !awm_cdp::page_method_allowed(&method) {
                return Err(BookError::Seat(format!("{method} is not open to a seat")));
            }
            let pg = b.page(&arg(&call, "seat")?, &who.0, &arg(&call, "tab")?).await?;
            let params = call.args.get("params").cloned().filter(|v| !v.is_null()).unwrap_or(json!({}));
            Ok(page::Page::send(&pg, &method, params).await?)
        });
    let svc = verb!(svc, book, grants, "screenshot", "A PNG of a tab, base64.", json!([seat(), tab()]), |b, call, who| {
        let pg = b.page(&arg(&call, "seat")?, &who.0, &arg(&call, "tab")?).await?;
        Ok(page::Page::send(&pg, "Page.captureScreenshot", json!({"format": "png"})).await?)
    });
    let svc = verb!(svc, book, grants, "snapshot", "Read a tab: its URL, title, visible text and its interactive elements, each numbered [n] for click, type and key. Take a new snapshot after the page changes.",
        json!([seat(), tab()]), |b, call, who| page::snapshot(&b.page(&arg(&call, "seat")?, &who.0, &arg(&call, "tab")?).await?).await);
    let svc = verb!(svc, book, grants, "click", "Click an element of a tab with the mouse.", json!([seat(), tab(), elem()]), |b, call, who| {
        page::click(&b.page(&arg(&call, "seat")?, &who.0, &arg(&call, "tab")?).await?, element(&call)?).await
    });
    let svc = verb!(svc, book, grants, "type", "Replace the text of a field with text, and press Enter after it when submit is true.",
        json!([seat(), tab(), elem(), p("text", "string", true, ""), p("submit", "boolean", false, "Press Enter after typing.")]),
        |b, call, who| {
            let submit = call.args.get("submit").and_then(Value::as_bool).unwrap_or(false);
            page::type_text(&b.page(&arg(&call, "seat")?, &who.0, &arg(&call, "tab")?).await?, element(&call)?, &arg(&call, "text")?, submit).await
        });
    let svc = verb!(svc, book, grants, "key", "Press a key on the focused element of a tab: Enter, Tab, Escape, Backspace, an arrow, PageDown or one character, with modifiers joined by +, such as Control+a.",
        json!([seat(), tab(), p("key", "string", true, "")]),
        |b, call, who| page::key(&b.page(&arg(&call, "seat")?, &who.0, &arg(&call, "tab")?).await?, &arg(&call, "key")?).await);
    let b = book.clone();
    svc.verb(TOOL, "sessions_live", "A node's reflection names its live sessions: this desktop detaches that node's seats whose session is not named. Only a node's own service, never a session, may call it.",
        json!([p("live", "array", true, "The session ids live on the calling node.")]),
        move |call: Call| {
            let b = b.clone();
            async move {
                answer(async {
                    let node = node_service(&call)?;
                    let closed = b.close_orphans(&node, &live_sessions(&call)?).await;
                    if !closed.is_empty() {
                        tracing::info!(%node, seats = ?closed, "detached the seats of retired sessions");
                    }
                    Ok(json!({"closed": closed}))
                }
                .await)
            }
        })
        .hidden()
}

/// The extension version this service ships, which a connecting extension must match.
fn extension_version() -> String {
    let manifest: Value = serde_json::from_str(include_str!("../extension/manifest.json")).expect("the extension manifest is JSON");
    manifest["version"].as_str().unwrap_or_default().to_string()
}

fn absent(node: &str) -> String {
    format!(
        "Chrome on {node} has no awm extension connected. Is Chrome running? To install it once: open chrome://extensions, turn on Developer mode, \
         choose Load unpacked and pick %LOCALAPPDATA%\\awm\\chrome-extension."
    )
}

async fn follow(book: Book, mut events: tokio::sync::mpsc::UnboundedReceiver<Event>) {
    while let Some(Event::Detached { tab, reason }) = events.recv().await {
        book.detached(tab, &reason).await;
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let svc = Service::from_env()?;
    let ctx = svc.context();
    let node = ctx.env().node.clone();
    let link = Arc::new(Link::new(&extension_version(), absent(&node)));
    let listener = std::net::TcpListener::bind(("127.0.0.1", link::PORT))?;
    let book: Book = Arc::new(SeatBook::new(link.clone(), &node));
    let dir = awm_plugin_sdk::config::service_dir(TOOL);
    std::fs::create_dir_all(&dir)?;
    let grants = Arc::new(grants(Arc::new(ctx.hub().clone()), Some(dir.join("grants.json"))));
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let b = book.clone();
    service(svc, book, grants)
        .on_ready(async move {
            ctx.spawn("extension", async move { link.serve(listener, tx).await });
            ctx.spawn("detaches", async move {
                follow(b, rx).await;
                Ok(())
            });
        })
        .run()
        .await
}

#[cfg(test)]
mod tests;
