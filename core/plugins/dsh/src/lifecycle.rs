//! Reports each fork session's start, stop and rename to reflection `harness_event`, by diffing
//! `session.list` against what dsh last saw whenever the fork's `events.mux` stream or a verb's
//! own listing shows the set may have changed. Nothing polls.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_plugin_sdk::{CallOpts, Hub};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

use crate::feed::Feed;
use crate::fork::Fork;
use crate::records::{Phase, Records};
use crate::sessions::{list_all, r9, row};
use crate::supervisor::listening;
use crate::waiting::Waiting;

/// How long one `harness_event` call may take.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// What `session_kind` says of every fork session.
pub const SESSION_KIND: &str = "web";

/// The `session/<what>` stream frames that can add, drop or retitle a session.
const SET_CHANGES: [&str; 12] =
    ["subscribed", "created", "deleted", "removed", "renamed", "title", "archived", "unarchived", "forked", "list", "changed", "closed"];

/// reflection as the session events reach it: the hub in dsh, a fake in a test.
pub trait Reflection: Send + Sync + 'static {
    fn harness_event(&self, event: Value) -> impl Future<Output = Result<Value, String>> + Send;
}

/// reflection through the gateway.
pub struct HubReflection(pub Hub);

impl Reflection for HubReflection {
    async fn harness_event(&self, event: Value) -> Result<Value, String> {
        let opts = CallOpts { timeout: SEND_TIMEOUT, ..CallOpts::default() };
        self.0.call_with("reflection", "harness_event", event, &opts).await.map_err(|e| e.to_string())
    }
}

/// Sends each event in order. A failed send is dropped, never spooled or retried: a lifecycle
/// kind is not a ticket.
pub async fn report<R: Reflection>(r: R, mut events: mpsc::UnboundedReceiver<Value>) {
    while let Some(ev) = events.recv().await {
        let kind = ev.get("kind").and_then(Value::as_str).unwrap_or_default().to_string();
        let failed = match r.harness_event(ev).await {
            Ok(answer) if answer.get("ok") == Some(&json!(false)) => Some(answer.to_string()),
            Ok(_) => None,
            Err(e) => Some(e),
        };
        if let Some(why) = failed {
            tracing::debug!("dsh: session event {kind} dropped: {why}");
        }
    }
}

/// The event names a stream frame carries, at its top level, in `payload` and in `value`.
fn frame_names(frame: &Value) -> impl Iterator<Item = (&str, Option<&str>)> {
    [Some(frame), frame.get("payload"), frame.get("value")].into_iter().flatten().flat_map(|level| {
        let key = level.get("key").and_then(Value::as_str);
        ["type", "method", "event"].into_iter().filter_map(move |k| level.get(k).and_then(Value::as_str).map(|n| (n, key)))
    })
}

/// Whether a stream frame can add, drop or retitle a session, or move its plan mode. A turn's own
/// traffic cannot, and diffing on each of its chunks would list the sessions once per token.
pub fn can_change_the_set(frame: &Value) -> bool {
    frame_names(frame).any(|(name, key)| {
        if name == "session/projection" {
            return matches!(key, Some("title" | "plan"));
        }
        if name.starts_with("alpha-session/") {
            return true;
        }
        name.strip_prefix("session/").or_else(|| name.strip_prefix("session.")).is_some_and(|what| SET_CHANGES.contains(&what))
    })
}

/// What dsh last saw of a live session.
#[derive(Clone)]
pub struct Seen {
    pub name: Value,
    pub cwd: Value,
    pub parent: Value,
    pub fork_id: Value,
    state: String,
    needs: Value,
}

#[derive(Default)]
struct State {
    /// None until the first listing, which is read silently.
    seen: Option<BTreeMap<String, Seen>>,
    /// The ticket of the newest listing applied: an older one finishing late is stale.
    applied: u64,
}

/// What dsh last saw of the fork's sessions, and the wakeups that make it look again.
pub struct Lifecycle {
    state: Mutex<State>,
    tickets: AtomicU64,
    out: mpsc::UnboundedSender<Value>,
    kick: Notify,
    dirty: Notify,
    records: Arc<Records>,
    waiting: Arc<Waiting>,
    /// What the stream says of each session beyond its history.
    pub feed: Feed,
    home: PathBuf,
}

fn event(kind: &str, session_id: &str, s: &Seen) -> Value {
    json!({"kind": kind, "session_id": session_id, "name": s.name, "cwd": s.cwd, "session_kind": SESSION_KIND})
}

/// What a card calls each state of the fork's.
fn card_state(state: &str) -> &'static str {
    match state {
        "busy" => "working",
        "waiting" => "blocked",
        _ => "done",
    }
}

impl Lifecycle {
    /// A lifecycle and the events it emits, for [`report`] to send.
    pub fn new(records: Arc<Records>, waiting: Arc<Waiting>, home: PathBuf) -> (Arc<Self>, mpsc::UnboundedReceiver<Value>) {
        let (out, rx) = mpsc::unbounded_channel();
        let lc = Self { state: Mutex::default(), tickets: AtomicU64::new(0), out, kick: Notify::new(), dirty: Notify::new(), records, waiting, feed: Feed::default(), home };
        (Arc::new(lc), rx)
    }

    /// A session was retired: look again, so it is reported stopped.
    pub fn retired(&self) {
        self.dirty.notify_one();
    }

    /// The live session `session_id` as last seen, None when it is not live or not yet seen.
    pub fn seen(&self, session_id: &str) -> Option<Seen> {
        self.state.lock().unwrap().seen.as_ref()?.get(session_id).cloned()
    }

    /// One frame of the fork's stream. A compaction's end makes the next prompt carry the
    /// context again, and a frame that changes the set, a turn or a pending ask makes dsh look.
    pub fn frame(&self, frame: &Value) {
        let waiting_changed = self.waiting.apply(frame);
        self.feed.apply(frame);
        let event = (frame.get("method").and_then(Value::as_str) == Some("session/event"))
            .then(|| frame.pointer("/payload/event/type").and_then(Value::as_str))
            .flatten();
        if event == Some("compaction/end") {
            if let Some(fork_id) = frame.pointer("/payload/sessionId").and_then(Value::as_str) {
                if let Some(sid) = r9(fork_id) {
                    self.records.update(&sid, fork_id, |rec| rec.due = Some("compact".into()));
                }
            }
        }
        if waiting_changed || matches!(event, Some("turn/start" | "turn/end")) || can_change_the_set(frame) {
            self.dirty.notify_one();
        }
    }

    /// Taken before a listing starts, so listings apply in the order they began.
    pub fn ticket(&self) -> u64 {
        self.tickets.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// A verb's full `session.list`: diff it, and since the fork answered, reopen the stream if
    /// it is closed.
    pub fn listed(&self, ticket: u64, items: &[Value]) {
        self.observe(ticket, items);
        self.kick();
    }

    /// The fork is up, or may be: reopen the stream if it is closed.
    pub fn kick(&self) {
        self.kick.notify_one();
    }

    fn emit(&self, kind: &str, session_id: &str, s: &Seen) {
        let mut ev = event(kind, session_id, s);
        if kind == "state" {
            ev["state"] = json!(card_state(&s.state));
            if s.state == "waiting" {
                ev["needs"] = s.needs.clone();
            }
        }
        if kind == "stopped" && self.records.get(session_id).is_some_and(|r| r.phase == Some(Phase::Retired)) {
            ev["retired"] = json!(true);
        }
        let _ = self.out.send(ev);
    }

    fn observe(&self, ticket: u64, items: &[Value]) {
        let now: BTreeMap<String, Seen> = items
            .iter()
            .filter_map(|item| {
                let rec = r9(item.get("sessionId")?.as_str()?).and_then(|s| self.records.get(&s));
                row(item, rec.as_ref(), &self.waiting, &self.home)
            })
            .filter(|r| r["live"] == true)
            .filter_map(|r| {
                let sid = r["session_id"].as_str()?.to_string();
                let state = r["state"].as_str().unwrap_or("idle").to_string();
                Some((sid, Seen { name: r["name"].clone(), cwd: r["cwd"].clone(), parent: r["parent"].clone(), fork_id: r["fork_session_id"].clone(), state, needs: r["needs"].clone() }))
            })
            .collect();
        let mut st = self.state.lock().unwrap();
        if ticket < st.applied {
            return;
        }
        st.applied = ticket;
        let Some(before) = st.seen.replace(now.clone()) else { return };
        for (sid, s) in &now {
            match before.get(sid) {
                None => self.emit("started", sid, s),
                Some(b) if b.name != s.name => self.emit("renamed", sid, s),
                Some(b) if b.state != s.state => self.emit("state", sid, s),
                Some(_) => {}
            }
        }
        for (sid, b) in before.iter().filter(|(sid, _)| !now.contains_key(*sid)) {
            self.emit("stopped", sid, b);
        }
    }

    /// The fork is down: each session it last showed stops, once.
    fn down(&self, ticket: u64) {
        let mut st = self.state.lock().unwrap();
        if ticket < st.applied {
            return;
        }
        st.applied = ticket;
        if let Some(seen) = st.seen.as_mut() {
            for (sid, s) in std::mem::take(seen) {
                self.emit("stopped", &sid, &s);
            }
        }
    }

    /// List and diff. A listing that fails while nothing listens on the fork's port is the fork
    /// going down.
    async fn refresh(&self, fork: &Fork) {
        let ticket = self.ticket();
        match list_all(fork).await {
            Ok(items) => self.observe(ticket, &items),
            Err(e) if !listening(fork.port).await => {
                tracing::debug!("dsh: session events: the fork is down: {e}");
                self.down(ticket);
            }
            Err(e) => tracing::debug!("dsh: session events: the fork did not list its sessions: {e}"),
        }
    }
}

/// Follow the fork's `events.mux` stream for as long as dsh runs, diffing on each open, on each
/// frame that can change the set, and on each close. A closed stream opens again on a kick.
pub async fn follow(lc: Arc<Lifecycle>, fork: Fork) {
    let (differ, at) = (lc.clone(), fork.clone());
    tokio::spawn(async move {
        loop {
            differ.dirty.notified().await;
            differ.refresh(&at).await;
        }
    });
    let url = format!("ws://127.0.0.1:{}/api/events.mux", fork.port);
    loop {
        let mut req = url.as_str().into_client_request().expect("a loopback URL is a request");
        if let Ok(token) = fork.token.parse() {
            req.headers_mut().insert(crate::fork::TOKEN_HEADER, token);
        }
        match tokio_tungstenite::connect_async(req).await {
            Ok((mut ws, _)) => {
                lc.feed.reset();
                lc.refresh(&fork).await;
                while let Some(Ok(msg)) = ws.next().await {
                    match msg {
                        Message::Text(text) => {
                            if let Ok(v) = serde_json::from_str::<Value>(text.as_str()) {
                                lc.frame(&v);
                            }
                        }
                        Message::Close(_) => break,
                        _ => {}
                    }
                }
                lc.waiting.reset();
                lc.refresh(&fork).await;
            }
            Err(e) => {
                tracing::debug!("dsh: session events: events.mux did not open: {e}");
                lc.refresh(&fork).await;
            }
        }
        lc.kick.notified().await;
    }
}

/// Start sending session events to `reflection` and following the fork's stream.
pub fn spawn<R: Reflection>(lc: Arc<Lifecycle>, events: mpsc::UnboundedReceiver<Value>, fork: Fork, reflection: R) {
    tokio::spawn(report(reflection, events));
    tokio::spawn(follow(lc, fork));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork::stub::{self, Down, Stub};
    use crate::fixtures::{recorded, FORK, R9};
    use std::time::Instant;

    fn lifecycle(dir: &std::path::Path) -> (Arc<Lifecycle>, mpsc::UnboundedReceiver<Value>) {
        Lifecycle::new(Arc::new(Records::new(dir.join("sessions"))), Arc::new(Waiting::default()), dir.to_path_buf())
    }

    fn titled(id: &str, title: Option<&str>, cwd: &str) -> Value {
        json!({"sessionId": id, "running": true, "cwd": cwd, "projections": {"values": {"title": title}}})
    }

    fn default_items() -> Vec<Value> {
        vec![titled(FORK, Some("web"), "/w/projects/awm/redux-harness"), json!({"sessionId": "odd-id", "running": true})]
    }

    const OTHER_FORK: &str = "session-11111111-1111-4111-8111-111111111111";
    const OTHER_R9: &str = "ds11111111111141118111111111111111";

    #[derive(Default)]
    struct Inner {
        failing: bool,
        sent: Vec<Value>,
    }

    #[derive(Clone, Default)]
    struct FakeReflection(Arc<Mutex<Inner>>);

    impl FakeReflection {
        fn set(&self, f: impl FnOnce(&mut Inner)) {
            f(&mut self.0.lock().unwrap());
        }
        fn sent(&self) -> Vec<Value> {
            self.0.lock().unwrap().sent.clone()
        }
    }

    impl Reflection for FakeReflection {
        async fn harness_event(&self, event: Value) -> Result<Value, String> {
            let mut g = self.0.lock().unwrap();
            g.sent.push(event);
            if g.failing {
                Err("reflection is down".into())
            } else {
                Ok(json!({"ok": true}))
            }
        }
    }

    struct World {
        stub: Stub,
        down: Down,
        port: u16,
        lc: Arc<Lifecycle>,
        reflection: FakeReflection,
        _dir: tempfile::TempDir,
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    impl World {
        async fn new(reflection: FakeReflection) -> Self {
            let stub = Stub::default();
            stub.with(|g| g.items = default_items());
            let (port, down) = stub::serve_until(stub.clone()).await;
            let dir = tempfile::tempdir().unwrap();
            let (lc, rx) = lifecycle(dir.path());
            spawn(lc.clone(), rx, Fork::new(port, crate::fork::stub::TOKEN), reflection.clone());
            let w = World { stub, down, port, lc, reflection, _dir: dir };
            w.until_open().await;
            w
        }

        /// Wait until the stream is open and its opening diff has listed.
        async fn until_open(&self) {
            until("the stream to open and list", || self.stub.sockets() == 1 && self.lc.state.lock().unwrap().applied >= 1).await;
        }

        /// Push `frame` and wait for the diff it causes.
        async fn push(&self, frame: Value) {
            let lists = self.stub.count("session.list");
            self.stub.push(frame);
            until("the diff", || self.stub.count("session.list") > lists).await;
            let ticket = self.lc.tickets.load(Ordering::SeqCst);
            until("the diff to apply", || self.lc.state.lock().unwrap().applied >= ticket).await;
        }

        async fn until_sent(&self, n: usize) {
            until(&format!("{n} sent"), || self.reflection.sent().len() >= n).await;
        }

        /// A verb's own full listing, which Sessions hands to the diff.
        async fn list(&self) -> Result<(), crate::fork::ForkError> {
            let ticket = self.lc.ticket();
            let items = list_all(&Fork::new(self.port, crate::fork::stub::TOKEN)).await?;
            self.lc.listed(ticket, &items);
            Ok(())
        }
    }

    fn kinds(events: &[Value]) -> Vec<&str> {
        events.iter().map(|e| e["kind"].as_str().unwrap()).collect()
    }

    fn created() -> Value {
        json!({"type": "server-request", "method": "session/subscribed", "payload": {"type": "session/subscribed", "sessionId": OTHER_FORK, "lastSeq": 0}})
    }

    #[tokio::test]
    async fn the_set_at_boot_and_an_old_conversation_send_nothing() {
        let w = World::new(FakeReflection::default()).await;
        let mut old = titled(OTHER_FORK, Some("old"), "/w");
        old["running"] = json!(false);
        w.stub.with(|g| g.items.push(old));
        w.push(created()).await;
        w.list().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(w.reflection.sent().is_empty(), "{:?}", w.reflection.sent());
    }

    #[tokio::test]
    async fn a_created_session_is_started_with_the_event_body() {
        let w = World::new(FakeReflection::default()).await;
        w.stub.with(|g| g.items.push(titled(OTHER_FORK, Some("fresh"), "/w/projects/p/s")));
        w.push(created()).await;
        w.until_sent(1).await;
        assert_eq!(
            w.reflection.sent(),
            [json!({"kind": "started", "session_id": OTHER_R9, "name": "fresh", "cwd": "/w/projects/p/s", "session_kind": "web"})]
        );
    }

    #[tokio::test]
    async fn a_new_title_is_renamed() {
        let w = World::new(FakeReflection::default()).await;
        w.stub.with(|g| g.items[0]["projections"]["values"]["title"] = json!("retitled"));
        w.push(json!({"method": "session/projection", "payload": {"type": "session/projection", "sessionId": FORK, "key": "title", "value": "retitled"}})).await;
        w.until_sent(1).await;
        let ev = &w.reflection.sent()[0];
        assert_eq!((ev["kind"].as_str(), ev["session_id"].as_str(), ev["name"].as_str()), (Some("renamed"), Some(R9), Some("retitled")));
        assert!(ev.get("rc_url").is_none() && ev.get("task_id").is_none());
    }

    #[tokio::test]
    async fn a_deleted_session_is_stopped() {
        let w = World::new(FakeReflection::default()).await;
        w.stub.with(|g| g.items.retain(|i| i["sessionId"] != FORK));
        w.push(json!({"type": "session/deleted", "sessionId": FORK})).await;
        w.until_sent(1).await;
        let ev = &w.reflection.sent()[0];
        assert_eq!((ev["kind"].as_str(), ev["session_id"].as_str()), (Some("stopped"), Some(R9)));
    }

    #[tokio::test]
    async fn a_verbs_own_listing_is_diffed() {
        let w = World::new(FakeReflection::default()).await;
        w.stub.with(|g| g.items.push(titled(OTHER_FORK, None, "/w")));
        w.list().await.unwrap();
        w.until_sent(1).await;
        assert_eq!(kinds(&w.reflection.sent()), ["started"]);
    }

    #[tokio::test]
    async fn the_fork_going_down_stops_every_session_once() {
        let w = World::new(FakeReflection::default()).await;
        w.stub.with(|g| g.items.push(titled(OTHER_FORK, None, "/w")));
        w.list().await.unwrap();
        w.until_sent(1).await;
        w.down.down();
        w.until_sent(3).await;
        let sent = w.reflection.sent();
        let mut stopped: Vec<&str> = sent[1..].iter().map(|e| e["session_id"].as_str().unwrap()).collect();
        stopped.sort();
        assert_eq!(kinds(&sent[1..]), ["stopped", "stopped"]);
        assert_eq!(stopped, [OTHER_R9, R9]);
        assert!(w.list().await.is_err());
        w.lc.kick();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(w.reflection.sent().len(), 3, "a second look at a down fork stops nothing again");
    }

    #[tokio::test]
    async fn a_frame_of_a_turn_lists_nothing() {
        let w = World::new(FakeReflection::default()).await;
        let lists = w.stub.count("session.list");
        w.stub.push(json!({"method": "session/event", "payload": {"type": "session/event", "sessionId": FORK, "event": {"type": "assistant/chunk"}}}));
        w.stub.push(json!({"method": "session/projection", "payload": {"type": "session/projection", "key": "stats"}}));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(w.stub.count("session.list"), lists);
    }

    #[tokio::test]
    async fn a_failed_send_is_dropped_not_retried_or_spooled() {
        let w = World::new(FakeReflection::default()).await;
        w.reflection.set(|g| g.failing = true);
        w.stub.with(|g| g.items.push(titled(OTHER_FORK, None, "/w")));
        w.push(created()).await;
        w.until_sent(1).await;
        w.reflection.set(|g| g.failing = false);
        w.stub.with(|g| g.items[0]["projections"]["values"]["title"] = json!("again"));
        w.push(json!({"type": "session/renamed"})).await;
        w.until_sent(2).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(kinds(&w.reflection.sent()), ["started", "renamed"]);
        assert!(!w._dir.path().join("unsent.jsonl").exists());
    }

    #[tokio::test]
    async fn a_stream_closed_while_the_fork_lives_opens_again_on_a_kick() {
        let w = World::new(FakeReflection::default()).await;
        w.stub.hang_up();
        until("the stream to close", || w.stub.sockets() == 0).await;
        w.stub.with(|g| g.items.push(titled(OTHER_FORK, None, "/w")));
        w.lc.kick();
        w.until_sent(1).await;
        assert_eq!(kinds(&w.reflection.sent()), ["started"]);
        until("the stream to reopen", || w.stub.sockets() == 1).await;
    }

    #[tokio::test]
    async fn an_ask_lasts_as_long_as_the_stream_that_told_it_and_a_new_stream_replays_it() {
        let w = World::new(FakeReflection::default()).await;
        let ask = json!({"type": "server-request", "rpcId": "q1", "method": "question/requested", "payload": {"sessionId": FORK, "questions": [{"id": "plan-review"}]}});
        w.push(ask.clone()).await;
        assert_eq!(w.lc.waiting.of(FORK).len(), 1);
        w.stub.hang_up();
        until("the ask to go", || w.lc.waiting.of(FORK).is_empty()).await;
        w.lc.kick();
        until("the stream to reopen", || w.stub.sockets() == 1).await;
        w.push(ask).await;
        assert_eq!(w.lc.waiting.of(FORK).len(), 1);
    }

    #[test]
    fn a_stale_listing_is_not_applied() {
        let dir = tempfile::tempdir().unwrap();
        let (lc, mut rx) = lifecycle(dir.path());
        let (old, new) = (lc.ticket(), lc.ticket());
        lc.observe(new, &default_items());
        lc.observe(old, &[]);
        lc.observe(lc.ticket(), &default_items());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn set_changing_frames_are_told_from_a_turns_traffic() {
        assert!(can_change_the_set(&created()));
        assert!(can_change_the_set(&json!({"type": "item", "value": {"type": "emit", "event": "alpha-session/created"}})));
        assert!(can_change_the_set(&json!({"type": "session/projection", "key": "title"})));
        assert!(can_change_the_set(&recorded("projection plan")));
        assert!(!can_change_the_set(&json!({"type": "session/projection", "key": "stats"})));
        assert!(!can_change_the_set(&json!({"type": "session/event", "event": {"type": "assistant/chunk"}})));
        assert!(!can_change_the_set(&json!({"type": "approval/requested", "sessionId": FORK})));
    }
}
