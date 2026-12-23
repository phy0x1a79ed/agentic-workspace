//! What alcor's `telemetry` holds for the Systems page: the last hour of each machine, and the fleet roster.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http::{ApiError, App};

const TELEMETRY_NODE: &str = "alcor";
const TIMEOUT: Duration = Duration::from_secs(20);

async fn ask(app: &App, verb: &str, args: Value) -> Result<Json<Value>, ApiError> {
    let answer = app.fleet.call("telemetry", verb, args, TELEMETRY_NODE, TIMEOUT).await.map_err(|e| ApiError::new(502, "telemetry", &e.to_string()))?;
    if answer.get("ok") == Some(&Value::Bool(false)) {
        return Err(ApiError::new(502, "telemetry", "the roster is not available"));
    }
    Ok(Json(answer))
}

pub async fn fleet(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    ask(&app, "fleet", json!({})).await
}

#[derive(Deserialize)]
pub struct HistoryQuery {
    after: Option<i64>,
}

pub async fn history(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<HistoryQuery>) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    ask(&app, "history", q.after.map_or_else(|| json!({}), |after| json!({"after": after}))).await
}
