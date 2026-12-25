//! Live sites as exhibits: a plugin's page with its files and its own backend, in a sealed frame (docs/harness-chat/API.md
//! § Live sites). A page is a site when its manifest says so, and it calls the functions that the manifest names there.
//!
//! The frame has an origin of its own and sends no cookie, so the path carries a ticket instead.

use std::path::{Component, Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use tokio::io::AsyncReadExt;

use crate::files::{mark, sealed_head};
use crate::gate::Browser;
use crate::http::{json_body, ApiError, App};

const BODY_MAX: usize = 24 << 20;
const CALL: Duration = Duration::from_secs(120);
const CHUNK: usize = 256 * 1024;

/// Whether a project's scope is private.
pub type Hidden = Box<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// The pages of this node's plugins, as the gateway lists them in `<run>/pages.json`.
pub struct Sites {
    file: PathBuf,
    hidden: Hidden,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    pub plugin: String,
    pub page: String,
    dir: PathBuf,
    entry: String,
    service: Option<String>,
    functions: Vec<String>,
    pub private: bool,
}

/// The address of a page on the node's portal, which names a site.
pub fn address(plugin: &str, page: &str) -> String {
    format!("/p/{plugin}/{page}")
}

/// The plugin and the page of an address.
pub fn named(address: &str) -> Option<(&str, &str)> {
    let (plugin, page) = address.strip_prefix("/p/")?.trim_end_matches('/').split_once('/')?;
    (!plugin.is_empty() && !page.is_empty() && !page.contains('/')).then_some((plugin, page))
}

impl Site {
    pub fn document(&self) -> PathBuf {
        self.dir.join(&self.entry)
    }

    /// Where this browser opens it.
    pub fn url(&self, app: &App, browser: &Browser) -> String {
        format!("/live/{}/", app.gate.ticket(browser, &address(&self.plugin, &self.page)))
    }
}

impl Sites {
    pub fn new(run: &FsPath, hidden: Hidden) -> Sites {
        Sites { file: run.join("pages.json"), hidden }
    }

    fn all(&self) -> Vec<Site> {
        let listed: Value = crate::util::kept(&self.file);
        let text = |v: &Value| v.as_str().map(str::to_string);
        let mut sites = vec![];
        for p in listed["plugins"].as_array().into_iter().flatten() {
            let Some(plugin) = text(&p["name"]) else { continue };
            let home = &listed["homes"][&plugin];
            let private = home["project"].as_str().is_some_and(|project| (self.hidden)(project, home["scope"].as_str().unwrap_or_default()));
            for page in p["pages"].as_array().into_iter().flatten() {
                let (Some(functions), Some(name), Some(dir), Some(entry)) = (page["exhibit"].as_array(), text(&page["name"]), text(&page["dir"]), text(&page["entry"])) else { continue };
                sites.push(Site { plugin: plugin.clone(), page: name, dir: dir.into(), entry, service: text(&p["service"]), functions: functions.iter().filter_map(text).collect(), private });
            }
        }
        sites
    }

    pub fn get(&self, plugin: &str, page: &str) -> Option<Site> {
        self.all().into_iter().find(|s| s.plugin == plugin && s.page == page)
    }
}

/// The policy of a site's documents. The path with the ticket is the only address they reach. A document inside a document
/// of the site has a sealed ancestor, which no `frame-ancestors` can name, and nobody frames a site without its ticket.
fn seal(host: &str, ticket: &str) -> String {
    let own = format!("https://{host}/live/{ticket}/");
    format!(
        "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob: data: {own}; style-src 'unsafe-inline' data: blob: {own}; \
         img-src data: blob: {own}; font-src data: blob: {own}; media-src data: blob: {own}; worker-src blob: {own}; connect-src data: blob: {own}; \
         frame-src {own}; form-action 'none'; base-uri 'none'"
    )
}

/// Lets a request with a good ticket through to its site, and puts the seal on every answer. The sealed origin is `null`,
/// so its scripts, fonts and calls need leave to read an answer.
async fn admit(State(app): State<Arc<App>>, Path(params): Path<Vec<(String, String)>>, mut request: Request, next: Next) -> Response {
    let ticket = params.into_iter().find(|(k, _)| k == "ticket").map(|(_, v)| v).unwrap_or_default();
    let sites = app.sites.all();
    let site = sites.into_iter().find(|s| app.gate.admits(&ticket, &address(&s.plugin, &s.page)));
    let (mut res, policy) = match site {
        Some(site) => {
            request.extensions_mut().insert(site);
            (next.run(request).await, seal(&app.settings.host, &ticket))
        }
        None => (ApiError::new(403, "ticket", "open this site from its exhibit").into_response(), "sandbox; default-src 'none'".into()),
    };
    let h = res.headers_mut();
    let fixed = [("cross-origin-resource-policy", "cross-origin"), ("access-control-allow-origin", "null"), ("access-control-allow-methods", "GET, HEAD, POST"), ("access-control-allow-headers", "content-type"), ("access-control-max-age", "600")];
    h.extend(fixed.map(|(name, value)| (HeaderName::from_static(name), HeaderValue::from_static(value))));
    match HeaderValue::from_str(&policy) {
        Ok(policy) => drop(h.insert(header::CONTENT_SECURITY_POLICY, policy)),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
    res
}

fn gone() -> ApiError {
    ApiError::new(404, "not_found", "this site has no such file")
}

/// The file at `path` of a site, found as the portal finds it: a folder, and a path with no extension, is the entry document.
async fn found(site: &Site, path: &str) -> Result<PathBuf, ApiError> {
    if path.contains('\0') || !FsPath::new(path).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(ApiError::new(400, "bad_path", "not a path of this site"));
    }
    let mut file = site.dir.join(path);
    if tokio::fs::metadata(&file).await.is_ok_and(|m| m.is_dir()) {
        file.push(&site.entry);
    }
    if FsPath::new(path).extension().is_none() && !tokio::fs::metadata(&file).await.is_ok_and(|m| m.is_file()) {
        file = site.document();
    }
    Ok(file)
}

async fn document(site: Extension<Site>, headers: HeaderMap) -> Result<Response, ApiError> {
    send(&site, &headers, "").await
}

async fn file(site: Extension<Site>, headers: HeaderMap, Path((_, path)): Path<(String, String)>) -> Result<Response, ApiError> {
    send(&site, &headers, &path).await
}

async fn send(site: &Site, headers: &HeaderMap, path: &str) -> Result<Response, ApiError> {
    let path = found(site, path).await?;
    let mut file = tokio::fs::File::open(&path).await.map_err(|_| gone())?;
    let meta = file.metadata().await.ok().filter(|m| m.is_file()).ok_or_else(gone)?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
    let mark = mark(&json!({"mtime": mtime, "size": meta.len()}));
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let mut res = if mark.is_some() && headers.get(header::IF_NONE_MATCH) == mark.as_ref() {
        StatusCode::NOT_MODIFIED.into_response()
    } else if mime.essence_str() == "text/html" {
        let mut page = vec![];
        file.read_to_end(&mut page).await.map_err(|_| gone())?;
        sealed_head(page, false).into_response()
    } else {
        // Fused, because compression polls once more after the end.
        let pieces = futures_util::stream::unfold(Some(file), |file| async move {
            let mut file = file?;
            let mut piece = Vec::with_capacity(CHUNK);
            match (&mut file).take(CHUNK as u64).read_to_end(&mut piece).await {
                Ok(0) => None,
                Ok(_) => Some((Ok(Bytes::from(piece)), Some(file))),
                Err(e) => Some((Err(e), None)),
            }
        });
        Body::from_stream(pieces.fuse()).into_response()
    };
    let h = res.headers_mut();
    if let Ok(mime) = HeaderValue::from_str(&if mime.type_() == "text" { format!("{mime}; charset=utf-8") } else { mime.to_string() }) {
        h.insert(header::CONTENT_TYPE, mime);
    }
    if let Some(mark) = mark {
        h.insert(header::ETAG, mark);
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    }
    Ok(res)
}

/// A call of the page to its plugin's service, with what the portal answers to one.
async fn call(State(app): State<Arc<App>>, Extension(site): Extension<Site>, Path((_, function)): Path<(String, String)>, headers: HeaderMap, body: Bytes) -> Result<Json<Value>, ApiError> {
    let service = site.service.as_ref().filter(|_| site.functions.contains(&function)).ok_or_else(|| ApiError::new(404, "no_function", "the page's manifest does not name this function for its exhibit"))?;
    let args: Map<String, Value> = json_body(&headers, &body)?;
    app.fleet.page(service, &function, Value::Object(args), CALL).await.map(Json).map_err(|(status, why)| ApiError::new(status, "site", &why))
}

pub fn routes(app: &Arc<App>) -> Router<Arc<App>> {
    let leave = || async { StatusCode::NO_CONTENT };
    Router::new()
        .route("/live/{ticket}/", get(document).options(leave))
        .route("/live/{ticket}/{*path}", get(file).post(call).options(leave))
        .layer(DefaultBodyLimit::max(BODY_MAX))
        .route_layer(middleware::from_fn_with_state(app.clone(), admit))
}

#[cfg(test)]
pub mod tests {
    use axum::body::to_bytes;
    use axum::http::Method;
    use tower::ServiceExt;

    use super::*;
    use crate::http::tests::{ask, site, Site as Houston, HOST};

    /// Two pages of one plugin in `dir`, of which one is a site.
    pub fn listed(dir: &FsPath) {
        let www = dir.join("www");
        std::fs::create_dir_all(www.join("img")).unwrap();
        for (name, body) in [("index.html", "<!doctype html><p>hi</p>"), ("app.js", "go()"), ("img/a.glb", "glb")] {
            std::fs::write(www.join(name), body).unwrap();
        }
        std::fs::write(dir.join("secret"), "s").unwrap();
        let page = |name: &str| json!({"name": name, "dir": www, "entry": "index.html"});
        let mut shown = page("beds");
        shown["exhibit"] = json!(["state", "save"]);
        let pages = json!({"plugins": [{"name": "garden", "pages": [shown, page("admin")], "service": "garden"}], "homes": {"garden": {"project": "plot", "scope": "main"}}});
        std::fs::write(dir.join("pages.json"), pages.to_string()).unwrap();
    }

    fn open(houston: &Houston) -> String {
        listed(houston.state.path());
        let browser = houston.app.reader(&houston.signed_in).unwrap();
        houston.app.sites.get("garden", "beds").unwrap().url(&houston.app, &browser)
    }

    async fn fetch(houston: &Houston, method: Method, uri: &str, headers: &[(HeaderName, &str)], body: &str) -> (StatusCode, HeaderMap, String) {
        let mut request = axum::http::Request::builder().method(method).uri(uri).header(header::HOST, HOST);
        for (name, value) in headers {
            request = request.header(name, *value);
        }
        let res = houston.router.clone().oneshot(request.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        (status, headers, String::from_utf8(to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap())
    }

    #[tokio::test]
    async fn a_ticket_opens_the_files_of_its_site_alone_and_every_answer_is_sealed() {
        let houston = site();
        let url = open(&houston);
        let (status, h, page) = fetch(&houston, Method::GET, &url, &[], "").await;
        assert!(status == 200 && page.starts_with("<!doctype html><script>") && page.ends_with("<p>hi</p>"), "{page}");
        assert_eq!((h[header::CONTENT_TYPE].to_str().unwrap(), h[header::REFERRER_POLICY].to_str().unwrap()), ("text/html; charset=utf-8", "no-referrer"));
        let mark = h[header::ETAG].to_str().unwrap().to_string();
        for (path, status, mime) in [("app.js", 200, "text/javascript"), ("img/a.glb", 200, "model/gltf-binary"), ("some/view", 200, "text/html"), ("none.png", 404, "application/json"), ("%2e%2e/secret", 400, "application/json"), ("/etc/hostname", 400, "application/json"), ("%2Fetc%2Fhostname", 400, "application/json")] {
            let (got, h, _) = fetch(&houston, Method::GET, &format!("{url}{path}"), &[], "").await;
            assert_eq!(got.as_u16(), status, "{path}");
            assert!(h[header::CONTENT_TYPE].to_str().unwrap().starts_with(mime), "{path}: {h:?}");
            assert_eq!(h["access-control-allow-origin"], "null");
            let own = format!("https://{HOST}{url}");
            let policy = h[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
            assert!(policy.starts_with("sandbox allow-scripts; default-src 'none'; "), "{policy}");
            assert!(!policy.contains("allow-same-origin") && !policy.contains("'self'") && policy.matches("https://").count() == policy.matches(&own).count(), "{policy}");
        }
        let (status, h, body) = fetch(&houston, Method::GET, &url, &[(header::IF_NONE_MATCH, &mark)], "").await;
        assert!(status == 304 && body.is_empty() && h[header::CONTENT_SECURITY_POLICY].to_str().unwrap().starts_with("sandbox allow-scripts"));
        assert_eq!(fetch(&houston, Method::HEAD, &url, &[], "").await.0, 200);
    }

    #[tokio::test]
    async fn a_page_calls_the_functions_its_manifest_names_and_no_others() {
        let houston = site();
        let url = open(&houston);
        houston.fake.say("page", "state", json!({"beds": 3}));
        houston.fake.say("page", "wipe", json!({}));
        let json = (header::CONTENT_TYPE, "application/json");
        let (status, h, _) = fetch(&houston, Method::OPTIONS, &format!("{url}state"), &[(header::ORIGIN, "null")], "").await;
        assert_eq!((status.as_u16(), h["access-control-allow-headers"].to_str().unwrap()), (204, "content-type"));
        let (status, _, body) = fetch(&houston, Method::POST, &format!("{url}state"), &[json.clone()], r#"{"a": 1}"#).await;
        assert_eq!((status.as_u16(), body.as_str()), (200, r#"{"beds":3}"#));
        assert_eq!(houston.fake.calls.lock().unwrap().last().unwrap(), &("page".into(), "garden".into(), "state".into(), json!({"a": 1})));
        for (function, kind, body, want) in [("wipe", "application/json", "{}", 404), ("state", "text/plain", "{}", 415), ("state", "application/json", "[]", 400)] {
            assert_eq!(fetch(&houston, Method::POST, &format!("{url}{function}"), &[(header::CONTENT_TYPE, kind)], body).await.0.as_u16(), want, "{function} {kind} {body}");
        }
        let big = format!(r#"{{"a": "{}"}}"#, "x".repeat(22 << 20));
        assert_eq!(fetch(&houston, Method::POST, &format!("{url}state"), &[json], &big).await.0, 200);
    }

    #[tokio::test]
    async fn a_ticket_is_one_browsers_for_one_site_and_ends_with_the_sign_in() {
        let houston = site();
        let url = open(&houston);
        assert_eq!(url, open(&houston), "the browser's copies stay good");
        assert!(houston.app.sites.get("garden", "admin").is_none(), "a page is a site only when its manifest says so");
        let browser = houston.app.reader(&houston.signed_in).unwrap();
        let other = format!("/live/{}/", houston.app.gate.ticket(&browser, "/p/garden/admin"));
        for bad in [other.as_str(), "/live/x/", "/live/%0a/"] {
            assert_eq!(fetch(&houston, Method::GET, bad, &[], "").await.0, 403, "{bad}");
        }
        let ticket = url.trim_start_matches("/live/").trim_end_matches('/');
        let as_cookie = format!("{}={ticket}", crate::gate::COOKIE);
        assert_eq!(fetch(&houston, Method::GET, "/api/me", &[(header::COOKIE, &as_cookie)], "").await.0, 401, "a ticket opens nothing else");
        let headers = crate::http::tests::json_headers(&houston.signed_in);
        assert_eq!(ask(&houston, Method::POST, "/api/signout", &headers, HOST, "{}").await.0, 200);
        assert_eq!(fetch(&houston, Method::GET, &url, &[], "").await.0, 403);
    }
}
