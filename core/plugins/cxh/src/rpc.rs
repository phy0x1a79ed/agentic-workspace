//! A JSON-RPC client for the Codex app-server: WebSocket frames over its Unix socket.
//!
//! The server also pushes notifications and its own requests (a question, an approval). Both reach
//! every [`Rpc::subscribe`]r as a [`Notice`]. The client answers none of the requests: a person's
//! terminal or the unified chat, as a second client of the same server, does.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

pub const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const BACKLOG: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RpcError {
    #[error("the Codex server closed the connection")]
    Closed,
    #[error("{method} timed out")]
    Timeout { method: String },
    #[error("{0}")]
    Io(String),
    #[error("{message}")]
    Server { code: i64, message: String },
}

/// What the server said without being asked.
#[derive(Debug, Clone)]
pub struct Notice {
    pub method: String,
    pub params: Value,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>>>;

pub struct Rpc {
    out: mpsc::UnboundedSender<Message>,
    pending: Pending,
    next: AtomicU64,
    notices: broadcast::Sender<Notice>,
    closed: watch::Receiver<bool>,
    /// The server's `userAgent`, which names its Codex version.
    pub agent: String,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn route(text: &str, pending: &Pending, notices: &broadcast::Sender<Notice>) {
    let Ok(msg) = serde_json::from_str::<Value>(text) else { return };
    let method = msg.get("method").and_then(Value::as_str);
    match (method, msg.get("id")) {
        (Some(method), _) => {
            let _ = notices.send(Notice {
                method: method.to_string(),
                params: msg.get("params").cloned().unwrap_or(Value::Null),
            });
        }
        (None, Some(id)) => {
            let Some(tx) = id.as_u64().and_then(|id| lock(pending).remove(&id)) else { return };
            let _ = tx.send(match msg.get("error") {
                Some(e) => Err(RpcError::Server {
                    code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: e.get("message").and_then(Value::as_str).unwrap_or("the server refused").to_string(),
                }),
                None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
            });
        }
        _ => {}
    }
}

impl Rpc {
    /// Connect to the server's socket and run the handshake.
    pub async fn connect(socket: &Path) -> Result<Arc<Self>, RpcError> {
        let stream = tokio::net::UnixStream::connect(socket)
            .await
            .map_err(|e| RpcError::Io(format!("{}: {e}", socket.display())))?;
        let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", stream).await.map_err(|e| RpcError::Io(e.to_string()))?;
        let (mut sink, mut stream) = ws.split();
        let (out, mut rx) = mpsc::unbounded_channel::<Message>();
        let pending: Pending = Arc::default();
        let (notices, _) = broadcast::channel(BACKLOG);
        let (closed_tx, closed) = watch::channel(false);
        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                if sink.send(m).await.is_err() {
                    break;
                }
            }
        });
        let (p, n, pong) = (pending.clone(), notices.clone(), out.clone());
        tokio::spawn(async move {
            while let Some(Ok(frame)) = stream.next().await {
                match frame {
                    Message::Text(text) => route(text.as_str(), &p, &n),
                    Message::Ping(body) => {
                        let _ = pong.send(Message::Pong(body));
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            for (_, tx) in lock(&p).drain() {
                let _ = tx.send(Err(RpcError::Closed));
            }
            let _ = closed_tx.send(true);
        });
        let mut rpc = Self { out, pending, next: AtomicU64::new(1), notices, closed, agent: String::new() };
        let hello = json!({"clientInfo": {"name": "awm_cxh", "title": "awm cxh", "version": env!("CARGO_PKG_VERSION")},
                           "capabilities": {"experimentalApi": true}});
        let answer = rpc.call("initialize", hello).await?;
        rpc.agent = answer.get("userAgent").and_then(Value::as_str).unwrap_or_default().to_string();
        rpc.send(json!({"method": "initialized"}));
        Ok(Arc::new(rpc))
    }

    fn send(&self, msg: Value) {
        let _ = self.out.send(Message::text(msg.to_string()));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Notice> {
        self.notices.subscribe()
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Resolves once the connection is gone.
    pub async fn closed(&self) {
        let mut rx = self.closed.clone();
        let _ = rx.wait_for(|c| *c).await;
    }

    /// One request, answered with the server's `result`.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        if self.is_closed() {
            return Err(RpcError::Closed);
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        self.send(json!({"id": id, "method": method, "params": params}));
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(RpcError::Closed),
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err(RpcError::Timeout { method: method.to_string() })
            }
        }
    }
}

/// A server for tests: it answers each request from `answer` and pushes what `push` carries.
#[cfg(test)]
pub mod fake {
    use super::*;
    use std::path::PathBuf;

    pub type Answer = Arc<dyn Fn(&str, &Value) -> Result<Value, String> + Send + Sync>;

    pub struct Fake {
        pub socket: PathBuf,
        pub calls: Arc<Mutex<Vec<(String, Value)>>>,
        pub push: mpsc::UnboundedSender<Value>,
    }

    /// Serve `answer` on `socket`. Every connection is a client of the one server.
    pub fn serve(socket: PathBuf, answer: Answer) -> Fake {
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let (push, mut pushed) = mpsc::unbounded_channel::<Value>();
        let (seen, shared) = (calls.clone(), Arc::new(tokio::sync::Mutex::new(Vec::<mpsc::UnboundedSender<String>>::new())));
        let fan = shared.clone();
        tokio::spawn(async move {
            while let Some(v) = pushed.recv().await {
                fan.lock().await.retain(|c| c.send(v.to_string()).is_ok());
            }
        });
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { return };
                let Ok(ws) = tokio_tungstenite::accept_async(stream).await else { continue };
                let (mut sink, mut stream) = ws.split();
                let (tx, mut rx) = mpsc::unbounded_channel::<String>();
                shared.lock().await.push(tx.clone());
                tokio::spawn(async move {
                    while let Some(t) = rx.recv().await {
                        if sink.send(Message::text(t)).await.is_err() {
                            return;
                        }
                    }
                });
                let (answer, seen) = (answer.clone(), seen.clone());
                tokio::spawn(async move {
                    while let Some(Ok(Message::Text(t))) = stream.next().await {
                        let m: Value = serde_json::from_str(t.as_str()).unwrap();
                        let (Some(method), Some(id)) = (m["method"].as_str(), m.get("id")) else { continue };
                        lock(&seen).push((method.to_string(), m["params"].clone()));
                        let reply = match answer(method, &m["params"]) {
                            Ok(r) => json!({"id": id, "result": r}),
                            Err(e) => json!({"id": id, "error": {"code": -32600, "message": e}}),
                        };
                        let _ = tx.send(reply.to_string());
                    }
                });
            }
        });
        Fake { socket, calls, push }
    }

    impl Fake {
        pub fn last(&self, method: &str) -> Option<Value> {
            lock(&self.calls).iter().rev().find(|c| c.0 == method).map(|c| c.1.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_request_gets_its_own_answer_and_a_push_reaches_the_subscriber() {
        let dir = tempfile::tempdir().unwrap();
        let ans: fake::Answer = Arc::new(|m, _| match m {
            "initialize" => Ok(json!({"userAgent": "awm_cxh/0.178.0 (Ubuntu)"})),
            "thread/read" => Ok(json!({"thread": {"id": "t"}})),
            _ => Err("no such method".into()),
        });
        let srv = fake::serve(dir.path().join("s.sock"), ans);
        let rpc = Rpc::connect(&srv.socket).await.unwrap();
        assert!(rpc.agent.contains("0.178.0"));
        let mut sub = rpc.subscribe();
        srv.push.send(json!({"method": "thread/status/changed", "params": {"threadId": "t"}})).unwrap();
        assert_eq!(sub.recv().await.unwrap().method, "thread/status/changed");
        assert_eq!(rpc.call("thread/read", json!({})).await.unwrap()["thread"]["id"], "t");
        assert_eq!(rpc.call("nope", json!({})).await, Err(RpcError::Server { code: -32600, message: "no such method".into() }));
    }
}
