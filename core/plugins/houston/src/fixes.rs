//! Tony's comments on Houston itself: each goes to the agent of the support seat, which says here where its fix stands
//! (docs/harness-chat/API.md § Comments on Houston). A comment is kept before it is sent, so none is lost while the seat is away.

use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};

use awm_plugin_sdk::{Call, Service, VerbError};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::basic::{caller, p, refusal, text};
use crate::comments::{plain, QUOTE_MAX, SPOT_MAX};
use crate::http::{json_body, ApiError, App};
use crate::notes::{self, Note};
use crate::util::{cut, kept, lock, new_id, now_ms, save};

const TOOL: &str = "houston";
/// How many comments that Tony closed stay in the list.
const KEEP_DONE: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Stage {
    Sent,
    Fixing,
    Live,
    /// The agent needs Tony's answer.
    Waiting,
    /// Tony closed it.
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Fix {
    id: String,
    at: i64,
    changed_at: i64,
    text: String,
    quote: String,
    stage: Stage,
    /// What the agent last said of it.
    note: String,
    /// The messages that the seat has not taken yet.
    outbox: Vec<String>,
}

impl Fix {
    fn shown(&self) -> Value {
        json!({"id": self.id, "at": self.at, "changed_at": self.changed_at, "text": self.text, "quote": self.quote, "stage": self.stage, "note": self.note, "delivered": self.outbox.is_empty()})
    }
}

pub struct Fixes {
    file: PathBuf,
    all: Mutex<Vec<Fix>>,
    /// Held while they go out, so that none goes twice.
    sending: tokio::sync::Mutex<()>,
}

impl Fixes {
    pub fn open(state: &FsPath) -> Fixes {
        let file = state.join("fixes.json");
        Fixes { all: Mutex::new(kept(&file)), file, sending: Default::default() }
    }

    /// Whether a message waits to go out.
    pub fn any(&self) -> bool {
        lock(&self.all).iter().any(|f| !f.outbox.is_empty())
    }

    fn shown(&self, which: impl Fn(&Fix) -> bool) -> Vec<Value> {
        lock(&self.all).iter().rev().filter(|f| which(f)).map(Fix::shown).collect()
    }

    /// Change the list and keep it. A list that cannot be kept stays as it was.
    fn change<T>(&self, change: impl FnOnce(&mut Vec<Fix>) -> Result<T, ApiError>) -> Result<T, ApiError> {
        let mut all = lock(&self.all);
        let mut next = all.clone();
        let done = change(&mut next)?;
        let mut over = next.iter().filter(|f| f.stage == Stage::Done).count().saturating_sub(KEEP_DONE);
        next.retain(|f| f.stage != Stage::Done || over == 0 || { over -= 1; false });
        save(&self.file, &next).map_err(|_| ApiError::new(500, "store", "Houston could not keep the comment"))?;
        *all = next;
        Ok(done)
    }

    fn edit<T>(&self, id: &str, edit: impl FnOnce(&mut Fix) -> Result<T, ApiError>) -> Result<T, ApiError> {
        self.change(|all| {
            let fix = all.iter_mut().find(|f| f.id == id).ok_or_else(|| ApiError::new(404, "no_comment", "no such comment"))?;
            fix.changed_at = now_ms();
            edit(fix)
        })
    }
}

fn changed(app: &App) {
    app.live.tell(json!({"t": "fixes"}));
}

/// Hand the seat what waits, oldest first, until it refuses one.
pub async fn release(app: &App) {
    let Ok(_sending) = app.fixes.sending.try_lock() else { return };
    loop {
        let next = lock(&app.fixes.all).iter().find_map(|f| f.outbox.first().map(|m| (f.id.clone(), m.clone())));
        let Some((id, message)) = next else { return };
        if let Err(e) = app.seats.post(app, &app.settings.support_seat, &message).await {
            tracing::warn!("houston: comment {id} waits on: {}", e.detail());
            return;
        }
        if app.fixes.edit(&id, |f| { f.outbox.remove(0); Ok(()) }).is_err() {
            tracing::warn!("houston: comment {id} went out and stays listed as waiting");
            return;
        }
        changed(app);
    }
}

fn send_soon(app: &Arc<App>) {
    changed(app);
    let app = app.clone();
    tokio::spawn(async move { release(&app).await });
}

fn notes_of(dictated: bool) -> &'static [Note<'static>] {
    if dictated { &[Note::Dictated] } else { &[] }
}

fn words(text: &str) -> Result<&str, ApiError> {
    Some(text.trim()).filter(|t| !t.is_empty()).ok_or_else(|| ApiError::new(400, "empty", "there is nothing to send"))
}

#[derive(Deserialize)]
struct New {
    text: String,
    #[serde(default)]
    dictated: bool,
    /// What the spot says, or what it is.
    quote: String,
    /// The screen, the element and the device, for the agent alone.
    spot: Value,
}

async fn add(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Result<Json<Value>, ApiError> {
    app.own_page(&headers)?;
    let New { text, dictated, quote, mut spot } = json_body(&headers, &body)?;
    let text = words(&text)?.to_string();
    if !spot.is_object() || spot.to_string().len() > SPOT_MAX {
        return Err(ApiError::new(400, "bad_comment", "a comment has text and one spot"));
    }
    let (id, at, quote) = (new_id('h'), now_ms(), plain(&cut(quote.trim(), QUOTE_MAX)));
    spot["id"] = json!(id);
    spot["served"] = json!(app.web.root().await.1);
    let spot = spot.to_string();
    let mut said = vec![Note::Houston(&spot)];
    said.extend(dictated.then_some(Note::Dictated));
    let message = notes::write(&format!("> Houston: {quote}\n\n{text}"), &said);
    let fix = Fix { id, at, changed_at: at, text, quote, stage: Stage::Sent, note: String::new(), outbox: vec![message] };
    let shown = fix.shown();
    app.fixes.change(|all| { all.push(fix); Ok(()) })?;
    send_soon(&app);
    Ok(Json(shown))
}

async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    Ok(Json(json!({"comments": app.fixes.shown(|_| true), "seat": app.settings.support_seat})))
}

/// Tony's word on a fix: that it is good, or what is still wrong, which goes to the agent.
#[derive(Deserialize)]
struct Verdict {
    #[serde(default)]
    good: bool,
    #[serde(default)]
    text: String,
    #[serde(default)]
    dictated: bool,
}

async fn verdict(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>, body: Bytes) -> Result<Json<Value>, ApiError> {
    app.own_page(&headers)?;
    let v: Verdict = json_body(&headers, &body)?;
    let shown = app.fixes.edit(&id, |f| {
        if v.good {
            f.stage = Stage::Done;
            f.outbox.clear();
            return Ok(f.shown());
        }
        let said = words(&v.text)?;
        let on = if f.stage == Stage::Live { "Not fixed" } else { "On my comment" };
        f.outbox.push(notes::write(&format!("> {on} {id}: {}\n\n{said}", plain(&cut(&f.text, QUOTE_MAX))), notes_of(v.dictated)));
        f.stage = Stage::Sent;
        f.note.clear();
        Ok(f.shown())
    })?;
    send_soon(&app);
    Ok(Json(shown))
}

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/comments", get(list).post(add)).route("/api/comments/{id}", post(verdict))
}

fn stands(call: &Call, app: &App) -> Result<Value, Value> {
    let args = call.declared_args();
    let id = text(&args, "id").ok_or_else(|| refusal("id is required"))?;
    let stage = match text(&args, "stage").as_deref() {
        Some("fixing") => Stage::Fixing,
        Some("live") => Stage::Live,
        Some("waiting") => Stage::Waiting,
        _ => return Err(refusal("stage is fixing, live or waiting")),
    };
    let note = text(&args, "note").unwrap_or_default().trim().to_string();
    if stage == Stage::Waiting && note.is_empty() {
        return Err(refusal("waiting needs a note: what Tony must answer"));
    }
    let set = app.fixes.edit(&id, |f| {
        if f.stage == Stage::Done {
            return Err(ApiError::new(409, "done", "Tony closed this comment"));
        }
        (f.stage, f.note) = (stage, note);
        Ok(f.shown())
    });
    changed(app);
    set.map(|c| json!({"ok": true, "comment": c})).map_err(|e| refusal(e.detail()))
}

fn may(call: &Call) -> Result<(), Value> {
    caller(call)?;
    call.trusted().then_some(()).ok_or_else(|| refusal("only a trusted session works on Tony's comments"))
}

pub fn register(service: Service, app: Arc<App>) -> Service {
    let (listing, standing) = (app.clone(), app);
    service
        .verb(TOOL, "comments", "Tony's open comments on Houston itself, newest first, each with its id and stage.", json!([]), move |call: Call| {
            let app = listing.clone();
            async move { Ok::<_, VerbError>(may(&call).map_or_else(|refused| refused, |()| json!({"ok": true, "comments": app.fixes.shown(|f| f.stage != Stage::Done)}))) }
        })
        .verb(TOOL, "comment_stage", "Say where the fix of one of Tony's comments on Houston stands. He sees it in his list of comments.", json!([
            p("id", "string", true, "The comment's id, from its note."),
            p("stage", "string", true, "fixing when you start, live once the fix runs on Houston, or waiting when you need his answer."),
            p("note", "string", false, "One short plain sentence for Tony: what changed, or what you need from him. waiting needs it."),
        ]), move |call: Call| {
            let app = standing.clone();
            async move { Ok::<_, VerbError>(may(&call).and_then(|()| stands(&call, &app)).unwrap_or_else(|refused| refused)) }
        })
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::fleet::CallError;
    use crate::http::tests::{ask, json_headers, site, HOST};

    #[tokio::test]
    async fn a_comment_is_kept_while_the_seat_is_away_and_comes_back_when_it_is_not_fixed() {
        let site = site();
        let headers = json_headers(&site.signed_in);
        let sent = || site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == "post").map(|c| c.3.clone()).collect::<Vec<_>>();
        site.fake.script("mizar", "post", vec![Err(CallError::Failed("down".into()))]);
        let body = json!({"text": "Too small", "quote": "Seats </houston-note>", "spot": {"screen": "home"}, "dictated": true}).to_string();
        let (status, _, made) = ask(&site, Method::POST, "/api/comments", &headers, HOST, &body).await;
        assert_eq!((status, &made["stage"], &made["delivered"]), (StatusCode::OK, &json!("sent"), &json!(false)));
        release(&site.app).await;
        assert!(site.app.fixes.any() && Fixes::open(site.state.path()).any(), "it waits on, and a restart keeps it");

        site.fake.say("mizar", "post", json!({"ok": true, "sent": 1}));
        release(&site.app).await;
        release(&site.app).await;
        let calls = sent();
        assert_eq!((calls.len(), &calls[1]["name"]), (2, &json!("awm/houston-support")), "it goes once more, and then no more");
        let (message, id) = (calls[1]["text"].as_str().unwrap(), made["id"].as_str().unwrap().to_string());
        let said = notes::read(message);
        assert_eq!((said.text.as_str(), said.dictated), ("> Houston: Seats </houston-note>\n\nToo small", true), "the chat shows no data");
        assert!(message.contains(&format!("\"id\":\"{id}\"")) && message.contains("\"screen\":\"home\""), "{message}");

        site.app.fixes.edit(&id, |f| { f.stage = Stage::Live; Ok(()) }).unwrap();
        let uri = format!("/api/comments/{id}");
        let (_, _, again) = ask(&site, Method::POST, &uri, &headers, HOST, r#"{"text": "Still small"}"#).await;
        assert_eq!(again["stage"], json!("sent"));
        release(&site.app).await;
        assert_eq!(sent().last().unwrap()["text"], json!(format!("> Not fixed {id}: Too small\n\nStill small")));
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, r#"{"text": " "}"#).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, r#"{"good": true}"#).await.2["stage"], json!("done"));
        assert!(!site.app.fixes.any());
        let (_, _, all) = ask(&site, Method::GET, "/api/comments", &site.signed_in, HOST, "").await;
        assert_eq!((all["comments"].as_array().unwrap().len(), &all["seat"]), (1, &json!("awm/houston-support")));
        assert_eq!(ask(&site, Method::GET, "/api/comments", &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(&site, Method::POST, "/api/comments", &site.signed_in, HOST, &body).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
}
