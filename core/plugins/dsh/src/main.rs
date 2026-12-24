//! The dsh plugin: supervises the DeepSeek harness web fork on loopback, steers its model route,
//! serves harness@1 over its sessions as `harness-ds`, and declares the fork's front, which auth opens.

mod brief;
mod catalogue;
#[cfg(test)]
mod fixtures;
mod feed;
mod fork;
mod hooks;
mod lifecycle;
mod paths;
mod pin;
mod read;
mod records;
mod sessions;
mod settings;
mod snapshot;
mod supervisor;
mod verbs;
mod waiting;
mod work;

use std::sync::Arc;
use std::time::Duration;

use awm_harness::contract::keys::Keys;
use awm_harness::contract::Reporter;
use awm_plugin_sdk::{Call, Service, VerbError};
use clap::Parser;

use crate::catalogue::{Catalogue, LocalRoute};
use crate::lifecycle::{HubReflection, Lifecycle};
use crate::paths::Paths;
use crate::records::Records;
use crate::sessions::{ProcFs, Sessions, Who, IDLE_WAIT, POLL};
use crate::settings::Settings;
use crate::supervisor::Supervisor;
use crate::verbs::{specs, App, HARNESS_TOOL};
use crate::waiting::Waiting;

/// The OpenRouter the pin forwards to and the allowance reads.
const OPENROUTER: &str = "https://openrouter.ai";

/// `dsh state <cmd>`: the pre-redux state check.
#[derive(clap::Parser)]
struct StateCli {
    #[command(subcommand)]
    cmd: awm_statecheck::cli::StateCmd,
}

/// The `dsh` tool runs the harness itself, so it is for plugins and trusted callers. `respond`
/// speaks for the person, so no session may call it, and no plugin for a session.
fn refuse_caller(tool: &str, verb: &str, c: &Call) -> Result<(), VerbError> {
    if tool == HARNESS_TOOL {
        return plugins_only(verb, c.caller_plugin());
    }
    if matches!(verb, "status" | "url") {
        return Ok(());
    }
    if verb == "respond" && c.caller_session().is_some() {
        return Err(VerbError::permission("respond answers for a person, so a session may not call it"));
    }
    if c.caller_plugin().is_none() && !c.trusted() {
        return Err(VerbError::permission(format!("dsh {verb} is for trusted callers")));
    }
    Ok(())
}

/// `plan_answer`, `work_stop`, `take_back` and `default_model` act for a person, so only Houston may call them:
/// an agent that could would approve its own plan. `account` answers any plugin and no agent.
fn plugins_only(verb: &str, plugin: Option<&str>) -> Result<(), VerbError> {
    match verb {
        "plan_answer" | "work_stop" | "take_back" | "default_model" if plugin != Some("houston") => {
            Err(VerbError::permission(format!("{verb} answers for a person, so only the plugin houston may call it")))
        }
        "account" if plugin.is_none() => Err(VerbError::permission("account answers only a plugin")),
        _ => Ok(()),
    }
}

/// Every verb of [`specs`], bound to `app`.
fn service(svc: Service, app: Arc<App>) -> Service {
    specs().into_iter().fold(svc, |svc, spec| {
        let (tool, verb, app) = (spec.tool, spec.verb, app.clone());
        let mut svc = svc.verb(tool, verb, &spec.description, spec.params, move |c: Call| {
            let app = app.clone();
            let who = Who {
                session: c.caller_session().map(str::to_string),
                name: c.caller.name.clone().filter(|n| !n.is_empty()),
                peer: c.remote() || c.caller_node() != c.ctx.env().node,
                houston: c.caller_plugin() == Some("houston"),
            };
            async move {
                refuse_caller(tool, verb, &c)?;
                let out = app.handle(tool, verb, &c.args, &who).await?;
                Ok::<_, VerbError>(if (tool, verb) == (HARNESS_TOOL, "list") { awm_sight::Sight::of(&c).trim(out, "sessions") } else { out })
            }
        });
        if tool == HARNESS_TOOL {
            svc = svc.function(&format!("harness_{verb}")).surfaces(["cli", "http"]);
        }
        match spec.timeout {
            Some(t) => svc.timeout(Duration::from_secs(t)),
            None => svc,
        }
    })
}

impl App {
    /// Retarget moved config links and seed the route. The harness stays down until a `start`.
    async fn boot(self: &Arc<Self>) {
        let paths = self.sup.paths.clone();
        let awm_dir = self.awm_dir.clone();
        let done = tokio::task::spawn_blocking(move || {
            let local = LocalRoute::read(&paths.local_route_file()).ok();
            (Settings::new(paths.settings_file()).ensure_with(local.as_ref()), hooks::reconcile(&paths, &awm_dir))
        })
        .await;
        match done {
            Ok((seeded, hooked)) => tracing::info!("dsh: routes {}, hooks {}", if seeded["changed"] == true { "seeded" } else { "declared" }, hooked["changes"]),
            Err(e) => tracing::error!("dsh: boot step failed: {e}"),
        }
    }

    /// Once the service is reachable: resend the events reflection did not take last time.
    async fn after_ready(&self) -> usize {
        let sent = self.sessions.reporter.resend().await;
        if sent > 0 {
            tracing::info!("dsh: resent {sent} spooled harness events");
        }
        sent
    }
}

/// Respawn a harness that died while wanted, every `DSH_HEALTH_INTERVAL_S`. It watches the
/// process, not an HTTP probe: a slow probe during a long completion is not a death.
fn health(app: Arc<App>) -> awm_plugin_sdk::Supervised {
    awm_plugin_sdk::spawn_supervised("dsh:health", Duration::from_secs(5), move || {
        let app = app.clone();
        async move {
            loop {
                tokio::time::sleep(app.sup.paths.health_interval).await;
                let res = app.sup.reconcile().await;
                if res["action"] == "respawned" {
                    tracing::warn!("dsh: harness respawned (previous exit {})", res["previous_exit"]);
                    app.sup.await_listening().await;
                    app.sessions.lifecycle.kick();
                }
            }
        }
    })
}

/// The app over `paths`, and the session events it emits for reflection.
fn assemble(paths: &Paths, hub: awm_plugin_sdk::Hub, reporter: Reporter, awm_dir: std::path::PathBuf, pin: Arc<pin::Pin>) -> anyhow::Result<(Arc<App>, tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>)> {
    std::fs::create_dir_all(&paths.state_dir)?;
    let (records, waiting) = (Arc::new(Records::new(paths.records_dir())), Arc::new(Waiting::default()));
    let (lifecycle, events) = Lifecycle::new(records.clone(), waiting.clone(), paths.home.clone());
    let sessions = Arc::new(Sessions {
        fork: fork::Fork::new(paths.port, fork::token(&paths.api_token_file())?),
        procs: Box::new(ProcFs),
        reporter,
        lifecycle,
        records,
        waiting,
        keys: Keys::open(&paths.secret_file())?,
        catalogue: Arc::new(Catalogue::new(paths.local_route_file(), OPENROUTER.into())),
        paths: paths.clone(),
        hub,
        idle_wait: IDLE_WAIT,
        poll: POLL,
        retire_delay: Duration::from_secs(2),
        tickets: Default::default(),
    });
    let app = Arc::new(App {
        sessions,
        settings: Settings::new(paths.settings_file()),
        awm_dir,
        pin,
        sup: Supervisor::new(paths.clone()),
    });
    Ok((app, events))
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("hook") {
        std::process::exit(hooks::main(args.get(1).map(String::as_str).unwrap_or_default()));
    }
    run(args)
}

#[tokio::main]
async fn run(args: Vec<String>) -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let awm_dir = awm_plugin_sdk::config::awm_dir();
    if args.first().map(String::as_str) == Some("state") {
        let cli = StateCli::parse_from(std::iter::once("dsh state".to_string()).chain(args.into_iter().skip(1)));
        std::process::exit(awm_statecheck::cli::run(&cli.cmd, "dsh", &snapshot::decl(&awm_dir)?)?);
    }
    let svc = Service::from_env()?;
    let paths = Paths::from_env();
    let reporter = Reporter::new(svc.context().hub().clone(), paths.spool());
    let pin = pin::Pin::new(OPENROUTER.into(), std::env::var("DSH_OPENROUTER_PROVIDER").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| "deepseek".into()));
    let (app, session_events) = assemble(&paths, svc.context().hub().clone(), reporter, awm_dir, pin.clone())?;
    let (boot, ready, down) = (app.clone(), app.clone(), app.clone());
    service(svc, app)
        .on_start(async move {
            boot.boot().await;
            match tokio::net::TcpListener::bind(("127.0.0.1", pin::PORT)).await {
                Ok(listener) => {
                    tokio::spawn(pin::serve(listener, pin));
                }
                Err(e) => tracing::error!("dsh: the OpenRouter pin cannot bind {}: {e}; the hosted route will fail", pin::PORT),
            }
            Ok(())
        })
        .on_ready(async move {
            ready.after_ready().await;
            let reflection = HubReflection(ready.sessions.hub.clone());
            lifecycle::spawn(ready.sessions.lifecycle.clone(), session_events, ready.sessions.fork.clone(), reflection);
            let boot = ready.clone();
            tokio::spawn(async move { boot.revive_at_start(verbs::REVIVE_WAIT).await });
            health(ready);
        })
        .on_shutdown(async move {
            down.sup.stop().await;
        })
        .run()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork::stub;
    use crate::sessions::tests::recording;
    use crate::verbs::{CAPABILITIES, CONTRACT_VERBS, START_OPTIONS};
    use serde_json::json;

    #[test]
    fn only_houston_answers_a_plan_or_stops_work() {
        for verb in ["plan_answer", "work_stop", "take_back", "default_model"] {
            assert!(plugins_only(verb, Some("houston")).is_ok());
            assert!(plugins_only(verb, Some("other")).is_err(), "{verb} by another plugin");
            assert!(plugins_only(verb, None).is_err(), "{verb} by a session or a person's shell");
        }
        assert!(plugins_only("account", Some("other")).is_ok() && plugins_only("account", None).is_err());
        assert!(plugins_only("plan", None).is_ok() && plugins_only("work", None).is_ok());
    }

    #[test]
    fn the_manifest_names_every_verb_dsh_serves_and_platform_declares_what_it_does() {
        let manifest = include_str!("../awm-plugin.toml");
        for spec in specs() {
            assert!(manifest.contains(&format!("\"{}\"", spec.verb)), "{} is not in the manifest", spec.verb);
        }
        let harness: Vec<&str> = specs().into_iter().filter(|s| s.tool == HARNESS_TOOL).map(|s| s.verb).collect();
        for verb in CONTRACT_VERBS {
            assert!(harness.contains(&verb), "{verb} has no spec");
        }
        for cap in CAPABILITIES.iter().filter(|c| **c != "shared_process") {
            assert!(CONTRACT_VERBS.contains(cap), "capability {cap} has no verb");
        }
        for option in START_OPTIONS {
            let start = specs().into_iter().find(|s| s.tool == HARNESS_TOOL && s.verb == "start").unwrap();
            assert!(start.params.as_array().unwrap().iter().any(|p| p["name"] == option), "start does not take {option}");
        }
        assert_eq!(settings::BASE_URL, pin::base_url(pin::PORT));
    }

    #[test]
    fn a_verb_may_run_as_long_as_the_steps_it_holds_and_as_long_as_reflection_waits_for_it() {
        let timeout = |verb: &str| specs().into_iter().find(|s| s.tool == HARNESS_TOOL && s.verb == verb).unwrap().timeout.unwrap();
        // start: the fork's bind wait (60 s) and the calls after it; revive: the same, then a look at every pin.
        assert!(timeout("start") >= 600 && timeout("revive_pinned") >= 600);
        // stop makes up to three fork calls of 30 s each.
        assert!(timeout("stop") > 90 && timeout("resume") >= 90 && timeout("set") >= 120);
        assert!(CONTRACT_VERBS.iter().all(|v| timeout(v) >= 60));
    }

    #[tokio::test]
    async fn a_revive_that_fails_still_leaves_this_boots_report_with_its_failures() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path(), stub::dead_port().await);
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        let (reporter, _seen) = recording(paths.spool(), true);
        let hub = awm_plugin_sdk::Hub::new(dir.path(), "test", "dsh", dir.path().join("dsh.key"));
        let (app, _events) = assemble(&paths, hub, reporter, dir.path().to_path_buf(), pin::Pin::new(String::new(), "deepseek".into())).unwrap();
        let pinned = crate::records::Record { session_id: crate::fixtures::R9.into(), fork_session_id: crate::fixtures::FORK.into(), pinned: true, ..Default::default() };
        app.sessions.records.put(&pinned).unwrap();
        assert_eq!(app.revive_report()["this_boot"], false);
        app.revive_at_start(Duration::from_millis(10)).await;
        let report = app.revive_report();
        assert_eq!(report["this_boot"], true, "boot standby has a report to read: {report}");
        assert_eq!(report["report"]["failed"], json!([crate::fixtures::R9]));
        // A restart of the plugin revives again while a session is pinned, with the boot unchanged.
        let first = std::fs::metadata(paths.revive_file()).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        app.revive_at_start(Duration::from_millis(10)).await;
        assert_ne!(std::fs::metadata(paths.revive_file()).unwrap().modified().unwrap(), first);
        // With nothing pinned the report is written at once, and the fork is not started.
        let idle = tempfile::tempdir().unwrap();
        let paths = Paths::under(idle.path(), stub::dead_port().await);
        let (reporter, _seen) = recording(paths.spool(), true);
        let hub = awm_plugin_sdk::Hub::new(idle.path(), "test", "dsh", idle.path().join("dsh.key"));
        let (app, _events) = assemble(&paths, hub, reporter, idle.path().to_path_buf(), pin::Pin::new(String::new(), "deepseek".into())).unwrap();
        app.revive_at_start(Duration::from_secs(60)).await;
        assert_eq!((app.revive_report()["this_boot"].clone(), app.revive_report()["report"]["ok"].clone()), (json!(true), json!(true)));
        assert!(!crate::supervisor::listening(paths.port).await);
    }

    #[tokio::test]
    async fn the_spool_is_resent_after_ready_and_boot_seeds() {
        let dir = tempfile::tempdir().unwrap();
        let port = stub::dead_port().await;
        let paths = Paths::under(dir.path(), port);
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        std::fs::write(paths.spool(), "{\"session_id\":\"ds00\",\"kind\":\"done\",\"ticket\":\"t\"}\n").unwrap();
        let (reporter, seen) = recording(paths.spool(), true);
        let hub = awm_plugin_sdk::Hub::new(dir.path(), "test", "dsh", dir.path().join("dsh.key"));
        let (app, _events) = assemble(&paths, hub, reporter, dir.path().to_path_buf(), pin::Pin::new(String::new(), "deepseek".into())).unwrap();
        app.boot().await;
        assert!(paths.settings_file().is_file(), "boot seeds the route");
        assert!(paths.hooks_file().is_file(), "boot writes the fork's hooks");
        assert_eq!(app.after_ready().await, 1);
        assert_eq!(seen.lock().unwrap()[0]["ticket"], "t");
        assert!(!paths.spool().exists());
    }
}
