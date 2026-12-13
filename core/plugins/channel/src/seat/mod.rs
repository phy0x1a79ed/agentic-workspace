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

/// Move the seats database from `old`, where the seats plugin kept it, to `new`, once. The
/// journal files go before the database, so a move cut short loses no committed row: the next
/// start finds no database at `new` and moves what is left.
pub fn take_db(old: &Path, new: &Path) -> std::io::Result<()> {
    if new.exists() || !old.is_file() {
        return Ok(());
    }
    if let Some(dir) = new.parent() {
        std::fs::create_dir_all(dir)?;
    }
    for suffix in ["-wal", "-shm", ""] {
        let (from, to) = (with_suffix(old, suffix), with_suffix(new, suffix));
        if from.exists() {
            std::fs::rename(&from, &to)?;
        }
    }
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

    #[test]
    fn the_seats_database_moves_once_with_its_journal() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("seats/seats.db"), tmp.path().join("channel/seats.db"));
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        for (suffix, body) in [("", "db"), ("-wal", "wal"), ("-shm", "shm")] {
            std::fs::write(with_suffix(&old, suffix), body).unwrap();
        }
        take_db(&old, &new).unwrap();
        for (suffix, body) in [("", "db"), ("-wal", "wal"), ("-shm", "shm")] {
            assert_eq!(std::fs::read_to_string(with_suffix(&new, suffix)).unwrap(), body);
            assert!(!with_suffix(&old, suffix).exists());
        }
        std::fs::write(&old, "stale").unwrap();
        take_db(&old, &new).unwrap();
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "db", "a database already in place is never replaced");

        // A move cut short after the journal: the next start moves the database too.
        let (old2, new2) = (tmp.path().join("a/seats.db"), tmp.path().join("b/seats.db"));
        std::fs::create_dir_all(old2.parent().unwrap()).unwrap();
        std::fs::create_dir_all(new2.parent().unwrap()).unwrap();
        std::fs::write(&old2, "db").unwrap();
        std::fs::write(with_suffix(&new2, "-wal"), "wal").unwrap();
        take_db(&old2, &new2).unwrap();
        assert_eq!((std::fs::read_to_string(&new2).unwrap(), std::fs::read_to_string(with_suffix(&new2, "-wal")).unwrap()), ("db".into(), "wal".into()));
        assert!(!tmp.path().join("nothing/seats.db").exists());
        take_db(&tmp.path().join("nothing/seats.db"), &tmp.path().join("none/seats.db")).unwrap();
        assert!(!tmp.path().join("none").exists(), "a node with no seats gets no folder");
    }
}
