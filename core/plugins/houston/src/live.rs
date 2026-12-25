//! The WebSocket of `/api/live`: sessions and the one conversation a browser watches.

use std::sync::Arc;
use std::time::Duration;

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
use crate::http::App;
use crate::sessions::Snapshot;
use crate::term;

const PING: Duration = Duration::from_secs(25);
const POLL: Duration = Duration::from_secs(15);
/// News from several nodes within this window becomes one refresh.
const COALESCE: Duration = Duration::from_millis(300);
/// The same with no browser to show it to. The tree still learns where each session worked.
const UNSEEN: Duration = Duration::from_secs(30);
const UNSEEN_POLL: Duration = Duration::from_secs(600);
/// A browser that takes longer than this to accept a message is let go.
pub const WRITE: Duration = Duration::from_secs(10);
const QUEUE: usize = 16;
const IN_MAX: usize = 16 * 1024;

/// What the sockets share: how many there are, the latest sessions and events.
pub struct Live {
    browsers: watch::Sender<usize>,
    sessions: watch::Sender<Arc<Snapshot>>,
    /// The latest `events` push.
    events: watch::Sender<Value>,
    /// What every browser hears once, and none asks for.
    news: broadcast::Sender<Value>,
}

impl Live {
    pub fn new() -> Live {
        Live { browsers: watch::channel(0).0, sessions: watch::channel(Arc::new(Snapshot { sessions: vec![], nodes: vec![] })).0, events: watch::channel(json!({"t": "events", "open": []})).0, news: broadcast::channel(QUEUE).0 }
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

    pub fn tell(&self, push: Value) {
        let _ = self.news.send(push);
    }

    #[cfg(test)]
    pub fn news_watch(&self) -> broadcast::Receiver<Value> {
        self.news.subscribe()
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

/// Keep the sessions fresh at a node's news, and at intervals: short ones while a browser is connected.
pub async fn keep_fresh(app: Arc<App>) {
    let mut watched = app.live.browsers.subscribe();
    let mut places = term::Places::default();
    loop {
        let (settle, poll) = if *watched.borrow_and_update() > 0 { (COALESCE, POLL) } else { (UNSEEN, UNSEEN_POLL) };
        app.sessions.watch_events();
        app.sessions.refresh().await;
        let now = app.sessions.snapshot();
        app.tree.note(&now);
        let left = places.left(&now);
        if !left.is_empty() {
            let app = app.clone();
            tokio::spawn(async move { term::discard(&app, left).await });
        }
        app.live.publish(now);
        let news = async {
            app.sessions.wake.notified().await;
            tokio::time::sleep(settle).await;
        };
        tokio::select! {
            _ = news => {}
            _ = tokio::time::sleep(poll) => {}
            gone = watched.changed() => if gone.is_err() { return },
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
    match app.own_page(&headers) {
        Ok(browser) => ws.max_message_size(IN_MAX).on_upgrade(move |socket| async move {
            app.gate.while_signed_in(&browser, run(app.clone(), socket)).await;
        }),
        Err(error) => error.into_response(),
    }
}

fn sessions_push(snapshot: &Snapshot) -> Value {
    let mut push = serde_json::to_value(snapshot).unwrap_or_default();
    push["t"] = json!("sessions");
    push
}

pub async fn write(sink: &mut (impl SinkExt<Message> + Unpin), message: Message) -> bool {
    matches!(tokio::time::timeout(WRITE, sink.send(message)).await, Ok(Ok(())))
}

async fn run(app: Arc<App>, socket: WebSocket) {
    let _joined = Joined::new(&app.live);
    app.sessions.wake.notify_one();
    let (mut sink, mut incoming) = socket.split();
    let (news, mut queue) = mpsc::channel::<Value>(QUEUE);
    let (mut sessions, mut events) = (app.live.sessions.subscribe(), app.live.events.subscribe());
    let mut told = app.live.news.subscribe();
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING, PING);
    let mut _following: Option<Following> = None;
    let first = sessions_push(&sessions.borrow_and_update());
    if !write(&mut sink, Message::text(first.to_string())).await {
        return;
    }
    let first = events.borrow_and_update().to_string();
    if !write(&mut sink, Message::text(first)).await {
        return;
    }
    loop {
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
            Ok(push) = told.recv() => Some(Message::text(push.to_string())),
            Some(push) = queue.recv() => Some(Message::text(push.to_string())),
            Ok(()) = sessions.changed() => Some(Message::text(sessions_push(&sessions.borrow_and_update()).to_string())),
            Ok(()) = events.changed() => Some(Message::text(events.borrow_and_update().to_string())),
            _ = ping.tick() => Some(Message::Ping(Default::default())),
        };
        if let Some(message) = message {
            if !write(&mut sink, message).await {
                return;
            }
        }
    }
}
