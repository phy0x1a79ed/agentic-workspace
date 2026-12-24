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

/// A message sent while a turn runs. The server holds it until the turn ends, or until a step ends and it is steered in.
#[derive(Debug, Clone, PartialEq)]
pub struct Queued {
    /// The server's id of the entry. Messages that go in together share it, and `client_id`.
    pub entry: String,
    pub client_id: String,
    pub text: String,
    pub at: i64,
    /// The running turn was handed a copy. An interrupt drops that copy, so the entry stays queued until the message shows.
    pub steered: bool,
}

/// The longest output kept for one command, and the most commands kept per thread.
const CMD_BYTES: usize = 256 * 1024;
const CMDS: usize = 40;

/// A command the thread ran. One that outlives its turn is background work.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cmd {
    pub item: String,
    pub process: Option<String>,
    pub command: String,
    pub cwd: String,
    pub started: i64,
    pub ended: Option<i64>,
    pub failed: bool,
    pub stopped: bool,
    pub background: bool,
    /// Bytes cut from the front of `out`, so an offset into the whole output stays valid.
    pub cut: usize,
    pub out: String,
}

impl Cmd {
    pub fn state(&self) -> &'static str {
        match (self.ended, self.stopped, self.failed) {
            (None, ..) => "running",
            (_, true, _) => "stopped",
            (_, _, true) => "failed",
            _ => "done",
        }
    }

    /// Where the whole output ends.
    pub fn end(&self) -> usize {
        self.cut + self.out.len()
    }

    fn write(&mut self, delta: &str) {
        self.out.push_str(delta);
        if self.out.len() > CMD_BYTES {
            let from = (self.out.len() - CMD_BYTES..).find(|i| self.out.is_char_boundary(*i)).unwrap_or(self.out.len());
            self.cut += from;
            self.out.drain(..from);
        }
    }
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
    /// The model's own todo list: `(step, state)` with the contract's state words.
    pub todos: Vec<(String, &'static str)>,
    pub cmds: Vec<Cmd>,
    /// How the last turn ended: `completed`, `interrupted` or `failed`.
    pub last_turn: Option<String>,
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

    pub fn cmd(&mut self, item: &str) -> Option<&mut Cmd> {
        self.cmds.iter_mut().find(|c| c.item == item)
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
    /// The agent proposed its plan with this text.
    Plan { thread: String, text: String },
    /// A message went into the conversation. `copy` is its entry when it was steered in and still waits in the server's queue.
    Said { thread: String, copy: Option<String> },
    /// A step of `turn` ended while messages wait.
    Step { thread: String, turn: String },
    /// The model's own todo list changed: `{id, subject, status}` rows for the board card.
    Todos { thread: String, items: Vec<Value> },
    Renamed { thread: String, name: String },
    /// A turn or the last background command ended: an unpinned session lets go of its thread now, so the server can unload it.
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

    /// The server's queue, read whole.
    pub fn recalled(&self, thread: &str, queued: Vec<Queued>) {
        self.change(thread, |l| l.queued = queued);
        self.stir();
    }

    /// An entry left the server's queue unsent.
    pub fn dequeued(&self, thread: &str, entry: &str) {
        self.change(thread, |l| l.queued.retain(|q| q.entry != entry));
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
                let how = text(&p["turn"], "status");
                self.change(&t, |l| {
                    (l.turn, l.drafts, l.last_turn) = (None, vec![], how);
                    l.cmds.iter_mut().filter(|c| c.ended.is_none()).for_each(|c| c.background = true);
                    l.queued.iter_mut().for_each(|q| q.steered = false);
                });
                self.stir();
                Some(Effect::TurnDone { thread: t })
            }
            // The server counts tokens once a model reply and the tools it called are done.
            ("thread/tokenUsage/updated", Some(t)) => {
                let turn = text(p, "turnId")?;
                self.get(&t).is_some_and(|l| l.queued.iter().any(|q| !q.steered)).then_some(Effect::Step { thread: t, turn })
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
            ("item/started", Some(t)) if p["item"]["type"] == "commandExecution" => {
                let item = &p["item"];
                let cmd = Cmd {
                    item: text(item, "id")?,
                    process: text(item, "processId"),
                    command: text(item, "command").unwrap_or_default(),
                    cwd: text(item, "cwd").unwrap_or_default(),
                    started: item["startedAtMs"].as_i64().or(p["startedAtMs"].as_i64()).unwrap_or(0),
                    ..Cmd::default()
                };
                self.change(&t, |l| {
                    if l.cmds.len() == CMDS {
                        l.cmds.remove(l.cmds.iter().position(|c| c.ended.is_some()).unwrap_or(0));
                    }
                    l.cmds.push(cmd);
                });
                None
            }
            ("item/commandExecution/outputDelta", Some(t)) => {
                let (id, delta) = (text(p, "itemId")?, p["delta"].as_str()?);
                self.change(&t, |l| l.cmd(&id).map(|c| c.write(delta)));
                self.stir();
                None
            }
            ("item/completed", Some(t)) => {
                let item = &p["item"];
                let (id, client) = (text(item, "id"), text(item, "clientId"));
                let at = item["completedAtMs"].as_i64().or(p["completedAtMs"].as_i64()).unwrap_or(0);
                let (kind, exit, status) = (text(item, "type"), item["exitCode"].as_i64(), text(item, "status"));
                let output = text(item, "aggregatedOutput");
                let (last_task, copy) = self.change(&t, |l| {
                    match kind.as_deref() {
                        Some("commandExecution") => {
                            let failed = status.is_some_and(|s| s != "completed") || exit.is_some_and(|c| c != 0);
                            if let Some(c) = id.as_deref().and_then(|id| l.cmd(id)) {
                                (c.ended, c.failed) = (Some(at), failed);
                                // The output before the command's first yield reaches no delta, so the whole is the truth.
                                if let Some(out) = output.filter(|o| o.len() > c.out.len() && o.ends_with(&c.out)) {
                                    (c.out, c.cut) = (String::new(), 0);
                                    c.write(&out);
                                }
                            }
                        }
                        _ => {}
                    }
                    l.drafts.retain(|d| Some(&d.id) != id.as_ref());
                    let copy = l.queued.iter().find(|q| q.steered && Some(&q.client_id) == client.as_ref()).map(|q| q.entry.clone());
                    l.queued.retain(|q| Some(&q.client_id) != client.as_ref());
                    (kind.as_deref() == Some("commandExecution") && l.status == Status::Idle && l.cmds.iter().all(|c| c.ended.is_some()), copy)
                });
                self.stir();
                match kind.as_deref() {
                    Some("plan") => text(item, "text").filter(|t| !t.trim().is_empty()).map(|text| Effect::Plan { thread: t, text }),
                    Some("userMessage") => Some(Effect::Said { thread: t, copy }),
                    _ => last_task.then_some(Effect::TurnDone { thread: t }),
                }
            }
            ("turn/plan/updated", Some(t)) => {
                let steps: Vec<(String, &'static str)> = p["plan"]
                    .as_array()?
                    .iter()
                    .map(|s| (text(s, "step").unwrap_or_default(), card_status(s["status"].as_str().unwrap_or(""))))
                    .collect();
                let items = steps.iter().enumerate().map(|(i, (step, status))| json!({"id": (i + 1).to_string(), "subject": step, "status": status})).collect();
                self.change(&t, |l| l.todos = steps);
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
        let (mut seen, mut plans) = (vec![], vec![]);
        for n in notices(ASK) {
            match t.apply(&n) {
                Some(Effect::Plan { thread, text }) => plans.push((thread, Some(text))),
                Some(Effect::Said { thread, .. }) => plans.push((thread, None)),
                _ => {}
            }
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
        let mut moves = plans.into_iter().filter(|(t, _)| t == plan_thread).map(|(_, text)| text).skip_while(Option::is_none);
        assert!(moves.next().unwrap().unwrap().starts_with("# Create a greeting file"));
        assert_eq!(moves.next(), Some(None), "the answer that followed ended the wait");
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
        let Some(Effect::Todos { items, .. }) = todos.iter().find(|e| matches!(e, Effect::Todos { .. })) else { panic!("no todos in {todos:?}") };
        assert_eq!(items[0], json!({"id": "1", "subject": "Run identity and workspace probe checks", "status": "in_progress"}));
        assert_eq!(items[1]["status"], "pending");
    }
}
