//! The cxh plugin: serves harness@1 as `harness-cx` over Codex sessions, which one Codex server
//! per node hosts. `cxh hook <name>` and `cxh open <session>` are the command's other two uses.

mod app;
mod brief;
mod catalogue;
mod effects;
mod hooks;
mod identity;
#[cfg(test)]
mod live;
mod control;
mod paths;
mod read;
mod rpc;
mod server;
mod start;
mod store;
mod threads;
mod verbs;
mod work;

use std::time::Duration;

use awm_plugin_sdk::{Call, Service, VerbError};

use crate::app::{App, Who};
use crate::paths::Paths;
use crate::verbs::{specs, HARNESS_TOOL};

/// `cxh open <session id or name>`: attach this terminal to the session's thread in the node's server.
fn open(target: &str) -> anyhow::Result<()> {
    use std::os::unix::process::CommandExt;
    let paths = Paths::from_env();
    let store = store::Store::open(&paths.state_dir, &paths.secret(), paths.sessions_dir())?;
    let rec = store::thread_of(target)
        .and_then(|t| store.get(&t))
        .or_else(|| store.all().into_iter().find(|r| r.name.eq_ignore_ascii_case(target) && r.phase != store::Phase::Retired))
        .ok_or_else(|| anyhow::anyhow!("no Codex session matches '{target}'"))?;
    let mut cmd = std::process::Command::new(&paths.codex_bin);
    cmd.args(["resume", &rec.thread, "--remote", &format!("unix://{}", paths.socket().display())]);
    if let Some(home) = &paths.codex_home {
        cmd.env("CODEX_HOME", home);
    }
    Err(cmd.exec().into())
}

/// A hook blocks on a runtime of its own, so it runs before the service's exists.
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("hook") => std::process::exit(hooks::main(args.get(1).map(String::as_str))),
        Some("open") => open(args.get(1).map(String::as_str).unwrap_or_default()),
        _ => serve(),
    }
}

#[tokio::main]
async fn serve() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let svc = Service::from_env()?;
    let paths = Paths::from_env();
    let hub = svc.context().hub().clone();
    let (app, effects_rx, events_rx) = App::new(paths, hub.clone())?;
    let svc = specs().into_iter().fold(svc, |svc, spec| {
        let (verb, app) = (spec.verb, app.clone());
        svc.verb(HARNESS_TOOL, verb, &spec.description, spec.params, move |c: Call| {
            let app = app.clone();
            async move {
                let who = Who { session: c.caller_session().map(str::to_string), trusted: c.trusted(), plugin: c.caller_plugin().is_some(), remote: c.remote(), houston: c.caller_plugin() == Some("houston") };
                let out = app.handle(verb, &c.args, &who).await?;
                Ok::<_, VerbError>(if verb == "list" { awm_sight::Sight::of(&c).trim(out, "sessions") } else { out })
            }
        })
        .function(&format!("harness_{verb}"))
        .surfaces(["cli", "http"])
        .timeout(Duration::from_secs(spec.timeout))
    });
    let ready = app.clone();
    svc.on_ready(async move {
        tokio::spawn(effects::run(ready.clone(), effects_rx));
        tokio::spawn(app::report_events(ready.hub.clone(), events_rx));
        ready.ready().await;
    })
    .run()
    .await
}
