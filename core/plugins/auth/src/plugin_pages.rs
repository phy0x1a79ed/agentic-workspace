//! Plugin pages, served by the portal itself from the gateway's `<run>/pages.json`: a page's
//! files, calls to its plugin's service with no tool, and direct sessions on that service. Each
//! call and session dials the service's socket, so an open page keeps working while the gateway
//! is down.

use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use awm_plugin_sdk::Hub;
use awm_proto::mesh::{Build, CallBody, Op, Paths, Reply, SessionBody, MAX_LINE};
use awm_proto::usage::{Surface, UsageEvent};
use awm_proto::wire::WsMsg;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use hyper::header::HeaderValue;
use hyper::upgrade::OnUpgrade;
use hyper::Method;
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::protocol::{frame::coding::CloseCode, CloseFrame, Role};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use crate::edge::{json_reply, not_found, redirect, refuse, reply, switching_protocols, text, Req, Response};

/// The directory file, under `<AWM_DIR>/run`. The gateway's copy of the name is in its crate.
const PAGES_FILE: &str = "pages.json";
/// A page call's body: its arguments.
const CALL_BODY_CAP: usize = 24 * 1024 * 1024;
/// How long a dial retries a service that is starting before the page gets a 503.
const START_WAIT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a session waits for the page's init frame.
const INIT_TIMEOUT: Duration = Duration::from_secs(15);

/// A request under `/p/<plugin>/<page>/`.
pub struct At {
    pub plugin: String,
    pub page: String,
    /// The rest of the path: a file, a function or a session kind. `None` without the slash.
    pub rest: Option<String>,
}

pub fn parse(path: &str) -> Option<At> {
    let mut parts = path.strip_prefix("/p/")?.splitn(3, '/');
    let (plugin, page) = (parts.next()?, parts.next()?);
    if plugin.is_empty() || page.is_empty() {
        return None;
    }
    Some(At { plugin: plugin.into(), page: page.into(), rest: parts.next().map(str::to_string) })
}

/// One page as the directory lists it.
struct Page {
    dir: PathBuf,
    entry: String,
    service: Option<String>,
}

/// The directory file's identity: a rewrite renames a new file into place.
type Stamp = (SystemTime, u64, u64);

pub struct PluginPages {
    paths: Paths,
    file: PathBuf,
    cache: Mutex<Option<(Stamp, Arc<Value>)>>,
    hub: Hub,
    /// The gateway's origin, which counts page use while it is up.
    upstream: String,
    usage: reqwest::Client,
}

impl PluginPages {
    pub fn new(awm_dir: &Path, hub: Hub, upstream: &str) -> PluginPages {
        let paths = Paths::new(awm_dir);
        PluginPages {
            file: paths.run().join(PAGES_FILE),
            paths,
            cache: Mutex::default(),
            hub,
            upstream: upstream.trim_end_matches('/').into(),
            usage: reqwest::Client::builder().timeout(Duration::from_secs(2)).build().unwrap_or_default(),
        }
    }

    /// The directory as the gateway last wrote it: `{plugins: [{name, pages, service}], homes}`,
    /// private plugins included. Null before the gateway wrote one.
    pub fn snapshot(&self) -> Arc<Value> {
        let Ok(stamp) = std::fs::metadata(&self.file).and_then(|m| Ok((m.modified()?, m.len(), m.ino()))) else { return Arc::new(Value::Null) };
        if let Some((at, v)) = &*self.cache.lock().unwrap_or_else(|p| p.into_inner()) {
            if *at == stamp {
                return v.clone();
            }
        }
        let v = Arc::new(awm_proto::mesh::read_json::<Value>(&self.file));
        *self.cache.lock().unwrap_or_else(|p| p.into_inner()) = Some((stamp, v.clone()));
        v
    }

    fn page(&self, plugin: &str, page: &str) -> Option<Page> {
        let snapshot = self.snapshot();
        let p = snapshot["plugins"].as_array()?.iter().find(|p| p["name"] == plugin)?;
        let pg = p["pages"].as_array()?.iter().find(|pg| pg["name"] == page)?;
        Some(Page {
            dir: PathBuf::from(pg["dir"].as_str()?),
            entry: pg["entry"].as_str()?.to_string(),
            service: p["service"].as_str().map(str::to_string),
        })
    }

    /// A signed-in person's request under `/p/`: GET a file, POST a JSON call to a function.
    pub async fn http(&self, req: Req, at: At) -> Response {
        let Some(page) = self.page(&at.plugin, &at.page) else { return text(404, "no such page") };
        let Some(rest) = at.rest else { return redirect(308, &format!("{}/", String::from_utf8_lossy(&req.raw)), &[]) };
        match req.parts.method {
            Method::GET | Method::HEAD => self.file(&page, &at.plugin, &at.page, &rest).await,
            Method::POST if !rest.is_empty() && !rest.contains('/') => self.call(req, &page, &at.plugin, &at.page, &rest).await,
            _ => text(405, "a page takes GET, and POST to a function"),
        }
    }

    async fn file(&self, page: &Page, plugin: &str, name: &str, path: &str) -> Response {
        // `join` drops the folder for an absolute path, so one that starts with `/` leaves it like a `..`.
        if path.contains('\0') || !Path::new(path).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
            return text(400, "bad path");
        }
        let is = |f: &Path, dir: bool| {
            let f = f.to_path_buf();
            async move { tokio::fs::metadata(f).await.is_ok_and(|m| m.is_dir() == dir) }
        };
        let mut file = page.dir.join(path);
        if path.is_empty() || is(&file, true).await {
            file = file.join(&page.entry);
        }
        // A client-side route has no extension: answer with the entry document.
        if Path::new(path).extension().is_none() && !is(&file, false).await {
            file = page.dir.join(&page.entry);
        }
        let Ok(bytes) = tokio::fs::read(&file).await else { return not_found() };
        let mime = mime_guess::from_path(&file).first_or_octet_stream();
        if mime.essence_str() == "text/html" {
            self.count(plugin, name.to_string(), None, None);
        }
        reply(200, mime.as_ref(), Bytes::from(bytes))
    }

    async fn call(&self, mut req: Req, page: &Page, plugin: &str, name: &str, function: &str) -> Response {
        let Some(service) = &page.service else { return text(404, "this page's plugin has no service to call") };
        // The JSON body type keeps another site's form from posting here.
        if !req.header("content-type").is_some_and(|t| t.split(';').next().is_some_and(|t| t.trim() == "application/json")) {
            return text(415, "a page call's body is JSON");
        }
        let Some(body) = crate::front::capped_body(&req.parts.headers, &mut req.body, CALL_BODY_CAP).await else { return text(413, "the call's body is too large") };
        let args = match serde_json::from_slice::<Value>(&body) {
            Ok(args @ Value::Object(_)) => args,
            _ => return json_reply(400, &json!({"detail": "a page call's body is the arguments, a JSON object"})),
        };
        let started = Instant::now();
        let body = CallBody { tool: service.clone(), verb: function.into(), args, ..CallBody::default() };
        let answer = tokio::time::timeout(CALL_TIMEOUT, async {
            let mut conn = self.dial(service, Op::Call, &body).await?;
            conn.answer().await
        })
        .await
        .unwrap_or_else(|_| Err((504, format!("{service} did not answer within {}s", CALL_TIMEOUT.as_secs()))));
        let ok = answer.as_ref().is_ok_and(|r| r.ok);
        self.count(plugin, format!("{name} {function}"), Some(ok), Some(started.elapsed()));
        match answer {
            Ok(r) if r.ok => json_reply(200, &r.result),
            Ok(r) => json_reply(r.status.unwrap_or(500), &json!({"detail": r.error.unwrap_or_default()})),
            Err((status, error)) => json_reply(status, &json!({"detail": error})),
        }
    }

    /// A signed-in person's socket under `/p/`: a direct session of kind `<rest>` on the page's
    /// service. The first frame is the session's init object.
    pub fn ws(self: &Arc<Self>, mut req: Req, at: At) -> Response {
        let Some(page) = self.page(&at.plugin, &at.page) else { return refuse(404) };
        let (Some(service), Some(kind)) = (page.service.clone(), at.rest.filter(|k| !k.is_empty() && !k.contains('/'))) else { return refuse(404) };
        let Some(key) = req.parts.headers.get("sec-websocket-key").cloned() else { return refuse(400) };
        let Some(on_client) = req.parts.extensions.remove::<OnUpgrade>() else { return refuse(400) };
        let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
        let me = self.clone();
        tokio::spawn(async move {
            let Ok(upgraded) = on_client.await else { return };
            let ws = WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
            me.session(ws, &service, &kind).await;
        });
        let mut resp = switching_protocols();
        if let Ok(v) = HeaderValue::from_str(&accept) {
            resp.headers_mut().insert("sec-websocket-accept", v);
        }
        resp
    }

    async fn session<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(&self, mut ws: WebSocketStream<S>, service: &str, kind: &str) {
        let close = |reason: String| Message::Close(Some(CloseFrame { code: CloseCode::Error, reason: reason.into() }));
        let init = match tokio::time::timeout(INIT_TIMEOUT, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => serde_json::from_str::<Value>(&t).unwrap_or(Value::Null),
            _ => {
                let _ = ws.send(close("the first frame must be the init JSON object".into())).await;
                return;
            }
        };
        let body = SessionBody { kind: kind.into(), init, ..SessionBody::default() };
        let opened = tokio::time::timeout(OPEN_TIMEOUT, async {
            let mut conn = self.dial(service, Op::Session, &body).await?;
            let reply = conn.answer().await?;
            Ok::<_, (u16, String)>((reply, conn))
        })
        .await
        .unwrap_or_else(|_| Err((504, format!("{service} did not open the session"))));
        let mut conn = match opened {
            Ok((r, conn)) if r.ok => conn,
            Ok((r, _)) => return drop(ws.send(close(r.error.unwrap_or_else(|| "refused".into()))).await),
            Err((_, e)) => return drop(ws.send(close(e)).await),
        };
        loop {
            tokio::select! {
                line = conn.line() => {
                    let msg = match line.ok().flatten().map(|l| serde_json::from_str::<WsMsg>(&l)) {
                        Some(Ok(WsMsg::Text(t))) => Message::Text(t.into()),
                        Some(Ok(WsMsg::Binary(b))) => Message::Binary(b.into()),
                        Some(Err(_)) => continue,
                        Some(Ok(WsMsg::Close(reason))) => {
                            let _ = ws.send(reason.map_or(Message::Close(None), close)).await;
                            return;
                        }
                        None => {
                            let _ = ws.send(Message::Close(None)).await;
                            return;
                        }
                    };
                    if ws.send(msg).await.is_err() {
                        return;
                    }
                }
                inc = ws.next() => {
                    let msg = match inc {
                        Some(Ok(Message::Text(t))) => WsMsg::Text(t.to_string()),
                        Some(Ok(Message::Binary(b))) => WsMsg::Binary(b.to_vec()),
                        Some(Ok(Message::Close(f))) => WsMsg::Close(f.map(|f| f.reason.to_string()).filter(|r| !r.is_empty())),
                        Some(Ok(_)) => continue,
                        Some(Err(_)) | None => WsMsg::Close(None),
                    };
                    let done = matches!(msg, WsMsg::Close(_));
                    if conn.send(&serde_json::to_string(&msg).unwrap_or_default()).await.is_err() || done {
                        return;
                    }
                }
            }
        }
    }

    /// Open `op` on the service's experimental socket, else its stable one, signed as this plugin.
    /// A service that is starting has no socket yet, so the dial retries for [`START_WAIT`].
    async fn dial(&self, service: &str, op: Op, body: &impl serde::Serialize) -> Result<Conn, (u16, String)> {
        let line = serde_json::to_string(body).map_err(|e| (500, e.to_string()))?;
        let key = self.hub.key().map_err(|e| (500, e))?;
        let node = awm_plugin_sdk::config::node_name();
        let until = Instant::now() + START_WAIT;
        loop {
            for build in [Build::Experimental, Build::Stable] {
                let Ok(stream) = UnixStream::connect(self.paths.socket(service, build)).await else { continue };
                let (r, writer) = stream.into_split();
                let mut conn = Conn { lines: BufReader::new(r).lines(), writer };
                let hello = awm_trust::mesh::hello(key, &node, crate::verbs::TOOL, service, op, &line);
                let sent = async {
                    conn.send(&serde_json::to_string(&hello).unwrap_or_default()).await?;
                    conn.send(&line).await
                };
                if sent.await.is_ok() {
                    return Ok(conn);
                }
            }
            if Instant::now() >= until {
                return Err((503, format!("{service} is not up")));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Count one page load or call on the gateway's usage log. Dropped while the gateway is down.
    fn count(&self, plugin: &str, name: String, ok: Option<bool>, took: Option<Duration>) {
        let ev = UsageEvent { name: Some(name), ok, ms: took.map(|d| d.as_millis() as u64), ..UsageEvent::new(plugin, Surface::Page) };
        let (client, url) = (self.usage.clone(), format!("{}/usage", self.upstream));
        tokio::spawn(async move {
            if let Err(e) = client.post(url).json(&ev).send().await {
                tracing::debug!("page usage not counted: {e}");
            }
        });
    }
}

struct Conn {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    writer: tokio::net::unix::OwnedWriteHalf,
}

impl Conn {
    async fn send(&mut self, line: &str) -> std::io::Result<()> {
        self.writer.write_all(line.as_bytes()).await?;
        self.writer.write_all(b"\n").await
    }

    async fn line(&mut self) -> std::io::Result<Option<String>> {
        match self.lines.next_line().await? {
            Some(l) if l.len() > MAX_LINE => Err(std::io::Error::other("a line over the mesh limit")),
            l => Ok(l),
        }
    }

    async fn answer(&mut self) -> Result<Reply, (u16, String)> {
        let line = self.line().await.map_err(|e| (502, e.to_string()))?.ok_or((502, "the service closed without answering".to_string()))?;
        serde_json::from_str(&line).map_err(|e| (502, format!("bad answer: {e}")))
    }
}
