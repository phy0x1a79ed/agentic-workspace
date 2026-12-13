//! The transcript verbs publish under `journal`, and kb's manifest declares each one: only
//! `transcript_search` and `transcript_status` face agents.

use std::sync::Arc;

use awm_plugin_sdk::{Env, Service};

#[test]
fn the_manifest_declares_every_transcript_verb_on_journal() {
    let r = crate::common::rig();
    let env = Env::new("http://127.0.0.1:1", "kb", "here", r.dir.path());
    let api = awm_kb_transcripts::register(Service::new(env), Arc::new(r.app)).manifest();
    let published: Vec<(String, String)> =
        api["functions"].as_array().unwrap().iter().map(|f| (f["tool"].as_str().unwrap().to_string(), f["name"].as_str().unwrap().to_string())).collect();
    let manifest: toml::Value = include_str!("../../../../plugins/kb/awm-plugin.toml").parse().unwrap();
    let journal = manifest["tool"].as_array().unwrap().iter().find(|t| t["name"].as_str() == Some("journal")).unwrap();
    let declared: Vec<&str> = journal["verbs"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    let user = |v: &str| journal.get("verb").and_then(|d| d.get(v)).and_then(|d| d.get("user")).and_then(toml::Value::as_bool).unwrap_or(true);
    for (tool, verb) in &published {
        assert!(tool == "journal_".to_owned() + verb || tool == "journal", "{tool} {verb}");
        assert!(declared.contains(&verb.as_str()), "kb's manifest does not declare {verb}");
    }
    let mut facing: Vec<&str> = published.iter().map(|(_, v)| v.as_str()).filter(|v| user(v)).collect();
    facing.sort();
    assert_eq!(facing, ["transcript_search", "transcript_status"]);
    assert!(manifest["tool"].as_array().unwrap().iter().all(|t| t["name"].as_str() != Some("transcripts")));
}
