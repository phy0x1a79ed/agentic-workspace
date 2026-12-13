//! The seats this node hosts, run inside the channel service (DECISIONS § tool-review/channels,
//! Seats). The engine is the seats plugin's, moved here: it opens `services/seats/seats.db` in
//! place and keeps the link to social. Each room seat's room is held in process, under the
//! holder the seats plugin's socket used, so the room, its inbox and its ack cursor carry over.
//!
//! **CAUTION** Two engines on one seat start a duplicate agent. The engine waits while the
//! seats service is up on this node, and starts the moment it goes down.

pub mod brief;
pub mod engine;
pub mod link;
pub mod room;
pub mod store;
pub mod world;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use awm_plugin_sdk::push::Pusher;
use awm_plugin_sdk::{Hub, SubscriptionOpts, SupervisedSubscription};
use serde_json::Value;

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
    watch: std::sync::OnceLock<Arc<awm_plugin_sdk::sessions::SessionWatch>>,
}

/// The seats database a seat host keeps. A node without one hosts no seats.
pub fn db_path() -> std::path::PathBuf {
    awm_plugin_sdk::config::service_dir("seats").join("seats.db")
}

/// Whether the seats plugin may run on this node, by the gateway's catalogue. A catalogue
/// with no entry for this node counts as up, so the engine never starts on a guess.
fn seats_up(hub: &Hub) -> bool {
    hub.catalogue().local().is_none_or(|n| n.entries.iter().any(|e| e.plugin == "seats" && e.builds.iter().any(|b| b.up)))
}

/// The longest the guard trusts one event: the catalogue file can land after the event that
/// announced it.
const GUARD_RECHECK: Duration = Duration::from_secs(60);

impl Host {
    /// This node's seat engine, when it hosts seats.
    pub async fn open(hub: &Hub, ch: Arc<Channels>) -> anyhow::Result<Option<Arc<Self>>> {
        let path = db_path();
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
        Ok(Some(Arc::new(Self { seats, link, rooms, here, hub: hub.clone(), watch: Default::default() })))
    }

    /// Run the engine once the seats service is down on this node, and from then on.
    pub fn start(self: &Arc<Self>, hub: Hub) {
        let me = self.clone();
        tokio::spawn(async move {
            let changed = Arc::new(tokio::sync::Notify::new());
            let (c, on_event, h) = (changed.clone(), changed.clone(), hub.clone());
            let opts = SubscriptionOpts { idle_timeout: Duration::from_secs(3600), ..SubscriptionOpts::default() };
            let watch = SupervisedSubscription::spawn(
                "channel:seats-guard",
                opts,
                move || {
                    let (hub, c) = (h.clone(), c.clone());
                    async move {
                        let stream = hub.subscribe("gateway", "awm/services", None).await?;
                        c.notify_one();
                        Ok(stream)
                    }
                },
                move |_: Value| {
                    let c = on_event.clone();
                    async move {
                        c.notify_one();
                        Ok(())
                    }
                },
            );
            let mut told = false;
            while seats_up(&hub) {
                if !told {
                    tracing::warn!("the seats service runs on this node, so channel's seat engine waits for it to stop");
                    told = true;
                }
                let _ = tokio::time::timeout(GUARD_RECHECK, changed.notified()).await;
            }
            drop(watch);
            me.run(hub).await;
        });
    }

    async fn run(self: Arc<Self>, hub: Hub) {
        tracing::info!("channel's seat engine starts on {}", self.here);
        let seats = self.seats.clone();
        let watch = awm_plugin_sdk::sessions::SessionWatch::new(hub, "channel-seats", move |_node| {
            let seats = seats.clone();
            async move { seats.wake() }
        });
        watch.ensure(&self.here);
        let _ = self.watch.set(watch);
        self.seats.report_all().await;
        for seat in self.seats.store.all().await.into_iter().filter(store::Seat::is_room) {
            self.rooms.follow(&seat);
        }
        tokio::spawn(self.seats.clone().tick_forever());
        tokio::spawn(self.link.clone().flush_forever(self.seats.clone()));
        tokio::spawn(self.link.clone().pull_forever(self.seats.clone()));
    }
}
