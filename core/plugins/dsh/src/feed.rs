//! What the fork's `events.mux` stream tells of a session that its history does not: the messages
//! waiting in its inbox, which are no event until the session takes them up, and that something
//! happened, which wakes a reader that follows the session.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::sessions::now_ms;

/// How many session ids a slow reader may miss before it counts as woken by all of them.
const BACKLOG: usize = 256;

/// A message in an inbox, dated from the first frame that held it.
struct Held {
    id: String,
    text: String,
    at: i64,
}

pub struct Feed {
    /// The pending messages by fork session id.
    queues: Mutex<HashMap<String, Vec<Held>>>,
    /// The background jobs by fork session id, from the last `session/jobs` snapshot.
    jobs: Mutex<HashMap<String, Vec<Value>>>,
    news: broadcast::Sender<String>,
    /// Serialises the sends, so two that join one waiting message both stay in it.
    pub sending: tokio::sync::Mutex<()>,
}

impl Default for Feed {
    fn default() -> Self {
        Self { queues: Mutex::default(), jobs: Mutex::default(), news: broadcast::channel(BACKLOG).0, sending: tokio::sync::Mutex::default() }
    }
}

fn text_of(message: &Value) -> String {
    let blocks = message.get("content").and_then(Value::as_array).into_iter().flatten();
    blocks.filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")
}

impl Feed {
    /// Take one `events.mux` frame: keep a session's queue snapshot, and tell readers which
    /// session the frame was about.
    pub fn apply(&self, frame: &Value) {
        let Some(session) = frame.pointer("/payload/sessionId").and_then(Value::as_str) else { return };
        if frame.get("method").and_then(Value::as_str) == Some("session/queue") {
            let items = frame.pointer("/payload/items").and_then(Value::as_array).into_iter().flatten();
            let mut queues = self.queues.lock().unwrap();
            let before = queues.remove(session).unwrap_or_default();
            // The frame names no time, so a message dates from the first frame that held it.
            let held: Vec<Held> = items
                .filter(|i| i["placement"] != "context" && i.pointer("/message/source/kind").is_none_or(|k| k == "user"))
                .map(|i| {
                    let id = i["id"].as_str().unwrap_or_default().to_string();
                    let at = before.iter().find(|h| h.id == id).map_or_else(now_ms, |h| h.at);
                    Held { id, text: text_of(&i["message"]), at }
                })
                .collect();
            if !held.is_empty() {
                queues.insert(session.to_string(), held);
            }
        }
        if frame.get("method").and_then(Value::as_str) == Some("session/jobs") {
            let jobs = frame.pointer("/payload/jobs").and_then(Value::as_array).cloned().unwrap_or_default();
            self.jobs.lock().unwrap().insert(session.to_string(), jobs);
        }
        let _ = self.news.send(session.to_string());
    }

    /// The stream opened again: it replays the queues that are not empty.
    pub fn reset(&self) {
        self.queues.lock().unwrap().clear();
        self.jobs.lock().unwrap().clear();
    }

    /// The fork's `JobView`s of `session`: every job its registry holds, running or settled.
    pub fn jobs(&self, session: &str) -> Vec<Value> {
        self.jobs.lock().unwrap().get(session).cloned().unwrap_or_default()
    }

    /// The messages `session` has not taken up yet, oldest first.
    pub fn queued(&self, session: &str) -> Vec<Value> {
        let queues = self.queues.lock().unwrap();
        queues.get(session).into_iter().flatten().map(|h| json!({"text": h.text, "at": h.at})).collect()
    }

    /// The message `session` takes up last: its id and text.
    pub fn last(&self, session: &str) -> Option<(String, String)> {
        self.queues.lock().unwrap().get(session)?.last().map(|h| (h.id.clone(), h.text.clone()))
    }

    /// Every message `session` has not taken up yet: its id and text, oldest first.
    pub fn held(&self, session: &str) -> Vec<(String, String)> {
        self.queues.lock().unwrap().get(session).into_iter().flatten().map(|h| (h.id.clone(), h.text.clone())).collect()
    }

    /// A waiting message left the queue unsent. The next send must not join it before the fork's frame comes.
    pub fn removed(&self, session: &str, id: &str) {
        if let Some(held) = self.queues.lock().unwrap().get_mut(session) {
            held.retain(|h| h.id != id);
        }
        let _ = self.news.send(session.to_string());
    }

    /// A waiting message now says `text`. The next send must not read the old one before the fork's frame comes.
    pub fn edited(&self, session: &str, id: &str, text: &str) {
        let mut queues = self.queues.lock().unwrap();
        for held in queues.get_mut(session).into_iter().flatten().filter(|h| h.id == id) {
            held.text = text.to_string();
        }
    }

    /// The fork session ids that frames name, from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.news.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(session: &str, items: Value) -> Value {
        json!({"type": "server-request", "method": "session/queue", "payload": {"type": "session/queue", "sessionId": session, "items": items}})
    }

    fn item(id: &str, placement: &str, text: &str) -> Value {
        json!({"id": id, "placement": placement, "message": {"role": "user", "content": [{"type": "text", "text": text}]}})
    }

    #[tokio::test]
    async fn a_queue_snapshot_replaces_the_last_keeps_first_seen_times_and_skips_context() {
        let feed = Feed::default();
        let mut news = feed.subscribe();
        feed.apply(&queue("s1", json!([item("m1", "queued", "one"), item("c1", "context", "hidden")])));
        let first = feed.queued("s1");
        assert_eq!(first.iter().map(|q| q["text"].as_str().unwrap()).collect::<Vec<_>>(), ["one"]);
        // The fork queues the end of a subagent for an idle parent, and nobody sent it.
        let mut settled = item("n1", "queued", "Background subagent finished");
        settled["message"]["source"] = json!({"kind": "subagent-settled", "form": "notice"});
        feed.apply(&queue("s3", json!([settled])));
        assert!(feed.queued("s3").is_empty());
        assert_eq!(news.recv().await.unwrap(), "s1");
        std::thread::sleep(std::time::Duration::from_millis(5));
        feed.apply(&queue("s1", json!([item("m1", "queued", "one"), item("m2", "steering", "two")])));
        let second = feed.queued("s1");
        assert_eq!((second[0]["at"].clone(), second.len()), (first[0]["at"].clone(), 2), "m1 keeps the time it was first held");
        feed.apply(&queue("s1", json!([])));
        assert!(feed.queued("s1").is_empty());
        feed.apply(&queue("s2", json!([item("m3", "queued", "x")])));
        feed.reset();
        assert!(feed.queued("s2").is_empty());
    }
}
