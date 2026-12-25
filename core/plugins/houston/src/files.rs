//! The file routes (docs/harness-chat/API.md): each asks the `houston-node` of a node, which does the work.
//!
//! Reading needs the sign-in, and a change needs the page's own origin. The page's
//! origin holds the sign-in, so no served file may run there: a file leaves as an image the page may show, as a download
//! that no browser runs, or as a sealed page, which runs in an origin of its own.

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, MethodRouter};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use futures_util::future::BoxFuture;
use futures_util::StreamExt;
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::fleet::CallError;
use crate::http::{ApiError, App};

const TOOL: &str = "houston-node";
const CALL: Duration = Duration::from_secs(30);
pub const PIECE: usize = 512 * 1024;
const RAW_PIECE: u64 = 1 << 20;
const UPLOAD_MAX: usize = 64 << 20;
const PATH_MAX: usize = 4096;

type Reply = Result<Json<Value>, ApiError>;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/files/{node}/list", read_route("list", true))
        .route("/api/files/{node}/text", read_route("text", false))
        .route("/api/files/{node}/raw", get(raw))
        .route("/api/files/{node}/sealed", get(sealed))
        .route("/api/files/{node}/upload", post(upload))
}

fn status_of(code: &str) -> u16 {
    match code {
        "not_found" => 404,
        "denied" => 403,
        "bad_path" | "bad_name" | "bad_piece" | "not_file" => 400,
        "not_text" => 415,
        "too_big" => 413,
        "exists" => 409,
        "busy" => 429,
        _ => 500,
    }
}

/// What a node's refusal, `{ok: false, code, detail}`, says to the browser.
fn refusal(answer: &Value) -> ApiError {
    let code = answer["code"].as_str().unwrap_or("io");
    ApiError::new(status_of(code), code, answer["detail"].as_str().unwrap_or("the node refused"))
}

/// A node that serves `houston-node` now.
fn serving(app: &App, node: &str) -> Result<(), ApiError> {
    app.fleet.serving(TOOL).iter().any(|n| n == node).then_some(()).ok_or_else(|| ApiError::new(404, "no_node", "that node has no files service"))
}

pub async fn ask(app: &App, node: &str, verb: &str, args: Value) -> Result<Value, ApiError> {
    let answer = app.fleet.call(TOOL, verb, args, node, CALL).await.map_err(|e| match e {
        CallError::Unsupported => ApiError::new(404, "no_node", "that node has no files service"),
        CallError::Failed(why) => ApiError::new(502, "node", &why),
    })?;
    if answer.get("ok") == Some(&Value::Bool(false)) {
        return Err(refusal(&answer));
    }
    Ok(answer)
}

fn path_arg(path: Option<String>) -> Result<String, ApiError> {
    path.filter(|p| !p.is_empty() && p.len() <= PATH_MAX && !p.contains('\0')).ok_or_else(|| ApiError::new(400, "bad_path", "a path is needed"))
}

#[derive(Deserialize)]
struct PathQuery {
    path: Option<String>,
}

/// A read route: needs the sign-in, then asks the node for `verb`. A folder verb falls back to the home folder.
fn read_route(verb: &'static str, home: bool) -> MethodRouter<Arc<App>> {
    get(move |State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<PathQuery>| async move {
        app.reader(&headers)?;
        serving(&app, &node)?;
        let path = path_arg(q.path.or_else(|| home.then(|| "~".into())))?;
        Ok::<_, ApiError>(Json(ask(&app, &node, verb, json!({"path": path})).await?))
    })
}

/// One piece of an upload, as the node takes it.
pub fn piece_args(id: &Option<String>, dir: &str, name: &str, offset: usize, bytes: &[u8], last: bool) -> Value {
    json!({"id": id, "dir": dir, "name": name, "offset": offset, "b64": B64.encode(bytes), "last": last})
}

/// The raster image type a file's first bytes show, which is all a page may display. Its name and its type say nothing.
pub fn image_type(head: &[u8]) -> Option<&'static str> {
    let at = |from: usize, want: &[u8]| head.get(from..from + want.len()) == Some(want);
    match () {
        _ if at(0, b"\x89PNG\r\n\x1a\n") => Some("image/png"),
        _ if at(0, b"\xff\xd8\xff") => Some("image/jpeg"),
        _ if at(0, b"GIF87a") || at(0, b"GIF89a") => Some("image/gif"),
        _ if at(0, b"RIFF") && at(8, b"WEBP") => Some("image/webp"),
        _ if at(4, b"ftypavif") => Some("image/avif"),
        _ => None,
    }
}

fn percent(name: &str) -> String {
    name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn disposition(inline: bool, name: &str) -> String {
    if inline {
        return "inline".into();
    }
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || " ._-".contains(c) { c } else { '_' }).collect();
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{}", percent(name))
}

#[derive(Deserialize)]
struct RawQuery {
    path: Option<String>,
    download: Option<String>,
}

type Piece = Box<dyn Fn(u64) -> BoxFuture<'static, Result<(Value, Vec<u8>), ApiError>> + Send + Sync>;

/// Reads a file's pieces from its node, each while the sign-in holds.
fn pieces(app: Arc<App>, headers: HeaderMap, node: String, path: String) -> Piece {
    Box::new(move |offset| {
        let (app, node, path, headers) = (app.clone(), node.clone(), path.clone(), headers.clone());
        Box::pin(async move {
            app.reader(&headers)?;
            let got = ask(&app, &node, "raw", json!({"path": path, "offset": offset, "len": RAW_PIECE})).await?;
            let bytes = B64.decode(got["b64"].as_str().unwrap_or_default()).map_err(|_| ApiError::new(502, "node", "a piece that is not base64"))?;
            Ok((got, bytes))
        })
    })
}

/// `head`, which stands for the first `sent` bytes of the file, and then the rest as the browser takes it.
fn whole(head: Vec<u8>, sent: u64, size: u64, piece: Piece) -> Response {
    let length = head.len() as u64 + size.saturating_sub(sent);
    // Compression polls once more after the end, which an unfused unfold answers with a panic that cuts the page short.
    let mut res = Body::from_stream(futures_util::stream::unfold((Some(head), sent, piece), move |(held, offset, piece)| async move {
        if let Some(head) = held {
            return Some((Ok(Bytes::from(head)), (None, offset, piece)));
        }
        if offset >= size {
            return None;
        }
        match piece(offset).await {
            Ok((_, bytes)) if !bytes.is_empty() => { let next = offset + bytes.len() as u64; Some((Ok(Bytes::from(bytes)), (None, next, piece))) }
            _ => Some((Err(std::io::Error::other("the file changed while it was sent")), (None, size, piece))),
        }
    }).fuse())
    .into_response();
    res.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    res
}

/// The mark of a file's version, which changes too when Houston's own part of a sealed page does.
pub fn mark(file: &Value) -> Option<HeaderValue> {
    static OURS: LazyLock<u64> = LazyLock::new(|| {
        let mut hash = DefaultHasher::new();
        (SPOTS, SEALED, SEAL.as_str()).hash(&mut hash);
        hash.finish()
    });
    // Weak, because compression changes the bytes and not the mark.
    HeaderValue::from_str(&format!("W/\"{:x}-{:x}-{:x}\"", file["mtime"].as_i64()?, file["size"].as_u64()?, *OURS)).ok()
}

/// The headers of a served file. An answer without content carries them too, because a browser
/// replaces the headers it keeps, and a page kept without its policy would run unsealed.
fn dress(res: &mut Response, file: &Value, policy: &'static str) {
    let h = res.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(policy));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    if let Some(mark) = mark(file) {
        h.insert(header::ETAG, mark);
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    }
}

/// The answer without content, when the browser holds this version of the file.
async fn unchanged(app: &App, headers: &HeaderMap, node: &str, path: &str, policy: &'static str) -> Option<Response> {
    let held = headers.get(header::IF_NONE_MATCH)?;
    let file = ask(app, node, "raw", json!({"path": path, "offset": 0, "len": 1})).await.ok()?;
    let mut res = (mark(&file)? == *held).then(|| StatusCode::NOT_MODIFIED.into_response())?;
    dress(&mut res, &file, policy);
    Some(res)
}

/// Answer with a file: unchanged when the browser holds this version, else whole. `render` makes the start of the answer
/// from the file's first piece, with the headers that say what it is.
async fn serve(app: Arc<App>, headers: HeaderMap, node: String, path: Option<String>, policy: &'static str, render: impl FnOnce(&Value, Vec<u8>) -> (Vec<u8>, HeaderMap)) -> Result<Response, ApiError> {
    app.reader(&headers)?;
    serving(&app, &node)?;
    let path = path_arg(path)?;
    if let Some(res) = unchanged(&app, &headers, &node, &path, policy).await {
        return Ok(res);
    }
    let piece = pieces(app, headers, node, path);
    let (file, bytes) = piece(0).await?;
    let sent = bytes.len() as u64;
    let (head, kind) = render(&file, bytes);
    let mut res = whole(head, sent, file["size"].as_u64().unwrap_or(sent), piece);
    res.headers_mut().extend(kind);
    dress(&mut res, &file, policy);
    Ok(res)
}

async fn raw(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<RawQuery>) -> Result<Response, ApiError> {
    let download = matches!(q.download.as_deref(), Some("1" | "true"));
    serve(app, headers, node, q.path, "sandbox; default-src 'none'", |file, bytes| {
        let image = image_type(&bytes).filter(|_| !download);
        let mut kind = HeaderMap::from_iter([(header::CONTENT_TYPE, HeaderValue::from_static(image.unwrap_or("application/octet-stream")))]);
        if let Ok(v) = HeaderValue::from_str(&disposition(image.is_some(), file["name"].as_str().unwrap_or("file"))) {
            kind.insert(header::CONTENT_DISPOSITION, v);
        }
        (bytes, kind)
    })
    .await
}

/// Where a sealed page may get scripts, styles and fonts from: two hosts that serve nothing but published libraries.
pub const LIBRARIES: [&str; 2] = ["https://cdn.plot.ly", "https://cdnjs.cloudflare.com"];

/// The policy of a sealed page. `sandbox` with no `allow-same-origin` gives it an origin of its own wherever it opens, so it
/// holds none of Houston's cookies or storage. It reaches no network but [`LIBRARIES`]. [`refused`] must agree with it.
static SEAL: LazyLock<String> = LazyLock::new(|| {
    let libraries = LIBRARIES.join(" ");
    format!(
        "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob: data: {libraries}; \
         style-src 'unsafe-inline' data: blob: {libraries}; img-src data: blob:; font-src data: {libraries}; media-src data: blob:; worker-src blob:; \
         connect-src 'none'; form-action 'none'; base-uri 'none'; frame-ancestors 'self'"
    )
});

/// The addresses in an HTML or SVG page that [`SEAL`] refuses. It sees what the markup names, and not what a script loads.
pub fn refused(page: &str) -> Vec<String> {
    static HIDDEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<!--.*?-->|(<script\b[^>]*>).*?</script>").expect("valid regex"));
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<([a-z]+)\b((?:"[^"]*"|'[^']*'|[^>"'])*)>"#).expect("valid regex"));
    static ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)(?:^|[\s"'])([a-z:]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#).expect("valid regex"));
    static STYLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<style\b[^>]*>(.*?)</style>").expect("valid regex"));
    static CSS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)(?:@import\s+(?:url\()?|url\()\s*["']?([^"')\s;]+)"#).expect("valid regex"));
    let inside = |url: &str| ["data:", "blob:", "#", "about:"].iter().any(|p| url.get(..p.len()).is_some_and(|u| u.eq_ignore_ascii_case(p)));
    let library = |url: &str| {
        let url = url.strip_prefix("https:").unwrap_or(url);
        LIBRARIES.iter().any(|l| url.strip_prefix(&l["https:".len()..]).is_some_and(|rest| rest.starts_with('/')))
    };
    let mut found = BTreeSet::new();
    let mut check = |url: &str, code: bool| {
        let url = url.trim();
        if !url.is_empty() && !inside(url) && !(code && library(url)) {
            found.insert(url.to_string());
        }
    };
    let page = HIDDEN.replace_all(page, "$1");
    let mut css: Vec<String> = STYLE.captures_iter(&page).map(|c| c[1].to_string()).collect();
    for tag in TAG.captures_iter(&page) {
        let attrs: Vec<(String, &str)> = ATTR.captures_iter(tag.get(2).map_or("", |m| m.as_str())).map(|a| (a[1].to_ascii_lowercase(), a.get(2).or(a.get(3)).or(a.get(4)).map_or("", |m| m.as_str()))).collect();
        let get = |name: &str| attrs.iter().find(|(n, _)| n == name).map(|(_, v)| *v);
        css.extend(get("style").map(str::to_string));
        let (names, code): (&[&str], bool) = match tag[1].to_ascii_lowercase().as_str() {
            "script" => (&["src", "href", "xlink:href"], true),
            "link" if get("rel").is_some_and(|r| r.to_ascii_lowercase().contains("stylesheet")) => (&["href"], true),
            "img" | "video" | "audio" | "source" | "track" | "iframe" | "embed" | "input" => (&["src", "poster"], false),
            "object" => (&["data"], false),
            "image" => (&["href", "xlink:href"], false),
            _ => continue,
        };
        names.iter().filter_map(|n| get(n)).for_each(|url| check(url, code));
    }
    for sheet in &css {
        for c in CSS.captures_iter(sheet) {
            // A font may come from a library's host and a picture may not. The address alone does not tell which it is.
            check(&c[1], true);
        }
    }
    found.into_iter().collect()
}

/// Houston's part of a sealed page: it tells the page around it which spot the person picked. Houston's own page imports
/// the first file as a module.
const SPOTS: &str = include_str!("../pages/app/src/lib/spots.js");
const SEALED: &str = include_str!("sealed.js");

/// The head of a sealed page: Houston's script goes right after the doctype, which must stay first. An SVG becomes a page.
pub fn sealed_head(bytes: Vec<u8>, svg: bool) -> Vec<u8> {
    let script = format!("<script>(() => {{'use strict';\n{}{SEALED}}})();</script>", SPOTS.replace("export ", ""));
    let start = bytes.iter().position(|b| !b.is_ascii_whitespace() && ![0xef, 0xbb, 0xbf].contains(b)).unwrap_or(0);
    let starts = |at: usize, tag: &str| bytes.get(at..at + tag.len()).is_some_and(|b| b.eq_ignore_ascii_case(tag.as_bytes()));
    let past = |at: usize| bytes[at..].iter().position(|b| *b == b'>').map_or(at, |n| at + n + 1);
    if svg {
        let at = (start..bytes.len()).find(|i| starts(*i, "<svg")).unwrap_or(start);
        let page = "<!doctype html><meta charset=utf-8><style>html,body{margin:0;height:100%;background:#fff}svg{display:block;width:100%;height:100%}</style>";
        return [page.as_bytes(), script.as_bytes(), &bytes[at..]].concat();
    }
    let at = if starts(start, "<!doctype") { past(start) } else { start };
    [&bytes[..at], script.as_bytes(), &bytes[at..]].concat()
}

/// An HTML or SVG file as a page that runs, sealed off from Houston.
async fn sealed(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<PathQuery>) -> Result<Response, ApiError> {
    let svg = q.path.as_deref().is_some_and(|p| p.to_ascii_lowercase().ends_with(".svg"));
    let html = HeaderMap::from_iter([(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"))]);
    serve(app, headers, node, q.path, &SEAL, |_, bytes| (sealed_head(bytes, svg), html)).await
}

#[derive(Deserialize)]
struct UploadQuery {
    dir: Option<String>,
    name: Option<String>,
}

/// The body in pieces, each sent to the node as it fills, so no more than a piece or two is held here.
async fn upload(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<UploadQuery>, body: Body) -> Reply {
    app.own_page(&headers)?;
    let octets = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("application/octet-stream"));
    if !octets {
        return Err(ApiError::new(415, "content_type", "send application/octet-stream"));
    }
    serving(&app, &node)?;
    let (dir, name) = (path_arg(q.dir)?, path_arg(q.name)?);
    let too_big = || ApiError::new(413, "too_big", "over 64 MB");
    if headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<usize>().ok()).is_some_and(|n| n > UPLOAD_MAX) {
        return Err(too_big());
    }
    let send = |args: Value| {
        let (app, node, headers) = (app.clone(), node.clone(), &headers);
        async move {
            app.reader(headers)?;
            ask(&app, &node, "upload", args).await
        }
    };
    let (mut sent, mut id) = (0usize, None::<String>);
    let (mut stream, mut buf) = (body.into_data_stream(), Vec::<u8>::new());
    while let Some(chunk) = stream.next().await {
        buf.extend_from_slice(&chunk.map_err(|_| ApiError::new(400, "bad_body", "the upload broke off"))?);
        if sent + buf.len() > UPLOAD_MAX {
            return Err(too_big());
        }
        while buf.len() >= PIECE {
            let bytes: Vec<u8> = buf.drain(..PIECE).collect();
            let got = send(piece_args(&id, &dir, &name, sent, &bytes, false)).await?;
            (id, sent) = (got["id"].as_str().map(str::to_string), sent + bytes.len());
        }
    }
    let done = send(piece_args(&id, &dir, &name, sent, &buf, true)).await?;
    Ok(Json(json!({"path": done["path"]})))
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    use super::*;
    use crate::http::tests::{ask, json_headers, site, Site, HOST};

    fn say(site: &Site, verb: &str, answer: Value) {
        site.fake.say("mizar", verb, answer);
    }

    async fn get_raw(site: &Site, uri: &str, headers: &HeaderMap) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut request = Request::builder().uri(uri).header(header::HOST, HOST).body(Body::empty()).unwrap();
        request.headers_mut().extend(headers.clone());
        let res = site.router.clone().oneshot(request).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        (status, headers, to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    async fn post_octets(site: &Site, uri: &str, headers: &HeaderMap, body: Vec<u8>) -> (StatusCode, Value) {
        let mut request = Request::builder().method(Method::POST).uri(uri).header(header::HOST, HOST).header(header::CONTENT_TYPE, "application/octet-stream").body(Body::from(body)).unwrap();
        request.headers_mut().extend(headers.clone());
        let res = site.router.clone().oneshot(request).await.unwrap();
        let status = res.status();
        (status, serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap_or(Value::Null))
    }

    #[tokio::test]
    async fn every_route_wants_the_sign_in_and_an_upload_wants_the_pages_origin() {
        let site = site();
        let none = HeaderMap::new();
        for uri in ["list", "text?path=~/a", "raw?path=~/a", "sealed?path=~/a"] {
            let uri = format!("/api/files/mizar/{uri}");
            assert_eq!(ask(&site, Method::GET, &uri, &none, HOST, "").await.0, StatusCode::UNAUTHORIZED, "{uri}");
        }
        let up = "/api/files/mizar/upload?dir=~/d&name=n";
        assert_eq!(post_octets(&site, up, &none, vec![1]).await.0, StatusCode::UNAUTHORIZED);
        let mut foreign = site.signed_in.clone();
        foreign.insert(header::ORIGIN, HeaderValue::from_static("https://evil.test"));
        assert_eq!(post_octets(&site, up, &foreign, vec![1]).await.0, StatusCode::FORBIDDEN);
        assert!(site.fake.calls.lock().unwrap().iter().all(|c| c.1 != TOOL), "nothing reached a node");
    }

    #[tokio::test]
    async fn a_node_that_does_not_serve_the_tool_is_unknown() {
        let site = site();
        let (status, _, body) = ask(&site, Method::GET, "/api/files/elsewhere/list", &site.signed_in, HOST, "").await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_node")));
    }

    #[tokio::test]
    async fn a_node_refusal_keeps_its_meaning() {
        let site = site();
        for (code, status) in [("not_text", 415), ("denied", 403), ("not_found", 404), ("too_big", 413)] {
            say(&site, "text", json!({"ok": false, "code": code, "detail": "d"}));
            let (got, _, body) = ask(&site, Method::GET, "/api/files/mizar/text?path=~/a", &site.signed_in, HOST, "").await;
            assert_eq!((got.as_u16(), body["error"].as_str()), (status, Some(code)));
        }
    }

    fn piece(bytes: &[u8], size: usize, name: &str) -> Value {
        json!({"name": name, "size": size, "b64": B64.encode(bytes), "eof": true})
    }

    #[tokio::test]
    async fn a_file_is_inline_only_when_its_first_bytes_are_a_raster_image() {
        let site = site();
        let png = b"\x89PNG\r\n\x1a\n....";
        let cases: [(&str, &[u8], &str, bool); 6] = [
            ("pic.png", png, "image/png", true),
            ("evil.png", b"<html><script>alert(1)</script>", "application/octet-stream", false),
            ("x.svg", b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'/>", "application/octet-stream", false),
            ("page.html", b"<!doctype html><script>fetch('/api/me')</script>", "application/octet-stream", false),
            ("photo.jpg", b"\xff\xd8\xff\xe0jfif", "image/jpeg", true),
            ("w.webp", b"RIFF\x04\0\0\0WEBPVP8 ", "image/webp", true),
        ];
        for (name, bytes, mime, inline) in cases {
            say(&site, "raw", piece(bytes, bytes.len(), name));
            let (status, h, body) = get_raw(&site, &format!("/api/files/mizar/raw?path=~/{name}"), &site.signed_in).await;
            assert_eq!((status, body.as_slice()), (StatusCode::OK, bytes), "{name}");
            assert_eq!(h[header::CONTENT_TYPE], mime, "{name}");
            assert_eq!(h[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("inline"), inline, "{name}");
            assert_eq!(h[header::CONTENT_SECURITY_POLICY], "sandbox; default-src 'none'", "{name}");
            assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            if !inline {
                assert!(h[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("attachment; filename=\""), "{name}");
            }
        }
        say(&site, "raw", piece(png, png.len(), "pic.png"));
        let (_, h, _) = get_raw(&site, "/api/files/mizar/raw?path=~/pic.png&download=1", &site.signed_in).await;
        assert_eq!((h[header::CONTENT_TYPE].to_str().unwrap(), h[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("attachment")), ("application/octet-stream", true));
        say(&site, "raw", piece(b"x", 1, "a\"b\r\nSet-Cookie: x.txt"));
        let (_, h, _) = get_raw(&site, "/api/files/mizar/raw?path=~/n", &site.signed_in).await;
        let line = h[header::CONTENT_DISPOSITION].to_str().unwrap();
        assert!(line.starts_with("attachment; filename=\"a_b__Set-Cookie_ x.txt\"") && !line.contains('\n'), "{line}");
    }

    /// The page's origin holds the sign-in. Without the seal, any HTML an agent writes could act as Tony.
    #[tokio::test]
    async fn a_sealed_page_runs_in_an_origin_of_its_own_and_reaches_no_network_but_two_library_hosts() {
        let site = site();
        let html = b"<!DOCTYPE html><script>go()</script>";
        for (name, bytes, starts) in [("a.html", html.as_slice(), "<!DOCTYPE html><script>"), ("b.html", b"<p>x</p>", "<script>"), ("c.svg", b"<?xml version='1.0'?><svg></svg>", "<!doctype html>")] {
            site.fake.script("mizar", "raw", vec![Ok(piece(bytes, bytes.len() + 3, name)), Ok(piece(b"end", bytes.len() + 3, name))]);
            let (status, h, body) = get_raw(&site, &format!("/api/files/mizar/sealed?path=~/{name}"), &site.signed_in).await;
            let body = String::from_utf8(body).unwrap();
            assert!(status == StatusCode::OK && body.starts_with(starts) && body.ends_with("end") && !body.contains("<?xml"), "{name}");
            assert_eq!(h[header::CONTENT_LENGTH].to_str().unwrap(), body.len().to_string());
            let policy: Vec<&str> = h[header::CONTENT_SECURITY_POLICY].to_str().unwrap().split(';').map(str::trim).collect();
            assert_eq!(policy[0], "sandbox allow-scripts", "no same origin, no popups, no top navigation");
            for rule in ["default-src 'none'", "connect-src 'none'", "form-action 'none'", "base-uri 'none'", "frame-ancestors 'self'"] {
                assert!(policy.contains(&rule), "{rule}");
            }
            assert!(!policy.iter().any(|r| r.contains("'self'") && !r.starts_with("frame-ancestors")), "{policy:?}");
            for rule in &policy {
                let hosts: Vec<&str> = rule.split(' ').filter(|w| w.contains('.') || w.contains("//") || w.contains('*')).collect();
                let code = ["script-src ", "style-src ", "font-src "].iter().any(|r| rule.starts_with(r));
                assert_eq!(hosts, if code { vec!["https://cdn.plot.ly", "https://cdnjs.cloudflare.com"] } else { vec![] }, "{rule}");
            }
            assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        }
        let mut zipped = site.signed_in.clone();
        zipped.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        site.fake.script("mizar", "raw", vec![Ok(piece(html, html.len(), "a.html"))]);
        let (_, h, body) = get_raw(&site, "/api/files/mizar/sealed?path=~/a.html", &zipped).await;
        assert!(h[header::CONTENT_ENCODING] == "gzip" && body.len() > 18, "a browser asks for compression, and the page comes whole");
        let (_, h, _) = ask(&site, Method::GET, "/api/me", &site.signed_in, HOST, "").await;
        assert!(h[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("frame-src 'self' https://auth.example.test;"), "the page may frame it");
    }

    #[test]
    fn a_page_is_checked_for_addresses_that_the_seal_refuses() {
        let page = r##"<!doctype html><link rel="icon" href="fav.ico"><link rel=stylesheet href=main.css>
            <link rel="stylesheet" href="https://cdnjs.cloudflare.com/x.css"><script src="https://cdn.plot.ly/plotly-3.0.0.min.js" integrity="sha256-x" crossorigin="anonymous"></script>
            <script src="//cdn.plot.ly/a.js"></script><script src="https://cdn.plot.ly.evil.test/a.js"></script><script>const t = '<img src="made.png">';</script>
            <!-- <img src="old.png"> --><img alt="a > b" data-src="lazy.png" src='pics/a.png'><img src="data:image/png;base64,AA"><img src="https://cdn.plot.ly/logo.png">
            <video poster="p.jpg" src="blob:x"></video><a href="https://example.test">out</a><use href="#mark"/>
            <style>@import "print.css"; @font-face { src: url(https://cdnjs.cloudflare.com/f.woff2) } p { background: url('bg.png') }</style><p style="background:url(in.png);fill:url(#g)">see url(no.png)</p>"##;
        assert_eq!(refused(page), ["bg.png", "https://cdn.plot.ly.evil.test/a.js", "https://cdn.plot.ly/logo.png", "in.png", "main.css", "p.jpg", "pics/a.png", "print.css"]);
        assert_eq!(refused(r#"<svg><image xlink:href="photo.jpg"/></svg>"#), ["photo.jpg"]);
    }

    #[tokio::test]
    async fn a_browser_that_holds_this_version_gets_no_content_and_the_same_policy() {
        let site = site();
        let version = |at: i64| {
            let mut file = piece(b"<p>x</p>", 8, "a.html");
            file["mtime"] = json!(at);
            file
        };
        for route in ["raw", "sealed"] {
            let uri = format!("/api/files/mizar/{route}?path=~/a.html");
            say(&site, "raw", version(5));
            let (_, first, _) = get_raw(&site, &uri, &site.signed_in).await;
            assert_eq!(first[header::CACHE_CONTROL], "private, no-cache");
            let mut held = site.signed_in.clone();
            held.insert(header::IF_NONE_MATCH, first[header::ETAG].clone());
            held.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
            site.fake.calls.lock().unwrap().clear();
            let (status, h, body) = get_raw(&site, &uri, &held).await;
            assert_eq!((status, body.len()), (StatusCode::NOT_MODIFIED, 0), "{route}");
            for name in [header::ETAG, header::CACHE_CONTROL, header::CONTENT_SECURITY_POLICY] {
                assert_eq!(h[&name], first[&name], "{route}: a browser puts these on the page it holds");
            }
            assert!(site.fake.calls.lock().unwrap().iter().filter(|c| c.1 == TOOL).all(|c| c.3["len"] == 1), "the node reads no content");
            let mut out = held.clone();
            out.remove(header::COOKIE);
            assert_eq!(get_raw(&site, &uri, &out).await.0, StatusCode::UNAUTHORIZED);
            say(&site, "raw", version(6));
            assert_eq!(get_raw(&site, &uri, &held).await.0, StatusCode::OK, "{route}: a changed file comes whole");
        }
    }

    #[tokio::test]
    async fn a_big_file_comes_in_pieces_and_a_file_that_shrinks_breaks_the_answer() {
        let site = site();
        let all: Vec<u8> = (0..30u8).collect();
        site.fake.script("mizar", "raw", vec![Ok(piece(&all[..10], 30, "f")), Ok(piece(&all[10..20], 30, "f")), Ok(piece(&all[20..], 30, "f"))]);
        let (status, h, body) = get_raw(&site, "/api/files/mizar/raw?path=~/f", &site.signed_in).await;
        assert_eq!((status, body, h[header::CONTENT_LENGTH].to_str().unwrap()), (StatusCode::OK, all.clone(), "30"));
        site.fake.script("mizar", "raw", vec![Ok(piece(&all[..10], 30, "f")), Ok(piece(b"", 10, "f"))]);
        let mut request = Request::builder().uri("/api/files/mizar/raw?path=~/f").header(header::HOST, HOST).body(Body::empty()).unwrap();
        request.headers_mut().extend(site.signed_in.clone());
        let res = site.router.clone().oneshot(request).await.unwrap();
        assert!(to_bytes(res.into_body(), usize::MAX).await.is_err(), "a short body is an error, not a complete file");
    }

    #[tokio::test]
    async fn an_upload_goes_to_the_node_in_pieces() {
        let site = site();
        site.fake.script("mizar", "upload", vec![Ok(json!({"id": "u1"})), Ok(json!({"id": "u1"})), Ok(json!({"path": "/h/d/n (1)"}))]);
        let body = vec![7u8; PIECE * 2 + 5];
        let (status, got) = post_octets(&site, "/api/files/mizar/upload?dir=~/d&name=n", &site.signed_in, body).await;
        assert_eq!((status, got["path"].as_str()), (StatusCode::OK, Some("/h/d/n (1)")));
        let calls: Vec<Value> = site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == "upload").map(|c| c.3.clone()).collect();
        let shape: Vec<(Option<&str>, u64, bool)> = calls.iter().map(|c| (c["id"].as_str(), c["offset"].as_u64().unwrap(), c["last"].as_bool().unwrap())).collect();
        assert_eq!(shape, [(None, 0, false), (Some("u1"), PIECE as u64, false), (Some("u1"), 2 * PIECE as u64, true)]);
        let (status, _) = post_octets(&site, "/api/files/mizar/upload?name=n", &site.signed_in, vec![1]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a folder is needed");
        let (status, _, _) = ask(&site, Method::POST, "/api/files/mizar/upload?dir=~/d&name=n", &json_headers(&site.signed_in), HOST, "x").await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "only octet-stream");
    }

    #[test]
    fn download_names_cannot_break_the_header() {
        let line = disposition(false, "r\u{e9}sum\u{e9} \"x\".txt");
        assert_eq!(line, "attachment; filename=\"r_sum_ _x_.txt\"; filename*=UTF-8''r%C3%A9sum%C3%A9%20%22x%22.txt");
    }
}
