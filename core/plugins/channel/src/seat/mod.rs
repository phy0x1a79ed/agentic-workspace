//! The seats this node hosts, run inside the channel service (DECISIONS § tool-review/channels,
//! Seats). The engine is the seats plugin's, moved here: it opens `services/seats/seats.db` in
//! place and keeps the link to social. Each room seat's room is held in process, under the
//! holder the seats plugin's socket used, so the room, its inbox and its ack cursor carry over.
//!
//! **CAUTION** Two engines on one seat start a duplicate agent. The engine runs only while the
//! gateway's service table says the seats service may not run on this node: absent, or
//! disabled and stopped. A seats service that is enabled but not yet started, as at a gateway
//! restart, counts as running. When seats may run again, the engine stops.

pub mod brief;
pub mod engine;
pub mod link;
pub mod room;
pub mod store;
pub mod world;
#[cfg(test)]
mod tests;
/// The seats plugin's own store, to check that the build being replaced reads what this one
/// writes. It goes with the seats plugin in wave C.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../seats/src/store.rs"]
mod old_store;

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_plugin_sdk::push::Pusher;
use awm_plugin_sdk::{Hub, SubscriptionOpts, SupervisedSubscription};
use serde_json::{json, Value};
use tokio::sync::Notify;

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
    running: AtomicBool,
    /// The engine's own tasks and session watch, while it runs.
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    watch: Mutex<Option<Arc<awm_plugin_sdk::sessions::SessionWatch>>>,
}

/// The seats database a seat host keeps. A node without one hosts no seats.
pub fn db_path() -> std::path::PathBuf {
    awm_plugin_sdk::config::service_dir("seats").join("seats.db")
}

/// Whether the seats service may run on this node, by the gateway's service table (`gateway
/// services`). An enabled seats service that is not up yet, as at a gateway restart, counts as
/// yes. Only an absent one, or one disabled and stopped, is no. A table that is no list is yes.
pub fn seats_may_run(table: &Value) -> bool {
    let Some(rows) = table.as_array() else { return true };
    rows.iter().filter(|r| r["plugin"] == "seats" || r["name"] == "seats").any(|r| r["enabled"] != json!(false) || !matches!(r["status"].as_str(), Some("disabled" | "stopped")))
}

/// The longest the guard trusts one event: it asks again this often whatever arrives.
const GUARD_RECHECK: Duration = Duration::from_secs(60);

/// Run the engine exactly while the seats service may not run: `engine(true)` starts it,
/// `engine(false)` stops it. `table` reads the gateway's service table, None when the gateway
/// does not answer, which changes nothing. `changed` fires on each `awm/services` event. It
/// never returns.
pub async fn guard<T, F>(table: T, changed: Arc<Notify>, mut engine: impl FnMut(bool))
where
    T: Fn() -> F,
    F: Future<Output = Option<Value>>,
{
    let (mut running, mut told) = (false, false);
    loop {
        let Some(t) = table().await else {
            let _ = tokio::time::timeout(GUARD_RECHECK, changed.notified()).await;
            continue;
        };
        let want = !seats_may_run(&t);
        if want != running {
            if running {
                tracing::warn!("the seats service may run on this node again, so channel's seat engine stops");
            }
            running = want;
            told = false;
            engine(want);
        } else if !want && !told {
            tracing::warn!("the seats service may run on this node, so channel's seat engine waits");
            told = true;
        }
        let _ = tokio::time::timeout(GUARD_RECHECK, changed.notified()).await;
    }
}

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
        Ok(Some(Arc::new(Self { seats, link, rooms, here, hub: hub.clone(), running: AtomicBool::new(false), tasks: Mutex::default(), watch: Mutex::default() })))
    }

    /// Whether the engine runs now. Until it does, seat calls that change anything are refused.
    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Guard the engine for as long as the service runs.
    pub fn start(self: &Arc<Self>, hub: Hub) {
        let changed = Arc::new(Notify::new());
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
        let me = self.clone();
        tokio::spawn(async move {
            let _watch = watch;
            let table = || {
                let hub = hub.clone();
                async move { hub.call_with("gateway", "services", json!({}), &awm_plugin_sdk::CallOpts { timeout: Duration::from_secs(20), ..Default::default() }).await.ok() }
            };
            let engine = me.clone();
            guard(table, changed, move |on| if on { engine.run() } else { engine.halt() }).await;
        });
    }

    fn run(self: &Arc<Self>) {
        tracing::info!("channel's seat engine starts on {}", self.here);
        let seats = self.seats.clone();
        let watch = awm_plugin_sdk::sessions::SessionWatch::new(self.hub.clone(), "channel-seats", move |_node| {
            let seats = seats.clone();
            async move { seats.wake() }
        });
        watch.ensure(&self.here);
        *self.watch.lock().unwrap_or_else(|p| p.into_inner()) = Some(watch);
        let me = self.clone();
        let boot = tokio::spawn(async move {
            me.seats.report_all().await;
            for seat in me.seats.store.all().await.into_iter().filter(store::Seat::is_room) {
                me.rooms.follow(&seat);
            }
        });
        let mut tasks = self.tasks.lock().unwrap_or_else(|p| p.into_inner());
        tasks.push(boot.abort_handle());
        tasks.push(tokio::spawn(self.seats.clone().tick_forever()).abort_handle());
        tasks.push(tokio::spawn(self.link.clone().flush_forever(self.seats.clone())).abort_handle());
        tasks.push(tokio::spawn(self.link.clone().pull_forever(self.seats.clone())).abort_handle());
        self.running.store(true, Ordering::SeqCst);
    }

    /// Stop the engine's tasks. The seats, their rooms and their agents stay as they are.
    fn halt(&self) {
        self.running.store(false, Ordering::SeqCst);
        for t in self.tasks.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            t.abort();
        }
        self.rooms.halt();
        self.watch.lock().unwrap_or_else(|p| p.into_inner()).take();
    }
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    fn seats(enabled: bool, status: &str) -> Option<Value> {
        Some(json!([{"name": "channel", "plugin": "channel", "enabled": true, "status": "up"}, {"name": "seats", "plugin": "seats", "enabled": enabled, "status": status}]))
    }

    #[tokio::test(start_paused = true)]
    async fn the_guard_runs_the_engine_only_while_seats_may_not_run_here() {
        let table: Arc<Mutex<Option<Value>>> = Arc::default();
        let runs: Arc<Mutex<Vec<bool>>> = Arc::default();
        let changed = Arc::new(Notify::new());
        let (t, r) = (table.clone(), runs.clone());
        tokio::spawn(guard(move || std::future::ready(t.lock().unwrap().clone()), changed.clone(), move |on| r.lock().unwrap().push(on)));
        let step = |v: Option<Value>| {
            let (table, runs, changed) = (table.clone(), runs.clone(), changed.clone());
            async move {
                *table.lock().unwrap() = v;
                changed.notify_one();
                tokio::time::sleep(Duration::from_millis(10)).await;
                runs.lock().unwrap().clone()
            }
        };
        assert!(step(None).await.is_empty(), "no gateway: the engine does not start on a guess");
        assert!(step(seats(true, "stopped")).await.is_empty(), "a gateway restart: seats is enabled and not up yet");
        assert!(step(seats(true, "up")).await.is_empty());
        assert!(step(seats(false, "up")).await.is_empty(), "disabled, but its process runs on");
        assert_eq!(step(seats(false, "disabled")).await, [true], "disabled and stopped: the engine starts");
        assert_eq!(step(None).await, [true], "a gateway that does not answer changes nothing");
        assert_eq!(step(seats(true, "stopped")).await, [true, false], "seats enabled again: the engine stops");
        assert_eq!(step(Some(json!([{"name": "channel", "plugin": "channel", "enabled": true, "status": "up"}]))).await, [true, false, true], "no seats plugin at all");
        tokio::time::sleep(GUARD_RECHECK * 3).await;
        assert_eq!(runs.lock().unwrap().len(), 3, "a recheck with nothing new changes nothing");
    }
}
