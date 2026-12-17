//! Tool `loadout`: what a session carries beyond the files its harness reads by itself.

use awm_harness::contract::context::{Context, ContextAsk};
use awm_plugin_sdk::{Call, Service, VerbError};
use serde_json::{json, Value};

const TOOL: &str = "loadout";

/// The harness and model sections for one session.
fn context(_ask: &ContextAsk) -> Context {
    Context::default()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let params = json!([
        {"name": "harness", "required": true, "description": "The platform code: cc, cx or ds."},
        {"name": "model", "description": "The model's id in the harness's catalogue."},
        {"name": "cwd", "description": "The session's folder."},
        {"name": "session_id"},
        {"name": "event", "description": "start, compact or model."},
    ]);
    Service::from_env()?
        .verb(TOOL, "context", "The text a session needs for its harness and model. A harness plugin calls it.", params, |c: Call| async move {
            let ask: ContextAsk = serde_json::from_value(c.args.clone()).map_err(|e| VerbError::value(e.to_string()))?;
            Ok::<Value, VerbError>(json!(context(&ask)))
        })
        .run()
        .await
}
