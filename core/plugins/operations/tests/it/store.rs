//! The card store (fleet.md R106, queue.md R61 to R66): one card per session, placed by what
//! the store knows of the session, and the one-time import of the task store.

use awm_plugin_operations::store::{LiveSession, Roster, Store};
use crate::common::s;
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

/// alcor's queue file predates the `open_how` column: opening it adds the column and keeps its cards.
#[test]
fn a_queue_made_before_cards_carried_open_still_opens_and_takes_writes() {
    let (d, st) = fresh();
    let path = d.path().join("q.db");
    st.reconcile(&roster("mizar", vec![live("ccOld", Some("working"))])).unwrap();
    drop(st);
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute("ALTER TABLE cards DROP COLUMN open_how", []).unwrap();
    assert!(raw.prepare("SELECT open_how FROM cards").is_err(), "the file now has the previous schema");
    drop(raw);

    let st = Store::open(&path, false).unwrap();
    let old = st.card_get("ccOld").unwrap();
    assert_eq!((s(&old["section"]), old["open"].clone()), ("working".into(), Value::Null), "the old row reads with no open");
    let with_open = LiveSession { open: Some(json!({"kind": "url", "value": "http://127.0.0.1:9/x"})), ..live("ccOld", Some("working")) };
    st.reconcile(&roster("mizar", vec![with_open, live("ccNew", Some("blocked"))])).unwrap();
    assert_eq!(st.card_get("ccOld").unwrap()["open"], json!({"kind": "url", "value": "http://127.0.0.1:9/x"}));
    assert_eq!(place(&st, "ccNew").0, "needs_you");
    drop(st);
    Store::open(&path, false).unwrap().card_get("ccOld").unwrap();
}

#[test]
fn the_roster_gives_every_session_a_card_placed_by_its_state() {
    let (_d, st) = fresh();
    let full = LiveSession {
        session_id: "ccA".into(), name: Some("fix-tunnel".into()), link: Some("https://claude.ai/code/a".into()),
        open: Some(json!({"kind": "command", "value": "cxh --resume ccA"})),
        project: Some("awm".into()), scope: Some("dev".into()), state: Some("working".into()), private: true, ..LiveSession::default()
    };
    let blocked_again = || LiveSession { needs: Some("approve the edit".into()), ..live("ccB", Some("blocked")) };
    let blocked = blocked_again();
    st.reconcile(&roster("mizar", vec![full, blocked, live("ccC", Some("done"))])).unwrap();
    let a = st.card_get("ccA").unwrap();
    assert_eq!((s(&a["title"]), s(&a["node"]), s(&a["rc_url"]), s(&a["scope"])), ("fix-tunnel".into(), "mizar".into(), "https://claude.ai/code/a".into(), "dev".into()));
    assert_eq!((a["private"].clone(), s(&a["section"])), (json!(true), "working".into()));
    assert_eq!((a["open"].clone(), st.card_get("ccC").unwrap()["open"].clone()), (json!({"kind": "command", "value": "cxh --resume ccA"}), Value::Null));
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
    assert_eq!(out, json!({"card_id": "ccA", "section": "needs_you", "status": "review", "rc_url": null, "open": null}));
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
    assert_eq!(st.approval_attach(Some("ccA"), "q1", None).unwrap().as_deref(), Some("ccA"));
    assert_eq!(st.approval_attach(None, "q9", None).unwrap(), None, "a request with no session has no card");
    assert_eq!(place(&st, "ccA"), ("needs_you".into(), json!("approval")));
    st.approval_attach(Some("ccA"), "q2", None).unwrap();
    st.approval_resolve("ccA", "q1", "approved", true, None).unwrap();
    assert_eq!(place(&st, "ccA"), ("needs_you".into(), json!("approval")), "another request still waits");
    assert!(st.approval_resolve("ccA", "q2", "sideways", false, None).is_err());
    st.approval_resolve("ccA", "q2", "denied", false, None).unwrap();
    assert_eq!(place(&st, "ccA"), ("idle".into(), Value::Null), "the card goes back to where its state puts it");
    assert_eq!(st.approval_resolve("nosuch", "q3", "expired", false, None).unwrap(), Value::Null);
}

/// Each ask of the card as `(text, ended_how)`, oldest first.
fn asks(st: &Store, id: &str) -> Vec<(String, Value)> {
    st.card_get(id).unwrap()["asks"].as_array().unwrap().iter().map(|a| (s(&a["text"]), a["ended_how"].clone())).collect()
}

#[test]
fn a_card_keeps_each_ask_and_how_it_ended() {
    let (_d, st) = fresh();
    st.reconcile(&roster("mizar", vec![live("ccA", Some("done"))])).unwrap();
    st.card_ask("ccA", None, "blocked", "need a key", None).unwrap();
    st.card_ask("ccA", None, "review", "look at the diff", None).unwrap();
    st.reconcile(&roster("mizar", vec![live("ccA", Some("working"))])).unwrap();
    st.approval_attach(Some("ccA"), "q1", Some("sign in: https://viewer.test/viewer/vnc.html")).unwrap();
    assert_eq!(place(&st, "ccA"), ("needs_you".into(), json!("ask")));
    assert_eq!(st.card_get("ccA").unwrap()["reason"], "sign in: https://viewer.test/viewer/vnc.html", "an ask request is the card's ask");
    st.approval_resolve("ccA", "q0", "cancelled", false, Some("an older ask")).unwrap();
    assert_eq!(place(&st, "ccA"), ("needs_you".into(), json!("ask")), "only the ask's own request ends it");
    st.approval_resolve("ccA", "q1", "cancelled", false, Some("sign in: https://viewer.test/viewer/vnc.html")).unwrap();
    st.reconcile(&roster("mizar", vec![LiveSession { needs: Some("pick a branch".into()), ..live("ccA", Some("blocked")) }])).unwrap();
    st.reconcile(&roster("mizar", vec![])).unwrap();
    let done = json!("done");
    assert_eq!(asks(&st, "ccA"), [("need a key".into(), json!("superseded")), ("look at the diff".into(), done.clone()),
                                  ("sign in: https://viewer.test/viewer/vnc.html".into(), done)], "a turn ending blocked is no ask");
    let all = &st.card_get("ccA").unwrap()["asks"];
    assert!(all.as_array().unwrap().iter().all(|a| a["at"].as_f64().is_some() && a["ended_at"].as_f64().is_some()), "{all}");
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
