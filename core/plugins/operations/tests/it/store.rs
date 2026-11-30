//! The card store (fleet.md R106, queue.md R61 to R66): one card per session, placed by what
//! the store knows of the session, and the one-time import of the task store.

use awm_plugin_operations::store::{LiveSession, Roster, Store};
use crate::common::{count, s};
use serde_json::{json, Value};

fn fresh() -> (tempfile::TempDir, Store) {
    let d = tempfile::tempdir().unwrap();
    let st = Store::open(d.path().join("q.db"), true).unwrap();
    (d, st)
}

fn live(id: &str, state: Option<&str>) -> LiveSession {
    LiveSession { session_id: id.into(), state: state.map(str::to_string), ..LiveSession::default() }
}

fn roster(node: &str, sessions: Vec<LiveSession>) -> Roster {
    [(node.to_string(), sessions)].into()
}

fn place(st: &Store, id: &str) -> (String, Value) {
    let c = st.card_get(id).unwrap();
    (s(&c["section"]), c["status"].clone())
}

#[test]
fn the_roster_gives_every_session_a_card_placed_by_its_state() {
    let (_d, st) = fresh();
    let full = LiveSession {
        session_id: "ccA".into(), name: Some("fix-tunnel".into()), link: Some("https://claude.ai/code/a".into()),
        project: Some("awm".into()), scope: Some("dev".into()), state: Some("working".into()), private: true, ..LiveSession::default()
    };
    let blocked_again = || LiveSession { needs: Some("approve the edit".into()), ..live("ccB", Some("blocked")) };
    let blocked = blocked_again();
    st.reconcile(&roster("mizar", vec![full, blocked, live("ccC", Some("done"))])).unwrap();
    let a = st.card_get("ccA").unwrap();
    assert_eq!((s(&a["title"]), s(&a["node"]), s(&a["rc_url"]), s(&a["scope"])), ("fix-tunnel".into(), "mizar".into(), "https://claude.ai/code/a".into(), "dev".into()));
    assert_eq!((a["private"].clone(), s(&a["section"])), (json!(true), "working".into()));
    assert_eq!(place(&st, "ccB"), ("needs_you".into(), json!("blocked")));
    assert_eq!(st.card_get("ccB").unwrap()["reason"], "approve the edit");
    assert_eq!(place(&st, "ccC"), ("idle".into(), Value::Null));

    let plain = || roster("mizar", vec![live("ccA", Some("working")), blocked_again(), live("ccC", Some("done"))]);
    st.reconcile(&plain()).unwrap();
    assert_eq!(st.card_get("ccA").unwrap()["private"], false, "the roster's privacy is the card's");
    let mark = st.max_event_id().unwrap();
    st.reconcile(&plain()).unwrap();
    assert_eq!(st.max_event_id().unwrap(), mark, "an unchanged roster writes nothing");

    st.reconcile(&roster("lyra", vec![])).unwrap();
    assert_eq!(place(&st, "ccA").0, "working", "another node's roster leaves mizar's cards alone");
    st.reconcile(&roster("mizar", vec![live("ccA", Some("working"))])).unwrap();
    let c = st.card_get("ccC").unwrap();
    assert_eq!(s(&c["section"]), "ended");
    assert!(c["ended_at"].as_f64().is_some());
    st.reconcile(&roster("mizar", vec![live("ccA", Some("working")), live("ccC", Some("working"))])).unwrap();
    assert_eq!(place(&st, "ccC").0, "working", "a session listed again comes back");
}

#[test]
fn an_ask_waits_in_needs_you_until_the_session_works_again() {
    let (_d, st) = fresh();
    let mizar = |state| roster("mizar", vec![live("ccA", Some(state))]);
    st.reconcile(&mizar("working")).unwrap();
    let out = st.card_ask("ccA", Some("mizar"), "review", "look at the diff", None).unwrap();
    assert_eq!(out, json!({"card_id": "ccA", "section": "needs_you", "status": "review"}));
    st.reconcile(&mizar("working")).unwrap();
    assert_eq!(place(&st, "ccA"), ("needs_you".into(), json!("review")), "the turn that asked is still working: no answer yet");
    st.reconcile(&mizar("done")).unwrap();
    assert_eq!(place(&st, "ccA"), ("needs_you".into(), json!("review")), "the turn ending leaves the ask");
    assert_eq!(st.card_get("ccA").unwrap()["reason"], "look at the diff");
    st.reconcile(&mizar("working")).unwrap();
    assert_eq!(place(&st, "ccA"), ("working".into(), Value::Null));
    assert!(st.card_ask("ccA", None, "planned", "x", None).is_err());

    let out = st.card_ask("ccNew", Some("lyra"), "blocked", "need a key", None).unwrap();
    assert_eq!(out["card_id"], "ccNew", "a session the roster has not shown yet gets its card now");
    assert_eq!(st.card_get("ccNew").unwrap()["node"], "lyra");
}

#[test]
fn an_approval_holds_the_card_in_needs_you_until_none_waits() {
    let (_d, st) = fresh();
    st.reconcile(&roster("mizar", vec![live("ccA", Some("done"))])).unwrap();
    assert_eq!(st.approval_attach(Some("ccA"), "q1").unwrap().as_deref(), Some("ccA"));
    assert_eq!(st.approval_attach(None, "q9").unwrap(), None, "a request with no session has no card");
    assert_eq!(place(&st, "ccA"), ("needs_you".into(), json!("approval")));
    st.approval_attach(Some("ccA"), "q2").unwrap();
    st.approval_resolve("ccA", "q1", "approved", true).unwrap();
    assert_eq!(place(&st, "ccA"), ("needs_you".into(), json!("approval")), "another request still waits");
    assert!(st.approval_resolve("ccA", "q2", "sideways", false).is_err());
    st.approval_resolve("ccA", "q2", "denied", false).unwrap();
    assert_eq!(place(&st, "ccA"), ("idle".into(), Value::Null), "the card goes back to where its state puts it");
    assert_eq!(st.approval_resolve("nosuch", "q3", "expired", false).unwrap(), Value::Null);
}

#[test]
fn a_clear_moves_the_card_to_the_new_id_and_folds_a_card_the_new_id_got_first() {
    let (_d, st) = fresh();
    st.card_detail("ccA", Some("mizar"), Some("# Plan"), None, None).unwrap();
    st.reconcile(&roster("mizar", vec![live("ccA", Some("working")), live("ccN", Some("working"))])).unwrap();
    let mark = st.max_event_id().unwrap();
    assert_eq!(st.card_clear("ccN", "ccA", Some("mizar"), None).unwrap(), json!({"card_id": "ccA"}));
    let c = st.card_get("ccN").unwrap();
    assert_eq!((s(&c["card_id"]), s(&c["session_id"]), s(&c["plan"])), ("ccA".into(), "ccN".into(), "# Plan".into()));
    let changes = st.board_changes(mark, None).unwrap();
    let ids: Vec<(String, bool)> = changes["cards"].as_array().unwrap().iter().map(|c| (s(&c["card_id"]), c["deleted"] == true)).collect();
    assert_eq!(ids, [("ccN".to_string(), true), ("ccA".to_string(), false)]);
    st.reconcile(&roster("mizar", vec![live("ccA", Some("done")), live("ccN", Some("working"))])).unwrap();
    assert_eq!(place(&st, "ccA").0, "working", "the old id, still listed for a moment, moves nothing");
    st.reconcile(&roster("mizar", vec![live("ccN", Some("working"))])).unwrap();
    assert_eq!(place(&st, "ccA").0, "working", "the old id leaving the roster ends nothing");
}

#[test]
fn a_replayed_write_applies_once() {
    let (_d, st) = fresh();
    let a = st.card_ask("ccA", None, "blocked", "x", Some("mizar:1")).unwrap();
    let mark = st.max_event_id().unwrap();
    assert_eq!(st.card_ask("ccA", None, "review", "y", Some("mizar:1")).unwrap(), a);
    assert_eq!((st.max_event_id().unwrap(), place(&st, "ccA").1), (mark, json!("blocked")));
}

#[test]
fn detail_clips_the_plan_and_todos_and_moves_nothing() {
    let (_d, st) = fresh();
    let long = "p".repeat(25_000);
    let todos = vec![json!({"id": 1, "subject": "a", "status": "pending", "extra": true}), json!("not an item"), json!({"id": "2", "subject": null, "status": false})];
    st.card_detail("ccA", None, Some(&long), Some(&todos), None).unwrap();
    let c = st.card_get("ccA").unwrap();
    assert_eq!(c["plan"].as_str().unwrap().chars().count(), 20_000);
    assert_eq!(c["todos"], json!([{"id": "1", "subject": "a", "status": "pending"}, {"id": "2", "subject": "", "status": ""}]));
    assert_eq!(c["section"], "idle");
    let many: Vec<Value> = (0..250).map(|i| json!({"id": i.to_string(), "subject": "s", "status": "pending"})).collect();
    st.card_detail("ccA", None, None, Some(&many), None).unwrap();
    let c = st.card_get("ccA").unwrap();
    assert_eq!((c["todos"].as_array().unwrap().len(), c["plan"].as_str().unwrap().len()), (200, 20_000), "a todo update keeps the plan");
    st.card_note("ccA", None, "n0te").unwrap();
    assert_eq!(st.card_get("ccA").unwrap()["source_note"], "n0te");
}

/// The task store's last shape, as alcor holds it before the first start of the card store.
const TASK_STORE: &str = "
CREATE TABLE tasks (task_id TEXT PRIMARY KEY, title TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'task', section TEXT NOT NULL,
    status TEXT, peer TEXT, tags TEXT NOT NULL DEFAULT '[]', body_ref TEXT, meta TEXT NOT NULL DEFAULT '{}', parent_task TEXT,
    folded_into TEXT, created REAL NOT NULL, updated REAL NOT NULL, done_at REAL, body TEXT, source_note TEXT);
CREATE TABLE sessions (session_id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(task_id), role TEXT NOT NULL,
    active INTEGER NOT NULL DEFAULT 1, node TEXT, name TEXT, rc_url TEXT, started REAL NOT NULL, ended REAL, project TEXT, scope TEXT);
CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, task_id TEXT NOT NULL, ts REAL NOT NULL, kind TEXT NOT NULL, data TEXT NOT NULL DEFAULT '{}');
CREATE TABLE messages (seq INTEGER PRIMARY KEY AUTOINCREMENT, task_id TEXT NOT NULL, ts REAL NOT NULL, author TEXT, node TEXT, session_id TEXT, body TEXT NOT NULL);
CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE applied_ops (op_id TEXT PRIMARY KEY, result TEXT NOT NULL, ts REAL NOT NULL);
INSERT INTO tasks VALUES ('T1', 'redux queue', 'task', 'working', NULL, 'mizar', '[]', NULL, '{\"plan\": \"# Q\", \"todos\": [{\"id\": \"1\"}]}', NULL, NULL, 1, 5, NULL, NULL, 'n1');
INSERT INTO sessions VALUES ('ccA0', 'T1', 'main', 0, 'mizar', 'q', NULL, 1, 2, 'awm', 'dev');
INSERT INTO sessions VALUES ('ccA', 'T1', 'main', 1, 'mizar', 'q', 'https://claude.ai/code/a', 2, NULL, 'awm', 'dev');
INSERT INTO tasks VALUES ('T2', 'shipped', 'task', 'history', 'done', 'lyra', '[]', NULL, '{}', NULL, NULL, 1, 6, 6, NULL, NULL);
INSERT INTO sessions VALUES ('ccH', 'T2', 'main', 0, 'lyra', NULL, NULL, 1, 6, NULL, NULL);
INSERT INTO tasks VALUES ('T3', 'gone quiet', 'task', 'stale', NULL, 'lyra', '[]', NULL, '{}', NULL, NULL, 1, 7, NULL, NULL, NULL);
INSERT INTO sessions VALUES ('ccS1', 'T3', 'main', 0, 'lyra', NULL, NULL, 1, 3, NULL, NULL);
INSERT INTO sessions VALUES ('ccS2', 'T3', 'worker', 0, 'lyra', NULL, NULL, 2, 4, NULL, NULL);
INSERT INTO tasks VALUES ('T4', 'Agent on lyra', 'task', 'needs_you', NULL, 'lyra', '[]', NULL, '{}', NULL, NULL, 1, 8, NULL, NULL, NULL);
INSERT INTO events(task_id, ts, kind) VALUES ('T1', 1, 'open'), ('T2', 1, 'open'), ('T3', 1, 'open');
";

#[test]
fn the_task_store_becomes_session_cards_once() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("q.db");
    rusqlite::Connection::open(&path).unwrap().execute_batch(TASK_STORE).unwrap();
    let st = Store::open(&path, false).unwrap();
    let a = st.card_get("ccA").unwrap();
    assert_eq!((s(&a["title"]), s(&a["section"]), s(&a["plan"]), s(&a["source_note"])), ("q".into(), "idle".into(), "# Q".into(), "n1".into()));
    assert_eq!(a["todos"], json!([{"id": "1"}]));
    let ended = st.card_get("ccS2").unwrap();
    assert_eq!((s(&ended["section"]), ended["ended_at"].as_f64()), ("ended".into(), Some(4.0)), "a task with no live session keeps its last");
    for gone in ["ccA0", "ccH", "ccS1"] {
        assert!(st.card_get(gone).is_err(), "{gone}");
    }
    for table in ["cards", "lineage"] {
        assert_eq!(count(&st, table), 2, "{table}");
    }
    let feed = st.board_changes(0, None).unwrap();
    let ids: Vec<String> = feed["cards"].as_array().unwrap().iter().map(|c| s(&c["card_id"])).collect();
    assert_eq!(ids, ["ccA", "ccS2"], "the old feed is gone and each card is announced again");
    assert!(feed["mark"].as_i64().unwrap() > 3, "the feed's ids run on past the vault's old mark");
    let db = rusqlite::Connection::open(&path).unwrap();
    for old in ["tasks", "sessions", "messages", "kv"] {
        assert!(db.query_row("SELECT 1 FROM sqlite_master WHERE name=?", [old], |_| Ok(())).is_err(), "{old} is dropped");
    }
    drop(st);
    let again = Store::open(&path, false).unwrap();
    assert_eq!(again.board_changes(0, None).unwrap()["cards"].as_array().unwrap().len(), 2, "a second start imports nothing");
}
