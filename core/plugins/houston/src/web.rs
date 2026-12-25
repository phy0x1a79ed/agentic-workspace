//! The page: files from the version `<state>/web/current` names, else the build that came with the plugin.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, Uri};
use axum::response::{IntoResponse, Redirect, Response};

use crate::http::{ApiError, App};

const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const BUNDLED: &str = "bundled";
/// Files that need no sign-in: Chrome reads the manifest without cookies when it decides whether Houston can be installed.
const OPEN: [&str; 4] = ["/manifest.webmanifest", "/icon.svg", "/icon-180.png", "/icon-512.png"];

pub struct Web {
    /// `<state>/web`, which holds `current` and one folder per version.
    versions: PathBuf,
    bundled: PathBuf,
}

/// Whether `name` is one plain path segment: no dot first, and nothing but letters, digits and `._~-`.
fn plain(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
}

/// The segments of a request path, or None when any is not plain. `/` has none.
fn segments(path: &str) -> Option<Vec<&str>> {
    let rest = path.strip_prefix('/')?;
    if rest.is_empty() {
        return Some(vec![]);
    }
    rest.split('/').all(plain).then(|| rest.split('/').collect())
}

impl Web {
    pub fn new(state_dir: &Path, plugin_dir: Option<&Path>) -> Web {
        let bundled = plugin_dir.map(|d| d.join("pages/app/dist")).unwrap_or_else(|| PathBuf::from("pages/app/dist"));
        Web { versions: state_dir.join("web"), bundled }
    }

    /// The folder to serve from and its version, read afresh so an update needs no restart.
    pub async fn root(&self) -> (PathBuf, String) {
        let named = tokio::fs::read_to_string(self.versions.join("current")).await.ok();
        match named.as_deref().map(str::trim).filter(|v| plain(v)) {
            Some(version) if self.versions.join(version).is_dir() => (self.versions.join(version), version.to_string()),
            _ => (self.bundled.clone(), BUNDLED.to_string()),
        }
    }
}

fn wants_html(headers: &HeaderMap) -> bool {
    headers.get(header::ACCEPT).and_then(|a| a.to_str().ok()).is_some_and(|a| a.contains("text/html"))
}

fn file(body: Vec<u8>, name: &str, cache: &'static str) -> Response {
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let mut res = body.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(mime.as_ref()).unwrap_or(HeaderValue::from_static("application/octet-stream")));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    res
}

/// Everything no route took: the page's files, for a signed-in browser unless they are `OPEN`.
pub async fn serve(State(app): State<Arc<App>>, method: Method, headers: HeaderMap, uri: Uri) -> Response {
    let path = uri.path();
    // The page's service worker takes a shared picture before it gets here. Without the worker the page opens and says that the picture is lost.
    if path == "/shared" {
        return Redirect::to("/?shared").into_response();
    }
    if !OPEN.contains(&path) && app.gate.may_read(&headers).is_err() {
        return if wants_html(&headers) && method == Method::GET {
            Redirect::to(&app.gate.sign_in_url(path)).into_response()
        } else {
            app.refuse(crate::gate::Refusal::SignIn).into_response()
        };
    }
    let not_found = || ApiError::new(404, "not_found", "no such page").into_response();
    let Some(parts) = segments(path).filter(|_| method == Method::GET && !path.starts_with("/api/")) else { return not_found() };
    let (root, _) = app.web.root().await;
    let name = if parts.is_empty() { "index.html".to_string() } else { parts.join("/") };
    if let Ok(body) = tokio::fs::read(root.join(&name)).await {
        let cache = if name.starts_with("assets/") { IMMUTABLE } else { "no-store" };
        return file(body, &name, cache);
    }
    match tokio::fs::read(root.join("index.html")).await {
        Ok(body) if wants_html(&headers) => file(body, "index.html", "no-store"),
        _ => not_found(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_paths_name_files() {
        assert_eq!(segments("/"), Some(vec![]));
        assert_eq!(segments("/assets/app-1a2b.js"), Some(vec!["assets", "app-1a2b.js"]));
        for bad in ["/../secret", "/a/../b", "/.env", "/a//b", "/a/", "/%2e%2e/x", "/a\\b", "/a:b", "relative"] {
            assert_eq!(segments(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn the_named_version_serves_and_a_missing_one_falls_back_to_the_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let web = Web::new(dir.path(), Some(Path::new("/plugin")));
        assert_eq!(web.root().await.1, "bundled");
        std::fs::create_dir_all(dir.path().join("web/v2")).unwrap();
        std::fs::write(dir.path().join("web/current"), "v2\n").unwrap();
        assert_eq!(web.root().await, (dir.path().join("web/v2"), "v2".to_string()));
        std::fs::write(dir.path().join("web/current"), "../v2").unwrap();
        assert_eq!(web.root().await.1, "bundled");
    }
}
