//! Houston's routes (docs/harness-chat/API.md), the Host check and the headers on every answer.

use std::sync::Arc;
use std::time::Duration;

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
use crate::files;
use crate::fleet::Fleet;
use crate::gate::{Browser, Gate, Lock, Refusal};
use crate::live::{self, Live};
use crate::sessions::{platform_of, Sessions};
use crate::term;
use crate::tree::TreeCache;
use crate::web::{self, Web};

const BODY_LIMIT: usize = 256 * 1024;
const FRESH: Duration = Duration::from_secs(3);
const MODELS_TIMEOUT: Duration = Duration::from_secs(20);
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
    pub tree: Arc<TreeCache>,
    pub web: Web,
    pub live: Live,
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

async fn models(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<ModelsQuery>) -> Reply {
    app.reader(&headers)?;
    let node = q.node.unwrap_or_else(|| app.node.clone());
    app.known_node(&node)?;
    let mut answer = app.fleet.call("reflection", "models", json!({}), &node, MODELS_TIMEOUT).await.map_err(|e| ApiError::new(502, "node", &e.to_string()))?;
    if answer.get("ok") == Some(&Value::Bool(false)) {
        return Err(ApiError::new(502, "node", "that node's models are not available"));
    }
    answer["nodes"] = json!(app.sessions.known_nodes());
    Ok(Json(answer))
}

#[derive(Deserialize)]
struct ReadParams {
    before: Option<String>,
    after: Option<String>,
    limit: Option<u64>,
}

async fn read(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, Query(q): Query<ReadParams>) -> Reply {
    app.reader(&headers)?;
    let target = app.target(&node, &id)?;
    if q.before.is_some() && q.after.is_some() {
        return Err(ApiError::new(400, "bad_query", "before and after exclude each other"));
    }
    let query = ReadQuery { before: q.before, after: q.after, limit: q.limit, wait_s: 0 };
    let mut page = conv::read(app.fleet.as_ref(), &target, &query).await?;
    if let Some(page) = page.as_object_mut() {
        page.remove("ok");
    }
    Ok(Json(page))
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
struct Start {
    node: String,
    platform: String,
    model: String,
    effort: String,
}

/// A model or effort word as `models` spells it.
fn word(text: &str) -> bool {
    !text.is_empty() && text.len() <= 64 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

async fn start(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Reply {
    app.actor(&headers)?;
    let Start { node, platform, model, effort } = json_body(&headers, &body)?;
    app.known_node(&node)?;
    if !["cc", "cx", "ds"].contains(&platform.as_str()) || !word(&model) || !word(&effort) {
        return Err(ApiError::new(400, "bad_start", "platform, model or effort is not one `models` offers"));
    }
    let name = format!("agent {:06x}", rand::random::<u32>() & 0xff_ffff);
    let args = json!({"platform": platform, "model": model, "effort": effort, "name": name, "remote_control": true, "suggest": true, "pin": true,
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
        .route("/api/start", post(start))
        .route("/api/live", get(live::upgrade))
        .merge(files::routes())
        .route("/api/term/{node}", get(term::upgrade))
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
    use crate::gate::tests::Rig;

    pub const HOST: &str = "houston.example.test";
    const CC: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";

    pub struct Site {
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
            tree: TreeCache::new(fleet.clone(), "mizar", Box::new(|_, _| false)),
            web: Web::new(state.path(), None),
            live: Live::new(),
            fleet,
        });
        Site { router: router(app), fake, unlocked, locked, _state: state }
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
