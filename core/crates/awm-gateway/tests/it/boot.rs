//! The gateway serves from the last catalogue each peer sent while a slow or dead edge is
//! still dialed.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use awm_gateway::config::Config;
use awm_gateway::peer::{BoxFuture, EdgeOpener, WsPipe};
use awm_gateway::Gateway;
use awm_proto::WsMsg;
use serde_json::{json, Value};

/// Each peer's catalogue link sends its catalogue after its delay. `None` never answers.
struct DelayedEdges(BTreeMap<String, Option<(Duration, Value)>>);

impl EdgeOpener for DelayedEdges {
    fn peers(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }

    fn open<'a>(&'a self, peer: &'a str, _path: &'a str, _wake: bool) -> BoxFuture<'a, Result<WsPipe, String>> {
        Box::pin(async move {
            let Some((delay, cat)) = self.0[peer].clone() else { return std::future::pending().await };
            let (mine, theirs) = WsPipe::pair();
            tokio::spawn(async move {
                let WsPipe { tx, mut rx } = theirs;
                tokio::time::sleep(delay).await;
                let _ = tx.send(WsMsg::Text(cat.to_string()));
                while rx.recv().await.is_some() {}
            });
            Ok(mine)
        })
    }
}

/// A node's catalogue holding one tool with one public verb.
pub fn catalogue(node: &str, tool: &str) -> Value {
    json!({"node": node, "connected": true, "entries": [{
        "tool": tool, "plugin": tool, "service": tool,
        "verbs": [{"name": "get", "level": "public", "user": true}],
        "builds": [{"build": "stable", "version": "1", "up": true}],
    }]})
}

async fn owner_peer(url: &str, tool: &str) -> Option<String> {
    let v: Value = reqwest::get(format!("{url}/hub/tool/{tool}")).await.ok()?.json().await.ok()?;
    v.get("peer").and_then(Value::as_str).map(str::to_string)
}

#[tokio::test]
async fn a_dead_peer_does_not_hold_up_serving() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join(".awm");
    let roots = dir.path().join("roots");
    std::fs::create_dir_all(state.join("run")).unwrap();
    std::fs::create_dir_all(&roots).unwrap();
    std::fs::write(
        state.join("config.toml"),
        format!("node = \"here\"\nlisten = \"127.0.0.1:0\"\nworkspace = {:?}\ncore_roots = [{:?}]\n", dir.path(), roots),
    )
    .unwrap();
    let last = json!({"node": "here", "nodes": {"dead": catalogue("dead", "dead_tool"), "gone": catalogue("gone", "gone_tool")}});
    std::fs::write(state.join("run/catalogue.json"), last.to_string()).unwrap();
    let edges = DelayedEdges(BTreeMap::from([
        ("dead".to_string(), None),
        ("late".to_string(), Some((Duration::from_millis(300), catalogue("late", "late_tool")))),
    ]));
    let cfg = Config::load(&state).unwrap();

    let gw = tokio::time::timeout(Duration::from_secs(2), Gateway::open_with(&state, cfg, Arc::new(edges)))
        .await
        .expect("open_with waited on a peer")
        .unwrap();
    assert_eq!(gw.owner("dead_tool").and_then(|o| o.peer).as_deref(), Some("dead"), "the last catalogue loads");
    assert!(!gw.catalogue.peers()["dead"].connected, "marked down until its edge comes up");
    assert!(gw.owner("gone_tool").is_none(), "a node this one no longer dials is dropped");
    assert!(gw.owner("late_tool").is_none());

    tokio::spawn(awm_gateway::server::serve(gw.clone()));
    let url = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(u) = gw.url.get() {
                return u.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the gateway bound no listener");
    assert_eq!(owner_peer(&url, "dead_tool").await.as_deref(), Some("dead"));

    let late = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(p) = owner_peer(&url, "late_tool").await {
                return p;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the late peer's catalogue never arrived");
    assert_eq!(late, "late");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !gw.tools().contains_key("late_tool") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("no face for the late peer's tool");

    let written: Value = serde_json::from_str(&std::fs::read_to_string(state.join("run/catalogue.json")).unwrap()).unwrap();
    assert_eq!(written["nodes"]["late"]["entries"][0]["tool"], "late_tool");
    assert_eq!(written["nodes"]["dead"]["entries"][0]["tool"], "dead_tool");
    assert!(written["nodes"].get("gone").is_none());
}
