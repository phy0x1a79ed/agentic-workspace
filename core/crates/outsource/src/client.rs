//! A caller's end of a link to the market: asks matched to replies, events on a channel.

use outsource_proto::{Envelope, Msg, PromiseRef, PromiseStatus, WatchArgs};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// Who waits on what comes in: replies by the ask's id, final phases by promise, and the taker of
/// every other send.
#[derive(Default)]
struct Waiters {
    replies: HashMap<String, oneshot::Sender<Msg>>,
    finals: HashMap<String, oneshot::Sender<PromiseStatus>>,
    events: Option<mpsc::UnboundedSender<Msg>>,
}

pub struct Client {
    name: String,
    tx: mpsc::UnboundedSender<Envelope>,
    waiters: Arc<Mutex<Waiters>>,
}

impl Client {
    pub fn new(name: &str, tx: mpsc::UnboundedSender<Envelope>, mut rx: mpsc::UnboundedReceiver<Envelope>) -> Self {
        let waiters: Arc<Mutex<Waiters>> = Arc::default();
        let shared = waiters.clone();
        tokio::spawn(async move {
            while let Some(env) = rx.recv().await {
                let Ok(msg) = env.msg() else { continue };
                let mut w = shared.lock().unwrap();
                if let Some(waiter) = env.reply_to.as_ref().and_then(|id| w.replies.remove(id)) {
                    let _ = waiter.send(msg);
                    continue;
                }
                if let Msg::Event(s) = &msg {
                    if let Some(waiter) = s.phase.is_final().then(|| w.finals.remove(&s.promise)).flatten() {
                        let _ = waiter.send(s.clone());
                    }
                }
                if let Some(events) = &w.events {
                    let _ = events.send(msg);
                }
            }
            *shared.lock().unwrap() = Waiters::default();
        });
        Client { name: name.into(), tx, waiters }
    }

    pub async fn ask(&self, msg: Msg) -> Result<Msg, String> {
        let env = Envelope::new(&self.name, "market", &msg);
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().unwrap().replies.insert(env.id.clone(), tx);
        self.tx.send(env).map_err(|_| "market link closed".to_string())?;
        rx.await.map_err(|_| "market link closed".to_string())
    }

    /// The sends that are not replies (`event`s after a `watch`), from this call on. Taken once.
    pub fn events(&self) -> Option<mpsc::UnboundedReceiver<Msg>> {
        let mut w = self.waiters.lock().unwrap();
        if w.events.is_some() {
            return None;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        w.events = Some(tx);
        Some(rx)
    }

    async fn status(&self, promise: &str) -> Result<PromiseStatus, String> {
        match self.ask(Msg::Status(PromiseRef { promise: promise.into() })).await? {
            Msg::Return(v) => serde_json::from_value(v).map_err(|e| e.to_string()),
            other => Err(format!("status of {promise}: {other:?}")),
        }
    }

    /// Waits up to `limit` for `promise` to end; `None` when it has not.
    pub async fn ended(&self, promise: &str, limit: Duration) -> Result<Option<PromiseStatus>, String> {
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().unwrap().finals.insert(promise.into(), tx);
        let wait = async {
            self.ask(Msg::Watch(WatchArgs { promises: vec![promise.into()] })).await?;
            // It may have ended before the watch began.
            let now = self.status(promise).await?;
            if now.phase.is_final() {
                return Ok(now);
            }
            rx.await.map_err(|_| "market link closed".to_string())
        };
        let ended = tokio::time::timeout(limit, wait).await;
        self.waiters.lock().unwrap().finals.remove(promise);
        ended.ok().transpose()
    }
}
