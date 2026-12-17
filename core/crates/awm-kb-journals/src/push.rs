//! Sending this journal's changes to the cache: the node whose role in the edge list is
//! `standby`. Nothing here runs inside a write. A write, a new private mark, a new edge list and
//! the link to the cache coming up each wake the one task that sends.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use inotify::{Inotify, WatchMask};
use serde_json::json;

use crate::cache::Taken;
use crate::changes::Position;
use crate::Journals;

/// The wait after a failed send while the link is up, doubled up to the second value.
const RETRY: (Duration, Duration) = (Duration::from_secs(5), Duration::from_secs(600));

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

    /// Send every change after `held`, the position the cache last confirmed, page by page.
    /// False when a sweep came due first, since it may withdraw a post.
    pub async fn push(&self, node: &str, held: &mut Option<Option<Position>>) -> Result<bool, String> {
        let outside = self.outside();
        let send = |args| async { serde_json::from_value::<Taken>(outside.cache_push(node, args).await?).map_err(|e| e.to_string()) };
        let mut refused = false;
        loop {
            if self.stale.load(Ordering::SeqCst) {
                return Ok(false);
            }
            let at = match held.clone() {
                Some(at) => at,
                None => send(json!({})).await?.held,
            };
            let page = self.page(at).await.map_err(|e| e.message)?;
            let taken = send(json!({"page": page})).await?;
            *held = Some(taken.held);
            if !taken.taken {
                if std::mem::replace(&mut refused, true) {
                    return Err(format!("{node} refused two pages in a row"));
                }
                continue;
            }
            if !page.more {
                return Ok(true);
            }
        }
    }

    /// Keep the cache current for as long as this process runs.
    pub async fn follow(self: Arc<Self>) -> anyhow::Result<()> {
        let mut files = Files::watch(&self.awm_dir)?;
        self.stale.store(true, Ordering::SeqCst);
        let me = self.clone();
        let _watch = AbortOnDrop(tokio::spawn(async move {
            while let Some(changed) = files.next().await {
                match changed {
                    Changed::Link => me.linked.notify_one(),
                    Changed::Edges => me.moved.notify_one(),
                    Changed::Marks => me.sweep_soon(),
                }
            }
        }));
        let (mut held, mut owed, mut wait) = (None, true, RETRY.0);
        loop {
            let mut failed = None;
            if self.stale.load(Ordering::SeqCst) {
                owed = true;
                failed = self.sweep_changes().await.err().map(|e| e.message);
            }
            let up = self.cache_node().filter(|n| self.outside().takes_pages(n));
            match up {
                None => (owed, wait) = (true, RETRY.0),
                Some(node) if owed && failed.is_none() => match self.push(&node, &mut held).await {
                    Ok(true) => (owed, wait) = (false, RETRY.0),
                    Ok(false) => continue,
                    Err(e) => (held, failed) = (None, Some(e)),
                },
                Some(_) => {}
            }
            if let Some(e) = &failed {
                tracing::warn!("journal: the cache is behind, trying again in {}s: {e}", wait.as_secs());
            }
            tokio::select! {
                _ = self.moved.notified() => owed = true,
                _ = self.linked.notified() => {}
                _ = tokio::time::sleep(wait), if failed.is_some() => wait = (wait * 2).min(RETRY.1),
            }
        }
    }
}

/// The watch ends with the task that started it.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Changed {
    Link,
    Edges,
    Marks,
}

/// The files whose change wakes the sender. Each is replaced by a rename, so their folders are
/// watched.
struct Files(inotify::EventStream<[u8; 4096]>, std::path::PathBuf);

impl Files {
    fn watch(awm_dir: &Path) -> anyhow::Result<Files> {
        let inotify = Inotify::init()?;
        let files = Files(inotify.into_event_stream([0; 4096])?, awm_dir.to_path_buf());
        files.add(awm_dir)?;
        files.add(&awm_dir.join("run"))?;
        files.add(&awm_dir.join(awm_plugin_sdk::privacy::DIRNAME))?;
        Ok(files)
    }

    /// Watch a folder that exists. One that does not yet is added when it appears.
    fn add(&self, dir: &Path) -> anyhow::Result<()> {
        if dir.is_dir() {
            self.0.watches().add(dir, WatchMask::CLOSE_WRITE | WatchMask::MOVED_TO | WatchMask::CREATE)?;
        }
        Ok(())
    }

    async fn next(&mut self) -> Option<Changed> {
        loop {
            let event = match self.0.next().await? {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!("journal: the file watch failed: {e}");
                    continue;
                }
            };
            let name = event.name.as_deref().and_then(|n| n.to_str()).unwrap_or("").to_string();
            match name.as_str() {
                "catalogue.json" => return Some(Changed::Link),
                "edges.yml" => return Some(Changed::Edges),
                awm_plugin_sdk::privacy::FILENAME => return Some(Changed::Marks),
                "run" | awm_plugin_sdk::privacy::DIRNAME => {
                    if let Err(e) = self.add(&self.1.join(&name)) {
                        tracing::warn!("journal: cannot watch {name}: {e}");
                    }
                    return Some(Changed::Marks);
                }
                _ => {}
            }
        }
    }
}
