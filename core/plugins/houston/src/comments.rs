//! Tony's comments on a spot of an exhibit or of Houston itself (docs/harness-chat/API.md § Comments). Each goes to the chat
//! that it was made in, or to the support seat, and its agent says here where it stands. A comment is kept before it is sent,
//! so none is lost while its agent is away.

use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_plugin_sdk::{Call, Service};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::basic::{for_sessions, p, trusted};
use crate::exhibits::on_node;
use crate::files::{image_type, piece_args, PIECE};
use crate::http::{deliver, json_body, ApiError, App};
use crate::notes::{self, Note};
use crate::util::{cut, kept, lock, new_id, now_ms, safe, save, text};

const TOOL: &str = "comments";
const TIMEOUT: Duration = Duration::from_secs(90);
const BODY_MAX: usize = 8 << 20;
const QUOTE_MAX: usize = 300;
const SPOT_MAX: usize = 16 * 1024;
const PICTURES_MAX: usize = 300;
/// How many comments that Tony closed stay in the list.
const KEEP_DONE: usize = 50;
/// Where a picture goes on the agent's node.
const PICTURES: &str = "~/.cache/houston/comments";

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Chat {
    node: String,
    id: String,
}

/// Where a comment goes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum To {
    /// The chat that it was made in.
    Chat(Chat),
    /// The support seat.
    Seat(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Comment {
    id: String,
    at: i64,
    changed_at: i64,
    to: To,
    /// The title of the exhibit, or Houston.
    on: String,
    text: String,
    quote: String,
    /// The file of its picture.
    picture: Option<String>,
    stage: Stage,
    /// What the agent last said of it.
    note: String,
    /// The messages that the agent has not got yet.
    outbox: Vec<String>,
}

impl Comment {
    fn shown(&self) -> Value {
        json!({
            "id": self.id, "at": self.at, "changed_at": self.changed_at, "to": self.to, "on": self.on, "text": self.text, "quote": self.quote,
            "picture": self.picture.is_some(), "stage": self.stage, "note": self.note, "delivered": self.outbox.is_empty(),
        })
    }
}

pub struct Comments {
    file: PathBuf,
    pictures: PathBuf,
    all: Mutex<Vec<Comment>>,
    /// Held while they go out, so that none goes twice.
    sending: tokio::sync::Mutex<()>,
}

impl Comments {
    pub fn open(state: &FsPath) -> Comments {
        let file = state.join("comments.json");
        Comments { all: Mutex::new(kept(&file)), file, pictures: state.join("pictures"), sending: Default::default() }
    }

    /// Whether a message waits to go out.
    pub fn any(&self) -> bool {
        lock(&self.all).iter().any(|c| !c.outbox.is_empty())
    }

    fn shown(&self, which: impl Fn(&Comment) -> bool) -> Vec<Value> {
        lock(&self.all).iter().rev().filter(|c| which(c)).map(Comment::shown).collect()
    }

    /// Change the list and keep it. A list that cannot be kept stays as it was.
    fn change<T>(&self, change: impl FnOnce(&mut Vec<Comment>) -> Result<T, ApiError>) -> Result<T, ApiError> {
        let mut all = lock(&self.all);
        let mut next = all.clone();
        let done = change(&mut next)?;
        let mut over = next.iter().filter(|c| c.stage == Stage::Done).count().saturating_sub(KEEP_DONE);
        next.retain(|c| c.stage != Stage::Done || over == 0 || { over -= 1; false });
        save(&self.file, &next).map_err(|_| ApiError::new(500, "store", "Houston could not keep the comment"))?;
        *all = next;
        Ok(done)
    }

    fn edit<T>(&self, id: &str, edit: impl FnOnce(&mut Comment) -> Result<T, ApiError>) -> Result<T, ApiError> {
        self.change(|all| {
            let comment = all.iter_mut().find(|c| c.id == id).ok_or_else(|| ApiError::new(404, "no_comment", "no such comment"))?;
            comment.changed_at = now_ms();
            edit(comment)
        })
    }

    /// Keep the picture of the comment `id`, and give the name of its file.
    fn keep_picture(&self, id: &str, b64: &str) -> Result<String, ApiError> {
        let bytes = B64.decode(b64).unwrap_or_default();
        let ending = match image_type(&bytes) {
            Some("image/png") => "png",
            Some("image/jpeg") => "jpg",
            _ => return Err(ApiError::new(400, "bad_picture", "the picture is a PNG or a JPEG")),
        };
        let (dir, name) = (&self.pictures, format!("{id}.{ending}"));
        let done = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(&name), bytes)).and_then(|()| {
            let mut all: Vec<_> = std::fs::read_dir(dir)?.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
            all.sort();
            all.iter().rev().skip(PICTURES_MAX).try_for_each(|(_, old)| std::fs::remove_file(old))
        });
        done.map(|()| name).map_err(|_| ApiError::new(500, "store", "Houston could not keep the picture"))
    }
}

fn changed(app: &App) {
    app.live.tell(json!({"t": "comments"}));
}

/// A message would end a plan that waits for its answer, so it goes when the plan has one.
fn held(app: &App, to: &To) -> bool {
    matches!(to, To::Chat(c) if app.events.plan_waits(&c.node, &c.id))
}

async fn hand(app: &App, to: &To, message: &str) -> Result<(), ApiError> {
    match to {
        To::Chat(c) => deliver(app, &app.target(&c.node, &c.id)?, message).await,
        To::Seat(seat) => app.seats.post(app, seat, message).await.map(drop),
    }
}

/// Hand each agent what waits for it, oldest first, until it refuses one.
pub async fn release(app: &App) {
    let Ok(_sending) = app.comments.sending.try_lock() else { return };
    let mut shut: Vec<To> = vec![];
    loop {
        let next = lock(&app.comments.all).iter().find(|c| !c.outbox.is_empty() && !shut.contains(&c.to) && !held(app, &c.to)).map(|c| (c.id.clone(), c.to.clone(), c.outbox[0].clone()));
        let Some((id, to, message)) = next else { return };
        if let Err(e) = hand(app, &to, &message).await {
            tracing::warn!("houston: comment {id} waits on: {}", e.detail());
            shut.push(to);
            continue;
        }
        // Tony may have closed it meanwhile, which empties the outbox.
        if app.comments.edit(&id, |c| { c.outbox.retain(|m| *m != message); Ok(()) }).is_err() {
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

/// One line of Markdown text that no bracket ends.
fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").replace('[', "(").replace(']', ")")
}

fn words(text: &str) -> Result<&str, ApiError> {
    Some(text.trim()).filter(|t| !t.is_empty()).ok_or_else(|| ApiError::new(400, "empty", "there is nothing to send"))
}

/// The file that a comment is on, and the chat that shows it.
#[derive(Deserialize)]
struct Shown {
    chat: Chat,
    /// The exhibit's id, unless the file was opened from the chat.
    exhibit: Option<String>,
    title: String,
    path: String,
}

#[derive(Deserialize)]
struct New {
    text: String,
    #[serde(default)]
    dictated: bool,
    /// None: the comment is on Houston itself.
    file: Option<Shown>,
    /// The words at the spot, or what it is.
    #[serde(default)]
    quote: String,
    /// Where it is, for the agent alone.
    spot: Value,
    /// A PNG or a JPEG in base64.
    picture: Option<String>,
}

async fn add(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Result<Json<Value>, ApiError> {
    app.own_page(&headers)?;
    let New { text, dictated, file, quote, spot, picture } = json_body(&headers, &body)?;
    let text = words(&text)?.to_string();
    let exhibit = file.as_ref().and_then(|f| f.exhibit.as_deref());
    if !spot.is_object() || spot.to_string().len() > SPOT_MAX || exhibit.is_some_and(|x| !safe(x, "", 16)) {
        return Err(ApiError::new(400, "bad_comment", "a comment has text and one spot"));
    }
    if let Some(f) = &file {
        app.target(&f.chat.node, &f.chat.id)?;
    }
    let (id, at, quote) = (new_id('h'), now_ms(), plain(&cut(quote.trim(), QUOTE_MAX)));
    let picture = picture.as_deref().map(|b64| app.comments.keep_picture(&id, b64)).transpose()?;
    let on = file.as_ref().map_or_else(|| "Houston".to_string(), |f| plain(&f.title));
    let name = exhibit.map_or_else(|| on.clone(), |x| format!("[{on}](x:{x})"));
    let quoted = if quote.is_empty() { name } else { format!("{name}: {quote}") };
    let mut told = match &file {
        Some(f) => json!({"exhibit": f.exhibit, "title": f.title, "path": f.path}),
        None => json!({"served": app.web.root().await.1}),
    };
    (told["id"], told["picture"], told["spot"]) = (json!(id), json!(picture.is_some()), spot);
    let told = told.to_string();
    let mut said = vec![if file.is_some() { Note::Comment(&told) } else { Note::Houston(&told) }];
    said.extend(dictated.then_some(Note::Dictated));
    let message = notes::write(&format!("> {quoted}\n\n{text}"), &said);
    let to = file.map_or_else(|| To::Seat(app.settings.support_seat.clone()), |f| To::Chat(f.chat));
    let waits = held(&app, &to);
    let comment = Comment { id, at, changed_at: at, to, on, text, quote, picture, stage: Stage::Sent, note: String::new(), outbox: vec![message] };
    let mut shown = comment.shown();
    shown["waits"] = json!(waits);
    app.comments.change(|all| { all.push(comment); Ok(()) })?;
    send_soon(&app);
    Ok(Json(shown))
}

async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    Ok(Json(json!({"comments": app.comments.shown(|c| matches!(c.to, To::Seat(_)))})))
}

/// Tony's word on a comment: that it is done with, or more words for the agent.
#[derive(Deserialize)]
struct Verdict {
    #[serde(default)]
    good: bool,
    #[serde(default)]
    text: String,
}

async fn verdict(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>, body: Bytes) -> Result<Json<Value>, ApiError> {
    app.own_page(&headers)?;
    let v: Verdict = json_body(&headers, &body)?;
    let shown = app.comments.edit(&id, |c| {
        if v.good {
            c.stage = Stage::Done;
            c.outbox.clear();
            return Ok(c.shown());
        }
        let said = words(&v.text)?;
        let on = if c.stage == Stage::Live { "Not fixed" } else { "On my comment" };
        c.outbox.push(notes::write(&format!("> {on} {id}: {}\n\n{said}", plain(&cut(&c.text, QUOTE_MAX))), &[]));
        c.stage = Stage::Sent;
        c.note.clear();
        Ok(c.shown())
    })?;
    send_soon(&app);
    Ok(Json(shown))
}

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/comments", get(list).post(add).layer(DefaultBodyLimit::max(BODY_MAX))).route("/api/comments/{id}", post(verdict))
}

fn stands(app: &App, id: &str, args: &Value) -> Result<Value, String> {
    let stage = match text(args, "stage").as_deref() {
        Some("fixing") => Stage::Fixing,
        Some("live") => Stage::Live,
        Some("waiting") => Stage::Waiting,
        _ => return Err("stage is fixing, live or waiting".into()),
    };
    let note = text(args, "note").unwrap_or_default();
    if stage == Stage::Waiting && note.is_empty() {
        return Err("waiting needs a note: what Tony must answer".into());
    }
    let set = app.comments.edit(id, |c| {
        if c.stage == Stage::Done {
            return Err(ApiError::new(409, "done", "this comment is closed"));
        }
        // Tony's list holds the comments on Houston alone. One on an exhibit lives in its chat.
        let in_chat = matches!(c.to, To::Chat(_));
        if in_chat && stage == Stage::Waiting {
            return Err(ApiError::new(409, "in_chat", "ask Tony in this chat, because his list shows only the comments on Houston"));
        }
        (c.stage, c.note) = (if in_chat && stage == Stage::Live { Stage::Done } else { stage }, note);
        Ok(c.shown())
    });
    let shown = set.map_err(|e| e.detail().to_string())?;
    changed(app);
    Ok(json!({"ok": true, "comment": shown}))
}

/// The picture `name`, put on the agent's node.
async fn picture(app: &App, node: &str, name: &str) -> Result<Value, String> {
    let bytes = tokio::fs::read(app.comments.pictures.join(name)).await.map_err(|_| "the picture is no longer kept")?;
    let (mut upload, mut at) = (None::<String>, 0);
    loop {
        let end = (at + PIECE).min(bytes.len());
        let got = on_node(app, node, "upload", piece_args(&upload, PICTURES, name, at, &bytes[at..end], end == bytes.len())).await?;
        if let Some(path) = got["path"].as_str() {
            return Ok(json!({"ok": true, "path": path}));
        }
        (upload, at) = (got["id"].as_str().map(str::to_string), end);
    }
}

/// Run `verb` for the session `id` of `node`, which reaches only the comments sent to it.
async fn act(verb: &str, app: &App, node: &str, session: &str, args: &Value) -> Result<Value, String> {
    let id = text(args, "id");
    let asked = |c: &Comment| id.as_ref().map_or(c.stage != Stage::Done, |id| c.id == *id);
    let mut me = vec![To::Chat(Chat { node: node.into(), id: session.into() })];
    // The answer can take a call to another service, so it is asked for only when it matters.
    if lock(&app.comments.all).iter().any(|c| asked(c) && matches!(c.to, To::Seat(_))) {
        me.extend(app.seats.of_now(app, node, session).await.map(To::Seat));
    }
    let mine = |c: &Comment| asked(c) && me.contains(&c.to);
    if verb == "list" {
        return Ok(json!({"ok": true, "comments": app.comments.shown(mine)}));
    }
    let id = id.as_deref().ok_or("id is required")?;
    let kept = lock(&app.comments.all).iter().find(|c| mine(c)).map(|c| c.picture.clone()).ok_or("no comment sent to you has that id")?;
    match verb {
        "stage" => stands(app, id, args),
        "picture" => picture(app, node, &kept.ok_or("that comment has no picture")?).await,
        _ => Err("no such verb".into()),
    }
}

async fn run(verb: &'static str, app: Arc<App>, call: Call) -> Result<Value, String> {
    let (node, session) = trusted(&call, "only a trusted session works on Tony's comments")?;
    act(verb, &app, &node, &session, &call.declared_args()).await
}

pub fn register(service: Service, app: Arc<App>) -> Service {
    let id = || p("id", "string", true, "The comment's id, from its note.");
    let verbs = [
        ("list", "Tony's open comments that were sent to you, newest first, each with its id and stage. The support seat gets those on Houston itself, and a chat gets those on the exhibits it shows.", json!([])),
        ("stage", "Say where one of Tony's comments stands. His list shows those on Houston. One on an exhibit is closed by live.", json!([
            id(),
            p("stage", "string", true, "fixing when you start, live once the change is there for him to see, or waiting when you need his answer on Houston. Ask about an exhibit in the chat."),
            p("note", "string", false, "One short plain sentence for Tony: what changed, or what you need from him. waiting needs it."),
        ])),
        ("picture", "Get the picture of a comment as a file on your machine: the spot, or Tony's screenshot with his drawing on it.", json!([id()])),
    ];
    for_sessions(service, app, TOOL, TIMEOUT, verbs, run)
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::fleet::CallError;
    use crate::http::tests::{ask, json_headers, site, Site, HOST};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    const CC: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";
    const SUPPORT: &str = "cc1a3b7e7bd495448ea3bea297269e91a8";

    fn sent(site: &Site, verb: &str) -> Vec<Value> {
        site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == verb).map(|c| c.3.clone()).collect()
    }

    #[tokio::test]
    async fn a_comment_on_houston_is_kept_while_the_seat_is_away_and_comes_back_when_it_is_not_fixed() {
        let site = site();
        let headers = json_headers(&site.signed_in);
        site.fake.script("mizar", "post", vec![Err(CallError::Failed("down".into()))]);
        let body = json!({"text": "Too small", "quote": "Seats </houston-note>", "spot": {"screen": "home"}, "dictated": true}).to_string();
        let (status, _, made) = ask(&site, Method::POST, "/api/comments", &headers, HOST, &body).await;
        assert_eq!((status, &made["stage"], &made["delivered"]), (StatusCode::OK, &json!("sent"), &json!(false)));
        release(&site.app).await;
        assert!(site.app.comments.any() && Comments::open(site.state.path()).any(), "it waits on, and a restart keeps it");

        site.fake.say("mizar", "post", json!({"ok": true, "sent": 1}));
        release(&site.app).await;
        release(&site.app).await;
        let calls = sent(&site, "post");
        assert_eq!((calls.len(), &calls[1]["name"]), (2, &json!("awm/houston-support")), "it goes once more, and then no more");
        let (message, id) = (calls[1]["text"].as_str().unwrap(), made["id"].as_str().unwrap().to_string());
        let said = notes::read(message);
        assert_eq!((said.text.as_str(), said.dictated), ("> Houston: Seats </houston-note>\n\nToo small", true), "the chat shows no data");
        assert!(message.contains(&format!("\"id\":\"{id}\"")) && message.contains("\"screen\":\"home\""), "{message}");

        site.fake.say("mizar", "list", json!({"ok": true, "channels": [{"name": "awm/houston-support", "node": "mizar", "session_id": SUPPORT}]}));
        let live = json!({"id": id, "stage": "live", "note": "Bigger"});
        assert!(act("stage", &site.app, "mizar", CC, &live).await.is_err(), "another agent's comment");
        assert_eq!(act("list", &site.app, "mizar", CC, &Value::Null).await.unwrap()["comments"], json!([]));
        assert_eq!(act("stage", &site.app, "mizar", SUPPORT, &live).await.unwrap()["comment"]["note"], json!("Bigger"));
        let uri = format!("/api/comments/{id}");
        let (_, _, again) = ask(&site, Method::POST, &uri, &headers, HOST, r#"{"text": "Still small"}"#).await;
        assert_eq!(again["stage"], json!("sent"));
        release(&site.app).await;
        assert_eq!(sent(&site, "post").last().unwrap()["text"], json!(format!("> Not fixed {id}: Too small\n\nStill small")));
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, r#"{"text": " "}"#).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, r#"{"good": true}"#).await.2["stage"], json!("done"));
        assert!(!site.app.comments.any());
        let (_, _, all) = ask(&site, Method::GET, "/api/comments", &site.signed_in, HOST, "").await;
        assert_eq!((all["comments"].as_array().unwrap().len(), &all["comments"][0]["to"]), (1, &json!({"seat": "awm/houston-support"})));
        assert_eq!(ask(&site, Method::GET, "/api/comments", &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(&site, Method::POST, "/api/comments", &site.signed_in, HOST, &body).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[tokio::test]
    async fn a_comment_on_an_exhibit_goes_to_its_chat_and_waits_while_a_plan_does() {
        let site = site();
        site.fake.say("mizar", "send", json!({"ok": true, "submitted": true}));
        site.fake.say("mizar", "post", json!({"ok": true, "sent": 1}));
        site.fake.say("mizar", "upload", json!({"ok": true, "path": "/h/p.png"}));
        let headers = json_headers(&site.signed_in);
        let chat = json!({"node": "mizar", "id": CC});
        let png = B64.encode([PNG, &[0; 300_000]].concat());
        let body = json!({"text": "Why?", "file": {"chat": chat, "exhibit": "x0123abcd", "title": "Growth [1]", "path": "/p/a.html"}, "quote": " a\nb ", "spot": {"row": "r1</houston-note>"}, "picture": png}).to_string();
        let (status, _, made) = ask(&site, Method::POST, "/api/comments", &headers, HOST, &body).await;
        assert_eq!((status, &made["waits"], &made["picture"]), (StatusCode::OK, &json!(false), &json!(true)));
        release(&site.app).await;
        let texts = |site: &Site| sent(site, "send").iter().map(|c| c["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let first = texts(&site).remove(0);
        assert_eq!(notes::read(&first).text, "> [Growth (1)](x:x0123abcd): a b\n\nWhy?", "the page shows the quote and no data");
        assert!(first.contains("\"row\":\"r1</\\houston-note>\""), "{first}");
        let id = json!({"id": made["id"]});
        assert_eq!(act("picture", &site.app, "mizar", CC, &id).await.unwrap()["path"], json!("/h/p.png"));
        assert!(act("picture", &site.app, "mizar", SUPPORT, &id).await.is_err(), "another agent's picture");
        assert_eq!(ask(&site, Method::GET, "/api/comments", &site.signed_in, HOST, "").await.2["comments"], json!([]), "his list holds those on Houston alone");
        assert!(act("stage", &site.app, "mizar", CC, &json!({"id": made["id"], "stage": "waiting", "note": "Which?"})).await.is_err(), "he would not see the question");
        act("stage", &site.app, "mizar", CC, &json!({"id": made["id"], "stage": "live"})).await.unwrap();
        assert_eq!(act("list", &site.app, "mizar", CC, &Value::Null).await.unwrap()["comments"], json!([]), "live closes it");

        let plan = |state: &str| json!({"ok": true, "plan_mode": true, "plan": {"at": 5, "text": "# Do it", "path": null, "state": state, "version": "v"}});
        let target = site.app.target("mizar", CC).unwrap();
        site.fake.say("mizar", "plan", plan("proposed"));
        site.app.events.read_plan(site.app.fleet.as_ref(), &target).await.unwrap();
        let body = json!({"text": "Later", "file": {"chat": chat, "title": "t", "path": "/p/a"}, "spot": {}}).to_string();
        assert_eq!(ask(&site, Method::POST, "/api/comments", &headers, HOST, &body).await.2["waits"], json!(true));
        ask(&site, Method::POST, "/api/comments", &headers, HOST, r#"{"text": "Now", "spot": {}}"#).await;
        release(&site.app).await;
        assert_eq!((texts(&site).len(), sent(&site, "post").len()), (1, 1), "a plan that waits keeps back its own chat's comment alone");
        site.fake.say("mizar", "plan", plan("approved"));
        site.app.events.read_plan(site.app.fleet.as_ref(), &target).await.unwrap();
        release(&site.app).await;
        release(&site.app).await;
        assert_eq!((texts(&site).len(), notes::read(&texts(&site)[1]).text), (2, "> t\n\nLater".to_string()), "and it goes once");
        assert_eq!(ask(&site, Method::POST, "/api/comments", &headers, HOST, r#"{"text": "x", "spot": {}, "picture": "AAAA"}"#).await.0, StatusCode::BAD_REQUEST);
    }
}
