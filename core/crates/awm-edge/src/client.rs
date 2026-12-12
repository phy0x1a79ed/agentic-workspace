//! The calling side: one warm channel per peer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use awm_gateway::peer::{BoxFuture, EdgeOpener, WsPipe};
use awm_proto::WsMsg;
use awm_trust::edges::{Edge, EdgeKey, EdgeList};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, Mutex};

use crate::frame::{Request, Response, WS_CLOSE, WS_OPEN, WS_SEND};

/// This node's service key, under `$HOME`.
pub const SERVICE_KEY: &str = ".ssh/id_ed25519_awm_service";

pub fn service_key_path() -> String {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    format!("{}/{SERVICE_KEY}", home.trim_end_matches('/'))
}

/// How to open the channel to a peer: plain ssh, so `ssh <peer>` needs no setting of its own
/// (fleet.md R92). The default adds a shared master connection (`ControlMaster`,
/// `ControlPersist`) and a keep-alive. `AWM_EDGE_SSH` names another program to run in its
/// place, with the same arguments.
///
/// A sleeping peer's ssh config may wake it on connect. The child's `AWM_EDGE_WAKE` tells
/// that hook whether this channel may wake the peer (`1`) or must fail fast (`0`, with a
/// short connect timeout so a sweep never waits on a shelved node).
#[derive(Debug, Clone)]
pub struct SshCommand {
    pub program: String,
    pub args: Vec<String>,
    pub wake: bool,
}

/// The variable a peer's ssh wake hook reads.
pub const WAKE_VAR: &str = "AWM_EDGE_WAKE";

impl SshCommand {
    /// `ssh <peer> AWM_EDGE_FROM=<here> awm edge-serve`. A service-key edge logs in with this node's
    /// service key only, and the far `authorized_keys` forces its command, so what it
    /// sends is ignored there. Each key keeps its own master: a master reuses its first login's
    /// key for every channel, so a user master must never carry a service edge.
    pub fn ssh(peer: &str, here: &str, edge: &Edge, wake: bool) -> Self {
        let key = edge.key;
        let kind = match key {
            EdgeKey::User => "user",
            EdgeKey::Service => "service",
        };
        let control = format!("ControlPath=~/.ssh/cm-%C-{kind}");
        let opts = [
            "-T", "-o", "BatchMode=yes", "-o", "ControlMaster=auto", "-o", control.as_str(),
            "-o", "ControlPersist=10m", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3",
        ];
        let mut args: Vec<String> = opts.iter().map(|s| s.to_string()).collect();
        if !wake {
            args.extend(["-o".into(), "ConnectTimeout=10".into()]);
        }
        if key == EdgeKey::Service {
            args.extend(["-i".into(), service_key_path(), "-o".into(), "IdentitiesOnly=yes".into()]);
        }
        if let Some(port) = edge.port {
            args.extend(["-p".into(), port.to_string()]);
        }
        if let Some(user) = &edge.user {
            args.extend(["-l".into(), user.clone()]);
        }
        // A non-interactive ssh shell often lacks ~/.local/bin, where the core binary lives.
        // A node on an older release refuses `--from` and ignores an environment prefix.
        args.extend([peer.to_string(), "PATH=\"$HOME/.local/bin:$PATH\"".into(), format!("AWM_EDGE_FROM={here}"), "awm".into(), "edge-serve".into()]);
        let program = std::env::var("AWM_EDGE_SSH").ok().filter(|p| !p.trim().is_empty()).unwrap_or_else(|| "ssh".into());
        Self { program, args, wake }
    }
}

type Pending = Arc<Mutex<HashMap<u64, mpsc::UnboundedSender<WsMsg>>>>;

struct Channel {
    writer: Mutex<Box<dyn AsyncWrite + Send + Unpin>>,
    pending: Pending,
    alive: Arc<AtomicBool>,
    _child: Option<tokio::process::Child>,
}

impl Channel {
    fn start(reader: impl AsyncRead + Send + Unpin + 'static, writer: impl AsyncWrite + Send + Unpin + 'static,
             child: Option<tokio::process::Child>) -> Arc<Self> {
        let pending: Pending = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        let (p, a) = (pending.clone(), alive.clone());
        tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                match serde_json::from_str::<Response>(&line) {
                    Ok(resp) => {
                        let mut map = p.lock().await;
                        match map.remove(&resp.id) {
                            Some(tx) if resp.more => {
                                let msg = resp.result.and_then(|r| serde_json::from_value::<WsMsg>(r).ok());
                                if msg.is_none_or(|m| tx.send(m).is_ok()) {
                                    map.insert(resp.id, tx);
                                }
                            }
                            Some(tx) => {
                                let _ = tx.send(WsMsg::Close(resp.error));
                            }
                            None => {}
                        }
                    }
                    Err(e) => tracing::warn!("edge: unreadable reply line: {e}"),
                }
            }
            a.store(false, Ordering::SeqCst);
            // Each stream's own task holds a sender too, so dropping these alone would not end it.
            for (_, tx) in p.lock().await.drain() {
                let _ = tx.send(WsMsg::Close(Some("the edge closed".into())));
            }
        });
        Arc::new(Self { writer: Mutex::new(Box::new(writer)), pending, alive, _child: child })
    }
}

/// Opens a channel's two ends to a peer, waking it when the flag says so. Swapped out in tests.
pub type Opener = Arc<dyn Fn(&str, bool) -> std::io::Result<(Box<dyn AsyncRead + Send + Unpin>, Box<dyn AsyncWrite + Send + Unpin>, Option<tokio::process::Child>)> + Send + Sync>;

async fn send_line(ch: &Channel, req: &Request) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(req).expect("json");
    line.push(b'\n');
    let mut w = ch.writer.lock().await;
    w.write_all(&line).await?;
    w.flush().await
}

pub struct EdgeClient {
    open: Opener,
    peers: Vec<String>,
    channels: Mutex<HashMap<String, Arc<Channel>>>,
    next_id: AtomicU64,
}

impl EdgeClient {
    /// A client that reaches each peer `here` dials by `ssh <peer> AWM_EDGE_FROM=<here> awm edge-serve`,
    /// over the edge `edges` names.
    pub fn ssh(here: &str, edges: &EdgeList) -> Self {
        let here = here.to_string();
        let peers = edges.dialable_from(&here);
        let links: HashMap<String, Edge> = edges.edges.get(&here).cloned().unwrap_or_default().into_iter().collect();
        Self::with_opener(peers, Arc::new(move |peer: &str, wake: bool| {
            let edge = links.get(peer).ok_or_else(|| std::io::Error::other(format!("no edge to {peer}")))?;
            let cmd = SshCommand::ssh(peer, &here, edge, wake);
            let mut child = Command::new(&cmd.program)
                .args(&cmd.args)
                .env(WAKE_VAR, if cmd.wake { "1" } else { "0" })
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()?;
            let out = child.stdout.take().expect("piped");
            let inp = child.stdin.take().expect("piped");
            Ok((Box::new(out) as _, Box::new(inp) as _, Some(child)))
        }))
    }

    pub fn with_opener(peers: Vec<String>, open: Opener) -> Self {
        Self { open, peers, channels: Mutex::default(), next_id: AtomicU64::new(1) }
    }

    /// The live channel to `peer`, or a new one.
    async fn channel(&self, peer: &str, wake: bool) -> Result<Arc<Channel>, String> {
        let mut map = self.channels.lock().await;
        if let Some(ch) = map.get(peer) {
            if ch.alive.load(Ordering::SeqCst) {
                return Ok(ch.clone());
            }
        }
        let (r, w, child) = (self.open)(peer, wake).map_err(|e| format!("{peer} is unreachable: {e}"))?;
        let ch = Channel::start(r, w, child);
        map.insert(peer.into(), ch.clone());
        Ok(ch)
    }

    /// Open the stream `path` on `peer`. `wake` lets a new channel wake a sleeping peer.
    pub async fn open_ws(&self, peer: &str, path: &str, wake: bool) -> Result<WsPipe, String> {
        let ch = self.channel(peer, wake).await?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (mine, theirs) = WsPipe::pair();
        let WsPipe { tx: to_me, rx: mut from_me } = theirs;
        ch.pending.lock().await.insert(id, to_me.clone());
        // A channel whose reader already ended cleared its streams before this one joined.
        if !ch.alive.load(Ordering::SeqCst) {
            ch.pending.lock().await.remove(&id);
            return Err(format!("{peer} is unreachable: its channel closed"));
        }
        let open = Request { id, name: WS_OPEN.into(), args: serde_json::json!({"path": path}) };
        if let Err(e) = send_line(&ch, &open).await {
            ch.alive.store(false, Ordering::SeqCst);
            ch.pending.lock().await.remove(&id);
            return Err(format!("{peer} is unreachable: {e}"));
        }
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    // A local socket can send its last frame and close at once: send the frame first.
                    biased;
                    msg = from_me.recv() => match msg {
                        Some(WsMsg::Close(_)) | None => break,
                        Some(m) => {
                            let req = Request { id, name: WS_SEND.into(), args: serde_json::to_value(&m).unwrap_or_default() };
                            if send_line(&ch, &req).await.is_err() { break; }
                        }
                    },
                    _ = to_me.closed() => break,
                }
            }
            ch.pending.lock().await.remove(&id);
            let _ = send_line(&ch, &Request { id, name: WS_CLOSE.into(), args: Value::Null }).await;
        });
        Ok(mine)
    }
}

impl EdgeOpener for EdgeClient {
    fn peers(&self) -> Vec<String> {
        self.peers.clone()
    }
    fn open<'a>(&'a self, peer: &'a str, path: &'a str, wake: bool) -> BoxFuture<'a, Result<WsPipe, String>> {
        Box::pin(self.open_ws(peer, path, wake))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(key: EdgeKey) -> Edge {
        Edge { network: awm_trust::edges::Network::Tailscale, key, port: None, user: None }
    }

    #[test]
    fn a_user_edge_names_this_node_and_keeps_a_user_master() {
        let cmd = SshCommand::ssh("alcor", "mizar", &edge(EdgeKey::User), false);
        let n = cmd.args.len();
        assert_eq!(cmd.args[n - 5..], ["alcor", "PATH=\"$HOME/.local/bin:$PATH\"", "AWM_EDGE_FROM=mizar", "awm", "edge-serve"]);
        assert!(cmd.args.iter().any(|a| a == "ControlPath=~/.ssh/cm-%C-user"));
        assert!(!cmd.args.iter().any(|a| a == "-i" || a == "IdentitiesOnly=yes"), "a user edge uses the login's own keys");
    }

    #[test]
    fn only_a_waking_channel_waits_on_the_connect() {
        let sweep = SshCommand::ssh("shogun", "mizar", &edge(EdgeKey::User), false);
        assert!(!sweep.wake && sweep.args.iter().any(|a| a == "ConnectTimeout=10"), "a sweep fails fast on a shelved peer");
        let ask = SshCommand::ssh("shogun", "mizar", &edge(EdgeKey::User), true);
        assert!(ask.wake && !ask.args.iter().any(|a| a.starts_with("ConnectTimeout")), "a wake leaves the connect timeout to the peer's ssh config");
    }

    #[test]
    fn a_service_edge_logs_in_with_the_service_key_only() {
        let service = Edge { port: Some(2201), user: Some("awm".into()), ..edge(EdgeKey::Service) };
        let cmd = SshCommand::ssh("alcor", "altair", &service, false);
        let at = cmd.args.iter().position(|a| a == "-i").expect("-i");
        assert!(cmd.args[at + 1].ends_with(SERVICE_KEY));
        let port = cmd.args.iter().position(|a| a == "-p").expect("-p");
        assert_eq!(cmd.args[port + 1], "2201");
        let user = cmd.args.iter().position(|a| a == "-l").expect("-l");
        assert_eq!(cmd.args[user + 1], "awm");
        assert!(cmd.args.iter().any(|a| a == "IdentitiesOnly=yes"));
        assert!(cmd.args.iter().any(|a| a == "ControlPath=~/.ssh/cm-%C-service"), "a service master never shares a user master's socket");
        let peer = cmd.args.iter().position(|a| a == "alcor").unwrap();
        assert!(at < peer && port < peer && user < peer, "the options precede the host");
        assert_eq!(cmd.args[cmd.args.len() - 3..], ["AWM_EDGE_FROM=altair", "awm", "edge-serve"]);
    }
}
