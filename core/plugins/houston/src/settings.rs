//! What Tony sets on the Systems page: the group of each machine and the services he hides, kept in the state folder.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::http::{json_body, ApiError, App};
use crate::machines::node_name;
use crate::util::lock;

const GROUPS_MAX: usize = 100;
const HIDDEN_MAX: usize = 200;
const SERVICE_MAX: usize = 100;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Group {
    Personal,
    Service,
    Lab,
    Hpc,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Kept {
    version: u64,
    groups: BTreeMap<String, Group>,
    hidden: Vec<String>,
}

/// A change against `version`. A field that is left out stays.
#[derive(Deserialize)]
pub struct Change {
    version: u64,
    groups: Option<BTreeMap<String, Group>>,
    hidden: Option<Vec<String>>,
}

pub struct Prefs {
    file: PathBuf,
    kept: Mutex<Kept>,
}

impl Prefs {
    /// A missing file starts empty. An unreadable one is an error, so that a save does not write over it.
    pub fn open(file: PathBuf) -> anyhow::Result<Prefs> {
        let kept = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Kept::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Prefs { file, kept: Mutex::new(kept) })
    }

    fn save(&self, change: Change) -> Result<Kept, ApiError> {
        let groups_ok = change.groups.as_ref().is_none_or(|g| g.len() <= GROUPS_MAX && g.keys().all(|n| node_name(n)));
        let hidden_ok = change.hidden.as_ref().is_none_or(|h| h.len() <= HIDDEN_MAX && h.iter().all(|s| !s.is_empty() && s.len() <= SERVICE_MAX));
        if !groups_ok || !hidden_ok {
            return Err(ApiError::new(400, "bad_settings", "groups are by machine, and hidden lists services"));
        }
        let mut kept = lock(&self.kept);
        if change.version != kept.version {
            return Err(ApiError::new(409, "changed", "the settings changed on another page"));
        }
        let next = Kept { version: kept.version + 1, groups: change.groups.unwrap_or_else(|| kept.groups.clone()), hidden: change.hidden.unwrap_or_else(|| kept.hidden.clone()) };
        let tmp = self.file.with_extension("tmp");
        let written = serde_json::to_vec(&next).map_err(std::io::Error::from).and_then(|bytes| std::fs::write(&tmp, bytes)).and_then(|_| std::fs::rename(&tmp, &self.file));
        written.map_err(|_| ApiError::new(500, "store", "Houston could not keep the settings"))?;
        *kept = next.clone();
        Ok(next)
    }
}

pub async fn read(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Kept>, ApiError> {
    app.reader(&headers)?;
    Ok(Json(lock(&app.prefs.kept).clone()))
}

pub async fn save(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Result<Json<Kept>, ApiError> {
    app.own_page(&headers)?;
    app.prefs.save(json_body(&headers, &body)?).map(Json)
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};
    use serde_json::json;

    use super::*;
    use crate::http::tests::{ask, json_headers, site, HOST};

    #[tokio::test]
    async fn settings_are_kept_and_a_stale_page_changes_nothing() {
        let site = site();
        let (uri, headers) = ("/api/settings", json_headers(&site.signed_in));
        assert_eq!(ask(&site, Method::GET, uri, &headers, HOST, "").await.2, json!({"version": 0, "groups": {}, "hidden": []}));
        let first = r#"{"version": 0, "groups": {"mizar": "personal"}, "hidden": ["stt"]}"#;
        assert_eq!(ask(&site, Method::POST, uri, &json_headers(&HeaderMap::new()), HOST, first).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(&site, Method::POST, uri, &headers, HOST, first).await.0, StatusCode::OK);
        assert_eq!(ask(&site, Method::POST, uri, &headers, HOST, first).await.0, StatusCode::CONFLICT);
        assert_eq!(ask(&site, Method::POST, uri, &headers, HOST, r#"{"version": 1, "groups": {"mizar": "attic"}}"#).await.0, StatusCode::BAD_REQUEST);
        let want = json!({"version": 2, "groups": {"mizar": "personal"}, "hidden": []});
        assert_eq!(ask(&site, Method::POST, uri, &headers, HOST, r#"{"version": 1, "hidden": []}"#).await.2, want);
        let again = Prefs::open(site.app.prefs.file.clone()).unwrap();
        assert_eq!(serde_json::to_value(&*lock(&again.kept)).unwrap(), want);
    }
}
