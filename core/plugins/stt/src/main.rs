use std::path::PathBuf;

use stt::term::Config;
use stt::Stt;

fn main() -> anyhow::Result<()> {
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run())
}

async fn run() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let cfg = Config {
        image: var("STT_IMAGE").unwrap_or_else(|| "awm-stt:latest".into()),
        state: var("STT_STATE").map(PathBuf::from).unwrap_or_else(awm_plugin_sdk::config::awm_dir),
        user: var("STT_DOCKER_USER"),
    };
    let stt = Stt::new(cfg);
    let svc = awm_plugin_sdk::Service::from_env()?;
    let ctx = svc.context();
    let supervised = stt.clone();
    stt::service(svc, stt)
        .on_ready(async move {
            ctx.spawn("dictation", async move {
                supervised.supervise().await;
                Ok(())
            });
        })
        .run()
        .await
}
