//! The seat transitions against a scripted world, and the link through a social that can drop.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use awm_plugin_sdk::push::Outcome;
use serde_json::{json, Value};

use super::engine::*;
use super::link::{Alcor, Flushed, Link};
use super::store::{self, Decl, Seat, Seed, State, Store};

#[derive(Default)]
struct W {
    now: f64,
    jobs: u32,
    /// What the next starts answer, else a session that comes up.
    starts: VecDeque<Started>,
    /// Sessions that run.
    up: HashSet<String>,
    /// Each session's name, where the test gives one.
    names: HashMap<String, String>,
    /// Sessions with Remote Control on.
    rc: HashSet<String>,
    /// Sessions started but never up.
    down_on_start: bool,
    /// What the next pushes answer, else delivered while the session runs.
    pushes: VecDeque<Outcome>,
    /// The same for Tony's own words.
    says: VecDeque<Outcome>,
    cannot_tell: bool,
    scope_missing: bool,
    specs: Vec<Value>,
    /// Every line each session got, from its brief, a push or a harness `send`.
    got: HashMap<String, Vec<String>>,
    /// Each harness `send` of Tony's words: session, text.
    typed: Vec<(String, String)>,
    reacts: Vec<String>,
    said: Vec<(String, String)>,
    asked: Vec<(String, String)>,
    /// `channel -> session` from the mount and unmount rows.
    mounted: HashMap<String, String>,
    latest: HashMap<String, String>,
    hands: Vec<(String, String)>,
    live_reports: Vec<Value>,
    seat_reports: Vec<Value>,
    /// Each `rename` call: session, name.
    renames: Vec<(String, String)>,
    /// Each session's trust level, as `list_other` gives it and `trust_set` sets it.
    levels: HashMap<String, String>,
    /// Each `cd` call: session, project, scope.
    cds: Vec<(String, String, String)>,
    /// Each `remote_control` call: session, on, name.
    switched: Vec<(String, bool, String)>,
    switch_fails: bool,
    /// Sessions mid-turn.
    busy: HashSet<String>,
    /// When each session's session last changed state.
    active: HashMap<String, f64>,
    stopped: Vec<String>,
    stop_fails: bool,
    /// Each `resume` call: the session and its Remote Control switch.
    resumed: Vec<(String, bool)>,
    /// The model and effort of each `resume` call.
    resumed_on: Vec<(String, String)>,
    resume_refused: bool,
    /// The CLI prompt each stuck session waits on.
    stuck: HashMap<String, String>,
}

impl W {
    /// A started or resumed session, which gets the lines of its prompt as it comes up.
    fn come_up(&mut self, session: String, prompt: &str, remote_control: bool) -> Started {
        let lines: Vec<String> = prompt.lines().filter(|l| l.starts_with('[')).map(text_of).collect();
        if remote_control {
            self.rc.insert(session.clone());
        }
        if !self.down_on_start {
            self.up.insert(session.clone());
            self.got.entry(session.clone()).or_default().extend(lines);
        }
        Started::Session(session)
    }
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<W>>);

impl Fake {
    fn w(&self) -> std::sync::MutexGuard<'_, W> {
        self.0.lock().unwrap()
    }
    fn advance(&self, s: f64) {
        self.w().now += s;
    }
    fn got(&self, session: &str) -> Vec<String> {
        self.w().got.get(session).cloned().unwrap_or_default()
    }
    fn texts(&self) -> Vec<String> {
        let w = self.w();
        let mut all: Vec<String> = w.got.values().flatten().cloned().collect();
        all.sort();
        all
    }
    fn noticed(&self) -> bool {
        self.w().said.iter().any(|(c, _)| c == "NOTICE")
    }
}

fn text_of(line: &str) -> String {
    line.rsplit("] ").next().unwrap_or(line).to_string()
}

#[async_trait]
impl World for Fake {
    fn now(&self) -> f64 {
        self.w().now
    }
    async fn sleep(&self, secs: f64) {
        self.advance(secs);
    }
    async fn start(&self, spec: Value) -> Started {
        let mut w = self.w();
        w.specs.push(spec.clone());
        if let Some(s) = w.starts.pop_front() {
            if let Started::Session(j) = &s {
                w.up.insert(j.clone());
            }
            return s;
        }
        w.jobs += 1;
        let session = format!("job-{}", w.jobs);
        w.come_up(session, spec["prompt"].as_str().unwrap(), spec["remote_control"] == true)
    }
    async fn resume(&self, session: &str, model: &str, effort: &str, prompt: &str, remote_control: bool, _name: &str) -> Started {
        let mut w = self.w();
        w.resumed.push((session.into(), remote_control));
        w.resumed_on.push((model.into(), effort.into()));
        if w.resume_refused {
            return Started::Refused("no transcript".into());
        }
        w.jobs += 1;
        let session = format!("job-{}", w.jobs);
        w.come_up(session, prompt, remote_control)
    }
    async fn stop(&self, session: &str) -> Result<(), String> {
        let mut w = self.w();
        if w.stop_fails {
            return Err("daemon down".into());
        }
        w.stopped.push(session.into());
        w.up.remove(session);
        Ok(())
    }
    async fn push(&self, session: &str, line: &str) -> Outcome {
        let mut w = self.w();
        if let Some(o) = w.pushes.pop_front() {
            if o == Outcome::Delivered {
                w.got.entry(session.into()).or_default().push(text_of(line));
            }
            return o;
        }
        if !w.up.contains(session) {
            return Outcome::Gone;
        }
        w.got.entry(session.into()).or_default().push(text_of(line));
        Outcome::Delivered
    }
    async fn say(&self, session: &str, text: &str) -> Outcome {
        let mut w = self.w();
        if let Some(o) = w.says.pop_front() {
            return o;
        }
        if !w.up.contains(session) {
            return Outcome::Gone;
        }
        w.typed.push((session.into(), text.into()));
        w.got.entry(session.into()).or_default().push(text.into());
        Outcome::Delivered
    }
    async fn live(&self) -> Option<Agents> {
        let w = self.w();
        let agent = |j: &String| Agent {
            name: w.names.get(j).cloned().unwrap_or_default(),
            link: if w.rc.contains(j) { format!("https://claude.ai/code/{j}") } else { String::new() },
            busy: w.busy.contains(j),
            active_at: w.active.get(j).copied().unwrap_or(0.0),
            stuck: w.stuck.get(j).cloned().unwrap_or_default(),
        };
        (!w.cannot_tell).then(|| w.up.iter().map(|j| (j.clone(), agent(j))).collect())
    }
    async fn scope_ready(&self, _p: &str, _s: &str) -> Option<bool> {
        Some(!self.w().scope_missing)
    }
    async fn rename(&self, session: &str, name: &str) -> Result<(), String> {
        self.w().renames.push((session.into(), name.into()));
        Ok(())
    }
    async fn sessions(&self) -> Option<Vec<Value>> {
        let w = self.w();
        (!w.cannot_tell).then(|| w.up.iter().map(|s| json!({"session_id": s, "trust": w.levels.get(s), "started_at": "2026-12-12T20:00:00+00:00"})).collect())
    }
    async fn trust_set(&self, session: &str, level: &str) -> Result<(), String> {
        self.w().levels.insert(session.into(), level.into());
        Ok(())
    }
    async fn cd(&self, session: &str, project: &str, scope: &str) -> Result<(), String> {
        self.w().cds.push((session.into(), project.into(), scope.into()));
        Ok(())
    }
    async fn remote_control(&self, session: &str, on: bool, name: &str) -> Result<(), String> {
        let mut w = self.w();
        if w.switch_fails {
            return Err("no such session".into());
        }
        w.switched.push((session.into(), on, name.into()));
        if on {
            w.rc.insert(session.into());
        } else {
            w.rc.remove(session);
        }
        Ok(())
    }
    fn hand(&self, session: &str, line: &str) {
        self.w().hands.push((session.into(), line.into()));
    }
    async fn up(&self, kind: &str, b: Value) {
        let text = |k: &str| b[k].as_str().unwrap_or("").to_string();
        let mut w = self.w();
        match kind {
            "react" => w.reacts.push(text("message_id")),
            "send" => w.said.push((text("channel"), text("text"))),
            "notice" => w.said.push(("NOTICE".into(), text("text"))),
            "ask" => w.asked.push((text("kind"), text("text"))),
            "mount" => {
                w.mounted.insert(text("channel_id"), text("session_id"));
            }
            "unmount" => {
                w.mounted.remove(&text("channel_id"));
            }
            "line" => {
                w.latest.insert(text("session_id"), text("message_id"));
            }
            "live" => w.live_reports.push(b),
            "seat" => w.seat_reports.push(b),
            _ => {}
        }
    }
}

fn settings(paused: bool) -> Settings {
    Settings { paused, project: "agentic-commons".into(), model: "opus".into(), effort: "high".into(), docs: "/docs".into() }
}

fn decl() -> Decl {
    Decl {
        account: "opal".into(),
        channel_id: "D0TEST".into(),
        channel_name: "tester".into(),
        kind: "dm".into(),
        slug: "tester".into(),
        node: "altair".into(),
        scope: "seats/tester".into(),
        level: "cooperative".into(),
        platform: "slack".into(),
        server_label: "slack".into(),
        chat_label: "DM".into(),
        brief: "briefs/slack-slack.md".into(),
        name: "seat:slack/dm/tester".into(),
        ..Default::default()
    }
}

struct T {
    _tmp: tempfile::TempDir,
    store: Store,
    world: Fake,
    seats: Arc<Seats>,
    n: i64,
}

impl T {
    fn new(paused: bool) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("seats.db")).unwrap();
        let world = Fake::default();
        world.w().now = 1_000_000.0;
        let seats = Seats::new(store.clone(), settings(paused), Arc::new(world.clone()));
        Self { _tmp: tmp, store, world, seats, n: 0 }
    }

    /// The plugin restarted: a new engine over the same database.
    fn restart(&mut self, paused: bool) {
        self.seats = Seats::new(self.store.clone(), settings(paused), Arc::new(self.world.clone()));
    }

    fn dm(&mut self, text: &str) -> Incoming {
        self.n += 1;
        Incoming { id: self.n, seat: decl(), message_id: format!("{}.0", self.n), line: format!("[slack/DM/tester, cooperative] {text}"), text: text.into(), ..Default::default() }
    }

    async fn send(&mut self, text: &str) {
        let m = self.dm(text);
        self.seats.take(m).await;
        self.settle().await;
    }

    async fn settle(&self) {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        self.seats.tick().await;
    }

    async fn seat(&self) -> Seat {
        self.store.get("opal", "D0TEST").await.unwrap()
    }

    async fn tick(&self) {
        self.seats.tick().await;
    }

    async fn queued(&self) -> i64 {
        self.seats.queued("opal", "D0TEST").await
    }
}

#[tokio::test]
async fn a_message_to_an_empty_seat_reacts_queues_and_starts_one_agent() {
    let mut t = T::new(false);
    t.world.w().down_on_start = true;
    t.send("first").await;
    let s = t.seat().await;
    assert_eq!((s.state, s.session_id.as_str()), (State::Starting, "job-1"));
    assert_eq!(t.world.w().reacts, ["1.0"], "one 👀, on the cold start");
    let spec = t.world.w().specs[0].clone();
    assert_eq!((spec["project"].as_str(), spec["trust"].as_str(), spec["name"].as_str()), (Some("agentic-commons"), Some("cooperative"), Some("seat:slack/dm/tester")));
    let prompt = spec["prompt"].as_str().unwrap();
    assert!(prompt.contains("[slack/DM/tester, cooperative] first") && prompt.contains("`channel post text=<text>`"));
    assert!(prompt.contains("Read /docs/seat-sop.md.") && !prompt.contains("briefs/"), "a brief missing on this node is not named");
    assert!(prompt.contains("agentic-commons/seats/tester") && prompt.contains("`journal`, `seat` and `user:tester`") && !prompt.contains("paused"), "{prompt}");
    assert_eq!(t.queued().await, 1, "briefed is not delivered");
    t.send("second").await;
    assert_eq!(t.world.w().specs.len(), 1, "a starting seat starts nothing more");
    assert_eq!(t.world.w().reacts.len(), 1);

    t.world.w().up.insert("job-1".into());
    t.tick().await;
    assert_eq!(t.seat().await.state, State::Occupied);
    assert_eq!(t.world.got("job-1"), ["second"], "the brief held the first, the push the second");
    assert_eq!(t.queued().await, 0);
    assert_eq!(t.world.w().mounted["D0TEST"], "job-1");
    assert_eq!(t.store.line("job-1").await.unwrap().message_id, "2.0", "send defaults to the latest line");
    assert_eq!(t.world.w().latest["job-1"], "2.0", "social hears it too");
}

#[tokio::test]
async fn a_seat_with_its_own_model_and_effort_starts_with_them() {
    let mut t = T::new(false);
    t.send("first").await;
    let spec = t.world.w().specs[0].clone();
    assert_eq!((spec["model"].as_str(), spec["effort"].as_str()), (Some("opus"), Some("high")), "no override takes [seats]");

    let mut t = T::new(false);
    let mut m = t.dm("first");
    (m.seat.model, m.seat.effort) = ("sonnet".into(), "medium".into());
    t.seats.take(m).await;
    t.settle().await;
    let spec = t.world.w().specs[0].clone();
    assert_eq!((spec["model"].as_str(), spec["effort"].as_str()), (Some("sonnet"), Some("medium")));
    assert_eq!(t.seat().await.decl.model, "sonnet", "the override is stored");

    t.world.w().up.clear();
    t.tick().await;
    t.seats.set_refresh("opal", "D0TEST", "haiku", "low").await.unwrap();
    t.seats.upsert(&Decl { model: "sonnet".into(), effort: "medium".into(), channel_name: "renamed".into(), ..decl() }).await;
    t.restart(false);
    t.send("second").await;
    assert_eq!(t.world.w().resumed_on, [("haiku".to_string(), "low".to_string())], "the board's pick outlives a decl and a restart and wins");
}

#[tokio::test]
async fn a_refresh_restarts_the_agent_between_turns_on_the_pick_and_keeps_its_conversation() {
    let mut t = T::new(false);
    t.send("task").await;
    t.world.w().busy.insert("job-1".into());
    assert!(t.seats.set_refresh("opal", "D0TEST", "sonnet", "medium").await.unwrap().refresh);
    let event = t.world.w().seat_reports.last().unwrap()["event"].clone();
    assert_eq!((event["refresh_live"].clone(), event["refresh"].clone(), event["model"].clone()), (json!("pending"), json!(true), json!("sonnet")), "social hears the answer");
    t.tick().await;
    assert_eq!(t.seat().await.session_id, "job-1", "never mid-turn");
    t.world.w().busy.clear();
    t.tick().await;
    assert_eq!(t.world.w().stopped, ["job-1"], "between turns it stops at once, with no idle wait");
    t.tick().await;
    let s = t.seat().await;
    assert_eq!(t.world.w().resumed_on, [("sonnet".to_string(), "medium".to_string())]);
    assert_eq!((s.state, s.session_id.as_str(), s.refresh), (State::Occupied, "job-2", false));
    assert_eq!(t.world.w().specs.len(), 1, "a resume, not a new start");
    assert!(t.world.got("job-2")[0].contains("restarted you on sonnet at medium effort"), "{:?}", t.world.got("job-2"));
    assert_eq!(t.store.line("job-2").await.unwrap().message_id, "1.0", "it answers where the stopped agent last did");
    assert_eq!(t.world.w().reacts, ["1.0"], "no new 👀 for a restart");
    let last = t.seats.last_line(&t.seat().await).await;
    assert_eq!((last["who"].clone(), last["text"].clone()), (json!("tester"), json!("task")), "the seat's own line is nobody's last word");

    t.world.w().up.clear();
    t.tick().await;
    let s = t.seats.set_refresh("opal", "D0TEST", "haiku", "low").await.unwrap();
    assert_eq!((s.refresh, s.state), (false, State::Empty), "an empty seat keeps the pick for its next start");
    assert_eq!(t.world.w().seat_reports.last().unwrap()["event"]["refresh_live"], json!("kept"));
    assert_eq!(t.world.w().resumed.len(), 1, "and starts nothing");

    t.world.w().up.insert("hand-started".into());
    t.seats.adopt(&decl(), "hand-started").await;
    assert!(!t.seats.set_refresh("opal", "D0TEST", "opus", "high").await.unwrap().refresh, "a session the seat only adopted is never restarted");
}

#[test]
fn an_older_database_opens_with_no_override_no_pick_no_title_and_no_done_mark() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("seats.db");
    drop(Store::open(&path).unwrap());
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch("ALTER TABLE seat_registry DROP COLUMN model; ALTER TABLE seat_registry DROP COLUMN effort; ALTER TABLE seat_registry DROP COLUMN pick_model; ALTER TABLE seat_registry DROP COLUMN pick_effort; ALTER TABLE seat_registry DROP COLUMN refresh; ALTER TABLE seat_registry DROP COLUMN title; ALTER TABLE seat_registry DROP COLUMN front; ALTER TABLE seat_registry ADD COLUMN done_at REAL NOT NULL DEFAULT 0; INSERT INTO seat_registry (account, channel_id) VALUES ('opal', 'D1')").unwrap();
    drop(c);
    drop(Store::open(&path).unwrap());
    let c = rusqlite::Connection::open(&path).unwrap();
    let row: (String, String, bool, String, String) = c.query_row("SELECT model, pick_model, refresh, title, front FROM seat_registry WHERE channel_id = 'D1'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
    assert_eq!(row, (String::new(), String::new(), false, String::new(), String::new()));
    let done: bool = c.query_row("SELECT COUNT(*) > 0 FROM pragma_table_info('seat_registry') WHERE name = 'done_at'", [], |r| r.get(0)).unwrap();
    assert!(!done);
    let previous: store::Previous = serde_json::from_str(r#"{"session_id": "job-1", "stopped": true}"#).unwrap();
    assert!(previous.asleep, "an older row's `stopped` still reads as asleep");
}

#[tokio::test]
async fn a_start_that_never_comes_up_requeues_and_trips_the_breaker() {
    let mut t = T::new(false);
    t.world.w().down_on_start = true;
    t.send("hello").await;
    for round in 1..=4 {
        t.world.advance(UP_S + 1.0);
        t.tick().await;
        assert_eq!(t.seat().await.state, State::Empty, "round {round}");
        assert_eq!(t.queued().await, 1, "the line waits");
        assert!(!t.world.w().mounted.contains_key("D0TEST"));
        let first = t.world.w().said.iter().filter(|(c, x)| c == "NOTICE" && x.contains("could not start an agent (") && x.contains("patch kind=seat name=opal/tester action=reset")).count();
        assert_eq!(first, 1, "round {round}: the first failure of a streak notifies, once");
        if round < 4 {
            t.world.advance(store::BACKOFF_S[round - 1] + 1.0);
            t.tick().await;
            assert_eq!(t.seat().await.state, State::Starting, "retried after the backoff");
        }
    }
    assert!(t.seat().await.breaker.held(t.world.now()));
    assert!(t.world.w().said.iter().any(|(c, x)| c == "NOTICE" && x.contains("could not start an agent 4 times") && x.contains("action=reset")));
    let told: Vec<String> = t.world.w().said.iter().filter(|(c, _)| c == "D0TEST").map(|(_, x)| x.clone()).collect();
    assert_eq!(told.len(), 2, "the chat hears the first failure and the trip: {told:?}");
    assert!(told.iter().all(|x| x.starts_with("[seat] ") && x.contains("did not come up") && x.contains("!reset")), "{told:?}");
    assert_eq!(t.world.w().stopped, ["job-1", "job-2", "job-3", "job-4"], "an agent that never came up is stopped, so it frees the scope");
    t.world.advance(3600.0);
    t.tick().await;
    assert_eq!(t.seat().await.state, State::Empty, "held");
    t.world.w().down_on_start = false;
    t.seats.reset("opal", "D0TEST").await;
    t.tick().await;
    assert_eq!(t.seat().await.state, State::Occupied);
    assert_eq!(t.world.texts(), ["hello"]);
}

#[tokio::test]
async fn a_gone_push_returns_its_lines_and_starts_the_next_agent_with_them() {
    let mut t = T::new(false);
    t.send("one").await;
    t.world.w().up.remove("job-1");
    t.send("two").await;
    t.send("three").await;
    let s = t.seat().await;
    assert_eq!((s.state, s.session_id.as_str()), (State::Occupied, "job-2"));
    assert_eq!(t.world.got("job-2"), ["two", "three"]);
    assert!(t.world.w().specs[1]["prompt"].as_str().unwrap().contains("session job-1 on altair"));
    assert_eq!(t.world.texts(), ["one", "three", "two"]);
}

#[tokio::test]
async fn an_agent_that_vanished_sleeps_and_the_next_message_resumes_it() {
    let mut t = T::new(false);
    t.send("task").await;
    let spec = t.world.w().specs[0].clone();
    assert_eq!((&spec["pin"], &spec["brief"]), (&json!(false), &json!(false)), "only the seat brings its agent back, and it gives its own brief");

    t.world.w().up.remove("job-1");
    t.tick().await;
    let s = t.seat().await;
    let public = t.seats.public(&s).await;
    assert_eq!((s.state, s.asleep(), public["state"].clone()), (State::Empty, true, json!("asleep")), "a reboot or the daemon took it: it sleeps");
    assert_eq!((public["session_id"].clone(), public["last_session"].clone()), (Value::Null, json!("job-1")), "Houston shows the last conversation");
    assert!(t.world.w().said.iter().any(|(c, x)| c == "NOTICE" && x.contains("job-1@altair) ended. The next message resumes its conversation")));
    t.tick().await;
    assert!(t.world.w().resumed.is_empty(), "nothing waits, so nothing wakes");

    t.send("hello again").await;
    assert_eq!(t.world.w().resumed, [("job-1".to_string(), false)]);
    assert_eq!((t.seat().await.state, t.world.w().specs.len()), (State::Occupied, 1), "a resume, not a new start");
    assert_eq!(t.world.got("job-2"), ["hello again"], "a resume takes no prompt, so the line is pushed once it is up");

    let (key, said) = (t.seat().await.key(), t.world.w().said.len());
    assert_eq!(t.seats.stop_agent(&key, true).await, Ok(Some("job-2".into())));
    assert!(t.seat().await.asleep() && t.world.w().said.len() == said, "close sleep is the idle stop, and no news");
    t.send("wake").await;
    assert_eq!(t.world.w().resumed.len(), 2);
    assert_eq!(t.world.got("job-3"), ["wake"]);

    t.world.w().up.insert("hand-started".into());
    t.seats.adopt(&decl(), "hand-started").await;
    assert!(t.seats.stop_agent(&key, true).await.unwrap_err().contains("adopted"), "a session the seat only adopted is never put to sleep");
    let notices = t.world.w().said.len();
    t.world.w().up.remove("hand-started");
    t.tick().await;
    assert_eq!(t.world.w().said.len(), notices, "an adopted session ending is its starter's business");
    assert!(!t.seat().await.asleep());
    t.send("again").await;
    let w = t.world.w();
    assert!(w.specs[1].get("replaces").is_none() && w.resumed.len() == 2, "and the seat never resumes or replaces it");
}

#[tokio::test]
async fn an_idle_agent_stops_after_4_hours_and_the_next_message_resumes_its_conversation() {
    let mut t = T::new(false);
    t.send("task").await;
    let sent = t.world.now();
    t.world.w().active.insert("job-1".into(), sent + 600.0);
    t.world.advance(IDLE_S);
    t.tick().await;
    assert_eq!(t.seat().await.session_id, "job-1", "4 hours from the message, but not from the end of the turn");
    t.world.w().busy.insert("job-1".into());
    t.world.advance(3600.0);
    t.tick().await;
    assert_eq!(t.seat().await.session_id, "job-1", "never mid-turn");
    t.world.w().busy.clear();
    t.world.w().stop_fails = true;
    t.tick().await;
    assert_eq!(t.seat().await.state, State::Occupied, "a failed stop keeps the seat for the next tick");
    t.world.w().stop_fails = false;
    t.tick().await;
    let s = t.seat().await;
    assert_eq!((s.state, s.previous.session_id.as_str(), s.asleep()), (State::Empty, "job-1", true));
    assert_eq!(t.world.w().stopped, ["job-1"]);
    assert!(!t.world.noticed(), "an idle stop is no news");

    t.seats.set_remote_control("opal", "D0TEST", true).await;
    t.send("back").await;
    assert_eq!(t.world.w().resumed, [("job-1".to_string(), true)], "the resume takes the switch set while the seat was empty");
    assert_eq!(t.world.w().specs.len(), 1, "a resume starts nothing new");
    let s = t.seat().await;
    assert_eq!((s.state, s.session_id.as_str(), s.remote_control), (State::Occupied, "job-2", true));
    assert_eq!((t.world.got("job-2"), t.queued().await), (vec!["back".to_string()], 0));

    let now = t.world.now();
    t.world.w().active.insert("job-2".into(), now);
    t.world.advance(IDLE_S);
    t.tick().await;
    t.world.w().resume_refused = true;
    t.send("again").await;
    let spec = t.world.w().specs[1].clone();
    assert_eq!(spec["replaces"], "job-2", "a refused resume starts afresh, in place of a session that may still run");
    assert!(spec["prompt"].as_str().unwrap().contains("session job-2 on altair"));
    assert_eq!(t.world.got("job-3"), ["again"]);

    t.world.w().up.insert("hand-started".into());
    let now = t.world.now();
    t.world.w().active.insert("hand-started".into(), now);
    t.seats.adopt(&decl(), "hand-started").await;
    t.world.advance(10.0 * IDLE_S);
    t.tick().await;
    assert_eq!(t.seat().await.session_id, "hand-started", "an adopted session is never stopped");
}

#[tokio::test]
async fn a_session_event_wakes_the_loop_with_no_timer_behind_it() {
    let mut t = T::new(false);
    t.send("task").await;
    let looping = tokio::spawn(t.seats.clone().tick_forever());
    t.world.w().up.remove("job-1");
    t.seats.wake();
    for _ in 0..200 {
        if t.seat().await.state == State::Empty {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(t.seat().await.state, State::Empty, "the stop was seen on the event");
    looping.abort();
}

#[tokio::test]
async fn paused_seats_record_and_start_nothing_and_going_on_lists_the_chats() {
    let mut t = T::new(true);
    t.send("while paused").await;
    t.send("again").await;
    assert_eq!(t.seat().await.state, State::Empty);
    assert!(t.world.w().specs.is_empty() && t.world.w().reacts.is_empty());
    assert_eq!(t.queued().await, 0, "nothing to replay");
    t.seats.configure(settings(false)).await;
    let notice = t.world.w().said.last().unwrap().1.clone();
    assert!(notice.contains("opal/DM tester: 2 messages") && !notice.contains("while paused"));
    t.tick().await;
    assert!(t.world.w().specs.is_empty(), "going on starts nothing by itself");
    t.seats.configure(settings(false)).await;
    assert_eq!(t.world.w().said.len(), 1, "the same settings post nothing");
    t.send("after").await;
    let prompt = t.world.w().specs[0]["prompt"].as_str().unwrap().to_string();
    assert!(prompt.contains("2 messages came while the seats were paused") && prompt.contains("`social history`"), "{prompt}");
    assert_eq!(t.seat().await.missed, 0, "the brief that names them clears the count");
}

#[tokio::test]
async fn an_outside_sender_is_held_until_admitted() {
    let mut t = T::new(false);
    let mut m = t.dm("from outside");
    m.outside = "stranger".into();
    t.seats.take(m).await;
    t.settle().await;
    assert!(t.world.w().specs.is_empty());
    assert!(t.world.w().asked.iter().any(|(k, x)| k == "blocked" && x.contains("name=opal/tester action=admit")));
    t.seats.admit("opal", "D0TEST").await;
    assert_eq!(t.world.texts(), ["from outside"]);
}

#[tokio::test]
async fn a_missing_scope_holds_the_lines_and_asks() {
    let mut t = T::new(false);
    t.world.w().scope_missing = true;
    t.send("hi").await;
    assert_eq!(t.seat().await.held, "scope");
    assert!(t.world.w().asked.iter().any(|(k, x)| k == "blocked" && x.contains("no scope")));
    t.tick().await;
    assert!(t.world.w().specs.is_empty());
    t.world.w().scope_missing = false;
    t.seats.reset("opal", "D0TEST").await;
    assert_eq!(t.world.texts(), ["hi"]);
}

/// No line is lost or given twice, through refused starts, refused and lost pushes, agents
/// that die, "cannot tell", and restarts of the plugin.
#[tokio::test]
async fn no_line_is_lost_or_doubled_under_faults() {
    let mut rng_state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut rnd = move |n: u64| {
        rng_state ^= rng_state << 13;
        rng_state ^= rng_state >> 7;
        rng_state ^= rng_state << 17;
        rng_state % n
    };
    for _round in 0..3 {
        let mut t = T::new(false);
        t.send("m00").await;
        let mut sent = vec!["m00".to_string()];
        for i in 1..40 {
            match rnd(10) {
                0 => t.world.w().starts.push_back(Started::Refused("daemon down".into())),
                1 => t.world.w().down_on_start = rnd(2) == 0,
                2 => {
                    let s = t.seat().await;
                    if s.state == State::Occupied {
                        t.world.w().up.remove(&s.session_id);
                    }
                }
                3 => t.world.w().pushes.push_back(Outcome::Retry("busy".into())),
                4 => t.world.w().cannot_tell = rnd(2) == 0,
                5 => t.restart(false),
                6 => t.world.advance(rnd(400) as f64),
                _ => {}
            }
            let text = format!("m{i:02}");
            t.send(&text).await;
            sent.push(text);
            if rnd(3) == 0 {
                t.tick().await;
            }
        }
        {
            let mut w = t.world.0.lock().unwrap();
            w.starts.clear();
            w.pushes.clear();
            w.down_on_start = false;
            w.cannot_tell = false;
        }
        for _ in 0..40 {
            t.world.advance(store::HOLD_S / 4.0);
            t.tick().await;
            if t.queued().await == 0 && t.seat().await.state == State::Occupied {
                break;
            }
        }
        let mut got = t.world.texts();
        got.sort();
        assert_eq!(got, sent, "every line once");
    }
}

#[tokio::test]
async fn a_seat_starts_off_and_its_agent_follows_the_switch() {
    let mut t = T::new(false);
    t.send("first").await;
    assert_eq!(t.world.w().specs[0]["remote_control"], false, "a seat starts with Remote Control off");
    let (s, live) = t.seats.set_remote_control("opal", "D0TEST", true).await.unwrap();
    assert_eq!(live, Live::Applied);
    assert_eq!(t.world.w().switched, [("job-1".to_string(), true, "seat-slack-dm-tester".to_string())], "the session name as a plain label");
    assert_eq!(s.rc_url, "https://claude.ai/code/job-1");
    t.seats.set_remote_control("opal", "D0TEST", false).await.unwrap();
    assert_eq!(t.seat().await.rc_url, "", "off clears the link");
    t.seats.set_remote_control("opal", "D0TEST", true).await.unwrap();
    t.world.w().up.clear();
    t.tick().await;
    let s = t.seat().await;
    assert_eq!((s.state, s.remote_control, s.rc_url.as_str()), (State::Empty, true, ""), "the switch holds across an empty spell");
    t.send("again").await;
    assert_eq!(t.world.w().resumed, [("job-1".to_string(), true)], "the next agent starts with it");
    assert_eq!(t.seat().await.rc_url, "https://claude.ai/code/job-2", "an agent that comes up on reports its link");
}

#[tokio::test]
async fn an_empty_seat_switches_without_a_call_and_a_live_seat_records_its_session() {
    let mut t = T::new(true);
    t.send("while paused").await;
    let (_, live) = t.seats.set_remote_control("opal", "D0TEST", true).await.unwrap();
    assert_eq!(live, Live::None);
    assert!(t.world.w().switched.is_empty(), "no session to switch");
    assert!(t.seats.set_remote_control("opal", "D0NONE", true).await.is_none(), "no such seat");
    let mut t = T::new(false);
    t.send("first").await;
    t.world.w().switch_fails = true;
    let (s, live) = t.seats.set_remote_control("opal", "D0TEST", true).await.unwrap();
    assert_eq!(live, Live::Failed("no such session".into()));
    assert!(s.remote_control && t.seat().await.remote_control, "the row holds the switch for the next start");
    let answer = t.world.w().seat_reports.last().unwrap()["event"].clone();
    assert_eq!((answer["remote_control"].clone(), answer["rc_live"].clone()), (json!(true), json!("failed: no such session")), "social hears the switch and the failure");
    t.tick().await;
    assert!(!t.seat().await.remote_control, "a look shows what the live session is");
    t.world.w().rc.insert("job-1".into());
    t.tick().await;
    assert_eq!(t.seat().await.rc_url, "https://claude.ai/code/job-1", "a look picks up Remote Control switched outside the seat");
}

#[tokio::test]
async fn a_new_session_reports_the_live_sessions_once_per_change() {
    let mut t = T::new(false);
    t.send("first").await;
    t.tick().await;
    t.tick().await;
    assert_eq!(t.world.w().live_reports.last().unwrap()["session_ids"], json!(["job-1"]));
    let n = t.world.w().live_reports.len();
    t.tick().await;
    assert_eq!(t.world.w().live_reports.len(), n, "no change, no row");
}

// -- moving state from social ----------------------------------------------------------

fn seed(session: &str, session_node: &str) -> Seed {
    Seed { state: "occupied".into(), session_id: session.into(), session_node: session_node.into(), adopted: 1, remote_control: 1, rc_url: "u".into(), previous: r#"{"session_id":"old","node":"altair"}"#.into(), breaker: r#"{"hold_until":5.0}"#.into(), missed: 2, ..Default::default() }
}

#[tokio::test]
async fn a_seed_keeps_a_live_agent_in_its_seat_and_never_overwrites_one() {
    let t = T::new(true);
    t.world.w().up.insert("j1".into());
    t.seats.seed(decl(), seed("j1", "altair")).await;
    let s = t.seat().await;
    assert_eq!((s.state, s.session_id.as_str(), s.adopted, s.remote_control, s.missed, s.previous.session_id.as_str(), s.breaker.hold_until), (State::Occupied, "j1", true, true, 2, "old", 5.0));
    t.tick().await;
    assert_eq!(t.seat().await.state, State::Occupied, "the agent is live, so nothing changes");
    assert!(!t.world.noticed() && t.world.w().specs.is_empty());
    t.seats.seed(decl(), seed("other", "altair")).await;
    assert_eq!(t.seat().await.session_id, "j1", "a replayed seed changes nothing");
}

#[tokio::test]
async fn a_line_that_waited_through_the_move_survives_the_pause() {
    let mut t = T::new(true);
    let mut m = t.dm("waited");
    m.kept = true;
    t.seats.take(m).await;
    t.settle().await;
    assert_eq!((t.seat().await.missed, t.queued().await), (0, 1), "it waits instead of counting as missed");
    assert!(t.world.w().specs.is_empty(), "and starts nothing while paused");
    t.seats.configure(settings(false)).await;
    t.tick().await;
    assert_eq!(t.world.texts(), ["waited"]);
}

#[tokio::test]
async fn a_seed_with_a_job_on_another_node_starts_empty_with_it_as_predecessor() {
    let t = T::new(true);
    t.seats.seed(decl(), seed("512feb43", "deneb")).await;
    let s = t.seat().await;
    assert_eq!((s.state, s.session_id.as_str(), s.previous.session_id.as_str(), s.previous.node.as_str(), s.rc_url.as_str()), (State::Empty, "", "512feb43", "deneb", ""));
}

// -- the link ----------------------------------------------------------------------------

/// social as the host sees it, with a line that can drop.
#[derive(Default)]
struct S {
    down: bool,
    /// Answer the next pull with an error after social has handled it.
    lose_pull: bool,
    lose_report: bool,
    retry_reports: bool,
    rows: Vec<Value>,
    next: i64,
    acked: i64,
    /// `(epoch, id, kind)` of what was applied, in order.
    applied: Vec<(String, i64, String)>,
    mark: HashMap<String, i64>,
    paused: bool,
}

#[derive(Clone, Default)]
struct Social(Arc<Mutex<S>>);

impl Social {
    fn s(&self) -> std::sync::MutexGuard<'_, S> {
        self.0.lock().unwrap()
    }

    fn line(&self, text: &str) {
        let mut s = self.s();
        s.next += 1;
        let id = s.next;
        s.rows.push(json!({"id": id, "kind": "line", "seat": {"account": "opal", "channel_id": "D0TEST", "kind": "dm", "slug": "tester", "node": "altair", "scope": "seats/tester", "level": "cooperative", "name": "seat:slack/dm/tester"},
            "message_id": format!("{id}.0"), "thread_id": "", "line": format!("[x] {text}"), "outside": "", "new": false}));
    }
}

#[async_trait]
impl Alcor for Social {
    async fn pull(&self, ack_through: i64, _wait_s: u64) -> Result<Value, String> {
        let mut s = self.s();
        if s.down {
            return Err("no route to host".into());
        }
        s.acked = s.acked.max(ack_through);
        let rows: Vec<Value> = s.rows.iter().filter(|r| r["id"].as_i64().unwrap() > ack_through).cloned().collect();
        if std::mem::take(&mut s.lose_pull) {
            return Err("the answer was lost".into());
        }
        Ok(json!({"rows": rows, "settings": {"paused": s.paused, "project": "agentic-commons", "model": "opus", "effort": "high", "docs": "/docs"}}))
    }

    async fn report(&self, row: Value) -> Result<Value, String> {
        let mut s = self.s();
        if s.down {
            return Err("no route to host".into());
        }
        if s.retry_reports {
            return Ok(json!({"ok": false, "error": "slack is down", "retry": true}));
        }
        let (epoch, id) = (row["epoch"].as_str().unwrap().to_string(), row["id"].as_i64().unwrap());
        if id > s.mark.get(&epoch).copied().unwrap_or(0) {
            s.applied.push((epoch.clone(), id, row["kind"].as_str().unwrap().to_string()));
            s.mark.insert(epoch, id);
        }
        if std::mem::take(&mut s.lose_report) {
            return Err("the answer was lost".into());
        }
        Ok(json!({"ok": true, "ts": "9.9"}))
    }

    async fn act(&self, args: Value) -> Result<Value, awm_plugin_sdk::VerbError> {
        Ok(json!({"ok": true, "args": args}))
    }
}

struct L {
    t: T,
    social: Social,
    link: Arc<Link>,
}

fn wall() -> f64 {
    1_000_000.0
}

fn attached(t: &T, social: &Social, epoch: &str) -> Arc<Link> {
    let link = Link::new(Arc::new(social.clone()), t.store.clone(), epoch.into());
    link
}

impl L {
    /// A seat with a live agent, through the link's first pull.
    async fn occupied() -> Self {
        let t = T::new(false);
        let social = Social::default();
        let link = attached(&t, &social, "e1");
        social.line("hello");
        link.pull_once(&t.seats).await.unwrap();
        t.settle().await;
        assert_eq!(t.world.got("job-1"), ["hello"]);
        assert_eq!(t.seat().await.state, State::Occupied);
        Self { t, social, link }
    }

    async fn settle_pull(&self) {
        let _ = self.link.pull_once(&self.t.seats).await;
        self.t.settle().await;
    }

    async fn drain(&self) {
        while self.link.flush_once().await == Flushed::Sent {}
    }
}

#[tokio::test]
async fn a_link_loss_loses_no_agent_no_line_and_no_reply_and_says_nothing() {
    let l = L::occupied().await;
    l.link.enqueue("send", &json!({"text": "before"})).await;
    l.drain().await;

    l.social.s().down = true;
    assert!(l.link.pull_once(&l.t.seats).await.is_err());
    assert_eq!(l.link.status().await["connected"], false);
    l.t.world.advance(420.0);
    l.t.tick().await;
    let s = l.t.seat().await;
    assert_eq!((s.state, s.session_id.as_str(), s.breaker.attempts.len()), (State::Occupied, "job-1", 0), "the agent's life is read on this node");
    assert!(!l.t.world.noticed(), "a reset says nothing");
    assert_eq!(l.t.world.w().specs.len(), 1, "and starts nothing");

    l.link.enqueue("send", &json!({"text": "during"})).await;
    let id = l.t.store.outbox_first().await.unwrap().id;
    assert!(matches!(l.link.flush_once().await, Flushed::Retry(_)));
    assert_eq!(l.link.status().await["outbox"], 1, "the reply waits");
    l.social.line("while down");
    l.social.line("and another");

    l.social.s().down = false;
    l.settle_pull().await;
    assert_eq!(l.t.world.got("job-1"), ["hello", "while down", "and another"], "in order");
    l.drain().await;
    let applied = l.social.s().applied.clone();
    assert_eq!(applied.iter().filter(|(_, i, _)| *i == id).count(), 1, "the reply goes out once");
    assert_eq!(l.link.status().await["connected"], true);
}

#[tokio::test]
async fn a_lost_answer_resends_and_a_row_stored_twice_is_taken_once() {
    let l = L::occupied().await;
    l.social.line("one");
    l.social.s().lose_pull = true;
    assert!(l.link.pull_once(&l.t.seats).await.is_err());
    assert_eq!(l.t.world.got("job-1"), ["hello"], "it never arrived");
    l.settle_pull().await;
    assert_eq!(l.t.world.got("job-1"), ["hello", "one"]);
    l.settle_pull().await;
    assert_eq!(l.t.world.got("job-1"), ["hello", "one"], "the next pull acked it");
    assert_eq!(l.social.s().acked, 2);

    l.drain().await;
    let before = l.social.s().applied.len();
    l.link.enqueue("send", &json!({"text": "x"})).await;
    l.social.s().lose_report = true;
    assert!(matches!(l.link.flush_once().await, Flushed::Retry(_)));
    assert_eq!(l.link.flush_once().await, Flushed::Sent, "the row stayed and is sent again");
    assert_eq!(l.social.s().applied.len(), before + 1);
}

#[tokio::test]
async fn a_row_social_keeps_refusing_stops_blocking_the_queue_after_an_hour() {
    let l = L::occupied().await;
    l.drain().await;
    l.social.s().retry_reports = true;
    l.link.enqueue("send", &json!({"text": "new"})).await;
    assert!(matches!(l.link.flush_once().await, Flushed::Retry(_)), "a new row waits");
    l.t.store.outbox_delete(l.t.store.outbox_first().await.unwrap().id).await;
    let old = json!({"account": "opal", "channel": "D0TEST", "text": "old"});
    l.t.store.outbox_push("send", &old, wall() - 7200.0).await;
    let Flushed::Refused(body, why) = l.link.flush_once().await else { panic!("an old row gives up as a refusal") };
    assert_eq!((&body, l.t.store.outbox_len().await), (&old, 0));
    l.t.seats.refused(&body, &why).await;
    let hands = l.t.world.w().hands.clone();
    assert!(matches!(hands.as_slice(), [(s, line)] if s == "job-1" && line.starts_with("[seats] your queued reply was refused")), "the agent hears it: {hands:?}");
}

#[tokio::test]
async fn a_hand_row_is_typed_and_paused_arrives_with_the_pull() {
    let l = L::occupied().await;
    {
        let mut s = l.social.s();
        s.next += 1;
        let id = s.next;
        s.rows.push(json!({"id": id, "kind": "hand", "session_id": "h1", "line": "[hand] hi"}));
        s.paused = true;
    }
    l.link.pull_once(&l.t.seats).await.unwrap();
    assert_eq!(l.t.world.w().hands, [("h1".to_string(), "[hand] hi".to_string())]);
    assert!(l.t.seats.settings().paused);
}

#[tokio::test]
async fn a_decl_row_renames_the_seat_and_a_roster_that_lacks_it_forgets_it() {
    let l = L::occupied().await;
    let push = |row: Value| {
        let mut s = l.social.s();
        s.next += 1;
        let mut row = row;
        row["id"] = json!(s.next);
        s.rows.push(row);
    };
    push(json!({"kind": "decl", "seat": {"account": "opal", "channel_id": "D0TEST", "name": "seat:slack/dm/renamed"}}));
    push(json!({"kind": "decl"}));
    l.link.pull_once(&l.t.seats).await.unwrap();
    assert_eq!(l.t.store.get("opal", "D0TEST").await.unwrap().decl.name, "seat:slack/dm/renamed", "a decl row without a seat changes nothing");
    push(json!({"kind": "roster", "seats": ["opal/D0TEST"]}));
    l.link.pull_once(&l.t.seats).await.unwrap();
    assert!(l.t.store.get("opal", "D0TEST").await.is_some(), "a seat on the roster stays");
    push(json!({"kind": "roster", "seats": []}));
    l.link.pull_once(&l.t.seats).await.unwrap();
    assert!(l.t.store.get("opal", "D0TEST").await.is_none());
}

fn room_decl() -> Decl {
    Decl {
        account: store::ROOM.into(),
        channel_id: "cyanoverse:engcyc-visualizer".into(),
        kind: "room".into(),
        platform: "room".into(),
        node: "altair".into(),
        scope: "engcyc-visualizer".into(),
        project: "cyanoverse".into(),
        level: "trusted".into(),
        name: "seat:room/cyanoverse/engcyc-visualizer".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_room_seat_starts_in_its_own_project_and_tells_social_only_its_state() {
    let t = T::new(false);
    let seat = t.seats.upsert(&room_decl()).await;
    let line = super::room::line("engcyc-visualizer", &seat.decl.level, &json!({"seq": 7, "who": "scopeview", "text": "why two MAGs?", "file": null}));
    assert_eq!(line, "[room/engcyc-visualizer/scopeview, trusted, msg 7] why two MAGs?");
    assert!(t.seats.take_line(&seat.key(), &line, false).await);
    t.settle().await;
    let spec = t.world.w().specs[0].clone();
    assert_eq!((spec["project"].as_str(), spec["scope"].as_str(), spec["remote_control"].as_bool()), (Some("cyanoverse"), Some("engcyc-visualizer"), Some(false)));
    let prompt = spec["prompt"].as_str().unwrap();
    assert!(prompt.contains("room seat") && prompt.contains("cyanoverse/engcyc-visualizer") && prompt.contains(&line), "{prompt}");
    t.tick().await;
    {
        let w = t.world.w();
        assert_eq!(w.got["job-1"], ["why two MAGs?"]);
        assert!(w.reacts.is_empty() && w.mounted.is_empty() && w.latest.is_empty(), "no 👀, mount or line row: social holds no such chat");
        assert!(!w.seat_reports.is_empty(), "but its state goes up, for the panel");
    }
    let public = t.seats.public(&seat).await;
    assert_eq!((t.seats.last_line(&seat).await, public["front"].clone(), public["platform"].clone()), (json!({"who": "scopeview", "text": "why two MAGs?", "at": 1_000_000.0}), json!("room"), json!("room")));
    let room_brief = t.seats.claim_brief(&seat);
    assert!(room_brief.contains("`channel post text=<text>`, which writes into the room"), "{room_brief}");
    let houston = t.seats.update(&seat.key(), |s| (s.decl.front, s.title) = (store::HOUSTON.into(), "Secretary".into())).await.unwrap();
    let brief = t.seats.claim_brief(&houston);
    assert!(brief.starts_with("You are the agent of a Houston seat: cyanoverse/engcyc-visualizer") && brief.contains("AGENTS.md first"), "{brief}");
    assert!(brief.contains("plain text in your reply, never with `channel post`") && brief.contains("a plain turn of your conversation, his own words") && brief.contains("action=settings"), "{brief}");
    assert!(!brief.contains("[houston/") && !brief.contains("waiting for you"), "no tag stands for Tony, and a brief with no lines lists none: {brief}");
    let tmp = tempfile::tempdir().unwrap();
    let node = crate::tests::MemberNode::new(tmp.path(), "testnode", Arc::new(|_, _, _| Box::pin(async { Err("no relay".to_string()) })), Default::default(), Default::default());
    let rooms = super::room::Rooms::new(node.ch.clone(), t.seats.clone());
    assert!(rooms.mint(&seat).await.is_err(), "a room seat's mint asks the relay for its room");
    assert_eq!(rooms.mint(&houston).await.unwrap(), "", "a Houston seat mints no room, so no link lets anyone speak as Tony");
    assert!(rooms.row(&houston).is_none() && houston.room_link.is_empty() && !houston.has_room() && houston.is_room());
    let host = Arc::new(super::Host {
        seats: t.seats.clone(),
        link: attached(&t, &Social::default(), "e1"),
        rooms,
        here: "altair".into(),
        hub: awm_plugin_sdk::Hub::new(tmp.path(), "altair", "channel", tmp.path().join("key")),
        watch: Default::default(),
    });
    let mut env = awm_plugin_sdk::Env::new("http://127.0.0.1:1", "channel", "altair", tmp.path());
    env.plugin = "channel".into();
    let svc = crate::channel_service(awm_plugin_sdk::Service::new(env), node.ch.clone(), Some(host)).into_test().await.unwrap();
    let post = |plugin: &'static str, session: Option<&str>| {
        let args = json!({"kind": "seat", "name": houston.name(), "text": "file the receipts", "_caller_trust": "trusted"});
        let caller = awm_plugin_sdk::Caller { node: "altair".into(), session: session.map(str::to_string), ..Default::default() };
        let svc = &svc;
        async move { svc.call_from(plugin, "post", args, caller, None).await }
    };
    let cc = format!("cc{}", "b".repeat(32));
    for (plugin, session) in [("gateway", Some(cc.as_str())), ("social", None), ("houston", Some(cc.as_str()))] {
        let refused = post(plugin, session).await.unwrap_err();
        assert!(refused.message.contains("from Houston") && refused.message.contains("action=wake"), "{plugin}: {refused}");
    }
    post("houston", None).await.unwrap();
    t.settle().await;
    t.tick().await;
    assert_eq!(t.world.got("job-1"), ["why two MAGs?", "file the receipts"], "Houston's line reaches the agent with no room");
    assert_eq!(t.world.w().typed, [("job-1".to_string(), "file the receipts".to_string())], "as Tony's own words, through the harness's send");
    assert_eq!(t.seats.last_line(&houston).await["who"], "Tony");
    for (asleep, woke) in [(true, "job-2"), (false, "job-3")] {
        t.seats.stop_agent(&houston.key(), asleep).await.unwrap();
        post("houston", None).await.unwrap();
        t.settle().await;
        t.tick().await;
        assert_eq!(t.world.w().typed.last().unwrap(), &(woke.to_string(), "file the receipts".to_string()), "a {} agent gets Tony's words as its own turn", if asleep { "resumed" } else { "fresh" });
    }
    let fresh = t.world.w().specs.last().unwrap()["prompt"].as_str().unwrap().to_string();
    assert!(fresh.starts_with("You are the agent of a Houston seat") && !fresh.contains("file the receipts"), "Tony's words follow the brief, never inside it: {fresh}");
    assert_eq!(t.world.w().resumed.len(), 1);
    let public = t.seats.public(&t.store.get(store::ROOM, "cyanoverse:engcyc-visualizer").await.unwrap()).await;
    assert_eq!((public["front"].clone(), public["title"].clone()), (json!("houston"), json!("Secretary")), "both are kept");
    t.seats.keep(HashSet::new()).await;
    assert!(t.store.get(store::ROOM, "cyanoverse:engcyc-visualizer").await.is_some(), "social's roster never lists a room seat, so it never forgets one");
    assert!(!t.seats.take_line(&("room".into(), "gone".into()), &line, false).await, "a line for no seat is refused");
}

#[tokio::test]
async fn an_agent_that_renamed_itself_is_renamed_back_once_per_name() {
    let mut t = T::new(false);
    t.send("task").await;
    t.world.w().names.insert("job-1".into(), decl().name);
    t.tick().await;
    assert!(t.world.w().renames.is_empty(), "the seat's own name stays");
    t.world.w().names.insert("job-1".into(), "mining rescrape".into());
    t.tick().await;
    t.tick().await;
    assert_eq!(t.world.w().renames, [("job-1".to_string(), decl().name)], "renamed back once while the rename waits");
    t.world.w().names.insert("job-1".into(), "another".into());
    t.tick().await;
    assert_eq!(t.world.w().renames.len(), 2, "a new name is renamed back again");
}

#[tokio::test]
async fn a_stuck_agent_is_told_to_its_chat_once_and_stopped_when_it_refuses_a_line() {
    let mut t = T::new(false);
    t.send("question").await;
    t.world.w().stuck.insert("job-1".into(), "choose: retry on fallback model or edit prompt".into());
    t.tick().await;
    t.tick().await;
    let told: Vec<String> = t.world.w().said.iter().filter(|(c, x)| c == "D0TEST" && x.contains("stuck")).map(|(_, x)| x.clone()).collect();
    assert_eq!(told.len(), 1, "told once per agent: {told:?}");
    assert!(told[0].contains("retry on fallback model") && told[0].contains("!reset"));

    for _ in 0..40 {
        t.world.w().pushes.push_back(Outcome::Retry(json!({"ok": false, "reason": "it waits on a prompt", "kind": "modal"}).to_string()));
    }
    t.send("hello?").await;
    assert_eq!(t.world.w().stopped, ["job-1"], "the seat stops the agent it gives up on, so its scope is free");
    assert!(t.world.w().said.iter().any(|(c, x)| c == "D0TEST" && x.contains("stopped taking messages (it waits on a prompt), so a new one starts")));
}

#[tokio::test]
async fn a_question_open_in_a_houston_seats_agent_holds_tonys_lines_and_keeps_the_agent() {
    let t = T::new(false);
    let seat = t.seats.upsert(&Decl { front: store::HOUSTON.into(), ..room_decl() }).await;
    assert!(t.seats.take_line(&seat.key(), "first", true).await);
    t.settle().await;
    t.tick().await;
    let modal = json!({"ok": false, "kind": "modal", "reason": "it waits on a prompt", "seen": "Trust this folder? / 1. Yes"}).to_string();
    t.world.w().says.extend(vec![Outcome::Retry(modal); 9]);
    let before = t.world.now();
    assert!(t.seats.take_line(&seat.key(), "second", true).await);
    t.settle().await;
    t.tick().await;
    let now = t.store.get(&seat.key().0, &seat.key().1).await.unwrap();
    assert_eq!((now.session_id.as_str(), t.world.now()), ("job-1", before), "the same agent, with no wait inside the look");
    assert!(t.world.w().stopped.is_empty());
    assert_eq!((t.seats.public(&now).await["asking"].clone(), t.seats.waiting(&now).await), (json!("Trust this folder? / 1. Yes"), json!(["second"])));
    t.world.w().says.clear();
    t.tick().await;
    assert_eq!(t.world.got("job-1"), ["first", "second"], "the line goes in once the question is gone");
    assert_eq!((t.seats.public(&now).await["asking"].clone(), t.seats.waiting(&now).await), (Value::Null, json!([])));
}

#[tokio::test]
async fn reset_from_the_chat_stops_the_agent_and_starts_afresh_on_the_unanswered_lines() {
    let mut t = T::new(false);
    t.send("question").await;
    t.world.w().pushes.push_back(Outcome::Gone);
    t.world.w().down_on_start = true;
    t.send("hello?").await;
    t.world.w().down_on_start = false;
    let s = t.seat().await;
    assert_eq!((s.state, s.previous.session_id.as_str()), (State::Starting, "job-1"));

    t.send(" !RESET ").await;
    let s = t.seat().await;
    assert_eq!((s.state, s.session_id.as_str()), (State::Occupied, "job-3"));
    assert!(t.world.w().stopped.contains(&"job-2".to_string()), "the agent that never came up is stopped");
    assert!(t.world.w().specs[2].get("replaces").is_none() && !t.world.w().specs[2]["prompt"].as_str().unwrap().contains("job-1"), "a fresh conversation");
    assert_eq!(t.world.got("job-3"), ["hello?"], "the unanswered line goes on, and the command is no line");
    assert!(t.world.w().said.iter().any(|(c, x)| c == "D0TEST" && x.contains("Starting over") && x.contains("unanswered messages go")));
}

#[tokio::test]
async fn an_agent_line_resumes_an_idle_seat_like_a_chat_message_and_keeps_the_chat_thread() {
    let mut t = T::new(false);
    t.send("task").await;
    let sent = t.world.now();
    t.world.w().active.insert("job-1".into(), sent);
    t.world.advance(IDLE_S + 1.0);
    t.tick().await;
    assert_eq!(t.seat().await.state, State::Empty, "idle-stopped");

    let key = t.seat().await.key();
    assert!(t.seats.take_line(&key, "[agent/dfs@mizar, trusted, session s1] post the final reply", false).await);
    t.settle().await;
    assert_eq!(t.world.w().resumed.len(), 1, "the seat resumes its agent, as a chat message would");
    let s = t.seat().await;
    assert_eq!((s.state, s.session_id.as_str()), (State::Occupied, "job-2"));
    assert_eq!(t.world.got("job-2"), ["post the final reply"]);
    assert!(t.world.w().reacts.len() == 1, "no 👀: the line names no chat message");
    assert_eq!(t.store.line("job-2").await.unwrap().message_id, "1.0", "a seat post still answers the chat's latest message");

    assert!(t.seats.take_line(&key, "[agent/dfs@mizar, trusted, session s1] and thanks", false).await);
    t.settle().await;
    assert_eq!(t.world.got("job-2"), ["post the final reply", "and thanks"], "a live agent gets it pushed");
    assert_eq!(t.store.line("job-2").await.unwrap().message_id, "1.0");
}

// -- claim ---------------------------------------------------------------------

#[tokio::test]
async fn a_claim_refuses_an_occupied_seat_without_replace_and_moves_the_session_whole() {
    let mut t = T::new(false);
    t.send("first").await;
    let key = t.seat().await.key();
    t.world.w().up.insert("hand-1".into());
    let room = t.seats.upsert(&room_decl()).await;
    t.seats.adopt(&room_decl(), "hand-1").await;

    let refused = t.seats.claim(&key, "hand-1", false).await.unwrap_err();
    assert!(refused.contains("held by session job-1") && refused.contains("running since 2026-12-12") && refused.contains("replace: true"), "{refused}");
    assert_eq!(t.seat().await.session_id, "job-1", "a refusal changes nothing");

    let claimed = t.seats.claim(&key, "hand-1", true).await.unwrap();
    assert_eq!(claimed, Claimed { released: vec![room.name()], stopped: Some("job-1".into()) });
    let s = t.seat().await;
    assert_eq!((s.state, s.session_id.as_str(), s.adopted), (State::Occupied, "hand-1", true));
    assert_eq!(t.store.get(&room.decl.account, &room.decl.channel_id).await.unwrap().session_id, "", "it lets go of its other seat");
    let w = t.world.w();
    assert!(w.renames.contains(&("hand-1".into(), decl().name)), "it takes the seat's name");
    assert_eq!(w.levels.get("hand-1"), Some(&decl().level), "and its level");
    assert_eq!(w.cds.last().map(|c| (c.0.as_str(), c.2.as_str())), Some(("hand-1", decl().scope.as_str())), "and its scope");
    assert!(w.got["job-1"].iter().any(|l| l.contains("no longer answer")), "the occupant is told");
    assert!(w.stopped.contains(&"job-1".to_string()), "then stopped");
}

#[tokio::test]
async fn claiming_your_own_seat_again_needs_no_replace() {
    let mut t = T::new(false);
    t.send("first").await;
    let key = t.seat().await.key();
    let claimed = t.seats.claim(&key, "job-1", false).await.unwrap();
    assert_eq!(claimed, Claimed { released: vec![], stopped: None });
    assert!(t.world.w().stopped.is_empty());
}
