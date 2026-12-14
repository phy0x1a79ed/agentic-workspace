//! The node part and the roster end to end, against a stub mesh that serves the emit topics
//! the contract names. The test pushes each event; nothing in the plugin waits on a clock.

use std::sync::Arc;
use std::time::{Duration, Instant};

use awm_plugin_sdk::config::EdgeList;
use awm_plugin_sdk::testing::StubMesh;
use awm_plugin_sdk::{Caller, Env, Service, TestService};
use awm_plugin_telemetry::alcor::{self, Fleet, RosterPart};
use awm_plugin_telemetry::node::{self, Forward, Probe};
use awm_plugin_telemetry::roster::{Item, ServiceRow, Session, ToolRow};
use futures_util::future::BoxFuture;
use serde_json::{json, Value};

/// The mesh mizar's node part subscribes on: reflection's topics, and the gateway's.
struct FakeEmitter(StubMesh);

impl FakeEmitter {
    fn emit(&self, service: &str, topic: &str, payload: Value) {
        assert!(self.0.emit(service, topic, &payload) > 0, "{service}/{topic} has a subscriber");
    }

    fn subscribed(&self, service: &str, topic: &str) -> bool {
        self.0.subscribers(service, topic) > 0
    }
}

/// The node's state at connect: one session already running.
struct FakeProbe;

impl Probe for FakeProbe {
    fn hello(&self) -> BoxFuture<'_, anyhow::Result<Item>> {
        Box::pin(async {
            Ok(Item::Hello {
                role: Some("home".into()),
                portal: Some("https://mizar.example:8443".into()),
                sessions: vec![Session { session_id: "boot".into(), link: Some("https://claude.ai/code/boot".into()), ..Session::default() }],
                services: vec![ServiceRow { service: "journal".into(), plugin: Some("journal".into()), tools: vec!["journal".into()], up: true, enabled: Some(true) }],
                tools: vec![ToolRow { tool: "journal".into(), host: None }, ToolRow { tool: "social".into(), host: Some("alcor".into()) }],
                plugins: vec![],
            })
        })
    }

    fn tools(&self) -> BoxFuture<'_, anyhow::Result<Item>> {
        Box::pin(async { Ok(Item::Tools { services: vec![], tools: vec![ToolRow { tool: "journal".into(), host: None }], plugins: vec![] }) })
    }
}

fn env(dir: &std::path::Path) -> Env {
    Env::new("http://127.0.0.1:1", "telemetry", "alcor", dir)
}

type Roster = Arc<tokio::sync::Mutex<TestService>>;

/// Reports go straight to the roster's handler, stamped as the door would stamp mizar's call.
fn forward_to(roster: Roster) -> Forward {
    Arc::new(move |args: Value| {
        let roster = roster.clone();
        Box::pin(async move {
            let caller = Caller { node: "mizar".into(), ..Caller::default() };
            roster.lock().await.call_as("report", args, caller, None).await.map_err(|e| anyhow::anyhow!("{e}"))
        })
    })
}

async fn until<F: Fn(&Value) -> bool>(roster: &Roster, what: &str, f: F) -> (Value, Duration) {
    let start = Instant::now();
    loop {
        let v = roster.lock().await.call("nodes", json!({})).await.unwrap();
        if f(&v) {
            return (v, start.elapsed());
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{what}: not within 5 s: {v}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn ids(v: &Value) -> Vec<String> {
    let mut ids: Vec<String> = v["nodes"][0]["sessions"].as_array().into_iter().flatten().filter_map(|s| s["session_id"].as_str()).map(str::to_string).collect();
    ids.sort();
    ids
}

fn topics(frames: &[Value]) -> Vec<(String, String)> {
    frames.iter().filter(|f| f["kind"] == "emit").map(|f| (f["topic"].as_str().unwrap_or("").to_string(), f["payload"]["event"].as_str().unwrap_or("").to_string())).collect()
}

#[tokio::test]
async fn a_session_start_and_stop_reach_the_roster_within_seconds() {
    let tmp = tempfile::tempdir().unwrap();
    let part = RosterPart::load(tmp.path().join("state"), Some("tony".into()), Arc::new(|| Fleet {
        edges: EdgeList::parse("nodes: {alcor: {role: homebase}}\n").unwrap(),
        singles: vec![("social".into(), "alcor".into())],
        ..Fleet::default()
    }))
    .unwrap();
    let roster: Roster = Arc::new(tokio::sync::Mutex::new(alcor::service(Service::new(env(tmp.path())), part).into_test().await.unwrap()));

    let mesh = StubMesh::new(&tmp.path().join("mizar"), "mizar");
    mesh.tool("reflection", "mizar", &[], |_| Ok(json!({}))).tool("gateway", "mizar", &[], |_| Ok(json!({})));
    let (fake, hub) = (FakeEmitter(mesh.clone()), mesh.hub("telemetry-node"));
    let _part = node::start(hub, "mizar".into(), "tony".into(), Arc::new(FakeProbe), forward_to(roster.clone()));

    // Each subscription's first connect sends the hello read at connect.
    let (v, _) = until(&roster, "hello", |v| ids(v) == ["boot"]).await;
    assert_eq!(v["nodes"][0]["role"], "home");
    assert_eq!(v["nodes"][0]["sessions"][0]["link"], "https://claude.ai/code/boot");
    for (service, topic) in node::TOPICS {
        let start = Instant::now();
        while !fake.subscribed(service, topic) {
            assert!(start.elapsed() < Duration::from_secs(5), "{service}/{topic} never subscribed");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    roster.lock().await.frames();

    fake.emit("reflection", "sessions", json!({"event": "started", "session_id": "w1", "name": "worker", "node": "mizar",
        "project": "awm", "scope": "lobby", "kind": "worker", "rc_url": "https://claude.ai/code/s-w1", "ts": chrono::Utc::now().to_rfc3339()}));
    let (v, took) = until(&roster, "start", |v| ids(v) == ["boot", "w1"]).await;
    assert!(took < Duration::from_secs(2), "start took {took:?}");
    let w1 = v["nodes"][0]["sessions"].as_array().unwrap().iter().find(|s| s["session_id"] == "w1").unwrap().clone();
    assert_eq!(w1["link"].as_str(), Some("https://claude.ai/code/s-w1"));
    assert_eq!(v["nodes"][0]["sessions_7d"], 2);
    let frames = roster.lock().await.frames();
    assert_eq!(topics(&frames), [("sessions".into(), "live".into()), ("roster".into(), "".into())]);
    assert_eq!(frames[0]["payload"]["session_id"], "w1");

    fake.emit("reflection", "sessions", json!({"event": "stopped", "session_id": "w1", "node": "mizar", "ts": "2026-11-07T10:01:00Z"}));
    let (v, took) = until(&roster, "stop", |v| ids(v) == ["boot"]).await;
    assert!(took < Duration::from_secs(2), "stop took {took:?}");
    assert_eq!(v["nodes"][0]["sessions_7d"], 2, "a stopped session still counts for the week");
    let frames = roster.lock().await.frames();
    assert_eq!(topics(&frames), [("sessions".into(), "gone".into()), ("roster".into(), "".into())]);

    // A session that turns private leaves every reader but the board: no event, no count.
    fake.emit("reflection", "sessions", json!({"event": "started", "session_id": "p1", "name": "hush", "node": "mizar", "project": "awm",
        "rc_url": "https://claude.ai/code/p1"}));
    until(&roster, "start", |v| ids(v) == ["boot", "p1"]).await;
    roster.lock().await.frames();
    fake.emit("reflection", "sessions", json!({"event": "private", "session_id": "p1", "name": "hush", "node": "mizar", "private": true}));
    let (v, _) = until(&roster, "private", |v| ids(v) == ["boot"]).await;
    assert_eq!(v["nodes"][0]["sessions_7d"], 2, "the private session no longer counts for the week");
    let frames = roster.lock().await.frames();
    assert_eq!(topics(&frames), [("roster".into(), "".into())]);

    // A service going down, and a use of a singleton from mizar.
    fake.emit("gateway", "awm/services", json!({"service": "journal", "plugin": "journal", "event": "down", "pid": 7, "ts": "2026-11-07T10:02:00Z"}));
    fake.emit("gateway", "awm/usage", json!({"v": 1, "ts": "2026-11-07T10:03:00Z", "plugin": "social", "surface": "mcp", "tool": "social", "verb": "seats", "ok": true}));
    fake.emit("gateway", "awm/usage", json!({"v": 1, "ts": "2026-11-07T10:04:00Z", "plugin": "telemetry-node", "surface": "plugin", "tool": "telemetry", "verb": "report", "ok": true}));
    let (v, _) = until(&roster, "service and usage", |v| {
        let n = &v["nodes"][0];
        n["services"][0]["up"] == false && n["uses"].as_array().unwrap().iter().any(|u| u["tool"] == "social" && u["last_used"] == "2026-11-07T10:03:00Z")
    })
    .await;
    assert!(!v["nodes"][0]["uses"].as_array().unwrap().iter().any(|u| u["tool"] == "telemetry"), "the report's own use is not reported");
    let services = roster.lock().await.call("services", json!({})).await.unwrap();
    assert_eq!((services["services"][0]["tool"].as_str(), services["services"][0]["health"].as_str()), (Some("social"), Some("unknown")));
    assert_eq!(services["services"][0]["last_used"], "2026-11-07T10:03:00Z");

    // A plugin change reads the node's tools again.
    fake.emit("gateway", "awm/plugins", json!({"plugin": "kb", "event": "removed", "version": "x", "root": "core"}));
    until(&roster, "refresh", |v| v["nodes"][0]["uses"].as_array().unwrap().iter().any(|u| u["tool"] == "social" && u["listed"] == false)).await;
}
