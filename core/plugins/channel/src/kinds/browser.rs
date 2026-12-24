//! The browser kind: a tab group in one real browser, on any node with an edge whose catalogue
//! holds the `browser` backend: alcor's Chromes, Tony's desktop Chrome on capella or lyra. A
//! channel is named `<node>:<word>`, its group's word. The backend on the browser's node
//! decides who may act as Tony, from the token this call hands on.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use awm_plugin_sdk::{Call, Level, VerbError};
use serde_json::{json, Value};

use super::{backend, pick};
use crate::frame::{param, refuse, Action, Ask, Kind};

const TAB: crate::frame::Param = param("tab", "string", "A tab id of the channel's group, from get tabs. Defaults to its active tab.");
const C: Level = Level::Cooperative;

const ACTIONS: &[Action] = &[
    Action {
        verb: "open",
        name: "attach",
        about: "a tab group in the browser `name` names, a node: around a new tab, Tony's open tab `tab`, or his group `group` nobody holds. Join his tab or group only when he asks. On alcor, `blank` or `container` starts a fresh container, which takes seconds",
        params: &[
            param("tab", "string", "With open: the id, or the URL, of the tab Tony asked you to join."),
            param("group", "string", "With open: the title or id of the tab group Tony asked you to join."),
            param("blank", "boolean", "With open on alcor: a fresh container with a blank profile."),
            param("container", "boolean", "With open on alcor: a fresh container with a copy of Tony's profile."),
        ],
        default: true,
        level: C,
    },
    Action { verb: "close", name: "close", about: "close the group and its tabs", params: &[], default: true, level: C },
    Action { verb: "post", name: "navigate", about: "load `url` in a tab", params: &[TAB, param("url", "string", "The address.")], default: false, level: C },
    Action { verb: "post", name: "click", about: "click element `ref` with the mouse", params: &[TAB, param("ref", "integer", "An element's [n] from the latest snapshot.")], default: false, level: C },
    Action { verb: "post", name: "type", about: "replace the text of field `ref` with `text`, then Enter when `submit`", params: &[TAB, param("text", "string", "The text."), param("submit", "boolean", "Press Enter after typing.")], default: false, level: C },
    Action { verb: "post", name: "key", about: "press `key` on the focused element: Enter, Tab, Escape, an arrow or one character, with modifiers joined by +", params: &[TAB, param("key", "string", "The key, such as Control+a.")], default: false, level: C },
    Action { verb: "post", name: "cdp", about: "run page-level DevTools `method` with `params`", params: &[TAB, param("method", "string", "A page-level DevTools method."), param("params", "object", "Its parameters.")], default: false, level: C },
    Action { verb: "post", name: "tab_open", about: "open `url` in a new tab of the group", params: &[param("url", "string", "The address.")], default: false, level: C },
    Action { verb: "post", name: "tab_close", about: "close a tab of the group", params: &[TAB], default: false, level: C },
    Action { verb: "post", name: "tab_activate", about: "switch to a tab of the group", params: &[TAB], default: false, level: C },
    Action { verb: "post", name: "publish", about: "on capella or lyra, hand a tab to Tony: it leaves the group and stays open in his Chrome", params: &[TAB], default: false, level: C },
    Action {
        verb: "post",
        name: "login",
        about: "on alcor, sign in on the tab's page with the vault login `item`; you never see the password. Open the site's sign-in page first. It answers `wait` when Tony's passkey is due: send the same call again once he approves. A code comes from Tony's phone by itself. When the phone has none it answers `needs` code: call again with `code`",
        params: &[TAB, param("item", "string", "The login's or card's name, from secrets list."), param("code", "string", "The code the site sent, for a sign-in that asked for one.")],
        default: false,
        level: C,
    },
    Action {
        verb: "post",
        name: "pay",
        about: "on alcor, place the order on the tab's payment page with the vault card `item`, or with the card the shop holds when you name none; you never see the card. It fills the card and presses the order button in one step, so leave both alone. Tony approves `purchase` with his passkey: it answers `wait`, and you send the same call again once he approves. A total other than `purchase` says stops it",
        params: &[
            TAB,
            param("item", "string", "The login's or card's name, from secrets list."),
            param("purchase", "object", "What Tony reads and approves: {amount, currency, items, address?, renews?}, each a string. amount is the page's total. items names the shop too when a payment company's page takes the card. A subscription or a trial needs renews: the date and price."),
            param("postcode", "string", "The billing postal code, when the card form asks."),
            param("button", "string", "The order button's exact label, when pay asks for it."),
        ],
        default: false,
        level: C,
    },
    Action {
        verb: "post",
        name: "pick_login",
        about: "on alcor, fill field `selector` from the logins Chrome saved, as a person picks one from its list; you never see the password",
        params: &[TAB, param("selector", "string", "A CSS selector for the username or password field."), param("choice", "integer", "Which saved login, from 1 at the top.")],
        default: false,
        level: C,
    },
    Action {
        verb: "post",
        name: "signin",
        about: "ask Tony to sign in to `site` or pass a captcha: raises the tab and DMs him; it does not wait, so watch the page",
        params: &[TAB, param("site", "string", "The site to sign in to."), param("reason", "string", "Why, in words Tony reads.")],
        default: false,
        level: C,
    },
    Action { verb: "get", name: "snapshot", about: "a tab's URL, title, text and interactive elements, each numbered [n]", params: &[TAB], default: true, level: C },
    Action { verb: "get", name: "screenshot", about: "a PNG of a tab, base64", params: &[TAB], default: false, level: C },
    Action { verb: "get", name: "tabs", about: "the group's tabs", params: &[], default: false, level: C },
    Action {
        verb: "get",
        name: "download",
        about: "fetch `url`, or the tab's own address, with the browser's cookies, saved on your node",
        params: &[
            TAB,
            param("filename", "string", "The file name to save as."),
            param("id", "string", "Set by the gateway for the next piece."),
            param("offset", "integer", "Set by the gateway for the next piece."),
            param("total", "integer", "Set by the gateway for the next piece."),
        ],
        default: false,
        level: C,
    },
];

const POSTED: [&str; 18] = ["item", "code", "purchase", "postcode", "button", "tab", "url", "ref", "text", "submit", "key", "method", "params", "selector", "choice", "site", "reason", "action"];
const GOT: [&str; 7] = ["tab", "url", "filename", "id", "offset", "total", "action"];

/// The browser channels each session opened through this node's channel, for a call that names none.
#[derive(Default)]
pub struct Browser {
    held: Mutex<HashMap<String, Vec<String>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The session a held channel is recorded under.
fn session_key(call: &Call) -> Option<String> {
    call.caller_session().map(|s| format!("{}/{s}", call.caller_node()))
}

/// The backend's refusal, `{error}`, as the call's refusal.
fn refused(out: Value) -> Result<Value, VerbError> {
    match out.get("error").and_then(Value::as_str) {
        Some(e) if out.as_object().is_some_and(|o| o.len() == 1) => Err(refuse(e)),
        _ => Ok(out),
    }
}

impl Browser {
    fn hold(&self, call: &Call, name: &str, held: bool) {
        let Some(key) = session_key(call) else { return };
        let mut all = lock(&self.held);
        let mine = all.entry(key).or_default();
        mine.retain(|n| n != name);
        if held {
            mine.push(name.to_string());
        }
    }
}

#[async_trait]
impl Kind for Browser {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn about(&self) -> &'static str {
        "a tab group in a real browser: alcor's, or Tony's own Chrome on capella or lyra. Open it on the browser's node, the `name` list shows; the channel is then `<node>:<word>`. Ask Tony before you use his browser"
    }

    fn actions(&self) -> &'static [Action] {
        ACTIONS
    }

    async fn held(&self, call: &Call) -> Vec<String> {
        session_key(call).and_then(|k| lock(&self.held).get(&k).cloned()).unwrap_or_default()
    }

    async fn owns(&self, call: &Call, name: &str) -> bool {
        let node = name.split_once(':').map_or(name, |(n, _)| n);
        call.hub().nodes_with("browser").iter().any(|n| n == node)
    }

    async fn list(&self, call: &Call) -> Vec<Value> {
        if call.level() < C {
            return vec![];
        }
        let mut rows = vec![];
        for node in call.hub().nodes_with("browser") {
            let Ok(out) = backend(call, "browser", "list", json!({}), Some(&node), 30).await else { continue };
            rows.extend(out["browsers"].as_array().cloned().unwrap_or_default());
        }
        rows
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        let call = &ask.call;
        let nodes = call.hub().nodes_with("browser");
        let name = match ask.name.clone() {
            Some(n) => n,
            None if ask.verb == "open" => return Err(refuse(format!("open names the browser with `name`: {}", nodes.join(", ")))),
            None => return Err(refuse(format!("{} names the browser channel with `name`", ask.verb))),
        };
        let node = name.split_once(':').map_or(name.as_str(), |(n, _)| n).to_string();
        if !nodes.contains(&node) {
            return Err(refuse(format!("no browser is named {name:?}: the browsers are on {}", nodes.join(", "))));
        }
        let out = match ask.verb.as_str() {
            "open" => {
                let out = refused(backend(call, "browser", "open", Value::Object(pick(call, &["tab", "group", "blank", "container"])), Some(&node), 150).await?)?;
                if let Some(n) = out.get("name").and_then(Value::as_str).filter(|_| out.get("notice").is_none()) {
                    self.hold(call, n, true);
                }
                return Ok(out);
            }
            "close" => {
                self.hold(call, &name, false);
                backend(call, "browser", "close", json!({"name": name}), Some(&node), 60).await?
            }
            verb => {
                let keys: &[&str] = if verb == "post" { &POSTED } else { &GOT };
                let mut args = pick(call, keys);
                args.insert("name".into(), json!(name));
                args.insert("action".into(), json!(ask.action));
                backend(call, "browser", verb, Value::Object(args), Some(&node), if verb == "get" || matches!(ask.action.as_str(), "login" | "pay") { 300 } else { 90 }).await?
            }
        };
        if out["error"].as_str().is_some_and(|e| e.contains("holds no browser channel") || e.contains("open a new one")) {
            self.hold(call, &name, false);
        }
        refused(out)
    }
}
