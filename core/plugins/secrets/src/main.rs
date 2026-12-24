use std::sync::Arc;

use secrets::desk::{Desk, Outside};
use secrets::vault::{Bw, Level, Vault};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let svc = awm_plugin_sdk::Service::from_env()?;
    let ctx = svc.context();
    let dir = awm_plugin_sdk::config::awm_dir();
    let cfg = secrets::Config::load(&dir.join("secrets.json"))?;
    let places: Vec<Arc<dyn Vault>> = vec![Arc::new(Bw::new(Level::Everyday, &cfg, &dir)), Arc::new(Bw::new(Level::Ask, &cfg, &dir))];
    let outside: Arc<dyn Outside> = Arc::new(secrets::Mesh { hub: ctx.hub().clone(), seat_node: cfg.seat_node.clone() });
    let desk = Arc::new(Desk::new(places, outside, awm_trust::grant::grant_key_file(&dir).map_err(anyhow::Error::msg)?, cfg.seat.clone(), cfg.seat_node.clone(), &dir)?);
    let door = secrets::door::bind(&cfg.door)?;
    let (served, uid) = (desk.clone(), cfg.browser_uid);
    secrets::service(svc, desk)
        .on_ready(async move {
            ctx.spawn("door", async move { secrets::door::serve(door, served, uid).await });
        })
        .run()
        .await
}
