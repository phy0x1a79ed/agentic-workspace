//! What alcor's `telemetry` holds for the Systems page: the machine samples, their last hour, and the fleet roster.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http::{ApiError, App};

const TELEMETRY_NODE: &str = "alcor";
/// What `metrics` may hold a call for, and the room around it.
const HOLD_S: u64 = 20;
const FLEET_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Deserialize)]
pub struct MachinesQuery {
    node: Option<String>,
    after: Option<f64>,
}

/// A name that a node may have.
pub fn node_name(node: &str) -> bool {
    (1..=40).contains(&node.len()) && node.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

async fn ask(app: &App, verb: &str, args: Value, timeout: Duration) -> Result<Json<Value>, ApiError> {
    let answer = app.fleet.call("telemetry", verb, args, TELEMETRY_NODE, timeout).await.map_err(|e| ApiError::new(502, "telemetry", &e.to_string()))?;
    if answer.get("ok") == Some(&Value::Bool(false)) {
        return Err(ApiError::new(502, "telemetry", "the roster is not available"));
    }
    Ok(Json(answer))
}

/// With `node`, the samples after `after`, held until that node sends one. Without, every node's held samples.
pub async fn machines(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<MachinesQuery>) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    let args = match q.node {
        None => json!({}),
        Some(node) if node_name(&node) => json!({"node": node, "after": q.after.unwrap_or(0.0), "wait_s": HOLD_S}),
        Some(_) => return Err(ApiError::new(400, "bad_node", "a node name")),
    };
    ask(&app, "metrics", args, Duration::from_secs(HOLD_S + 10)).await
}

pub async fn fleet(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    ask(&app, "fleet", json!({}), FLEET_TIMEOUT).await
}

#[derive(Deserialize)]
pub struct HistoryQuery {
    after: Option<i64>,
}

pub async fn history(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<HistoryQuery>) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    ask(&app, "history", q.after.map_or_else(|| json!({}), |after| json!({"after": after})), FLEET_TIMEOUT).await
}
