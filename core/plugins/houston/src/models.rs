//! `GET /api/models`: what each harness of a node offers, with each family of models once, as its newest version.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http::{ApiError, App};
use crate::util::lock;

const TIMEOUT: Duration = Duration::from_secs(20);
/// Past this, an answer is served and read again behind it.
const FRESH: Duration = Duration::from_secs(60);
/// Past this, the form waits for a new answer.
const KEEP: Duration = Duration::from_secs(6 * 3600);
/// Words of a label that name the maker, which the harness names already.
const MAKERS: [&str; 2] = ["gpt", "deepseek"];

/// Each node's last answer, and when it came.
pub type Held = std::sync::Mutex<HashMap<String, (Instant, Value)>>;

#[derive(Deserialize)]
pub struct ModelsQuery {
    node: Option<String>,
}

/// A label's family and version: `GPT-6.3-Astra` is `Astra` and 6.3, `Qwen4 35B (local)` is `Qwen (local)` and 4.
fn family(label: &str) -> (String, Vec<u32>) {
    let mut version = vec![];
    let mut words = vec![];
    for word in label.split([' ', '-']).filter(|w| !w.is_empty()) {
        let name = word.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        let digits = &word[name.len()..];
        if !digits.is_empty() && version.is_empty() {
            version = digits.split('.').filter_map(|n| n.parse().ok()).collect();
        }
        // `6.3` and `V4.1` are only a version, and `35B` is a size.
        let bare = name.is_empty() || (!digits.is_empty() && name.eq_ignore_ascii_case("v")) || word.starts_with(|c: char| c.is_ascii_digit());
        if !bare {
            words.push(name);
        }
    }
    let named: Vec<&str> = words.iter().copied().filter(|w| !MAKERS.contains(&w.to_ascii_lowercase().as_str())).collect();
    let words = if named.is_empty() { words } else { named };
    (if words.is_empty() { label.to_string() } else { words.join(" ") }, version)
}

/// One row per family, in the order the harness gives, as its newest version. A version that can run goes before one that
/// cannot. `older` lists the ids of the others: a session can still run on one, and a start still takes it.
fn newest(models: &[Value]) -> Vec<Value> {
    let mut out: Vec<(String, bool, Vec<u32>, Value, Vec<Value>)> = vec![];
    for model in models {
        let (name, version) = family(model["label"].as_str().or(model["id"].as_str()).unwrap_or_default());
        let available = model["available"] != json!(false);
        match out.iter_mut().find(|row| row.0 == name) {
            None => out.push((name, available, version, model.clone(), vec![])),
            Some(row) if (available, &version) > (row.1, &row.2) => {
                row.4.push(row.3["id"].clone());
                (row.1, row.2, row.3) = (available, version, model.clone());
            }
            Some(row) => row.4.push(model["id"].clone()),
        }
    }
    let row = |(name, _, _, mut model, older): (String, bool, Vec<u32>, Value, Vec<Value>)| {
        (model["family"], model["older"]) = (json!(name), json!(older));
        model
    };
    out.into_iter().map(row).collect()
}

/// A node's models and allowances, kept for the next form. A cold read takes seconds: the node
/// starts a `claude` process for the allowance.
async fn read(app: &App, node: &str) -> Result<Value, ApiError> {
    let mut answer = app.fleet.call("reflection", "models", json!({}), node, TIMEOUT).await.map_err(|e| ApiError::new(502, "node", &e.to_string()))?;
    if answer.get("ok") == Some(&Value::Bool(false)) {
        return Err(ApiError::new(502, "node", "that node's models are not available"));
    }
    for harness in answer["harnesses"].as_array_mut().into_iter().flatten() {
        if let Some(models) = harness["models"].as_array() {
            harness["models"] = json!(newest(models));
        }
    }
    lock(&app.models).insert(node.into(), (Instant::now(), answer.clone()));
    Ok(answer)
}

pub async fn models(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<ModelsQuery>) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    let node = q.node.unwrap_or_else(|| app.node.clone());
    app.known_node(&node)?;
    let held = lock(&app.models).get(&node).cloned();
    let mut answer = match held {
        Some((at, answer)) if at.elapsed() < KEEP => {
            if at.elapsed() > FRESH {
                let (app, node) = (app.clone(), node.clone());
                tokio::spawn(async move { read(&app, &node).await });
            }
            answer
        }
        _ => read(&app, &node).await?,
    };
    answer["nodes"] = json!(app.sessions.known_nodes());
    Ok(Json(answer))
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::http::tests::{ask, site, HOST};

    #[tokio::test]
    async fn each_family_shows_once_as_its_newest_version() {
        let site = site();
        site.fake.say("mizar", "list", json!({"ok": true, "sessions": []}));
        site.app.sessions.refresh().await;
        let m = |id: &str, label: &str, available: bool| json!({"id": id, "label": label, "efforts": ["low"], "available": available});
        site.fake.say("mizar", "models", json!({"ok": true, "harnesses": [
            {"platform": "cc", "models": [m("opus", "Opus", true), m("fable", "Fable", true)]},
            {"platform": "cx", "models": [m("gpt-6-sol", "GPT-6-Sol", true), m("gpt-6.3-astra", "GPT-6.3-Astra", true), m("gpt-6.10-sol", "GPT-6.10-Sol", true), m("gpt-6.2-sol", "GPT-6.2 Sol", true)]},
            {"platform": "ds", "models": [m("d/flash-1", "DeepSeek V4.1 Flash", true), m("d/flash-2", "DeepSeek V5 Flash", false), m("q", "Qwen4 35B uncensored (local)", true)]},
            {"platform": "xx", "error": "down"},
        ]}));
        let (status, _, body) = ask(&site, Method::GET, "/api/models", &site.signed_in, HOST, "").await;
        assert_eq!((status, &body["nodes"]), (StatusCode::OK, &json!(["mizar"])));
        let rows: Vec<Value> = body["harnesses"].as_array().unwrap().iter().flat_map(|h| h["models"].as_array().cloned().unwrap_or_default()).map(|m| json!([m["family"], m["id"], m["older"]])).collect();
        assert_eq!(json!(rows), json!([
            ["Opus", "opus", []], ["Fable", "fable", []],
            ["Sol", "gpt-6.10-sol", ["gpt-6-sol", "gpt-6.2-sol"]], ["Astra", "gpt-6.3-astra", []],
            ["Flash", "d/flash-1", ["d/flash-2"]], ["Qwen uncensored (local)", "q", []],
        ]));
        assert_eq!(body["harnesses"][3], json!({"platform": "xx", "error": "down"}));
    }
}
