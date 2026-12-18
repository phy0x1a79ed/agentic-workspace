//! Houston's routes (docs/harness-chat/API.md), the Host check and the headers on every answer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::conv::{self, ReadQuery, Target};
use crate::events::{self, Entry, Events, Kind, State as Closed};
use crate::files;
use crate::fleet::Fleet;
use crate::gate::{Browser, Gate, Lock, Refusal};
use crate::live::{self, Live};
use crate::machines;
use crate::voice;
use crate::sessions::{platform_of, RunState, Sessions};
use crate::term;
use crate::tree::TreeCache;
use crate::web::{self, Web};

const BODY_LIMIT: usize = 256 * 1024;
const FRESH: Duration = Duration::from_secs(3);
const MODELS_TIMEOUT: Duration = Duration::from_secs(20);
/// Past this, an answer is served and read again behind it.
const MODELS_FRESH: Duration = Duration::from_secs(60);
/// Past this, the form waits for a new answer.
const MODELS_KEEP: Duration = Duration::from_secs(6 * 3600);
const WORK_TIMEOUT: Duration = Duration::from_secs(30);
const START_TIMEOUT: Duration = Duration::from_secs(120);
const DAYS_DEFAULT: u32 = 30;
const DAYS_MAX: u32 = 365;
const SUBJECT: &str = "tony";

pub struct Settings {
    pub host: String,
    pub port: u16,
    /// alcor's approver, `https://auth…`.
    pub approver: String,
}

pub struct App {
    pub settings: Settings,
    /// This node's name.
    pub node: String,
    pub gate: Gate,
    pub fleet: Arc<dyn Fleet>,
    pub sessions: Sessions,
    pub events: Arc<Events>,
    pub tree: Arc<TreeCache>,
    pub web: Web,
    pub live: Live,
    /// Each node's last `models` answer.
    pub models: Mutex<HashMap<String, (Instant, Value)>>,
}

/// An error answer, `{error, detail}`.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    body: Value,
}

impl ApiError {
    pub fn new(status: u16, code: &str, detail: &str) -> ApiError {
        ApiError { status, body: json!({"error": code, "detail": detail}) }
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

pub fn lock_json(lock: Lock) -> Value {
    json!({"open": lock.open, "until": lock.until.map(ms)})
}

impl App {
    pub fn refuse(&self, refusal: Refusal) -> ApiError {
        let detail = refusal.to_string();
        match refusal {
            Refusal::SignIn => ApiError::new(401, "signin", &detail).with("url", json!(self.gate.sign_in_url("/"))),
            Refusal::Locked => ApiError::new(423, "locked", &detail),
            Refusal::Origin => ApiError::new(403, "origin", &detail),
            Refusal::Grant(_) => ApiError::new(403, "grant", &detail),
        }
    }

    pub fn reader(&self, headers: &HeaderMap) -> Result<Browser, ApiError> {
        self.gate.may_read(headers).map_err(|r| self.refuse(r))
    }

    /// A POST that changes no session: from the page, not yet locked.
    fn own_page(&self, headers: &HeaderMap) -> Result<Browser, ApiError> {
        self.gate.own_page(headers).map_err(|r| self.refuse(r))
    }

    /// An act: the lock must be open. It moves the lock's end, so the sockets hear of it.
    pub fn actor(&self, headers: &HeaderMap) -> Result<Browser, ApiError> {
        let browser = self.gate.may_act(headers).map_err(|r| self.refuse(r))?;
        self.live.locks_changed();
        Ok(browser)
    }

    pub fn target(&self, node: &str, id: &str) -> Result<Target, ApiError> {
        Target::new(&self.sessions.known_nodes(), node, id)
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
    Ok(Json(json!({"subject": SUBJECT, "signed_in_until": ms(browser.until), "lock": lock_json(app.gate.lock_of(&browser)), "unlock_url": app.gate.unlock_url(&browser)})))
}

#[derive(Deserialize)]
struct Grant {
    grant: String,
}

async fn unlock(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Reply {
    let browser = app.own_page(&headers)?;
    let Grant { grant } = json_body(&headers, &body)?;
    let lock = app.gate.unlock(&browser, &grant).map_err(|r| app.refuse(r))?;
    app.live.locks_changed();
    Ok(Json(json!({"lock": lock_json(lock)})))
}

async fn lock(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Reply {
    let browser = app.own_page(&headers)?;
    json_body::<Value>(&headers, &body)?;
    let lock = app.gate.close_lock(&browser);
    app.live.locks_changed();
    Ok(Json(json!({"lock": lock_json(lock)})))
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
struct ModelsQuery {
    node: Option<String>,
}

/// A node's models and allowances, kept for the next form. A cold read takes seconds: the node
/// starts a `claude` process for the allowance.
async fn read_models(app: &App, node: &str) -> Result<Value, ApiError> {
    let answer = app.fleet.call("reflection", "models", json!({}), node, MODELS_TIMEOUT).await.map_err(|e| ApiError::new(502, "node", &e.to_string()))?;
    if answer.get("ok") == Some(&Value::Bool(false)) {
        return Err(ApiError::new(502, "node", "that node's models are not available"));
    }
    app.models.lock().unwrap_or_else(|e| e.into_inner()).insert(node.into(), (Instant::now(), answer.clone()));
    Ok(answer)
}

async fn models(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<ModelsQuery>) -> Reply {
    app.reader(&headers)?;
    let node = q.node.unwrap_or_else(|| app.node.clone());
    app.known_node(&node)?;
    let held = app.models.lock().unwrap_or_else(|e| e.into_inner()).get(&node).cloned();
    let mut answer = match held {
        Some((at, answer)) if at.elapsed() < MODELS_KEEP => {
            if at.elapsed() > MODELS_FRESH {
                let (app, node) = (app.clone(), node.clone());
                tokio::spawn(async move { read_models(&app, &node).await });
            }
            answer
        }
        _ => read_models(&app, &node).await?,
    };
    answer["nodes"] = json!(app.sessions.known_nodes());
    Ok(Json(answer))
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

#[derive(Deserialize)]
struct Say {
    text: String,
}

async fn send(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Reply {
    app.actor(&headers)?;
    let Say { text } = json_body(&headers, &body)?;
    if text.trim().is_empty() {
        return Err(ApiError::new(400, "empty", "there is nothing to send"));
    }
    let target = app.target(&node, &id)?;
    Ok(Json(conv::send(app.fleet.as_ref(), &target, &text).await?))
}

async fn interrupt(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Reply {
    app.actor(&headers)?;
    json_body::<Value>(&headers, &body)?;
    let target = app.target(&node, &id)?;
    Ok(Json(conv::interrupt(app.fleet.as_ref(), &target).await?))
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
}

fn said(text: &Option<String>) -> Option<&str> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

/// Put `message` into the session: `send`, or `resume` with it as the prompt when the session has stopped.
async fn tell(app: &App, entry: &Entry, message: &str) -> Result<(), ApiError> {
    let target = app.target(&entry.node, &entry.session)?;
    let stopped = app.sessions.snapshot().sessions.iter().any(|s| s.node == entry.node && s.id == entry.session && s.state == RunState::Stopped);
    if stopped {
        return Ok(conv::resume(app.fleet.as_ref(), &target, message).await?);
    }
    match conv::send(app.fleet.as_ref(), &target, message).await? {
        sent if sent["submitted"] == json!(true) => Ok(()),
        _ => Err(ApiError::new(502, "not_sent", "the session did not take the message")),
    }
}

/// What a plan's harness is told, and the line kept as the answer.
async fn answer_plan(app: &App, entry: &Entry, harness_id: &str, a: &EventAnswer) -> Result<String, ApiError> {
    let approve = a.approve.ok_or_else(|| ApiError::new(400, "bad_answer", "a plan takes approve"))?;
    let reason = said(&a.text).unwrap_or_default();
    if !approve && reason.is_empty() {
        return Err(ApiError::new(400, "bad_answer", "rejecting a plan needs a reason"));
    }
    let target = app.target(&entry.node, &entry.session)?;
    let args = json!({"id": harness_id, "approve": approve, "reason": reason});
    let done = conv::harness(app.fleet.as_ref(), &target, "plan_answer", args, WORK_TIMEOUT).await?;
    if done["answered"] != json!(true) {
        return Err(ApiError::new(422, "refused", "the harness did not take the answer"));
    }
    Ok(if approve { "approved".into() } else { reason.into() })
}

fn reply_to(entry: &Entry, a: &EventAnswer) -> Result<String, ApiError> {
    let bad = |why: &str| ApiError::new(400, "bad_answer", why);
    let picked = a.option.as_deref().map(|o| entry.options.iter().any(|x| x == o).then_some(o).ok_or_else(|| bad("that is not one of the options"))).transpose()?;
    picked.or(said(&a.text)).map(str::to_string).ok_or_else(|| bad("an answer needs an option or text"))
}

async fn event_answer(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>, body: Bytes) -> Reply {
    app.actor(&headers)?;
    let a: EventAnswer = json_body(&headers, &body)?;
    close_event(&app, &id, Some(a)).await
}

async fn event_dismiss(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>, body: Bytes) -> Reply {
    app.actor(&headers)?;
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
    let (state, said_line) = match (entry.kind, &answer, entry.harness_id.as_deref()) {
        (Kind::Approval, _, _) if answer.is_some() => return Err(ApiError::new(409, "cannot_answer", "an approval takes the passkey tap in alcor's frame")),
        (Kind::Approval | Kind::Plan, None, _) => return Err(ApiError::new(409, "cannot_dismiss", "the agent waits for this one")),
        (Kind::Plan, Some(a), Some(hid)) => (Closed::Answered, answer_plan(app, &entry, hid, a).await?),
        (_, Some(a), _) => {
            let reply = reply_to(&entry, a)?;
            tell(app, &entry, &format!("Answer to \"{}\" ({}): {reply}", entry.title, entry.id)).await?;
            (Closed::Answered, reply)
        }
        (_, None, _) => {
            tell(app, &entry, &format!("Answer to \"{}\" ({}): dismissed, no answer needed.", entry.title, entry.id)).await?;
            (Closed::Dismissed, "dismissed".into())
        }
    };
    let closed = app.events.close(entry, state, &said_line).map_err(|e| ApiError::new(500, "store", &e))?;
    Ok(Json(serde_json::to_value(closed).unwrap_or_default()))
}

/// Not empty, within `max` bytes, and only letters, digits and the bytes of `extra`.
fn safe(text: &str, extra: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.bytes().all(|b| b.is_ascii_alphanumeric() || extra.as_bytes().contains(&b))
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

/// The session a subagent route names, after the sign-in, or after the lock when `act`.
fn work_target(app: &App, headers: &HeaderMap, act: bool, (node, id, wid): &(String, String, String)) -> Result<Target, ApiError> {
    if act { app.actor(headers)? } else { app.reader(headers)? };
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

#[derive(Deserialize)]
struct Start {
    node: String,
    platform: String,
    model: String,
    /// Empty for a model that takes no effort level.
    #[serde(default)]
    effort: String,
}

async fn start(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Reply {
    app.actor(&headers)?;
    let Start { node, platform, model, effort } = json_body(&headers, &body)?;
    app.known_node(&node)?;
    if !["cc", "cx", "ds"].contains(&platform.as_str()) || !safe(&model, "._:/-", 64) || !(effort.is_empty() || safe(&effort, "._:/-", 64)) {
        return Err(ApiError::new(400, "bad_start", "platform, model or effort is not one `models` offers"));
    }
    let name = format!("agent {:06x}", rand::random::<u32>() & 0xff_ffff);
    // Only Claude Code has Remote Control, and a harness refuses a start with an option it does not know.
    let args = json!({"platform": platform, "model": model, "effort": effort, "name": name, "remote_control": platform == "cc", "suggest": true, "pin": true,
                      "brief": false, "started_by": "Tony from Houston"});
    let done = app.fleet.call("reflection", "start_other", args, &node, START_TIMEOUT).await.map_err(|e| ApiError::new(502, "node", &e.to_string()))?;
    let text = |key: &str| done.get(key).and_then(Value::as_str);
    let refused = done.get("ok") == Some(&Value::Bool(false));
    match (refused, text("session_id")) {
        (false, Some(id)) if platform_of(id).is_some() => Ok(Json(json!({"node": node, "session_id": id, "name": text("name").unwrap_or(&name)}))),
        _ => Err(ApiError::new(422, "refused", text("reason").or(text("error")).unwrap_or("the node did not start a session"))),
    }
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
        "default-src 'self'; frame-src {approver}; img-src 'self' blob: data:; style-src 'self' 'unsafe-inline'; connect-src 'self' wss://{host}; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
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
        .route("/api/unlock", post(unlock))
        .route("/api/lock", post(lock))
        .route("/api/sessions", get(sessions))
        .route("/api/tree", get(tree))
        .route("/api/models", get(models))
        .route("/api/session/{node}/{id}/read", get(read))
        .route("/api/session/{node}/{id}/send", post(send))
        .route("/api/session/{node}/{id}/interrupt", post(interrupt))
        .route("/api/events", get(events_list))
        .route("/api/events/refresh", post(events_refresh))
        .route("/api/event/{id}", get(event_get))
        .route("/api/event/{id}/answer", post(event_answer))
        .route("/api/event/{id}/dismiss", post(event_dismiss))
        .route("/api/session/{node}/{id}/work", get(work))
        .route("/api/session/{node}/{id}/work/{wid}/read", get(work_read))
        .route("/api/session/{node}/{id}/work/{wid}/output", get(work_output))
        .route("/api/session/{node}/{id}/work/{wid}/stop", post(work_stop))
        .route("/api/start", post(start))
        .route("/api/machines", get(machines::machines))
        .route("/api/fleet", get(machines::fleet))
        .route("/api/live", get(live::upgrade))
        .merge(files::routes())
        .route("/api/term/{node}", get(term::upgrade))
        .route("/api/voice", get(voice::upgrade))
        .fallback(web::serve)
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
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
        pub unlocked: HeaderMap,
        pub locked: HeaderMap,
        _state: tempfile::TempDir,
    }

    pub fn site() -> Site {
        let rig = Rig::new();
        let (unlocked, locked) = (rig.signed_in("g1"), rig.signed_in("g2"));
        rig.unlock("g3", &unlocked).unwrap();
        let fake = Fake::new(&[("mizar", true)]);
        let state = tempfile::tempdir().unwrap();
        let fleet: Arc<dyn Fleet> = fake.clone();
        let app = Arc::new(App {
            settings: Settings { host: HOST.into(), port: 0, approver: "https://auth.example.test".into() },
            node: "mizar".into(),
            gate: rig.gate,
            sessions: Sessions::new(fleet.clone(), None),
            events: Arc::new(Events::open(state.path().join("events.json"))),
            tree: TreeCache::new(fleet.clone(), "mizar", Box::new(|_, _| false)),
            web: Web::new(state.path(), None),
            live: Live::new(),
            models: Mutex::default(),
            fleet,
        });
        Site { router: router(app.clone()), app, fake, unlocked, locked, _state: state }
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
        assert!(headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("frame-src https://auth.example.test"));
        let mut page = HeaderMap::new();
        page.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
        let (status, headers, _) = ask(&site, Method::GET, "/", &page, HOST, "").await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert!(headers[header::LOCATION].to_str().unwrap().starts_with("https://auth.example.test/signin?next="));
        assert_eq!(ask(&site, Method::GET, "/api/me", &site.locked, HOST, "").await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn an_act_needs_the_open_lock_and_the_pages_own_origin() {
        let site = site();
        site.fake.say("mizar", "send", json!({"ok": true, "submitted": true, "confirmed": "record"}));
        let uri = format!("/api/session/mizar/{CC}/send");
        let say = r#"{"text": "hello"}"#;
        assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&site.locked), HOST, say).await.0, StatusCode::LOCKED);
        let (status, _, body) = ask(&site, Method::POST, &uri, &json_headers(&site.unlocked), HOST, say).await;
        assert_eq!((status, &body["confirmed"]), (StatusCode::OK, &json!(true)));
        let mut foreign = json_headers(&site.unlocked);
        foreign.insert(header::ORIGIN, HeaderValue::from_static("https://evil.test"));
        assert_eq!(ask(&site, Method::POST, &uri, &foreign, HOST, say).await.0, StatusCode::FORBIDDEN);
        assert_eq!(ask(&site, Method::POST, &uri, &site.unlocked, HOST, say).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(ask(&site, Method::POST, "/api/session/elsewhere/x/send", &json_headers(&site.unlocked), HOST, say).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn only_a_claude_start_asks_for_remote_control_and_a_model_may_take_no_effort() {
        let site = site();
        site.fake.say("mizar", "list", json!({"ok": true, "sessions": []}));
        site.app.sessions.refresh().await;
        for (platform, id, body) in [
            ("cc", CC, r#"{"node": "mizar", "platform": "cc", "model": "opus", "effort": "medium"}"#),
            ("cx", "cx0a3b7e7bd495448ea3bea297269e91a8", r#"{"node": "mizar", "platform": "cx", "model": "gpt-6-sol", "effort": "low"}"#),
            ("ds", "ds0a3b7e7bd495448ea3bea297269e91a8", r#"{"node": "mizar", "platform": "ds", "model": "qwen4"}"#),
        ] {
            site.fake.say("mizar", "start_other", json!({"ok": true, "session_id": id}));
            let (status, _, answer) = ask(&site, Method::POST, "/api/start", &json_headers(&site.unlocked), HOST, body).await;
            assert_eq!(status, StatusCode::OK, "{platform}: {answer}");
            let sent = site.fake.calls.lock().unwrap().last().unwrap().3.clone();
            assert_eq!(sent["remote_control"], json!(platform == "cc"), "{platform}");
        }
    }

    fn event(site: &Site, kind: Kind, options: &[&str]) -> Entry {
        let new = events::New { kind, node: "mizar".into(), session: CC.into(), name: String::new(), title: "Which?".into(), text: "t".into(), options: options.iter().map(|o| o.to_string()).collect(), path: None };
        site.app.events.add(new).unwrap()
    }

    #[tokio::test]
    async fn every_act_on_events_and_work_needs_the_open_lock_but_reads_and_the_refresh_do_not() {
        let site = site();
        let e = event(&site, Kind::Question, &["a"]);
        let acts = [format!("/api/event/{}/answer", e.id), format!("/api/event/{}/dismiss", e.id), format!("/api/session/mizar/{CC}/work/w1/stop")];
        for uri in &acts {
            let (status, _, body) = ask(&site, Method::POST, uri, &json_headers(&site.locked), HOST, r#"{"text": "x"}"#).await;
            assert_eq!((status, body["error"].as_str()), (StatusCode::LOCKED, Some("locked")), "{uri}");
            let mut foreign = json_headers(&site.unlocked);
            foreign.insert(header::ORIGIN, HeaderValue::from_static("https://evil.test"));
            assert_eq!(ask(&site, Method::POST, uri, &foreign, HOST, "{}").await.0, StatusCode::FORBIDDEN, "{uri}");
        }
        assert!(site.app.events.find_open(&e.id).is_some(), "nothing closed");
        let (status, _, _) = ask(&site, Method::POST, "/api/events/refresh", &json_headers(&site.locked), HOST, "{}").await;
        assert_eq!(status, StatusCode::OK);
        for uri in ["/api/events".to_string(), format!("/api/event/{}", e.id)] {
            assert_eq!(ask(&site, Method::GET, &uri, &site.locked, HOST, "").await.0, StatusCode::OK, "{uri}");
        }
        assert_eq!(ask(&site, Method::GET, "/api/events", &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(&site, Method::GET, &format!("/api/session/mizar/{CC}/work"), &site.locked, HOST, "").await.0, StatusCode::NOT_IMPLEMENTED, "a harness without work");
    }

    #[tokio::test]
    async fn an_answer_reaches_the_session_and_closes_the_entry_once() {
        let site = site();
        let e = event(&site, Kind::Question, &["a", "b"]);
        let uri = format!("/api/event/{}/answer", e.id);
        let unlocked = json_headers(&site.unlocked);
        site.fake.script("mizar", "send", vec![Err(CallError::Failed("down".into())), Ok(json!({"ok": true, "submitted": true, "confirmed": "record"}))]);
        let (status, _, _) = ask(&site, Method::POST, &uri, &unlocked, HOST, r#"{"option": "a"}"#).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(site.app.events.find_open(&e.id).is_some(), "a message that did not go leaves the entry open");
        assert_eq!(ask(&site, Method::POST, &uri, &unlocked, HOST, r#"{"option": "zzz"}"#).await.0, StatusCode::BAD_REQUEST);
        let held = site.app.events.claim(&e.id).unwrap();
        assert_eq!(ask(&site, Method::POST, &uri, &unlocked, HOST, r#"{"option": "a"}"#).await.0, StatusCode::CONFLICT, "one answer at a time");
        drop(held);
        let (status, _, body) = ask(&site, Method::POST, &uri, &unlocked, HOST, r#"{"option": "b"}"#).await;
        assert_eq!((status, body["state"].as_str(), body["answer"].as_str()), (StatusCode::OK, Some("answered"), Some("b")));
        let sent: Vec<Value> = site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == "send").map(|c| c.3["text"].clone()).collect();
        assert_eq!(sent.last().unwrap(), &json!(format!("Answer to \"Which?\" ({}): b", e.id)));
        let (status, _, body) = ask(&site, Method::POST, &uri, &unlocked, HOST, r#"{"option": "a"}"#).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::CONFLICT, Some("closed")));
        assert_eq!(ask(&site, Method::POST, "/api/event/nope/answer", &unlocked, HOST, r#"{"text": "x"}"#).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_stopped_session_is_resumed_with_the_answer_as_its_prompt() {
        let site = site();
        site.fake.say("mizar", "list", json!({"ok": true, "sessions": [{"session_id": CC, "alive": false, "state": "idle"}]}));
        site.fake.say("mizar", "resume", json!({"ok": true}));
        site.app.sessions.refresh().await;
        let e = event(&site, Kind::Product, &[]);
        let uri = format!("/api/event/{}/dismiss", e.id);
        let (status, _, body) = ask(&site, Method::POST, &uri, &json_headers(&site.unlocked), HOST, "{}").await;
        assert_eq!((status, body["state"].as_str()), (StatusCode::OK, Some("dismissed")));
        let calls = site.fake.calls.lock().unwrap();
        let verbs: Vec<&str> = calls.iter().map(|c| c.2.as_str()).filter(|v| *v != "list").collect();
        assert_eq!(verbs, ["resume"], "no send to a stopped session");
        assert!(calls.last().unwrap().3["prompt"].as_str().unwrap().starts_with(&format!("Answer to \"Which?\" ({}): ", e.id)));
    }

    #[tokio::test]
    async fn a_plan_is_answered_through_its_harness_and_an_approval_not_at_all() {
        let site = site();
        site.fake.say("mizar", "list", json!({"ok": true, "sessions": [{"session_id": CC, "state": "blocked"}]}));
        site.fake.say("mizar", "plan", json!({"ok": true, "plan": {"id": "pl1", "at": 5, "text": "# Do it"}}));
        site.fake.say("mizar", "plan_answer", json!({"ok": true, "answered": true}));
        site.fake.say("alcor", "open_requests", json!({"ok": true, "requests": [{"request_id": "qab", "type": "window", "reason": "gate", "session_id": CC, "session_node": "mizar", "asked_at": 1.0, "modal_url": "https://a.test/modal/approve/qab"}]}));
        site.app.sessions.refresh().await;
        let known = site.app.sessions.known_nodes();
        site.app.events.refresh_plans(site.fake.as_ref(), &known, &site.app.sessions.snapshot()).await;
        site.app.events.refresh_approvals(site.fake.as_ref()).await;
        let listed = site.app.events.list(&site.app.sessions.snapshot(), 0);
        let plan = listed.iter().find(|e| e.kind == Kind::Plan).unwrap().id.clone();
        let unlocked = json_headers(&site.unlocked);
        let on = |what: &str, id: &str| format!("/api/event/{id}/{what}");
        assert_eq!(ask(&site, Method::POST, &on("dismiss", &plan), &unlocked, HOST, "{}").await.0, StatusCode::CONFLICT);
        assert_eq!(ask(&site, Method::POST, &on("answer", "qab"), &unlocked, HOST, r#"{"approve": true}"#).await.0, StatusCode::CONFLICT);
        assert_eq!(ask(&site, Method::POST, &on("dismiss", "qab"), &unlocked, HOST, "{}").await.0, StatusCode::CONFLICT);
        assert_eq!(ask(&site, Method::POST, &on("answer", &plan), &unlocked, HOST, r#"{"approve": false}"#).await.0, StatusCode::BAD_REQUEST, "a rejection needs its reason");
        let (status, _, body) = ask(&site, Method::POST, &on("answer", &plan), &unlocked, HOST, r#"{"approve": true}"#).await;
        assert_eq!((status, body["state"].as_str(), body["answer"].as_str()), (StatusCode::OK, Some("answered"), Some("approved")));
        let calls = site.fake.calls.lock().unwrap();
        assert_eq!(calls.iter().find(|c| c.2 == "plan_answer").unwrap().3, json!({"id": "pl1", "approve": true, "reason": "", "session_id": CC}));
        assert!(calls.iter().all(|c| c.2 != "send"), "a plan answer is not a chat message");
    }

    #[tokio::test]
    async fn the_machines_and_fleet_reads_need_the_sign_in_and_go_to_alcors_telemetry() {
        let site = site();
        site.fake.say("alcor", "metrics", json!({"node": "lyra", "samples": [{"ts": 5.0, "cpu": 1.0}], "ssh": null}));
        site.fake.say("alcor", "fleet", json!({"nodes": [], "services": [], "edges": [], "mesh": {"nodes": []}}));
        for uri in ["/api/machines", "/api/machines?node=lyra", "/api/fleet"] {
            assert_eq!(ask(&site, Method::GET, uri, &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED, "{uri} signed out");
        }
        let (status, _, body) = ask(&site, Method::GET, "/api/machines?node=lyra&after=4.5", &site.locked, HOST, "").await;
        assert_eq!((status, body["samples"][0]["ts"].as_f64()), (StatusCode::OK, Some(5.0)), "reading needs no open lock");
        assert_eq!(ask(&site, Method::GET, "/api/fleet", &site.locked, HOST, "").await.0, StatusCode::OK);
        let sent = site.fake.calls.lock().unwrap().iter().map(|c| (c.0.clone(), c.1.clone(), c.2.clone(), c.3.clone())).collect::<Vec<_>>();
        assert_eq!(sent[0], ("alcor".into(), "telemetry".into(), "metrics".into(), json!({"node": "lyra", "after": 4.5, "wait_s": 20})));
        assert_eq!(sent[1].2, "fleet");
        let (status, _, body) = ask(&site, Method::GET, "/api/machines?node=a%20b%3B", &site.locked, HOST, "").await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_node")));
        site.fake.script("alcor", "fleet", vec![Err(CallError::Unsupported)]);
        assert_eq!(ask(&site, Method::GET, "/api/fleet", &site.locked, HOST, "").await.0, StatusCode::BAD_GATEWAY);
        site.fake.say("alcor", "fleet", json!({"ok": false, "error": "refused"}));
        assert_eq!(ask(&site, Method::GET, "/api/fleet", &site.locked, HOST, "").await.0, StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn another_host_is_refused_but_the_health_check_answers() {
        let site = site();
        assert_eq!(ask(&site, Method::GET, "/api/me", &site.locked, "evil.test", "").await.0, StatusCode::MISDIRECTED_REQUEST);
        assert_eq!(ask(&site, Method::GET, "/healthz", &HeaderMap::new(), "127.0.0.1:12230", "").await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn no_path_leaves_the_page_folder() {
        let site = site();
        for path in ["/../secret", "/%2e%2e/secret", "/assets/../../secret", "/.hidden"] {
            assert_eq!(ask(&site, Method::GET, path, &site.locked, HOST, "").await.0, StatusCode::NOT_FOUND, "{path}");
        }
    }
}
