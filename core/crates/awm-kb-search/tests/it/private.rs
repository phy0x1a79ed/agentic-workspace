//! A private search: what it asks of Tony, what it answers before he decides and after, and who
//! may not ask at all.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_kb_search::{Fail, Search};
use awm_kb_source::approval::{Approval, Checker, Desk, GATE};
use awm_plugin_sdk::Identity;
use awm_trust::session_grant::{testing::FakeApprover, Approver, Reply};
use serde_json::{json, Value};
use tokio::sync::Notify;

use crate::common::*;

const SESSION: &str = "cc0000000000000000000000000000000a";

/// The approver with its long poll, which [`FakeApprover`] lacks.
#[derive(Default)]
struct Tony {
    approver: FakeApprover,
    declined: Mutex<bool>,
    decided: Notify,
    asked: Notify,
}

impl Tony {
    fn requests(&self) -> usize {
        self.approver.requests.lock().unwrap().len()
    }
    fn approve(&self, rid: &str) {
        self.approver.approve(rid, GATE, HERE, SESSION, 60);
        self.decided.notify_waiters();
    }
}

impl Approver for Tony {
    fn call<'a>(&'a self, verb: &'a str, args: Value) -> Reply<'a> {
        Box::pin(async move {
            match verb {
                "approval_wait" => {
                    let decided = self.decided.notified();
                    let got = self.approver.call("approval_get", args.clone()).await?;
                    if *self.declined.lock().unwrap() {
                        return Ok(json!({"status": "denied"}));
                    }
                    if got["status"] != "pending" {
                        return Ok(got);
                    }
                    let _ = tokio::time::timeout(Duration::from_secs_f64(args["wait_s"].as_f64().unwrap()), decided).await;
                    self.approver.call("approval_get", args).await
                }
                "approval_request" => {
                    let out = self.approver.call(verb, args).await;
                    self.asked.notify_one();
                    out
                }
                _ => self.approver.call(verb, args).await,
            }
        })
    }
}

struct Asking {
    r: Rig,
    tony: Arc<Tony>,
    search: Search,
}

/// search with a desk that waits `wait`, and an alcor that holds a private copy of two journals.
async fn rig(wait: Duration) -> Asking {
    let r = crate::common::rig().await;
    r.journals.put(&[("j1", doc("Sink", "kitchen sink", "2026-03-01T10:00:00Z"))]).await;
    let tony = Arc::new(Tony::default());
    r.peers.add("alcor", true, "standby", |a| {
        if let Some(id) = a.get("id") {
            return Ok(json!({"id": id, "text": format!("from {}", a["owner"].as_str().unwrap()), "cached": "2026-12-01T10:00:00.000Z"}));
        }
        let hit = |id: &str| json!({"exact": [], "related": [{"id": id, "title": "T", "ts": "", "secret": "dropped"}], "cached": "2026-12-01T10:00:00.000Z", "veiled": true});
        Ok(json!({"capella": hit("p1"), HERE: hit("p2")}))
    });
    let mut desk = Desk::open(HERE, tony.clone(), r.dir.path().join("private-requests.json"));
    desk.wait = wait;
    let sources = vec![r.journals.clone() as Arc<dyn awm_kb_source::Source>];
    let search = Search::new(&r.dir.path().join("private"), sources, known(), None, r.gateway.clone(), r.peers.clone()).unwrap().named(HERE).with_desk(desk);
    Asking { r, tony, search }
}

fn who(trust: &str) -> Identity {
    Identity { node: HERE.into(), session: Some(SESSION.into()), trust: Some(trust.into()), ..Identity::default() }
}

impl Asking {
    async fn ask(&self, args: Value) -> Result<Value, Fail> {
        self.search.query_private(&args, &from(None), Some(&who("trusted"))).await
    }
    fn private_calls(&self) -> Vec<Value> {
        self.r.peers.calls.lock().unwrap().iter().filter(|c| c.1 == "journal_cache_private" || c.1 == "journal_cache_get").map(|c| c.2.clone()).collect()
    }
}

#[tokio::test]
async fn one_call_asks_waits_and_answers_and_the_approval_serves_the_next() {
    let a = rig(Duration::from_secs(30)).await;
    let args = json!({"query": {"text": "sink", "journals": {"project": "cedar"}}, "max": 3, "private": true});
    let (out, ()) = tokio::join!(a.ask(args.clone()), async {
        a.tony.asked.notified().await;
        assert!(a.private_calls().is_empty(), "nothing private is read before Tony decides");
        a.tony.approve("q0");
    });
    let out = out.unwrap();
    assert!(out["journals"]["exact"].is_array());
    let hit = |id: &str| json!({"exact": [], "related": [{"id": id, "title": "T", "ts": ""}], "cached": "2026-12-01T10:00:00.000Z"});
    assert_eq!(out["private"], json!({"journals@capella": hit("p1"), format!("journals@{HERE}"): hit("p2")}));

    a.ask(args).await.unwrap();
    let got = a.search.get_private(&json!({"source": "journals@capella", "id": "p1"}), Some(&who("trusted"))).await.unwrap();
    assert_eq!((&got["document"]["text"], &got["document"]["origin"]["node"]), (&json!("from capella"), &json!("capella")));
    let got = a.search.get_private(&json!({"source": "journals", "id": "p2"}), Some(&who("trusted"))).await.unwrap();
    assert_eq!(got["document"]["text"], json!(format!("from {HERE}")));
    let filed = a.tony.approver.requests.lock().unwrap().clone();
    assert_eq!(filed.len(), 1, "one approval serves the session");
    assert_eq!((&filed[0].1["session_id"], &filed[0].1["minutes"], &filed[0].1["payload"]["gate"]), (&json!(SESSION), &json!(480), &json!(GATE)));

    let calls = a.private_calls();
    assert_eq!(calls.len(), 4);
    assert_eq!((&calls[0]["query"], &calls[0]["filter"], &calls[0]["max"]), (&json!("sink"), &json!({"project": "cedar"}), &json!(3)));
    let sent: Approval = serde_json::from_value(calls[0]["approval"].clone()).unwrap();
    assert!(Checker::new(a.tony.clone()).holds(HERE, &sent).await.unwrap(), "the copies' node can check what it is sent");
}

#[tokio::test]
async fn before_tony_approves_nothing_says_whether_private_journals_exist() {
    let a = rig(Duration::from_millis(50)).await;
    let args = json!({"query": "sink", "private": true});
    for _ in 0..2 {
        let out = a.ask(args.clone()).await.unwrap();
        assert_eq!((&out["pending"], &out["request_id"], out.as_object().unwrap().len()), (&json!(true), &json!("q0"), 3));
    }
    assert_eq!(a.tony.requests(), 1, "the request stays open and is not filed again");
    *a.tony.declined.lock().unwrap() = true;
    let e = a.ask(args.clone()).await.unwrap_err();
    assert_eq!((e.class.as_str(), e.message.as_str()), ("PermissionError", "Tony did not approve a private search for this session"));
    assert!(a.private_calls().is_empty(), "no answer so far came from the copies");

    *a.tony.declined.lock().unwrap() = false;
    a.tony.approve("q0");
    assert!(a.ask(args).await.unwrap()["private"].is_object(), "an approval that comes late still serves");
}

#[tokio::test]
async fn a_call_that_cannot_be_approved_asks_tony_nothing() {
    let a = rig(Duration::from_secs(30)).await;
    let args = json!({"query": "sink", "private": true});
    let elsewhere = Identity { node: "capella".into(), ..who("trusted") };
    let shell = Identity { session: None, ..who("trusted") };
    for who in [None, Some(who("cooperative")), Some(who("untrusted")), Some(shell), Some(elsewhere)] {
        assert_eq!(a.search.query_private(&args, &from(None), who.as_ref()).await.unwrap_err().class, "PermissionError", "{who:?}");
    }
    assert_eq!(a.ask(json!({"query": {"journals": {"nonesuch": 1}}, "private": true})).await.unwrap_err().class, "QueryError");
    assert_eq!(a.search.get_private(&json!({"source": "papers", "id": "x"}), Some(&who("trusted"))).await.unwrap_err().class, "ValueError");
    a.r.peers.down.lock().unwrap().push("alcor".into());
    let e = a.ask(args).await.unwrap_err();
    assert!(e.class == "ConnectionError" && e.message.contains("alcor is down"), "{e:?}");
    assert_eq!(a.tony.requests(), 0);
}
