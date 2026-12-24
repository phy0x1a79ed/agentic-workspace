//! Channel's seats: Houston lists them, hands them Tony's lines, renames them and puts them to sleep.
//! Channel's seat engine alone starts and wakes a seat's agent, so a seat is never resumed from here.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::time::Instant;

use crate::http::{json_body, ApiError, App};
use crate::notes::{self, Note};
use crate::util::{lock, text};

const TOOL: &str = "channel";
/// How long the list may take before the last good one stands in. Each seat host has 20 s of its own.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);
const ACT_TIMEOUT: Duration = Duration::from_secs(60);
/// A send or a retire reads the list again past this, before it decides a session is no seat's.
const FRESH: Duration = Duration::from_secs(30);

/// The last good list, when it was asked for, and why the last ask failed.
#[derive(Default)]
pub struct Seats(Mutex<Kept>);

#[derive(Default, Clone)]
struct Kept {
    rows: Vec<Value>,
    at: Option<Instant>,
    error: Option<String>,
}

const NO_CHANNEL: &str = "no machine runs channel now";

/// The node whose channel answers: this one when it runs channel, which then asks the other seat hosts.
fn channel_node(app: &App) -> Result<String, ApiError> {
    let nodes = app.fleet.serving(TOOL);
    nodes.iter().find(|n| **n == app.node).or(nodes.first()).cloned().ok_or_else(|| ApiError::new(502, "node", NO_CHANNEL))
}

impl Seats {
    /// The seats, read again when the last read is older than `max_age`. A failed read keeps the last good rows.
    async fn current(&self, app: &App, max_age: Duration) -> Kept {
        let last = lock(&self.0).clone();
        if last.at.is_some_and(|at| at.elapsed() < max_age) {
            return last;
        }
        let asked = match channel_node(app) {
            Ok(node) => tokio::time::timeout(LIST_TIMEOUT, app.fleet.call(TOOL, "list", json!({"kind": "seat"}), &node, LIST_TIMEOUT)).await.map_err(|_| "no answer in time".to_string()).and_then(|r| r.map_err(|e| e.to_string())),
            Err(_) => Err(NO_CHANNEL.to_string()),
        };
        let mut kept = lock(&self.0);
        kept.at = Some(Instant::now());
        match asked {
            Ok(answer) => (kept.rows, kept.error) = (answer["channels"].as_array().cloned().unwrap_or_default(), None),
            Err(e) => kept.error = Some(e),
        }
        kept.clone()
    }

    fn stale(&self) {
        lock(&self.0).at = None;
    }

    /// The seat whose agent is, or last was, session `id` of `node`.
    pub async fn of(&self, app: &App, node: &str, id: &str) -> Option<String> {
        let name = app.sessions.snapshot().sessions.into_iter().find(|s| s.node == node && s.id == id).map(|s| s.name);
        let rows = self.current(app, FRESH).await.rows;
        let is = |r: &&Value, key: &str, want: Option<&str>| want.is_some() && text(r, key).as_deref() == want;
        rows.iter().find(|r| is(r, "node", Some(node)) && (is(r, "session_id", Some(id)) || is(r, "last_session", Some(id)) || is(r, "session_name", name.as_deref()))).and_then(|r| text(r, "name"))
    }

    /// Hand the seat a line, as a room line for its agent. The seat engine wakes or starts the agent for it.
    pub async fn post(&self, app: &App, seat: &str, message: &str) -> Result<Value, ApiError> {
        let done = app.run(TOOL, "post", json!({"kind": "seat", "name": seat, "text": message}), &channel_node(app)?, ACT_TIMEOUT, "the seat did not take the message").await?;
        self.stale();
        Ok(done)
    }

    /// Stop the seat's agent, keeping its conversation for the next line.
    pub async fn sleep(&self, app: &App, seat: &str) -> Result<Value, ApiError> {
        let done = app.run(TOOL, "close", json!({"kind": "seat", "name": seat, "action": "sleep"}), &channel_node(app)?, ACT_TIMEOUT, "the seat did not sleep").await?;
        self.stale();
        Ok(done)
    }
}

pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    let kept = app.seats.current(&app, Duration::ZERO).await;
    Ok(Json(json!({"seats": kept.rows, "secretary": app.settings.secretary_seat, "error": kept.error})))
}

#[derive(Deserialize)]
pub struct Line {
    seat: String,
    text: String,
    #[serde(default)]
    dictated: bool,
}

/// A line for a seat that has no conversation to send it through yet.
pub async fn send(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Result<Json<Value>, ApiError> {
    app.own_page(&headers)?;
    let Line { seat, text, dictated } = json_body(&headers, &body)?;
    if text.trim().is_empty() {
        return Err(ApiError::new(400, "empty", "there is nothing to send"));
    }
    app.seats.post(&app, &seat, &notes::write(&text, if dictated { &[Note::Dictated] } else { &[] })).await?;
    Ok(Json(json!({"submitted": true, "confirmed": true})))
}

#[derive(Deserialize)]
pub struct Name {
    seat: String,
    title: String,
}

pub async fn rename(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Result<Json<Value>, ApiError> {
    app.own_page(&headers)?;
    let Name { seat, title } = json_body(&headers, &body)?;
    let args = json!({"kind": "seat", "name": seat, "action": "settings", "title": title.trim()});
    let done = app.run(TOOL, "patch", args, &channel_node(&app)?, ACT_TIMEOUT, "the seat kept its name").await?;
    app.seats.stale();
    Ok(Json(done))
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::fleet::CallError;
    use crate::http::tests::{ask, json_headers, site, HOST};

    #[tokio::test(start_paused = true)]
    async fn the_list_keeps_its_last_good_answer_when_channel_fails_or_stalls() {
        let site = site();
        let row = json!({"name": "secretary/main", "node": "mizar", "state": "asleep"});
        site.fake.script("mizar", "list", vec![Ok(json!({"ok": true, "channels": [row]})), Err(CallError::Failed("down".into()))]);
        let (status, _, first) = ask(&site, Method::GET, "/api/seats", &site.signed_in, HOST, "").await;
        assert_eq!((status, &first["seats"], &first["secretary"], &first["error"]), (StatusCode::OK, &json!([row]), &json!("secretary/main"), &Value::Null));
        let (_, _, failed) = ask(&site, Method::GET, "/api/seats", &site.signed_in, HOST, "").await;
        assert_eq!((&failed["seats"], failed["error"].as_str()), (&json!([row]), Some("down")));
        site.fake.stall("mizar", Duration::from_secs(600));
        let started = Instant::now();
        let (_, _, slow) = ask(&site, Method::GET, "/api/seats", &site.signed_in, HOST, "").await;
        assert_eq!((started.elapsed(), &slow["seats"], slow["error"].as_str()), (LIST_TIMEOUT, &json!([row]), Some("no answer in time")));
        assert_eq!(ask(&site, Method::GET, "/api/seats", &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_seat_is_renamed_and_written_to_by_its_name() {
        let site = site();
        let headers = json_headers(&site.signed_in);
        site.fake.say("mizar", "patch", json!({"ok": true, "seat": {}}));
        site.fake.say("mizar", "post", json!({"ok": true, "sent": 4}));
        assert_eq!(ask(&site, Method::POST, "/api/seats/rename", &headers, HOST, r#"{"seat": "secretary/main", "title": " Desk "}"#).await.0, StatusCode::OK);
        assert_eq!(ask(&site, Method::POST, "/api/seats/send", &headers, HOST, r#"{"seat": "secretary/main", "text": "hi"}"#).await.0, StatusCode::OK);
        let calls: Vec<(String, Value)> = site.fake.calls.lock().unwrap().iter().map(|c| (c.2.clone(), c.3.clone())).collect();
        assert_eq!(calls, [
            ("patch".into(), json!({"kind": "seat", "name": "secretary/main", "action": "settings", "title": "Desk"})),
            ("post".into(), json!({"kind": "seat", "name": "secretary/main", "text": "hi"})),
        ]);
    }
}
