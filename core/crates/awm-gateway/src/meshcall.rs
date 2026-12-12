//! The gateway as a mesh caller: it dials a plugin's socket, or a peer through the edge, signed
//! with the node key as plugin `gateway` (mesh-wire § The socket protocol).

use std::path::Path;
use std::time::Duration;

use awm_proto::mesh::{CallBody, Op, Reply, SessionBody, Tunnel, EmitBody, GATEWAY_PLUGIN, MAX_LINE};
use awm_trust::mesh::Key;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixStream;

/// Where a dial goes: a local socket, or a socket on a peer through its edge socket.
#[derive(Debug, Clone)]
pub enum Target<'a> {
    Local(&'a Path),
    Edge { edge: &'a Path, socket: String, wake: bool },
}

#[derive(Debug, thiserror::Error)]
pub enum DialError {
    #[error("{0}")]
    Connect(String),
    #[error("{0}")]
    Io(String),
    #[error("the callee closed the connection without answering")]
    Closed,
    #[error("did not answer within {0:.0}s")]
    Timeout(f64),
}

/// An open exchange: its reader of lines and its writer.
pub struct Conn {
    pub lines: tokio::io::Lines<BufReader<OwnedReadHalf>>,
    pub writer: OwnedWriteHalf,
}

impl Conn {
    pub async fn send(&mut self, line: &str) -> Result<(), DialError> {
        let mut out = Vec::with_capacity(line.len() + 1);
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
        self.writer.write_all(&out).await.map_err(|e| DialError::Io(e.to_string()))
    }

    pub async fn recv(&mut self) -> Result<Option<String>, DialError> {
        match self.lines.next_line().await {
            Ok(Some(l)) if l.len() > MAX_LINE => Err(DialError::Io("a line over the mesh limit".into())),
            Ok(l) => Ok(l),
            Err(e) => Err(DialError::Io(e.to_string())),
        }
    }
}

/// Connect to `target` and send the hello and body for `to`/`op`.
pub async fn open(target: &Target<'_>, key: &Key, node: &str, to: &str, op: Op, body: &str) -> Result<Conn, DialError> {
    let path = match target {
        Target::Local(p) => *p,
        Target::Edge { edge, .. } => *edge,
    };
    let stream = UnixStream::connect(path).await.map_err(|e| DialError::Connect(format!("{to}: {e}")))?;
    let (r, writer) = stream.into_split();
    let mut conn = Conn { lines: BufReader::new(r).lines(), writer };
    if let Target::Edge { socket, wake, .. } = target {
        conn.send(&serde_json::to_string(&Tunnel { tunnel: socket.clone(), wake: *wake }).expect("json")).await?;
    }
    let hello = awm_trust::mesh::hello(key, node, GATEWAY_PLUGIN, to, op, body);
    conn.send(&serde_json::to_string(&hello).expect("json")).await?;
    conn.send(body).await?;
    Ok(conn)
}

/// Read one answer line.
pub async fn answer(conn: &mut Conn) -> Result<Reply, DialError> {
    let line = conn.recv().await?.ok_or(DialError::Closed)?;
    serde_json::from_str(&line).map_err(|e| DialError::Io(format!("bad answer: {e}")))
}

/// One call. Dropping the future closes the connection, which cancels the call.
pub async fn call(target: &Target<'_>, key: &Key, node: &str, to: &str, body: &CallBody, timeout: Duration) -> Result<Reply, DialError> {
    let line = serde_json::to_string(body).expect("json");
    let exchange = async {
        let mut conn = open(target, key, node, to, Op::Call, &line).await?;
        answer(&mut conn).await
    };
    tokio::time::timeout(timeout, exchange).await.map_err(|_| DialError::Timeout(timeout.as_secs_f64()))?
}

/// Open an emit stream. The answer line is read before this returns.
pub async fn emit(target: &Target<'_>, key: &Key, node: &str, to: &str, topic: &str) -> Result<(Reply, Conn), DialError> {
    let line = serde_json::to_string(&EmitBody { topic: topic.into() }).expect("json");
    let mut conn = open(target, key, node, to, Op::Emit, &line).await?;
    let reply = tokio::time::timeout(Duration::from_secs(10), answer(&mut conn)).await.map_err(|_| DialError::Timeout(10.0))??;
    Ok((reply, conn))
}

/// Open a direct session. The answer line is read before this returns.
pub async fn session(target: &Target<'_>, key: &Key, node: &str, to: &str, body: &SessionBody, wait: Duration) -> Result<(Reply, Conn), DialError> {
    let line = serde_json::to_string(body).expect("json");
    let mut conn = open(target, key, node, to, Op::Session, &line).await?;
    let reply = tokio::time::timeout(wait, answer(&mut conn)).await.map_err(|_| DialError::Timeout(wait.as_secs_f64()))??;
    Ok((reply, conn))
}
