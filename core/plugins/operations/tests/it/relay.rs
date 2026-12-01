//! The node side (fleet.md R106 item 6): the outbox while alcor is away, the op_id replay,
//! the read cache and the signed orders. Ported from test_relay.py.

use std::sync::Arc;

use awm_plugin_operations::relay::{ClientError, Relay};
use crate::common::{s, Env, Flaky, ME};
use serde_json::{json, Value};

struct Pair {
    env: Env,
    link: Arc<Flaky>,
    relay: Relay,
}

fn pair() -> Pair {
    let env = Env::new();
    let link = Flaky::new(env.home.clone(), "mizar");
    let relay = Relay::open("mizar", &env.path("r.db"), link.clone()).unwrap();
    Pair { env, link, relay }
}

#[tokio::test]
async fn online_write_and_read() {
    let p = pair();
    let r = p.relay.write("card_ask", json!({"session_id": "ccA", "kind": "review", "reason": "look"})).await.unwrap();
    assert!(r.get("queued").is_none(), "{r}");
    assert_eq!(p.env.store.card_get("ccA").unwrap()["node"], "mizar", "the relay names its node");
    assert_eq!(p.relay.read("card_get", json!({"session_id": "ccA"})).await.unwrap()["status"], "review");
}

#[tokio::test]
async fn outbox_keeps_order_while_alcor_is_away() {
    let p = pair();
    p.link.set_up(false);
    let r = p.relay.write("card_ask", json!({"session_id": "ccA", "kind": "blocked", "reason": "offline"})).await.unwrap();
    assert_eq!((r["queued"].clone(), r["outbox"].clone()), (json!(true), json!(1)));
    p.relay.write("card_detail", json!({"session_id": "ccA", "plan": "# P"})).await.unwrap();
    p.relay.write("card_ask", json!({"session_id": "ccA", "kind": "review", "reason": "look"})).await.unwrap();
    assert!(p.relay.status()["alcor_down_since"].is_number());
    let stale = p.relay.read("card_get", json!({"session_id": "ccA"})).await.unwrap();
    assert_eq!(stale["stale"], true);
    p.link.set_up(true);
    assert_eq!(p.relay.flush().await, 3);
    let c = p.env.store.card_get("ccA").unwrap();
    assert_eq!((s(&c["section"]), s(&c["status"]), s(&c["plan"])), ("needs_you".into(), "review".into(), "# P".into()));
    assert_eq!(p.link.verbs(), ["card_ask", "card_detail", "card_ask"]);
    assert_eq!(p.relay.status(), json!({"node": "mizar", "outbox": 0, "refused": 0, "alcor_down_since": null}));
}

#[tokio::test]
async fn a_stale_read_carries_the_last_answer() {
    let p = pair();
    p.relay.write("card_detail", json!({"session_id": "ccA", "plan": "# P"})).await.unwrap();
    let fresh = p.relay.read("card_get", json!({"session_id": "ccA"})).await.unwrap();
    p.link.set_up(false);
    let stale = p.relay.read("card_get", json!({"session_id": "ccA"})).await.unwrap();
    assert_eq!((stale["stale"].clone(), stale["result"].clone()), (json!(true), fresh));
    assert!(stale["as_of"].is_number() && stale["alcor_down_since"].is_number());
    let never = p.relay.read("card_get", json!({"session_id": "nosuchid"})).await.unwrap();
    assert_eq!(never["result"], Value::Null);
}

#[tokio::test]
async fn lost_reply_replays_once() {
    let p = pair();
    p.link.lose_reply.store(true, std::sync::atomic::Ordering::SeqCst);
    let r = p.relay.write("card_ask", json!({"session_id": "ccA", "kind": "blocked", "reason": "x"})).await.unwrap();
    assert_eq!(r["queued"], true);
    let mark = p.env.store.max_event_id().unwrap();
    p.relay.flush().await;
    assert_eq!(p.env.store.max_event_id().unwrap(), mark, "the replay applies nothing twice");
    let ops = p.link.ops();
    assert_eq!(ops[0], ops[1], "the replay reuses the op_id");
    assert_eq!(ops[0].as_deref(), Some("mizar:1"));
}

#[tokio::test]
async fn refused_write_surfaces_and_does_not_block() {
    let p = pair();
    let e = p.relay.write("card_ask", json!({"session_id": "ccA", "kind": "planned", "reason": "x"})).await.unwrap_err();
    assert!(matches!(e, ClientError::Refused(_)), "{e:?}");
    assert_eq!(p.relay.status()["refused"], 1);
    assert_eq!(p.relay.pending(), 0);
    let next = p.relay.write("card_detail", json!({"session_id": "ccA", "plan": "after"})).await.unwrap();
    assert!(next.get("queued").is_none());
}

#[tokio::test]
async fn approvals_ride_the_outbox() {
    // A request made while alcor is away keeps its id, and only its session cancels it (R97 item 1).
    let p = pair();
    p.link.set_up(false);
    let r = p.relay.write("approval_request", json!({"kind": "vault_hold", "node": "deneb", "reason": "checks tripped", "session_id": ME})).await.unwrap();
    assert_eq!(r["queued"], true);
    let rid = s(&r["request_id"]);
    assert!(rid.starts_with('q') && rid.len() == 13, "{rid}");
    let e = p.relay.poll("approval_wait", json!({"request_id": rid, "wait_s": 0})).await.unwrap_err();
    assert!(matches!(e, ClientError::Unreachable(_)));
    p.relay.write("approval_cancel", json!({"request_id": rid, "session_id": ME})).await.unwrap();
    p.link.set_up(true);
    assert_eq!(p.relay.flush().await, 2);
    let got = p.env.ap.approval_get(&rid).unwrap();
    assert_eq!((s(&got["status"]), s(&got["requester_session"])), ("cancelled".into(), ME.into()));
    let card = p.env.store.card_get(&s(&got["card_id"])).unwrap();
    assert_eq!((s(&card["section"]), card["status"].clone(), s(&card["session_id"])), ("idle".into(), Value::Null, ME.into()),
               "the requester's own card leaves Needs you once nothing waits");
}
