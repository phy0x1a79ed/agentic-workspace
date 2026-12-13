//! What both directions of the mesh share (`docs/mcp-curation/mesh-wire.md`): one line of
//! JSON on a socket, the files the gateway writes, and the call this task is serving.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use awm_proto::mesh::{Link, MAX_LINE};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The next line, without its newline. None at the end of the stream.
pub(crate) async fn read_line<R: AsyncBufRead + Unpin>(r: &mut R) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    if (&mut *r).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut buf).await? == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if buf.len() > MAX_LINE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("a line over {MAX_LINE} bytes")));
    }
    String::from_utf8(buf).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub(crate) async fn write_line<W: AsyncWrite + Unpin>(w: &mut W, line: &str) -> io::Result<()> {
    let mut buf = Vec::with_capacity(line.len() + 1);
    buf.extend_from_slice(line.as_bytes());
    buf.push(b'\n');
    w.write_all(&buf).await?;
    w.flush().await
}

/// Resolve once the peer closes its end. Anything it sends meanwhile is dropped.
pub(crate) async fn closed<R: AsyncRead + Unpin>(r: &mut R) {
    let mut buf = [0u8; 512];
    while matches!(r.read(&mut buf).await, Ok(n) if n > 0) {}
}

type Stamp = Option<(SystemTime, u64, u64)>;

/// A JSON file the gateway rewrites, reread when its mtime, size or inode changes.
pub(crate) struct Watched<T> {
    path: PathBuf,
    held: Mutex<Option<(Stamp, Arc<T>)>>,
}

impl<T: DeserializeOwned + Default> Watched<T> {
    pub fn new(path: PathBuf) -> Self {
        Self { path, held: Mutex::new(None) }
    }

    pub fn get(&self) -> Arc<T> {
        let stamp = std::fs::metadata(&self.path).ok().map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), m.ino()));
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        match held.as_ref() {
            Some((s, v)) if *s == stamp => v.clone(),
            _ => {
                let v: Arc<T> = Arc::new(awm_proto::mesh::read_json(&self.path));
                *held = Some((stamp, v.clone()));
                v
            }
        }
    }
}

/// The call this task serves: the token to hand on, the node it came from when that is not
/// this one, whether it asked for stable builds, and whether any call made for it reached an
/// experimental build.
#[derive(Clone, Default)]
pub(crate) struct Serving {
    pub token: Option<String>,
    pub chain: Vec<Link>,
    pub origin: Option<String>,
    pub stable: bool,
    pub experimental: Arc<AtomicBool>,
}

tokio::task_local! {
    pub(crate) static SERVING: Serving;
}

pub(crate) fn serving() -> Serving {
    SERVING.try_with(Clone::clone).unwrap_or_default()
}

/// Fold an answer's experimental bit into the call being served.
pub(crate) fn reached(experimental: bool) {
    if experimental {
        let _ = SERVING.try_with(|s| s.experimental.store(true, Ordering::SeqCst));
    }
}
