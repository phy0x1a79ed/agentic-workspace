//! Sending this journal's changes to the cache: the node whose role in the edge list is
//! `standby`. Nothing here runs inside a write. A write, a new private mark, a new edge list and
//! the link to the cache coming up each wake the one task that sends.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use awm_plugin_sdk::Backoff;
use awm_trust::edges::edges_path;
use futures_util::StreamExt;
use inotify::{Inotify, WatchMask};
use serde_json::json;
use tokio::task::JoinSet;

use crate::changes::Position;
use crate::Journals;

impl Journals {
    /// The node that holds the cache, unless it is this one.
    pub(crate) fn cache_node(&self) -> Option<String> {
        awm_kb_source::cache_node(&self.edges()).filter(|n| *n != self.here())
    }

    /// Say that a tag's name or a private mark may have moved posts without writing them.
    pub(crate) fn sweep_soon(&self) {
        self.stale.store(true, Ordering::SeqCst);
        self.moved.notify_one();
    }

    /// Send every change the cache on `node` does not hold, page by page. A sweep that comes due
    /// runs before the next page, since it may withdraw a post.
    pub async fn push(&self, node: &str) -> Result<(), String> {
        let outside = self.outside();
        let send = |args| async {
            let mut answer = outside.cache_push(node, args).await?;
            serde_json::from_value::<Option<Position>>(answer["held"].take()).map_err(|e| e.to_string())
        };
        let mut held = send(json!({})).await?;
        loop {
            if self.stale.load(Ordering::SeqCst) {
                self.sweep_changes().await.map_err(|e| e.message)?;
            }
            let page = self.page(held).await.map_err(|e| e.message)?;
            held = send(json!({"page": page})).await?;
            if held.as_ref() != Some(&page.to) {
                return Err(format!("{node} refused a page"));
            }
            if !page.more {
                return Ok(());
            }
        }
    }

    /// Keep the cache current for as long as this process runs.
    pub async fn follow(self: Arc<Self>) -> anyhow::Result<()> {
        let mut files = Files::watch(&self.awm_dir)?;
        let me = self.clone();
        let mut watch = JoinSet::new();
        watch.spawn(async move {
            while let Some(changed) = files.next().await {
                match changed {
                    Changed::Link => me.linked.notify_one(),
                    Changed::Edges => me.moved.notify_one(),
                    Changed::Marks => me.sweep_soon(),
                }
            }
        });
        // The wait after a failed send while the link is up.
        let mut backoff = Backoff::doubling(5.0, 600.0);
        let mut owed = true;
        loop {
            let mut retry = None;
            match self.cache_node().filter(|n| self.outside().takes_pages(n)) {
                None => owed = true,
                Some(node) if owed => match self.push(&node).await {
                    Ok(()) => owed = false,
                    Err(e) => {
                        let wait = backoff.wait();
                        tracing::warn!("journal: the cache is behind, trying again in {}s: {e}", wait.as_secs());
                        retry = Some(wait);
                    }
                },
                Some(_) => {}
            }
            if retry.is_none() {
                backoff.reset();
            }
            tokio::select! {
                _ = self.moved.notified() => owed = true,
                _ = self.linked.notified() => {}
                _ = tokio::time::sleep(retry.unwrap_or_default()), if retry.is_some() => {}
            }
        }
    }
}

enum Changed {
    Link,
    Edges,
    Marks,
}

/// The files whose change wakes the sender. Each is replaced by a rename, so their folders are
/// watched.
struct Files {
    events: inotify::EventStream<[u8; 4096]>,
    awm_dir: PathBuf,
    edges: PathBuf,
}

impl Files {
    fn watch(awm_dir: &Path) -> anyhow::Result<Files> {
        let inotify = Inotify::init()?;
        let files = Files { events: inotify.into_event_stream([0; 4096])?, awm_dir: awm_dir.to_path_buf(), edges: edges_path(awm_dir) };
        files.add(awm_dir)?;
        files.add(files.edges.parent().unwrap_or(awm_dir))?;
        files.add(&awm_dir.join("run"))?;
        files.add(&awm_dir.join(awm_plugin_sdk::privacy::DIRNAME))?;
        Ok(files)
    }

    /// Watch a folder that exists. One that does not yet is added when it appears.
    fn add(&self, dir: &Path) -> anyhow::Result<()> {
        if dir.is_dir() {
            self.events.watches().add(dir, WatchMask::CLOSE_WRITE | WatchMask::MOVED_TO | WatchMask::CREATE)?;
        }
        Ok(())
    }

    async fn next(&mut self) -> Option<Changed> {
        loop {
            let event = match self.events.next().await? {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!("journal: the file watch failed: {e}");
                    continue;
                }
            };
            let name = event.name.as_deref().and_then(|n| n.to_str()).unwrap_or("").to_string();
            match name.as_str() {
                "catalogue.json" => return Some(Changed::Link),
                _ if self.edges.file_name().is_some_and(|f| f == name.as_str()) => return Some(Changed::Edges),
                awm_plugin_sdk::privacy::FILENAME => return Some(Changed::Marks),
                "run" | awm_plugin_sdk::privacy::DIRNAME => {
                    if let Err(e) = self.add(&self.awm_dir.join(&name)) {
                        tracing::warn!("journal: cannot watch {name}: {e}");
                    }
                    return Some(Changed::Marks);
                }
                _ => {}
            }
        }
    }
}
