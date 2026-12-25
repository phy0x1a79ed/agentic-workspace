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

use crate::fleet;
use crate::http::{json_body, ApiError, App};
use crate::notes::{self, Note};
use crate::util::{lock, text};

const TOOL: &str = "channel";
/// How long the list may take before the last good one stands in. Each seat host has 20 s of its own.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the page's list stands before `GET /api/seats` reads it again.
const SHOWN: Duration = Duration::from_secs(3);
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

/// Take the notes out of the lines that a seat's row shows.
fn clean(row: &mut Value) {
    if let Some(said) = row["last_line"]["text"].as_str().map(notes::read) {
        row["last_line"]["text"] = json!(said.text);
    }
    for line in row.get_mut("waiting").and_then(Value::as_array_mut).into_iter().flatten() {
        let said = notes::read(line.as_str().unwrap_or_default());
        *line = json!({"text": said.text, "dictated": said.dictated});
    }
}

impl Seats {
    /// The seats, read again when the last read is older than `max_age`. A failed read keeps the last good rows.
    async fn current(&self, app: &App, max_age: Duration) -> Kept {
        let last = lock(&self.0).clone();
        if last.at.is_some_and(|at| at.elapsed() < max_age) {
            return last;
        }
        let asked = match channel_node(app) {
            Ok(node) => fleet::ask(app.fleet.as_ref(), TOOL, "list", json!({"kind": "seat"}), &node, LIST_TIMEOUT).await,
            Err(_) => Err(NO_CHANNEL.to_string()),
        };
        let mut kept = lock(&self.0);
        kept.at = Some(Instant::now());
        match asked {
            Ok(mut answer) => {
                let mut rows = answer["channels"].as_array_mut().map(std::mem::take).unwrap_or_default();
                rows.iter_mut().for_each(clean);
                (kept.rows, kept.error) = (rows, None);
            }
            Err(e) => kept.error = Some(e),
        }
        kept.clone()
    }

    /// The same for a session that asks for itself, which may have taken its seat since the last read.
    pub async fn of_now(&self, app: &App, node: &str, id: &str) -> Option<String> {
        if let Some(seat) = self.of(app, node, id).await {
            return Some(seat);
        }
        self.stale();
        self.of(app, node, id).await
    }

    fn stale(&self) {
        lock(&self.0).at = None;
    }

    /// The seat whose agent is, or last was, session `id` of `node`.
    pub async fn of(&self, app: &App, node: &str, id: &str) -> Option<String> {
        let name = app.sessions.get(node, id).map(|s| s.name);
        let rows = self.current(app, FRESH).await.rows;
        let is = |r: &&Value, key: &str, want: Option<&str>| want.is_some() && text(r, key).as_deref() == want;
        rows.iter().find(|r| is(r, "node", Some(node)) && (is(r, "session_id", Some(id)) || is(r, "last_session", Some(id)) || is(r, "session_name", name.as_deref()))).and_then(|r| text(r, "name"))
    }

    /// Run channel's `verb` on the seat with `args`, then read the list again on the next ask.
    pub async fn act(&self, app: &App, verb: &str, seat: &str, mut args: Value, otherwise: &str) -> Result<Value, ApiError> {
        args["kind"] = json!("seat");
        args["name"] = json!(seat);
        let done = app.run(TOOL, verb, args, &channel_node(app)?, ACT_TIMEOUT, otherwise).await?;
        self.stale();
        Ok(done)
    }

    /// Hand the seat Tony's words, which its agent gets as his own turn. The seat engine wakes or starts the agent for it.
    pub async fn post(&self, app: &App, seat: &str, message: &str) -> Result<Value, ApiError> {
        self.act(app, "post", seat, json!({"text": message}), "the seat did not take the message").await
    }
}

pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    let kept = app.seats.current(&app, SHOWN).await;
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
    Ok(Json(app.seats.act(&app, "patch", &seat, json!({"action": "settings", "title": title.trim()}), "the seat kept its name").await?))
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::fleet::CallError;
    use crate::http::tests::{ask, json_headers, site, HOST};

    #[tokio::test(start_paused = true)]
    async fn the_list_keeps_its_last_good_answer_when_channel_fails_refuses_or_stalls() {
        let site = site();
        let row = json!({"name": "secretary/main", "node": "mizar", "state": "asleep"});
        site.fake.say("mizar", "list", json!({"ok": true, "channels": [row]}));
        let (status, _, first) = ask(&site, Method::GET, "/api/seats", &site.signed_in, HOST, "").await;
        assert_eq!((status, &first["seats"], &first["secretary"], &first["error"]), (StatusCode::OK, &json!([row]), &json!("secretary/main"), &Value::Null));
        site.fake.script("mizar", "list", vec![Err(CallError::Failed("down".into())), Ok(json!({"ok": false, "error": "not now"}))]);
        let (_, _, shown) = ask(&site, Method::GET, "/api/seats", &site.signed_in, HOST, "").await;
        assert_eq!(&shown["error"], &Value::Null, "the page's list stands for a few seconds");
        tokio::time::advance(SHOWN).await;
        let (_, _, failed) = ask(&site, Method::GET, "/api/seats", &site.signed_in, HOST, "").await;
        assert_eq!((&failed["seats"], failed["error"].as_str()), (&json!([row]), Some("down")));
        tokio::time::advance(SHOWN).await;
        let (_, _, refused) = ask(&site, Method::GET, "/api/seats", &site.signed_in, HOST, "").await;
        assert_eq!((&refused["seats"], refused["error"].as_str()), (&json!([row]), Some("not now")), "a refusal is no empty list");
        site.fake.stall("mizar", Duration::from_secs(600));
        tokio::time::advance(SHOWN).await;
        let started = Instant::now();
        let (_, _, slow) = ask(&site, Method::GET, "/api/seats", &site.signed_in, HOST, "").await;
        assert_eq!((started.elapsed(), &slow["seats"], slow["error"].as_str()), (LIST_TIMEOUT, &json!([row]), Some("no answer in time")));
        assert_eq!(ask(&site, Method::GET, "/api/seats", &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn a_seats_lines_show_without_their_notes() {
        let spoken = notes::write("call Sam", &[Note::Dictated]);
        let mut row = json!({"last_line": {"who": "Tony", "text": spoken}, "waiting": ["typed", spoken]});
        clean(&mut row);
        assert_eq!(row, json!({"last_line": {"who": "Tony", "text": "call Sam"}, "waiting": [{"text": "typed", "dictated": false}, {"text": "call Sam", "dictated": true}]}));
        let mut bare = json!({"name": "a", "last_line": null});
        clean(&mut bare);
        assert_eq!(bare, json!({"name": "a", "last_line": null}));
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
