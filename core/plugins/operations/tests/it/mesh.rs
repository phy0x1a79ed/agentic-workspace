//! operations on the mesh: the manifest shows agents three verbs, and the pushed line and the
//! Control panel's retire travel only through the verbs its `[[calls]]` declare.

use awm_plugin_operations::api;
use awm_plugin_operations::approver::Tools;
use awm_plugin_operations::front::Outside;
use awm_plugin_operations::service::{HubOutside, HubTools};
use awm_plugin_sdk::testing::StubMesh;
use awm_proto::manifest::Manifest;
use crate::common::{A, B};
use serde_json::json;

pub fn manifest() -> Manifest {
    Manifest::parse(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/awm-plugin.toml")).unwrap()).unwrap()
}

/// Whether the manifest declares a call to `tool`'s `verb`.
pub fn declares(m: &Manifest, tool: &str, verb: &str) -> bool {
    m.calls.iter().any(|c| c.tool.as_deref() == Some(tool) && c.verbs.iter().any(|v| v == verb))
}

#[test]
fn agents_see_three_verbs_and_none_tells_them_to_poll() {
    let m = manifest();
    let tool = &m.tool[0];
    let mut user: Vec<&str> = tool.user_verbs().map(|u| u.name).collect();
    user.sort();
    assert_eq!(user, ["approval_cancel", "approval_request", "request_human"]);
    let mut published: Vec<&str> = api::verbs().iter().map(|v| v.name).collect();
    published.sort();
    assert_eq!(published, tool.verbs.iter().map(String::as_str).collect::<Vec<_>>(), "the manifest lists every verb the service publishes");
    for v in api::verbs().iter().filter(|v| user.contains(&v.name)) {
        assert!(!["approval_wait", "approval_get", "again"].iter().any(|hint| v.description.contains(hint)), "{}: {}", v.name, v.description);
    }
    assert!(api::verbs().iter().find(|v| v.name == "request_human").unwrap().description.contains("absolutely cannot solve"));
}

#[tokio::test]
async fn a_pushed_line_goes_through_channel_deliver_to_the_sessions_node() {
    let tmp = tempfile::tempdir().unwrap();
    let mesh = StubMesh::new(&tmp.path().join("awm"), "alcor");
    mesh.tool("channel", "alcor", &["deliver"], |s| Ok(json!({"delivered": s.args["to"] != json!(B), "to": s.args["to"], "node": "lyra", "answer": {}})));
    let hub = mesh.hub("operations");
    HubTools { hub: hub.clone() }.tell(Some("lyra"), A, "Tony approved your request").await.unwrap();
    assert!(!HubOutside { hub }.tell("lyra", B, "Tony replied in his DM: yes").await, "an undelivered line reads false");
    let calls = mesh.calls();
    assert_eq!(calls.iter().map(|c| (c.tool.as_str(), c.verb.as_str(), c.node.as_str())).collect::<Vec<_>>(), [("channel", "deliver", "alcor"); 2]);
    assert_eq!((&calls[0].args["to"], &calls[0].args["node"], &calls[0].args["text"]), (&json!(A), &json!("lyra"), &json!("Tony approved your request")));
    assert!(declares(&manifest(), "channel", "deliver"));
}
