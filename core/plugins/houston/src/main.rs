//! Houston: the web interface to every agent session (docs/harness-chat/API.md).
//!
//! Houston uses a dedicated loopback port so its own sign-in governs access independently of gateway trust.

mod basic;
mod comments;
mod conv;
mod drafts;
mod events;
mod expiry;
mod exhibits;
mod exhibits_tool;
mod facts;
mod files;
mod fleet;
mod gate;
mod handover;
mod http;
mod live;
mod models;
mod notes;
mod page_state;
mod parts;
mod seats;
mod services;
mod sessions;
mod settings;
mod sites;
mod start;
mod term;
mod tree;
mod util;
mod voice;
mod web;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use awm_plugin_sdk::{Call, Service, VerbError};
use serde_json::json;

use crate::http::{App, Settings};

const HOST: &str = "houston.tony-xy-liu.com";
const PORT: u16 = 12230;
const APPROVER: &str = "https://auth.tony-xy-liu.com";

fn setting(name: &str, default: &str) -> String {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let service = Service::from_env()?;
    let env = service.context().env().clone();
    let hub = service.context().hub().clone();
    let settings = Settings {
        host: setting("AWM_HOUSTON_HOST", HOST),
        port: setting("AWM_HOUSTON_PORT", &PORT.to_string()).parse()?,
        approver: setting("AWM_APPROVER_ORIGIN", APPROVER).trim_end_matches('/').to_string(),
        secretary_seat: setting("AWM_HOUSTON_SECRETARY_SEAT", "secretary/main"),
        support_seat: setting("AWM_HOUSTON_SUPPORT_SEAT", "awm/houston-support"),
    };
    let grant_key = awm_trust::grant::grant_key_env(std::env::var(awm_trust::grant::GRANT_KEY_ENV).ok()).map_err(anyhow::Error::msg)?;
    let state_dir = env.state_dir();
    std::fs::create_dir_all(&state_dir)?;
    let gate_config = gate::Config { host: settings.host.clone(), node: env.node.clone(), approver: settings.approver.clone(), grant_key, state_file: state_dir.join("sign-ins.json") };
    let hidden = |project: &str, scope: &str| awm_plugin_sdk::privacy::hidden(project, Some(scope).filter(|s| !s.is_empty()));
    let fleet: Arc<dyn fleet::Fleet> = Arc::new(fleet::Mesh(hub.clone()));
    let app = Arc::new(App {
        node: env.node.clone(),
        gate: gate::Gate::open(gate_config, Box::new(util::now_s))?,
        sessions: sessions::Sessions::new(fleet.clone(), Some(hub)),
        drafts: drafts::Drafts::new(&state_dir),
        events: Arc::new(events::Events::open(state_dir.join("events.json"))),
        tree: tree::TreeCache::new(fleet.clone(), &env.node, &state_dir, Box::new(hidden)),
        web: web::Web::new(&state_dir, env.plugin_dir.as_deref()),
        live: live::Live::new(),
        prefs: settings::Prefs::open(state_dir.join("settings.json"))?,
        models: Default::default(),
        facts: Default::default(),
        expiry: expiry::Expiry::open(state_dir.join("sign-ins-seen.json")),
        seats: Default::default(),
        exhibits: exhibits::Exhibits::open(&state_dir),
        comments: comments::Comments::open(&state_dir),
        sites: sites::Sites::new(&awm_proto::mesh::Paths::new(awm_plugin_sdk::config::awm_dir()).run(), Box::new(hidden)),
        fleet,
        settings,
    });

    let listener = tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, app.settings.port))).await?;
    tracing::info!("houston: serving {} on {}", app.settings.host, listener.local_addr()?);
    let (serving, fresh) = (app.clone(), app.clone());
    tokio::spawn(async move { axum::serve(listener, http::router(serving)).await });
    tokio::spawn(live::keep_fresh(fresh));
    tokio::spawn(events::keep(app.clone()));
    for fact in facts::Fact::ALL {
        tokio::spawn(facts::keep(app.clone(), fact));
    }
    // The first read of every journal takes seconds, so no page waits for it.
    let early = app.clone();
    tokio::spawn(async move { early.tree.get(http::DAYS_DEFAULT, &early.sessions.current(http::FRESH).await).await });

    let status = app.clone();
    tools(service, app)
        .verb("houston", "status", "Where Houston listens, which page version it serves, and whether each node answered last.", json!([]), move |_call: Call| {
            let app = status.clone();
            async move {
                let snapshot = app.sessions.snapshot();
                Ok::<_, VerbError>(json!({
                    "listening": format!("127.0.0.1:{}", app.settings.port),
                    "host": app.settings.host,
                    "page_version": app.web.root().await.1,
                    "browsers": app.live.browsers(),
                    "nodes": snapshot.nodes,
                }))
            }
        })
        .run()
        .await
}

/// The tools that agents call.
fn tools(service: Service, app: Arc<App>) -> Service {
    comments::register(exhibits_tool::register(basic::register(service, app.clone()), app.clone()), app)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// The gateway refuses the whole service when it serves a tool that the manifest does not declare.
    #[test]
    fn the_manifest_declares_what_agents_call_and_no_more() {
        let site = http::tests::site();
        let service = tools(Service::new(awm_plugin_sdk::Env::new("http://127.0.0.1:1", "houston", "mizar", site.state.path())), site.app.clone());
        let served: BTreeSet<String> = service.manifest()["functions"].as_array().unwrap().iter().map(|f| f["tool"].as_str().unwrap().to_string()).collect();
        let manifest = awm_proto::manifest::Manifest::parse(include_str!("../awm-plugin.toml")).unwrap();
        let declared: BTreeSet<String> = manifest.tool.iter().filter(|t| t.name != "houston").flat_map(|t| t.verbs.iter().map(|v| format!("{}_{v}", t.name))).collect();
        assert_eq!(served, declared);
    }
}
