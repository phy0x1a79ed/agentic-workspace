//! The file routes (docs/harness-chat/API.md): each asks the `houston-node` of a node, which does the work.
//!
//! Reading needs the sign-in, and a change needs the open lock. A file leaves as an image the page may show, or
//! as a download that no browser runs: the page's origin holds the sign-in, so no served file may run there.

use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::fleet::CallError;
use crate::http::{json_body, ApiError, App};

const TOOL: &str = "houston-node";
const CALL: Duration = Duration::from_secs(30);
const PIECE: usize = 512 * 1024;
const RAW_PIECE: u64 = 1 << 20;
const UPLOAD_MAX: usize = 64 << 20;
const WRITE_BODY: usize = 3 << 20;
const PATH_MAX: usize = 4096;

type Reply = Result<Json<Value>, ApiError>;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/files/{node}/list", get(list))
        .route("/api/files/{node}/text", get(text))
        .route("/api/files/{node}/raw", get(raw))
        .route("/api/files/{node}/changes", get(changes))
        .route("/api/files/{node}/diff", get(diff))
        .route("/api/files/{node}/write", post(write).layer(DefaultBodyLimit::max(WRITE_BODY)))
        .route("/api/files/{node}/mkdir", post(mkdir))
        .route("/api/files/{node}/rename", post(rename))
        .route("/api/files/{node}/delete", post(delete))
        .route("/api/files/{node}/upload", post(upload))
}

fn status_of(code: &str) -> u16 {
    match code {
        "not_found" | "not_repo" => 404,
        "denied" => 403,
        "bad_path" | "bad_name" | "bad_piece" | "not_file" => 400,
        "not_text" => 415,
        "too_big" => 413,
        "changed" | "exists" => 409,
        "busy" => 429,
        "git" => 502,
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

async fn ask(app: &App, node: &str, verb: &str, args: Value) -> Result<Value, ApiError> {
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

async fn list(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<PathQuery>) -> Reply {
    app.reader(&headers)?;
    serving(&app, &node)?;
    Ok(Json(ask(&app, &node, "list", json!({"path": path_arg(q.path.or(Some("~".into())))?})).await?))
}

async fn text(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<PathQuery>) -> Reply {
    app.reader(&headers)?;
    serving(&app, &node)?;
    Ok(Json(ask(&app, &node, "text", json!({"path": path_arg(q.path)?})).await?))
}

async fn changes(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<PathQuery>) -> Reply {
    app.reader(&headers)?;
    serving(&app, &node)?;
    Ok(Json(ask(&app, &node, "changes", json!({"path": path_arg(q.path.or(Some("~".into())))?})).await?))
}

async fn diff(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<PathQuery>) -> Reply {
    app.reader(&headers)?;
    serving(&app, &node)?;
    Ok(Json(ask(&app, &node, "diff", json!({"path": path_arg(q.path)?})).await?))
}

/// The raster image type a file's first bytes show, which is all a page may display. Its name and its type say nothing.
fn image_type(head: &[u8]) -> Option<&'static str> {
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

/// The bytes of a file, fetched in pieces as the browser takes them.
async fn raw(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<RawQuery>) -> Result<Response, ApiError> {
    app.reader(&headers)?;
    serving(&app, &node)?;
    let path = path_arg(q.path)?;
    let piece = move |offset: u64| {
        let (app, node, path) = (app.clone(), node.clone(), path.clone());
        async move {
            let got = ask(&app, &node, "raw", json!({"path": path, "offset": offset, "len": RAW_PIECE})).await?;
            let bytes = B64.decode(got["b64"].as_str().unwrap_or_default()).map_err(|_| ApiError::new(502, "node", "a piece that is not base64"))?;
            Ok::<_, ApiError>((got, bytes))
        }
    };
    let (first, bytes) = piece(0).await?;
    let size = first["size"].as_u64().unwrap_or(bytes.len() as u64);
    let image = image_type(&bytes).filter(|_| !matches!(q.download.as_deref(), Some("1" | "true")));
    let mut res = Body::from_stream(futures_util::stream::unfold((Some(bytes), 0u64, piece), move |(held, mut offset, piece)| async move {
        let bytes = match held {
            Some(bytes) => bytes,
            None if offset >= size => return None,
            None => match piece(offset).await {
                Ok((_, bytes)) if !bytes.is_empty() => bytes,
                _ => return Some((Err(std::io::Error::other("the file changed while it was sent")), (None, size, piece))),
            },
        };
        offset += bytes.len() as u64;
        Some((Ok::<_, std::io::Error>(Bytes::from(bytes)), (None, offset, piece)))
    }))
    .into_response();
    let name = first["name"].as_str().unwrap_or("file");
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(image.unwrap_or("application/octet-stream")));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    if let Ok(v) = HeaderValue::from_str(&disposition(image.is_some(), name)) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox; default-src 'none'"));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    Ok(res)
}

#[derive(Deserialize)]
struct Write {
    path: String,
    text: String,
    hash: Option<String>,
}

async fn write(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, body: Bytes) -> Reply {
    app.actor(&headers)?;
    let Write { path, text, hash } = json_body(&headers, &body)?;
    serving(&app, &node)?;
    Ok(Json(ask(&app, &node, "write", json!({"path": path_arg(Some(path))?, "text": text, "hash": hash})).await?))
}

#[derive(Deserialize)]
struct Target {
    path: String,
    to: Option<String>,
}

async fn change(app: &App, node: &str, headers: &HeaderMap, body: &Bytes, verb: &str) -> Reply {
    app.actor(headers)?;
    let Target { path, to } = json_body(headers, body)?;
    serving(app, node)?;
    let mut args = json!({"path": path_arg(Some(path))?});
    if verb == "rename" {
        args["to"] = json!(path_arg(to)?);
    }
    ask(app, node, verb, args).await?;
    Ok(Json(json!({})))
}

async fn mkdir(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, body: Bytes) -> Reply {
    change(&app, &node, &headers, &body, "mkdir").await
}

async fn rename(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, body: Bytes) -> Reply {
    change(&app, &node, &headers, &body, "rename").await
}

async fn delete(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, body: Bytes) -> Reply {
    change(&app, &node, &headers, &body, "delete").await
}

#[derive(Deserialize)]
struct UploadQuery {
    dir: Option<String>,
    name: Option<String>,
}

/// The body in pieces, each sent to the node as it fills, so no more than a piece or two is held here.
async fn upload(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<UploadQuery>, body: Body) -> Reply {
    app.actor(&headers)?;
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
        let (app, node, dir) = (app.clone(), node.clone(), dir.clone());
        async move {
            match ask(&app, &node, "upload", args.clone()).await {
                Err(e) if e.status == 404 && args["id"].is_null() => {
                    ask(&app, &node, "mkdir", json!({"path": dir, "parents": true})).await?;
                    ask(&app, &node, "upload", args).await
                }
                other => other,
            }
        }
    };
    let (mut sent, mut id) = (0usize, None::<String>);
    let args = |id: &Option<String>, offset: usize, bytes: &[u8], last: bool| json!({"id": id, "dir": dir, "name": name, "offset": offset, "b64": B64.encode(bytes), "last": last});
    let (mut stream, mut buf) = (body.into_data_stream(), Vec::<u8>::new());
    while let Some(chunk) = stream.next().await {
        buf.extend_from_slice(&chunk.map_err(|_| ApiError::new(400, "bad_body", "the upload broke off"))?);
        if sent + buf.len() > UPLOAD_MAX {
            return Err(too_big());
        }
        while buf.len() >= PIECE {
            let bytes: Vec<u8> = buf.drain(..PIECE).collect();
            let got = send(args(&id, sent, &bytes, false)).await?;
            (id, sent) = (got["id"].as_str().map(str::to_string), sent + bytes.len());
        }
    }
    let done = send(args(&id, sent, &buf, true)).await?;
    Ok(Json(json!({"path": done["path"]})))
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use axum::http::{Method, Request, StatusCode};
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
    async fn every_route_wants_the_sign_in_and_each_change_wants_the_lock() {
        let site = site();
        let none = HeaderMap::new();
        for uri in ["list", "text?path=~/a", "raw?path=~/a", "changes", "diff?path=~/a"] {
            let uri = format!("/api/files/mizar/{uri}");
            assert_eq!(ask(&site, Method::GET, &uri, &none, HOST, "").await.0, StatusCode::UNAUTHORIZED, "{uri}");
        }
        let body = r#"{"path": "~/a", "to": "~/b", "text": "x", "hash": null}"#;
        for verb in ["write", "mkdir", "rename", "delete"] {
            let uri = format!("/api/files/mizar/{verb}");
            assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&none), HOST, body).await.0, StatusCode::UNAUTHORIZED, "{verb} with no sign-in");
            assert_eq!(ask(&site, Method::POST, &uri, &json_headers(&site.locked), HOST, body).await.0, StatusCode::LOCKED, "{verb} with the lock closed");
            let mut foreign = json_headers(&site.unlocked);
            foreign.insert(header::ORIGIN, HeaderValue::from_static("https://evil.test"));
            assert_eq!(ask(&site, Method::POST, &uri, &foreign, HOST, body).await.0, StatusCode::FORBIDDEN, "{verb} from another page");
        }
        let up = "/api/files/mizar/upload?dir=~/d&name=n";
        assert_eq!(post_octets(&site, up, &none, vec![1]).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(post_octets(&site, up, &site.locked, vec![1]).await.0, StatusCode::LOCKED);
        assert!(site.fake.calls.lock().unwrap().iter().all(|c| c.1 != TOOL), "nothing reached a node");
    }

    #[tokio::test]
    async fn a_node_that_does_not_serve_the_tool_is_unknown() {
        let site = site();
        let (status, _, body) = ask(&site, Method::GET, "/api/files/elsewhere/list", &site.locked, HOST, "").await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::NOT_FOUND, Some("no_node")));
    }

    #[tokio::test]
    async fn a_node_refusal_keeps_its_meaning() {
        let site = site();
        let uri = "/api/files/mizar/write";
        let body = r#"{"path": "~/a", "text": "x", "hash": "old"}"#;
        for (code, status) in [("changed", 409), ("denied", 403), ("not_found", 404), ("too_big", 413), ("exists", 409)] {
            say(&site, "write", json!({"ok": false, "code": code, "detail": "d"}));
            let (got, _, body) = ask(&site, Method::POST, uri, &json_headers(&site.unlocked), HOST, body).await;
            assert_eq!((got.as_u16(), body["error"].as_str()), (status, Some(code)));
        }
        say(&site, "write", json!({"hash": "h2", "mtime": 5}));
        let (got, _, body) = ask(&site, Method::POST, uri, &json_headers(&site.unlocked), HOST, body).await;
        assert_eq!((got, body["hash"].as_str()), (StatusCode::OK, Some("h2")));
        let sent = site.fake.calls.lock().unwrap().last().cloned().unwrap();
        assert_eq!((sent.1.as_str(), sent.3["hash"].as_str()), (TOOL, Some("old")));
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
            let (status, h, body) = get_raw(&site, &format!("/api/files/mizar/raw?path=~/{name}"), &site.locked).await;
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
        let (_, h, _) = get_raw(&site, "/api/files/mizar/raw?path=~/pic.png&download=1", &site.locked).await;
        assert_eq!((h[header::CONTENT_TYPE].to_str().unwrap(), h[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("attachment")), ("application/octet-stream", true));
        say(&site, "raw", piece(b"x", 1, "a\"b\r\nSet-Cookie: x.txt"));
        let (_, h, _) = get_raw(&site, "/api/files/mizar/raw?path=~/n", &site.locked).await;
        let line = h[header::CONTENT_DISPOSITION].to_str().unwrap();
        assert!(line.starts_with("attachment; filename=\"a_b__Set-Cookie_ x.txt\"") && !line.contains('\n'), "{line}");
    }

    #[tokio::test]
    async fn a_big_file_comes_in_pieces_and_a_file_that_shrinks_breaks_the_answer() {
        let site = site();
        let all: Vec<u8> = (0..30u8).collect();
        site.fake.script("mizar", "raw", vec![Ok(piece(&all[..10], 30, "f")), Ok(piece(&all[10..20], 30, "f")), Ok(piece(&all[20..], 30, "f"))]);
        let (status, h, body) = get_raw(&site, "/api/files/mizar/raw?path=~/f", &site.locked).await;
        assert_eq!((status, body, h[header::CONTENT_LENGTH].to_str().unwrap()), (StatusCode::OK, all.clone(), "30"));
        site.fake.script("mizar", "raw", vec![Ok(piece(&all[..10], 30, "f")), Ok(piece(b"", 10, "f"))]);
        let mut request = Request::builder().uri("/api/files/mizar/raw?path=~/f").header(header::HOST, HOST).body(Body::empty()).unwrap();
        request.headers_mut().extend(site.locked.clone());
        let res = site.router.clone().oneshot(request).await.unwrap();
        assert!(to_bytes(res.into_body(), usize::MAX).await.is_err(), "a short body is an error, not a complete file");
    }

    #[tokio::test]
    async fn an_upload_goes_to_the_node_in_pieces_under_the_lock() {
        let site = site();
        site.fake.script("mizar", "upload", vec![Ok(json!({"id": "u1"})), Ok(json!({"id": "u1"})), Ok(json!({"path": "/h/d/n (1)"}))]);
        let body = vec![7u8; PIECE * 2 + 5];
        let (status, got) = post_octets(&site, "/api/files/mizar/upload?dir=~/d&name=n", &site.unlocked, body).await;
        assert_eq!((status, got["path"].as_str()), (StatusCode::OK, Some("/h/d/n (1)")));
        let calls: Vec<Value> = site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == "upload").map(|c| c.3.clone()).collect();
        let shape: Vec<(Option<&str>, u64, bool)> = calls.iter().map(|c| (c["id"].as_str(), c["offset"].as_u64().unwrap(), c["last"].as_bool().unwrap())).collect();
        assert_eq!(shape, [(None, 0, false), (Some("u1"), PIECE as u64, false), (Some("u1"), 2 * PIECE as u64, true)]);
        let (status, _) = post_octets(&site, "/api/files/mizar/upload?name=n", &site.unlocked, vec![1]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a folder is needed");
        let (status, _, _) = ask(&site, Method::POST, "/api/files/mizar/upload?dir=~/d&name=n", &json_headers(&site.unlocked), HOST, "x").await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "only octet-stream");
    }

    #[test]
    fn download_names_cannot_break_the_header() {
        let line = disposition(false, "r\u{e9}sum\u{e9} \"x\".txt");
        assert_eq!(line, "attachment; filename=\"r_sum_ _x_.txt\"; filename*=UTF-8''r%C3%A9sum%C3%A9%20%22x%22.txt");
    }
}
