//! The fleet's sessions: what each harness of each node lists, kept as last seen, and the push when it changes.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_plugin_sdk::{Hub, SupervisedSubscription};
use futures_util::future::join_all;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::Notify;

use crate::fleet::{self, Fleet, Harness};
use crate::notes::label;
use crate::util::{cut, lock, text};

/// How long one node may take before its last good rows stand in for it.
const NODE_TIMEOUT: Duration = Duration::from_secs(5);
const TEXT_MAX: usize = 240;
const REFLECTION: &str = "reflection";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    Idle,
    Busy,
    Waiting,
    Stopped,
    Unknown,
}

impl RunState {
    /// Claude Code keeps the last turn's `state` while a new turn runs, and `tempo` says so.
    fn of(row: &Value) -> RunState {
        if row.get("alive") == Some(&Value::Bool(false)) {
            return RunState::Stopped;
        }
        if text(row, "tempo").as_deref() == Some("active") {
            return RunState::Busy;
        }
        match text(row, "state").as_deref().unwrap_or_default() {
            "working" | "busy" | "running" | "active" => RunState::Busy,
            "idle" | "done" => RunState::Idle,
            "blocked" | "waiting" => RunState::Waiting,
            "stopped" | "exited" | "retired" => RunState::Stopped,
            _ => RunState::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Session {
    pub id: String,
    pub node: String,
    pub platform: &'static str,
    pub name: String,
    pub project: Option<String>,
    pub scope: Option<String>,
    /// The folder the session works in.
    pub cwd: Option<String>,
    pub state: RunState,
    pub needs: Option<String>,
    pub detail: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub parent: Option<String>,
    pub started_at: Option<i64>,
    pub active_at: Option<i64>,
    pub private: bool,
    pub plan_mode: bool,
    pub open: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NodeStatus {
    pub node: String,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    pub sessions: Vec<Session>,
    pub nodes: Vec<NodeStatus>,
}

/// Claude Code, Codex and DeepSeek. The tool of each is `harness-<platform>`.
pub const PLATFORMS: [&str; 3] = ["cc", "cx", "ds"];

/// The platform of an R9 session id, from its two-letter prefix.
pub fn platform_of(id: &str) -> Option<&'static str> {
    let canonical = awm_plugin_sdk::ids::SessionId::checked(id)?;
    PLATFORMS.into_iter().find(|p| canonical.starts_with(p))
}

fn epoch_ms(row: &Value, key: &str) -> Option<i64> {
    match row.get(key)? {
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp_millis()),
        Value::Number(n) => n.as_f64().map(|secs| (secs * 1000.0) as i64),
        _ => None,
    }
}

/// One row of a harness's `list` as a Session. The warm pool's spare sessions and rows with no usable id give None.
pub fn session_of(node: &str, row: &Value) -> Option<Session> {
    if text(row, "pool").as_deref() == Some("spare") {
        return None;
    }
    let id = text(row, "session_id")?;
    let platform = platform_of(&id)?;
    let state = RunState::of(row);
    let given = row.get("open").filter(|o| o.get("kind").is_some() && o.get("value").is_some()).cloned();
    // A session still in the lobby, or in any folder of no project, shows where its shell works.
    let place = if text(row, "project").is_some() { row } else { row.get("worked_in").unwrap_or(row) };
    let open = given.or_else(|| text(row, "link").map(|link| json!({"kind": "url", "value": link})));
    Some(Session {
        name: text(row, "name").map(|t| label(&t)).filter(|t| !t.is_empty()).unwrap_or_else(|| id.clone()),
        node: node.into(),
        project: text(place, "project"),
        scope: text(place, "scope"),
        cwd: text(row, "cwd"),
        needs: (state == RunState::Waiting).then(|| text(row, "needs")).flatten().map(|t| cut(&label(&t), TEXT_MAX)),
        detail: text(row, "detail").map(|t| cut(&label(&t), TEXT_MAX)),
        model: text(row, "model"),
        effort: text(row, "effort"),
        parent: text(row, "parent"),
        started_at: epoch_ms(row, "started_at"),
        active_at: epoch_ms(row, "active_at"),
        private: row.get("private").and_then(Value::as_bool).unwrap_or(false),
        plan_mode: row.get("plan_mode").and_then(Value::as_bool).unwrap_or(false),
        id,
        platform,
        state,
        open,
    })
}

struct Rows {
    rows: Vec<Session>,
    ok: bool,
    error: Option<String>,
}

/// The last answer of each harness, and what wakes the refresh loop early.
pub struct Sessions {
    fleet: Arc<dyn Fleet>,
    /// By node and harness tool.
    harnesses: Mutex<BTreeMap<(String, String), Rows>>,
    /// Fired by a node's session events, so a change shows without waiting for the next poll.
    pub wake: Arc<Notify>,
    watchers: Mutex<BTreeMap<String, SupervisedSubscription>>,
    /// Where the node's session events come from, when there is a mesh.
    hub: Option<Hub>,
    refreshed: Mutex<Option<tokio::time::Instant>>,
}

impl Sessions {
    pub fn new(fleet: Arc<dyn Fleet>, hub: Option<Hub>) -> Sessions {
        Sessions { fleet, harnesses: Mutex::default(), wake: Arc::default(), watchers: Mutex::default(), hub, refreshed: Mutex::default() }
    }

    /// The snapshot, asked for again first when it is older than `max_age`.
    pub async fn current(&self, max_age: Duration) -> Snapshot {
        let last = *lock(&self.refreshed);
        if last.is_none_or(|at| at.elapsed() > max_age) {
            self.refresh().await;
        }
        self.snapshot()
    }

    async fn ask(&self, h: &Harness) -> Result<Vec<Session>, String> {
        let answer = fleet::ask(self.fleet.as_ref(), &h.tool, "list", json!({}), &h.node, NODE_TIMEOUT).await?;
        let rows = answer.get("sessions").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        Ok(rows.iter().filter_map(|r| session_of(&h.node, r)).collect())
    }

    /// Ask every reachable harness at once. One that fails keeps its last rows, marked not ok.
    /// Returns whether the snapshot changed.
    pub async fn refresh(&self) -> bool {
        let listed = self.fleet.harnesses();
        let before = self.snapshot();
        let asks = listed.iter().map(|h| async move {
            let answer = if h.up { self.ask(h).await } else { Err("not reachable now".to_string()) };
            ((h.node.clone(), h.tool.clone()), answer)
        });
        let answers = join_all(asks).await;
        let mut kept = lock(&self.harnesses);
        kept.retain(|key, _| answers.iter().any(|(k, _)| k == key));
        for (key, answer) in answers {
            let slot = kept.entry(key).or_insert(Rows { rows: vec![], ok: false, error: None });
            match answer {
                Ok(rows) => *slot = Rows { rows, ok: true, error: None },
                Err(error) => (slot.ok, slot.error) = (false, Some(error)),
            }
        }
        drop(kept);
        *lock(&self.refreshed) = Some(tokio::time::Instant::now());
        self.snapshot() != before
    }

    /// Session `id` of `node`, as last listed.
    pub fn get(&self, node: &str, id: &str) -> Option<Session> {
        lock(&self.harnesses).iter().filter(|((n, _), _)| n == node).find_map(|(_, h)| h.rows.iter().find(|s| s.id == id).cloned())
    }

    pub fn snapshot(&self) -> Snapshot {
        let kept = lock(&self.harnesses);
        let mut sessions: Vec<Session> = kept.values().flat_map(|h| h.rows.iter().cloned()).collect();
        sessions.sort_by(|a, b| (&a.node, &a.id).cmp(&(&b.node, &b.id)));
        let mut nodes: BTreeMap<&String, NodeStatus> = BTreeMap::new();
        for ((node, tool), h) in kept.iter() {
            let status = nodes.entry(node).or_insert_with(|| NodeStatus { node: node.clone(), ok: true, error: None });
            if let Some(error) = &h.error {
                (status.ok, status.error) = (false, Some(format!("{tool}: {error}")));
            }
        }
        Snapshot { sessions, nodes: nodes.into_values().collect() }
    }

    /// The nodes that run a harness, which are the nodes a page may name.
    pub fn known_nodes(&self) -> Vec<String> {
        self.nodes(|_| true)
    }

    fn nodes(&self, want: impl Fn(&Harness) -> bool) -> Vec<String> {
        let mut nodes: Vec<String> = self.fleet.harnesses().into_iter().filter(want).map(|h| h.node).collect();
        nodes.sort();
        nodes.dedup();
        nodes
    }

    /// Keep one subscription to each reachable node's session events, and drop those of nodes that left.
    pub fn watch_events(&self) {
        let Some(hub) = &self.hub else { return };
        let up = self.nodes(|h| h.up);
        let mut watchers = lock(&self.watchers);
        watchers.retain(|node, sub| {
            let keep = up.contains(node);
            if !keep {
                sub.abort();
            }
            keep
        });
        let missing: Vec<String> = up.into_iter().filter(|n| !watchers.contains_key(n)).collect();
        for node in missing {
            let (connect_hub, on) = (hub.clone(), node.clone());
            let wake = self.wake.clone();
            let sub = SupervisedSubscription::spawn(
                &format!("houston sessions {node}"),
                Default::default(),
                move || {
                    let (hub, on) = (connect_hub.clone(), on.clone());
                    async move { hub.subscribe(REFLECTION, "sessions", Some(&on)).await }
                },
                move |_event| {
                    let wake = wake.clone();
                    async move {
                        wake.notify_one();
                        Ok(())
                    }
                },
            );
            watchers.insert(node, sub);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::tests::Fake;

    const CC: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";

    #[test]
    fn a_row_becomes_a_session_and_a_spare_is_dropped() {
        let row = json!({"session_id": CC, "name": "worker", "state": "blocked", "needs": "waiting on you.", "detail": "d", "project": "p", "scope": "s/t",
            "started_at": "2026-12-03T04:46:01+00:00", "active_at": "2026-12-12T10:33:48.159Z", "private": true, "parent": null, "pool": null,
            "open": {"kind": "url", "value": "https://x.test/1"}});
        let s = session_of("mizar", &row).unwrap();
        assert_eq!((s.platform, s.state, s.private), ("cc", RunState::Waiting, true));
        assert_eq!((s.needs.as_deref(), s.started_at, s.active_at), (Some("waiting on you."), Some(1_796_273_161_000), Some(1_797_071_628_159)));
        assert_eq!(s.open.unwrap()["kind"], "url");
        assert!(session_of("mizar", &json!({"session_id": CC, "pool": "spare"})).is_none());
        assert!(session_of("mizar", &json!({"session_id": "not-an-id"})).is_none());
        let running = session_of("mizar", &json!({"session_id": CC, "state": "working", "needs": "ignored"})).unwrap();
        assert_eq!((running.state, running.needs, running.name.as_str()), (RunState::Busy, None, CC));
        let placed = |extra: Value| {
            let mut row = json!({"session_id": CC, "worked_in": {"project": "seen", "scope": "a/b"}});
            row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let s = session_of("mizar", &row).unwrap();
            (s.project, s.scope)
        };
        assert_eq!(placed(json!({"project": null})), (Some("seen".into()), Some("a/b".into())), "a lobby session shows where it works");
        assert_eq!(placed(json!({"project": "p", "scope": null})), (Some("p".into()), None), "its own place wins whole");
        for (state, tempo, alive, want) in [("blocked", "active", true, RunState::Busy), ("done", "idle", true, RunState::Idle), ("working", "idle", false, RunState::Stopped)] {
            let row = json!({"session_id": CC, "state": state, "tempo": tempo, "alive": alive});
            assert_eq!(session_of("mizar", &row).unwrap().state, want, "{state} {tempo} {alive}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_node_neither_delays_the_others_nor_loses_its_last_rows() {
        let fake = Fake::new(&[("a", true), ("slow", true), ("asleep", false)]);
        fake.say("a", "list", json!({"ok": true, "sessions": [{"session_id": CC, "state": "idle"}]}));
        fake.say("slow", "list", json!({"ok": true, "sessions": [{"session_id": "cc11111111111111111111111111111111", "state": "idle"}]}));
        let sessions = Sessions::new(fake.clone(), None);
        assert!(sessions.refresh().await);
        assert_eq!(sessions.snapshot().sessions.len(), 2);
        fake.stall("slow", Duration::from_secs(600));
        let started = tokio::time::Instant::now();
        assert!(sessions.refresh().await);
        assert_eq!(started.elapsed(), NODE_TIMEOUT);
        let seen = sessions.snapshot();
        assert_eq!(seen.sessions.len(), 2, "the slow node's last rows stay");
        let status: Vec<(&str, bool)> = seen.nodes.iter().map(|n| (n.node.as_str(), n.ok)).collect();
        assert_eq!(status, [("a", true), ("asleep", false), ("slow", false)]);
        assert!(!sessions.refresh().await, "nothing changed");
    }
}
