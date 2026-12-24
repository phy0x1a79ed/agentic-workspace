//! Cloud file stores (`buckets/`): one per `[bucket.<name>]`, on Google Drive or on OneDrive.
//!
//! Paths are POSIX, relative to the bucket's root. `walk` lists a tree on a backend's `ls`.

use std::path::Path;

use async_trait::async_trait;
use awm_plugin_sdk::VerbError;
use serde::Serialize;

pub mod gdrive;
pub mod onedrive;

pub type Result<T> = std::result::Result<T, VerbError>;

/// The Python exception classes the bucket verbs raised.
pub fn not_found(msg: impl Into<String>) -> VerbError {
    VerbError::new("FileNotFoundError", msg)
}
pub fn not_a_dir(msg: impl Into<String>) -> VerbError {
    VerbError::new("NotADirectoryError", msg)
}
pub fn is_a_dir(msg: impl Into<String>) -> VerbError {
    VerbError::new("IsADirectoryError", msg)
}
pub fn exists(msg: impl Into<String>) -> VerbError {
    VerbError::new("FileExistsError", msg)
}

pub fn io_err(e: std::io::Error) -> VerbError {
    if e.kind() == std::io::ErrorKind::NotFound {
        not_found(e.to_string())
    } else {
        VerbError::runtime(e.to_string())
    }
}

/// Stream a response body into the new file `local` and return its size. A failure removes
/// the partial file.
pub async fn stream_to_file(resp: reqwest::Response, local: &Path) -> Result<i64> {
    stream_span(resp, local, 0, u64::MAX).await
}

/// Write the `take` bytes of a response body that follow its first `skip` bytes, for a server
/// that answers a range request with the whole file.
pub async fn stream_span(resp: reqwest::Response, local: &Path, mut skip: u64, mut take: u64) -> Result<i64> {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    let written: Result<i64> = async {
        let mut file = tokio::fs::File::create(local).await.map_err(io_err)?;
        let (mut stream, mut size) = (resp.bytes_stream(), 0i64);
        while take > 0 {
            let Some(chunk) = stream.next().await else { break };
            let chunk = chunk.map_err(|e| VerbError::runtime(e.to_string()))?;
            let from = skip.min(chunk.len() as u64);
            skip -= from;
            let part = &chunk[from as usize..(chunk.len() as u64).min(from.saturating_add(take)) as usize];
            file.write_all(part).await.map_err(io_err)?;
            take -= part.len() as u64;
            size += part.len() as i64;
        }
        file.flush().await.map_err(io_err)?;
        Ok(size)
    }
    .await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(local).await;
    }
    written
}

/// One file or folder. `path` is relative to the bucket root and is what the verbs take back.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: i64,
    pub mime: String,
    pub modified: String,
    pub id: String,
    pub web_url: String,
}

/// A downloaded file: `path` is the local file.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Got {
    pub filename: String,
    pub mime: String,
    pub size: i64,
    pub path: String,
}

#[async_trait]
pub trait Bucket: Send + Sync {
    /// The immediate children of the folder `path` (`""` is the root).
    async fn ls(&self, path: &str) -> Result<Vec<Entry>>;
    async fn stat(&self, path: &str) -> Result<Entry>;
    /// Stream one file into `dest`. A Google-native doc is exported.
    async fn get(&self, path: &str, dest: &Path) -> Result<Got>;
    /// Up to `len` bytes of the file `path` from `offset`, into `dest`, and the file's entry.
    async fn get_range(&self, path: &str, offset: u64, len: u64, dest: &Path) -> Result<(Got, Entry)>;
    /// Upload the local file `src` to `path`. Without `parents` a missing parent is not-found.
    async fn put(&self, path: &str, src: &Path, mime: Option<&str>, parents: bool) -> Result<Entry>;
    async fn rm(&self, path: &str) -> Result<()>;
    /// Create the folder and every missing parent. An existing folder is fine.
    async fn mkdir(&self, path: &str) -> Result<Entry>;
    async fn mv(&self, src: &str, dst: &str, overwrite: bool, parents: bool) -> Result<Entry>;
    async fn cp(&self, src: &str, dst: &str, overwrite: bool, parents: bool) -> Result<Entry>;
    async fn search(&self, query: &str, limit: usize, path: &str) -> Result<Vec<Entry>>;

    /// Sign in to the store again: a page for Tony without `answer`, and the address it returned
    /// to as `answer`.
    async fn reconnect(&self, _answer: Option<&str>) -> Result<serde_json::Value> {
        Err(awm_chat::unsupported("this drive signs in through its tab in alcor's browser: ask Tony there with the browser's signin"))
    }

    /// Fail unless the store answers for this identity now.
    async fn probe(&self) -> Result<()> {
        self.stat("").await.map(|_| ())
    }
}

/// A remote name as one local path segment.
pub fn local_segment(name: &str) -> String {
    let seg = name.replace('/', "_").replace('\0', "");
    if seg.is_empty() || seg == "." || seg == ".." {
        "_".into()
    } else {
        seg
    }
}

/// Every entry below `path`, breadth first, and whether more than `limit` exist.
pub async fn walk(b: &dyn Bucket, path: &str, limit: usize) -> Result<(Vec<Entry>, bool)> {
    let mut out = vec![];
    let mut queue = std::collections::VecDeque::from([path.to_string()]);
    while let Some(next) = queue.pop_front() {
        for e in b.ls(&next).await? {
            if out.len() >= limit {
                return Ok((out, true));
            }
            if e.is_dir {
                queue.push_back(e.path.clone());
            }
            out.push(e);
        }
    }
    Ok((out, false))
}

/// Build one configured bucket.
pub fn build(cfg: &crate::own::config::BucketConfig, hub: &awm_plugin_sdk::Hub) -> anyhow::Result<std::sync::Arc<dyn Bucket>> {
    match cfg.kind.as_str() {
        "google_drive" => gdrive::GoogleDrive::create(cfg.clone()),
        "onedrive" => onedrive::OneDrive::create(cfg, hub.clone()),
        other => anyhow::bail!("no bucket backend for kind {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn a_whole_file_answer_to_a_range_keeps_only_the_range() {
        let body: Vec<u8> = (0..=255u8).cycle().take(100_000).collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/f", listener.local_addr().unwrap());
        let served = body.clone();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut req = [0u8; 1024];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut req).await;
                sock.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", served.len()).as_bytes()).await.unwrap();
                for part in served.chunks(7_000) {
                    sock.write_all(part).await.unwrap();
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        for (skip, take) in [(0, 10), (6_999, 7_002), (99_990, 50), (0, u64::MAX)] {
            let local = dir.path().join("f");
            let size = super::stream_span(reqwest::get(&url).await.unwrap(), &local, skip, take).await.unwrap();
            let want = &body[skip as usize..body.len().min(skip.saturating_add(take) as usize)];
            assert_eq!((size as usize, std::fs::read(&local).unwrap()), (want.len(), want.to_vec()), "skip {skip} take {take}");
        }
    }
}
