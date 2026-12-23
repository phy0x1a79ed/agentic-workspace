//! One session's conversation: `read`, `send` and `interrupt` on its harness, and the loop that follows it for a browser.

use std::sync::Arc;
use std::time::Duration;

use awm_plugin_sdk::Backoff;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::fleet::{CallError, Fleet};
use crate::http::ApiError;
use crate::notes;
use crate::sessions::platform_of;

const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `read` holds the call open for news.
const WAIT_S: u64 = 25;
/// The shorter hold right after news: a state that changed between two calls shows once this ends.
const WAIT_AFTER_NEWS_S: u64 = 2;
const QUIET_MIN: Duration = Duration::from_secs(1);
const START_TIMEOUT: Duration = Duration::from_secs(120);
const PAGE_MAX: u64 = 200;
const PAGE_DEFAULT: u64 = 60;

/// A session on a node, with the harness tool that serves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub node: String,
    pub id: String,
    tool: &'static str,
}

impl Target {
    /// `node` must be one of the `known` nodes and `id` an R9 session id of Claude Code, Codex or DeepSeek.
    pub fn new(known: &[String], node: &str, id: &str) -> Result<Target, ApiError> {
        if !known.iter().any(|n| n == node) {
            return Err(ApiError::new(404, "no_node", "no such node"));
        }
        let tool = match platform_of(id) {
            Some("cc") => "harness-cc",
            Some("cx") => "harness-cx",
            Some("ds") => "harness-ds",
            _ => return Err(ApiError::new(400, "bad_id", "not a session id")),
        };
        Ok(Target { node: node.into(), id: id.into(), tool })
    }
}

/// Why a harness verb gave no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Unsupported,
    Stale,
    /// The text is not the one the person read.
    Changed,
    /// No plan waits for an answer.
    NotProposed,
    Gone,
    Refused(String),
    Mesh(String),
}

impl From<Failure> for ApiError {
    fn from(f: Failure) -> ApiError {
        match f {
            Failure::Unsupported => ApiError::new(501, "unsupported", "this harness cannot do that"),
            Failure::Stale => ApiError::new(409, "stale_cursor", "read again from the end"),
            Failure::Changed => ApiError::new(409, "changed", "the text changed: read it again"),
            Failure::NotProposed => ApiError::new(409, "closed", "no plan waits for an answer"),
            Failure::Gone => ApiError::new(404, "gone", "the session is gone"),
            Failure::Refused(why) => ApiError::new(422, "refused", &why),
            Failure::Mesh(why) => ApiError::new(502, "node", &why),
        }
    }
}

/// A harness verb's result. The verb's own refusal is read from its `code` and `reason`.
pub async fn harness(fleet: &dyn Fleet, t: &Target, verb: &str, mut args: Value, timeout: Duration) -> Result<Value, Failure> {
    args["session_id"] = json!(t.id);
    let answer = fleet.call(t.tool, verb, args, &t.node, timeout).await.map_err(|e| match e {
        CallError::Unsupported => Failure::Unsupported,
        CallError::Failed(why) => Failure::Mesh(why),
    })?;
    if answer.get("ok") != Some(&Value::Bool(false)) {
        return Ok(answer);
    }
    let code = answer.get("code").and_then(Value::as_str).unwrap_or_default();
    Err(match code {
        "stale_cursor" => Failure::Stale,
        "changed" => Failure::Changed,
        "not_proposed" => Failure::NotProposed,
        "gone" => Failure::Gone,
        _ if answer.get("unsupported") == Some(&Value::Bool(true)) => Failure::Unsupported,
        _ if answer.get("unknown_ref").is_some() => Failure::Gone,
        _ => Failure::Refused(["reason", "error"].iter().find_map(|k| answer.get(*k).and_then(Value::as_str)).unwrap_or("refused").to_string()),
    })
}

/// What a browser asks of `read`.
#[derive(Debug, Default, Clone)]
pub struct ReadQuery {
    pub before: Option<String>,
    pub after: Option<String>,
    pub limit: Option<u64>,
    pub wait_s: u64,
    /// A subagent's work id: read its conversation and not the session's.
    pub agent: Option<String>,
}

/// A page of the conversation, without Houston's notes to the agent.
pub async fn read(fleet: &dyn Fleet, t: &Target, q: &ReadQuery) -> Result<Value, Failure> {
    let mut args = json!({"limit": q.limit.unwrap_or(PAGE_DEFAULT).clamp(1, PAGE_MAX)});
    for (key, cursor) in [("before", &q.before), ("after", &q.after), ("agent", &q.agent)] {
        if let Some(cursor) = cursor {
            args[key] = json!(cursor);
        }
    }
    if q.wait_s > 0 {
        args["wait_s"] = json!(q.wait_s.min(WAIT_S));
    }
    let timeout = CALL_TIMEOUT + Duration::from_secs(q.wait_s.min(WAIT_S));
    let mut page = harness(fleet, t, "read", args, timeout).await?;
    notes::clean_page(&mut page);
    Ok(page)
}

/// Type `text` into the session as it is: the person's words carry no sender prefix.
pub async fn send(fleet: &dyn Fleet, t: &Target, text: &str) -> Result<Value, Failure> {
    let done = harness(fleet, t, "send", json!({"text": text}), CALL_TIMEOUT).await?;
    let confirmed = matches!(done.get("confirmed").and_then(Value::as_str), Some("record" | "enqueued"));
    Ok(json!({"submitted": done.get("submitted").and_then(Value::as_bool).unwrap_or(true), "confirmed": confirmed}))
}

/// Answer a stopped session by bringing it back with `text` as its first message.
pub async fn resume(fleet: &dyn Fleet, t: &Target, text: &str) -> Result<(), Failure> {
    harness(fleet, t, "resume", json!({"prompt": text}), START_TIMEOUT).await.map(|_| ())
}

pub async fn interrupt(fleet: &dyn Fleet, t: &Target) -> Result<Value, Failure> {
    let done = harness(fleet, t, "interrupt", json!({}), CALL_TIMEOUT).await?;
    Ok(json!({"interrupted": done.get("interrupted").and_then(Value::as_bool).unwrap_or(true)}))
}

/// What a `read` answer says besides its items: what the browser sees changing.
fn status(page: &Value) -> Value {
    let field = |key: &str, empty: Value| page.get(key).cloned().unwrap_or(empty);
    json!({"end": field("end", Value::Null), "state": field("state", json!("unknown")), "queued": field("queued", json!([])), "live": field("live", json!([])),
           "model": field("model", Value::Null), "effort": field("effort", Value::Null), "context": field("context", Value::Null), "task": field("task", Value::Null),
           "agents": field("agents", Value::Null)})
}

/// Follow the session from `after` and push each change to `tx` until the browser looks elsewhere (the task is aborted).
/// A stale cursor or a harness with no `read` ends it with a push the page acts on.
pub async fn follow(fleet: Arc<dyn Fleet>, t: Target, mut after: String, tx: mpsc::Sender<Value>) {
    let mut backoff = Backoff::doubling(1.0, 30.0);
    let mut last: Option<Value> = None;
    let mut wait_s = WAIT_AFTER_NEWS_S;
    loop {
        let asked = tokio::time::Instant::now();
        let q = ReadQuery { after: Some(after.clone()), limit: Some(PAGE_MAX), wait_s, ..ReadQuery::default() };
        let mut page = match read(fleet.as_ref(), &t, &q).await {
            Ok(page) => {
                backoff.reset();
                page
            }
            Err(Failure::Stale) => {
                let _ = tx.send(json!({"t": "stale", "node": t.node, "id": t.id})).await;
                return;
            }
            Err(Failure::Unsupported) => {
                let _ = tx.send(json!({"t": "error", "node": t.node, "id": t.id, "error": "unsupported"})).await;
                return;
            }
            Err(_) => {
                tokio::time::sleep(backoff.wait()).await;
                continue;
            }
        };
        let rest = status(&page);
        if let Some(end) = rest["end"].as_str() {
            after = end.to_string();
        }
        let items = page.get_mut("items").map(Value::take).unwrap_or_else(|| json!([]));
        let news = items.as_array().is_some_and(|i| !i.is_empty()) || last.as_ref() != Some(&rest);
        let push = news.then(|| {
            let mut push = rest.clone();
            (push["t"], push["node"], push["id"], push["items"]) = (json!("conv"), json!(t.node), json!(t.id), items);
            push
        });
        last = Some(rest);
        wait_s = if news { WAIT_AFTER_NEWS_S } else { WAIT_S };
        if let Some(push) = push {
            if tx.send(push).await.is_err() {
                return;
            }
        } else if asked.elapsed() < QUIET_MIN {
            // A harness that ignores `wait_s` answers at once, and this loop must not spin on it.
            tokio::time::sleep(QUIET_MIN - asked.elapsed()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::tests::Fake;

    const CC: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";

    fn target() -> Target {
        Target::new(&["mizar".into()], "mizar", CC).unwrap()
    }

    #[test]
    fn a_target_needs_a_known_node_and_a_session_id() {
        let known = ["mizar".to_string()];
        assert_eq!(Target::new(&known, "elsewhere", CC).unwrap_err().status, 404);
        assert_eq!(Target::new(&known, "mizar", "../etc").unwrap_err().status, 400);
        assert_eq!(Target::new(&known, "mizar", CC).unwrap().tool, "harness-cc");
    }

    #[tokio::test]
    async fn a_message_reaches_the_harness_unchanged() {
        let fake = Fake::new(&[("mizar", true)]);
        fake.say("mizar", "send", json!({"ok": true, "submitted": true, "confirmed": "record"}));
        let done = send(fake.as_ref(), &target(), "  /clear please\n").await.unwrap();
        assert_eq!(done, json!({"submitted": true, "confirmed": true}));
        assert_eq!(fake.calls.lock().unwrap()[0].3, json!({"text": "  /clear please\n", "session_id": CC}));
    }

    #[tokio::test(start_paused = true)]
    async fn following_pushes_news_then_ends_on_a_stale_cursor() {
        let fake = Fake::new(&[("mizar", true)]);
        fake.script("mizar", "read", vec![
            Err(CallError::Failed("down".into())),
            Ok(json!({"ok": true, "items": [{"id": "i1", "at": 1, "kind": "user", "from": "person", "text": notes::write("x", &[notes::Note::Dictated])}], "end": "c2", "state": "busy", "agents": 2})),
            Ok(json!({"ok": true, "items": [], "end": "c2", "state": "busy", "agents": 2})),
            Ok(json!({"ok": false, "code": "stale_cursor"})),
        ]);
        let (tx, mut rx) = mpsc::channel(8);
        follow(fake.clone(), target(), "c1".into(), tx).await;
        let first = rx.recv().await.unwrap();
        assert_eq!((first["t"].as_str(), first["end"].as_str(), first["items"].as_array().map(Vec::len)), (Some("conv"), Some("c2"), Some(1)));
        assert_eq!((&first["items"][0]["text"], &first["items"][0]["dictated"], &first["agents"]), (&json!("x"), &json!(true), &json!(2)));
        assert_eq!(rx.recv().await.unwrap()["t"], "stale", "an answer with no news is not pushed");
        assert_eq!(fake.calls.lock().unwrap()[2].3["after"], "c2");

        fake.script("mizar", "read", vec![Err(CallError::Unsupported)]);
        let (tx, mut rx) = mpsc::channel(8);
        follow(fake, target(), "c1".into(), tx).await;
        assert_eq!(rx.recv().await.unwrap(), json!({"t": "error", "node": "mizar", "id": CC, "error": "unsupported"}));
    }
}
