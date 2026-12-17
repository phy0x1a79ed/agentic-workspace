//! What cxh knows of each thread's state, kept from the server's notifications.
//!
//! The server pushes every change, so nothing polls. A thread this plugin never started, such as a
//! subagent's, is tracked too and simply never listed.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};
use tokio::sync::watch;

use crate::rpc::Notice;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    NotLoaded,
    Idle,
    Active,
    Error,
}

/// The longest live text kept for one item, and the most items kept per thread.
const DRAFT_BYTES: usize = 64 * 1024;
const DRAFTS: usize = 4;

/// Text an item is still being written with: the rollout does not hold the item yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub id: String,
    pub text: String,
}

/// A message sent while a turn runs, which the server holds until the turn ends.
#[derive(Debug, Clone, PartialEq)]
pub struct Queued {
    pub client_id: String,
    pub text: String,
    pub at: i64,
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
    /// The mode the server last reported, `plan` or `default`: a change in it is somebody's act.
    pub mode: Option<String>,
    /// The last plan the model proposed in plan mode.
    pub plan: Option<String>,
    pub drafts: Vec<Draft>,
    pub queued: Vec<Queued>,
}

impl Live {
    fn write(&mut self, id: &str, delta: &str) {
        let at = match self.drafts.iter().position(|d| d.id == id) {
            Some(at) => at,
            None => {
                if self.drafts.len() == DRAFTS {
                    self.drafts.remove(0);
                }
                self.drafts.push(Draft { id: id.into(), text: String::new() });
                self.drafts.len() - 1
            }
        };
        let text = &mut self.drafts[at].text;
        text.push_str(delta);
        if text.len() > DRAFT_BYTES {
            let from = (text.len() - DRAFT_BYTES..).find(|i| text.is_char_boundary(*i)).unwrap_or(text.len());
            text.drain(..from);
        }
    }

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
    /// The thread's settings changed, by awm or from a terminal. The record takes them. `mode` is
    /// set only when the server's mode went between plan and default.
    Settings { thread: String, model: Option<String>, effort: Option<String>, cwd: Option<String>, mode: Option<String> },
}

pub struct Tracker {
    map: Mutex<HashMap<String, Live>>,
    /// Counts the changes a reader of one thread may wait on: status, live text and the queue.
    news: watch::Sender<u64>,
}

impl Default for Tracker {
    fn default() -> Self {
        Self { map: Mutex::default(), news: watch::channel(0).0 }
    }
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
    pub fn news(&self) -> watch::Receiver<u64> {
        self.news.subscribe()
    }

    fn stir(&self) {
        self.news.send_modify(|n| *n += 1);
    }

    /// A message went into the server's queue.
    pub fn enqueued(&self, thread: &str, queued: Queued) {
        self.change(thread, |l| l.queued.push(queued));
        self.stir();
    }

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
        self.stir();
    }

    /// This connection started or resumed `thread`, so it is subscribed, with the status the server gave.
    pub fn attached(&self, thread: &str, status: &Value) {
        self.set_status(thread, status);
        self.change(thread, |l| l.subscribed = true);
    }

    /// This connection let `thread` go, by an unsubscribe or an archive.
    pub fn detached(&self, thread: &str) {
        self.set_status(thread, &json!({"type": "notLoaded"}));
        self.change(thread, |l| l.subscribed = false);
    }

    /// Forget everything: the connection to the server dropped, so no thread is known loaded.
    pub fn clear(&self) {
        lock(&self.map).clear();
        self.stir();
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
                self.detached(&t);
                None
            }
            ("turn/started", Some(t)) => {
                let turn = text(&p["turn"], "id");
                self.change(&t, |l| l.turn = turn);
                None
            }
            ("turn/completed", Some(t)) => {
                self.change(&t, |l| (l.turn, l.drafts) = (None, vec![]));
                self.stir();
                Some(Effect::TurnDone { thread: t })
            }
            ("item/agentMessage/delta", Some(t)) => {
                let (id, delta) = (text(p, "itemId")?, p["delta"].as_str()?);
                self.change(&t, |l| l.write(&id, delta));
                self.stir();
                None
            }
            ("thread/settings/updated", Some(t)) => {
                let s = &p["threadSettings"];
                let now = text(&s["collaborationMode"], "mode");
                let was = self.change(&t, |l| now.clone().map_or(l.mode.clone(), |m| l.mode.replace(m)));
                let mode = now.filter(|m| (was.as_deref() == Some("plan")) != (m == "plan"));
                Some(Effect::Settings { thread: t, model: text(s, "model"), effort: text(s, "effort"), cwd: text(s, "cwd"), mode })
            }
            ("item/completed", Some(t)) => {
                let item = &p["item"];
                let (id, client) = (text(item, "id"), text(item, "clientId"));
                let plan = (item["type"] == "plan").then(|| text(item, "text").filter(|t| !t.is_empty()));
                self.change(&t, |l| {
                    l.drafts.retain(|d| Some(&d.id) != id.as_ref());
                    l.queued.retain(|q| Some(&q.client_id) != client.as_ref());
                    if let Some(plan) = plan {
                        l.plan = plan;
                    }
                });
                self.stir();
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

    #[test]
    fn a_start_or_resume_subscribes_and_a_close_or_an_unsubscribe_does_not() {
        let t = Tracker::default();
        let held = |t: &Tracker| t.get("t1").map(|l| (l.loaded(), l.subscribed));
        t.attached("t1", &json!({"type": "idle"}));
        assert_eq!(held(&t), Some((true, true)));
        t.detached("t1");
        assert_eq!(held(&t), Some((false, false)));
    }

    const LIFE: &str = include_str!("../../../../docs/cxh/probes/codex/s3-plan-ask-life.jsonl");

    /// The thread's settings arrive whole, and a mode change shows in them.
    #[test]
    fn a_settings_update_carries_the_mode_the_thread_changed_to() {
        let t = Tracker::default();
        let modes: Vec<String> = notices(LIFE)
            .iter()
            .filter_map(|n| match t.apply(n) {
                Some(Effect::Settings { mode: Some(m), .. }) => Some(m),
                _ => None,
            })
            .collect();
        assert_eq!(modes, ["plan", "default"]);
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
