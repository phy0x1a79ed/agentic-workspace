//! The control link against a stand-in gateway: register, `ready`, a `notify` that counts a
//! background run, and the `shutdown` that ends `run`.

use std::time::Duration;

use awm_plugin_sdk::axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use awm_plugin_sdk::axum::routing::{get, post};
use awm_plugin_sdk::axum::{Json, Router};
use awm_plugin_sdk::{Call, Env, Service, VerbError};
use serde_json::{json, Value};
use tokio::sync::mpsc;

#[tokio::test]
async fn ready_notify_usage_and_shutdown() {
    let (to_test, mut from_gw) = mpsc::unbounded_channel::<Value>();
    let app = Router::new()
        .route("/hub/service/register", post(|Json(body): Json<Value>| async move {
            assert_eq!((body["name"].as_str(), body["build"].as_str()), (Some("svc"), Some("stable")));
            Json(json!({"service_id": "s1", "canonical_workspace": ""}))
        }))
        .route("/hub/service/control/s1", get(move |ws: WebSocketUpgrade| {
            let to_test = to_test.clone();
            async move { ws.on_upgrade(move |socket| drive(socket, to_test)) }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { awm_plugin_sdk::axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let svc = Service::new(Env::new(&url, "svc", "n", dir.path())).verb("svc", "tick", "", json!([]), |c: Call| async move {
        c.ctx.usage("tick", true, 3);
        Ok::<_, VerbError>(json!(null))
    });
    let run = tokio::spawn(svc.run());
    let ready = recv(&mut from_gw).await;
    assert_eq!(ready["kind"], "ready");
    assert_eq!(ready["api"]["functions"][0]["tool"], "svc_tick");
    let usage = recv(&mut from_gw).await;
    assert_eq!((usage["kind"].as_str(), usage["name"].as_str()), (Some("usage"), Some("tick")), "{usage}");
    tokio::time::timeout(Duration::from_secs(10), run).await.expect("run returns on shutdown").unwrap().unwrap();
    assert!(!dir.path().join("run/sock/svc.stable.sock").exists(), "the socket goes with the service");
}

async fn recv(rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("frame in time").expect("socket open")
}

/// Hand the test each frame; after `ready`, notify `tick`; after its usage frame, stand the service down.
async fn drive(mut socket: WebSocket, to_test: mpsc::UnboundedSender<Value>) {
    while let Some(Ok(Message::Text(t))) = socket.recv().await {
        let frame: Value = serde_json::from_str(t.as_str()).unwrap();
        let next = match frame["kind"].as_str() {
            Some("ready") => json!({"kind": "notify", "fn": "tick", "args": {}}),
            _ => json!({"kind": "shutdown"}),
        };
        let _ = to_test.send(frame);
        if socket.send(Message::Text(next.to_string().into())).await.is_err() {
            break;
        }
    }
}
