//! What cxh knows of each thread's state, kept from the server's notifications.
//!
//! The server pushes every change, so nothing polls. A thread this plugin never started, such as a
//! subagent's, is tracked too and simply never listed.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::rpc::Notice;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    NotLoaded,
    Idle,
    Active,
    Error,
}

#[derive(Debug, Clone, Default)]
pub struct Live {
    pub status: Status,
    /// This connection holds a subscription to the thread. Codex unloads an idle thread about a
    /// minute after its last subscriber leaves, and a connection that has not resumed a thread is
    /// not one, so a loaded thread is not necessarily a subscribed one.
    pub subscribed: bool,
    /// A question or an approval holds the turn.
    pub waiting: bool,
    pub turn: Option<String>,
    /// `plan` or `default`.
    pub mode: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub cwd: Option<String>,
    /// The last plan the model proposed in plan mode.
    pub plan: Option<String>,
}

impl Live {
    pub fn loaded(&self) -> bool {
        self.status != Status::NotLoaded
    }

    /// The contract's `state`.
    pub fn state(&self) -> &'static str {
        match (self.status, self.waiting) {
            (Status::NotLoaded, _) => "stopped",
            (Status::Active, true) => "waiting",
            (Status::Active, false) => "busy",
            (Status::Idle, _) => "idle",
            (Status::Error, _) => "unknown",
        }
    }
}

/// What a notification asks the plugin to do beyond remembering it.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// The model's own todo list changed: `{id, subject, status}` rows for the board card.
    Todos { thread: String, items: Vec<Value> },
    Renamed { thread: String, name: String },
    /// A turn ended: an unpinned session lets go of its thread now, so the server can unload it.
    TurnDone { thread: String },
    /// The thread's collaboration mode went from plan to default: the person accepted the plan.
    LeftPlan { thread: String },
    /// The thread entered plan mode, by awm or from a terminal.
    EnteredPlan { thread: String },
}

#[derive(Default)]
pub struct Tracker {
    map: Mutex<HashMap<String, Live>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// A Codex plan step status as the board card names it.
fn card_status(step: &str) -> &'static str {
    match step {
        "completed" => "completed",
        "inProgress" => "in_progress",
        _ => "pending",
    }
}

impl Tracker {
    pub fn get(&self, thread: &str) -> Option<Live> {
        lock(&self.map).get(thread).cloned()
    }

    pub fn loaded_threads(&self) -> Vec<String> {
        lock(&self.map).iter().filter(|(_, l)| l.loaded()).map(|(t, _)| t.clone()).collect()
    }

    pub fn change<R>(&self, thread: &str, f: impl FnOnce(&mut Live) -> R) -> R {
        f(lock(&self.map).entry(thread.to_string()).or_default())
    }

    /// A thread's `status` object, from a notification or a `thread/read` answer.
    pub fn set_status(&self, thread: &str, status: &Value) {
        let kind = status.get("type").and_then(Value::as_str).unwrap_or("");
        let waiting = status
            .get("activeFlags")
            .and_then(Value::as_array)
            .is_some_and(|f| f.iter().any(|f| matches!(f.as_str(), Some("waitingOnUserInput" | "waitingOnApproval"))));
        self.change(thread, |l| {
            l.status = match kind {
                "idle" => Status::Idle,
                "active" => Status::Active,
                "systemError" => Status::Error,
                _ => Status::NotLoaded,
            };
            l.waiting = kind == "active" && waiting;
            if l.status != Status::Active {
                l.turn = None;
            }
        });
    }

    /// This connection now holds, or has dropped, its subscription to `thread`.
    pub fn set_subscribed(&self, thread: &str, subscribed: bool) {
        self.change(thread, |l| l.subscribed = subscribed);
    }

    /// Forget everything: the connection to the server dropped, so no thread is known loaded.
    pub fn clear(&self) {
        lock(&self.map).clear();
    }

    pub fn apply(&self, n: &Notice) -> Option<Effect> {
        let p = &n.params;
        let thread = text(p, "threadId");
        match (n.method.as_str(), thread) {
            ("thread/started", _) => {
                let id = text(&p["thread"], "id")?;
                self.set_status(&id, &p["thread"]["status"]);
                None
            }
            ("thread/status/changed", Some(t)) => {
                self.set_status(&t, &p["status"]);
                None
            }
            ("thread/closed" | "thread/archived", Some(t)) => {
                self.set_status(&t, &json!({"type": "notLoaded"}));
                self.set_subscribed(&t, false);
                None
            }
            ("turn/started", Some(t)) => {
                let turn = text(&p["turn"], "id");
                self.change(&t, |l| l.turn = turn);
                None
            }
            ("turn/completed", Some(t)) => {
                self.change(&t, |l| l.turn = None);
                Some(Effect::TurnDone { thread: t })
            }
            ("thread/settings/updated", Some(t)) => {
                let s = &p["threadSettings"];
                let was_plan = self.get(&t).is_some_and(|l| l.mode.as_deref() == Some("plan"));
                self.change(&t, |l| {
                    l.mode = s["collaborationMode"]["mode"].as_str().map(str::to_string).or(l.mode.take());
                    l.model = text(s, "model").or(l.model.take());
                    l.effort = text(s, "effort").or(l.effort.take());
                    l.cwd = text(s, "cwd").or(l.cwd.take());
                });
                match (was_plan, s["collaborationMode"]["mode"].as_str()) {
                    (true, Some("default")) => Some(Effect::LeftPlan { thread: t }),
                    (false, Some("plan")) => Some(Effect::EnteredPlan { thread: t }),
                    _ => None,
                }
            }
            ("item/completed", Some(t)) if p["item"]["type"] == "plan" => {
                let plan = text(&p["item"], "text").filter(|t| !t.is_empty());
                self.change(&t, |l| l.plan = plan);
                None
            }
            ("turn/plan/updated", Some(t)) => {
                let items = p["plan"]
                    .as_array()?
                    .iter()
                    .enumerate()
                    .map(|(i, s)| json!({"id": (i + 1).to_string(), "subject": s["step"], "status": card_status(s["status"].as_str().unwrap_or(""))}))
                    .collect();
                Some(Effect::Todos { thread: t, items })
            }
            ("thread/name/updated", Some(t)) => Some(Effect::Renamed { thread: t, name: text(p, "threadName")? }),
            _ => None,
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The server's messages in a recording, in order, as notices.
    pub fn notices(recording: &str) -> Vec<Notice> {
        recording
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|d| d["dir"] == "<")
            .filter_map(|d| {
                let m = &d["msg"];
                Some(Notice { method: m.get("method")?.as_str()?.to_string(), params: m["params"].clone() })
            })
            .collect()
    }

    const ASK: &str = include_str!("../../../../docs/cxh/probes/codex/s5-ask-approve-tui.jsonl");
    const PLAN: &str = include_str!("../../../../docs/cxh/probes/codex/s2-hooks-parallel.jsonl");

    #[test]
    fn a_question_or_an_approval_reads_as_waiting_and_a_finished_turn_as_idle() {
        let t = Tracker::default();
        let mut seen = vec![];
        for n in notices(ASK) {
            t.apply(&n);
            if n.method == "thread/status/changed" {
                let id = n.params["threadId"].as_str().unwrap();
                seen.push((id.to_string(), t.get(id).unwrap().state()));
            }
        }
        let plan_thread = "01a2836d-ab44-7441-9175-cb0ee199d9d2";
        let approval_thread = "01a2836d-c7de-74e0-a784-cfaba7ed1e9f";
        assert!(seen.contains(&(plan_thread.into(), "waiting")), "waitingOnUserInput: {seen:?}");
        assert!(seen.contains(&(approval_thread.into(), "waiting")), "waitingOnApproval: {seen:?}");
        for id in [plan_thread, approval_thread] {
            assert_eq!(t.get(id).unwrap().state(), "idle");
        }
        assert!(t.get(plan_thread).unwrap().plan.unwrap().starts_with("# Create a greeting file"));
    }

    const LIFE: &str = include_str!("../../../../docs/cxh/probes/codex/s3-plan-ask-life.jsonl");

    /// A thread that goes from plan to default mode is the person accepting the plan, and one that
    /// enters plan mode is seen from the terminal too. Nothing else is read as either.
    #[test]
    fn leaving_plan_mode_and_entering_it_are_seen_and_only_those() {
        let t = Tracker::default();
        let effects: Vec<Effect> = notices(LIFE).iter().filter_map(|n| t.apply(n)).collect();
        let kinds: Vec<&str> = effects
            .iter()
            .filter_map(|e| match e {
                Effect::EnteredPlan { .. } => Some("entered"),
                Effect::LeftPlan { .. } => Some("left"),
                _ => None,
            })
            .collect();
        assert_eq!(kinds, ["entered", "left"]);
    }

    #[test]
    fn update_plan_becomes_the_cards_todos_with_the_boards_status_words() {
        let t = Tracker::default();
        let todos: Vec<Effect> = notices(PLAN).iter().filter_map(|n| t.apply(n)).collect();
        let Some(Effect::Todos { items, .. }) = todos.first() else { panic!("no todos in {todos:?}") };
        assert_eq!(items[0], json!({"id": "1", "subject": "Run identity and workspace probe checks", "status": "in_progress"}));
        assert_eq!(items[1]["status"], "pending");
    }
}
