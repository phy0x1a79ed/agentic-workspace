//! The channel plugin: private channels to the other side of a room or a machine, and the sites
//! each node serves.
//!
//! One binary serves three services and picks one by `AWM_SERVICE_NAME`. `channel` runs on every
//! member node, holds its sessions' channels and supervises `tether-operator`. `relay` runs on
//! the public host, keeps every room and issues every machine slot, and supervises
//! `tether-relay`. `sites` runs on every node and serves that node's front. `channel issue` is the
//! operator daemon's slot issuer: the daemon runs it once per request, with one JSON object on
//! stdin and one on stdout. `channel sites-import` moves pages' index into the public front.

mod channel;
mod db;
mod frame;
mod kinds;
mod manifest;
mod relay;
mod seat;
mod site;
mod tether;

use std::sync::Arc;
use std::time::Duration;

use awm_plugin_sdk::hub::{CallOpts, Hub, HubError};
use awm_plugin_sdk::{Call, Service, VerbError};
use serde_json::{json, Value};

use channel::{Channels, Parts};
use manifest::VerbSpec;
use relay::store::Member;
use relay::Relay;
use tether::adopted::{self, Adopted, Launch};
use tether::paths::{Paths, Role};
use tether::stream::{Mark, SessionLogs, Stream};

/// The relay's refusal, as the channel half reports it.
fn relay_error(e: HubError) -> String {
    match e {
        HubError::Verb { error, .. } => error,
        HubError::NotInstalled { detail, .. } | HubError::NotUp { detail, .. } | HubError::Http { detail, .. } => detail,
        HubError::Transport { reason, .. } => format!("the relay could not be reached: {reason}"),
    }
}

/// Publish `table`'s verbs of `tool`, each served by `handle`.
fn verbs<F, Fut>(mut svc: Service, tool: &str, description: &str, table: &[VerbSpec], handle: F) -> Service
where
    F: Fn(Call) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Value, VerbError>> + Send + 'static,
{
    svc = svc.api("description", json!(description));
    for v in table {
        let params: Value = serde_json::from_str(v.params).expect("the verb table's params are JSON");
        svc = svc.verb(tool, v.name, v.description, params, handle.clone());
        if let Some(t) = v.timeout_s {
            svc = svc.timeout(Duration::from_secs(t));
        }
        if v.hidden {
            svc = svc.hidden();
        }
    }
    svc
}

// -- the channel half --------------------------------------------------------

/// Every kind the channel tool serves, in the order a channel's name is matched against them.
/// A new kind is one more `.with(..)` line here.
fn registry(ch: &Arc<Channels>, host: Option<Arc<seat::Host>>) -> frame::Registry {
    frame::Registry::new()
        .with(Arc::new(kinds::seat::SeatKind::new(host)))
        .with(Arc::new(kinds::room::Room { ch: ch.clone() }))
        .with(Arc::new(kinds::machine::Machine { ch: ch.clone() }))
        .with(Arc::new(kinds::bot::Bot::default()))
        .with(Arc::new(kinds::peer::Peer { ch: ch.clone() }))
        .with(Arc::new(kinds::browser::Browser::default()))
        .with(Arc::new(kinds::bucket::Inbox::default()))
        .with(Arc::new(kinds::bucket::Drive::default()))
        .with(Arc::new(kinds::bucket::Calendar::default()))
        .with(Arc::new(kinds::site::Site::new(ch.clone())))
}

const ATTACH: &str = r#"For a plugin service that holds a persistent room: its room, opened the first time, and the loopback `port` and one-use `token` of channel's direct socket. The service then holds that socket, and the room's messages and its writes cross it, never the gateway. The room outlives the socket. A service that holds several rooms names each with `key`."#;
const DELIVER: &str = r#"Type one line into a session's prompt, on this node or on `node`, as a pushed line: a DM reply, a signed grant, a peer's message. `to` is the session's id or name. The answer says whether it was delivered."#;

const HOLDS_SEAT: &str = r#"Whether `session` is the agent of `seat` on this node: `{holds}` and nothing else, so a plugin can check a private seat's holder without seeing the seat."#;

/// The channel tool: its six verbs over every kind, and the service verbs plugins call.
fn channel_service(svc: Service, ch: Arc<Channels>, host: Option<Arc<seat::Host>>) -> Service {
    let (a, d, seats) = (ch.clone(), ch.clone(), host.clone());
    registry(&ch, host)
        .publish(svc)
        .verb("channel", "attach", ATTACH, json!([{"name": "key", "type": "string", "description": "Which of the service's rooms, for a service that holds one per key."}]), move |call| {
            let ch = a.clone();
            async move { ch.attach(&kinds::holder(&call)?).await }
        })
        .timeout(Duration::from_secs(90))
        .hidden()
        .verb(
            "channel",
            "deliver",
            DELIVER,
            json!([
                {"name": "to", "type": "string", "required": true, "description": "The session, by its id or name."},
                {"name": "node", "type": "string", "description": "The session's node, when it is not this one."},
                {"name": "text", "type": "string", "required": true, "description": "The line."},
                {"name": "from", "type": "object", "description": "Who sent it: `session`, `name`, `node`, `level`, for the receiving node's peer log."}
            ]),
            move |call| {
                let ch = d.clone();
                async move {
                    let (to, text) = (channel::text(&call.args, "to"), channel::text(&call.args, "text"));
                    if to.is_empty() || text.is_empty() {
                        return Err(channel::refuse("deliver names the session `to` and the `text`"));
                    }
                    let node = Some(channel::text(&call.args, "node")).filter(|n| !n.is_empty());
                    let from = call.args.get("from").cloned().unwrap_or(json!({}));
                    kinds::peer::Peer::deliver(&ch, &call, &to, node.as_deref(), &text, &from).await
                }
            },
        )
        .timeout(Duration::from_secs(120))
        .hidden()
        .verb(
            "channel",
            "holds_seat",
            HOLDS_SEAT,
            json!([{"name": "seat", "type": "string", "required": true, "description": "The seat's name, such as `secretary/main`."},
                   {"name": "session", "type": "string", "required": true, "description": "The session's `cc…` id."}]),
            move |call| {
                let host = seats.clone();
                async move {
                    let (seat, session) = (channel::text(&call.args, "seat"), channel::text(&call.args, "session"));
                    let all = match &host {
                        Some(h) => h.seats.store.all().await,
                        None => vec![],
                    };
                    Ok(json!({"holds": !session.is_empty() && all.iter().any(|s| s.name() == seat && s.session_id == session)}))
                }
            },
        )
        .hidden()
}

/// The argv the operator daemon runs for each slot: this plugin's installed binary.
fn issuer_argv() -> Vec<String> {
    let installed = awm_plugin_sdk::config::awm_dir().join("bin").join("channel");
    let bin = if installed.is_file() { installed } else { std::env::current_exe().unwrap_or(installed) };
    vec![bin.display().to_string(), "issue".into()]
}

/// The tether binary of `paths`' role: fetched at its pin, then adopted for good.
fn supervise(ctx: &awm_plugin_sdk::Context, paths: Paths, child: Arc<Adopted>) {
    ctx.spawn("tether", async move {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(200)).build()?;
        if let Err(e) = tether::fetch::fetch(&paths, &tether::fetch::Source::from_env(), &client).await {
            tracing::warn!("tether fetch failed, keeping the binaries in place: {e}");
        }
        child.supervise_forever().await;
        Ok(())
    });
}

async fn run_channel(svc: Service) -> anyhow::Result<()> {
    let ctx = svc.context();
    let awm_dir = awm_plugin_sdk::config::awm_dir();
    let paths = Paths::new(Role::Operator, &awm_dir);
    let child = Adopted::new(paths.clone(), adopted::operator_probe(paths.control_socket()), Launch::from_env(&paths, Some(issuer_argv())));
    let stream = Stream::new(Mark::load(&paths.stream_state()), SessionLogs::new(paths.sessions_dir()));
    let machines = Arc::new(channel::machines::Machines::new(stream.clone(), Some(child.clone()), paths.clone(), channel::machines::socket_control(&paths)));
    let dir = awm_plugin_sdk::config::service_dir("channel");
    let hub = ctx.hub().clone();
    let (h1, h2, h3) = (hub.clone(), hub.clone(), hub.clone());
    let channels = Channels::new(Parts {
        here: ctx.env().node.clone(),
        store: channel::store::Store::open(&dir.join("channels.db"))?,
        relay: Arc::new(move |verb, args, timeout| {
            let hub = h1.clone();
            // relay serves this node's channel, never a session: a spawned task drops the caller's identity.
            let call = tokio::spawn(async move { hub.call_with("relay", verb, args, &CallOpts { timeout, ..CallOpts::default() }).await.map_err(relay_error) });
            Box::pin(async move { call.await.map_err(|e| format!("the relay call stopped: {e}"))? })
        }),
        machines,
        send: Arc::new(move |node, session, text| {
            let hub = h2.clone();
            Box::pin(async move { awm_plugin_sdk::push::reflect(&hub, &node, &session, &text).await })
        }),
        transcripts: channel::lines::Transcripts { root: dir.join("transcripts") },
        list_sessions: Arc::new(move || {
            let hub = h3.clone();
            Box::pin(async move { awm_plugin_sdk::holders::live_sessions(&hub).await })
        }),
        feed_wait_s: channel::FEED_WAIT_S,
    });
    let (ready, down) = (channels.clone(), channels.clone());
    let socket = paths.control_socket();
    supervise(&ctx, paths, child);
    let host = seat::Host::open(&hub, channels.clone()).await?;
    let seats = host.clone();
    let svc = channel_service(svc, channels, host)
        .on_ready(async move {
            if let Some(h) = &seats {
                h.start();
            }
            tokio::spawn(stream.clone().watch_forever(socket));
            ready.resume();
            tokio::spawn(ready.clone().feed_forever());
            let door = ready.clone();
            tokio::spawn(async move {
                if let Err(e) = door.serve_door().await {
                    tracing::error!("channel's direct socket for services stopped: {e}");
                }
            });
            awm_plugin_sdk::sessions::SessionWatch::new(hub, "channel", move |_node| {
                let ready = ready.clone();
                async move {
                    ready.prune().await;
                }
            })
            .ensure(&awm_plugin_sdk::config::node_name());
        })
        .on_shutdown(async move {
            down.stop();
            down.machines.stream.shutdown();
        });
    svc.run().await
}

// -- the relay half ----------------------------------------------------------

const RESTORE_KEYS: [&str; 3] = ["slot", "token", "owner"];
const PUBLIC_URL_ENV: &str = "AWM_TETHER_PUBLIC_URL";

/// The calling node, once the call is shown to be that node's own service.
fn node_of(call: &Call) -> Result<String, VerbError> {
    if call.caller_session().is_some() {
        return Err(relay::refuse("a session holds rooms through its own node's `channel` tool, never through relay"));
    }
    if call.caller_trust() != Some("trusted") {
        return Err(relay::refuse("only a member node's channel service calls relay"));
    }
    Ok(call.caller.node.clone())
}

fn member_of(call: &Call) -> Result<Member, VerbError> {
    let node = node_of(call)?;
    let raw = call.args.get("member").filter(|m| m.is_object());
    let session = raw.and_then(|m| m.get("session")).and_then(Value::as_str).filter(|s| !s.is_empty());
    let (Some(raw), Some(session)) = (raw, session) else {
        return Err(relay::refuse("`member` names the session this call acts for"));
    };
    let name = channel::text(raw, "name");
    let level = Some(channel::text(raw, "level")).filter(|l| !l.is_empty()).unwrap_or_else(|| "untrusted".into());
    let who = format!("{}@{node}", if name.is_empty() { session } else { &name });
    Ok(Member { node, session: session.to_string(), name, level, who })
}

async fn relay_verb(r: Arc<Relay>, child: Arc<Adopted>, call: Call) -> Result<Value, VerbError> {
    let name = channel::text(&call.args, "name");
    match call.verb.as_str() {
        "open" => {
            let persistent = matches!(call.args.get("persistent"), Some(v) if v == &json!(true) || v == &json!("true") || v == &json!(1));
            r.open(&member_of(&call)?, persistent).await
        }
        "join" => r.join(&member_of(&call)?, &name).await,
        "write" => {
            let message = call.args.get("message").filter(|m| m.is_object()).cloned().ok_or_else(|| relay::refuse("`message` is an object"))?;
            r.write(&member_of(&call)?, &name, &message).await
        }
        "close" => r.close(&member_of(&call)?, &name).await,
        "history" => {
            let after = frame::number(&call.args, "after")?.unwrap_or(0);
            let limit = frame::number(&call.args, "limit")?.unwrap_or(200);
            r.history(&member_of(&call)?, &name, after, limit)
        }
        "clear" => r.clear(&member_of(&call)?, &name).await,
        "take_back" => {
            let seq = frame::number(&call.args, "seq")?.ok_or_else(|| relay::refuse("take_back names the message by `seq`"))?;
            r.take_back(&member_of(&call)?, &name, seq).await
        }
        "status" => Ok(r.status(&member_of(&call)?)),
        "feed" => {
            let live = match call.args.get("live") {
                None | Some(Value::Null) => None,
                Some(Value::Array(list)) => Some(list.iter().map(|s| s.as_str().map(str::to_string).unwrap_or_else(|| s.to_string())).collect()),
                Some(_) => return Err(relay::refuse("`live` is a list of session ids, or absent")),
            };
            let acks = match call.args.get("acks") {
                None | Some(Value::Null) => vec![],
                Some(Value::Array(a)) if a.iter().all(Value::is_object) => a.clone(),
                Some(_) => return Err(relay::refuse("`acks` is a list of {room, session, through}")),
            };
            let wait = call.args.get("wait").and_then(Value::as_f64).unwrap_or(0.0);
            Ok(r.feed(&node_of(&call)?, live, &acks, wait).await)
        }
        "issue" => {
            let node = node_of(&call)?;
            let given: Vec<&str> = RESTORE_KEYS.iter().copied().filter(|k| call.args.get(*k).is_some_and(|v| !v.is_null() && v != "")).collect();
            if given.is_empty() {
                return r.issue(&node, None).await;
            }
            if given.len() < RESTORE_KEYS.len() {
                return Err(relay::refuse("a restore names `slot`, `token` and `owner`"));
            }
            let restore: serde_json::Map<String, Value> = RESTORE_KEYS.iter().map(|k| (k.to_string(), json!(channel::text(&call.args, k)))).collect();
            r.issue(&node, Some(Value::Object(restore))).await
        }
        "tether" => {
            node_of(&call)?;
            Ok(json!({"role": "relay", "release": child.paths.release_report(), "child": child.snapshot().await, "log": child.paths.daemon_log()}))
        }
        other => Err(relay::refuse(format!("unknown verb {other}"))),
    }
}

fn relay_service(svc: Service, r: Arc<Relay>, child: Arc<Adopted>) -> Service {
    verbs(svc, "relay", manifest::RELAY_DESCRIPTION, manifest::RELAY_VERBS, move |call| relay_verb(r.clone(), child.clone(), call))
}

async fn run_relay(svc: Service) -> anyhow::Result<()> {
    let ctx = svc.context();
    let paths = Paths::new(Role::Relay, &awm_plugin_sdk::config::awm_dir());
    let rooms = relay::rooms::Rooms::new(None, None, None);
    let mut launch = Launch::from_env(&paths, None);
    if let Some(bearer) = rooms.bearer().filter(|_| launch.secrets.is_empty()) {
        launch.secrets.push((relay::rooms::BEARER_ENV.into(), bearer));
    }
    // tether-relay names a room file's url from it; without it a url is only the path.
    if !launch.env.iter().any(|(k, _)| k == PUBLIC_URL_ENV) {
        launch.env.push((PUBLIC_URL_ENV.into(), rooms.link_base.clone()));
        launch.env.sort();
    }
    let child = Adopted::new(paths.clone(), adopted::relay_probe(relay::rooms::default_base(), rooms.bearer()), launch);
    let store = relay::store::Store::open(&awm_plugin_sdk::config::service_dir("relay").join("channels.db"))?;
    let r = Relay::new(store, rooms, Relay::lease_from_env());
    let (ready, down) = (r.clone(), r.clone());
    supervise(&ctx, paths, child.clone());
    let svc = relay_service(svc, r, child)
        .on_ready(async move {
            ready.resume();
            tokio::spawn(ready.clone().prune_forever());
        })
        .on_shutdown(async move { down.stop() });
    svc.run().await
}

// -- the issuer --------------------------------------------------------------

/// One slot request from the operator daemon, answered through `relay issue` on the channel
/// service's account. The bearer that gates the tether relay never leaves the public host.
async fn issue() -> i32 {
    use std::io::Read;
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let answer = async {
        let request: Value = serde_json::from_str(if raw.trim().is_empty() { "{}" } else { &raw }).map_err(|_| "the request is a JSON object".to_string())?;
        if !request.is_object() {
            return Err("the request is a JSON object".to_string());
        }
        let opts = CallOpts { timeout: Duration::from_secs(90), ..CallOpts::default() };
        let result = Hub::from_env().call_with("relay", "issue", request, &opts).await.map_err(|e| format!("relay issue: {}", relay_error(e).trim()))?;
        if !result.is_object() {
            return Err(format!("relay issue answered {result}"));
        }
        Ok(result)
    };
    match answer.await {
        Ok(v) => {
            println!("{v}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("issue") => std::process::exit(issue().await),
        Some("sites-import") => std::process::exit(site::import::main(&args[2..])),
        _ => {}
    }
    awm_plugin_sdk::telemetry::init();
    let awm_dir = awm_plugin_sdk::config::awm_dir();
    awm_statecheck::cli::state_subcommand("channel", include_str!("../state.toml"), &awm_plugin_sdk::config::service_dir("channel"), &awm_dir)?;
    let svc = Service::from_env()?;
    let service = svc.context().env().service.clone();
    match service.as_str() {
        "relay" => run_relay(svc).await,
        "sites" => site::run(svc).await,
        _ => run_channel(svc).await,
    }
}

#[cfg(test)]
mod tests;
