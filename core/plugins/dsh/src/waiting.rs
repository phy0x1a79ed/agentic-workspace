//! What the fork has asked its client and nobody has answered: an approval or a question, read off
//! its `events.mux` stream. A session with one pending is `waiting`, and the answer goes back by
//! the request's `rpcId`.

use std::sync::Mutex;

use serde_json::Value;

use crate::sessions::now_ms;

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
    /// Epoch ms when dsh first saw the ask.
    pub at: i64,
}

/// A question the fork marked `plan-review`: the plan, and the two labels that answer it.
#[derive(Debug, Clone, PartialEq)]
pub struct Review {
    pub question_id: String,
    pub plan: String,
    pub approve: String,
    pub decline: Option<String>,
}

impl Pending {
    /// The plan this ask puts up for review, when it is a plan review. The fork's plan panel
    /// claims only a single binary question, and so does this.
    pub fn review(&self) -> Option<Review> {
        let Ask::Question { questions } = &self.ask else { return None };
        let [q] = questions.as_array()?.as_slice() else { return None };
        let approve = q.pointer("/intent/approve")?.as_str()?;
        if q.pointer("/intent/kind")? != "plan-review" || q["multiSelect"] == true {
            return None;
        }
        let labels: Vec<&str> = q["options"].as_array()?.iter().filter_map(|o| o["label"].as_str()).collect();
        let decline = labels.iter().find(|l| **l != approve).map(|l| l.to_string());
        if !labels.contains(&approve) || labels.len() > 2 {
            return None;
        }
        Some(Review { question_id: q["id"].as_str()?.to_string(), plan: q["detail"].as_str()?.to_string(), approve: approve.to_string(), decline })
    }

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
            "approval/requested" | "question/requested" => {
                let ask = if method == "approval/requested" {
                    Ask::Approval { approval_id: text(payload, "approvalId"), tool: text(payload, "toolName"), reason: text(payload, "reason") }
                } else {
                    Ask::Question { questions: payload.get("questions").cloned().unwrap_or(Value::Null) }
                };
                set.retain(|p| p.rpc_id != rpc_id);
                set.push(Pending { rpc_id, session, ask, at: now_ms() });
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

    fn plan_question(extra: Value) -> Value {
        let mut q = serde_json::json!({"id": "plan-review", "question": "Approve this plan and leave plan mode?", "detail": "# P\nstep",
            "options": [{"label": "Approve"}, {"label": "Keep planning"}], "intent": {"kind": "plan-review", "approve": "Approve"}});
        q.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::json!({"type": "server-request", "rpcId": "r1", "method": "question/requested", "payload": {"sessionId": "s1", "questions": [q]}})
    }

    #[test]
    fn only_a_single_binary_plan_review_question_reads_as_a_plan() {
        let w = Waiting::default();
        w.apply(&plan_question(serde_json::json!({})));
        let review = w.of("s1")[0].review().unwrap();
        assert_eq!((review.plan.as_str(), review.approve.as_str(), review.decline.as_deref()), ("# P\nstep", "Approve", Some("Keep planning")));
        for odd in [serde_json::json!({"multiSelect": true}), serde_json::json!({"intent": {"kind": "other", "approve": "Approve"}}), serde_json::json!({"detail": null})] {
            let w = Waiting::default();
            w.apply(&plan_question(odd));
            assert!(w.of("s1")[0].review().is_none());
        }
        assert!(Waiting::default().of("s1").is_empty());
    }
}
