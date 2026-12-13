//! The near end of each edge (mesh-wire § The edge). An [`EdgeOpener`] opens a stream on a
//! peer: `awm-edge` over ssh in the gateway binary. Over it the
//! gateway keeps each peer's catalogue fresh, announces this node's callers, and carries the
//! line tunnels that `<run>/edge/<node>.sock` takes.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use awm_proto::mesh::{NodeCatalogue, Tunnel, MAX_LINE};
use awm_proto::WsMsg;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

use crate::gateway::Gateway;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The catalogue stream's path on a peer, and the prefix of a tunnel's.
pub const EDGE_PATH: &str = "/hub/edge";
pub const TUNNEL_PREFIX: &str = "/mesh/tunnel/";
/// The file under `<AWM_DIR>` whose secret lets `edge-serve` speak for a far node, and the
/// header it rides in.
pub const EDGE_TOKEN: &str = "edge.token";
pub const EDGE_TOKEN_HEADER: &str = "x-awm-edge-token";

/// Opens a stream on a peer node. The far side runs `awm edge-serve`, which takes [`EDGE_PATH`]
/// and the standby path to its gateway, and a [`TUNNEL_PREFIX`] path to a local socket.
pub trait EdgeOpener: Send + Sync {
    /// The peers this node dials.
    fn peers(&self) -> Vec<String>;
    /// Open `path` on `peer`. `wake` lets the edge wake a sleeping node.
    fn open<'a>(&'a self, peer: &'a str, path: &'a str, wake: bool) -> BoxFuture<'a, Result<WsPipe, String>>;
}

/// No edges: a node alone.
pub struct NoEdges;

impl EdgeOpener for NoEdges {
    fn peers(&self) -> Vec<String> {
        vec![]
    }
    fn open<'a>(&'a self, peer: &'a str, _path: &'a str, _wake: bool) -> BoxFuture<'a, Result<WsPipe, String>> {
        Box::pin(async move { Err(format!("no edge to {peer}")) })
    }
}

/// What `awm edge-serve` on the far node does with a stream path from `from`: the catalogue
/// and standby streams go to its gateway, a tunnel to a local socket a non-local verb of the
/// catalogue names.
pub async fn far_open(gateway_url: &str, awm_dir: &Path, from: &str, path: &str) -> Result<WsPipe, String> {
    if path == EDGE_PATH || path == crate::standby::PEER_PATH {
        let token = std::fs::read_to_string(awm_dir.join(EDGE_TOKEN)).map_err(|e| format!("edge token: {e}"))?;
        let url = format!("{}{path}/{from}", gateway_url.replacen("http", "ws", 1));
        return connect_ws(&url, &[(EDGE_TOKEN_HEADER, token.trim().to_string())]).await;
    }
    let Some(name) = path.strip_prefix(TUNNEL_PREFIX) else { return Err(format!("no stream at {path}")) };
    let paths = awm_proto::mesh::Paths::new(awm_dir);
    let (service, build) = awm_proto::mesh::parse_socket_name(name).ok_or_else(|| format!("no socket {name:?}"))?;
    let cat: awm_proto::mesh::Catalogue = awm_proto::mesh::read_json(&paths.catalogue());
    let socket = cat
        .local()
        .into_iter()
        .flat_map(|c| &c.entries)
        .filter(|e| e.service == service && e.verbs.iter().any(|v| v.level != awm_proto::manifest::Level::Local))
        .flat_map(|e| &e.builds)
        .find(|b| b.build == build)
        .and_then(|b| b.socket.clone())
        .ok_or_else(|| format!("no socket {name:?}"))?;
    tunnel_pipe(Path::new(&socket)).await
}

/// A line tunnel into a local socket: each line it reads arrives as one text message, and
/// each text message sent is written as one line.
pub async fn tunnel_pipe(socket: &Path) -> Result<WsPipe, String> {
    let stream = UnixStream::connect(socket).await.map_err(|e| e.to_string())?;
    let (mine, theirs) = WsPipe::pair();
    let WsPipe { tx, mut rx } = theirs;
    let (r, mut w) = stream.into_split();
    tokio::spawn(async move {
        let mut lines = BufReader::new(r).lines();
        loop {
            tokio::select! {
                out = rx.recv() => match out {
                    Some(WsMsg::Text(t)) => {
                        if w.write_all(format!("{t}\n").as_bytes()).await.is_err() { break; }
                    }
                    Some(WsMsg::Binary(_)) => continue,
                    Some(WsMsg::Close(_)) | None => break,
                },
                inc = lines.next_line() => match inc {
                    Ok(Some(l)) if l.len() <= MAX_LINE => { if tx.send(WsMsg::Text(l)).is_err() { break; } }
                    _ => { let _ = tx.send(WsMsg::Close(None)); break; }
                },
            }
        }
    });
    Ok(mine)
}

impl Gateway {
    /// Keep one catalogue link and one tunnel listener per peer this node dials.
    pub fn start_edges(self: &Arc<Self>) {
        for peer in self.edge_opener.peers() {
            let gw = self.clone();
            let p = peer.clone();
            tokio::spawn(async move { gw.edge_link(&p).await });
            let gw = self.clone();
            tokio::spawn(async move {
                if let Err(e) = gw.tunnel_listener(&peer).await {
                    tracing::error!("edge {peer}: tunnel socket: {e}");
                }
            });
        }
    }

    /// The catalogue link to `peer`: its cut catalogue in, this node's callers out, again on
    /// each change and each reconnect.
    async fn edge_link(self: Arc<Self>, peer: &str) {
        let mut backoff = Duration::from_secs(1);
        loop {
            match self.edge_opener.open(peer, EDGE_PATH, false).await {
                Ok(WsPipe { tx, mut rx }) => {
                    tracing::info!("edge {peer}: catalogue link up");
                    backoff = Duration::from_secs(1);
                    let mut announce = self.catalogue.announce_changed.subscribe();
                    let send = |tx: &mpsc::UnboundedSender<WsMsg>| tx.send(WsMsg::Text(serde_json::to_string(&self.catalogue.announcement()).expect("json")));
                    if send(&tx).is_ok() {
                        loop {
                            tokio::select! {
                                inc = rx.recv() => match inc {
                                    Some(WsMsg::Text(t)) => match serde_json::from_str::<NodeCatalogue>(&t) {
                                        Ok(cat) => { if self.catalogue.set_peer(peer, cat) { self.reload_faces(); } }
                                        Err(e) => tracing::warn!("edge {peer}: bad catalogue: {e}"),
                                    },
                                    Some(WsMsg::Binary(_)) => {}
                                    Some(WsMsg::Close(_)) | None => break,
                                },
                                changed = announce.changed() => {
                                    if changed.is_err() || send(&tx).is_err() { break; }
                                }
                            }
                        }
                    }
                    self.catalogue.peer_down(peer);
                    tracing::info!("edge {peer}: catalogue link down");
                }
                Err(e) => tracing::debug!("edge {peer}: {e}"),
            }
            if self.stopping.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }

    /// `<run>/edge/<peer>.sock`: each connection names a socket on `peer` in its first line,
    /// then its lines cross the edge both ways.
    async fn tunnel_listener(self: Arc<Self>, peer: &str) -> std::io::Result<()> {
        let path = self.catalogue.paths.edge(peer);
        std::fs::create_dir_all(path.parent().expect("under run"))?;
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(awm_proto::mesh::SOCKET_MODE))?;
        loop {
            let (stream, _) = listener.accept().await?;
            let ours = from_this_process(&stream);
            let gw = self.clone();
            let peer = peer.to_string();
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut lines = BufReader::new(r).lines();
                let Ok(Some(first)) = lines.next_line().await else { return };
                let Ok(Tunnel { tunnel, wake }) = serde_json::from_str::<Tunnel>(&first) else { return };
                let Ok(WsPipe { tx, mut rx }) = gw.edge_opener.open(&peer, &format!("{TUNNEL_PREFIX}{tunnel}"), wake && ours).await else {
                    let _ = w.write_all(b"{\"ok\":false,\"status\":502,\"error\":\"the node is unreachable\"}\n").await;
                    return;
                };
                loop {
                    tokio::select! {
                        inc = lines.next_line() => match inc {
                            Ok(Some(l)) if l.len() <= MAX_LINE => { if tx.send(WsMsg::Text(l)).is_err() { break; } }
                            _ => break,
                        },
                        out = rx.recv() => match out {
                            Some(WsMsg::Text(t)) => { if w.write_all(format!("{t}\n").as_bytes()).await.is_err() { break; } }
                            Some(WsMsg::Binary(_)) => {}
                            Some(WsMsg::Close(_)) | None => break,
                        },
                    }
                }
                let _ = tx.send(WsMsg::Close(None));
            });
        }
    }
}

/// Whether the other end of `stream` is this process: only the gateway's own tunnels wake a node.
fn from_this_process(stream: &UnixStream) -> bool {
    stream.peer_cred().ok().and_then(|c| c.pid()) == Some(std::process::id() as i32)
}

/// One end of a stream: `tx` sends toward the far end, `rx` yields what it sends back. The
/// stream ends when either side drops its half or sends `WsMsg::Close`.
pub struct WsPipe {
    pub tx: mpsc::UnboundedSender<WsMsg>,
    pub rx: mpsc::UnboundedReceiver<WsMsg>,
}

impl WsPipe {
    /// Two pipes joined back to back: what one sends, the other receives.
    pub fn pair() -> (WsPipe, WsPipe) {
        let (a_tx, b_rx) = mpsc::unbounded_channel();
        let (b_tx, a_rx) = mpsc::unbounded_channel();
        (WsPipe { tx: a_tx, rx: a_rx }, WsPipe { tx: b_tx, rx: b_rx })
    }
}

/// Drive a client WebSocket from a pipe, until either side ends.
pub fn pipe_from_tungstenite<S>(ws: tokio_tungstenite::WebSocketStream<S>) -> WsPipe
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    use tokio_tungstenite::tungstenite::protocol::{frame::coding::CloseCode, CloseFrame};
    use tokio_tungstenite::tungstenite::Message;
    let (mine, theirs) = WsPipe::pair();
    let WsPipe { tx, mut rx } = theirs;
    let (mut sink, mut stream) = ws.split();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                out = rx.recv() => {
                    let msg = match out {
                        Some(WsMsg::Text(t)) => Message::Text(t.into()),
                        Some(WsMsg::Binary(b)) => Message::Binary(b.into()),
                        Some(WsMsg::Close(reason)) => {
                            let frame = reason.map(|r| CloseFrame { code: CloseCode::Error, reason: r.into() });
                            let _ = sink.send(Message::Close(frame)).await;
                            break;
                        }
                        None => { let _ = sink.close().await; break; }
                    };
                    if sink.send(msg).await.is_err() { break; }
                }
                inc = stream.next() => {
                    let msg = match inc {
                        Some(Ok(Message::Text(t))) => WsMsg::Text(t.to_string()),
                        Some(Ok(Message::Binary(b))) => WsMsg::Binary(b.to_vec()),
                        Some(Ok(Message::Close(f))) => {
                            let _ = tx.send(WsMsg::Close(f.map(|f| f.reason.to_string()).filter(|r| !r.is_empty())));
                            break;
                        }
                        Some(Ok(_)) => continue,
                        Some(Err(e)) => { let _ = tx.send(WsMsg::Close(Some(e.to_string()))); break; }
                        None => break,
                    };
                    if tx.send(msg).is_err() { break; }
                }
            }
        }
    });
    mine
}

/// Connect to a WebSocket with extra headers and return its pipe.
pub async fn connect_ws(url: &str, headers: &[(&str, String)]) -> Result<WsPipe, String> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = url.into_client_request().map_err(|e| e.to_string())?;
    for (k, v) in headers {
        let name = tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(k.as_bytes()).map_err(|e| e.to_string())?;
        req.headers_mut().insert(name, v.parse().map_err(|_| format!("bad header {k}"))?);
    }
    let (ws, _) = tokio_tungstenite::connect_async(req).await.map_err(|e| e.to_string())?;
    Ok(pipe_from_tungstenite(ws))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_this_process_may_wake_a_node() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edge.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let _ours = UnixStream::connect(&path).await.unwrap();
        assert!(from_this_process(&listener.accept().await.unwrap().0));
        let script = "import socket, sys, time; s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); time.sleep(30)";
        let mut other = tokio::process::Command::new("python3").args(["-c", script]).arg(&path).kill_on_drop(true).spawn().unwrap();
        assert!(!from_this_process(&listener.accept().await.unwrap().0));
        let _ = other.kill().await;
    }
}
