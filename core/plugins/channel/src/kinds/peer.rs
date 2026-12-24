//! The peer chat: another agent session, on this node or any node with an edge, reached through
//! that node's channel and reflection. A peer is never seated.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use awm_plugin_sdk::hub::CallOpts;
use awm_plugin_sdk::{Call, Level, VerbError};
use serde_json::{json, Value};

use super::backend;
use crate::channel::Channels;
use crate::frame::{param, refuse, Action, Ask, Kind};

const ACTIONS: &[Action] = &[
    Action { verb: "post", name: "message", about: "type `text` into the session's prompt as one line that names you", params: &[param("text", "string", "The message.")], default: true, level: Level::Cooperative },
    Action { verb: "get", name: "history", about: "the lines you sent this session and got from it through channel, from this node's log", params: &[], default: true, level: Level::Cooperative },
];

pub struct Peer {
    pub ch: Arc<Channels>,
}

/// A peer's session and node: `<session id or name>@<node>`, or this node's when it names none.
pub fn target<'a>(name: &'a str, here: &'a str) -> (&'a str, &'a str) {
    match name.rsplit_once('@') {
        Some((s, n)) if !s.is_empty() && !n.is_empty() => (s, n),
        _ => (name, here),
    }
}

/// The transcript a node keeps of one peer's lines.
pub fn log_name(session: &str) -> String {
    format!("peer-{}", session.replace(['/', '@'], "_"))
}

/// The line with the session that sent it in front. A slash command stays as it is, because a
/// prefix would turn it into chat.
fn signed(text: &str, from: &Value) -> String {
    match (from["session"].as_str(), from["name"].as_str().filter(|n| !n.is_empty())) {
        (Some(id), name) if !text.starts_with('/') => format!("from {}@{} [{id}]: {text}", name.unwrap_or(id), from["node"].as_str().unwrap_or("")),
        _ => text.to_string(),
    }
}

impl Peer {
    /// Type one line into a session on this node, or hand it to `node`'s channel. reflection
    /// starts the line with channel's name, so the peer's own name goes after it. The answer says whether it was delivered.
    pub async fn deliver(ch: &Channels, call: &Call, to: &str, node: Option<&str>, text: &str, from: &Value) -> Result<Value, VerbError> {
        if let Some(node) = node.filter(|n| *n != ch.here) {
            let opts = CallOpts { node: Some(node.to_string()), timeout: Duration::from_secs(90) };
            return call.hub().call_with("channel", "deliver", json!({"to": to, "text": text, "from": from}), &opts).await.map_err(super::backend_error);
        }
        let to_arg = if awm_plugin_sdk::ids::SessionId::parse(to).is_ok() { json!({"id": to}) } else { json!({"name": to}) };
        let answer = backend(call, "reflection", "message", json!({"to": to_arg, "text": signed(text, from)}), None, 60).await?;
        let delivered = answer.get("ok").and_then(Value::as_bool) == Some(true);
        if delivered {
            let who = from["session"].as_str().unwrap_or("?");
            ch.transcripts.append(&log_name(who), 0, "guest", &format!("{}@{}", from["name"].as_str().unwrap_or(""), from["node"].as_str().unwrap_or("")), text);
        }
        Ok(json!({"delivered": delivered, "to": to, "node": ch.here, "answer": answer}))
    }
}

#[async_trait]
impl Kind for Peer {
    fn name(&self) -> &'static str {
        "peer"
    }

    fn about(&self) -> &'static str {
        "another agent session, named `<session id or name>@<node>`, on any node with an edge; its answer comes back as a line in your prompt."
    }

    fn actions(&self) -> &'static [Action] {
        ACTIONS
    }

    async fn owns(&self, _call: &Call, name: &str) -> bool {
        name.contains('@') || awm_plugin_sdk::ids::SessionId::parse(name).is_ok()
    }

    async fn list(&self, call: &Call) -> Vec<Value> {
        if call.level() < Level::Cooperative {
            return vec![];
        }
        let me = call.caller_session().unwrap_or_default().to_string();
        let sight = awm_sight::Sight::of(call);
        let mut rows = vec![];
        for node in call.hub().nodes_with("reflection") {
            let Ok(out) = backend(call, "reflection", "list_other", json!({}), Some(&node), 20).await else { continue };
            let out = sight.trim(out, "sessions");
            for s in out["sessions"].as_array().into_iter().flatten().filter(|s| s["session_id"].as_str().is_some_and(|id| id != me)) {
                let id = s["session_id"].as_str().unwrap_or("");
                let label = s["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(id);
                rows.push(json!({"name": format!("{label}@{node}"), "session": id, "node": node, "state": s["state"], "session_kind": s["kind"]}));
            }
        }
        rows
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        let name = ask.named()?.to_string();
        let (to, node) = target(&name, &self.ch.here);
        let me = awm_plugin_sdk::holders::caller(&ask.call, "a peer chat")?;
        match ask.verb.as_str() {
            "post" => {
                let text = ask.opt("text").ok_or_else(|| refuse("post message gives the `text`"))?;
                let from = json!({"session": me.session, "name": me.name, "node": me.node, "level": ask.call.level().as_str()});
                let out = Self::deliver(&self.ch, &ask.call, to, Some(node), &text, &from).await?;
                if out["delivered"] == json!(true) {
                    self.ch.transcripts.append(&log_name(to), 0, "host", &me.name, &text);
                }
                Ok(out)
            }
            "get" => {
                let path = self.ch.transcripts.path(&log_name(to));
                let log = std::fs::read_to_string(&path).unwrap_or_default();
                Ok(json!({"name": name, "log": log, "transcript": path}))
            }
            verb => Err(refuse(format!("a peer takes no {verb}; a peer is never seated"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_names_the_session_that_sent_it() {
        let from = json!({"session": "cc0a", "name": "lead/x", "node": "mizar"});
        assert_eq!(signed("hi", &from), "from lead/x@mizar [cc0a]: hi");
        assert_eq!(signed("/compact", &from), "/compact");
        assert_eq!(signed("a grant", &json!({"name": "operations", "node": "mizar"})), "a grant");
    }
}
