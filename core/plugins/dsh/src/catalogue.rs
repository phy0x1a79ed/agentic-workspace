//! What the DeepSeek harness can start a session on (`models`) and what is left of its paid
//! allowance (`allowance`). Two routes: the hosted DeepSeek model on OpenRouter, and the local
//! model on capella, which only Tony naming it selects.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use awm_harness::contract::catalogue::{Allowance, Model, Window};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The hosted model, served by DeepSeek's own endpoint only.
pub const HOSTED_MODEL: &str = "deepseek/deepseek-v4.1-flash-1214";
pub const HOSTED_LABEL: &str = "DeepSeek V4.1 Flash";
pub const HOSTED_CONTEXT: u64 = 1_048_576;
/// The fork's provider names for the two routes.
pub const HOSTED_PROVIDER: &str = "openrouter";
pub const LOCAL_PROVIDER: &str = "local";
/// The node whose card runs the local model.
const LOCAL_NODE: &str = "capella";
/// The environment variable that carries the local server's key to the fork.
pub const LOCAL_KEY_ENV: &str = "DSH_LOCAL_API_KEY";

/// The effort levels the hosted model takes, lowest first, and the one a start gets by default.
/// OpenRouter lists `reasoning` and `reasoning_effort` for it and answers each level without
/// error.
pub const HOSTED_EFFORTS: [&str; 3] = ["low", "medium", "high"];
pub const HOSTED_DEFAULT_EFFORT: &str = "medium";

const STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const STATUS_TTL: Duration = Duration::from_secs(20);
const CREDIT_TTL_MS: i64 = 5 * 60 * 1000;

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

/// What the local model's server does now, as the contract's `engine.state` names it.
#[derive(Debug, Clone, PartialEq)]
struct Engine {
    state: &'static str,
    reason: Option<String>,
}

/// What is left of the OpenRouter credit, in dollars.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Credit {
    left: f64,
    total: f64,
}

/// Why there is no credit to show, and whether OpenRouter takes this node's key, where that tells.
#[derive(Debug, Clone)]
struct NoCredit {
    why: String,
    signed_in: Option<bool>,
}

/// The model and effort a start gets when it names none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub model: String,
    pub effort: Option<String>,
}

#[derive(Default)]
struct Cache {
    /// The engine, with the model it is of.
    local: Option<(Instant, String, Engine)>,
    credit: Option<(i64, Result<Credit, NoCredit>)>,
}

pub struct Catalogue {
    http: reqwest::Client,
    openrouter_url: String,
    local_file: PathBuf,
    /// The default a person set. It is dsh's own file, because the fork saves every session's model
    /// as the default in its settings.
    default_file: PathBuf,
    cache: Mutex<Cache>,
}

const NO_KEY: &str = "no OpenRouter key on this node";

/// A chat request starts the engine, so only `busy` and silence keep a session from it.
fn local_model(route: &LocalRoute, engine: Engine) -> Model {
    let reason = match engine.state {
        "busy" => Some(format!("the local model cannot start now: {}", engine.reason.unwrap_or_default())),
        "unknown" => engine.reason,
        _ => None,
    };
    Model {
        id: route.model.clone(),
        label: "Qwen4 35B uncensored (local)".into(),
        available: reason.is_none(),
        reason,
        named_only: true,
        ..Model::default()
    }
}

impl Catalogue {
    pub fn new(local_file: PathBuf, openrouter_url: String) -> Self {
        let http = reqwest::Client::builder().no_proxy().build().expect("an HTTP client builds");
        Self { http, openrouter_url, default_file: local_file.with_file_name("default-model.json"), local_file, cache: Mutex::default() }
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

    /// The saved default, or the hosted model when none is saved or the saved one is gone.
    pub fn default_model(&self) -> Choice {
        let saved = std::fs::read(&self.default_file).ok().and_then(|b| serde_json::from_slice::<Choice>(&b).ok());
        saved.filter(|d| self.provider_of(&d.model).is_some()).unwrap_or_else(|| Choice { model: HOSTED_MODEL.into(), effort: Some(HOSTED_DEFAULT_EFFORT.into()) })
    }

    /// Make `model` the default, at `effort`, or at the effort the default has now when `model` takes it.
    pub fn set_default_model(&self, model: &str, effort: Option<&str>) -> Result<Choice, String> {
        if self.provider_of(model).is_none() {
            return Err(format!("the DeepSeek harness has no model {model}; models lists them"));
        }
        let now = self.default_model().effort;
        let kept = effort.or(now.as_deref().filter(|e| self.efforts(model).contains(e)));
        let chosen = Choice { model: model.into(), effort: self.effort_for(model, kept)?.map(str::to_string) };
        let tmp = self.default_file.with_extension("tmp");
        std::fs::write(&tmp, json!(chosen).to_string())
            .and_then(|()| std::fs::rename(&tmp, &self.default_file))
            .map_err(|e| format!("cannot save the default in {}: {e}", self.default_file.display()))?;
        Ok(chosen)
    }

    /// Ask the local server what its engine does. The question starts nothing.
    async fn ask_engine(&self, route: &LocalRoute) -> Engine {
        let mut ask = self.http.get(format!("{}/status", route.address.trim_end_matches('/'))).timeout(STATUS_TIMEOUT);
        if let Some(key) = route.key() {
            ask = ask.bearer_auth(key);
        }
        let answer = async { ask.send().await?.error_for_status()?.json::<Value>().await }.await;
        let engine = |state, reason| Engine { state, reason };
        match answer {
            Ok(v) => match v["state"].as_str() {
                Some("busy") => engine("busy", Some(v["reason"].as_str().unwrap_or("the card is in use").into())),
                Some("ready") if v["active"] == true => engine("active", None),
                Some("ready") => engine("ready", None),
                Some("starting") => engine("starting", None),
                Some("stopped") => engine("stopped", None),
                _ => engine("unknown", Some(format!("the local server answered an unknown state {}", v["state"]))),
            },
            Err(_) => engine("unknown", Some(format!("{LOCAL_NODE} is off or unreachable"))),
        }
    }

    async fn engine(&self, route: &LocalRoute) -> Engine {
        let cached = self.cache.lock().unwrap().local.clone().filter(|(at, model, _)| at.elapsed() < STATUS_TTL && *model == route.model);
        if let Some((_, _, engine)) = cached {
            return engine;
        }
        let engine = self.ask_engine(route).await;
        self.cache.lock().unwrap().local = Some((Instant::now(), route.model.clone(), engine.clone()));
        engine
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
        let local = local_model(&route, self.engine(&route).await);
        vec![hosted, local]
    }

    /// The contract's `account` answer: the key's state and credit, the default, and the local engine.
    pub async fn account(&self, key: Option<String>) -> Value {
        let (_, credit) = self.credit(key).await;
        let engine = match self.local() {
            Ok(route) => {
                let e = self.engine(&route).await;
                json!({"node": LOCAL_NODE, "model": route.model, "state": e.state, "reason": e.reason})
            }
            Err(_) => Value::Null,
        };
        let default = self.default_model();
        let (signed_in, detail) = match &credit {
            Ok(_) => (Some(true), None),
            Err(e) => (e.signed_in, Some(&e.why)),
        };
        json!({
            "ok": true, "service": "openrouter", "signed_in": signed_in, "expires_at": null, "detail": detail,
            "default_model": default.model, "default_effort": default.effort, "can_set_default": true,
            "credit": credit.as_ref().ok().map(|c| json!({"left": c.left, "total": c.total, "currency": "USD"})), "engine": engine,
        })
    }

    /// OpenRouter's credit balance. It has no reset, so the one window carries none.
    pub async fn allowance(&self, key: Option<String>) -> Vec<Allowance> {
        let (at_ms, credit) = self.credit(key).await;
        let (windows, error) = match credit {
            Ok(Credit { left, total }) => {
                let window = Window { label: format!("credits: ${left:.2} left of ${total:.2}"), used_percent: (1.0 - left / total) * 100.0, resets_at_ms: None };
                (vec![window], None)
            }
            Err(e) => (vec![], Some(e.why)),
        };
        vec![Allowance { service: "openrouter".into(), label: "OpenRouter".into(), windows, error, at_ms }]
    }

    /// The credit, and when it was read.
    async fn credit(&self, key: Option<String>) -> (i64, Result<Credit, NoCredit>) {
        let now = crate::sessions::now_ms();
        if let Some(held) = self.cache.lock().unwrap().credit.clone().filter(|(at, _)| now - at < CREDIT_TTL_MS) {
            return held;
        }
        let read = match key {
            None => Err(NoCredit { why: NO_KEY.into(), signed_in: Some(false) }),
            Some(key) => self.balance(&key).await,
        };
        self.cache.lock().unwrap().credit = Some((now, read.clone()));
        (now, read)
    }

    async fn read(&self, path: &str, key: &str) -> Result<Value, NoCredit> {
        let untold = |why: String| NoCredit { why, signed_in: None };
        let url = format!("{}/api/v1/{path}", self.openrouter_url.trim_end_matches('/'));
        let got = self.http.get(url).bearer_auth(key).timeout(Duration::from_secs(10)).send().await.map_err(|e| untold(format!("OpenRouter did not answer: {e}")))?;
        let status = got.status();
        if !status.is_success() {
            let signed_in = (status == reqwest::StatusCode::UNAUTHORIZED).then_some(false);
            return Err(NoCredit { why: format!("OpenRouter answered {status} to /{path}"), signed_in });
        }
        got.json::<Value>().await.map_err(|e| untold(format!("OpenRouter's /{path} is not JSON: {e}")))
    }

    async fn balance(&self, key: &str) -> Result<Credit, NoCredit> {
        let own = self.read("key", key).await?;
        // OpenRouter took the key, so nothing below says it did not.
        let short = |why: String| NoCredit { why, signed_in: Some(true) };
        let (total, used) = match own["data"]["limit"].as_f64() {
            Some(limit) => (limit, own["data"]["usage"].as_f64().unwrap_or(0.0)),
            None => {
                let credits = self.read("credits", key).await.map_err(|e| short(format!("the key has no limit, and {}", e.why)))?;
                let total = credits["data"]["total_credits"].as_f64().ok_or_else(|| short("OpenRouter reports no credit total for this key".into()))?;
                (total, credits["data"]["total_usage"].as_f64().unwrap_or(0.0))
            }
        };
        if total <= 0.0 {
            return Err(short("OpenRouter reports no credit on this key".into()));
        }
        Ok(Credit { left: (total - used).clamp(0.0, total), total })
    }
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
            (json!({"state": "ready", "active": true}), true, None),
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

    #[tokio::test]
    async fn the_account_gives_numbers_the_engine_and_a_default_that_a_restart_keeps() {
        let dir = tempfile::tempdir().unwrap();
        let url = serve(json!({"state": "ready", "active": true}), json!({"data": {"limit": 50.0, "usage": 12.5}}), json!({})).await;
        let c = catalogue(dir.path(), &url, &url);
        let local = c.local().unwrap().model;
        let want = |model: &str, effort: Value| {
            json!({"ok": true, "service": "openrouter", "signed_in": true, "expires_at": null, "detail": null, "default_model": model, "default_effort": effort,
                   "can_set_default": true, "credit": {"left": 37.5, "total": 50.0, "currency": "USD"},
                   "engine": {"node": "capella", "model": local, "state": "active", "reason": null}})
        };
        assert_eq!(c.account(Some("k".into())).await, want(HOSTED_MODEL, json!("medium")));
        assert!(c.set_default_model("other", None).is_err() && c.set_default_model(HOSTED_MODEL, Some("max")).is_err());
        c.set_default_model(HOSTED_MODEL, Some("high")).unwrap();
        assert_eq!(c.set_default_model(HOSTED_MODEL, None).unwrap().effort.as_deref(), Some("high"), "no effort named keeps the saved one");
        c.set_default_model(&local, None).unwrap();
        assert_eq!(catalogue(dir.path(), &url, &url).account(Some("k".into())).await, want(&local, Value::Null));

        let off = catalogue(dir.path(), "http://127.0.0.1:9", "http://127.0.0.1:9");
        let silent = off.account(Some("k".into())).await;
        assert_eq!((&silent["signed_in"], &silent["credit"], &silent["engine"]["state"]), (&Value::Null, &Value::Null, &json!("unknown")));
        assert_eq!(catalogue(dir.path(), &url, &url).account(None).await["signed_in"], false);
    }

    /// This node's real answer, read only.
    #[tokio::test]
    #[ignore = "asks OpenRouter and the local model's server"]
    async fn real_account() {
        let paths = crate::paths::Paths::from_env();
        println!("{}", Catalogue::new(paths.local_route_file(), "https://openrouter.ai".into()).account(paths.openrouter_key()).await);
    }
}
