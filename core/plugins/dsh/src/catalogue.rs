//! What the DeepSeek harness can start a session on (`models`) and what is left of its paid
//! allowance (`allowance`). Two routes: the hosted DeepSeek model on OpenRouter, and the local
//! model on capella, which only Tony naming it selects.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use awm_harness::contract::catalogue::{Allowance, Model, Window};
use serde::Deserialize;
use serde_json::Value;

/// The hosted model, served by DeepSeek's own endpoint only.
pub const HOSTED_MODEL: &str = "deepseek/deepseek-v4.1-flash-1214";
pub const HOSTED_LABEL: &str = "DeepSeek V4.1 Flash";
pub const HOSTED_CONTEXT: u64 = 1_048_576;
/// The fork's provider names for the two routes.
pub const HOSTED_PROVIDER: &str = "openrouter";
pub const LOCAL_PROVIDER: &str = "local";
/// The environment variable that carries the local server's key to the fork.
pub const LOCAL_KEY_ENV: &str = "DSH_LOCAL_API_KEY";

/// The effort levels the hosted model takes, lowest first, and the one a start gets by default.
/// OpenRouter lists `reasoning` and `reasoning_effort` for it and answers each level without
/// error.
pub const HOSTED_EFFORTS: [&str; 3] = ["low", "medium", "high"];
pub const HOSTED_DEFAULT_EFFORT: &str = "medium";

const STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const STATUS_TTL: Duration = Duration::from_secs(20);
const ALLOWANCE_TTL: Duration = Duration::from_secs(5 * 60);

/// The local model's address and key, kept in dsh's state folder and never in code.
#[derive(Debug, Clone, Deserialize)]
pub struct LocalRoute {
    /// The server's address, such as `http://capella:12161`. Chat goes to `<address>/v1`.
    pub address: String,
    /// A file that holds the server's key.
    pub key_file: PathBuf,
    /// The id sessions select, and the model name the server answers to.
    #[serde(default = "default_local_model")]
    pub model: String,
    #[serde(default = "default_local_context")]
    pub context_window: u64,
}

fn default_local_model() -> String {
    "qwen4-35b-a3b-uncensored".into()
}

fn default_local_context() -> u64 {
    32768
}

impl LocalRoute {
    pub fn read(file: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(file).map_err(|e| format!("no local route at {}: {e}", file.display()))?;
        serde_yaml::from_str(&text).map_err(|e| format!("{} does not parse: {e}", file.display()))
    }

    pub fn key(&self) -> Option<String> {
        Some(std::fs::read_to_string(&self.key_file).ok()?.trim().to_string()).filter(|k| !k.is_empty())
    }

    pub fn base_url(&self) -> String {
        format!("{}/v1", self.address.trim_end_matches('/'))
    }
}

#[derive(Default)]
struct Cache {
    local: Option<(Instant, Model)>,
    allowance: Option<(Instant, Vec<Allowance>)>,
}

pub struct Catalogue {
    http: reqwest::Client,
    openrouter_url: String,
    local_file: PathBuf,
    cache: Mutex<Cache>,
}

const NO_KEY: &str = "no OpenRouter key on this node";

fn local_model(route: &LocalRoute, available: bool, reason: Option<String>) -> Model {
    Model {
        id: route.model.clone(),
        label: "Qwen4 35B uncensored (local)".into(),
        available,
        reason,
        named_only: true,
        ..Model::default()
    }
}

impl Catalogue {
    pub fn new(local_file: PathBuf, openrouter_url: String) -> Self {
        let http = reqwest::Client::builder().no_proxy().build().expect("an HTTP client builds");
        Self { http, openrouter_url, local_file, cache: Mutex::default() }
    }

    pub fn local(&self) -> Result<LocalRoute, String> {
        LocalRoute::read(&self.local_file)
    }

    /// The effort levels `model` takes. The local server honours none.
    pub fn efforts(&self, model: &str) -> &'static [&'static str] {
        if model == HOSTED_MODEL {
            &HOSTED_EFFORTS
        } else {
            &[]
        }
    }

    /// The effort a request for `model` runs at: `asked` when the model lists it, the model's
    /// default when nothing is asked, and an error naming the level when it is not listed.
    pub fn effort_for(&self, model: &str, asked: Option<&str>) -> Result<Option<&'static str>, String> {
        let levels = self.efforts(model);
        match asked {
            None => Ok(levels.contains(&HOSTED_DEFAULT_EFFORT).then_some(HOSTED_DEFAULT_EFFORT)),
            Some(e) => match levels.iter().find(|l| **l == e) {
                Some(l) => Ok(Some(l)),
                None if levels.is_empty() => Err(format!("{model} takes no effort level, so {e} is refused")),
                None => Err(format!("{model} takes the effort levels {}, not {e}", levels.join(", "))),
            },
        }
    }

    /// The fork's provider that serves `model`, None for a model dsh does not offer.
    pub fn provider_of(&self, model: &str) -> Option<&'static str> {
        if model == HOSTED_MODEL {
            Some(HOSTED_PROVIDER)
        } else if self.local().is_ok_and(|r| r.model == model) {
            Some(LOCAL_PROVIDER)
        } else {
            None
        }
    }

    /// Ask the local server whether it can take a session. It answers `stopped`, `starting`,
    /// `ready` or `busy`, and a chat request starts it, so only `busy` and silence are refusals.
    async fn local_state(&self, route: &LocalRoute) -> Model {
        let mut ask = self.http.get(format!("{}/status", route.address.trim_end_matches('/'))).timeout(STATUS_TIMEOUT);
        if let Some(key) = route.key() {
            ask = ask.bearer_auth(key);
        }
        let answer = async { ask.send().await?.error_for_status()?.json::<Value>().await }.await;
        match answer {
            Ok(v) if v["state"] == "busy" => {
                let why = v["reason"].as_str().unwrap_or("the card is in use");
                local_model(route, false, Some(format!("the local model cannot start now: {why}")))
            }
            Ok(v) if matches!(v["state"].as_str(), Some("stopped" | "starting" | "ready")) => local_model(route, true, None),
            Ok(v) => local_model(route, false, Some(format!("the local server answered an unknown state {}", v["state"]))),
            Err(_) => local_model(route, false, Some("capella is off or unreachable".into())),
        }
    }

    /// `key` is this node's OpenRouter key. Without one the hosted model cannot run.
    pub async fn models(&self, key: Option<String>) -> Vec<Model> {
        let hosted = Model {
            id: HOSTED_MODEL.into(),
            label: HOSTED_LABEL.into(),
            efforts: HOSTED_EFFORTS.iter().map(|e| e.to_string()).collect(),
            default_effort: Some(HOSTED_DEFAULT_EFFORT.into()),
            available: key.is_some(),
            reason: key.is_none().then(|| NO_KEY.to_string()),
            ..Model::default()
        };
        let Ok(route) = self.local() else { return vec![hosted] };
        let cached = self.cache.lock().unwrap().local.clone().filter(|(at, m)| at.elapsed() < STATUS_TTL && m.id == route.model);
        let local = match cached {
            Some((_, m)) => m,
            None => {
                let m = self.local_state(&route).await;
                self.cache.lock().unwrap().local = Some((Instant::now(), m.clone()));
                m
            }
        };
        vec![hosted, local]
    }

    /// OpenRouter's credit balance. It has no reset, so the one window carries none.
    pub async fn allowance(&self, key: Option<String>) -> Vec<Allowance> {
        if let Some((at, rows)) = self.cache.lock().unwrap().allowance.clone() {
            if at.elapsed() < ALLOWANCE_TTL {
                return rows;
            }
        }
        let row = match key {
            None => failed(NO_KEY),
            Some(key) => self.balance(&key).await.unwrap_or_else(|why| failed(&why)),
        };
        let rows = vec![row];
        self.cache.lock().unwrap().allowance = Some((Instant::now(), rows.clone()));
        rows
    }

    async fn read(&self, path: &str, key: &str) -> Result<Value, String> {
        let url = format!("{}/api/v1/{path}", self.openrouter_url.trim_end_matches('/'));
        let got = self.http.get(url).bearer_auth(key).timeout(Duration::from_secs(10)).send().await.map_err(|e| format!("OpenRouter did not answer: {e}"))?;
        if !got.status().is_success() {
            return Err(format!("OpenRouter answered {} to /{path}", got.status()));
        }
        got.json::<Value>().await.map_err(|e| format!("OpenRouter's /{path} is not JSON: {e}"))
    }

    async fn balance(&self, key: &str) -> Result<Allowance, String> {
        let own = self.read("key", key).await?;
        let (limit, used) = match own["data"]["limit"].as_f64() {
            Some(limit) => (limit, own["data"]["usage"].as_f64().unwrap_or(0.0)),
            None => {
                let credits = self.read("credits", key).await.map_err(|e| format!("the key has no limit, and {e}"))?;
                let total = credits["data"]["total_credits"].as_f64().ok_or("OpenRouter reports no credit total for this key")?;
                (total, credits["data"]["total_usage"].as_f64().unwrap_or(0.0))
            }
        };
        if limit <= 0.0 {
            return Err("OpenRouter reports no credit on this key".into());
        }
        let label = format!("credits: ${:.2} left of ${:.2}", (limit - used).max(0.0), limit);
        Ok(Allowance {
            service: "openrouter".into(),
            label: "OpenRouter".into(),
            windows: vec![Window { label, used_percent: (used / limit * 100.0).clamp(0.0, 100.0), resets_at_ms: None }],
            error: None,
            at_ms: crate::sessions::now_ms(),
        })
    }
}

fn failed(why: &str) -> Allowance {
    Allowance { service: "openrouter".into(), label: "OpenRouter".into(), windows: vec![], error: Some(why.into()), at_ms: crate::sessions::now_ms() }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use axum::routing::get;
    use serde_json::json;

    /// A local server and an OpenRouter in one stub: `/status`, `/api/v1/key` and `/api/v1/credits`.
    pub async fn serve(status: Value, key: Value, credits: Value) -> String {
        let app = axum::Router::new()
            .route("/status", get(move || async move { axum::Json(status) }))
            .route("/api/v1/key", get(move || async move { axum::Json(key) }))
            .route("/api/v1/credits", get(move || async move { axum::Json(credits) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    fn catalogue(dir: &Path, address: &str, openrouter: &str) -> Catalogue {
        std::fs::write(dir.join("key"), "k\n").unwrap();
        let file = dir.join("local-route.yaml");
        std::fs::write(&file, format!("address: {address}\nkey_file: {}\n", dir.join("key").display())).unwrap();
        Catalogue::new(file, openrouter.into())
    }

    #[tokio::test]
    async fn the_local_model_follows_what_the_server_says_and_is_named_only() {
        let dir = tempfile::tempdir().unwrap();
        for (state, available, reason) in [
            (json!({"state": "stopped"}), true, None),
            (json!({"state": "ready"}), true, None),
            (json!({"state": "busy", "reason": "the card runs a game"}), false, Some("the local model cannot start now: the card runs a game")),
        ] {
            let url = serve(state, json!({}), json!({})).await;
            let models = catalogue(dir.path(), &url, &url).models(Some("k".into())).await;
            assert_eq!(models.len(), 2);
            assert_eq!((models[0].id.as_str(), models[0].available, models[0].named_only), (HOSTED_MODEL, true, false));
            assert_eq!((models[1].available, models[1].reason.as_deref(), models[1].named_only), (available, reason, true));
        }
        let off = catalogue(dir.path(), "http://127.0.0.1:9", "http://127.0.0.1:9").models(None).await;
        assert_eq!((off[1].available, off[1].reason.as_deref()), (false, Some("capella is off or unreachable")));
        assert_eq!((off[0].available, off[0].reason.as_deref()), (false, Some(NO_KEY)));
        let none = Catalogue::new(dir.path().join("absent.yaml"), String::new()).models(None).await;
        assert_eq!(none.len(), 1, "no local route configured, no local chip");
    }

    #[tokio::test]
    async fn the_allowance_is_a_credit_balance_with_no_reset() {
        let dir = tempfile::tempdir().unwrap();
        let limited = serve(json!({}), json!({"data": {"limit": 50.0, "usage": 12.5}}), json!({})).await;
        let rows = catalogue(dir.path(), &limited, &limited).allowance(Some("k".into())).await;
        let w = &rows[0].windows[0];
        assert_eq!((rows[0].service.as_str(), w.used_percent, w.resets_at_ms), ("openrouter", 25.0, None));
        assert_eq!(w.label, "credits: $37.50 left of $50.00");
        let unlimited = serve(json!({}), json!({"data": {"limit": null}}), json!({"data": {"total_credits": 10.0, "total_usage": 4.0}})).await;
        let rows = catalogue(dir.path(), &unlimited, &unlimited).allowance(Some("k".into())).await;
        assert_eq!(rows[0].windows[0].used_percent, 40.0);
        let rows = catalogue(dir.path(), &unlimited, &unlimited).allowance(None).await;
        assert_eq!(rows[0].error.as_deref(), Some(NO_KEY));
    }
}
