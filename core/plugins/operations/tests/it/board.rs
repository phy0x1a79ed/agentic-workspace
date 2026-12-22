//! The board side, against the store directly: the feed trilium drains (CONTRACT.md b11adebc
//! items 2 to 5), its golden card shape, the event hook and the push to the vault.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use awm_plugin_operations::relay::async_trait_free::BoxFut;
use awm_plugin_operations::store::{BoardEvent, LiveSession, Store};
use awm_plugin_operations::vault_push::{Pusher, Vault};
use crate::common::{s, Env, TestClock};
use serde_json::{json, Value};

const T0: f64 = 1_790_000_000.0;
const S1: &str = "cc11111111111111111111111111111111";
const S2: &str = "cc22222222222222222222222222222222";
const S3: &str = "cc33333333333333333333333333333333";
const S4: &str = "cc44444444444444444444444444444444";

fn ids(v: &Value) -> Vec<String> {
    v["cards"].as_array().unwrap().iter().map(|c| s(&c["card_id"])).collect()
}

#[test]
fn board_changes_pages_by_event_with_one_card_per_session() {
    let (dir, clock) = (tempfile::tempdir().unwrap(), TestClock::at(T0));
    let st = Store::open_with_clock(dir.path().join("q.db"), true, clock.clock()).unwrap();
    st.card_ask(S1, None, "blocked", "why", None).unwrap();
    st.card_detail(S2, None, Some("# Two"), None, None).unwrap();
    st.card_detail(S1, None, Some("# One"), None, None).unwrap();
    st.card_detail(S2, None, Some("# Two again"), None, None).unwrap();

    let p1 = st.board_changes(0, Some(3)).unwrap();
    assert_eq!((ids(&p1), p1["mark"].clone(), p1["more"].clone()), (vec![S1.to_string(), S2.to_string()], json!(3), json!(true)));
    assert_eq!(p1["cards"][0]["section"], "needs_you", "a card shows as it is now");
    let p2 = st.board_changes(3, Some(3)).unwrap();
    assert_eq!((ids(&p2), p2["mark"].clone(), p2["more"].clone()), (vec![S2.to_string(), S1.to_string()], json!(6), json!(false)));
    assert_eq!(st.board_changes(6, None).unwrap(), json!({"cards": [], "mark": 6, "more": false}));
    let one = st.board_changes(0, Some(0)).unwrap();
    assert_eq!((one["mark"].clone(), one["more"].clone()), (json!(1), json!(true)), "a limit under 1 reads 1");
}

const CARD_KEYS: [&str; 23] = ["card_id", "session_id", "node", "title", "name", "section", "status", "reason", "state", "plan", "todos",
                               "rc_url", "open", "project", "scope", "private", "source_note", "created", "updated", "ended_at", "asks", "approvals", "deleted"];

fn key_set(v: &Value) -> BTreeSet<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

/// A fixed board: every shape the feed carries, at fixed times, with synthetic ids.
async fn fixture_board() -> Value {
    let clock = TestClock::at(T0);
    let env = Env::with_clock(clock.clock());
    let (st, ap) = (env.store.clone(), env.ap.clone());
    let a2 = ap.clone();
    st.set_approvals(Arc::new(move |t: &str| a2.approvals_of(t)));
    let at = |n: f64| clock.set(T0 + n);
    let session = |id: &str, name: Option<&str>, state: &str| LiveSession {
        session_id: id.into(), name: name.map(str::to_string), link: Some(format!("https://claude.ai/code/{id}")),
        project: Some("awm".into()), scope: Some("dev".into()), state: Some(state.into()), ..LiveSession::default()
    };

    at(1.0);
    st.reconcile(&[("mizar".to_string(), vec![session(S1, Some("fix-tunnel"), "working"), session(S2, None, "done")])].into()).unwrap();
    at(2.0);
    st.card_detail(S1, None, Some("# Fix the tunnel\n\nsteps"), Some(&[json!({"id": "1", "subject": "port hooks", "status": "in_progress"})]), None).unwrap();
    at(3.0);
    ap.approval_request("window", Some("mizar"), "checks tripped", 15, json!({"gate": "vault_check"}), Some(S1), None, Some("q000000000001")).await.unwrap();
    at(4.0);
    st.card_ask(S2, None, "review", "look at the diff", None).unwrap();
    at(5.0);
    let private = LiveSession { private: true, needs: Some("approve the edit".into()), ..session(S3, Some("hush"), "blocked") };
    st.reconcile(&[("lyra".to_string(), vec![private, session(S4, Some("old-work"), "done")])].into()).unwrap();
    at(6.0);
    st.reconcile(&[("lyra".to_string(), vec![session(S3, Some("hush"), "blocked")])].into()).unwrap();
    at(7.0);
    st.card_note(S4, None, "n0000005").unwrap();
    at(8.0);
    let cleared = format!("cc{}", "5".repeat(32));
    st.card_detail(&cleared, Some("mizar"), Some("# Mine"), None, None).unwrap();
    st.card_clear(&cleared, S2, Some("mizar"), None).unwrap();
    st.board_changes(0, None).unwrap()
}

#[tokio::test]
async fn board_changes_matches_the_shared_fixture() {
    let got = fixture_board().await;
    let all: BTreeSet<String> = CARD_KEYS.iter().map(|k| k.to_string()).collect();
    for card in got["cards"].as_array().unwrap() {
        let keys = key_set(card);
        if card["deleted"] == true {
            assert_eq!(keys, ["card_id", "deleted"].iter().map(|k| k.to_string()).collect(), "{card}");
        } else {
            assert_eq!(keys, all.iter().filter(|k| *k != "deleted").cloned().collect(), "{card}");
        }
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/board_changes.json");
    let want: Option<Value> = std::fs::read_to_string(&path).ok().map(|t| serde_json::from_str(&t).unwrap());
    if want.as_ref() != Some(&got) {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("board_changes.json");
        std::fs::write(&out, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
        panic!("board_changes differs from {}: the actual feed is in {}", path.display(), out.display());
    }
}

// -- the event hook --------------------------------------------------------------------------

#[test]
fn the_event_hook_fires_once_per_event_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let st = Arc::new(Store::open(dir.path().join("q.db"), true).unwrap());
    let seen: Arc<Mutex<Vec<(BoardEvent, i64)>>> = Arc::new(Mutex::new(vec![]));
    let (weak, rec) = (Arc::downgrade(&st), seen.clone());
    st.set_on_event(Arc::new(move |e: &BoardEvent| {
        let committed = weak.upgrade().unwrap().max_event_id().unwrap();
        rec.lock().unwrap().push((e.clone(), committed));
    }));
    st.card_ask(S1, None, "blocked", "x", Some("mizar:1")).unwrap();
    let got = seen.lock().unwrap().clone();
    assert_eq!(got.iter().map(|g| (g.0.card_id.as_str(), g.0.seq)).collect::<Vec<_>>(), [(S1, 1), (S1, 2)]);
    assert!(got.iter().all(|g| g.1 == 2), "each announcement follows the commit of its whole write");
    st.card_ask(S1, None, "blocked", "x", Some("mizar:1")).unwrap();
    assert!(st.card_ask(S1, None, "dragged", "x", None).is_err());
    assert!(st.card_ask("", None, "blocked", "x", None).is_err());
    assert_eq!(seen.lock().unwrap().len(), 2, "a replayed or refused write announces nothing");
    st.card_ask(S1, None, "review", "y", None).unwrap();
    st.ops_post("vpn", "mizar", "t", "b", None).unwrap();
    let seqs: Vec<i64> = seen.lock().unwrap().iter().map(|g| g.0.seq).collect();
    assert_eq!(seqs, [1, 2, 3], "seq rises, and an Ops notice is no card event");
}

// -- the push to the vault -------------------------------------------------------------------

/// The vault's side of `board_apply` and `ops_render`, with a switch to refuse every push.
#[derive(Default)]
struct FakeVault {
    mark: Mutex<i64>,
    cards: Mutex<Vec<String>>,
    notices: Mutex<Vec<Value>>,
    down: Mutex<bool>,
}

impl Vault for FakeVault {
    fn push<'a>(&'a self, verb: &'a str, args: Value) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move {
            if *self.down.lock().unwrap() {
                return Err("deneb is down".to_string());
            }
            if verb == "ops_render" {
                self.notices.lock().unwrap().push(args["notices"].clone());
                return Ok(json!({"ok": true}));
            }
            let mut mark = self.mark.lock().unwrap();
            if args.get("base").and_then(Value::as_i64) == Some(*mark) {
                self.cards.lock().unwrap().extend(args["cards"].as_array().unwrap().iter().map(|c| s(&c["card_id"])));
                *mark = args["mark"].as_i64().unwrap();
            }
            Ok(json!({"mark": *mark}))
        })
    }
}

#[tokio::test]
async fn the_vault_catches_up_from_its_own_mark_after_a_failed_push() {
    let dir = tempfile::tempdir().unwrap();
    let st = Arc::new(Store::open(dir.path().join("q.db"), true).unwrap());
    let vault = Arc::new(FakeVault::default());
    let p = Pusher::attach(st.clone(), vault.clone());
    for i in 0..60 {
        st.card_detail(&format!("cc{i:032}"), None, Some("# P"), None, None).unwrap();
    }
    st.ops_post("disk", "alcor", "Disk", "91%", None).unwrap();
    *vault.down.lock().unwrap() = true;
    assert!(p.pass().await.is_err());
    assert!(vault.cards.lock().unwrap().is_empty());
    *vault.down.lock().unwrap() = false;
    p.pass().await.unwrap();
    assert_eq!(vault.cards.lock().unwrap().len(), 60, "every card crosses, over more than one page");
    assert_eq!(*vault.mark.lock().unwrap(), st.max_event_id().unwrap());
    assert_eq!(vault.notices.lock().unwrap().len(), 1);
    p.pass().await.unwrap();
    assert_eq!(vault.notices.lock().unwrap().len(), 1, "unchanged notices are not sent again");
    assert_eq!(vault.cards.lock().unwrap().len(), 60);
}
