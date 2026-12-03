//! The loopback socket the Chrome extension holds to this service.
//!
//! Only the extension's own origin may connect, and only one connection is live: a new one
//! replaces the old and bumps the generation, which ends every seat of the old one. Frames are
//! JSON. The extension sends `{hello, version}` first, then `{id, result|error}` per request,
//! `{detached, reason}` when Chrome drops a debugger, and `{ping}`. The service sends
//! `{id, op, args}`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_cdp::CdpError;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::Message;

/// The id Chrome derives from the manifest's `key`.
pub const EXTENSION_ID: &str = "knobinmkopodgjkejegomnbhieplbnge";
pub const PORT: u16 = 17321;
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct Conn {
    out: mpsc::UnboundedSender<Message>,
    waiting: Waiting,
    generation: u64,
}

/// What the extension tells the service unasked.
#[derive(Debug)]
pub enum Event {
    Detached { tab: i64, reason: String },
}

pub struct Link {
    conn: Mutex<Option<Conn>>,
    generations: AtomicU64,
    ids: AtomicU64,
    version: String,
    absent: String,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Link {
    /// `version` is the extension version this service ships; `absent` is the answer while
    /// no extension is connected.
    pub fn new(version: &str, absent: String) -> Self {
        Link { conn: Mutex::new(None), generations: AtomicU64::new(0), ids: AtomicU64::new(1), version: version.into(), absent }
    }

    /// The live connection's generation, or None while no extension is connected.
    pub fn generation(&self) -> Option<u64> {
        lock(&self.conn).as_ref().map(|c| c.generation)
    }

    pub async fn call(&self, op: &str, args: Value) -> Result<Value, CdpError> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let conn = lock(&self.conn);
            let c = conn.as_ref().ok_or_else(|| CdpError::Endpoint(self.absent.clone()))?;
            lock(&c.waiting).insert(id, tx);
            c.out.send(Message::text(json!({"id": id, "op": op, "args": args}).to_string())).map_err(|_| CdpError::Closed)?;
        }
        let method = || args.get("method").and_then(Value::as_str).unwrap_or(op).to_string();
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(message))) => Err(CdpError::Method { method: method(), message, error: Value::Null }),
            Ok(Err(_)) => Err(CdpError::Closed),
            Err(_) => Err(CdpError::Timeout { method: method(), secs: CALL_TIMEOUT.as_secs() }),
        }
    }

    /// Accept the extension's connections until the service stops.
    pub async fn serve(self: Arc<Self>, listener: std::net::TcpListener, events: mpsc::UnboundedSender<Event>) -> anyhow::Result<()> {
        listener.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        loop {
            let (tcp, _) = listener.accept().await?;
            let (me, ev) = (self.clone(), events.clone());
            tokio::spawn(async move {
                if let Err(e) = me.held(tcp, ev).await {
                    tracing::info!("an extension socket ended: {e}");
                }
            });
        }
    }

    async fn held(&self, tcp: TcpStream, events: mpsc::UnboundedSender<Event>) -> anyhow::Result<()> {
        let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            let origin = req.headers().get("origin").and_then(|v| v.to_str().ok()).unwrap_or("");
            if origin == format!("chrome-extension://{EXTENSION_ID}") {
                Ok(resp)
            } else {
                let mut refused = ErrorResponse::new(Some(format!("origin {origin:?} is not the awm extension")));
                *refused.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::FORBIDDEN;
                Err(refused)
            }
        };
        let ws = tokio_tungstenite::accept_hdr_async(tcp, check).await?;
        let (mut sink, mut stream) = ws.split();
        let hello = match stream.next().await {
            Some(Ok(Message::Text(t))) => serde_json::from_str::<Value>(&t).unwrap_or(Value::Null),
            _ => anyhow::bail!("no hello frame"),
        };
        let version = hello["version"].as_str().unwrap_or("");
        if version != self.version {
            tracing::info!(have = version, want = %self.version, "the extension is out of date: asking it to reload");
            sink.send(Message::text(json!({"id": 0, "op": "reload", "args": {}}).to_string())).await?;
            return Ok(());
        }
        let (out, mut rx) = mpsc::unbounded_channel::<Message>();
        let waiting: Waiting = Arc::default();
        let generation = self.generations.fetch_add(1, Ordering::SeqCst) + 1;
        *lock(&self.conn) = Some(Conn { out: out.clone(), waiting: waiting.clone(), generation });
        tracing::info!(generation, "the extension connected");
        let writer = tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                if sink.send(m).await.is_err() {
                    break;
                }
            }
        });
        let _ = out.send(Message::text(json!({"id": 0, "op": "reset", "args": {}}).to_string()));
        while let Some(Ok(msg)) = stream.next().await {
            let Message::Text(t) = msg else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
            if let Some(id) = v.get("id").and_then(Value::as_u64) {
                if let Some(tx) = lock(&waiting).remove(&id) {
                    let _ = tx.send(match v.get("error") {
                        Some(e) => Err(e.as_str().unwrap_or("the extension failed").to_string()),
                        None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                    });
                }
            } else if let Some(tab) = v.get("detached").and_then(Value::as_i64) {
                let _ = events.send(Event::Detached { tab, reason: v["reason"].as_str().unwrap_or("").into() });
            }
        }
        writer.abort();
        let mut conn = lock(&self.conn);
        if conn.as_ref().is_some_and(|c| c.generation == generation) {
            *conn = None;
            tracing::info!(generation, "the extension disconnected");
        }
        Ok(())
    }
}
