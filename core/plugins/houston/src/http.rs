//! Houston's routes (docs/harness-chat/API.md), the Host check and the headers on every answer.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::compression::{CompressionLayer, CompressionLevel};

use crate::conv::{self, Failure, ReadQuery, Target};
use crate::comments::{self, Comments};
use crate::drafts::{Draft, Drafts};
use crate::events::{self, Entry, Events, Kind, State as Closed};
use crate::exhibits::{self, Exhibits};
use crate::files;
use crate::fleet::Fleet;
use crate::gate::{Browser, Gate, Refusal, SUBJECT};
use crate::handover;
use crate::live::{self, Live};
use crate::facts;
use crate::models;
use crate::notes::{self, Note};
use crate::seats::{self, Seats};
use crate::services;
use crate::sessions::{RunState, Sessions};
use crate::settings::{self, Prefs};
use crate::sites::{self, Sites};
use crate::start;
use crate::term;
use crate::tree::TreeCache;
use crate::util::{refusal, safe};
use crate::voice;
use crate::web::{self, Web};

const BODY_LIMIT: usize = 256 * 1024;
pub const FRESH: Duration = Duration::from_secs(3);
const WORK_TIMEOUT: Duration = Duration::from_secs(30);
/// Walking Claude Code's modes takes longer than another verb.
const PLAN_MODE_WAIT_S: u64 = 30;
/// Claude Code gives its messages back through its terminal.
const TAKE_BACK_WAIT_S: u64 = 30;
const RETIRE_TIMEOUT: Duration = Duration::from_secs(60);
const RENAME_TIMEOUT: Duration = Duration::from_secs(120);
pub const DAYS_DEFAULT: u32 = 30;
pub const DAYS_MAX: u32 = 365;

pub struct Settings {
    pub host: String,
    pub port: u16,
    /// alcor's approver, `https://auth…`.
    pub approver: String,
    /// The seat that Home's Secretary opens.
    pub secretary_seat: String,
    /// The seat whose agent looks after Houston and gets the comments on it.
    pub support_seat: String,
}

pub struct App {
    pub settings: Settings,
    /// This node's name.
    pub node: String,
    pub gate: Gate,
    pub fleet: Arc<dyn Fleet>,
    pub sessions: Sessions,
    pub drafts: Drafts,
    pub events: Arc<Events>,
    pub tree: Arc<TreeCache>,
    pub web: Web,
    pub live: Live,
    pub prefs: Prefs,
    pub models: models::Held,
    pub facts: facts::Facts,
    pub expiry: crate::expiry::Expiry,
    pub seats: Seats,
    pub exhibits: Exhibits,
    pub comments: Comments,
    pub sites: Sites,
}

/// An error answer, `{error, detail}`.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    body: Value,
}

impl ApiError {
    pub fn new(status: u16, code: &str, detail: &str) -> ApiError {
        ApiError { status, body: json!({"error": code, "detail": detail}) }
    }

    pub fn detail(&self) -> String {
        self.body["detail"].as_str().unwrap_or("refused").into()
    }

    pub fn with(mut self, key: &str, value: Value) -> ApiError {
        self.body[key] = value;
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), Json(self.body)).into_response()
    }
}

type Reply = Result<Json<Value>, ApiError>;

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn ms(secs: i64) -> i64 {
    secs * 1000
}

impl App {
    pub fn refuse(&self, refusal: Refusal) -> ApiError {
        let detail = refusal.to_string();
        match refusal {
            Refusal::SignIn => ApiError::new(401, "signin", &detail).with("url", json!(self.gate.sign_in_url("/"))),
            Refusal::Origin => ApiError::new(403, "origin", &detail),
            Refusal::Grant(_) => ApiError::new(403, "grant", &detail),
        }
    }

    pub fn reader(&self, headers: &HeaderMap) -> Result<Browser, ApiError> {
        self.gate.may_read(headers).map_err(|r| self.refuse(r))
    }

    pub fn own_page(&self, headers: &HeaderMap) -> Result<Browser, ApiError> {
        self.gate.own_page(headers).map_err(|r| self.refuse(r))
    }

    pub fn target(&self, node: &str, id: &str) -> Result<Target, ApiError> {
        Target::new(&self.sessions.known_nodes(), node, id)
    }

    /// Runs a verb that a person's tap asked for. No answer is a 502, and the callee's own refusal a 422.
    pub async fn run(&self, tool: &str, verb: &str, args: Value, node: &str, timeout: Duration, otherwise: &str) -> Result<Value, ApiError> {
        let done = self.fleet.call(tool, verb, args, node, timeout).await.map_err(|e| ApiError::new(502, "node", &e.to_string()))?;
        if done.get("ok") == Some(&Value::Bool(false)) {
            return Err(ApiError::new(422, "refused", &refusal(&done, otherwise)));
        }
        Ok(done)
    }

    pub fn known_node(&self, node: &str) -> Result<(), ApiError> {
        self.sessions.known_nodes().iter().any(|n| n == node).then_some(()).ok_or_else(|| ApiError::new(404, "no_node", "no such node"))
    }
}

/// The body of a POST, which must say it is JSON.
pub fn json_body<T: DeserializeOwned>(headers: &HeaderMap, body: &Bytes) -> Result<T, ApiError> {
    let is_json = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("application/json"));
    if !is_json {
        return Err(ApiError::new(415, "content_type", "send application/json"));
    }
    serde_json::from_slice(body).map_err(|_| ApiError::new(400, "bad_json", "the body is not the JSON this call takes"))
}

async fn me(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    let browser = app.reader(&headers)?;
    Ok(Json(json!({"subject": SUBJECT, "signed_in_until": ms(browser.until), "approver_origin": app.settings.approver})))
}

async fn sign_out(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Result<([(HeaderName, String); 2], Json<Value>), ApiError> {
    let browser = app.own_page(&headers)?;
    json_body::<Value>(&headers, &body)?;
    let cookie = app.gate.sign_out(&browser).map_err(|r| app.refuse(r))?;
    // The browser keeps copies of the files it showed.
    Ok(([(header::SET_COOKIE, cookie), (HeaderName::from_static("clear-site-data"), "\"cache\"".into())], Json(json!({}))))
}

async fn sessions(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    app.reader(&headers)?;
    Ok(Json(serde_json::to_value(app.sessions.current(FRESH).await).unwrap_or_default()))
}

#[derive(Deserialize)]
struct TreeQuery {
    days: Option<u32>,
}

async fn tree(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<TreeQuery>) -> Reply {
    app.reader(&headers)?;
    let live = app.sessions.current(FRESH).await;
    let days = q.days.unwrap_or(DAYS_DEFAULT).clamp(1, DAYS_MAX);
    let tree = app.tree.get(days, &live).await.map_err(|e| ApiError::new(502, "journal", &e))?;
    Ok(Json(serde_json::to_value(tree).unwrap_or_default()))
}

#[derive(Deserialize)]
struct JoinQuery {
    from: String,
    to: String,
    kind: String,
}

/// What one edge of the tree holds.
async fn join(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<JoinQuery>) -> Reply {
    app.reader(&headers)?;
    let held = app.tree.join(&q.from, &q.to, &q.kind).await.map_err(|e| ApiError::new(502, "journal", &e))?;
    let held = held.ok_or_else(|| ApiError::new(404, "no_edge", "no such edge"))?;
    Ok(Json(serde_json::to_value(held).unwrap_or_default()))
}

#[derive(Deserialize)]
struct ReadParams {
    before: Option<String>,
    after: Option<String>,
    limit: Option<u64>,
    wait_s: Option<u64>,
}

/// A harness answer without its `ok`.
fn without_ok(mut answer: Value) -> Json<Value> {
    if let Some(answer) = answer.as_object_mut() {
        answer.remove("ok");
    }
    Json(answer)
}

/// A page of a session's conversation, or of a subagent's when `agent` is set. Only a subagent's read may wait.
async fn page(app: &App, target: &Target, q: ReadParams, agent: Option<String>) -> Reply {
    if q.before.is_some() && q.after.is_some() {
        return Err(ApiError::new(400, "bad_query", "before and after exclude each other"));
    }
    let wait_s = if agent.is_some() { q.wait_s.unwrap_or(0) } else { 0 };
    let query = ReadQuery { before: q.before, after: q.after, limit: q.limit, wait_s, agent };
    Ok(without_ok(conv::read(app.fleet.as_ref(), target, &query).await?))
}

async fn read(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, Query(q): Query<ReadParams>) -> Reply {
    app.reader(&headers)?;
    page(&app, &app.target(&node, &id)?, q, None).await
}

/// The node that holds a session's conversation, for an ended session that no record places.
async fn whereabouts(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>) -> Reply {
    app.reader(&headers)?;
    app.target(&app.node, &id)?;
    let found = handover::locate(&app, &id).await.ok_or_else(|| ApiError::new(404, "gone", "no machine holds this conversation"))?;
    Ok(Json(json!({"node": found.node})))
}

async fn draft(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>) -> Result<Json<Draft>, ApiError> {
    app.reader(&headers)?;
    app.drafts.read(&app.target(&node, &id)?).await.map(Json)
}

async fn save_draft(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Result<Json<Draft>, ApiError> {
    app.own_page(&headers)?;
    app.drafts.save(&app.target(&node, &id)?, json_body(&headers, &body)?).await.map(Json)
}

#[derive(Deserialize)]
struct Say {
    text: String,
    draft_version: Option<u64>,
    #[serde(default)]
    dictated: bool,
}

async fn send(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    let Say { text, draft_version, dictated } = json_body(&headers, &body)?;
    if text.trim().is_empty() {
        return Err(ApiError::new(400, "empty", "there is nothing to send"));
    }
    let text = notes::write(&text, if dictated { &[Note::Dictated] } else { &[] });
    let target = app.target(&node, &id)?;
    let mut result = if let Some(seat) = app.seats.of(&app, &node, &id).await {
        app.seats.post(&app, &seat, &text).await?;
        json!({"submitted": true, "confirmed": true})
    } else if planning(&app, &target) && reject_plan(&app, &target, &text).await? {
        json!({"submitted": true, "confirmed": true, "feedback": true})
    } else if ended(&app, &target) {
        conv::resume(app.fleet.as_ref(), &target, &text).await?;
        json!({"submitted": true, "confirmed": true})
    } else {
        conv::send(app.fleet.as_ref(), &target, &text).await?
    };
    // An accepted send must never turn into a retry if clearing the draft failed.
    if let Some(version) = draft_version.filter(|_| result["submitted"] == true) {
        if let Ok(saved) = app.drafts.save(&target, Draft { version, text: String::new() }).await {
            result["draft_version"] = json!(saved.version);
        }
    }
    Ok(Json(result))
}

/// Whether the session has stopped: its node says so, or lists it no more.
fn ended(app: &App, t: &Target) -> bool {
    let now = app.sessions.snapshot();
    match now.sessions.iter().find(|s| s.node == t.node && s.id == t.id) {
        Some(s) => s.state == RunState::Stopped,
        None => now.nodes.iter().any(|n| n.node == t.node && n.ok),
    }
}

fn planning(app: &App, t: &Target) -> bool {
    app.sessions.snapshot().sessions.iter().any(|s| s.node == t.node && s.id == t.id && s.plan_mode)
}

/// A message to a session whose plan is proposed is feedback on the plan. False: no plan took it.
async fn reject_plan(app: &App, t: &Target, text: &str) -> Result<bool, ApiError> {
    match conv::harness(app.fleet.as_ref(), t, "plan_answer", json!({"approve": false, "reason": text}), WORK_TIMEOUT).await {
        Ok(_) => {
            app.events.poke.notify_one();
            Ok(true)
        }
        Err(Failure::NotProposed) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

async fn plan(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>) -> Reply {
    app.reader(&headers)?;
    let (on, entry) = app.events.read_plan(app.fleet.as_ref(), &app.target(&node, &id)?).await?;
    Ok(Json(json!({"plan_mode": on, "entry": entry.and_then(|e| app.events.get(&e.id, &app.sessions.snapshot()))})))
}

#[derive(Deserialize)]
struct Switch {
    on: bool,
}

async fn plan_mode(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    let Switch { on } = json_body(&headers, &body)?;
    let done = passed(&app, &app.target(&node, &id)?, "plan_mode", json!({"on": on}), PLAN_MODE_WAIT_S).await?;
    app.sessions.wake.notify_one();
    Ok(done)
}

async fn interrupt(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    json_body::<Value>(&headers, &body)?;
    let target = app.target(&node, &id)?;
    Ok(Json(conv::interrupt(app.fleet.as_ref(), &target).await?))
}

async fn take_back(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    json_body::<Value>(&headers, &body)?;
    passed(&app, &app.target(&node, &id)?, "take_back", json!({}), TAKE_BACK_WAIT_S).await.map(|Json(mut taken)| {
        for text in taken["texts"].as_array_mut().into_iter().flatten() {
            *text = json!(notes::read(text.as_str().unwrap_or_default()).text);
        }
        Json(taken)
    })
}

#[derive(Deserialize)]
struct EventsQuery {
    closed: Option<usize>,
}

async fn events_list(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<EventsQuery>) -> Reply {
    app.reader(&headers)?;
    let entries = app.events.list(&app.sessions.snapshot(), q.closed.unwrap_or(50).min(events::KEEP_CLOSED));
    Ok(Json(json!({"entries": entries})))
}

async fn event_get(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>) -> Reply {
    app.reader(&headers)?;
    let entry = app.events.get(&id, &app.sessions.snapshot()).ok_or_else(|| ApiError::new(404, "no_event", "no such entry"))?;
    Ok(Json(serde_json::to_value(entry).unwrap_or_default()))
}

/// The page tells Houston that an approval was decided, so the list asks alcor again at once. It changes nothing else.
async fn events_refresh(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    json_body::<Value>(&headers, &body)?;
    app.events.approvals_changed();
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct EventAnswer {
    text: Option<String>,
    option: Option<String>,
    approve: Option<bool>,
    version: Option<String>,
}

fn said(text: &Option<String>) -> Option<&str> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

async fn tell(app: &App, entry: &Entry, message: &str) -> Result<(), ApiError> {
    deliver(app, &app.target(&entry.node, &entry.session)?, &notes::write(message, &[])).await
}

/// Put `message` into the session: its seat's line, `send`, or `resume` with it as the prompt when the session has stopped.
pub async fn deliver(app: &App, target: &Target, message: &str) -> Result<(), ApiError> {
    if let Some(seat) = app.seats.of(app, &target.node, &target.id).await {
        return app.seats.post(app, &seat, message).await.map(drop);
    }
    if ended(app, target) {
        return Ok(conv::resume(app.fleet.as_ref(), target, message).await?);
    }
    match conv::send(app.fleet.as_ref(), target, message).await? {
        sent if sent["submitted"] == json!(true) => Ok(()),
        _ => Err(ApiError::new(502, "not_sent", "the session did not take the message")),
    }
}

/// Answer a plan through its harness, and give its entry as the harness has it then.
async fn answer_plan(app: &App, entry: &Entry, a: &EventAnswer) -> Result<Entry, ApiError> {
    let (approve, reason) = verdict(a)?;
    let target = app.target(&entry.node, &entry.session)?;
    let args = json!({"version": a.version, "approve": approve, "reason": notes::write(reason, &[])});
    let done = conv::harness(app.fleet.as_ref(), &target, "plan_answer", args, WORK_TIMEOUT).await;
    let now = app.events.read_plan(app.fleet.as_ref(), &target).await;
    done?;
    Ok(now?.1.unwrap_or_else(|| entry.clone()))
}

/// What `approve` and `text` say of a plan or a review. Only an explicit `approve` approves.
fn verdict(a: &EventAnswer) -> Result<(bool, &str), ApiError> {
    let approve = a.approve.unwrap_or(false);
    let reason = said(&a.text).unwrap_or_default();
    if !approve && reason.is_empty() {
        return Err(ApiError::new(400, "bad_answer", "an answer needs approve or text"));
    }
    Ok((approve, reason))
}

fn reply_to(entry: &Entry, a: &EventAnswer) -> Result<String, ApiError> {
    let bad = |why: &str| ApiError::new(400, "bad_answer", why);
    let picked = a.option.as_deref().map(|o| entry.options.iter().any(|x| x == o).then_some(o).ok_or_else(|| bad("that is not one of the options"))).transpose()?;
    picked.or(said(&a.text)).map(str::to_string).ok_or_else(|| bad("an answer needs an option or text"))
}

async fn event_answer(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    let a: EventAnswer = json_body(&headers, &body)?;
    close_event(&app, &id, Some(a)).await
}

async fn event_dismiss(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    json_body::<Value>(&headers, &body)?;
    close_event(&app, &id, None).await
}

/// Answer an entry, or dismiss it when `answer` is None. It closes only after the message went through, and one answer at a time.
async fn close_event(app: &App, id: &str, answer: Option<EventAnswer>) -> Reply {
    let _claim = app.events.claim(id).ok_or_else(|| ApiError::new(409, "busy", "an answer for this entry is on its way"))?;
    let Some(entry) = app.events.find_open(id) else {
        let known = app.events.find(id).is_some();
        return Err(if known { ApiError::new(409, "closed", "this entry is closed") } else { ApiError::new(404, "no_event", "no such entry") });
    };
    let head = format!("Answer to \"{}\" ({}): ", entry.title, entry.id);
    let (state, said_line) = match (entry.kind, &answer) {
        (Kind::Approval, Some(_)) => return Err(ApiError::new(409, "cannot_answer", "an approval takes the passkey tap in alcor's frame")),
        (Kind::Approval | Kind::Plan | Kind::Review, None) => return Err(ApiError::new(409, "cannot_dismiss", "the agent waits for this one")),
        (Kind::Plan, Some(a)) => {
            let now = answer_plan(app, &entry, a).await?;
            return Ok(Json(serde_json::to_value(now).unwrap_or_default()));
        }
        (Kind::Review, Some(a)) => {
            let (approve, reason) = verdict(a)?;
            if !approve {
                tell(app, &entry, &format!("{head}not approved yet. {reason}")).await?;
                return Ok(Json(serde_json::to_value(entry).unwrap_or_default()));
            }
            if a.version != entry.version {
                return Err(Failure::Changed.into());
            }
            tell(app, &entry, format!("{head}approved. {reason}").trim_end()).await?;
            (Closed::Answered, "approved".into())
        }
        (_, Some(a)) => {
            let reply = reply_to(&entry, a)?;
            tell(app, &entry, &format!("{head}{reply}")).await?;
            (Closed::Answered, reply)
        }
        (Kind::Report, None) => (Closed::Dismissed, "done".into()),
        (Kind::Question, None) => {
            tell(app, &entry, &format!("{head}dismissed, no answer needed.")).await?;
            (Closed::Dismissed, "dismissed".into())
        }
    };
    let closed = app.events.close(entry, state, &said_line).map_err(|e| ApiError::new(500, "store", &e))?;
    Ok(Json(serde_json::to_value(closed).unwrap_or_default()))
}

/// A harness verb's answer without its `ok`.
async fn passed(app: &App, target: &Target, verb: &str, args: Value, wait_s: u64) -> Reply {
    let timeout = WORK_TIMEOUT + Duration::from_secs(wait_s);
    Ok(without_ok(conv::harness(app.fleet.as_ref(), target, verb, args, timeout).await?))
}

async fn work(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>) -> Reply {
    app.reader(&headers)?;
    passed(&app, &app.target(&node, &id)?, "work", json!({}), 0).await
}

/// The session a subagent route names, with an origin check for writes.
fn work_target(app: &App, headers: &HeaderMap, act: bool, (node, id, wid): &(String, String, String)) -> Result<Target, ApiError> {
    if act { app.own_page(headers)? } else { app.reader(headers)? };
    safe(wid, "_-:.", 128).then_some(()).ok_or_else(|| ApiError::new(400, "bad_id", "not a work id"))?;
    app.target(node, id)
}

async fn work_read(State(app): State<Arc<App>>, headers: HeaderMap, Path(path): Path<(String, String, String)>, Query(q): Query<ReadParams>) -> Reply {
    page(&app, &work_target(&app, &headers, false, &path)?, q, Some(path.2)).await
}

#[derive(Deserialize)]
struct OutputParams {
    after: Option<String>,
    wait_s: Option<u64>,
}

async fn work_output(State(app): State<Arc<App>>, headers: HeaderMap, Path(path): Path<(String, String, String)>, Query(q): Query<OutputParams>) -> Reply {
    let target = work_target(&app, &headers, false, &path)?;
    let wait_s = q.wait_s.unwrap_or(0).min(25);
    let mut args = json!({"id": path.2, "wait_s": wait_s});
    if let Some(after) = q.after {
        args["after"] = json!(after);
    }
    passed(&app, &target, "work_output", args, wait_s).await
}

async fn work_stop(State(app): State<Arc<App>>, headers: HeaderMap, Path(path): Path<(String, String, String)>, body: Bytes) -> Reply {
    let target = work_target(&app, &headers, true, &path)?;
    json_body::<Value>(&headers, &body)?;
    passed(&app, &target, "work_stop", json!({"id": path.2}), 0).await
}

/// Retire a session through reflection, which also wakes the sessions that wait on it. A seat's agent goes to sleep instead.
async fn retire(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    json_body::<Value>(&headers, &body)?;
    app.target(&node, &id)?;
    if let Some(seat) = app.seats.of(&app, &node, &id).await {
        app.seats.act(&app, "close", &seat, json!({"action": "sleep"}), "the seat did not sleep").await?;
        return Ok(Json(json!({"asleep": true})));
    }
    let args = json!({"to": {"id": id}, "confirm": true});
    app.run("reflection", "stop", args, &node, RETIRE_TIMEOUT, "the node did not retire the session").await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

/// Name a session, or the seat whose agent it is.
async fn rename(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    let Named { name } = json_body(&headers, &body)?;
    app.target(&node, &id)?;
    let name = name.trim();
    if let Some(seat) = app.seats.of(&app, &node, &id).await {
        return Ok(Json(app.seats.act(&app, "patch", &seat, json!({"action": "settings", "title": name}), "the seat kept its name").await?));
    }
    app.run("reflection", "rename", json!({"to": {"id": id}, "name": name}), &node, RENAME_TIMEOUT, "the session kept its name").await?;
    app.sessions.wake.notify_one();
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Portal {
    grant: Option<String>,
    next: Option<String>,
}

/// Alcor's way back: sign the browser in and go on to `next`, or say why not.
async fn portal(State(app): State<Arc<App>>, Query(q): Query<Portal>) -> Response {
    let next = q.next.as_deref().unwrap_or("/");
    match app.gate.sign_in(q.grant.as_deref().unwrap_or_default(), next) {
        Ok((cookie, path)) => {
            let mut res = Redirect::to(&path).into_response();
            if let Ok(value) = HeaderValue::from_str(&cookie) {
                res.headers_mut().insert(header::SET_COOKIE, value);
            }
            res
        }
        Err(why) => {
            let page = format!(
                "<!doctype html><meta charset=utf-8><title>Houston</title><body style=\"font-family:sans-serif;max-width:32em;margin:3em auto\"><h1>Houston could not sign you in</h1><p>{}.</p><p><a href=\"{}\">Sign in again</a></p>",
                escape(&why.to_string()),
                escape(&app.gate.sign_in_url(next))
            );
            (StatusCode::FORBIDDEN, Html(page)).into_response()
        }
    }
}

fn csp(settings: &Settings) -> String {
    format!(
        "default-src 'self'; frame-src 'self' {approver}; img-src 'self' blob: data:; style-src 'self' 'unsafe-inline'; connect-src 'self' wss://{host}; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        approver = settings.approver,
        host = settings.host
    )
}

/// The Host check, then the headers every answer carries.
async fn guard(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let host_ok = request.uri().path() == "/healthz" || request.headers().get(header::HOST).and_then(|h| h.to_str().ok()).is_some_and(|h| h.eq_ignore_ascii_case(&app.settings.host));
    let mut res = if host_ok { next.run(request).await } else { ApiError::new(421, "host", "this is not Houston's host").into_response() };
    let headers = res.headers_mut();
    // A route that serves a file puts a stricter policy of its own.
    if let Ok(value) = HeaderValue::from_str(&csp(&app.settings)) {
        headers.entry(header::CONTENT_SECURITY_POLICY).or_insert(value);
    }
    let fixed = [
        (header::REFERRER_POLICY, "no-referrer".to_string()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (HeaderName::from_static("permissions-policy"), format!("publickey-credentials-get=(self \"{}\"), microphone=(self)", app.settings.approver)),
    ];
    for (name, value) in fixed {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    }
    headers.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    res
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route(crate::gate::CALLBACK, get(portal))
        .route("/api/me", get(me))
        .route("/api/signout", post(sign_out))
        .route("/signed-out", get(|| async { Html(r#"<!doctype html><title>Houston</title><p>Signed out of Houston.</p><a href="/">Sign in</a>"#) }))
        // The page's service worker takes a shared picture before it gets here. Without the worker the page opens and says that the picture is lost.
        .route("/shared", any(|| async { Redirect::to("/?shared") }))
        .route("/api/sessions", get(sessions))
        .route("/api/tree", get(tree))
        .route("/api/join", get(join))
        .route("/api/models", get(models::models))
        .route("/api/accounts", get(facts::accounts))
        .route("/api/accounts/default", post(services::set_default))
        .route("/api/jobs", get(facts::jobs))
        .route("/api/settings", get(settings::read).post(settings::save))
        .route("/api/where/{id}", get(whereabouts))
        .route("/api/seats", get(seats::list))
        .route("/api/seats/send", post(seats::send))
        .route("/api/seats/rename", post(seats::rename))
        .route("/api/session/{node}/{id}/read", get(read))
        .route("/api/session/{node}/{id}/draft", get(draft).post(save_draft))
        .route("/api/session/{node}/{id}/send", post(send))
        .route("/api/session/{node}/{id}/interrupt", post(interrupt))
        .route("/api/session/{node}/{id}/take_back", post(take_back))
        .route("/api/session/{node}/{id}/retire", post(retire))
        .route("/api/session/{node}/{id}/rename", post(rename))
        .route("/api/events", get(events_list))
        .route("/api/events/refresh", post(events_refresh))
        .route("/api/event/{id}", get(event_get))
        .route("/api/event/{id}/answer", post(event_answer))
        .route("/api/event/{id}/dismiss", post(event_dismiss))
        .route("/api/session/{node}/{id}/plan", get(plan))
        .route("/api/session/{node}/{id}/plan_mode", post(plan_mode))
        .route("/api/session/{node}/{id}/work", get(work))
        .route("/api/session/{node}/{id}/work/{wid}/read", get(work_read))
        .route("/api/session/{node}/{id}/work/{wid}/output", get(work_output))
        .route("/api/session/{node}/{id}/work/{wid}/stop", post(work_stop))
        .route("/api/start", post(start::start))
        .route("/api/fleet", get(facts::fleet))
        .route("/api/history", get(facts::history))
        .route("/api/live", get(live::upgrade))
        .merge(files::routes())
        .merge(exhibits::routes())
        .merge(comments::routes())
        .route("/api/term/{node}", get(term::upgrade))
        .route("/api/term/{node}/shell", get(term::running).post(term::end_shell))
        .route("/api/voice", get(voice::upgrade))
        .fallback(web::serve)
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .merge(sites::routes(&app))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .layer(CompressionLayer::new().quality(CompressionLevel::Fastest))
        .with_state(app)
}

#[cfg(test)]
pub mod tests {
    use axum::body::{to_bytes, Body};
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    use super::*;
    use crate::fleet::tests::Fake;
    use crate::fleet::CallError;
    use crate::gate::tests::Rig;

    pub const HOST: &str = "houston.example.test";
    const CC: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";

    pub struct Site {
        pub app: Arc<App>,
        pub router: Router,
        pub fake: Arc<Fake>,
        pub signed_in: HeaderMap,
        pub state: tempfile::TempDir,
    }

    pub fn site() -> Site {
        site_of(Fake::new(&[("mizar", true)]))
    }

    pub fn site_of(fake: Arc<Fake>) -> Site {
        let rig = Rig::new();
        let signed_in = rig.signed_in("g1");
        let state = rig.dir;
        let fleet: Arc<dyn Fleet> = fake.clone();
        let app = Arc::new(App {
            settings: Settings { host: HOST.into(), port: 0, approver: "https://auth.example.test".into(), secretary_seat: "secretary/main".into(), support_seat: "awm/houston-support".into() },
            node: "mizar".into(),
            gate: rig.gate,
            sessions: Sessions::new(fleet.clone(), None),
            drafts: Drafts::new(state.path()),
            events: Arc::new(Events::open(state.path().join("events.json"))),
            tree: TreeCache::new(fleet.clone(), "mizar", state.path(), Box::new(|_, _| false)),
            web: Web::new(state.path(), None),
            live: Live::new(),
            prefs: Prefs::open(state.path().join("settings.json")).unwrap(),
            models: Default::default(),
            facts: Default::default(),
            expiry: crate::expiry::Expiry::open(state.path().join("sign-ins-seen.json")),
            seats: Default::default(),
            exhibits: Exhibits::open(state.path()),
            comments: Comments::open(state.path()),
            sites: Sites::new(state.path(), Box::new(|project, _| project == "secret")),
            fleet,
        });
        Site { router: router(app.clone()), app, fake, signed_in, state }
    }

    pub async fn ask(site: &Site, method: Method, uri: &str, headers: &HeaderMap, host: &str, body: &str) -> (StatusCode, HeaderMap, Value) {
        let mut request = Request::builder().method(method).uri(uri).header(header::HOST, host).body(Body::from(body.to_string())).unwrap();
        request.headers_mut().extend(headers.clone());
        let res = site.router.clone().oneshot(request).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, headers, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    pub fn json_headers(base: &HeaderMap) -> HeaderMap {
        let mut headers = base.clone();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers
    }

    #[tokio::test]
    async fn nothing_is_read_without_a_sign_in() {
        let site = site();
        let (status, headers, body) = ask(&site, Method::GET, "/api/me", &HeaderMap::new(), HOST, "").await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("signin")));
        assert!(headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("frame-src 'self' https://auth.example.test"));
        let mut page = HeaderMap::new();
        page.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
        let (status, headers, _) = ask(&site, Method::GET, "/", &page, HOST, "").await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert!(headers[header::LOCATION].to_str().unwrap().starts_with("https://auth.example.test/signin?next="));
        let (status, headers, _) = ask(&site, Method::POST, "/shared", &page, HOST, "a picture that no service worker took").await;
        assert_eq!((status, headers[header::LOCATION].to_str().unwrap()), (StatusCode::SEE_OTHER, "/?shared"));
        let web = site.state.path().join("web");
        std::fs::create_dir_all(web.join("v1")).unwrap();
        std::fs::write(web.join("current"), "v1").unwrap();
        for (name, wanted) in [("manifest.webmanifest", StatusCode::OK), ("icon-512.png", StatusCode::OK), ("app.js", StatusCode::UNAUTHORIZED)] {
            std::fs::write(web.join("v1").join(name), "{}").unwrap();
            assert_eq!(ask(&site, Method::GET, &format!("/{name}"), &HeaderMap::new(), HOST, "").await.0, wanted, "{name}");
        }
        let (status, _, me) = ask(&site, Method::GET, "/api/me", &site.signed_in, HOST, "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(me, json!({"subject": "tony", "signed_in_until": 1_086_400_000, "approver_origin": "https://auth.example.test"}));
    }

    #[tokio::test]
    async fn sign_out_requires_our_origin_and_revokes_the_cookie() {
        let site = site();
        let mut headers = json_headers(&site.signed_in);
        headers.remove(header::ORIGIN);
        assert_eq!(ask(&site, Method::POST, "/api/signout", &headers, HOST, "{}").await.0, StatusCode::FORBIDDEN);
        let (status, response, _) = ask(&site, Method::POST, "/api/signout", &json_headers(&site.signed_in), HOST, "{}").await;
        assert_eq!(status, StatusCode::OK);
        assert!(response[header::SET_COOKIE].to_str().unwrap().contains("Max-Age=0"));
        assert_eq!(response["clear-site-data"], "\"cache\"");
        assert_eq!(ask(&site, Method::GET, "/api/me", &site.signed_in, HOST, "").await.0, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn an_act_needs_sign_in_and_the_pages_own_origin() {
        let site = site();
        site.fake.say("mizar", "send", json!({"ok": true, "submitted": true, "confirmed": "record"}));
        let uri = format!("/api/session/mizar/{CC}/send");
        let say = r#"{"text": "hello"}"#;
        assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&HeaderMap::new()), HOST, say).await.0, StatusCode::UNAUTHORIZED);
        let (status, _, body) = ask(&site, Method::POST, &uri, &json_headers(&site.signed_in), HOST, say).await;
        assert_eq!((status, &body["confirmed"]), (StatusCode::OK, &json!(true)));
        let dictated = r#"{"text": "hello", "dictated": true}"#;
        assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&site.signed_in), HOST, dictated).await.0, StatusCode::OK);
        let sent: Vec<Value> = site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == "send").map(|c| c.3["text"].clone()).collect();
        assert_eq!(sent, [json!("hello"), json!(notes::write("hello", &[Note::Dictated]))]);
        site.fake.say("mizar", "take_back", json!({"ok": true, "texts": sent}));
        let (_, _, back) = ask(&site, Method::POST, &format!("/api/session/mizar/{CC}/take_back"), &json_headers(&site.signed_in), HOST, "{}").await;
        assert_eq!(back, json!({"texts": ["hello", "hello"]}));
        let mut foreign = json_headers(&site.signed_in);
        foreign.insert(header::ORIGIN, HeaderValue::from_static("https://evil.test"));
        assert_eq!(ask(&site, Method::POST, &uri, &foreign, HOST, say).await.0, StatusCode::FORBIDDEN);
        assert_eq!(ask(&site, Method::POST, &uri, &site.signed_in, HOST, say).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(ask(&site, Method::POST, "/api/session/elsewhere/x/send", &json_headers(&site.signed_in), HOST, say).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_rename_names_the_session_on_its_node_or_the_seat_whose_agent_it_is() {
        let site = site();
        let (uri, headers) = (format!("/api/session/mizar/{CC}/rename"), json_headers(&site.signed_in));
        site.fake.say("mizar", "rename", json!({"ok": true}));
        site.fake.say("mizar", "patch", json!({"ok": true}));
        let named = |site: &Site, verb: &str| site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == verb).map(|c| c.3.clone()).collect::<Vec<_>>();
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, r#"{"name": " hands "}"#).await.0, StatusCode::OK);
        assert_eq!(named(&site, "rename"), [json!({"to": {"id": CC}, "name": "hands"})]);
        site.fake.say("mizar", "rename", json!({"ok": false, "reason": "name must be short"}));
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, r#"{"name": "-"}"#).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&HeaderMap::new()), HOST, r#"{"name": "x"}"#).await.0, StatusCode::UNAUTHORIZED);
        let site = super::tests::site();
        site.fake.say("mizar", "patch", json!({"ok": true}));
        site.fake.say("mizar", "list", json!({"ok": true, "channels": [{"name": "secretary/main", "node": "mizar", "session_id": CC}]}));
        assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&site.signed_in), HOST, r#"{"name": "Sam"}"#).await.0, StatusCode::OK);
        assert_eq!((named(&site, "rename").len(), &named(&site, "patch")[0]["title"]), (0, &json!("Sam")));
    }

    #[tokio::test]
    async fn a_retire_stops_the_session_on_its_node_and_gives_a_refusals_reason() {
        let site = site();
        let uri = format!("/api/session/mizar/{CC}/retire");
        site.fake.say("mizar", "stop", json!({"ok": true, "session_id": CC}));
        assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&site.signed_in), HOST, "{}").await.0, StatusCode::OK);
        assert_eq!(site.fake.calls.lock().unwrap().last().unwrap().3, json!({"to": {"id": CC}, "confirm": true}));
        site.fake.say("mizar", "stop", json!({"ok": false, "reason": "no such session"}));
        let (status, _, body) = ask(&site, Method::POST, &uri, &json_headers(&site.signed_in), HOST, "{}").await;
        assert_eq!((status, body["detail"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("no such session")));
    }

    #[tokio::test]
    async fn a_seats_agent_is_written_to_and_slept_through_its_seat_and_never_resumed() {
        let site = site();
        let headers = json_headers(&site.signed_in);
        let seat = json!({"name": "secretary/main", "node": "mizar", "state": "asleep", "session_id": null, "last_session": CC});
        site.fake.say("mizar", "list", json!({"ok": true, "channels": [seat], "sessions": [{"session_id": CC, "alive": false}]}));
        site.fake.say("mizar", "post", json!({"ok": true, "sent": 4}));
        site.fake.say("mizar", "close", json!({"ok": true, "asleep": true}));
        site.app.sessions.refresh().await;
        let of = |what: &str| format!("/api/session/mizar/{CC}/{what}");
        assert_eq!(ask(&site, Method::POST, &of("send"), &headers, HOST, r#"{"text": "hello"}"#).await.2["submitted"], json!(true));
        let e = event(&site, Kind::Question, &["a"]);
        assert_eq!(ask(&site, Method::POST, &format!("/api/event/{}/answer", e.id), &headers, HOST, r#"{"option": "a"}"#).await.0, StatusCode::OK);
        assert_eq!(ask(&site, Method::POST, &of("retire"), &headers, HOST, "{}").await.2, json!({"asleep": true}));
        let calls: Vec<(String, Value)> = site.fake.calls.lock().unwrap().iter().filter(|c| c.1 == "channel" && c.2 != "list").map(|c| (c.2.clone(), c.3.clone())).collect();
        assert_eq!(calls, [
            ("post".into(), json!({"kind": "seat", "name": "secretary/main", "text": "hello"})),
            ("post".into(), json!({"kind": "seat", "name": "secretary/main", "text": format!("Answer to \"Which?\" ({}): a", e.id)})),
            ("close".into(), json!({"kind": "seat", "name": "secretary/main", "action": "sleep"})),
        ]);
        assert!(site.fake.calls.lock().unwrap().iter().all(|c| !["resume", "send", "stop"].contains(&c.2.as_str())), "no harness or reflection call");
    }

    fn event(site: &Site, kind: Kind, options: &[&str]) -> Entry {
        let new = events::New { kind, node: "mizar".into(), session: CC.into(), name: String::new(), title: "Which?".into(), text: "t".into(), options: options.iter().map(|o| o.to_string()).collect(), path: None };
        site.app.events.add(new).unwrap()
    }

    #[tokio::test]
    async fn drafts_survive_restart_and_only_the_sent_revision_is_cleared() {
        let site = site();
        let uri = format!("/api/session/mizar/{CC}/draft");
        let send = format!("/api/session/mizar/{CC}/send");
        let headers = json_headers(&site.signed_in);
        let mut foreign = headers.clone();
        foreign.remove(header::ORIGIN);
        let first = r#"{"text":" hello ","version":0}"#;
        assert_eq!(ask(&site, Method::GET, &uri, &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(&site, Method::POST, &uri, &foreign, HOST, first).await.0, StatusCode::FORBIDDEN);
        assert_eq!(ask(&site, Method::GET, &uri, &headers, HOST, "").await.2, json!({"text":"","version":0}));
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, first).await.2, json!({"text":" hello ","version":1}));
        let store = Drafts::new(site.state.path());
        let target = site.app.target("mizar", CC).unwrap();
        assert_eq!(store.read(&target).await.unwrap().text, " hello ");
        let mut other = target.clone();
        other.node = "other".into();
        assert_eq!(store.read(&other).await.unwrap().text, "");
        let say = r#"{"text":"hello","draft_version":1}"#;
        site.fake.script("mizar", "send", vec![Err(CallError::Failed("down".into())), Ok(json!({"ok":true})), Ok(json!({"ok":true}))]);
        assert_eq!(ask(&site, Method::POST, &send, &headers, HOST, say).await.0, StatusCode::BAD_GATEWAY);
        assert_eq!(store.read(&target).await.unwrap().text, " hello ");
        let second = r#"{"text":"another","version":1}"#;
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, second).await.2["version"], 2);
        assert_eq!(ask(&site, Method::POST, &send, &headers, HOST, say).await.0, StatusCode::OK);
        assert_eq!(store.read(&target).await.unwrap().text, "another");
        let say = r#"{"text":"another","draft_version":2}"#;
        assert_eq!(ask(&site, Method::POST, &send, &headers, HOST, say).await.2["draft_version"], 3);
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, first).await.0, StatusCode::CONFLICT);
        assert_eq!(ask(&site, Method::GET, &uri, &headers, HOST, "").await.2, json!({"text":"","version":3}));
    }

    #[tokio::test]
    async fn event_and_work_changes_require_sign_in_and_origin() {
        let site = site();
        let e = event(&site, Kind::Question, &["a"]);
        let acts = [format!("/api/event/{}/answer", e.id), format!("/api/event/{}/dismiss", e.id), format!("/api/session/mizar/{CC}/work/w1/stop"), format!("/api/session/mizar/{CC}/retire")];
        for uri in &acts {
            let (status, _, body) = ask(&site, Method::POST, uri, &json_headers(&HeaderMap::new()), HOST, r#"{"text": "x"}"#).await;
            assert_eq!((status, body["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("signin")), "{uri}");
            let mut foreign = json_headers(&site.signed_in);
            foreign.insert(header::ORIGIN, HeaderValue::from_static("https://evil.test"));
            assert_eq!(ask(&site, Method::POST, uri, &foreign, HOST, "{}").await.0, StatusCode::FORBIDDEN, "{uri}");
        }
        assert!(site.app.events.find_open(&e.id).is_some(), "nothing closed");
        let (status, _, _) = ask(&site, Method::POST, "/api/events/refresh", &json_headers(&site.signed_in), HOST, "{}").await;
        assert_eq!(status, StatusCode::OK);
        for uri in ["/api/events".to_string(), format!("/api/event/{}", e.id)] {
            assert_eq!(ask(&site, Method::GET, &uri, &site.signed_in, HOST, "").await.0, StatusCode::OK, "{uri}");
        }
        assert_eq!(ask(&site, Method::GET, "/api/events", &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(&site, Method::GET, &format!("/api/session/mizar/{CC}/work"), &site.signed_in, HOST, "").await.0, StatusCode::NOT_IMPLEMENTED, "a harness without work");
    }

    #[tokio::test]
    async fn an_answer_reaches_the_session_and_closes_the_entry_once() {
        let site = site();
        let e = event(&site, Kind::Question, &["a", "b"]);
        let uri = format!("/api/event/{}/answer", e.id);
        let headers = json_headers(&site.signed_in);
        site.fake.script("mizar", "send", vec![Err(CallError::Failed("down".into())), Ok(json!({"ok": true, "submitted": true, "confirmed": "record"}))]);
        let (status, _, _) = ask(&site, Method::POST, &uri, &headers, HOST, r#"{"option": "a"}"#).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(site.app.events.find_open(&e.id).is_some(), "a message that did not go leaves the entry open");
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, r#"{"option": "zzz"}"#).await.0, StatusCode::BAD_REQUEST);
        let held = site.app.events.claim(&e.id).unwrap();
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, r#"{"option": "a"}"#).await.0, StatusCode::CONFLICT, "one answer at a time");
        drop(held);
        let (status, _, body) = ask(&site, Method::POST, &uri, &headers, HOST, r#"{"option": "b"}"#).await;
        assert_eq!((status, body["state"].as_str(), body["answer"].as_str()), (StatusCode::OK, Some("answered"), Some("b")));
        let sent: Vec<Value> = site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == "send").map(|c| c.3["text"].clone()).collect();
        assert_eq!(sent.last().unwrap(), &json!(format!("Answer to \"Which?\" ({}): b", e.id)));
        let (status, _, body) = ask(&site, Method::POST, &uri, &headers, HOST, r#"{"option": "a"}"#).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::CONFLICT, Some("closed")));
        assert_eq!(ask(&site, Method::POST, "/api/event/nope/answer", &headers, HOST, r#"{"text": "x"}"#).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn an_ended_session_is_found_on_the_node_that_holds_its_chat() {
        let site = site();
        let uri = format!("/api/where/{CC}");
        site.fake.say("mizar", "read", json!({"ok": false, "error": "no session on this node has the id"}));
        assert_eq!(ask(&site, Method::GET, &uri, &site.signed_in, HOST, "").await.0, StatusCode::NOT_FOUND);
        site.fake.say("mizar", "read", json!({"ok": true, "items": []}));
        let (status, _, body) = ask(&site, Method::GET, &uri, &site.signed_in, HOST, "").await;
        assert_eq!((status, body), (StatusCode::OK, json!({"node": "mizar"})));
    }

    #[tokio::test]
    async fn a_stopped_session_is_resumed_with_the_answer_as_its_prompt() {
        let site = site();
        site.fake.say("mizar", "list", json!({"ok": true, "sessions": [{"session_id": CC, "alive": false, "state": "idle"}]}));
        site.fake.say("mizar", "resume", json!({"ok": true}));
        site.app.sessions.refresh().await;
        let e = event(&site, Kind::Report, &[]);
        let uri = format!("/api/event/{}/answer", e.id);
        let (status, _, body) = ask(&site, Method::POST, &uri, &json_headers(&site.signed_in), HOST, r#"{"text": "go on"}"#).await;
        assert_eq!((status, body["state"].as_str()), (StatusCode::OK, Some("answered")));
        let calls = site.fake.calls.lock().unwrap();
        let verbs: Vec<&str> = calls.iter().map(|c| c.2.as_str()).filter(|v| *v != "list").collect();
        assert_eq!(verbs, ["resume"], "no send to a stopped session");
        assert!(calls.last().unwrap().3["prompt"].as_str().unwrap().starts_with(&format!("Answer to \"Which?\" ({}): ", e.id)));
        drop(calls);
        site.fake.say("mizar", "list", json!({"ok": true, "sessions": []}));
        site.app.sessions.refresh().await;
        let uri = format!("/api/session/mizar/{CC}/send");
        assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&site.signed_in), HOST, r#"{"text": "back to work"}"#).await.0, StatusCode::OK);
        let last = site.fake.calls.lock().unwrap().last().unwrap().clone();
        assert_eq!((last.2.as_str(), &last.3["prompt"]), ("resume", &json!("back to work")), "a retired session that its node lists no more");
    }

    #[tokio::test]
    async fn a_review_stays_open_until_it_is_approved_and_done_on_a_report_says_nothing() {
        let site = site();
        let headers = json_headers(&site.signed_in);
        site.fake.say("mizar", "send", json!({"ok": true, "submitted": true, "confirmed": "record"}));
        let on = |what: &str, id: &str| format!("/api/event/{id}/{what}");
        let report = event(&site, Kind::Report, &[]);
        let (status, _, body) = ask(&site, Method::POST, &on("dismiss", &report.id), &headers, HOST, "{}").await;
        assert_eq!((status, body["state"].as_str()), (StatusCode::OK, Some("dismissed")));
        assert!(site.fake.calls.lock().unwrap().is_empty(), "Done is not a message");
        let review = event(&site, Kind::Review, &[]);
        assert_eq!(ask(&site, Method::POST, &on("dismiss", &review.id), &headers, HOST, "{}").await.0, StatusCode::CONFLICT);
        let stale = ask(&site, Method::POST, &on("answer", &review.id), &headers, HOST, r#"{"approve": true, "version": "old"}"#).await;
        assert_eq!((stale.0, stale.2["error"].as_str()), (StatusCode::CONFLICT, Some("changed")));
        for (said, state) in [(json!({"text": "shorter"}), "open"), (json!({"approve": true, "version": review.version}), "answered")] {
            let (status, _, body) = ask(&site, Method::POST, &on("answer", &review.id), &headers, HOST, &said.to_string()).await;
            assert_eq!((status, body["state"].as_str()), (StatusCode::OK, Some(state)));
        }
        let sent: Vec<Value> = site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == "send").map(|c| c.3["text"].clone()).collect();
        assert_eq!(sent, [json!(format!("Answer to \"Which?\" ({}): not approved yet. shorter", review.id)), json!(format!("Answer to \"Which?\" ({}): approved.", review.id))]);
    }

    #[tokio::test]
    async fn only_the_approve_click_approves_a_plan_and_a_chat_message_rejects_it() {
        let site = site();
        let plan = |state: &str, version: &str| json!({"ok": true, "plan_mode": state == "proposed", "plan": {"at": 5, "text": "# Do it", "path": null, "state": state, "version": version}});
        site.fake.say("mizar", "list", json!({"ok": true, "sessions": [{"session_id": CC, "state": "blocked", "plan_mode": true}]}));
        site.fake.say("mizar", "plan", plan("proposed", "v2"));
        site.fake.say("alcor", "open_requests", json!({"ok": true, "requests": [{"request_id": "qab", "type": "window", "reason": "gate", "session_id": CC, "session_node": "mizar", "asked_at": 1.0, "modal_url": "https://a.test/modal/approve/qab"}]}));
        site.app.sessions.refresh().await;
        site.app.events.refresh_approvals(site.fake.as_ref()).await;
        let headers = json_headers(&site.signed_in);
        let of = |what: &str| format!("/api/session/mizar/{CC}/{what}");
        let on = |what: &str, id: &str| format!("/api/event/{id}/{what}");
        let (_, _, opened) = ask(&site, Method::GET, &of("plan"), &site.signed_in, HOST, "").await;
        assert_eq!((&opened["plan_mode"], &opened["entry"]["waiting"], &opened["entry"]["version"]), (&json!(true), &json!(true), &json!("v2")));
        let id = opened["entry"]["id"].as_str().unwrap().to_string();

        assert_eq!(ask(&site, Method::POST, &on("dismiss", &id), &headers, HOST, "{}").await.0, StatusCode::CONFLICT);
        assert_eq!(ask(&site, Method::POST, &on("answer", "qab"), &headers, HOST, r#"{"approve": true}"#).await.0, StatusCode::CONFLICT);
        assert_eq!(ask(&site, Method::POST, &on("dismiss", "qab"), &headers, HOST, "{}").await.0, StatusCode::CONFLICT);
        assert_eq!(ask(&site, Method::POST, &on("answer", &id), &headers, HOST, r#"{"approve": false}"#).await.0, StatusCode::BAD_REQUEST, "a rejection needs its reason");

        site.fake.script("mizar", "plan_answer", vec![Ok(json!({"ok": true, "answered": true})), Ok(json!({"ok": false, "code": "changed", "error": "e"})), Ok(json!({"ok": true, "answered": true}))]);
        let (status, _, said) = ask(&site, Method::POST, &of("send"), &headers, HOST, r#"{"text": "yes, go", "dictated": true}"#).await;
        assert_eq!((status, &said["feedback"]), (StatusCode::OK, &json!(true)));
        let (status, _, body) = ask(&site, Method::POST, &on("answer", &id), &headers, HOST, r#"{"approve": true, "version": "v1"}"#).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::CONFLICT, Some("changed")));
        assert!(site.app.events.find_open(&id).is_some());
        site.fake.say("mizar", "plan", plan("approved", "v2"));
        let (status, _, body) = ask(&site, Method::POST, &on("answer", &id), &headers, HOST, r#"{"approve": true, "version": "v2"}"#).await;
        assert_eq!((status, body["state"].as_str(), body["answer"].as_str()), (StatusCode::OK, Some("answered"), Some("approved")));

        let calls = site.fake.calls.lock().unwrap().clone();
        let answers: Vec<Value> = calls.iter().filter(|c| c.2 == "plan_answer").map(|c| c.3.clone()).collect();
        assert_eq!(answers[0], json!({"approve": false, "reason": notes::write("yes, go", &[Note::Dictated]), "session_id": CC}), "a message never approves");
        assert_eq!(answers[2], json!({"version": "v2", "approve": true, "reason": "", "session_id": CC}));
        assert!(calls.iter().all(|c| c.2 != "send"), "a plan answer is not a chat message");
    }

    #[tokio::test]
    async fn a_message_in_plan_mode_with_nothing_proposed_is_a_message_and_the_switch_reaches_the_harness() {
        let site = site();
        let headers = json_headers(&site.signed_in);
        site.fake.say("mizar", "list", json!({"ok": true, "sessions": [{"session_id": CC, "state": "idle", "plan_mode": true}]}));
        site.fake.say("mizar", "plan_answer", json!({"ok": false, "code": "not_proposed", "error": "e"}));
        site.fake.say("mizar", "send", json!({"ok": true, "submitted": true, "confirmed": "record"}));
        site.fake.say("mizar", "plan_mode", json!({"ok": true, "plan_mode": false}));
        site.app.sessions.refresh().await;
        assert_eq!(ask(&site, Method::POST, &format!("/api/session/mizar/{CC}/send"), &headers, HOST, r#"{"text": "hi"}"#).await.0, StatusCode::OK);
        assert_eq!(site.fake.calls.lock().unwrap().last().unwrap().2, "send");
        let uri = format!("/api/session/mizar/{CC}/plan_mode");
        assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&HeaderMap::new()), HOST, r#"{"on": false}"#).await.0, StatusCode::UNAUTHORIZED);
        let (status, _, body) = ask(&site, Method::POST, &uri, &headers, HOST, r#"{"on": false}"#).await;
        assert_eq!((status, body), (StatusCode::OK, json!({"plan_mode": false})));
    }

    #[tokio::test]
    async fn a_large_answer_is_compressed_for_a_browser_that_takes_it() {
        let site = site();
        site.fake.say("alcor", "fleet", json!({"nodes": vec!["the same again"; 500]}));
        let mut headers = site.signed_in.clone();
        headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        headers.insert(header::HOST, HeaderValue::from_static(HOST));
        let mut request = Request::builder().uri("/api/fleet").body(Body::empty()).unwrap();
        *request.headers_mut() = headers;
        let res = site.router.clone().oneshot(request).await.unwrap();
        assert_eq!(res.headers()[header::CONTENT_ENCODING], "gzip");
        assert!(to_bytes(res.into_body(), 1 << 20).await.unwrap().len() < 1000);
    }

    #[tokio::test]
    async fn another_host_is_refused_but_the_health_check_answers() {
        let site = site();
        assert_eq!(ask(&site, Method::GET, "/api/me", &site.signed_in, "evil.test", "").await.0, StatusCode::MISDIRECTED_REQUEST);
        assert_eq!(ask(&site, Method::GET, "/healthz", &HeaderMap::new(), "127.0.0.1:12230", "").await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn no_path_leaves_the_page_folder() {
        let site = site();
        for path in ["/../secret", "/%2e%2e/secret", "/assets/../../secret", "/.hidden"] {
            assert_eq!(ask(&site, Method::GET, path, &site.signed_in, HOST, "").await.0, StatusCode::NOT_FOUND, "{path}");
        }
    }
}
