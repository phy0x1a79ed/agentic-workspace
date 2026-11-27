//! OneDrive and SharePoint through a signed-in tab in alcor's shared browser, with no Graph
//! app. `onedrive.js` speaks the SharePoint REST API from inside the page for the metadata.
//! File bytes go over HTTPS from here, with the tab's cookies, so no file size crosses the
//! browser's control link.

use std::path::Path;

use async_trait::async_trait;
use awm_plugin_sdk::{Hub, VerbError};
use futures_util::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_TYPE, COOKIE, RANGE};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use super::{exists, is_a_dir, not_a_dir, not_found, Bucket, Entry, Got, Result};
use crate::config::BucketConfig;
use crate::tab::Tab;

const JS: &str = include_str!("onedrive.js");
/// One request of an upload session, and the size above which an upload takes one.
const CHUNK_BYTES: u64 = 10 << 20;
const JSON_ACCEPT: &str = "application/json;odata=nometadata";

pub struct OneDrive {
    name: String,
    /// The server-relative folder the bucket's paths hang off, such as `/personal/<x>/Documents`.
    /// Unset in the config, it is the signed-in person's OneDrive, looked up on first use.
    root: tokio::sync::OnceCell<String>,
    tab: Tab,
    http: reqwest::Client,
    /// The tab's `Cookie` header, fetched on first use and again when SharePoint refuses it.
    cookie: tokio::sync::Mutex<String>,
}

/// The REST URLs of one path, from `onedrive.js`.
struct Urls {
    api: String,
    file: String,
    add: String,
}

fn io(e: impl std::fmt::Display) -> VerbError {
    VerbError::runtime(e.to_string())
}

impl OneDrive {
    pub fn create(cfg: &BucketConfig, hub: Hub) -> anyhow::Result<std::sync::Arc<dyn Bucket>> {
        let root = match cfg.root.trim_matches('/') {
            "" => tokio::sync::OnceCell::new(),
            r => tokio::sync::OnceCell::new_with(Some(format!("/{r}"))),
        };
        let site = if cfg.site.is_empty() { "onedrive" } else { &cfg.site };
        let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build()?;
        Ok(std::sync::Arc::new(OneDrive { name: cfg.name.clone(), root, tab: Tab::new(hub, site, &["sharepoint.com"]), http, cookie: Default::default() }))
    }

    async fn root(&self) -> Result<&str> {
        let r = self.root.get_or_try_init(|| async { self.tab.eval(JS, "window.__awmDrive.home", &[]).await.map(|v| v.as_str().unwrap_or_default().to_string()) });
        r.await.map(String::as_str)
    }

    /// The server-relative path, which a `.`, `..` or `\` would otherwise walk out of the root.
    async fn abs(&self, path: &str) -> Result<String> {
        if path.contains('\\') || path.split('/').any(|s| s == "." || s == "..") {
            return Err(VerbError::value(format!("bucket {:?}: {path:?} has a `.`, `..` or `\\` segment", self.name)));
        }
        let root = self.root().await?;
        Ok(match path.trim_matches('/') {
            "" => root.to_string(),
            p => format!("{root}/{p}"),
        })
    }

    async fn run(&self, f: &str, args: &[Value]) -> Result<Value> {
        self.tab.eval(JS, &format!("window.__awmDrive.{f}"), args).await.map_err(|e| {
            let code = e.message.split_once(": ").and_then(|(_, rest)| rest.split(':').next()).unwrap_or_default();
            let kinds: [(&str, fn(String) -> VerbError); 4] = [("ENOENT", not_found), ("EISDIR", is_a_dir), ("ENOTDIR", not_a_dir), ("EINVAL", VerbError::value)];
            match kinds.iter().find(|(c, _)| *c == code) {
                Some((_, kind)) => kind(e.message),
                None => e,
            }
        })
    }

    /// A page entry, its server-relative path made relative to the root.
    fn entry(&self, v: Value) -> Entry {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let path = s("path");
        let rel = path.strip_prefix(self.root.get().map(String::as_str).unwrap_or_default()).map(|p| p.trim_start_matches('/').to_string()).unwrap_or(path);
        Entry { name: s("name"), path: rel, is_dir: v["is_dir"].as_bool().unwrap_or(false), size: v["size"].as_i64().unwrap_or(0), mime: s("mime"), modified: s("modified"), id: s("id"), web_url: s("web_url") }
    }

    fn entries(&self, v: Value) -> Vec<Entry> {
        v.as_array().cloned().unwrap_or_default().into_iter().map(|e| self.entry(e)).collect()
    }

    async fn urls(&self, path: &str) -> Result<Urls> {
        let v = self.run("urls", &[json!(self.abs(path).await?)]).await?;
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Ok(Urls { api: s("api"), file: s("file"), add: s("add") })
    }

    /// Send the request with the tab's cookies. A refusal or a bounce to sign-in fetches the
    /// cookies once more, in case the tab's session moved on; a second one is EAUTH.
    async fn send(&self, what: &str, path: &str, req: impl Fn() -> RequestBuilder) -> Result<Response> {
        for fresh in [false, true] {
            let cookie = {
                let mut c = self.cookie.lock().await;
                if fresh || c.is_empty() {
                    *c = self.tab.cookies().await?;
                }
                c.clone()
            };
            let r = req().header(COOKIE, cookie).send().await.map_err(|e| io(format!("{what} {path}: {e}")))?;
            let status = r.status();
            if status.is_success() {
                return Ok(r);
            }
            let auth = status.is_redirection() || status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN;
            if auth && !fresh {
                continue;
            }
            if auth {
                return Err(io(format!("EAUTH: {what} {path}: HTTP {status} (no access, or the SharePoint session needs signing in again through `browser viewer`)")));
            }
            let text: String = r.text().await.unwrap_or_default().chars().take(300).collect();
            if status == StatusCode::NOT_FOUND {
                return Err(not_found(format!("{what} {path}: not found")));
            }
            return Err(io(format!("{what} {path}: HTTP {status} {text}")));
        }
        unreachable!("the second pass returns")
    }

    async fn post(&self, what: &str, path: &str, url: &str, digest: &str, body: Vec<u8>) -> Result<Value> {
        let r = self.send(what, path, || self.http.post(url).header("X-RequestDigest", digest).header(ACCEPT, JSON_ACCEPT).body(body.clone())).await?;
        Ok(r.json().await.unwrap_or(Value::Null))
    }

    async fn digest(&self, u: &Urls, path: &str) -> Result<String> {
        let r = self.send("contextinfo", path, || self.http.post(format!("{}/contextinfo", u.api)).header(ACCEPT, JSON_ACCEPT)).await?;
        let v: Value = r.json().await.map_err(io)?;
        Ok(v["FormDigestValue"].as_str().unwrap_or_default().to_string())
    }

    /// Write up to `len` bytes of `path` from `offset` into a file in `dest`.
    async fn read(&self, path: &str, offset: u64, len: u64, dest: &Path) -> Result<(Got, Entry)> {
        let e = self.stat(path).await?;
        if e.is_dir {
            return Err(is_a_dir(format!("bucket {:?}: {path:?} is a folder", self.name)));
        }
        let size = e.size as u64;
        let end = offset.saturating_add(len).min(size);
        let local = dest.join(super::local_segment(&e.name));
        let mut file = tokio::fs::File::create(&local).await.map_err(io)?;
        let mut got = Got { filename: e.name.clone(), mime: String::new(), size: 0, path: local.display().to_string() };
        if end > offset {
            let url = format!("{}/$value", self.urls(path).await?.file);
            let whole = offset == 0 && end == size;
            let r = self.send("get", path, || match whole {
                true => self.http.get(&url),
                false => self.http.get(&url).header(RANGE, format!("bytes={offset}-{}", end - 1)),
            });
            let r = r.await?;
            if !whole && r.status() != StatusCode::PARTIAL_CONTENT {
                return Err(io(format!("get {path}: SharePoint answered a range with HTTP {}", r.status())));
            }
            got.mime = r.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            let mut body = r.bytes_stream();
            while let Some(chunk) = body.next().await {
                let chunk = chunk.map_err(|x| io(format!("get {path}: {x}")))?;
                file.write_all(&chunk).await.map_err(io)?;
                got.size += chunk.len() as i64;
            }
        }
        file.flush().await.map_err(io)?;
        Ok((got, e))
    }

    async fn transfer(&self, src: &str, dst: &str, overwrite: bool, parents: bool, copy: bool) -> Result<Entry> {
        let from = self.stat(src).await?;
        match self.stat(dst).await {
            Ok(_) if !overwrite => return Err(exists(format!("bucket {:?}: {dst:?} exists (pass overwrite)", self.name))),
            Ok(_) => self.rm(dst).await?,
            Err(e) if e.error_class == "FileNotFoundError" => {}
            Err(e) => return Err(e),
        }
        if parents {
            self.mkdir(parent(dst)).await?;
        }
        self.run("transfer", &[json!(self.abs(src).await?), json!(self.abs(dst).await?), json!(from.is_dir), json!(copy)]).await?;
        self.stat(dst).await
    }
}

fn parent(path: &str) -> &str {
    path.trim_end_matches('/').rsplit_once('/').map(|(p, _)| p).unwrap_or("")
}

#[async_trait]
impl Bucket for OneDrive {
    fn name(&self) -> &str {
        &self.name
    }

    async fn ls(&self, path: &str) -> Result<Vec<Entry>> {
        Ok(self.entries(self.run("ls", &[json!(self.abs(path).await?)]).await?))
    }

    async fn stat(&self, path: &str) -> Result<Entry> {
        Ok(self.entry(self.run("stat", &[json!(self.abs(path).await?)]).await?))
    }

    async fn get(&self, path: &str, dest: &Path) -> Result<Got> {
        Ok(self.read(path, 0, u64::MAX, dest).await?.0)
    }

    async fn get_range(&self, path: &str, offset: u64, len: u64, dest: &Path) -> Result<(Got, Entry)> {
        self.read(path, offset, len, dest).await
    }

    /// One request up to [`CHUNK_BYTES`], else an upload session of that many bytes a request.
    async fn put(&self, path: &str, src: &Path, _mime: Option<&str>, parents: bool) -> Result<Entry> {
        let mut file = tokio::fs::File::open(src).await.map_err(|x| not_found(format!("{}: {x}", src.display())))?;
        let size = file.metadata().await.map_err(io)?.len();
        if parents {
            self.mkdir(parent(path)).await?;
        }
        let u = self.urls(path).await?;
        let digest = self.digest(&u, path).await?;
        let added = |body: Vec<u8>| self.post("put", path, &u.add, &digest, body);
        let missing = |e: VerbError| match e.error_class.as_str() {
            "FileNotFoundError" => not_found(format!("bucket {:?}: the folder above {path:?} does not exist (pass parents to create it)", self.name)),
            _ => e,
        };
        let mut chunk = vec![0u8; CHUNK_BYTES.min(size) as usize];
        if size <= CHUNK_BYTES {
            tokio::io::AsyncReadExt::read_exact(&mut file, &mut chunk).await.map_err(io)?;
            added(chunk).await.map_err(missing)?;
            return self.stat(path).await;
        }
        added(vec![]).await.map_err(missing)?;
        let id = format!("{:032x}", rand::random::<u128>());
        let id = format!("{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..]);
        let mut at = 0u64;
        while at < size {
            let n = CHUNK_BYTES.min(size - at) as usize;
            tokio::io::AsyncReadExt::read_exact(&mut file, &mut chunk[..n]).await.map_err(io)?;
            let op = match (at, at + n as u64 == size) {
                (0, _) => format!("StartUpload(uploadId=guid'{id}')"),
                (_, false) => format!("ContinueUpload(uploadId=guid'{id}',fileOffset={at})"),
                (_, true) => format!("FinishUpload(uploadId=guid'{id}',fileOffset={at})"),
            };
            self.post("put", path, &format!("{}/{op}", u.file), &digest, chunk[..n].to_vec()).await?;
            at += n as u64;
        }
        self.stat(path).await
    }

    async fn rm(&self, path: &str) -> Result<()> {
        self.run("rm", &[json!(self.abs(path).await?)]).await.map(|_| ())
    }

    async fn mkdir(&self, path: &str) -> Result<Entry> {
        Ok(self.entry(self.run("mkdir", &[json!(self.abs(path).await?)]).await?))
    }

    async fn mv(&self, src: &str, dst: &str, overwrite: bool, parents: bool) -> Result<Entry> {
        self.transfer(src, dst, overwrite, parents, false).await
    }

    async fn cp(&self, src: &str, dst: &str, overwrite: bool, parents: bool) -> Result<Entry> {
        self.transfer(src, dst, overwrite, parents, true).await
    }

    async fn search(&self, query: &str, limit: usize, path: &str) -> Result<Vec<Entry>> {
        Ok(self.entries(self.run("search", &[json!(query), json!(limit), json!(self.abs(path).await?)]).await?))
    }
}
