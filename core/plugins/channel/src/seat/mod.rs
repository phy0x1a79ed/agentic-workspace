//! The seats this node hosts, run inside the channel service (DECISIONS § tool-review/channels,
//! Seats). The engine keeps its seats in `services/channel/seats.db` and its link to social.
//! A node the seats plugin ran on has its database moved there at the engine's first start.
//! Each room seat's room is held in process, under the holder `service:seats/<project>/<scope>`,
//! so the room, its inbox and its ack cursor stay valid across a restart.

pub mod brief;
pub mod engine;
pub mod link;
pub mod room;
pub mod store;
pub mod world;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use awm_plugin_sdk::push::Pusher;
use awm_plugin_sdk::Hub;

use crate::channel::Channels;
use engine::{Seats, Settings};
use link::Link;
use room::Rooms;

pub(crate) fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub(crate) fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}

/// The seat engine of one node.
pub struct Host {
    pub seats: Arc<Seats>,
    pub link: Arc<Link>,
    pub rooms: Arc<Rooms>,
    pub here: String,
    pub hub: Hub,
    watch: Mutex<Option<Arc<awm_plugin_sdk::sessions::SessionWatch>>>,
}

/// The seats database a seat host keeps. A node without one hosts no seats.
pub fn db_path() -> PathBuf {
    awm_plugin_sdk::config::service_dir("channel").join("seats.db")
}

/// Move the seats database from `old`, where the seats plugin kept it, to `new`, once. The WAL
/// is checkpointed into the database first, so one rename moves every committed row. A database
/// at both paths, or one another process still has open, is refused, and channel does not start.
pub fn take_db(old: &Path, new: &Path) -> anyhow::Result<()> {
    if !old.is_file() {
        return Ok(());
    }
    if new.exists() {
        anyhow::bail!("a seats database is at both {} and {}: keep one, then start channel again", old.display(), new.display());
    }
    let conn = rusqlite::Connection::open(old)?;
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    drop(conn);
    let open = ["-wal", "-shm"].iter().map(|x| with_suffix(old, x)).find(|p| p.exists());
    if busy != 0 || open.is_some() {
        anyhow::bail!("{} is still open elsewhere, so it does not move: stop the seats service, then start channel again", old.display());
    }
    if let Some(dir) = new.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::rename(old, new)?;
    tracing::info!("the seats database moved from {} to {}", old.display(), new.display());
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

impl Host {
    /// This node's seat engine, when it hosts seats.
    pub async fn open(hub: &Hub, ch: Arc<Channels>) -> anyhow::Result<Option<Arc<Self>>> {
        let path = db_path();
        take_db(&awm_plugin_sdk::config::service_dir("seats").join("seats.db"), &path)?;
        if !path.is_file() {
            return Ok(None);
        }
        let here = ch.here.clone();
        let store = store::Store::open(&path)?;
        let epoch = match store.meta("epoch").await {
            Some(e) => e,
            None => {
                let e = format!("{here}-{:x}", (now() * 1e6) as u64);
                store.set_meta("epoch", &e).await;
                e
            }
        };
        let settings: Settings = store.meta("settings").await.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let link = Link::new(Arc::new(link::ThroughDoor(hub.clone())), store.clone(), epoch);
        let on_return = Arc::new(|(node, session): (String, String), lines: Vec<String>, why| tracing::info!("{} line(s) for hand mount {session}@{node} came back ({why:?})", lines.len()));
        let pusher = Pusher::reflection(hub.clone(), on_return);
        let world = Arc::new(world::Live { hub: hub.clone(), here: here.clone(), link: link.clone(), pusher });
        let seats = Seats::new(store, settings, world);
        let rooms = Rooms::new(ch, seats.clone());
        Ok(Some(Arc::new(Self { seats, link, rooms, here, hub: hub.clone(), watch: Mutex::default() })))
    }

    /// Run the engine for as long as the service runs.
    pub fn start(self: &Arc<Self>) {
        tracing::info!("channel's seat engine starts on {}", self.here);
        let seats = self.seats.clone();
        let watch = awm_plugin_sdk::sessions::SessionWatch::new(self.hub.clone(), "channel-seats", move |_node| {
            let seats = seats.clone();
            async move { seats.wake() }
        });
        watch.ensure(&self.here);
        *self.watch.lock().unwrap_or_else(|p| p.into_inner()) = Some(watch);
        let me = self.clone();
        tokio::spawn(async move {
            me.seats.report_all().await;
            for seat in me.seats.store.all().await.into_iter().filter(store::Seat::is_room) {
                if seat.houston() {
                    me.rooms.close(&seat).await;
                    me.seats.set_room_link(&seat.key(), "").await;
                }
                me.rooms.follow(&seat);
            }
        });
        tokio::spawn(self.seats.clone().tick_forever());
        tokio::spawn(self.link.clone().flush_forever(self.seats.clone()));
        tokio::spawn(self.link.clone().pull_forever(self.seats.clone()));
    }
}

#[cfg(test)]
mod db_tests {
    use super::*;
    use rusqlite::Connection;

    fn rows(path: &Path) -> i64 {
        Connection::open(path).unwrap().query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap()
    }

    /// A database whose rows sit in its WAL, as a writer that stopped without a checkpoint leaves it.
    fn left_in_wal(path: &Path) {
        let scratch = path.with_extension("scratch");
        let c = Connection::open(&scratch).unwrap();
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE t (x); INSERT INTO t VALUES (1), (2);").unwrap();
        for x in ["", "-wal", "-shm"] {
            std::fs::copy(with_suffix(&scratch, x), with_suffix(path, x)).unwrap();
        }
    }

    #[test]
    fn the_seats_database_moves_once_as_one_file_with_its_wal_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("seats/seats.db"), tmp.path().join("channel/seats.db"));
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        left_in_wal(&old);
        take_db(&old, &new).unwrap();
        assert!(["", "-wal", "-shm"].iter().all(|x| !with_suffix(&old, x).exists()));
        assert!(!with_suffix(&new, "-wal").exists(), "one file moved");
        assert_eq!(rows(&new), 2, "the WAL's rows came along");
        take_db(&old, &new).unwrap();
        assert_eq!(rows(&new), 2, "a moved database stays put");

        take_db(&tmp.path().join("nothing/seats.db"), &tmp.path().join("none/seats.db")).unwrap();
        assert!(!tmp.path().join("none").exists(), "a node with no seats gets no folder");
    }

    #[test]
    fn a_database_at_both_paths_or_still_open_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("seats.db"), tmp.path().join("channel/seats.db"));
        left_in_wal(&old);
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, "").unwrap();
        assert!(take_db(&old, &new).unwrap_err().to_string().contains("at both"));
        assert!(old.exists(), "neither moves");

        std::fs::remove_file(&new).unwrap();
        let writer = Connection::open(&old).unwrap();
        writer.execute_batch("PRAGMA journal_mode=WAL; INSERT INTO t VALUES (3);").unwrap();
        assert!(take_db(&old, &new).unwrap_err().to_string().contains("still open"));
        assert!(old.exists() && !new.exists());
        drop(writer);
        take_db(&old, &new).unwrap();
        assert_eq!(rows(&new), 3);
    }
}
