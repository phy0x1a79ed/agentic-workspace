//! What Houston gathers from every node at once: each harness's account, and each market's outsourced jobs.
//! A node that is away or runs an older build gives an error row, and the others still show.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::fleet::Harness;
use crate::http::{json_body, ApiError, App};
use crate::sessions::NodeStatus;
use crate::start::{bad_model, offered};

const NODE_TIMEOUT: Duration = Duration::from_secs(10);
const FRESH: Duration = Duration::from_secs(60);
/// Claude Code's default goes through the guard of its settings file.
const SET_TIMEOUT: Duration = Duration::from_secs(30);

type Reply = Result<Json<Value>, ApiError>;

/// The last answer of `accounts`. One read serves the requests that come while it runs.
pub type Held = Mutex<Option<(Instant, Value)>>;

/// A verb's answer from one node in time, or why there is none.
async fn ask(app: &App, tool: &str, verb: &str, node: &str) -> Result<Value, String> {
    let call = app.fleet.call(tool, verb, json!({}), node, NODE_TIMEOUT);
    let answer = tokio::time::timeout(NODE_TIMEOUT, call).await.map_err(|_| "no answer in time".to_string())?.map_err(|e| e.to_string())?;
    if answer.get("ok") == Some(&Value::Bool(false)) || !answer.is_object() {
        return Err(refusal(&answer, "it refused"));
    }
    Ok(answer)
}

fn refusal(answer: &Value, otherwise: &str) -> String {
    ["reason", "error"].iter().find_map(|k| answer[*k].as_str()).unwrap_or(otherwise).to_string()
}

async fn account(app: &App, h: &Harness) -> Value {
    let got = if h.up { ask(app, &h.tool, "account", &h.node).await } else { Err("not reachable now".into()) };
    let mut row = got.unwrap_or_else(|error| json!({"ok": false, "error": error}));
    if row.get("ok").is_none() {
        row["ok"] = json!(true);
    }
    (row["node"], row["platform"]) = (json!(h.node), json!(h.platform()));
    if row.get("error").is_none() {
        row["error"] = Value::Null;
    }
    row
}

pub async fn accounts(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    app.reader(&headers)?;
    let mut held = app.accounts.lock().await;
    if let Some((_, answer)) = held.as_ref().filter(|(at, _)| at.elapsed() < FRESH) {
        return Ok(Json(answer.clone()));
    }
    let harnesses = app.fleet.harnesses();
    let answer = json!({"accounts": join_all(harnesses.iter().map(|h| account(&app, h))).await});
    *held = Some((Instant::now(), answer.clone()));
    Ok(Json(answer))
}

#[derive(Deserialize)]
struct NewDefault {
    node: String,
    platform: String,
    model: String,
    effort: Option<String>,
}

pub async fn set_default(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    let NewDefault { node, platform, model, effort } = json_body(&headers, &body)?;
    app.known_node(&node)?;
    if !offered(&platform, &model, effort.as_deref().unwrap_or_default()) {
        return Err(bad_model());
    }
    let mut args = json!({"model": model});
    if let Some(effort) = effort.filter(|e| !e.is_empty()) {
        args["effort"] = json!(effort);
    }
    let done = app.fleet.call(&format!("harness-{platform}"), "default_model", args, &node, SET_TIMEOUT).await.map_err(|e| ApiError::new(502, "node", &e.to_string()))?;
    if done.get("ok") == Some(&Value::Bool(false)) {
        return Err(ApiError::new(422, "refused", &refusal(&done, "the harness did not take the default")));
    }
    *app.accounts.lock().await = None;
    Ok(Json(json!({"default_model": done["default_model"], "default_effort": done["default_effort"]})))
}

pub async fn jobs(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    app.reader(&headers)?;
    let markets = app.fleet.serving("outsource");
    let answers = join_all(markets.iter().map(|node| ask(&app, "outsource", "jobs", node))).await;
    let (mut jobs, mut nodes) = (vec![], vec![]);
    for (node, answer) in markets.into_iter().zip(answers) {
        let error = answer.as_ref().err().cloned();
        jobs.extend(answer.ok().and_then(|mut a| a["jobs"].as_array_mut().map(std::mem::take)).unwrap_or_default());
        nodes.push(NodeStatus { node, ok: error.is_none(), error });
    }
    Ok(Json(json!({"jobs": jobs, "nodes": nodes})))
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::fleet::tests::Fake;
    use crate::fleet::CallError;
    use crate::http::tests::{ask, json_headers, site, site_of, HOST};

    #[tokio::test]
    async fn a_node_on_an_older_build_is_an_error_row_and_the_others_show() {
        let site = site_of(Fake::new(&[("a", true), ("asleep", false), ("old", true)]));
        site.fake.say("a", "account", json!({"ok": true, "service": "claude", "signed_in": true, "default_model": "opus"}));
        site.fake.say("a", "jobs", json!({"ok": true, "jobs": [{"id": "j1", "node": "a"}]}));
        site.fake.script("old", "jobs", vec![Err(CallError::Failed("unknown verb".into()))]);
        let (status, _, body) = ask(&site, Method::GET, "/api/accounts", &site.signed_in, HOST, "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["accounts"], json!([
            {"node": "a", "platform": "cc", "ok": true, "error": null, "service": "claude", "signed_in": true, "default_model": "opus"},
            {"node": "asleep", "platform": "cc", "ok": false, "error": "not reachable now"},
            {"node": "old", "platform": "cc", "ok": false, "error": "not supported there"},
        ]));
        let (status, _, body) = ask(&site, Method::GET, "/api/jobs", &site.signed_in, HOST, "").await;
        assert_eq!((status, &body["jobs"]), (StatusCode::OK, &json!([{"id": "j1", "node": "a"}])));
        assert_eq!(body["nodes"], json!([{"node": "a", "ok": true, "error": null}, {"node": "old", "ok": false, "error": "unknown verb"}]));
        for uri in ["/api/accounts", "/api/jobs", "/api/history", "/api/settings"] {
            assert_eq!(ask(&site, Method::GET, uri, &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED, "{uri}");
        }
    }

    #[tokio::test]
    async fn a_new_default_reaches_its_harness_and_the_next_read_asks_again() {
        let site = site();
        let headers = json_headers(&site.signed_in);
        site.fake.say("mizar", "account", json!({"ok": true, "default_model": "opus"}));
        site.fake.say("mizar", "default_model", json!({"ok": true, "default_model": "sonnet", "default_effort": "high"}));
        for _ in 0..2 {
            ask(&site, Method::GET, "/api/accounts", &headers, HOST, "").await;
        }
        let body = r#"{"node": "mizar", "platform": "cc", "model": "sonnet", "effort": "high"}"#;
        let mut foreign = headers.clone();
        foreign.remove("origin");
        assert_eq!(ask(&site, Method::POST, "/api/accounts/default", &foreign, HOST, body).await.0, StatusCode::FORBIDDEN);
        let (status, _, done) = ask(&site, Method::POST, "/api/accounts/default", &headers, HOST, body).await;
        assert_eq!((status, done), (StatusCode::OK, json!({"default_model": "sonnet", "default_effort": "high"})));
        ask(&site, Method::GET, "/api/accounts", &headers, HOST, "").await;
        let calls: Vec<(String, String, Value)> = site.fake.calls.lock().unwrap().iter().map(|c| (c.1.clone(), c.2.clone(), c.3.clone())).collect();
        let account = ("harness-cc".to_string(), "account".to_string(), json!({}));
        assert_eq!(calls, [account.clone(), ("harness-cc".into(), "default_model".into(), json!({"model": "sonnet", "effort": "high"})), account]);
        site.fake.say("mizar", "default_model", json!({"ok": false, "error": "not a model"}));
        assert_eq!(ask(&site, Method::POST, "/api/accounts/default", &headers, HOST, body).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }
}
