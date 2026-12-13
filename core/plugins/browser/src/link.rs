//! The sockets the Chrome extension holds to this service: one live connection per browser.
//!
//! A desktop's Chrome dials the loopback port. Each of alcor's Chromes runs in a container whose
//! loopback port is carried to a Unix socket of its own here, so the socket a connection arrives
//! on names its browser. Only the extension's own origin may connect. A new connection for a
//! browser replaces the old one and bumps its generation, which ends every seat of the old one.
//!
//! Frames are JSON. The extension sends `{hello, hash}` first, then `{id, result|error}` per
//! request, `{detached, reason}` when Chrome drops a debugger, and `{ping}`. The service sends
//! `{id, op, args}`. A hello whose hash is not [`code_hash`] draws one `reload`; a second
//! mismatch in a row is let in, so a folder that holds old code cannot loop.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_cdp::CdpError;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, Notify};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::Message;

/// The id Chrome derives from the manifest's `key`.
pub const EXTENSION_ID: &str = "knobinmkopodgjkejegomnbhieplbnge";
pub const PORT: u16 = 17321;
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// The extension's files, as this build ships them.
pub const FILES: [(&str, &str); 2] = [("manifest.json", include_str!("../extension/manifest.json")), ("background.js", include_str!("../extension/background.js"))];

/// The hash the extension's hello must carry: SHA-256 of the source text of `awm()` in
/// `background.js`, which is what `awm.toString()` gives the running worker.
pub fn code_hash() -> String {
    let js = FILES[1].1;
    let start = js.find("function awm()").expect("background.js defines awm()");
    let end = js[..js.rfind("\nawm();").expect("background.js calls awm() last")].rfind('}').expect("awm() closes") + 1;
    hex::encode(Sha256::digest(&js.as_bytes()[start..end]))
}

/// Write the extension's files into `dir`, replacing what is there.
pub fn unpack(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (name, body) in FILES {
        std::fs::write(dir.join(name), body)?;
    }
    Ok(())
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct Conn {
    out: mpsc::UnboundedSender<Message>,
    waiting: Waiting,
    generation: u64,
    stale: bool,
}

/// What the extension tells the service unasked.
#[derive(Debug)]
pub enum Event {
    Detached { browser: String, tab: i64, reason: String },
}

pub struct Links {
    conns: Mutex<HashMap<String, Conn>>,
    /// Browsers asked to reload since their last matching hello.
    reloaded: Mutex<HashSet<String>>,
    /// What a call to a browser with no extension connected answers, by browser.
    absent: Mutex<HashMap<String, String>>,
    generations: AtomicU64,
    ids: AtomicU64,
    hash: String,
    events: mpsc::UnboundedSender<Event>,
    changed: Notify,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Links {
    pub fn new(hash: String, events: mpsc::UnboundedSender<Event>) -> Arc<Self> {
        Arc::new(Links {
            conns: Mutex::default(),
            reloaded: Mutex::default(),
            absent: Mutex::default(),
            generations: AtomicU64::new(0),
            ids: AtomicU64::new(1),
            hash,
            events,
            changed: Notify::new(),
        })
    }

    /// The live connection's generation for `browser`, or None while none is connected.
    pub fn generation(&self, browser: &str) -> Option<u64> {
        lock(&self.conns).get(browser).map(|c| c.generation)
    }

    /// Whether `browser`'s extension runs code other than this build's, after its one reload.
    pub fn stale(&self, browser: &str) -> bool {
        lock(&self.conns).get(browser).is_some_and(|c| c.stale)
    }

    /// Wait until `browser` connects. False when `timeout` passes first.
    pub async fn wait(&self, browser: &str, timeout: Duration) -> bool {
        let until = tokio::time::Instant::now() + timeout;
        loop {
            let changed = self.changed.notified();
            if self.generation(browser).is_some() {
                return true;
            }
            if tokio::time::timeout_at(until, changed).await.is_err() {
                return false;
            }
        }
    }

    pub async fn call(&self, browser: &str, op: &str, args: Value) -> Result<Value, CdpError> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let conns = lock(&self.conns);
            let Some(c) = conns.get(browser) else {
                let why = lock(&self.absent).get(browser).cloned().unwrap_or_else(|| format!("the browser {browser} has no awm extension connected"));
                return Err(CdpError::Endpoint(why));
            };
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

    /// Accept `browser`'s extension on the loopback port until the service stops. `absent` is
    /// the answer while it is not connected.
    pub async fn serve_tcp(self: Arc<Self>, listener: std::net::TcpListener, browser: String, absent: String) -> anyhow::Result<()> {
        lock(&self.absent).insert(browser.clone(), absent);
        listener.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        loop {
            let (tcp, _) = listener.accept().await?;
            self.clone().spawn_held(tcp, browser.clone());
        }
    }

    /// Accept `browser`'s extension on the Unix socket `path`, which its container carries its
    /// loopback port to. Abort the handle, then [`Links::forget`], when the browser stops.
    pub fn serve_unix(self: &Arc<Self>, path: &Path, browser: &str) -> anyhow::Result<tokio::task::JoinHandle<()>> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let _ = std::fs::remove_file(path);
        let listener = tokio::net::UnixListener::bind(path)?;
        let (me, browser) = (self.clone(), browser.to_string());
        Ok(tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                me.clone().spawn_held(stream, browser.clone());
            }
        }))
    }

    /// Drop `browser`'s connection, as when its container stops.
    pub fn forget(&self, browser: &str) {
        lock(&self.conns).remove(browser);
        lock(&self.reloaded).remove(browser);
        lock(&self.absent).remove(browser);
        self.changed.notify_waiters();
    }

    fn spawn_held<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(self: Arc<Self>, stream: S, browser: String) {
        tokio::spawn(async move {
            if let Err(e) = self.held(stream, &browser).await {
                tracing::info!(%browser, "an extension socket ended: {e}");
            }
        });
    }

    async fn held<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(&self, stream: S, browser: &str) -> anyhow::Result<()> {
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
        let ws = tokio_tungstenite::accept_hdr_async(stream, check).await?;
        let (mut sink, mut stream) = ws.split();
        let hello = match stream.next().await {
            Some(Ok(Message::Text(t))) => serde_json::from_str::<Value>(&t).unwrap_or(Value::Null),
            _ => anyhow::bail!("no hello frame"),
        };
        let hash = hello["hash"].as_str().unwrap_or("");
        let stale = hash != self.hash;
        if stale && lock(&self.reloaded).insert(browser.to_string()) {
            tracing::info!(%browser, have = hash, want = %self.hash, "the extension runs other code: asking it to reload");
            sink.send(Message::text(json!({"id": 0, "op": "reload", "args": {}}).to_string())).await?;
            return Ok(());
        }
        if stale {
            tracing::warn!(%browser, have = hash, want = %self.hash, "the extension still runs other code after its reload: its folder is out of date");
        } else {
            lock(&self.reloaded).remove(browser);
        }
        let (out, mut rx) = mpsc::unbounded_channel::<Message>();
        let waiting: Waiting = Arc::default();
        let generation = self.generations.fetch_add(1, Ordering::SeqCst) + 1;
        lock(&self.conns).insert(browser.to_string(), Conn { out: out.clone(), waiting: waiting.clone(), generation, stale });
        self.changed.notify_waiters();
        tracing::info!(%browser, generation, "the extension connected");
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
                let _ = self.events.send(Event::Detached { browser: browser.to_string(), tab, reason: v["reason"].as_str().unwrap_or("").into() });
            }
        }
        writer.abort();
        let mut conns = lock(&self.conns);
        if conns.get(browser).is_some_and(|c| c.generation == generation) {
            conns.remove(browser);
            tracing::info!(%browser, generation, "the extension disconnected");
        }
        Ok(())
    }
}
