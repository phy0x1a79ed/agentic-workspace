//! The approver against the soft authenticator: enrolment, the device sign-in, approval requests
//! on the requester's own card, grants, orders, the 2fa burst and the portal sign-in.
//! Every id, host and key here is synthetic.

use awm_plugin_operations::approver::{ApproverError, CHALLENGE_TTL_S, REQUEST_TTL_S, SERVICE_WINDOW_S, SESSION_TTL_S};
use awm_plugin_operations::passkeys::soft::SoftAuthenticator;
use awm_plugin_operations::store::LiveSession;
use awm_trust::grant::{b64u, unb64u, verify_grant, verify_order, Expect, GrantError};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use crate::vault_common::{env, s, AGENT_NODE, ORIGIN, PORTAL, PORTAL_NODE, RP_ID};
use crate::common::ssh_pubkey;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn code<T: std::fmt::Debug>(r: Result<T, ApproverError>) -> &'static str {
    r.expect_err("expected a refusal").code
}

fn gate() -> Value {
    json!({"gate": "test_gate"})
}

fn grant_of(got: &Value) -> &Value {
    &got["grant"]
}

// -- enrolment (R64 item 1) ----------------------------------------------------------------

#[tokio::test]
async fn enrol_link_is_single_use() {
    let e = env();
    let link = e.ap.enrol_link(15, None).unwrap();
    assert!(s(&link["url"]).starts_with(&format!("{ORIGIN}/enrol#")));
    assert_eq!(s(&link["url"]).split_once('#').unwrap().1, s(&link["token"]));
    let (device, _) = e.enrol_with(s(&link["token"]), "phone");
    assert!(device.starts_with('d'));
    assert_eq!(code(e.ap.enrol_begin(s(&link["token"]), "again")), "bad_link");
    let late = e.ap.enrol_link(60, None).unwrap();
    assert_eq!(late["expires"].as_f64().unwrap(), e.clock.now() + 15.0 * 60.0);
    e.clock.advance(16.0 * 60.0);
    assert_eq!(code(e.ap.enrol_begin(s(&late["token"]), "late")), "bad_link");
}

#[tokio::test]
async fn enrol_finish_refuses_a_bad_registration_and_a_wrong_token() {
    let e = env();
    let token = e.ap.enrol_link(15, None).unwrap()["token"].as_str().unwrap().to_string();
    let begin = e.ap.enrol_begin(&token, "phone").unwrap();
    let mut evil = SoftAuthenticator::new("https://evil.example.test", RP_ID);
    let cred = evil.register(&begin["options"]);
    assert_eq!(code(e.ap.enrol_finish(&token, s(&begin["reg_id"]), &cred, "phone", None)), "bad_passkey");
    let other = e.ap.enrol_link(15, None).unwrap()["token"].as_str().unwrap().to_string();
    let mut pk = SoftAuthenticator::new(ORIGIN, RP_ID);
    let cred = pk.register(&begin["options"]);
    assert_eq!(code(e.ap.enrol_finish(&other, s(&begin["reg_id"]), &cred, "phone", None)), "bad_link");
    // The link stays good after a failed finish.
    e.ap.enrol_finish(&token, s(&begin["reg_id"]), &cred, "phone", None).unwrap();
    assert_eq!(e.ap.devices().unwrap().as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn second_device_enrols_by_approval() {
    let e = env();
    let (_, mut pk) = e.enrol("phone");
    let ask = e.ap.enrol_ask("laptop").await.unwrap();
    let (rid, secret) = (s(&ask["request_id"]).to_string(), s(&ask["poll_secret"]).to_string());
    let st = e.ap.enrol_ask_status(&rid, &secret).unwrap();
    assert_eq!((st["status"].as_str(), &st["token"]), (Some("pending"), &Value::Null));
    let c = s(&ask["code"]).to_string();
    assert!(awm_plugin_operations::ids::is_enrol_code(&c), "{c}");
    let view = e.ap.approval_get(&rid).unwrap();
    assert_eq!((view["type"].as_str(), &view["payload"]), (Some("credential"), &json!({"mint": "enrol_token", "name": "laptop", "code": c})));
    assert_eq!(s(&view["reason"]), format!("enrol device laptop, code {c}"));
    let a = e.approval_assertion(&mut pk, &rid);
    e.ap.approve(&rid, &a).await.unwrap();
    let st = e.ap.enrol_ask_status(&rid, &secret).unwrap();
    assert_eq!(st["status"], "approved");
    let token = s(&st["token"]).to_string();
    let again = e.ap.enrol_ask_status(&rid, &secret).unwrap();
    assert_eq!(again["token"], Value::Null, "the enrol token is handed once");
    assert_eq!(code(e.ap.enrol_ask_status(&rid, "wrong")), "unknown_request");
    e.enrol_with(&token, "laptop");
    let by: Vec<Value> = e.ap.devices().unwrap().as_array().unwrap().iter().map(|d| d["enrolled_by"].clone()).collect();
    assert_eq!(by, [json!("link"), json!(rid)]);
}

#[tokio::test]
async fn the_operator_approves_an_enrolment_by_its_code() {
    let e = env();
    e.enrol("phone");
    assert_eq!(code(e.ap.enrol_approve("ABCDE").await), "unknown_request");
    let ask = e.ap.enrol_ask("laptop").await.unwrap();
    let (rid, secret) = (s(&ask["request_id"]).to_string(), s(&ask["poll_secret"]).to_string());
    e.ap.enrol_approve(&format!(" {} ", s(&ask["code"]).to_lowercase())).await.unwrap();
    assert_eq!(e.ap.approval_get(&rid).unwrap()["grant"]["grant"]["approved_by_device"], "operator@alcor");
    let st = e.ap.enrol_ask_status(&rid, &secret).unwrap();
    assert_eq!(st["status"], "approved");
    e.enrol_with(s(&st["token"]), "laptop");
    assert_eq!(code(e.ap.enrol_approve(s(&ask["code"])).await), "unknown_request", "a decided request is gone");
    let late = e.ap.enrol_ask("tablet").await.unwrap();
    e.clock.advance(REQUEST_TTL_S + 1.0);
    assert_eq!(code(e.ap.enrol_approve(s(&late["code"])).await), "unknown_request", "an expired request is gone");
}

#[tokio::test]
async fn devices_say_whether_their_key_syncs() {
    use awm_plugin_operations::passkeys::soft::{BE, UP, UV};
    let e = env();
    e.enrol("hello");
    let mut pk = SoftAuthenticator::new(ORIGIN, RP_ID);
    pk.flags = UP | UV | BE;
    e.enrol_key(s(&e.ap.enrol_link(15, None).unwrap()["token"]), "phone", pk);
    let keys = |ap: &awm_plugin_operations::approver::Approver| -> Vec<Value> { ap.devices().unwrap().as_array().unwrap().iter().map(|d| d["key"].clone()).collect() };
    assert_eq!(keys(&e.ap), [json!("this device"), json!("synced")]);
    // An approver.db from before the synced column: open adds it, and the old keys read unknown.
    rusqlite::Connection::open(e.dir.path().join("approver.db")).unwrap().execute_batch("ALTER TABLE credentials DROP COLUMN synced").unwrap();
    assert_eq!(keys(&e.reopen()), [json!("unknown"), json!("unknown")]);
}

// -- the device sign-in (R84 items 1-2) ------------------------------------------------------

#[tokio::test]
async fn sessions_last_12_hours_and_end() {
    let e = env();
    let (d, _) = e.enrol("phone");
    let c = e.ap.session_new(&d, Some("203.0.113.5")).unwrap();
    assert_eq!(e.ap.session_device(&c).unwrap().as_deref(), Some(d.as_str()));
    assert_eq!(e.ap.session_device("not-a-cookie").unwrap(), None);
    assert_eq!(e.ap.session_device(&b64u(&[7u8; 32])).unwrap(), None);
    e.clock.advance(SESSION_TTL_S - 1.0);
    assert!(e.ap.session_device(&c).unwrap().is_some());
    e.clock.advance(2.0);
    assert_eq!(e.ap.session_device(&c).unwrap(), None);
    let c2 = e.ap.session_new(&d, None).unwrap();
    e.ap.session_end(&c2).unwrap();
    assert_eq!(e.ap.session_device(&c2).unwrap(), None);
}

#[tokio::test]
async fn only_the_cookies_hash_is_stored() {
    let e = env();
    let (d, _) = e.enrol("phone");
    let c = e.ap.session_new(&d, None).unwrap();
    let raw = unb64u(&c).unwrap();
    assert_eq!(raw.len(), 32);
    let db = rusqlite::Connection::open(e.dir.path().join("approver.db")).unwrap();
    let (sha, device, created, expires): (String, String, f64, f64) =
        db.query_row("SELECT id_sha, device, created, expires FROM device_sessions", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
    assert_eq!(sha, hex::encode(Sha256::digest(&raw)));
    assert_eq!(device, d);
    assert_eq!(expires - created, SESSION_TTL_S);
    drop(db);
    for f in ["approver.db", "approver.db-wal"] {
        if let Ok(bytes) = std::fs::read(e.dir.path().join(f)) {
            assert!(!bytes.windows(c.len()).any(|w| w == c.as_bytes()), "{f} holds the cookie");
            assert!(!bytes.windows(raw.len()).any(|w| w == raw.as_slice()), "{f} holds the raw cookie");
        }
    }
}

#[tokio::test]
async fn signin_takes_one_tap_and_a_nonce_once() {
    let e = env();
    let (d, mut pk) = e.enrol("phone");
    let b = e.ap.signin_begin().unwrap();
    assert_eq!(b["options"]["userVerification"], "required");
    let a = pk.assert(&b["options"]);
    let (device, cookie) = e.ap.signin_finish(s(&b["nonce"]), &a, Some("203.0.113.5")).unwrap();
    assert_eq!(device, d);
    assert_eq!(e.ap.session_device(&cookie).unwrap().as_deref(), Some(d.as_str()));
    let again = pk.assert(&b["options"]);
    assert_eq!(code(e.ap.signin_finish(s(&b["nonce"]), &again, None)), "bad_login");
    let b = e.ap.signin_begin().unwrap();
    let a = pk.assert(&b["options"]);
    e.clock.advance(CHALLENGE_TTL_S + 1.0);
    assert_eq!(code(e.ap.signin_finish(s(&b["nonce"]), &a, None)), "bad_login");
    assert_eq!(code(e.ap.spend("never-issued")), "bad_login");
}

#[tokio::test]
async fn signin_refuses_an_assertion_over_another_nonce() {
    let e = env();
    let (_, mut pk) = e.enrol("phone");
    let b1 = e.ap.signin_begin().unwrap();
    let b2 = e.ap.signin_begin().unwrap();
    let a = pk.assert(&b1["options"]);
    assert_eq!(code(e.ap.signin_finish(s(&b2["nonce"]), &a, None)), "bad_passkey");
}

// -- portal sign-in (R84) ------------------------------------------------------------------

#[tokio::test]
async fn portal_grant_verifies_against_the_grant_key() {
    let e = env();
    let (d, _) = e.enrol("phone");
    let url = e.ap.portal_grant(&format!("https://{PORTAL}/trilium/?x=1"), &d).unwrap();
    let prefix = format!("https://{PORTAL}/__auth/portal?");
    assert!(url.starts_with(&prefix), "{url}");
    let q: std::collections::HashMap<String, String> = url::form_urlencoded::parse(&url.as_bytes()[prefix.len()..]).into_owned().collect();
    // As Python: the return is the path alone.
    assert_eq!(q["next"], "/trilium/");
    assert!(url.ends_with("&next=%2Ftrilium%2F"), "{url}");
    let grant: Value = serde_json::from_slice(&unb64u(&q["grant"]).unwrap()).unwrap();
    let payload = json!({"site": PORTAL, "return": "/trilium/"});
    let body = verify_grant(&grant, &e.grant_pub(), &Expect { kind: Some("portal_login"), node: Some(PORTAL_NODE), payload: Some(&payload), ..Expect::default() }, e.now()).unwrap();
    assert_eq!(body["approved_by_device"], d.as_str());
    assert_eq!(body["not_after"].as_i64().unwrap() - body["not_before"].as_i64().unwrap(), 60);
    assert!(verify_grant(&grant, &e.grant_pub(), &Expect::default(), e.now() + 61).is_err());
    assert_eq!(e.ap.portal(&format!("https://{PORTAL}")).unwrap(), (PORTAL.to_string(), PORTAL_NODE.to_string(), "/".to_string()));
}

#[tokio::test]
async fn an_act_grant_takes_its_own_tap_and_names_one_browser_of_one_portal() {
    let e = env();
    let (d, mut pk) = e.enrol("phone");
    let begin = || e.ap.act_begin(PORTAL, "browser-1").unwrap();
    let b = begin();
    let a = pk.assert(&b["options"]);
    let out = e.ap.act_finish(s(&b["nonce"]), PORTAL, "browser-1", &a).unwrap();
    let grant: Value = serde_json::from_slice(&unb64u(s(&out["grant"])).unwrap()).unwrap();
    let payload = json!({"site": PORTAL, "nonce": "browser-1"});
    let body = verify_grant(&grant, &e.grant_pub(), &Expect { kind: Some("houston_act"), node: Some(PORTAL_NODE), subject: Some("tony"), payload: Some(&payload) }, e.now()).unwrap();
    assert_eq!(body["approved_by_device"], d.as_str());
    assert_eq!(code(e.ap.act_finish(s(&b["nonce"]), PORTAL, "browser-1", &a)), "bad_login");
    let b = begin();
    let a = pk.assert(&b["options"]);
    assert_eq!(code(e.ap.act_finish(s(&b["nonce"]), PORTAL, "browser-2", &a)), "bad_passkey");
    let (b, sign_in) = (begin(), e.ap.signin_begin().unwrap());
    let a = pk.assert(&sign_in["options"]);
    assert_eq!(code(e.ap.act_finish(s(&b["nonce"]), PORTAL, "browser-1", &a)), "bad_passkey");
    assert_eq!(code(e.ap.act_begin("evil.example.test", "browser-1")), "bad_request");
}

#[tokio::test]
async fn portal_takes_only_a_known_https_portal() {
    let e = env();
    for next in [
        "https://evil.example.test/trilium/".to_string(),
        format!("http://{PORTAL}/trilium/"),
        format!("https://{PORTAL}:8443/"),
        format!("https://{PORTAL}//evil.example.test/x"),
        "javascript:alert(1)".into(),
        String::new(),
        "/trilium/".into(),
    ] {
        let err = e.ap.portal(&next).expect_err(&next);
        assert_eq!(err.code, "bad_request", "{next}");
        assert!(err.message.contains("known portal"), "{next}: {}", err.message);
    }
}

/// `(type, node, minutes, payload, request_id)`.
type Case<'a> = (&'a str, Option<&'a str>, i64, Value, Option<&'a str>);

// -- approval requests on the requester's task (fleet.md R97 item 1) -----------------------------

#[tokio::test]
async fn request_validation() {
    let e = env();
    let pubkey = ssh_pubkey();
    let ssh = |extra: Value| {
        let mut p = json!({"mint": "ssh_cert"});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    let plugins = |list: Value| json!({"gate": "plugin_commits", "plugins": list});
    let profile = |node: &str, session: &str| json!({"gate": "browser_profile", "node": node, "session_id": session});
    let cases: Vec<Case> = vec![
        ("nope", None, 30, json!({}), None),
        ("admin_ssh", None, 30, ssh(json!({"pubkey": pubkey, "nodes": ["alcor"]})), None),
        ("window", None, 30, json!({}), None),
        ("window", None, 30, json!({"gate": "has space"}), None),
        ("credential", None, 30, json!({"pubkey": pubkey, "nodes": ["alcor"]}), None),
        ("credential", None, 30, json!({"mint": "root_password"}), None),
        ("credential", None, 30, ssh(json!({"pubkey": "x", "nodes": ["alcor"]})), None),
        ("credential", None, 30, ssh(json!({"pubkey": "ssh-ed25519 AAAA", "nodes": []})), None),
        ("credential", None, 30, ssh(json!({"pubkey": pubkey, "nodes": ["Not_A_Node"]})), None),
        ("credential", None, 30, ssh(json!({"pubkey": pubkey})), None),
        ("window", Some("mizar"), 5, gate(), None),
        ("window", Some("mizar"), 14, gate(), None),
        ("window", Some("mizar"), 1441, gate(), None),
        ("window", Some("Bad Node"), 30, gate(), None),
        ("window", Some("altair"), 30, profile("mizar", "cc-1"), None),
        ("window", None, 30, profile("altair", "cc-1"), None),
        ("window", Some("altair"), 30, profile("altair", "cc 1"), None),
        ("ask", Some("deneb"), 30, json!(["not", "an", "object"]), None),
        ("window", None, 30, plugins(json!([])), None),
        ("window", None, 30, plugins(json!([{"plugin": "zotero", "commit": "abc"}])), None),
        ("window", None, 30, plugins(json!([{"plugin": "zotero", "commit": A}, {"plugin": "zotero", "commit": B}])), None),
        ("window", None, 30, plugins(json!([{"plugin": "zotero", "commit": A, "extra": 1}])), None),
        ("window", None, 30, plugins(json!([{"plugin": "zotero", "commit": A, "from": "abc"}])), None),
        ("window", None, 30, plugins(json!([{"plugin": "Zotero", "commit": A}])), None),
        ("ask", Some("deneb"), 30, json!({}), Some("bad")),
        ("ask", Some("deneb"), 30, json!({}), Some("qtooshort")),
        ("credential", None, 30, json!({"mint": "enrol_token", "name": "x"}), None),
        ("credential", None, 30, json!({"mint": "enrol_token", "code": "ABCD"}), None),
        ("credential", None, 30, json!({"mint": "enrol_token", "code": "ABCDO"}), None),
        ("credential", None, 30, json!({"mint": "enrol_token", "code": "abcde"}), None),
    ];
    for (ty, node, minutes, payload, rid) in cases {
        let r = e.ap.approval_request(ty, node, "r", minutes, payload.clone(), None, None, rid).await;
        assert_eq!(code(r), "bad_request", "{ty} {node:?} {minutes} {payload} {rid:?}");
    }
    for m in [15, 1440] {
        e.ap.approval_request("window", Some("mizar"), "r", m, gate(), None, None, None).await.unwrap();
    }
    for g in ["browser_profile", "tony_accounts", "a_gate_nobody_named_before"] {
        e.ap.approval_request("window", Some("altair"), "r", 480, json!({"gate": g, "node": "altair", "session_id": "cc-1"}), None, None, None).await.unwrap();
    }
    e.ap.approval_request("ask", None, "r", 15, Value::Null, None, None, None).await.unwrap();
}

#[tokio::test]
async fn a_request_holds_the_requesters_card_in_needs_you_and_its_decision_is_pushed() {
    let e = env();
    let r1 = e.ap.approval_request("window", Some("mizar"), "needs high", 30, gate(), Some("cc-1"), Some("lyra"), None).await.unwrap();
    let task = s(&r1["card_id"]).to_string();
    assert_eq!(task, "cc-1", "the requester's session is its card");
    let card = e.store.card_get(&task).unwrap();
    assert_eq!((card["section"].as_str(), card["status"].as_str()), (Some("needs_you"), Some("approval")));
    let r2 = e.hold(Some("cc-1")).await;
    assert_eq!(r2["card_id"], task.as_str());
    assert_eq!(r1["expires"].as_f64().unwrap(), e.clock.now() + REQUEST_TTL_S);

    let (d, mut pk) = e.enrol("phone");
    let a = e.approval_assertion(&mut pk, s(&r1["request_id"]));
    e.ap.approve(s(&r1["request_id"]), &a).await.unwrap();
    assert_eq!(e.store.card_get(&task).unwrap()["section"], "needs_you", "another request of the card still waits");
    e.clock.advance(5.0);
    e.ap.reject(s(&r2["request_id"]), &d).await.unwrap();
    let card = e.store.card_get(&task).unwrap();
    assert_eq!((card["section"].as_str(), card["status"].clone()), (Some("idle"), Value::Null));
    let lines = e.tools.lines(2).await;
    assert_eq!(lines, [
        (Some("lyra".to_string()), "cc-1".to_string(), format!("Tony approved your request {} (needs high). The grant holds for 30 minutes.", s(&r1["request_id"]))),
        (None, "cc-1".to_string(), format!("Tony denied your request {} (checks tripped). Nothing was granted.", s(&r2["request_id"]))),
    ], "the session that asked hears each decision, on its own node");

    let list = e.ap.approvals_of(&task);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["request_id"], r1["request_id"]);
    assert_eq!(list[0]["state"], "approved");
    assert_eq!(list[0]["summary"], "test_gate: needs high (30 min)");
    assert_eq!(list[1]["state"], "rejected");
    assert_eq!(list[1]["summary"], "vault_check: checks tripped (30 min)");
    for row in &list {
        let keys: Vec<&String> = row.as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 5, "{row}");
        assert!(row["requested_at"].as_f64().is_some() && row["decided_at"].as_f64().is_some(), "{row}");
    }
    assert!(list[1]["decided_at"].as_f64() > list[0]["decided_at"].as_f64());
}

#[tokio::test]
async fn sweep_expires_and_a_decided_request_stays_decided() {
    let e = env();
    let (_, mut pk) = e.enrol("phone");
    let r = e.hold(Some("cc-1")).await;
    let rid = s(&r["request_id"]).to_string();
    let a = e.approval_assertion(&mut pk, &rid);
    assert!(e.ap.next_expiry().is_some());
    e.clock.advance(REQUEST_TTL_S + 1.0);
    e.ap.sweep().await;
    assert_eq!(e.ap.approval_get(&rid).unwrap()["status"], "expired");
    assert_eq!(e.ap.next_expiry(), None);
    assert_eq!(e.store.card_get(s(&r["card_id"])).unwrap()["section"], "idle");
    assert_eq!(code(e.ap.approve(&rid, &a).await), "decided");
    assert_eq!(code(e.ap.reject(&rid, "dX").await), "decided");
}

#[tokio::test]
async fn reject_and_wait() {
    let e = env();
    let (d, _) = e.enrol("phone");
    let r = e.ap.approval_request("window", Some("mizar"), "r", 30, gate(), None, None, None).await.unwrap();
    let rid = s(&r["request_id"]).to_string();
    let pending = e.ap.approval_wait(&rid, 0.0).await.unwrap();
    assert_eq!(pending["status"], "pending");
    let out = e.ap.reject(&rid, &d).await.unwrap();
    assert_eq!(out["status"], "denied");
    let got = e.ap.approval_wait(&rid, 1.0).await.unwrap();
    assert_eq!(got["status"], "denied");
    assert_eq!(got["grant"], Value::Null);
    assert_eq!(code(e.ap.reject(&rid, &d).await), "decided");
    assert_eq!(code(e.ap.approval_get("qZZZZZZZZZZZZ")), "unknown_request");
}

#[tokio::test]
async fn only_the_requester_cancels() {
    let e = env();
    let me = format!("cc{}", "1".repeat(32));
    let r = e.ap.approval_request("window", Some("mizar"), "r", 30, gate(), Some(&me), None, None).await.unwrap();
    let rid = s(&r["request_id"]).to_string();
    for who in [None, Some(format!("cc{}", "2".repeat(32)))] {
        assert_eq!(code(e.ap.approval_cancel(&rid, who.as_deref()).await), "not_requester");
    }
    let anon = e.hold(None).await;
    assert_eq!(code(e.ap.approval_cancel(s(&anon["request_id"]), None).await), "not_requester");
    let out = e.ap.approval_cancel(&rid, Some(&me)).await.unwrap();
    assert_eq!(out["status"], "cancelled");
    assert_eq!(e.store.card_get(s(&r["card_id"])).unwrap()["section"], "idle");
    assert_eq!(e.ap.approvals_of(s(&r["card_id"]))[0]["state"], "cancelled");
}

#[tokio::test]
async fn a_waiting_request_wakes_on_decision() {
    let e = env();
    let (_, mut pk) = e.enrol("phone");
    let r = e.ap.approval_request("window", None, "r", 30, gate(), None, None, None).await.unwrap();
    let rid = s(&r["request_id"]).to_string();
    let ap = e.ap.clone();
    let id = rid.clone();
    let waiter = tokio::spawn(async move { ap.approval_wait(&id, 30.0).await });
    let a = e.approval_assertion(&mut pk, &rid);
    e.ap.approve(&rid, &a).await.unwrap();
    let got = tokio::time::timeout(std::time::Duration::from_secs(2), waiter).await.unwrap().unwrap().unwrap();
    assert_eq!(got["status"], "approved");
}

// -- approvals and grants ----------------------------------------------------------------------

#[tokio::test]
async fn an_assertion_for_one_request_is_refused_on_another() {
    let e = env();
    let (_, mut pk) = e.enrol("phone");
    let ra = e.hold(None).await;
    let rb = e.hold(None).await;
    let for_a = e.approval_assertion(&mut pk, s(&ra["request_id"]));
    assert_eq!(code(e.ap.approve(s(&rb["request_id"]), &for_a).await), "bad_passkey");
    assert_eq!(e.ap.approval_get(s(&rb["request_id"])).unwrap()["status"], "pending");
    assert_eq!(code(e.ap.approve(s(&rb["request_id"]), &Value::Null).await), "need_passkey");
    let mut stranger = SoftAuthenticator::new(ORIGIN, RP_ID);
    let unknown = e.approval_assertion(&mut stranger, s(&rb["request_id"]));
    assert_eq!(code(e.ap.approve(s(&rb["request_id"]), &unknown).await), "unknown_passkey");
    e.ap.approve(s(&ra["request_id"]), &for_a).await.unwrap();
}

#[tokio::test]
async fn a_replayed_sign_count_is_refused() {
    let e = env();
    let (_, mut pk) = e.enrol("phone");
    let ra = e.hold(None).await;
    let rb = e.hold(None).await;
    let old_b = e.approval_assertion(&mut pk, s(&rb["request_id"]));
    let a = e.approval_assertion(&mut pk, s(&ra["request_id"]));
    e.ap.approve(s(&ra["request_id"]), &a).await.unwrap();
    let err = e.ap.approve(s(&rb["request_id"]), &old_b).await.expect_err("replayed count");
    assert_eq!(err.code, "bad_passkey");
    assert!(err.message.contains("sign count"), "{}", err.message);
}

#[tokio::test]
async fn admin_ssh_grant_and_certificate() {
    let e = env();
    let (d, mut pk) = e.enrol("phone");
    let pubkey = ssh_pubkey();
    let payload = json!({"mint": "ssh_cert", "pubkey": pubkey, "nodes": ["capella", "altair"]});
    let r = e.ap.approval_request("credential", None, "fix sshd", 30, payload.clone(), Some("cc-123"), None, None).await.unwrap();
    let card = e.store.card_get(s(&r["card_id"])).unwrap();
    assert_eq!((card["section"].as_str(), card["status"].as_str()), (Some("needs_you"), Some("approval")));
    let rid = s(&r["request_id"]).to_string();
    let a = e.approval_assertion(&mut pk, &rid);
    let out = e.ap.approve(&rid, &a).await.unwrap();
    assert_eq!(out["status"], "approved");
    let got = e.ap.approval_get(&rid).unwrap();
    assert_eq!(got["status"], "approved");
    let gp = e.grant_pub();
    let body = verify_grant(grant_of(&got), &gp, &Expect { kind: Some("credential"), node: Some("altair"), subject: Some("cc-123"), payload: Some(&payload) }, e.now()).unwrap();
    assert_eq!(body["not_after"].as_i64().unwrap() - body["not_before"].as_i64().unwrap(), 30 * 60);
    assert_eq!(body["not_before"].as_i64().unwrap(), e.now());
    assert_eq!(body["approved_by_device"], d.as_str());
    assert_eq!(body["request_id"], rid.as_str());
    assert_eq!(body["nodes"], json!(["altair", "capella"]));
    assert_eq!(verify_grant(grant_of(&got), &gp, &Expect { node: Some("deneb"), ..Expect::default() }, e.now()), Err(GrantError::WrongNode("deneb".into())));
    assert!(verify_grant(grant_of(&got), &gp, &Expect::default(), e.now() + 30 * 60).is_err(), "the grant lasts its minutes");
    let mut tampered = grant_of(&got).clone();
    tampered["grant"]["not_after"] = json!(body["not_after"].as_i64().unwrap() + 1);
    assert_eq!(verify_grant(&tampered, &gp, &Expect::default(), e.now()), Err(GrantError::BadSignature));
    assert_eq!(got["ssh_cert"], got["cert"]);
    let cert = ssh_key::Certificate::from_openssh(s(&got["cert"])).unwrap();
    assert_eq!(cert.valid_principals(), ["admin@altair", "admin@capella"]);
    assert_eq!(cert.key_id(), s(&body["grant_id"]));
    assert_eq!(cert.valid_after() as i64, body["not_before"].as_i64().unwrap());
    assert_eq!(cert.valid_before() as i64, body["not_after"].as_i64().unwrap());
    let ca = ssh_key::PublicKey::from_openssh(&e.ap.keys.ssh_ca_pub()).unwrap();
    assert_eq!(cert.signature_key(), ca.key_data());
    let view = e.ap.approval_view(&rid).unwrap();
    assert!(view.get("grant").is_none() && view.get("cert").is_none() && view.get("ssh_cert").is_none(), "{view}");
}

#[tokio::test]
async fn a_window_grant_covers_exactly_its_payload() {
    let e = env();
    let (_, mut pk) = e.enrol("phone");
    let payload = json!({"gate": "plugin_commits", "change": "c1", "plugins": [
        {"plugin": "zotero", "commit": B, "from": A},
        {"plugin": "engcyc", "commit": A, "source": "git@example.test:engcyc.git"}]});
    let r = e.ap.approval_request("window", Some("mizar"), "zotero sync and a new engcyc", 30, payload.clone(), None, None, None).await.unwrap();
    let rid = s(&r["request_id"]).to_string();
    let a = e.approval_assertion(&mut pk, &rid);
    e.ap.approve(&rid, &a).await.unwrap();
    let got = e.ap.approval_get(&rid).unwrap();
    let expect = Expect { kind: Some("window"), node: Some("mizar"), payload: Some(&payload), ..Expect::default() };
    verify_grant(grant_of(&got), &e.grant_pub(), &expect, e.now()).unwrap();
    let other = json!({"gate": "plugin_commits", "change": "c2", "plugins": payload["plugins"]});
    assert_eq!(verify_grant(grant_of(&got), &e.grant_pub(), &Expect { payload: Some(&other), ..expect }, e.now()), Err(GrantError::WrongPayload));
}

// -- asks (approval-fulfils) ---------------------------------------------------------------------

#[tokio::test]
async fn an_ask_is_the_cards_ask_until_its_requester_ends_it_or_a_newer_one_comes() {
    let e = env();
    let me = format!("cc{}", "1".repeat(32));
    let old = e.ap.approval_request("ask", Some("mizar"), "sign in to github", 15, json!({"seat": "s1"}), Some(&me), None, None).await.unwrap();
    let card = e.store.card_get(&me).unwrap();
    assert_eq!((card["status"].as_str(), card["reason"].as_str()), (Some("ask"), Some("sign in to github")));
    assert!(e.ap.approvals_of(&me).is_empty(), "an ask is no approval");
    assert_eq!(code(e.ap.approve_options(s(&old["request_id"]))), "bad_request", "an ask takes no passkey");
    let new = e.ap.approval_request("ask", Some("mizar"), "pass the captcha", 15, Value::Null, Some(&me), None, None).await.unwrap();
    assert_eq!(e.ap.approval_get(s(&old["request_id"])).unwrap()["status"], "superseded");
    assert_eq!(e.store.card_get(&me).unwrap()["reason"], "pass the captcha");
    assert_eq!(e.ap.approval_cancel(s(&new["request_id"]), Some(&me)).await.unwrap()["status"], "cancelled");
    let card = e.store.card_get(&me).unwrap();
    assert_eq!(card["section"], "idle");
    let late = e.ap.approval_request("ask", Some("mizar"), "approve the merge", 15, Value::Null, Some(&me), None, None).await.unwrap();
    e.clock.advance(REQUEST_TTL_S + 1.0);
    e.ap.sweep().await;
    assert_eq!(e.ap.approval_get(s(&late["request_id"])).unwrap()["status"], "expired");
    let live = LiveSession { session_id: me.clone(), ..LiveSession::default() };
    e.store.reconcile(&[("mizar".to_string(), vec![live])].into()).unwrap();
    let last = e.ap.approval_request("ask", Some("mizar"), "pick a branch", 15, Value::Null, Some(&me), None, None).await.unwrap();
    let out = e.store.reconcile(&[("mizar".to_string(), vec![])].into()).unwrap();
    let ended: Vec<String> = serde_json::from_value(out["ended"].clone()).unwrap();
    assert_eq!(ended, [s(&card["card_id"])]);
    e.ap.end_asks_of(&ended).await;
    assert_eq!(e.ap.approval_get(s(&last["request_id"])).unwrap()["status"], "cancelled", "an ended session's ask closes with it");
    let how: Vec<Value> = e.store.card_get(&me).unwrap()["asks"].as_array().unwrap().iter().map(|a| a["ended_how"].clone()).collect();
    assert_eq!(how, [json!("superseded"), json!("done"), json!("expired"), json!("session_ended")]);
}

// -- orders (R97: alcor never acts on another node) ----------------------------------------------

#[tokio::test]
async fn agent_opens_a_card_and_an_order_the_node_verifies() {
    let e = env();
    assert_eq!(code(e.ap.agent("deneb", None, None, None, None).await), "not_allowed");
    assert_eq!(code(e.ap.agent("Bad Node", None, None, None, None).await), "not_allowed");
    let long = "n".repeat(65);
    for bad in ["", "has space", "x/../y", long.as_str()] {
        assert_eq!(code(e.ap.agent(AGENT_NODE, None, None, None, Some(bad)).await), "bad_request", "{bad:?}");
    }
    for (model, effort) in [(Some("gpt"), None), (Some(""), None), (None, Some("xhigh")), (None, Some("High"))] {
        assert_eq!(code(e.ap.agent(AGENT_NODE, None, model, effort, None).await), "bad_request", "{model:?} {effort:?}");
    }
    assert!(e.ap.order_pull(AGENT_NODE, None, 0.0).await.unwrap().as_array().unwrap().is_empty(), "a refused agent issues no order");
    let out = e.ap.agent(AGENT_NODE, None, None, None, Some("note_1-x")).await.unwrap();
    assert!(out.get("task_id").is_none() && out.get("card_id").is_none(), "an order makes no card: {out}");
    let envs = e.ap.order_pull(AGENT_NODE, None, 0.0).await.unwrap();
    let envs = envs.as_array().unwrap();
    assert_eq!(envs.len(), 1);
    let gp = e.grant_pub();
    let body = verify_order(&envs[0], &gp, AGENT_NODE, e.now()).unwrap();
    assert_eq!(body["kind"], "agent");
    assert_eq!(body["order_id"], out["order_id"]);
    assert_eq!(body["payload"], json!({"node": AGENT_NODE, "note_id": "note_1-x"}));
    assert_eq!(body["not_after"].as_i64().unwrap(), e.now() + 600);
    assert!(matches!(verify_order(&envs[0], &gp, "deneb", e.now()), Err(GrantError::WrongOrderNode { .. })));
    assert_eq!(verify_order(&envs[0], &gp, AGENT_NODE, e.now() + 600), Err(GrantError::Expired));
    let row = e.ap.order_get(s(&body["order_id"])).unwrap().unwrap();
    assert!(row["pulled_at"].as_f64().is_some());

    let plain = e.ap.agent(AGENT_NODE, None, Some("sonnet"), Some("low"), None).await.unwrap();
    let envs = e.ap.order_pull(AGENT_NODE, None, 0.0).await.unwrap();
    let last = envs.as_array().unwrap().iter().find(|x| x["order"]["order_id"] == plain["order_id"]).unwrap().clone();
    assert_eq!(last["order"]["payload"], json!({"node": AGENT_NODE, "model": "sonnet", "effort": "low"}));
}

/// The three harnesses of `reflection models`, as a status report carries them (hand-written for Codex and DeepSeek).
fn report_of_three(e: &crate::vault_common::Env) {
    let report: Value = serde_json::from_str(include_str!("../fixtures/harnesses_report.json")).unwrap();
    let nodes = json!({"nodes": [{"node": AGENT_NODE, "harnesses": report["harnesses"]}, {"node": "silent"}]});
    e.ap.set_harnesses(awm_plugin_operations::service::harnesses_of(&nodes));
}

#[tokio::test]
async fn a_start_must_match_the_target_nodes_catalogue_exactly() {
    let e = env();
    report_of_three(&e);
    // (platform, model, effort): a model the node does not list, an effort the model lacks, a model of
    // another harness, a model that cannot start now, a harness the node lacks, a non-Claude start with no model.
    for (platform, model, effort) in [
        (None, Some("opus-5"), None), (Some("cx"), Some("gpt-9"), None),
        (Some("ds"), Some("deepseek/deepseek-v4.1-flash-1214"), Some("high")), (None, Some("gpt-5.2-codex"), None),
        (Some("cc"), Some("gpt-5.2-codex"), None), (Some("cx"), Some("opus"), None), (Some("cx"), Some("gpt-5.2-mini"), None),
        (Some("ds"), Some("qwen4-35b-heretic"), None), (Some("zz"), Some("opus"), None), (Some("cx"), None, None),
    ] {
        assert_eq!(code(e.ap.agent(AGENT_NODE, platform, model, effort, None).await), "bad_request", "{platform:?} {model:?} {effort:?}");
    }
    assert!(e.ap.order_pull(AGENT_NODE, None, 0.0).await.unwrap().as_array().unwrap().is_empty(), "a refused start issues no order");
    for (platform, model, effort) in [(None, Some("fable"), Some("high")), (None, None, None), (Some("cx"), Some("gpt-5.2-codex"), Some("medium")), (Some("ds"), Some("deepseek/deepseek-v4.1-flash-1214"), None)] {
        e.ap.agent(AGENT_NODE, platform, model, effort, None).await.unwrap_or_else(|x| panic!("{platform:?} {model:?} {effort:?}: {x:?}"));
    }
    let envs = e.ap.order_pull(AGENT_NODE, None, 0.0).await.unwrap();
    let payload = &envs.as_array().unwrap()[2]["order"]["payload"];
    assert_eq!(payload, &json!({"node": AGENT_NODE, "platform": "cx", "model": "gpt-5.2-codex", "effort": "medium"}));
}

#[tokio::test]
async fn retire_issues_an_order_naming_the_session_and_opens_no_card() {
    let e = env();
    let sid = format!("cc{}", "a".repeat(32));
    for bad in ["", "cc01", "x/../y"] {
        assert_eq!(code(e.ap.retire(AGENT_NODE, bad)), "bad_request", "{bad:?}");
    }
    assert_eq!(code(e.ap.retire("Bad Node", &sid)), "not_allowed");
    let out = e.ap.retire(AGENT_NODE, &sid).unwrap();
    let envs = e.ap.order_pull(AGENT_NODE, None, 0.0).await.unwrap();
    let body = verify_order(&envs[0], &e.grant_pub(), AGENT_NODE, e.now()).unwrap();
    assert_eq!((body["kind"].as_str(), &body["payload"], &body["order_id"]), (Some("retire"), &json!({"session_id": sid}), &out["order_id"]));
    assert_eq!(e.ap.order_done(s(&out["order_id"]), false, "gone").unwrap()["recorded"], true, "a failed retire touches no card");
}

#[tokio::test]
async fn a_started_agent_order_gives_its_sessions_card_the_note() {
    let e = env();
    let out = e.ap.agent(AGENT_NODE, None, None, None, Some("note_1-x")).await.unwrap();
    e.ap.order_done(s(&out["order_id"]), false, "no harness").unwrap();
    assert!(e.store.card_get("cc01").is_err(), "a failed order touches no card");
    let out = e.ap.agent(AGENT_NODE, None, None, None, Some("note_1-x")).await.unwrap();
    e.ap.order_done(s(&out["order_id"]), true, "session cc01").unwrap();
    let card = e.store.card_get("cc01").unwrap();
    assert_eq!((card["source_note"].as_str(), card["node"].as_str()), (Some("note_1-x"), Some(AGENT_NODE)));
    let plain = e.ap.agent(AGENT_NODE, None, None, None, None).await.unwrap();
    e.ap.order_done(s(&plain["order_id"]), true, "session cc02").unwrap();
    assert!(e.store.card_get("cc02").is_err(), "an order with no note leaves the card to the roster");
}

#[tokio::test]
async fn orders_pull_by_kind_and_are_done_once() {
    let e = env();
    let env1 = e.ap.issue_order("agent", AGENT_NODE, json!({"node": AGENT_NODE})).unwrap();
    let id = s(&env1["order"]["order_id"]).to_string();
    let other = vec!["other_kind".to_string()];
    assert!(e.ap.order_pull(AGENT_NODE, Some(other.as_slice()), 0.0).await.unwrap().as_array().unwrap().is_empty());
    let kinds = vec!["agent".to_string()];
    assert_eq!(e.ap.order_pull(AGENT_NODE, Some(kinds.as_slice()), 0.0).await.unwrap().as_array().unwrap().len(), 1);
    assert_eq!(e.ap.order_pull(AGENT_NODE, Some(Vec::<String>::new().as_slice()), 0.0).await.unwrap().as_array().unwrap().len(), 1);
    assert!(e.ap.order_pull("deneb", None, 0.0).await.unwrap().as_array().unwrap().is_empty());
    assert_eq!(e.ap.order_done(&id, true, "started").unwrap()["recorded"], true);
    assert_eq!(e.ap.order_done(&id, false, "again").unwrap()["recorded"], false);
    let row = e.ap.order_get(&id).unwrap().unwrap();
    assert_eq!((row["ok"].as_i64(), row["note"].as_str()), (Some(1), Some("started")));
    assert!(e.ap.order_pull(AGENT_NODE, None, 0.0).await.unwrap().as_array().unwrap().is_empty());
    assert_eq!(e.ap.order_get("oZZZZZZZZZZZZ").unwrap(), None);
}

// -- devices ------------------------------------------------------------------------------------

#[tokio::test]
async fn a_revoked_device_stops() {
    let e = env();
    let (d, mut pk) = e.enrol("phone");
    let (keep, _) = e.enrol("laptop");
    let c1 = e.ap.session_new(&d, None).unwrap();
    let c2 = e.ap.session_new(&d, None).unwrap();
    let ck = e.ap.session_new(&keep, None).unwrap();
    let b = e.ap.signin_begin().unwrap();
    assert_eq!(b["options"]["allowCredentials"].as_array().unwrap().len(), 2);
    let out = e.ap.device_revoke(&d).unwrap();
    assert_eq!(out, json!({"device_id": d, "revoked": true, "sessions_ended": 2}));
    assert_eq!(e.ap.session_device(&c1).unwrap(), None);
    assert_eq!(e.ap.session_device(&c2).unwrap(), None);
    assert_eq!(e.ap.session_device(&ck).unwrap().as_deref(), Some(keep.as_str()));
    let a = pk.assert(&b["options"]);
    assert_eq!(code(e.ap.signin_finish(s(&b["nonce"]), &a, None)), "unknown_passkey");
    let r = e.hold(None).await;
    let a = e.approval_assertion(&mut pk, s(&r["request_id"]));
    assert_eq!(code(e.ap.approve(s(&r["request_id"]), &a).await), "unknown_passkey");
    assert_eq!(e.ap.signin_begin().unwrap()["options"]["allowCredentials"].as_array().unwrap().len(), 1);
    assert_eq!(e.ap.device_revoke(&d).unwrap()["revoked"], false);
    let list = e.ap.devices().unwrap();
    let row = list.as_array().unwrap().iter().find(|x| x["device_id"] == d.as_str()).unwrap();
    assert!(row["revoked_at"].as_f64().is_some());
    // A session minted for a revoked device is dead on arrival.
    let late = e.ap.session_new(&d, None).unwrap();
    assert_eq!(e.ap.session_device(&late).unwrap(), None);
}

// -- the 2fa burst (R137) -------------------------------------------------------------------------

#[tokio::test]
async fn burst_takes_1_2_or_4_and_a_nonce_once() {
    let e = env();
    let (_, mut pk) = e.enrol("phone");
    for bad in [0, 3, 5, 8] {
        assert_eq!(code(e.ap.burst_options(bad, "phone")), "bad_request", "{bad}");
    }
    let o = e.ap.burst_options(2, "phone").unwrap();
    let n = s(&o["nonce"]).to_string();
    let a = pk.assert(&o["options"]);
    assert_eq!(code(e.ap.burst(&n, 3, "phone", &a).await), "bad_request");
    let out = e.ap.burst(&n, 2, "phone", &a).await.unwrap();
    assert_eq!(out, json!({"ok": true}));
    assert_eq!(e.tools.calls(), vec![("burst".to_string(), json!({"device": "phone", "count": 2}))]);
    let a2 = pk.assert(&o["options"]);
    assert_eq!(code(e.ap.burst(&n, 2, "phone", &a2).await), "bad_login");
    assert_eq!(e.tools.calls().len(), 1);
}

#[tokio::test]
async fn burst_binds_count_and_device() {
    let e = env();
    let (_, mut pk) = e.enrol("phone");
    let o = e.ap.burst_options(1, "phone").unwrap();
    let a = pk.assert(&o["options"]);
    assert_eq!(code(e.ap.burst(s(&o["nonce"]), 4, "phone", &a).await), "bad_passkey");
    let o = e.ap.burst_options(4, "phone").unwrap();
    let a = pk.assert(&o["options"]);
    assert_eq!(code(e.ap.burst(s(&o["nonce"]), 4, "tablet", &a).await), "bad_passkey");
    assert!(e.tools.calls().is_empty());
    let o = e.ap.burst_options(4, "phone").unwrap();
    let a = pk.assert(&o["options"]);
    e.ap.burst(s(&o["nonce"]), 4, "phone", &a).await.unwrap();
    assert_eq!(e.tools.calls(), vec![("burst".to_string(), json!({"device": "phone", "count": 4}))]);
}

#[tokio::test]
async fn the_tap_for_a_switch_names_its_node_service_and_state() {
    let e = env();
    let (device, mut pk) = e.enrol("phone");
    let off = e.ap.service_toggle(&device, "mizar", "dsh", false).await.unwrap();
    let on = e.ap.service_toggle(&device, "mizar", "dsh", true).await.unwrap();
    assert_ne!(off["request_id"], on["request_id"], "another state is another request");
    assert_eq!(e.ap.service_toggle(&device, "mizar", "dsh", false).await.unwrap()["request_id"], off["request_id"], "the same switch reuses its pending request");
    let view = e.ap.approval_view(s(&off["request_id"])).unwrap();
    assert_eq!(view["payload"], json!({"gate": "service_window", "node": "mizar", "service": "dsh", "on": false}));
    assert!(s(&view["reason"]).contains("dsh on mizar off"));
    let rid = s(&off["request_id"]).to_string();
    let other = s(&on["request_id"]).to_string();
    let wrong = e.approval_assertion(&mut pk, &other);
    assert_eq!(code(e.ap.approve(&rid, &wrong).await), "bad_passkey", "a tap signed for the other switch decides nothing");
}

#[tokio::test]
async fn a_passkey_opens_the_service_switches_for_this_device_for_five_minutes() {
    let e = env();
    let (device, mut pk) = e.enrol("phone");
    let first = e.ap.service_toggle(&device, "mizar", "dsh", false).await.unwrap();
    assert_eq!(first["needs_approval"], true, "the first switch asks for the passkey and issues no order");
    let rid = s(&first["request_id"]).to_string();
    let a = e.approval_assertion(&mut pk, &rid);
    e.ap.approve(&rid, &a).await.unwrap();
    assert!(e.ap.service_toggle(&device, "mizar", "dsh", false).await.unwrap()["order_id"].is_string());
    assert_eq!(e.ap.service_toggle("other-device", "mizar", "dsh", true).await.unwrap()["needs_approval"], true, "the window is this device's");
    assert_eq!(code(e.ap.service_toggle(&device, "mizar", "../x", true).await), "bad_request");
    e.clock.advance(SERVICE_WINDOW_S + 1.0);
    assert_eq!(e.ap.service_toggle(&device, "mizar", "dsh", true).await.unwrap()["needs_approval"], true, "the window closes");
}
