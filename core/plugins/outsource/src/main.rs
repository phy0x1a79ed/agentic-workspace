//! The `outsource` binary. With the `awm` feature, `outsource awm-plugin` runs the node's service under awm,
//! with the entry's reach taken from the edge list. outsource's own crates never import awm.

fn main() -> anyhow::Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    let r = rt.block_on(async_main());
    rt.shutdown_background();
    r
}

async fn async_main() -> anyhow::Result<()> {
    let cmd = outsource::cli::command();
    #[cfg(feature = "awm")]
    let cmd = cmd.subcommand(clap::Command::new("awm-plugin").about("Run as the awm outsource service."));
    let m = cmd.get_matches();
    #[cfg(feature = "awm")]
    if m.subcommand_name() == Some("awm-plugin") {
        return awm::run().await;
    }
    outsource::cli::run(m).await
}

#[cfg(feature = "awm")]
mod awm {
    use awm_plugin_sdk::{config, Call, Service, VerbError};
    use awm_trust::edges::EdgeKey;
    use outsource::{offer, roles, surfaces};
    use outsource_proto::{Msg, WatchArgs};
    use serde_json::{json, Value};
    use std::sync::Arc;

    /// The catalog's JSON schema as the plugin contract's param list.
    fn params(schema: &str) -> Value {
        let schema: Value = serde_json::from_str(schema).expect("catalog schema is JSON");
        let required: Vec<&str> = schema["required"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let list: Vec<Value> = schema["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, p)| {
                json!({"name": name, "type": p["type"], "required": required.contains(&name.as_str()),
                       "description": p.get("description").and_then(Value::as_str).unwrap_or("")})
            })
            .collect();
        Value::Array(list)
    }

    /// The session that made the call, as the gateway stamped it, for the promise's record.
    fn caller(call: &Call) -> outsource_proto::Caller {
        let c = &call.caller;
        let (project, scope) = match c.scope.as_deref().and_then(|s| s.split_once('/')) {
            Some((p, s)) => (Some(p.to_string()), Some(s.to_string())),
            None => (None, c.scope.clone()),
        };
        outsource_proto::Caller { node: c.origin.clone().unwrap_or_else(|| c.node.clone()), session: c.name.clone().or_else(|| c.session.clone()), project, scope }
    }

    /// The caller's args without the gateway's private `_` keys and the `node` the SDK routes by,
    /// which outsource's strict args refuse.
    fn outsource_args(call: &Call) -> Value {
        let mut args = call.args.clone();
        if let Some(obj) = args.as_object_mut() {
            obj.retain(|k, _| !k.starts_with('_') && k != "node");
        }
        args
    }

    /// An attach command per node this one holds a user edge to. `AWM_EDGE_WAKE=0` keeps a redial
    /// from waking a sleeping node.
    fn links() -> Vec<String> {
        let here = config::here();
        let edges = match config::edges() {
            Ok(e) => e,
            Err(e) => {
                tracing::warn!("outsource: no edge list, so no other node's providers: {e:#}");
                return vec![];
            }
        };
        let bin = config::awm_dir().join("bin/outsource");
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default());
        let bin = bin.strip_prefix(&home).unwrap_or(&bin).display().to_string();
        edges
            .dialable_from(&here)
            .into_iter()
            .filter(|n| edges.key(&here, n) == Some(EdgeKey::User))
            .map(|n| format!("AWM_EDGE_WAKE=0 ssh -o BatchMode=yes -o ConnectTimeout=10 {n} {bin} attach"))
            .collect()
    }

    pub async fn run() -> anyhow::Result<()> {
        awm_plugin_sdk::telemetry::init();
        let market = outsource_market::Market::new(&config::here());
        market.keep(&roles::outsource_dir());
        let client = Arc::new(roles::local_client(&market, "awm"));
        let mut svc = Service::from_env()?.emitter("promise", Some("A outsource promise changed phase."));
        for v in surfaces::remote_verbs() {
            let (client, verb) = (client.clone(), v.name);
            svc = svc.verb("outsource", v.name, v.summary, params(v.schema), move |call: Call| {
                let client = client.clone();
                async move {
                    surfaces::invoke(&client, verb, outsource_args(&call), &offer::Site::afar(), Some(caller(&call))).await.map_err(|e| {
                        let name = e["args"]["name"].as_str().unwrap_or("doesNotUnderstand").to_string();
                        VerbError::new(name, e.to_string())
                    })
                }
            });
        }
        let hosted = roles::providers().await;
        if let Err(e) = &hosted {
            tracing::error!("outsource: no providers here: {e:#}");
        }
        let hosted = hosted.ok();
        let rows = hosted.clone();
        svc = svc
            .verb("outsource", "providers", "This node's providers: capacity and running jobs.", json!([]), move |_: Call| {
                let rows = rows.as_ref().map(|h| h.summary()).unwrap_or_default();
                async move { Ok::<_, VerbError>(json!({"node": config::here(), "providers": rows})) }
            })
            .hidden();
        let jobs = market.clone();
        svc = svc
            .verb("outsource", "jobs", "The promises this node's market holds: every open one, and those that ended in the last hour. It answers only a plugin.", json!([]), move |call: Call| {
                let listed = call.caller_plugin().is_some().then(|| json!({"jobs": jobs.jobs()}));
                async move { listed.ok_or_else(|| VerbError::permission("only a plugin may list the jobs; ask `status` for your own")) }
            })
            .hidden();
        let ctx = svc.context();
        let events = roles::local_client(&market, "awm-events");
        let mut rx = events.events().expect("fresh client");
        tokio::spawn(async move {
            let _keep = &events;
            if events.ask(Msg::Watch(WatchArgs { promises: vec![] })).await.is_ok() {
                while let Some(Msg::Event(ev)) = rx.recv().await {
                    ctx.emit("promise", &ev);
                }
            }
        });
        let socket = roles::MarketConfig::load()?.socket.unwrap_or_else(roles::default_socket);
        if let Some(hosted) = hosted {
            tokio::spawn(async move {
                if let Err(e) = roles::serve(market, hosted, socket, links()).await {
                    tracing::error!("outsource service: {e:#}");
                }
            });
        } else {
            market.open();
        }
        svc.run().await
    }
}
