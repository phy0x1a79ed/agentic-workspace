//! The `operations` verbs a session calls (queue.md R145, fleet.md R106).
//!
//! A verb names the calling session by what the gateway stamped on the call: on this node
//! the pid, which reflection turns into the session's R9 id; through alcor's singleton door
//! the claim the door stamped, with the node it verified. A service with no session passes
//! `session_id` instead, except where only the session itself may act: an approval request
//! records the calling session, and only that session cancels it (fleet.md R97 item 1).
//! Every write goes through the relay, so it waits in the outbox while alcor is away.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::arbutus::Approvals;
use crate::relay::{async_trait_free::BoxFut, ClientError, Relay};

/// What the front asks of other plugins. Each degrades: a missing answer is no session or no
/// notice, never a failed call.
pub trait Outside: Send + Sync {
    /// The session behind a pid on this node: `{session_id, name}`.
    fn session_of(&self, pid: u32) -> BoxFut<'_, Option<Value>>;
    /// One line to Tony's notifications channel.
    fn dm<'a>(&'a self, text: &'a str) -> BoxFut<'a, bool>;
}

/// The name `claude attach` takes for a session, when it is a Claude Code one.
fn attach_name(session: &str) -> Option<String> {
    awm_plugin_sdk::ids::SessionId::parse(session).ok()?.job_dir().map(str::to_string)
}

/// Who is calling, from the gateway's stamps.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stamp {
    pub pid: Option<u32>,
    /// `_caller_session_id`: the R9 id of an isolated session.
    pub session_id: Option<String>,
    /// `_caller_session`: the claim of a session on another node.
    pub claim: Option<Value>,
    /// The node a call from another node's service came from, by its `as` stamp.
    pub peer: Option<String>,
    /// The plugin of this node that made the call, as the gateway's frame names it.
    pub plugin: Option<String>,
}

impl Stamp {
    pub fn is_session(&self) -> bool {
        self.pid.is_some() || self.session_id.is_some() || self.claim.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Caller {
    pub session_id: Option<String>,
    pub name: Option<String>,
    /// The session's own node, when it is not this one.
    pub node: Option<String>,
}

pub type Answer = Result<Value, String>;

fn unwrap_stale(out: Value) -> Value {
    if out.get("stale") == Some(&json!(true)) && out.get("result").is_some() {
        return out["result"].clone();
    }
    out
}

pub(crate) fn norm(s: &str) -> String {
    awm_plugin_sdk::ids::SessionId::checked(s).unwrap_or_else(|| s.trim().to_lowercase())
}

/// A session id a caller passed: refused unless it is an R9 id.
fn norm_arg(s: &str) -> Result<String, String> {
    awm_plugin_sdk::ids::SessionId::parse(s).map(|i| i.canonical()).map_err(|e| e.to_string())
}

fn err(e: ClientError) -> String {
    e.to_string()
}

fn str_of(a: &Value, k: &str) -> Option<String> {
    match a.get(k) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn merge(mut a: Value, b: Value) -> Value {
    if let (Some(m), Value::Object(extra)) = (a.as_object_mut(), b) {
        m.extend(extra);
    }
    a
}

pub struct Front {
    pub relay: Arc<Relay>,
    pub node: String,
    pub outside: Arc<dyn Outside>,
    pub arbutus: Option<Arc<Approvals>>,
    /// The approval modal's origin.
    pub approver_origin: String,
    pub remind_s: f64,
    pub clock: crate::store::Clock,
}

pub const VERBS: [&str; 12] = [
    "request_human", "hook_plan_approved", "hook_todos", "hook_session_clear", "approval_request", "approval_get",
    "approval_wait", "approval_cancel", "order_pull", "order_done", "keys", "status",
];

impl Front {
    // -- who is calling ----------------------------------------------------------------

    async fn identify(&self, stamp: &Stamp) -> Caller {
        if let Some(s) = &stamp.session_id {
            return Caller { session_id: Some(norm(s)), ..Caller::default() };
        }
        if let Some(c) = stamp.claim.as_ref().filter(|c| str_of(c, "session_id").is_some()) {
            let node = str_of(c, "node");
            return Caller {
                session_id: str_of(c, "session_id").map(|s| norm(&s)),
                name: str_of(c, "name"),
                node: node.filter(|n| *n != self.node),
            };
        }
        let service = || Caller { node: stamp.peer.clone().filter(|n| *n != self.node), ..Caller::default() };
        let Some(pid) = stamp.pid else { return service() };
        let Some(rec) = self.outside.session_of(pid).await else { return service() };
        Caller { session_id: str_of(&rec, "session_id").map(|s| norm(&s)), name: str_of(&rec, "name"), node: None }
    }

    async fn session(&self, args: &Value, stamp: &Stamp, required: bool) -> Result<(Option<String>, Caller), String> {
        let c = self.identify(stamp).await;
        let session = str_of(args, "session_id").map(|s| norm_arg(&s)).transpose()?.or_else(|| c.session_id.clone());
        if required && session.is_none() {
            return Err("no calling session: pass session_id".into());
        }
        Ok((session, c))
    }

    async fn own(&self, args: &Value, stamp: &Stamp) -> Result<Caller, String> {
        let c = self.identify(stamp).await;
        let Some(sid) = c.session_id.clone() else { return Err("this verb is for a running session: no calling session".into()) };
        if let Some(given) = str_of(args, "session_id") {
            if norm_arg(&given)? != sid {
                return Err("session_id does not match the calling session".into());
            }
        }
        Ok(c)
    }

    /// A write about the session's own card, from the node the caller runs on.
    async fn card_write(&self, verb: &str, session: &str, c: &Caller, mut args: Value) -> Answer {
        args["session_id"] = json!(session);
        if let Some(n) = &c.node {
            args["node"] = json!(n);
        }
        Ok(merge(json!({"ok": true}), self.relay.write(verb, args).await.map_err(err)?))
    }

    // -- Tony (queue.md R61 item 2) --------------------------------------------------------

    /// Tell Tony you need him: blocked, review, or an Arbutus admin approval in Slack. The
    /// session's card waits in Needs you. A service with no session reaches him by DM.
    pub async fn request_human(&self, a: &Value, st: &Stamp) -> Answer {
        let kind = match str_of(a, "kind").map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
            Some(k) => k,
            None if a.get("summary").is_some_and(|v| !v.is_null()) && a.get("reason").is_none_or(Value::is_null) => "review".into(),
            None => "blocked".into(),
        };
        let (session, c) = self.session(a, st, false).await?;
        if kind == "approval" {
            return self.arbutus_open(a, session.as_deref(), &c).await;
        }
        if kind != "blocked" && kind != "review" {
            return Err("kind must be blocked, review or approval".into());
        }
        let text = if kind == "blocked" { str_of(a, "reason") } else { str_of(a, "summary").or_else(|| str_of(a, "reason")) }
            .unwrap_or_default().trim().to_string();
        if text.is_empty() {
            return Err(if kind == "blocked" { "reason is required" } else { "summary is required" }.into());
        }
        let node = c.node.clone().unwrap_or_else(|| self.node.clone());
        let Some(session) = session else {
            let need = if kind == "review" { "has something for you to review" } else { "needs you" };
            if !self.outside.dm(&format!("**A service** on **{node}** {need}.\n{text}")).await {
                return Err("no calling session, and the DM to Tony did not go out: try again".into());
            }
            return Ok(json!({"ok": true, "notified": true}));
        };
        let mut out = self.card_write("card_ask", &session, &c, json!({"kind": kind, "reason": text})).await?;
        if kind == "blocked" && a.get("urgent") == Some(&json!(true)) {
            let card = out["card_id"].as_str().unwrap_or(&session).to_string();
            let who = c.name.clone().unwrap_or_else(|| session.clone());
            let attach = attach_name(&session).or_else(|| c.name.clone()).unwrap_or_else(|| "<session>".into());
            let message = format!("**{who}** on **{node}** needs you.\n{text}\nAttach: `claude attach {attach}` on {node}");
            out["notified"] = json!(self.outside.dm(&message).await);
            self.relay.set_mark(&format!("remind:{card}"), &json!({"due": (self.clock)() + self.remind_s, "text": message}).to_string());
        }
        Ok(out)
    }

    /// Send the one reminder of each urgent block that is still blocked. Answers how many went.
    pub async fn remind_due(&self) -> usize {
        let mut sent = 0;
        for (key, value) in self.relay.marks("remind:") {
            let card_id = key.trim_start_matches("remind:").to_string();
            let Ok(due) = serde_json::from_str::<Value>(&value) else {
                self.relay.clear_mark(&key);
                continue;
            };
            if (self.clock)() < due.get("due").and_then(Value::as_f64).unwrap_or(0.0) {
                continue;
            }
            let card = match self.relay.read("card_get", json!({"session_id": card_id})).await {
                Ok(v) => Some(unwrap_stale(v)).filter(Value::is_object),
                Err(_) => None,
            };
            match card {
                Some(c) if c["section"] == "needs_you" && c["status"] == "blocked" => {
                    let text = format!("Still waiting: {}", due.get("text").and_then(Value::as_str).unwrap_or(&card_id));
                    if !self.outside.dm(&text).await {
                        continue;
                    }
                    sent += 1;
                }
                None if self.relay.down_since().is_some() => continue,
                _ => {}
            }
            self.relay.clear_mark(&key);
        }
        sent
    }

    async fn arbutus_open(&self, a: &Value, session: Option<&str>, c: &Caller) -> Answer {
        let Some(arb) = self.arbutus.clone() else { return Err("this node takes no admin approvals".into()) };
        let agent = c.name.clone().unwrap_or_else(|| "a session".into());
        let node = c.node.clone().unwrap_or_else(|| self.node.clone());
        let rid = str_of(a, "request_id").unwrap_or_default();
        arb.open(&rid, &agent, &node, session.unwrap_or("")).await?;
        Ok(json!({"ok": true, "request_id": rid,
                  "notice": "Posted for Tony or Ryan in Slack. A line is typed into this session when an admin decides. A passkey tap still works."}))
    }

    // -- the plan, todo and clear hooks ------------------------------------------------------

    pub async fn hook_plan_approved(&self, a: &Value, st: &Stamp) -> Answer {
        let (session, c) = self.session(a, st, true).await?;
        let plan = str_of(a, "plan_text").unwrap_or_default();
        self.card_write("card_detail", &session.unwrap_or_default(), &c, json!({"plan": plan})).await
    }

    pub async fn hook_todos(&self, a: &Value, st: &Stamp) -> Answer {
        let Some(items) = a.get("items").and_then(Value::as_array).cloned() else { return Err("items must be a list".into()) };
        let (session, c) = self.session(a, st, true).await?;
        self.card_write("card_detail", &session.unwrap_or_default(), &c, json!({"todos": items})).await
    }

    /// A /clear gave a session a new id. The card of `parent`, the id before the clear, follows it.
    pub async fn hook_session_clear(&self, a: &Value, st: &Stamp) -> Answer {
        let c = self.identify(st).await;
        let (Some(sid), Some(parent)) = (&c.session_id, str_of(a, "parent")) else { return Ok(json!({"ok": true, "card_id": null})) };
        let (new, old) = (norm_arg(sid)?, norm_arg(&parent)?);
        if new == old {
            return Ok(json!({"ok": true, "card_id": null}));
        }
        self.card_write("card_clear", &new, &c, json!({"parent": old})).await
    }

    // -- approvals (fleet.md R97) -----------------------------------------------------------

    pub async fn approval_request(&self, a: &Value, st: &Stamp) -> Answer {
        let session = match (&st.plugin, str_of(a, "session_id")) {
            (Some(_), Some(s)) => Some(norm_arg(&s)?),
            _ => self.identify(st).await.session_id,
        };
        let out = self.relay.write("approval_request", json!({
            "kind": a.get("kind"), "node": a.get("node"), "reason": a.get("reason").cloned().unwrap_or(json!("")),
            "minutes": a.get("minutes").cloned().unwrap_or(json!(15)), "payload": a.get("payload"), "session_id": session,
        })).await.map_err(err)?;
        let modal = out.get("request_id").and_then(Value::as_str).map(|r| format!("{}/modal/approve/{r}", self.approver_origin.trim_end_matches('/')));
        Ok(merge(merge(json!({"ok": true}), out), json!({"modal_url": modal})))
    }

    pub async fn approval_get(&self, a: &Value) -> Answer {
        let out = unwrap_stale(self.relay.read("approval_get", json!({"request_id": a.get("request_id")})).await.map_err(err)?);
        Ok(merge(json!({"ok": true}), if out.is_object() { out } else { json!({}) }))
    }

    pub async fn approval_wait(&self, a: &Value) -> Answer {
        let wait = a.get("wait_s").cloned().unwrap_or(json!(55));
        match self.relay.poll("approval_wait", json!({"request_id": a.get("request_id"), "wait_s": wait})).await {
            Ok(out) => Ok(merge(json!({"ok": true}), out)),
            Err(ClientError::Unreachable(_)) => {
                let got = self.approval_get(a).await?;
                Ok(merge(got, json!({"alcor_down_since": self.relay.down_since(), "outbox": self.relay.pending()})))
            }
            Err(e) => Err(err(e)),
        }
    }

    pub async fn approval_cancel(&self, a: &Value, st: &Stamp) -> Answer {
        let c = self.own(a, st).await?;
        let out = self.relay.write("approval_cancel", json!({"request_id": a.get("request_id"), "session_id": c.session_id})).await.map_err(err)?;
        Ok(merge(json!({"ok": true}), out))
    }

    // -- orders (R97: alcor never acts on another node) -------------------------------------

    pub async fn order_pull(&self, a: &Value) -> Answer {
        let node = str_of(a, "node").unwrap_or_else(|| self.node.clone());
        self.relay.poll("order_pull", json!({"node": node, "kinds": a.get("kinds"), "wait_s": a.get("wait_s").cloned().unwrap_or(json!(0))}))
            .await.map_err(err)
    }

    pub async fn order_done(&self, a: &Value) -> Answer {
        let ok = a.get("ok").is_some_and(crate::service::truthy);
        let out = self.relay.write("order_done", json!({"order_id": a.get("order_id"), "ok": ok,
                                                         "note": a.get("note").cloned().unwrap_or(json!(""))})).await.map_err(err)?;
        Ok(merge(json!({"ok": true}), out))
    }

    pub async fn keys(&self) -> Answer {
        Ok(unwrap_stale(self.relay.read("keys", json!({})).await.map_err(err)?))
    }

    pub fn status(&self) -> Answer {
        Ok(merge(json!({"ok": true}), self.relay.status()))
    }

    /// One verb by name. A refusal answers `{ok: false, error}`, as Python's `Front.call`.
    pub async fn call(&self, verb: &str, args: &Value, st: &Stamp) -> Value {
        let out = match verb {
            "request_human" => self.request_human(args, st).await,
            "hook_plan_approved" => self.hook_plan_approved(args, st).await,
            "hook_todos" => self.hook_todos(args, st).await,
            "hook_session_clear" => self.hook_session_clear(args, st).await,
            "approval_request" => self.approval_request(args, st).await,
            "approval_get" => self.approval_get(args).await,
            "approval_wait" => self.approval_wait(args).await,
            "approval_cancel" => self.approval_cancel(args, st).await,
            "order_pull" => self.order_pull(args).await,
            "order_done" => self.order_done(args).await,
            "keys" => self.keys().await,
            "status" => self.status(),
            _ => Err(format!("unknown verb {verb:?}")),
        };
        out.unwrap_or_else(|e| json!({"ok": false, "error": e}))
    }
}
