//! The session verbs (queue.md R145): request_human and its DM, Tony's reply pushed back, the
//! hooks, approvals, Arbutus, and the service's caller gates. Every card here is a session's own.

use std::sync::Arc;

use awm_plugin_operations::arbutus::Approvals;
use awm_plugin_operations::front::{Front, Stamp};
use awm_plugin_operations::home::LocalClient;
use awm_plugin_operations::relay::Relay;
use awm_plugin_operations::service::{self, Ops};
use awm_plugin_operations::store::LiveSession;
use crate::common::{s, Env, FakeArbutus, FakeOutside, TestClock, A, B, DM_ACCOUNT, DM_CHANNEL, ORIGIN};
use serde_json::{json, Map, Value};

struct H {
    env: Env,
    front: Arc<Front>,
    out: Arc<FakeOutside>,
    clock: TestClock,
}

fn harness_with(arbutus: impl FnOnce(&Env) -> Option<Arc<Approvals>>) -> H {
    let env = Env::new();
    let arbutus = arbutus(&env);
    let relay = Arc::new(Relay::open("mizar", &env.path("r.db"), Arc::new(LocalClient { home: env.home.clone() })).unwrap());
    let out = FakeOutside::new();
    let clock = TestClock::at(1000.0);
    let front = Arc::new(Front {
        relay, node: "mizar".into(), outside: out.clone(), arbutus, approver_origin: ORIGIN.into(), remind_s: 60.0, clock: clock.clock(),
    });
    H { env, front, out, clock }
}

fn harness() -> H {
    harness_with(|_| None)
}

fn session(id: &str, name: &str) -> Stamp {
    Stamp { session_id: Some(id.into()), name: Some(name.into()), ..Stamp::default() }
}

/// Session A, fix-tunnel.
fn a() -> Stamp {
    session(A, "fix-tunnel")
}

/// Session B, other.
fn b() -> Stamp {
    session(B, "other")
}

/// A session on another node, as its token names it.
fn door(id: &str, node: &str) -> Stamp {
    Stamp { node: Some(node.into()), ..session(id, "remote-work") }
}

fn none() -> Stamp {
    Stamp::default()
}

impl H {
    async fn call(&self, verb: &str, st: Stamp, args: Value) -> Value {
        self.front.call(verb, &args, &st).await
    }

    fn card(&self, id: &str) -> Value {
        self.env.store.card_get(id).unwrap()
    }

    fn ops(&self) -> Ops {
        Ops { front: self.front.clone() }
    }
}

fn ok(v: &Value) -> bool {
    v["ok"] == json!(true)
}

#[tokio::test]
async fn request_human_puts_the_sessions_own_card_in_needs_you_and_dms_tony() {
    let h = harness();
    let out = h.call("request_human", a(), json!({"kind": "blocked", "reason": "needs the VPN key", "urgent": true})).await;
    assert!(ok(&out), "{out}");
    assert_eq!((s(&out["card_id"]), s(&out["section"]), s(&out["status"])), (A.into(), "needs_you".into(), "blocked".into()));
    assert_eq!(out["notified"], true);
    let dm = &h.out.dms()[0];
    assert!(dm.contains("needs the VPN key") && dm.contains("fix-tunnel") && dm.contains("aaaaaaaa"), "{dm}");
    assert_eq!(h.card(A)["reason"], "needs the VPN key");
    let out = h.call("request_human", a(), json!({"kind": "review", "summary": "look at the diff"})).await;
    assert_eq!((out["status"].clone(), h.card(A)["reason"].clone()), (json!("review"), json!("look at the diff")));
    assert!(out["notified"] == true && h.out.dms()[1].contains("look at the diff"), "every ask DMs Tony: {out}");

    let service = h.call("request_human", none(), json!({"kind": "blocked", "reason": "a seat has no scope"})).await;
    assert_eq!(service["notified"], true);
    assert!(h.out.dms()[2].starts_with("**A service**"));
    *h.out.dm_fails.lock().unwrap() = true;
    let failed = h.call("request_human", none(), json!({"reason": "again"})).await;
    assert!(!ok(&failed) && s(&failed["error"]).contains("did not go out"), "{failed}");
    assert!(!ok(&h.call("request_human", a(), json!({"kind": "blocked"})).await), "a block needs its reason");
}

fn dm(text: &str, extra: Value) -> Value {
    let mut e = json!({"account": DM_ACCOUNT, "platform": "discord", "channel_id": DM_CHANNEL, "thread_id": "", "sender_id": "u-tony",
                       "sender_bot": false, "text": text});
    e.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
    e
}

/// The reply rule: Discord names no message a DM answers, so a reply goes to the session of the
/// newest DM in that chat. A reply that names its DM, as a Slack thread does, goes to that DM's
/// session. The bot's own messages, other chats and a DM older than a day push nothing.
#[tokio::test]
async fn tonys_dm_reply_is_pushed_into_the_session_it_answers() {
    let h = harness();
    h.call("request_human", a(), json!({"kind": "blocked", "reason": "which key?"})).await;
    h.clock.advance(5.0);
    h.call("request_human", door(B, "lyra"), json!({"kind": "review", "summary": "the diff"})).await;
    assert!(h.front.dm_reply(&dm("looks good", json!({}))).await);
    assert!(h.front.dm_reply(&dm("use the old one", json!({"thread_id": "m1"}))).await);
    assert_eq!(h.out.lines(), [
        ("lyra".to_string(), B.to_string(), "Tony replied in his DM: looks good".to_string()),
        ("mizar".to_string(), A.to_string(), "Tony replied in his DM: use the old one".to_string()),
    ]);
    for ignored in [dm("x", json!({"sender_bot": true})), dm("x", json!({"channel_id": "D2"})), dm("x", json!({"account": "slack-bot"})), dm(" ", json!({}))] {
        assert!(!h.front.dm_reply(&ignored).await, "{ignored}");
    }
    h.clock.advance(crate::common::DAY);
    assert!(!h.front.dm_reply(&dm("too late", json!({}))).await, "a DM older than a day takes no reply");
    assert_eq!(h.out.lines().len(), 2);
}

#[tokio::test]
async fn approval_request_dms_tony_its_modal_and_his_reply_finds_the_session() {
    let h = harness();
    let r = h.call("approval_request", door(A, "lyra"), json!({"type": "ask", "reason": "sign in to github"})).await;
    let rid = s(&r["request_id"]);
    let msg = &h.out.dms()[0];
    assert!(msg.contains("sign in to github") && msg.contains(&format!("{ORIGIN}/modal/approve/{rid}")) && msg.contains("**lyra**"), "{msg}");
    assert_eq!(h.env.ap.approval_get(&rid).unwrap()["requester_node"], "lyra", "the request keeps the session's node");
    assert!(h.front.dm_reply(&dm("done", json!({}))).await);
    assert_eq!(h.out.lines()[0].0, "lyra");
}

#[tokio::test]
async fn a_session_through_the_door_acts_on_its_own_card() {
    let h = harness();
    let d = format!("cc{}", "d".repeat(32));
    let out = h.call("request_human", door(&d, "lyra"), json!({"kind": "blocked", "reason": "needs a key", "urgent": true})).await;
    assert!(ok(&out) && out["status"] == "blocked", "{out}");
    assert_eq!((s(&h.card(&d)["card_id"]), s(&h.card(&d)["node"])), (d.clone(), "lyra".into()));
    let dm = &h.out.dms()[0];
    assert!(dm.contains("on **lyra**") && dm.contains("dddddddd` on lyra"), "{dm}");
    let plan = h.call("hook_plan_approved", door(&d, "lyra"), json!({"plan_text": "# Next"})).await;
    assert_eq!(plan["card_id"], json!(d));
    let new = format!("cc{}", "e".repeat(32));
    let cleared = h.call("hook_session_clear", door(&new, "lyra"), json!({"parent": d})).await;
    assert_eq!(cleared["card_id"], json!(d));
    assert_eq!(s(&h.card(&new)["session_id"]), new);
}

#[tokio::test]
async fn a_plan_and_todos_land_on_the_sessions_card_seats_included() {
    let h = harness();
    let out = h.call("hook_plan_approved", a(), json!({"session_id": A, "plan_text": "# Fix the tunnel\n\nsteps"})).await;
    assert!(ok(&out) && out["card_id"] == A, "{out}");
    let card = h.card(A);
    assert_eq!(s(&card["title"]), "Fix the tunnel", "an unnamed session's card takes the plan's heading");
    assert!(s(&card["plan"]).starts_with("# Fix the tunnel"));
    let items = json!([{"id": "1", "subject": "port hooks", "status": "in_progress"}]);
    assert!(ok(&h.call("hook_todos", a(), json!({"session_id": A, "items": items})).await));
    assert_eq!(h.card(A)["todos"], items);
    assert!(!ok(&h.call("hook_todos", a(), json!({"session_id": A, "items": "x"})).await));
}

#[tokio::test]
async fn a_clear_keeps_the_session_on_its_card() {
    let h = harness();
    h.call("hook_plan_approved", a(), json!({"plan_text": "# Before the clear"})).await;
    let new = format!("cc{}", "c".repeat(32));
    let out = h.call("hook_session_clear", session(&new, "fix-tunnel"), json!({"parent": A})).await;
    assert_eq!(out["card_id"], json!(A));
    let plan = h.call("hook_plan_approved", session(&new, "fix-tunnel"), json!({"plan_text": "# Next"})).await;
    assert_eq!(plan["card_id"], json!(A), "the next plan lands on the same card");
    assert_eq!(h.card(A)["plan"], "# Next");
    assert_eq!(h.call("hook_session_clear", session(&new, "fix-tunnel"), json!({"parent": new})).await["card_id"], Value::Null, "the same id is no clear");
    let cch = Stamp { plugin: Some("cch".into()), ..none() };
    let after = format!("cc{}", "f".repeat(32));
    let out = h.call("hook_session_clear", cch.clone(), json!({"parent": new, "session_id": after})).await;
    assert_eq!(out["card_id"], json!(A), "cch's hook names the new id: {out}");
    assert_eq!(h.call("hook_session_clear", cch, json!({"parent": after})).await["card_id"], Value::Null, "a plugin's call with no session_id moves no card");
}

#[tokio::test]
async fn an_urgent_block_reminds_tony_once() {
    let h = harness();
    h.call("request_human", a(), json!({"kind": "blocked", "reason": "key expired", "urgent": true})).await;
    assert_eq!(h.front.remind_due().await, 0);
    h.clock.advance(61.0);
    assert_eq!(h.front.remind_due().await, 1);
    let last = h.out.dms().last().cloned().unwrap();
    assert!(last.starts_with("Still waiting:") && last.contains("key expired"), "{last}");
    h.clock.advance(3600.0);
    assert_eq!(h.front.remind_due().await, 0);
    assert_eq!(h.out.dms().len(), 2);
    h.call("request_human", a(), json!({"kind": "blocked", "reason": "again", "urgent": true})).await;
    let live = |state: &str| [("mizar".to_string(), vec![LiveSession { session_id: A.into(), state: Some(state.into()), ..LiveSession::default() }])].into();
    h.env.store.reconcile(&live("done")).unwrap();
    h.env.store.reconcile(&live("working")).unwrap();
    h.clock.advance(61.0);
    assert_eq!(h.front.remind_due().await, 0, "Tony answered: the session works again");
    assert_eq!(h.card(A)["section"], "working");
}

#[tokio::test]
async fn open_requests_lists_the_waiting_approvals_for_houston_alone() {
    let h = harness();
    let window = h.call("approval_request", a(), json!({"type": "window", "node": "mizar", "reason": "open it", "payload": {"gate": "test_gate"}})).await;
    h.call("approval_request", b(), json!({"type": "ask", "reason": "do it yourself"})).await;
    h.call("approval_request", none(), json!({"type": "window", "node": "mizar", "reason": "ops", "payload": {"gate": "service_window"}})).await;
    let houston = Stamp { plugin: Some("houston".into()), ..none() };
    let listed = h.ops().handle("open_requests", json!({}), houston.clone(), true, Some("houston")).await;
    assert!(ok(&listed), "{listed}");
    let rows = listed["requests"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "an ask and the Ops page's own switch are left out");
    assert_eq!((&rows[0]["request_id"], &rows[0]["session_id"]), (&window["request_id"], &json!(A)));
    assert_eq!(rows[0]["modal_url"], json!(format!("{ORIGIN}/modal/approve/{}", s(&window["request_id"]))));
    for (st, plugin) in [(a(), None), (a(), Some("houston")), (none(), Some("browser")), (none(), None)] {
        let refused = h.ops().handle("open_requests", json!({}), st, true, plugin).await;
        assert!(!ok(&refused), "{refused}");
    }
}

#[tokio::test]
async fn only_the_requesting_session_cancels() {
    let h = harness();
    let r = h.call("approval_request", a(), json!({"type": "ask", "reason": "r", "session_id": B})).await;
    assert!(ok(&r), "{r}");
    let rid = s(&r["request_id"]);
    assert_eq!(r["modal_url"], json!(format!("{ORIGIN}/modal/approve/{rid}")));
    assert_eq!(h.env.ap.approval_get(&rid).unwrap()["requester_session"], A, "a named session is ignored");
    let browser = Stamp { plugin: Some("browser".into()), ..none() };
    let filed = h.call("approval_request", browser, json!({"type": "ask", "reason": "r", "session_id": B})).await;
    let theirs = s(&filed["request_id"]);
    assert_eq!(h.env.ap.approval_get(&theirs).unwrap()["requester_session"], B, "a plugin files for the session it names");
    assert!(ok(&h.call("approval_cancel", b(), json!({"request_id": theirs})).await));
    assert!(!ok(&h.call("approval_cancel", b(), json!({"request_id": rid})).await));
    assert!(!ok(&h.call("approval_cancel", none(), json!({"request_id": rid})).await));
    let lie = h.call("approval_cancel", b(), json!({"request_id": rid, "session_id": A})).await;
    assert!(!ok(&lie) && s(&lie["error"]).contains("does not match"), "{lie}");
    let out = h.call("approval_cancel", a(), json!({"request_id": rid})).await;
    assert!(ok(&out) && out["status"] == "cancelled", "{out}");
}

#[tokio::test]
async fn arbutus_approval_posts_the_callers_shogun_request() {
    let h = harness();
    assert!(!ok(&h.call("request_human", a(), json!({"kind": "approval", "request_id": "q1"})).await), "no Arbutus here");
    let dir = tempfile::tempdir().unwrap();
    let mut fake = None;
    let h = harness_with(|e| {
        let io = FakeArbutus::new(e.ap.clone());
        fake = Some(io.clone());
        Some(Arc::new(Approvals::with_dir(io, dir.path().to_path_buf())))
    });
    let io = fake.unwrap();
    let req = h.call("approval_request", a(), json!({"type": "credential", "reason": "grow altair", "minutes": 60,
                                                          "payload": {"mint": "ssh_cert", "pubkey": crate::common::ssh_pubkey(), "nodes": ["shogun"]}})).await;
    let rid = s(&req["request_id"]);
    let out = h.call("request_human", a(), json!({"kind": "approval", "request_id": rid})).await;
    assert!(ok(&out), "{out}");
    assert_eq!(io.posts().len(), 1);
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join(format!("{rid}.json"))).unwrap()).unwrap();
    assert_eq!((s(&rec["agent"]), s(&rec["session"]), s(&rec["node"])), ("fix-tunnel".into(), A.into(), "mizar".into()));
    assert!(!ok(&h.call("request_human", b(), json!({"kind": "approval", "request_id": rid})).await), "another session's request");
}

#[tokio::test]
async fn status_and_keys_answer_from_this_node() {
    let h = harness();
    assert_eq!(h.call("status", none(), json!({})).await, json!({"ok": true, "node": "mizar", "outbox": 0, "refused": 0, "alcor_down_since": null}));
    let keys = h.call("keys", none(), json!({})).await;
    assert_eq!(keys["grant_pub"], json!(h.env.ap.keys.grant_pub_b64u()));
    assert!(s(&keys["ssh_user_ca"]).starts_with("ssh-ed25519 "));
    assert!(!ok(&h.call("drop_table", none(), json!({})).await));
}

// -- the caller gates of service::Ops::handle (test_plugin_callers.py and the revision) ------

#[tokio::test]
async fn the_operator_still_calls_them() {
    let h = harness();
    let ops = h.ops();
    assert_eq!(ops.handle("order_pull", json!({"node": "mizar"}), none(), false, None).await, json!([]));
    let order = h.env.ap.issue_order("agent", "mizar", json!({})).unwrap();
    let done = ops.handle("order_done", json!({"order_id": order["order"]["order_id"], "ok": true}), none(), false, None).await;
    assert_eq!(done["recorded"], true);
}

#[tokio::test]
async fn the_vault_verbs_refuse_a_session_or_an_as() {
    let h = harness();
    let ops = h.ops();
    for (verb, plugin) in service::NO_SESSION.map(|v| (v, Some("trilium"))) {
        let want = json!({"ok": false, "error": format!("{verb} takes this node's own services only")});
        assert_eq!(ops.handle(verb, json!({}), a(), false, plugin).await, want);
        let st = Stamp { session_id: Some(B.into()), ..Stamp::default() };
        assert_eq!(ops.handle(verb, json!({}), st, false, plugin).await, want);
        assert_eq!(ops.handle(verb, json!({}), door(A, "lyra"), false, plugin).await, want);
        assert_eq!(ops.handle(verb, json!({}), none(), true, None).await, want);
    }
}

#[tokio::test]
async fn ops_post_keeps_one_notice_per_kind_and_node() {
    let h = harness();
    let ops = h.ops();
    let post = |title: &str| json!({"kind": "vpn", "node": "mizar", "title": title, "body": "the tunnel is down"});
    assert_eq!(ops.handle("ops_post", post("VPN down"), none(), false, Some("vpn")).await, json!({"ok": true}));
    ops.handle("ops_post", post("VPN still down"), none(), false, Some("vpn")).await;
    ops.handle("ops_post", json!({"kind": "disk", "node": "lyra", "title": "Disk", "body": "91%"}), none(), false, None).await;
    let missing = ops.handle("ops_post", json!({"kind": "vpn", "node": "mizar", "title": " ", "body": "x"}), none(), false, None).await;
    assert_eq!(missing, json!({"ok": false, "error": "kind, node, title and body are required"}));
    let list = h.env.home.store.ops_list().unwrap();
    let notes: Vec<(String, String, String)> = list["notes"].as_array().unwrap().iter().map(|n| (s(&n["kind"]), s(&n["node"]), s(&n["title"]))).collect();
    assert_eq!(notes, [("disk".to_string(), "lyra".to_string(), "Disk".to_string()), ("vpn".to_string(), "mizar".to_string(), "VPN still down".to_string())]);
    let note = &list["notes"][1];
    let keys: Vec<&String> = note.as_object().map(Map::keys).unwrap().collect();
    assert_eq!(keys, ["kind", "node", "title", "body", "ts"]);
}

