//! The front's HTTP side: `/s/sites/<address>/…`, as the gateway mounts it.
//!
//! On a portal every request has passed the portal login, and the edge names the user in
//! `x-awm-as`. On the public front the edge sends a request here with no session at all, and
//! names the user only when one is signed in; this service gates each binding by its access, and
//! answers 401 where a sign-in would open it, which the edge turns into its passkey sign-in.
//!
//! A missing, closed, expired or refused site, and a masked file, are all one plain 404.
//! Nothing here logs an address or a path.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use awm_plugin_sdk::axum::body::{to_bytes, Body};
use awm_plugin_sdk::axum::extract::{Request, State};
use awm_plugin_sdk::axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use awm_plugin_sdk::axum::response::Response;
use awm_plugin_sdk::axum::Router;
use futures_util::stream;
use tokio::io::AsyncReadExt;

use super::registry::{Access, Binding, Source};
use super::resolve::{open_regular, realpath, resolve};
use super::store::{self, Place};
use super::{Sites, PUBLIC};

/// How long a ticket lets a gated site's pages load its other files.
pub const TICKET_S: u64 = 12 * 3600;
const CHUNK: usize = 64 << 10;
const PROXY_BODY_MAX: usize = 64 << 20;
/// The headers the edge and the gateway read as who is calling; none goes on to a service source.
const CALLER: [&str; 4] = ["x-awm-as", "cookie", "authorization", "x-awm-edge-token"];
const HOP: [&str; 9] = ["host", "connection", "keep-alive", "proxy-connection", "transfer-encoding", "upgrade", "te", "trailer", "content-length"];
/// An opaque origin for raw content on the public front, so its scripts never act as a visitor
/// signed in there.
const SANDBOX: &str = "sandbox allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox allow-downloads allow-modals";

pub fn router(sites: Arc<Sites>) -> Router {
    Router::new().fallback(serve).with_state(sites)
}

enum Gate {
    /// Served; with a ticket to set when the site's other files need one.
    Pass(Option<String>),
    SignIn,
    No,
}

/// The portal user the edge names, if any.
fn sub_of(h: &HeaderMap) -> Option<String> {
    let v = h.get("x-awm-as")?.to_str().ok()?;
    Some(v.strip_prefix("user:").unwrap_or(v).to_string()).filter(|s| !s.is_empty())
}

fn person(sub: &str) -> bool {
    !(sub == "operator" || sub == "peer" || sub.starts_with("peer:"))
}

fn cookie(h: &HeaderMap, name: &str) -> Option<String> {
    h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('=').map(str::to_string))
}

fn query_key(query: Option<&str>) -> Option<String> {
    url_params(query.unwrap_or_default()).find(|(k, _)| k == "key").map(|(_, v)| v)
}

fn url_params(q: &str) -> impl Iterator<Item = (String, String)> + '_ {
    q.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (super::resolve::unquote(k), super::resolve::unquote(&v.replace('+', " "))))
}

fn ticket_cookie(address: &str) -> String {
    format!("awm_site_{}", address.replace('-', "_"))
}

impl Sites {
    fn gate(&self, b: &Binding, h: &HeaderMap, query: Option<&str>) -> Gate {
        let sub = sub_of(h);
        let tony = sub.as_deref() == Some(self.tony.as_str());
        let held = cookie(h, &ticket_cookie(&b.address)).is_some_and(|t| self.ticket_opens(&t, &b.address));
        let open = match b.access {
            Access::Open | Access::Link | Access::Password => return Gate::Pass(None),
            _ if held => return Gate::Pass(None),
            Access::Tony => tony,
            Access::Members => sub.as_deref().is_some_and(person),
            Access::Visitor => tony || sub.as_deref().is_some_and(|s| b.visitors.iter().any(|v| v == s || s.strip_prefix("guest:") == Some(v.as_str()))),
            Access::Room => tony || query_key(query).is_some_and(|k| b.room.as_deref() == Some(k.as_str())),
        };
        match (open, &sub) {
            (true, _) => Gate::Pass((!store::sealed(b)).then(|| self.ticket(&b.address))),
            (false, None) if b.access != Access::Room => Gate::SignIn,
            _ => Gate::No,
        }
    }
}

fn now() -> f64 {
    crate::db::now()
}

async fn serve(State(s): State<Arc<Sites>>, req: Request) -> Response {
    let path = req.uri().path().trim_start_matches('/').to_string();
    let (address, rest) = match path.split_once('/') {
        Some((a, r)) => (a.to_string(), Some(super::resolve::unquote(r))),
        None => (path.clone(), None),
    };
    let Some(b) = s.registry.at(s.front, &address).filter(|b| b.live(now())) else { return plain(StatusCode::NOT_FOUND, "not found") };
    let ticket = match s.gate(&b, req.headers(), req.uri().query()) {
        Gate::Pass(t) => t,
        Gate::SignIn => return plain(StatusCode::UNAUTHORIZED, "sign in to open this site"),
        Gate::No => return plain(StatusCode::NOT_FOUND, "not found"),
    };
    let sandbox = s.front == PUBLIC && !store::sealed(&b);
    let mut resp = match b.source {
        Source::Service => proxy(&b, req, rest.as_deref().unwrap_or("")).await,
        _ if req.method() != Method::GET && req.method() != Method::HEAD => plain(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
        _ => {
            let head = req.method() == Method::HEAD;
            match s.file_of(&b, rest.as_deref()) {
                Found::File(p) => file(&s, &p, head).await,
                Found::Slash => redirect(&format!("{address}/")),
                Found::Nothing => plain(StatusCode::NOT_FOUND, "not found"),
            }
        }
    };
    secure(resp.headers_mut(), sandbox, b.source == Source::Service);
    if let Some(t) = ticket {
        let set = format!("{}={t}; Path=/s/sites/{address}/; Max-Age={TICKET_S}; HttpOnly; Secure; SameSite=None", ticket_cookie(&address));
        if let Ok(v) = HeaderValue::from_str(&set) {
            resp.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    resp
}

enum Found {
    File(PathBuf),
    /// A folder asked for without its slash, so its relative links would miss.
    Slash,
    Nothing,
}

impl Sites {
    /// The file a request inside a binding names, behind the mask.
    fn file_of(&self, b: &Binding, rest: Option<&str>) -> Found {
        let root = match self.store.place(b) {
            Place::Sealed(p) => return if rest.is_none_or(|r| r.is_empty()) { Found::File(p) } else { Found::Nothing },
            Place::Tree(dir) => dir,
            Place::Elsewhere => PathBuf::from(&b.target),
        };
        let Some(root) = realpath(&root).filter(|r| r.exists()) else { return Found::Nothing };
        if self.mask.hides(root.to_string_lossy().trim_start_matches('/')) {
            return Found::Nothing;
        }
        if root.is_file() {
            return if rest.is_none_or(|r| r.is_empty()) { Found::File(root) } else { Found::Nothing };
        }
        let Some(rest) = rest else { return Found::Slash };
        resolve(rest, &root, &self.mask).map_or(Found::Nothing, Found::File)
    }
}

async fn file(s: &Sites, path: &Path, head: bool) -> Response {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mime = s.mime.guess(&name).unwrap_or_else(|| super::mime::FALLBACK.into());
    let path = path.to_path_buf();
    let Some((f, size)) = tokio::task::spawn_blocking(move || open_regular(&path)).await.ok().flatten() else {
        return plain(StatusCode::NOT_FOUND, "not found");
    };
    let body = if head {
        Body::empty()
    } else {
        let reader = tokio::fs::File::from_std(f).take(size);
        Body::from_stream(stream::unfold(reader, |mut r| async move {
            let mut buf = vec![0u8; CHUNK];
            match r.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => {
                    buf.truncate(n);
                    Some((Ok::<_, std::io::Error>(buf), r))
                }
                Err(e) => Some((Err(e), r)),
            }
        }))
    };
    Response::builder().status(StatusCode::OK).header(header::CONTENT_TYPE, mime).header(header::CONTENT_LENGTH, size).body(body).unwrap_or_else(|_| plain(StatusCode::NOT_FOUND, "not found"))
}

/// Forward one request to a service source, with the user it is for and none of the caller's
/// credentials.
async fn proxy(b: &Binding, req: Request, rest: &str) -> Response {
    let (parts, body) = req.into_parts();
    let query = parts.uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    let url = format!("{}/{rest}{query}", b.target);
    let Ok(bytes) = to_bytes(body, PROXY_BODY_MAX).await else { return plain(StatusCode::PAYLOAD_TOO_LARGE, "too large") };
    let Ok(method) = reqwest::Method::from_bytes(parts.method.as_str().as_bytes()) else { return plain(StatusCode::METHOD_NOT_ALLOWED, "method not allowed") };
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(120)).build().expect("reqwest client builds");
    let mut out = client.request(method, &url).body(bytes.to_vec());
    for (k, v) in &parts.headers {
        if !HOP.contains(&k.as_str()) && !CALLER.contains(&k.as_str()) {
            out = out.header(k.as_str(), v.as_bytes());
        }
    }
    if let Some(sub) = sub_of(&parts.headers) {
        out = out.header("x-awm-as", format!("user:{sub}"));
    }
    match out.send().await {
        Ok(r) => {
            let mut builder = Response::builder().status(StatusCode::from_u16(r.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY));
            for (k, v) in r.headers() {
                if !HOP.contains(&k.as_str()) {
                    builder = builder.header(k.as_str(), v.as_bytes());
                }
            }
            match r.bytes().await {
                Ok(bytes) => builder.body(Body::from(bytes)).unwrap_or_else(|_| plain(StatusCode::BAD_GATEWAY, "bad gateway")),
                Err(_) => plain(StatusCode::BAD_GATEWAY, "the site's service broke off"),
            }
        }
        Err(_) => plain(StatusCode::BAD_GATEWAY, "the site's service is not answering"),
    }
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    Response::builder().status(status).header(header::CONTENT_TYPE, "text/plain; charset=utf-8").body(Body::from(text)).expect("static response")
}

fn redirect(to: &str) -> Response {
    Response::builder().status(StatusCode::PERMANENT_REDIRECT).header(header::LOCATION, to).body(Body::empty()).unwrap_or_else(|_| plain(StatusCode::NOT_FOUND, "not found"))
}

/// The headers every site answer carries: not indexed, not framed elsewhere, no referrer, no
/// cache, and on the public front an opaque origin for raw content.
fn secure(h: &mut HeaderMap, sandbox: bool, service: bool) {
    let set = |h: &mut HeaderMap, k: &'static str, v: &'static str| {
        h.insert(k, HeaderValue::from_static(v));
    };
    set(h, "x-robots-tag", "noindex, nofollow, noarchive");
    set(h, "referrer-policy", "no-referrer");
    set(h, "x-content-type-options", "nosniff");
    set(h, "x-frame-options", if service { "SAMEORIGIN" } else { "DENY" });
    if !service {
        set(h, "cache-control", "private, no-cache");
    }
    if sandbox {
        set(h, "content-security-policy", SANDBOX);
    }
}
