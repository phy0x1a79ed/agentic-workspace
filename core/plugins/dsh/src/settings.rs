//! The harness's model route in `$DSH_HOME/settings.yaml`: seeded once, and steerable from awm.
//!
//! The file is the user's and the harness's. [`Settings::ensure`] adds a missing section and
//! otherwise changes nothing. Every write takes the `<file>.lock` sibling that the fork's
//! `dsh-settings-file` writes under, and never steals it. A write re-renders the parsed document,
//! so comments do not survive. The route names the key's environment variable, never the key.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use serde_yaml::{Mapping, Value as Yaml};

use crate::catalogue::LocalRoute;

pub const PROVIDER_ID: &str = "openrouter";
pub const API_KEY_ENV: &str = "OPENROUTER_API_KEY";
/// Settings sections are keyed by plugin id in the composed profile (`dsh --profile web --dump-config`).
pub const PLUGIN_KEY: &str = "llm-pi-ai";
pub const DEFAULT_MODEL_KEY: &str = "agent-default-model";
/// The route points at the loopback pin (`pin.rs`), which forwards to OpenRouter.
pub const BASE_URL: &str = "http://127.0.0.1:12312/api/v1";
pub const LOCK_TIMEOUT: Duration = Duration::from_secs(2);

/// What the OpenRouter route offers: the one model Tony chose.
pub const MODELS: [&str; 1] = [crate::catalogue::HOSTED_MODEL];

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// The document could not be read or written. Nothing was partly written.
    #[error("{0}")]
    Unavailable(String),
    /// The request itself is wrong, such as an undeclared model.
    #[error("{0}")]
    Value(String),
}

pub struct Settings {
    pub file: PathBuf,
    pub lock_timeout: Duration,
}

struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn key(k: &str) -> Yaml {
    Yaml::String(k.into())
}

fn ids_of(provider: Option<&Yaml>) -> Vec<String> {
    provider
        .and_then(|p| p.get("models"))
        .and_then(Yaml::as_sequence)
        .map(|models| models.iter().filter_map(|m| m.get("id").and_then(yaml_text)).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

fn yaml_text(v: &Yaml) -> Option<String> {
    match v {
        Yaml::String(s) => Some(s.clone()),
        Yaml::Number(n) => Some(n.to_string()),
        Yaml::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn truthy(v: Option<&Yaml>) -> Option<&Yaml> {
    v.filter(|v| match v {
        Yaml::Null => false,
        Yaml::Mapping(m) => !m.is_empty(),
        Yaml::Sequence(s) => !s.is_empty(),
        Yaml::String(s) => !s.is_empty(),
        Yaml::Bool(b) => *b,
        _ => true,
    })
}

/// The model ids the OpenRouter route advertises, in declared order.
pub fn declared_models(doc: &Mapping) -> Vec<String> {
    declared_models_of(doc, PROVIDER_ID)
}

fn declared_models_of(doc: &Mapping, provider: &str) -> Vec<String> {
    let providers = truthy(doc.get(PLUGIN_KEY)).and_then(|p| truthy(p.get("providers")));
    ids_of(providers.and_then(|p| p.get(provider)))
}

/// The default model selection, as the harness reads it.
pub fn selection(doc: &Mapping) -> Value {
    match doc.get(DEFAULT_MODEL_KEY) {
        Some(v @ Yaml::Mapping(_)) => serde_json::to_value(v).unwrap_or_else(|_| json!({})),
        _ => json!({}),
    }
}

fn route_block(key_env: &str, base_url: &str, models: &[(&str, u64)], efforts: &[&str]) -> Mapping {
    let models: Vec<Yaml> = models
        .iter()
        .map(|(m, w)| {
            let mut entry = json!({"id": m, "contextWindow": w});
            if !efforts.is_empty() {
                entry["reasoningEfforts"] = efforts.iter().map(|e| (e.to_string(), json!(e))).collect::<serde_json::Map<_, _>>().into();
            }
            serde_yaml::to_value(entry).expect("yaml")
        })
        .collect();
    let mut block = Mapping::new();
    block.insert(key("apiKeyEnv"), key(key_env));
    block.insert(key("api"), key("openai-completions"));
    block.insert(key("baseURL"), key(base_url));
    let mut compat = Mapping::new();
    compat.insert(key("supportsDeveloperRole"), Yaml::Bool(false));
    compat.insert(key("maxTokensField"), key("max_tokens"));
    if !efforts.is_empty() {
        // OpenRouter reads the level as `reasoning: {effort}`.
        compat.insert(key("thinkingFormat"), key("openrouter"));
    }
    block.insert(key("compat"), Yaml::Mapping(compat));
    block.insert(key("models"), Yaml::Sequence(models));
    block
}

/// The provider block of the hosted route.
pub fn provider_block() -> Yaml {
    Yaml::Mapping(route_block(API_KEY_ENV, BASE_URL, &[(MODELS[0], crate::catalogue::HOSTED_CONTEXT)], &crate::catalogue::HOSTED_EFFORTS))
}

/// The provider block of the local route.
pub fn local_block(route: &LocalRoute) -> Yaml {
    Yaml::Mapping(route_block(crate::catalogue::LOCAL_KEY_ENV, &route.base_url(), &[(route.model.as_str(), route.context_window)], &[]))
}

/// Whether `have` is `want` in the two fields dsh owns on a route: its address and its models.
/// Anything else on the route, a retry policy included, is the user's.
fn route_is(have: &Yaml, want: &Yaml) -> bool {
    ["baseURL", "models", "apiKeyEnv"].iter().all(|k| have.get(k) == want.get(k))
        && have.get("compat").and_then(|c| c.get("thinkingFormat")) == want.get("compat").and_then(|c| c.get("thinkingFormat"))
}

/// Put `want`'s owned fields on the route `id`. True when the route changed.
fn own_route(providers: &mut Mapping, id: &str, want: Yaml) -> bool {
    match providers.get_mut(id) {
        Some(have) if route_is(have, &want) => false,
        Some(Yaml::Mapping(have)) => {
            for k in ["baseURL", "models", "apiKeyEnv", "api"] {
                if let Some(v) = want.get(k) {
                    have.insert(key(k), v.clone());
                }
            }
            // The thinking format travels with the models' effort levels.
            if let Some(format) = want.get("compat").and_then(|c| c.get("thinkingFormat")) {
                if let Some(Yaml::Mapping(compat)) = have.get_mut("compat") {
                    compat.insert(key("thinkingFormat"), format.clone());
                } else {
                    have.insert(key("compat"), want.get("compat").cloned().unwrap_or(Yaml::Null));
                }
            }
            true
        }
        _ => {
            providers.insert(key(id), want);
            true
        }
    }
}

fn mapping_at<'a>(parent: &'a mut Mapping, k: &str, file: &Path) -> Result<&'a mut Mapping, SettingsError> {
    let slot = parent.entry(key(k)).or_insert_with(|| Yaml::Mapping(Mapping::new()));
    if slot.is_null() {
        *slot = Yaml::Mapping(Mapping::new());
    }
    slot.as_mapping_mut().ok_or_else(|| SettingsError::Unavailable(format!("{} section {k} is not a mapping", file.display())))
}

impl Settings {
    pub fn new(file: PathBuf) -> Self {
        Self { file, lock_timeout: LOCK_TIMEOUT }
    }

    pub fn lock_path(&self) -> PathBuf {
        let mut name = self.file.file_name().unwrap_or_default().to_os_string();
        name.push(".lock");
        self.file.with_file_name(name)
    }

    /// Take the document lock: exclusive create with backoff, and on timeout give up rather
    /// than remove a lock that a live writer may hold. Blocks; call it off the async runtime.
    fn lock(&self) -> Result<Lock, SettingsError> {
        let lock = self.lock_path();
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| SettingsError::Unavailable(format!("cannot lock {}: {e}", lock.display())))?;
        }
        let deadline = Instant::now() + self.lock_timeout;
        let mut delay = Duration::from_millis(10);
        loop {
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&lock) {
                Ok(_) => return Ok(Lock(lock)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if Instant::now() >= deadline {
                        return Err(SettingsError::Unavailable(format!(
                            "{} is held; the harness is mid-write, or an earlier writer crashed and the lock needs removing by hand",
                            lock.display()
                        )));
                    }
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(Duration::from_millis(200));
                }
                Err(e) => return Err(SettingsError::Unavailable(format!("cannot lock {}: {e}", lock.display()))),
            }
        }
    }

    /// The document, or an empty one when there is no file. A file that does not parse is an
    /// error, never an empty document: treating it as empty is how a write deletes it.
    pub fn read(&self) -> Result<Mapping, SettingsError> {
        let f = self.file.display();
        let text = match std::fs::read_to_string(&self.file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Mapping::new()),
            Err(e) => return Err(SettingsError::Unavailable(format!("cannot read {f}: {e}"))),
        };
        match serde_yaml::from_str::<Yaml>(&text) {
            Ok(Yaml::Null) => Ok(Mapping::new()),
            Ok(Yaml::Mapping(m)) => Ok(m),
            Ok(_) => Err(SettingsError::Unavailable(format!("{f} top level is not a mapping"))),
            Err(e) => Err(SettingsError::Unavailable(format!("{f} does not parse: {e}"))),
        }
    }

    /// Render and rename into place, mode 0600, so a reader never sees half a document.
    fn write(&self, doc: &Mapping) -> Result<(), SettingsError> {
        let fail = |e: &dyn std::fmt::Display| SettingsError::Unavailable(format!("cannot write {}: {e}", self.file.display()));
        let dir = self.file.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(|e| fail(&e))?;
        let text = serde_yaml::to_string(doc).map_err(|e| fail(&e))?;
        let mut tmp = tempfile::Builder::new().prefix(".settings-").suffix(".yaml").tempfile_in(dir).map_err(|e| fail(&e))?;
        tmp.write_all(text.as_bytes()).map_err(|e| fail(&e))?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o600)).map_err(|e| fail(&e))?;
        tmp.persist(&self.file).map_err(|e| fail(&e.error))?;
        Ok(())
    }

    /// Bring the two routes to what dsh owns on them, and fill in the missing default. Answers
    /// what changed. The hosted route's address and models are dsh's, because a route that lost
    /// the pin would serve the model at lower precision with no sign.
    fn seed(&self, doc: &mut Mapping, local: Option<&LocalRoute>) -> Result<Vec<&'static str>, SettingsError> {
        let mut seeded = vec![];
        let providers = mapping_at(mapping_at(doc, PLUGIN_KEY, &self.file)?, "providers", &self.file)?;
        if own_route(providers, PROVIDER_ID, provider_block()) {
            seeded.push("provider");
        }
        if let Some(route) = local {
            if own_route(providers, crate::catalogue::LOCAL_PROVIDER, local_block(route)) {
                seeded.push("local_provider");
            }
        }
        // Declaring a route is not selecting it: the profile's own default needs a key this
        // workspace does not hold. A default on our route that names a model it no longer
        // offers moves to the one it does.
        let stale = |sel: &Yaml| {
            sel.get("provider").and_then(Yaml::as_str) == Some(PROVIDER_ID)
                && sel.get("model").and_then(Yaml::as_str).is_none_or(|m| !MODELS.contains(&m))
        };
        match doc.get_mut(DEFAULT_MODEL_KEY) {
            None => {
                let sel: Mapping = [(key("provider"), key(PROVIDER_ID)), (key("model"), key(MODELS[0]))].into_iter().collect();
                doc.insert(key(DEFAULT_MODEL_KEY), Yaml::Mapping(sel));
                seeded.push("default_model");
            }
            Some(sel) if stale(sel) => {
                if let Yaml::Mapping(m) = sel {
                    m.insert(key("model"), key(MODELS[0]));
                }
                seeded.push("default_model");
            }
            Some(_) => {}
        }
        Ok(seeded)
    }

    /// Declare the routes and the default selection. A document this cannot read is left alone
    /// and reported.
    pub fn ensure_with(&self, local: Option<&LocalRoute>) -> Value {
        let out = (|| {
            let _lock = self.lock()?;
            let mut doc = self.read()?;
            let seeded = self.seed(&mut doc, local)?;
            if !seeded.is_empty() {
                self.write(&doc)?;
            }
            Ok::<_, SettingsError>(seeded)
        })();
        match out {
            Ok(seeded) => {
                if !seeded.is_empty() {
                    tracing::info!("dsh: seeded {} in {}", seeded.join(" and "), self.file.display());
                }
                json!({"changed": !seeded.is_empty(), "seeded": seeded, "provider": PROVIDER_ID, "models": MODELS})
            }
            Err(e) => {
                tracing::warn!("dsh: leaving {} alone — {e}", self.file.display());
                json!({"changed": false, "error": e.to_string()})
            }
        }
    }

    /// Point the default selection at `model` on the OpenRouter route, editing the selection
    /// in place so a `reasoningEffort` the harness wrote survives. `declare` adds an id the
    /// route does not advertise yet.
    pub fn set_default_model(&self, model: &str, provider_id: &str, declare: bool, reasoning: Option<&str>) -> Result<Value, SettingsError> {
        let model = model.trim();
        if model.is_empty() {
            return Err(SettingsError::Value("model is required".into()));
        }
        let before = {
            let _lock = self.lock()?;
            let mut doc = self.read()?;
            self.seed(&mut doc, None)?;
            let known = declared_models_of(&doc, provider_id);
            if !known.iter().any(|k| k == model) {
                if !declare {
                    let list = if known.is_empty() { "none".to_string() } else { known.join(", ") };
                    return Err(SettingsError::Value(format!(
                        "'{model}' is not declared on the {provider_id} route ({list}). Pass declare=true to add it."
                    )));
                }
                let providers = mapping_at(mapping_at(&mut doc, PLUGIN_KEY, &self.file)?, "providers", &self.file)?;
                let provider = mapping_at(providers, provider_id, &self.file)?;
                let models = provider.entry(key("models")).or_insert_with(|| Yaml::Sequence(vec![]));
                if !models.is_sequence() {
                    *models = Yaml::Sequence(vec![]);
                }
                let id: Mapping = [(key("id"), key(model))].into_iter().collect();
                models.as_sequence_mut().expect("a sequence").push(Yaml::Mapping(id));
            }
            let before = selection(&doc);
            let selected = mapping_at(&mut doc, DEFAULT_MODEL_KEY, &self.file)?;
            selected.insert(key("provider"), key(provider_id));
            selected.insert(key("model"), key(model));
            if let Some(r) = reasoning.map(str::trim).filter(|r| !r.is_empty()) {
                selected.insert(key("reasoningEffort"), key(r));
            }
            self.write(&doc)?;
            before
        };
        tracing::info!("dsh: default model {} -> {model}", before.get("model").and_then(serde_json::Value::as_str).unwrap_or("None"));
        let doc = self.read()?;
        let now = selection(&doc);
        Ok(json!({"changed": now != before, "previous": before.get("model").cloned().unwrap_or(Value::Null),
                  "provider": provider_id, "model": model, "selection": now, "models": declared_models_of(&doc, provider_id)}))
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> (tempfile::TempDir, Settings) {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::new(dir.path().join("home/settings.yaml"));
        (dir, s)
    }

    fn read(s: &Settings) -> Yaml {
        serde_yaml::from_str(&std::fs::read_to_string(&s.file).unwrap()).unwrap()
    }

    fn put(s: &Settings, doc: Value) {
        std::fs::create_dir_all(s.file.parent().unwrap()).unwrap();
        std::fs::write(&s.file, serde_yaml::to_string(&doc).unwrap()).unwrap();
    }

    fn y(v: Value) -> Yaml {
        serde_yaml::to_value(v).unwrap()
    }

    fn local() -> LocalRoute {
        LocalRoute { address: "http://capella:12161".into(), key_file: "/k".into(), model: "qwen".into(), context_window: 32768 }
    }

    #[test]
    fn a_missing_file_is_seeded_once_with_the_credential_by_env_name() {
        let (_d, s) = fresh();
        assert_eq!(s.ensure_with(None)["changed"], true);
        let doc = read(&s);
        let p = &doc[PLUGIN_KEY]["providers"]["openrouter"];
        assert_eq!(p["baseURL"], y(json!(BASE_URL)));
        assert_eq!(p["models"][0], y(json!({"id": MODELS[0], "contextWindow": 1048576, "reasoningEfforts": {"low": "low", "medium": "medium", "high": "high"}})));
        assert_eq!(p["compat"]["thinkingFormat"], y(json!("openrouter")));
        assert_eq!(doc[DEFAULT_MODEL_KEY], y(json!({"provider": "openrouter", "model": MODELS[0]})));
        let before = std::fs::read_to_string(&s.file).unwrap();
        assert!(before.contains("apiKeyEnv: OPENROUTER_API_KEY") && !before.contains("apiKey:"));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&s.file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(s.ensure_with(None)["changed"], false);
        assert_eq!(std::fs::read_to_string(&s.file).unwrap(), before);
    }

    #[test]
    fn dsh_owns_the_routes_address_and_models_and_nothing_else_of_the_file() {
        let (_d, s) = fresh();
        let mine = json!({"providers": {"openrouter": {"baseURL": "https://openrouter.ai/api/v1", "retryPolicy": {"mode": "x"},
                          "models": [{"id": "deepseek/deepseek-v4.1-flash"}]}}});
        put(&s, json!({PLUGIN_KEY: mine, "theme": "dark", DEFAULT_MODEL_KEY: {"provider": "openrouter", "model": "deepseek/deepseek-v4.1-flash"}}));
        assert_eq!(s.ensure_with(None)["seeded"], json!(["provider", "default_model"]), "the pin comes back");
        let doc = read(&s);
        let p = &doc[PLUGIN_KEY]["providers"]["openrouter"];
        assert_eq!((&p["baseURL"], &p["retryPolicy"], &doc["theme"]), (&y(json!(BASE_URL)), &y(json!({"mode": "x"})), &y(json!("dark"))));
        assert_eq!(doc[DEFAULT_MODEL_KEY]["model"], y(json!(MODELS[0])));
        assert_eq!(s.ensure_with(None)["changed"], false);
    }

    #[test]
    fn the_local_route_is_declared_only_when_configured() {
        let (_d, s) = fresh();
        s.ensure_with(None);
        assert!(read(&s)[PLUGIN_KEY]["providers"].get("local").is_none());
        assert_eq!(s.ensure_with(Some(&local()))["seeded"], json!(["local_provider"]));
        let p = &read(&s)[PLUGIN_KEY]["providers"]["local"];
        assert_eq!((&p["baseURL"], &p["apiKeyEnv"]), (&y(json!("http://capella:12161/v1")), &y(json!("DSH_LOCAL_API_KEY"))));
        assert_eq!(s.set_default_model("qwen", "local", false, None).unwrap()["provider"], "local");
        assert_eq!(read(&s)[DEFAULT_MODEL_KEY]["provider"], y(json!("local")));
    }

    #[test]
    fn an_unparseable_file_is_reported_and_never_rewritten() {
        let (_d, s) = fresh();
        std::fs::create_dir_all(s.file.parent().unwrap()).unwrap();
        std::fs::write(&s.file, "this: [is: not: yaml\n").unwrap();
        let res = s.ensure_with(None);
        assert_eq!(res["changed"], false);
        assert!(res["error"].as_str().is_some_and(|e| !e.is_empty()));
        let err = s.set_default_model("anything", PROVIDER_ID, true, None).unwrap_err();
        assert!(matches!(&err, SettingsError::Unavailable(m) if m.contains("does not parse")), "{err}");
        assert_eq!(std::fs::read_to_string(&s.file).unwrap(), "this: [is: not: yaml\n");
    }

    #[test]
    fn selecting_a_model_moves_only_the_default() {
        let (_d, s) = fresh();
        s.ensure_with(None);
        let mut doc: Value = serde_json::to_value(read(&s)).unwrap();
        doc["some-other-plugin"] = json!({"kept": true});
        doc[DEFAULT_MODEL_KEY]["reasoningEffort"] = json!("high");
        put(&s, doc);
        let res = s.set_default_model("vendor/x", PROVIDER_ID, true, Some("low")).unwrap();
        assert_eq!((res["changed"].clone(), res["previous"].clone()), (json!(true), json!(MODELS[0])));
        let doc = read(&s);
        assert_eq!(doc[DEFAULT_MODEL_KEY], y(json!({"provider": "openrouter", "model": "vendor/x", "reasoningEffort": "low"})));
        assert_eq!(doc["some-other-plugin"], y(json!({"kept": true})));
    }

    #[test]
    fn an_undeclared_model_is_refused_unless_declared() {
        let (_d, s) = fresh();
        s.ensure_with(None);
        let err = s.set_default_model("vendor/not-listed", PROVIDER_ID, false, None).unwrap_err();
        assert!(matches!(&err, SettingsError::Value(m) if m.contains("not declared")), "{err}");
        assert_eq!(read(&s)[DEFAULT_MODEL_KEY]["model"], y(json!(MODELS[0])));
    }

    #[test]
    fn a_write_never_lands_while_the_harness_holds_the_lock() {
        let (_d, mut s) = fresh();
        s.ensure_with(None);
        std::fs::write(s.lock_path(), "").unwrap();
        s.lock_timeout = Duration::from_millis(50);
        let err = s.set_default_model(MODELS[0], PROVIDER_ID, false, None).unwrap_err();
        assert!(matches!(&err, SettingsError::Unavailable(m) if m.contains("is held")), "{err}");
        assert!(s.lock_path().exists(), "the contender must not remove somebody else's lock");
    }
}
