//! What the fork has asked its client and nobody has answered: an approval or a question, read off
//! its `events.mux` stream. A session with one pending is `waiting`, and the answer goes back by
//! the request's `rpcId`.

use std::sync::Mutex;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Approval { approval_id: String, tool: String, reason: String },
    Question { questions: Value },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub rpc_id: String,
    pub session: String,
    pub ask: Ask,
}

impl Pending {
    /// What the card says the session needs.
    pub fn needs(&self) -> String {
        match &self.ask {
            Ask::Approval { tool, reason, .. } => format!("approve {tool}: {reason}"),
            Ask::Question { questions } => {
                let first = questions.get(0).and_then(|q| q.get("question")).and_then(Value::as_str).unwrap_or("a question");
                format!("answer: {first}")
            }
        }
    }
}

#[derive(Default)]
pub struct Waiting(Mutex<Vec<Pending>>);

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

impl Waiting {
    /// Take one `events.mux` frame. True when the set of pending asks changed.
    pub fn apply(&self, frame: &Value) -> bool {
        if frame.get("type").and_then(Value::as_str) != Some("server-request") {
            return false;
        }
        let (Some(method), Some(payload)) = (frame.get("method").and_then(Value::as_str), frame.get("payload")) else { return false };
        let rpc_id = text(frame, "rpcId");
        let session = text(payload, "sessionId");
        let mut set = self.0.lock().unwrap();
        let before = set.len();
        match method {
            "approval/requested" => {
                let ask = Ask::Approval { approval_id: text(payload, "approvalId"), tool: text(payload, "toolName"), reason: text(payload, "reason") };
                set.retain(|p| p.rpc_id != rpc_id);
                set.push(Pending { rpc_id, session, ask });
                return true;
            }
            "question/requested" => {
                let ask = Ask::Question { questions: payload.get("questions").cloned().unwrap_or(Value::Null) };
                set.retain(|p| p.rpc_id != rpc_id);
                set.push(Pending { rpc_id, session, ask });
                return true;
            }
            "approval/resolved" => {
                let id = text(payload, "approvalId");
                set.retain(|p| !matches!(&p.ask, Ask::Approval { approval_id, .. } if *approval_id == id));
            }
            "question/resolved" => {
                let id = text(payload, "questionRpcId");
                set.retain(|p| p.rpc_id != id);
            }
            _ => {}
        }
        set.len() != before
    }

    /// The stream opened again: the fork replays what is still pending.
    pub fn reset(&self) {
        self.0.lock().unwrap().clear();
    }

    pub fn of(&self, session: &str) -> Vec<Pending> {
        self.0.lock().unwrap().iter().filter(|p| p.session == session).cloned().collect()
    }

    pub fn all(&self) -> Vec<Pending> {
        self.0.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::recorded;

    #[test]
    fn a_recorded_approval_and_question_are_pending_until_resolved() {
        let w = Waiting::default();
        let approval = recorded("approval/requested");
        let sid = approval["payload"]["sessionId"].as_str().unwrap().to_string();
        assert!(w.apply(&approval));
        assert!(w.apply(&recorded("question/requested")));
        let pending = w.of(&sid);
        assert_eq!(pending.len(), 2);
        assert!(pending[0].needs().starts_with("approve bash: escalate sandbox"), "{}", pending[0].needs());
        assert!(pending[1].needs().starts_with("answer: Plan mode is active"), "{}", pending[1].needs());
        assert!(w.apply(&recorded("approval/resolved")));
        assert!(w.apply(&recorded("question/resolved")));
        assert!(w.of(&sid).is_empty());
        assert!(!w.apply(&recorded("subscribed")));
    }
}
