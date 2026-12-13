//! The roster on alcor: `telemetry nodes`, `services`, `report` and the machine samples.

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    awm_plugin_telemetry::run_roster().await
}
