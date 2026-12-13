//! Replay the routine plugin's real mesh calls (plugin-contract § Calls).
//!
//! A failed routine runs its failure chain through the real GatewayOutbound, against a stub
//! mesh. The chain makes only plain calls, so the manifest declares no needs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use awm_plugin_routine::outbound::GatewayOutbound;
use awm_plugin_routine::runner::Runner;
use awm_plugin_routine::store::Store;
use awm_plugin_sdk::testing::StubMesh;
use crate::common::{project_repo, write_routine};
use serde_json::json;

const FAILING: &str = "[routine]\nname = \"nightly\"\ndescription = \"fails\"\n[[step]]\nname = \"boom\"\nrun = \"exit 3\"\n[fixer]\npeer = \"alcor\"\n";

#[tokio::test]
async fn the_failure_chain_makes_plain_calls() {
    let manifest: toml::Table = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/awm-plugin.toml")).unwrap().parse().unwrap();
    assert!(manifest["needs"].get("tool").is_none(), "routine declares no needs");
    assert_eq!(manifest["needs"]["network"].as_array().unwrap(), &[toml::Value::from("*.globus.org")]);

    let tmp = tempfile::tempdir().unwrap();
    let mesh = StubMesh::new(&tmp.path().join("awm"), "here");
    let fail_start = Arc::new(AtomicBool::new(false));
    let fail = fail_start.clone();
    mesh.tool("reflection", "alcor", &["start_other"], move |_| if fail.load(Ordering::SeqCst) { Err("peer unreachable".into()) } else { Ok(json!({"session_id": "cc1"})) });
    mesh.tool("social", "here", &["send"], |_| Ok(json!({"ok": true})));
    let store = Arc::new(Store::open(&tmp.path().join("routine.db")).unwrap());
    let out = Arc::new(GatewayOutbound { hub: mesh.hub("routine") });
    let runner = Runner::new(store, out, None);
    let repo = project_repo(tmp.path());
    runner.install("proj", &write_routine(&repo, "nightly", FAILING).to_string_lossy()).unwrap();

    // A failed run starts its fixer. A fixer that cannot start falls back to the notice.
    let run = runner.trigger("proj", "nightly", "call", "", true).await.unwrap();
    assert_eq!(run["dispatched"][0]["via"], "agent");
    fail_start.store(true, Ordering::SeqCst);
    let run = runner.trigger("proj", "nightly", "call", "", true).await.unwrap();
    assert_eq!(run["dispatched"][0]["via"], "notice");
    assert!(run["dispatched"][0]["errors"][0].as_str().unwrap().contains("peer unreachable"));

    let calls = mesh.calls();
    let seen: Vec<(&str, &str, &str)> = calls.iter().map(|c| (c.tool.as_str(), c.verb.as_str(), c.node.as_str())).collect();
    assert_eq!(seen, [("reflection", "start_other", "alcor"), ("reflection", "start_other", "alcor"), ("social", "send", "here")]);
    assert!(calls.iter().all(|c| c.plugin == "routine"));
}
