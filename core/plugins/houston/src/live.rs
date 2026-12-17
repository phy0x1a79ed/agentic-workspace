//! The WebSocket of `/api/live`: sessions, the lock and the one conversation a browser watches.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use crate::conv::{self, Target};
use crate::gate::Browser;
use crate::http::{lock_json, App};
use crate::sessions::Snapshot;

const PING: Duration = Duration::from_secs(25);
const POLL: Duration = Duration::from_secs(15);
/// News from several nodes within this window becomes one refresh.
const COALESCE: Duration = Duration::from_millis(300);
/// A browser that takes longer than this to accept a message is let go.
pub const WRITE: Duration = Duration::from_secs(10);
const QUEUE: usize = 16;
const IN_MAX: usize = 16 * 1024;

/// What the sockets share: how many there are, the latest sessions and the lock's changes.
pub struct Live {
    browsers: watch::Sender<usize>,
    sessions: watch::Sender<Arc<Snapshot>>,
    locks: broadcast::Sender<()>,
    /// The latest `events` push.
    events: watch::Sender<Value>,
}

impl Live {
    pub fn new() -> Live {
        Live { browsers: watch::channel(0).0, sessions: watch::channel(Arc::new(Snapshot { sessions: vec![], nodes: vec![] })).0, locks: broadcast::channel(8).0, events: watch::channel(json!({"t": "events", "open": []})).0 }
    }

    /// News of each change to a lock.
    pub fn lock_news(&self) -> broadcast::Receiver<()> {
        self.locks.subscribe()
    }

    /// Tell the sockets that some browser's lock may have changed.
    pub fn locks_changed(&self) {
        let _ = self.locks.send(());
    }

    fn publish(&self, now: Snapshot) {
        self.sessions.send_if_modified(|kept| {
            let changed = **kept != now;
            if changed {
                *kept = Arc::new(now);
            }
            changed
        });
    }

    pub fn publish_events(&self, push: Value) {
        self.events.send_if_modified(|kept| {
            let changed = *kept != push;
            if changed {
                *kept = push;
            }
            changed
        });
    }

    pub fn sessions_watch(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.sessions.subscribe()
    }

    pub fn browsers_watch(&self) -> watch::Receiver<usize> {
        self.browsers.subscribe()
    }

    pub fn browsers(&self) -> usize {
        *self.browsers.borrow()
    }
}

struct Joined<'a>(&'a Live);

impl<'a> Joined<'a> {
    fn new(live: &'a Live) -> Self {
        live.browsers.send_modify(|n| *n += 1);
        Joined(live)
    }
}

impl Drop for Joined<'_> {
    fn drop(&mut self) {
        self.0.browsers.send_modify(|n| *n -= 1);
    }
}

/// Keep the sessions fresh while a browser is connected: at a node's news, else every few seconds.
pub async fn keep_fresh(app: Arc<App>) {
    let mut watched = app.live.browsers.subscribe();
    loop {
        while *watched.borrow_and_update() == 0 {
            if watched.changed().await.is_err() {
                return;
            }
        }
        app.sessions.watch_events();
        app.sessions.refresh().await;
        app.live.publish(app.sessions.snapshot());
        tokio::select! {
            _ = app.sessions.wake.notified() => tokio::time::sleep(COALESCE).await,
            _ = tokio::time::sleep(POLL) => {}
            _ = watched.changed() => {}
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Op {
    Watch { node: String, id: String, after: String },
    Unwatch,
}

/// The follow task of the one conversation a socket watches, ended when it is replaced or the socket goes.
struct Following(JoinHandle<()>);

impl Drop for Following {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub async fn upgrade(State(app): State<Arc<App>>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    match app.gate.own_page(&headers) {
        Ok(browser) => ws.max_message_size(IN_MAX).on_upgrade(move |socket| run(app, browser, headers, socket)),
        Err(refusal) => app.refuse(refusal).into_response(),
    }
}

pub fn now_s() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// How long until the sign-in or the open lock ends, whichever is first.
pub fn next_end(app: &App, browser: &Browser) -> Duration {
    let ends = [Some(browser.until), app.gate.lock_of(browser).until];
    let soonest = ends.into_iter().flatten().min().unwrap_or(browser.until);
    Duration::from_secs((soonest - now_s()).max(1) as u64)
}

fn sessions_push(snapshot: &Snapshot) -> Value {
    let mut push = serde_json::to_value(snapshot).unwrap_or_default();
    push["t"] = json!("sessions");
    push
}

fn lock_push(app: &App, browser: &Browser) -> Value {
    let mut push = lock_json(app.gate.lock_of(browser));
    push["t"] = json!("lock");
    push
}

pub async fn write(sink: &mut (impl SinkExt<Message> + Unpin), message: Message) -> bool {
    matches!(tokio::time::timeout(WRITE, sink.send(message)).await, Ok(Ok(())))
}

async fn run(app: Arc<App>, browser: Browser, headers: HeaderMap, socket: WebSocket) {
    let _joined = Joined::new(&app.live);
    app.sessions.wake.notify_one();
    let (mut sink, mut incoming) = socket.split();
    let (news, mut queue) = mpsc::channel::<Value>(QUEUE);
    let (mut sessions, mut locks, mut events) = (app.live.sessions.subscribe(), app.live.locks.subscribe(), app.live.events.subscribe());
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING, PING);
    let mut _following: Option<Following> = None;
    let mut last_lock = None;
    let first = sessions_push(&sessions.borrow_and_update());
    if !write(&mut sink, Message::text(first.to_string())).await {
        return;
    }
    let first = events.borrow_and_update().to_string();
    if !write(&mut sink, Message::text(first)).await {
        return;
    }
    loop {
        let lock = lock_push(&app, &browser);
        if last_lock.as_ref() != Some(&lock) {
            if !write(&mut sink, Message::text(lock.to_string())).await {
                return;
            }
            last_lock = Some(lock);
        }
        let end = next_end(&app, &browser);
        let message = tokio::select! {
            msg = incoming.next() => match msg {
                Some(Ok(Message::Text(text))) => {
                    match serde_json::from_str::<Op>(&text) {
                        Ok(Op::Watch { node, id, after }) => {
                            _following = app.target(&node, &id).ok().map(|t: Target| Following(tokio::spawn(conv::follow(app.fleet.clone(), t, after, news.clone()))));
                        }
                        Ok(Op::Unwatch) => _following = None,
                        Err(_) => {}
                    }
                    None
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                Some(Ok(_)) => None,
            },
            Some(push) = queue.recv() => Some(Message::text(push.to_string())),
            Ok(()) = sessions.changed() => Some(Message::text(sessions_push(&sessions.borrow_and_update()).to_string())),
            Ok(()) = events.changed() => Some(Message::text(events.borrow_and_update().to_string())),
            _ = locks.recv() => None,
            _ = ping.tick() => Some(Message::Ping(Default::default())),
            _ = tokio::time::sleep(end) => {
                if app.gate.may_read(&headers).is_err() {
                    return;
                }
                None
            }
        };
        if let Some(message) = message {
            if !write(&mut sink, message).await {
                return;
            }
        }
    }
}
