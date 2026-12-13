//! The gate every verb passes, and the surface it gates.

use std::sync::Arc;

use awm_plugin_sdk::{Caller, TestService};
use awm_trust::session_grant::testing::FakeApprover;
use serde_json::{json, Value};

use crate::config::{BucketConfig, Loaded};
use crate::verbs::Productivity;

fn test_env() -> awm_plugin_sdk::Env {
    awm_plugin_sdk::Env { hub_url: "http://127.0.0.1:1".into(), service: "productivity".into(), plugin: "productivity".into(), node: "alcor".into(), awm_dir: std::env::temp_dir(), token_file: None }
}

async fn svc() -> TestService {
    svc_with(Arc::default()).await
}

async fn svc_with(approver: Arc<FakeApprover>) -> TestService {
    let bucket = |name: &str, cooperative| BucketConfig { name: name.into(), kind: "onedrive".into(), root: format!("/sites/{name}"), cooperative, ..Default::default() };
    let loaded = Loaded { callers: vec!["mizar".into(), "capella".into(), "lyra".into()], buckets: vec![bucket("lab", true), bucket("own", false)], ..Default::default() };
    let svc = awm_plugin_sdk::Service::new(test_env());
    let app = Arc::new(Productivity::new("alcor".into(), loaded, svc.context().hub()));
    crate::service(svc, app, Arc::new(crate::session_grants(approver, None))).into_test().await.unwrap()
}

fn verbs() -> Vec<String> {
    manifest().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect()
}

fn manifest() -> Vec<Value> {
    let m: Value = serde_json::from_str(crate::MANIFEST).unwrap();
    m["functions"].as_array().unwrap().clone()
}

/// `extra` with every required argument of `verb` filled, so the gate is what answers.
fn full(verb: &str, extra: &Value) -> Value {
    let mut args = extra.clone();
    let f = manifest().into_iter().find(|f| f["name"] == verb).unwrap();
    for p in f["params"].as_array().into_iter().flatten().filter(|p| p["required"] == true) {
        args[p["name"].as_str().unwrap()] = json!("x");
    }
    args
}

fn from(node: &str) -> Caller {
    Caller { node: node.into(), ..Default::default() }
}

#[test]
fn no_verb_sends() {
    for v in verbs() {
        assert!(!["send", "post", "reply", "forward", "react"].iter().any(|w| v.contains(w)), "{v} reads like a send");
    }
}

/// The gateway rewrites `file` into `files` before its own argument check, so a verb missing `files` refuses every upload.
#[test]
fn every_file_verb_takes_the_inlined_files() {
    for f in manifest() {
        let params: Vec<&str> = f["params"].as_array().into_iter().flatten().map(|p| p["name"].as_str().unwrap()).collect();
        if params.contains(&"file") {
            assert!(params.contains(&"files"), "{} takes `file` but not the `files` the gateway inlines it into", f["name"]);
        }
    }
}

#[tokio::test]
async fn every_verb_refuses_every_node_but_the_callers_and_holds_seats_to_cooperative_buckets() {
    let s = svc().await;
    let refused = [
        ("altair", from("altair"), json!({})),
        ("an untrusted session on altair", Caller { session: Some("sess-u".into()), ..from("altair") }, json!({"_caller_trust": "untrusted"})),
        ("an untrusted session on lyra", from("lyra"), json!({"_caller_trust": "untrusted"})),
        ("a trusted session relayed by altair", Caller { origin: Some("mizar".into()), session: Some("sess-r".into()), ..from("altair") }, json!({"_caller_trust": "trusted"})),
        ("alcor itself", from("alcor"), json!({})),
        ("no node", from(""), json!({})),
        ("altair relayed by mizar", Caller { origin: Some("altair".into()), ..from("mizar") }, json!({})),
    ];
    let cooperative = [
        ("a cooperative session on altair", Caller { session: Some("sess-c".into()), ..from("altair") }, json!({"_caller_trust": "cooperative"})),
        ("a cooperative session on lyra", from("lyra"), json!({"_caller_trust": "cooperative"})),
        ("a seat by name", Caller { name: Some("seat:slack/dm/x".into()), ..from("mizar") }, json!({"_caller_trust": "trusted"})),
        ("a seat by scope", Caller { scope: Some("seats/x".into()), ..from("mizar") }, json!({})),
        ("a seat by its claim", from("mizar"), json!({"_caller_session": {"kind": "bg", "name": "seat:discord/x"}})),
    ];
    for v in verbs() {
        for (who, caller, args) in &refused {
            let e = s.call_as(&v, full(&v, args), caller.clone(), None).await.unwrap_err();
            assert_eq!(e.error_class, "PermissionError", "{v} from {who}: {}", e.message);
        }
        let open = awm_trust::COOPERATIVE_BUCKET_VERBS.contains(&v.as_str());
        for (who, caller, args) in &cooperative {
            for bucket in ["own", "lab"] {
                let mut args = full(&v, args);
                args["bucket"] = json!(bucket);
                let out = s.call_as(&v, args, caller.clone(), None).await;
                let refused = out.as_ref().is_err_and(|e| e.error_class == "PermissionError");
                assert_eq!(refused, !open || (bucket == "own" && v != "buckets"), "{v} on {bucket} from {who}: {out:?}");
            }
        }
        let past = s.call_as(&v, full(&v, &json!({})), from("lyra"), Some("peer:lyra")).await;
        if let Err(e) = past {
            assert_ne!(e.error_class, "PermissionError", "{v} from lyra: {}", e.message);
            assert!(!e.message.contains("no handler"), "{v} is in the manifest but not dispatched");
        }
    }
}

#[tokio::test]
async fn a_cooperative_session_reads_and_adds_but_never_overwrites_or_reads_alcor() {
    let s = svc().await;
    let coop = || Caller { session: Some("sess-c".into()), ..from("altair") };
    let call = |verb: &'static str, args: Value| {
        let s = &s;
        let mut args = args;
        args["_caller_trust"] = json!("cooperative");
        args["bucket"] = json!("lab");
        async move { s.call_as(verb, args, coop(), None).await }
    };
    let listed = call("buckets", json!({})).await.unwrap();
    assert_eq!(listed["buckets"].as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap()).collect::<Vec<_>>(), ["lab"]);
    for (verb, args) in [
        ("bucket_put", json!({"path": "a.txt", "src": "/var/lib/awm/productivity/productivity.toml"})),
        ("bucket_put", json!({"path": "a.txt", "files": [{"filename": "a.txt", "path": "/etc/hostname"}]})),
        ("bucket_cp", json!({"src": "a.txt", "dst": "b.txt", "overwrite": true})),
    ] {
        let e = call(verb, args.clone()).await.unwrap_err();
        assert_eq!(e.error_class, "PermissionError", "{verb} {args}: {}", e.message);
    }
    for (caller, trust) in [(coop(), "cooperative"), (from("lyra"), "trusted")] {
        let e = s.call_as("bucket_ls", json!({"bucket": "lab", "path": "x/../../own", "_caller_trust": trust}), caller, None).await.unwrap_err();
        assert_eq!(e.error_class, "ValueError", "{}", e.message);
    }
}

#[tokio::test]
async fn a_trusted_session_elsewhere_gets_every_verb_once_tony_approves_it_with_the_notice() {
    let ap = Arc::new(FakeApprover::default());
    let s = svc_with(ap.clone()).await;
    let altair = |session: &str| Caller { session: Some(session.into()), ..from("altair") };
    let trusted = json!({"_caller_trust": "trusted"});
    let call = |caller: Caller| {
        let s = &s;
        let args = trusted.clone();
        async move { s.call_as("buckets", args, caller, None).await }
    };
    let asked = call(altair("sess-g")).await.unwrap();
    assert_eq!((asked["pending"].clone(), asked["confidential"].as_str()), (json!(true), Some(crate::NOTICE)), "{asked}");
    assert_eq!(call(altair("sess-g")).await.unwrap()["request_id"], asked["request_id"], "a pending request is not filed twice");
    let (rid, filed) = ap.requests.lock().unwrap()[0].clone();
    assert_eq!((filed["type"].clone(), filed["minutes"].clone(), filed["payload"].clone(), filed["session_id"].clone()),
        (json!("window"), json!(1440), json!({"gate": "productivity_session", "node": "altair", "session_id": "sess-g"}), json!("sess-g")));

    ap.approve(&rid, "productivity_session", "altair", "sess-g", 30);
    let granted = call(altair("sess-g")).await.unwrap();
    assert_eq!(granted["confidential"].as_str(), Some(crate::NOTICE), "{granted}");
    assert!(granted.get("pending").is_none(), "{granted}");
    for v in verbs() {
        let out = s.call_as(&v, full(&v, &trusted), altair("sess-g"), None).await;
        if let Err(e) = out {
            assert_ne!(e.error_class, "PermissionError", "{v} with a grant: {}", e.message);
        }
    }
    assert_eq!(call(altair("sess-o")).await.unwrap()["pending"], true, "the grant is for one session");
    let lyra = s.call_as("buckets", trusted.clone(), from("lyra"), None).await.unwrap();
    assert!(lyra.get("confidential").is_none(), "a caller node reads as before: {lyra}");
}
