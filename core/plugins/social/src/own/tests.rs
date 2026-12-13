//! The gate every one of Tony's verbs passes, and the surface it gates.

use std::sync::Arc;

use awm_plugin_sdk::{Caller, Identity, TestService};
use awm_trust::session_grant::testing::FakeApprover;
use serde_json::{json, Value};

use super::config::{BucketConfig, Loaded};
use super::{Own, GATE, LAB_VERBS, NOTICE, VERBS};

async fn svc(approver: Arc<FakeApprover>) -> TestService {
    let bucket = |name: &str, cooperative| BucketConfig { name: name.into(), kind: "onedrive".into(), root: format!("/sites/{name}"), cooperative, ..Default::default() };
    let loaded = Loaded { buckets: vec![bucket("lab", true), bucket("own", false)], ..Default::default() };
    let svc = awm_plugin_sdk::Service::new(awm_plugin_sdk::Env::new("http://127.0.0.1:1", "social", "alcor", std::env::temp_dir()));
    let own = Arc::new(Own::new("alcor".into(), loaded, svc.context().hub()));
    super::register(svc, own, Arc::new(super::session_grants(approver, None))).into_test().await.unwrap()
}

fn functions() -> Vec<Value> {
    let m: Value = serde_json::from_str(crate::MANIFEST).unwrap();
    m["functions"].as_array().unwrap().iter().filter(|f| VERBS.contains(&f["name"].as_str().unwrap())).cloned().collect()
}

/// `extra` with every required argument of `verb` filled, so the gate is what answers.
fn full(verb: &str, extra: Value) -> Value {
    let mut args = extra;
    let f = functions().into_iter().find(|f| f["name"] == verb).unwrap();
    for p in f["params"].as_array().into_iter().flatten().filter(|p| p["required"] == true) {
        args[p["name"].as_str().unwrap()] = json!("x");
    }
    args
}

/// A session on `node` at `trust`, as channel hands its token on.
fn session(node: &str, id: &str, trust: &str) -> (Caller, Option<Identity>) {
    let identity = Identity { node: node.into(), session: Some(id.into()), trust: Some(trust.into()), holder: "social".into(), via: vec!["channel".into()], ..Default::default() };
    (Caller { node: node.into(), session: Some(id.into()), ..Default::default() }, Some(identity))
}

#[test]
fn every_verb_is_in_the_manifest_and_none_sends() {
    let names: Vec<String> = functions().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names.len(), VERBS.len(), "{names:?}");
    for v in VERBS {
        assert!(!["send", "post", "reply", "forward", "react"].iter().any(|w| v.contains(w)), "{v} reads like a send");
    }
    let plugin: toml::Table = include_str!("../../awm-plugin.toml").parse().unwrap();
    let marked = |verb: &str, key: &str| plugin["tool"][0]["verb"].get(verb).and_then(|t| t.get(key)).cloned();
    for f in functions() {
        let name = f["name"].as_str().unwrap();
        assert_eq!(marked(name, "user"), Some(toml::Value::Boolean(false)), "{name} faces no agent: channel calls it");
        assert_eq!(marked(name, "identity"), Some(toml::Value::Boolean(true)), "{name} needs the calling session");
        let params: Vec<&str> = f["params"].as_array().into_iter().flatten().map(|p| p["name"].as_str().unwrap()).collect();
        if params.contains(&"file") {
            assert!(params.contains(&"files"), "{name} takes `file` but not `files`");
            assert!(marked(name, "files").is_some(), "{name}'s file arguments are marked, so the caller's SDK carries them");
        }
    }
}

#[tokio::test]
async fn only_a_session_reaches_tonys_accounts_and_untrusted_never_does() {
    let s = svc(Arc::default()).await;
    let no_session = Caller { node: "mizar".into(), ..Default::default() };
    let untrusted = session("mizar", "sess-u", "untrusted");
    for v in VERBS {
        let plugin = s.call_from("channel", v, full(v, json!({"_caller_trust": "trusted"})), no_session.clone(), None).await.unwrap_err();
        assert_eq!(plugin.error_class, "PermissionError", "{v} with no session: {}", plugin.message);
        let e = s.call_from("channel", v, full(v, json!({})), untrusted.0.clone(), untrusted.1.clone()).await.unwrap_err();
        assert_eq!(e.error_class, "PermissionError", "{v} untrusted: {}", e.message);
        let (caller, id) = session("altair", "sess-t", "trusted");
        if let Err(e) = s.call_from("channel", v, full(v, json!({})), caller, id).await {
            assert_ne!(e.error_class, "PermissionError", "{v} trusted: {}", e.message);
            assert!(!e.message.contains("no handler"), "{v} is in the manifest but not dispatched");
        }
    }
}

/// A cooperative session reads and adds to a lab drive with no grant, never removes, moves or
/// overwrites there, and asks Tony for everything else.
#[tokio::test]
async fn a_cooperative_session_holds_the_lab_drives_and_asks_for_the_rest() {
    let s = svc(Arc::default()).await;
    let (caller, id) = session("altair", "sess-c", "cooperative");
    for v in VERBS {
        for bucket in ["lab", "own"] {
            let mut args = full(v, json!({}));
            args["bucket"] = json!(bucket);
            let out = s.call_from("channel", v, args, caller.clone(), id.clone()).await;
            let refused = out.as_ref().is_err_and(|e| e.error_class == "PermissionError");
            let pending = out.as_ref().is_ok_and(|o| o["pending"] == true);
            let lab = bucket == "lab" && v.starts_with("bucket") || v == "buckets";
            match () {
                _ if lab && LAB_VERBS.contains(&v) => assert!(!refused && !pending, "{v} on {bucket}: {out:?}"),
                _ if lab => assert!(refused, "{v} on {bucket} is not a read or an add: {out:?}"),
                _ => assert!(pending, "{v} on {bucket} needs Tony's grant: {out:?}"),
            }
        }
    }
    let listed = s.call_from("channel", "buckets", json!({"probe": false}), caller.clone(), id.clone()).await.unwrap();
    assert_eq!(listed["buckets"].as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap()).collect::<Vec<_>>(), ["lab"]);
    let e = s.call_from("channel", "bucket_cp", json!({"bucket": "lab", "src": "a", "dst": "b", "overwrite": true}), caller, id).await.unwrap_err();
    assert_eq!(e.error_class, "PermissionError", "{}", e.message);
}

#[tokio::test]
async fn a_cooperative_session_is_served_once_tony_approves_it_with_the_notice() {
    let ap = Arc::new(FakeApprover::default());
    let s = svc(ap.clone()).await;
    let call = |id: &'static str| {
        let s = &s;
        let (caller, identity) = session("altair", id, "cooperative");
        async move { s.call_from("channel", "tony_accounts", json!({"probe": false}), caller, identity).await }
    };
    let asked = call("sess-c").await.unwrap();
    assert_eq!((asked["pending"].clone(), asked["confidential"].as_str()), (json!(true), Some(NOTICE)), "{asked}");
    assert!(!asked["why"].as_str().unwrap().contains("call again"), "the answer is pushed, so nothing asks it to poll: {asked}");
    assert_eq!(call("sess-c").await.unwrap()["request_id"], asked["request_id"], "a pending request is not filed twice");
    let (rid, filed) = ap.requests.lock().unwrap()[0].clone();
    assert_eq!((filed["type"].clone(), filed["minutes"].clone(), filed["payload"].clone()), (json!("window"), json!(1440), json!({"gate": GATE, "node": "altair", "session_id": "sess-c"})));

    ap.approve(&rid, GATE, "altair", "sess-c", 30);
    let granted = call("sess-c").await.unwrap();
    assert_eq!(granted["confidential"].as_str(), Some(NOTICE), "{granted}");
    assert!(granted.get("pending").is_none(), "{granted}");
    assert_eq!(call("sess-o").await.unwrap()["pending"], true, "the grant is for one session");
    let (caller, id) = session("altair", "sess-t", "trusted");
    let trusted = s.call_from("channel", "tony_accounts", json!({"probe": false}), caller, id).await.unwrap();
    assert!(trusted.get("confidential").is_none(), "a trusted session, a trusted seat included, is served as itself: {trusted}");
}

#[tokio::test]
async fn a_bucket_path_never_climbs_out_of_its_root() {
    let s = svc(Arc::default()).await;
    let (caller, id) = session("lyra", "sess-t", "trusted");
    let e = s.call_from("channel", "bucket_ls", json!({"bucket": "lab", "path": "x/../../own"}), caller, id).await.unwrap_err();
    assert_eq!(e.error_class, "ValueError", "{}", e.message);
}
