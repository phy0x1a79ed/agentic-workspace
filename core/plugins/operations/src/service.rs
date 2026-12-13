//! The operations service: its verbs and their caller gates, and on alcor the store, the
//! approver's vault API, the singleton door, the board feed's emit and the roster feed from
//! telemetry.

use std::sync::Arc;
use std::time::Duration;

use awm_plugin_sdk::{CallOpts, Hub, Service, SubscriptionOpts, SupervisedSubscription, VerbError};
use serde_json::{json, Value};

use crate::api::{self, TOOL};
use crate::approver::{Approver, Config, Tools};
use crate::arbutus::{self, Approvals, ArbutusIo};
use crate::front::{Front, Outside, Stamp};
use crate::home::{Home, LocalClient};
use crate::keys::Keys;
use crate::relay::{async_trait_free::BoxFut, Relay, StoreClient};
use crate::settings::Settings;
use crate::store::{LiveSession, Roster, Store};

/// Python's truthiness for a JSON flag.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Verbs no plugin may call: the approver's devices and the orders. Any plugin may call any
/// tool, so these name the callers they admit: operator calls only.
pub const NO_PLUGIN: [&str; 3] = ["devices", "device_revoke", "enrol_approve"];
/// The order verbs: each node's reflection, or an operator.
pub const ORDER_VERBS: [&str; 2] = ["order_pull", "order_done"];
/// The verbs no session may call, besides the operator verbs in `NO_PLUGIN`.
pub const NO_SESSION: [&str; 1] = ["ops_post"];
// -- the gateway sides of the front, Arbutus and the approver ------------------------------

pub struct HubOutside {
    pub hub: Hub,
}

fn failed(out: &Value) -> bool {
    out.get("ok") == Some(&json!(false))
}

/// Push one line into `session` on `node` through channel's `deliver`.
pub async fn deliver(hub: &Hub, node: Option<&str>, session: &str, line: &str) -> Result<(), String> {
    let mut args = json!({"to": session, "text": line, "from": {"name": "operations", "node": crate::settings::node_name()}});
    if let Some(n) = node {
        args["node"] = json!(n);
    }
    let opts = CallOpts { timeout: Duration::from_secs(120), ..CallOpts::default() };
    let out = hub.call_with("channel", "deliver", args, &opts).await.map_err(|e| e.to_string())?;
    if out["delivered"] != json!(true) {
        return Err(format!("not delivered: {}", out.get("answer").unwrap_or(&out)));
    }
    Ok(())
}

impl Outside for HubOutside {
    fn dm<'a>(&'a self, text: &'a str) -> BoxFut<'a, Option<Value>> {
        Box::pin(async move {
            let (account, channel) = awm_plugin_sdk::config::operator_dm();
            let opts = CallOpts { timeout: Duration::from_secs(30), ..CallOpts::default() };
            match self.hub.call_with("social", "send", json!({"account": account, "channel": channel, "text": text}), &opts).await {
                Ok(out) if !failed(&out) => {
                    let sent = out.get("channel_id").and_then(Value::as_str).unwrap_or(&channel).to_string();
                    Some(json!({"account": account, "channel_id": sent, "message_id": out.get("message_id"), "ts": out.get("ts")}))
                }
                Ok(out) => {
                    tracing::warn!("operations: social refused Tony's DM: {out}");
                    None
                }
                Err(e) => {
                    tracing::warn!("operations: could not reach Tony: {e}");
                    None
                }
            }
        })
    }

    fn tell<'a>(&'a self, node: &'a str, session: &'a str, line: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async move {
            deliver(&self.hub, Some(node), session, line).await.map_err(|e| tracing::info!("operations: {session} on {node} did not take Tony's reply: {e}")).is_ok()
        })
    }
}

pub struct HubArbutus {
    pub hub: Hub,
    pub approver: Arc<Approver>,
}

impl ArbutusIo for HubArbutus {
    fn post<'a>(&'a self, account: &'a str, channel: &'a str, text: &'a str, thread: Option<&'a str>, quiet: bool) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move {
            let mut args = json!({"account": account, "channel": channel, "text": text});
            if quiet {
                args["quiet"] = json!(true);
            }
            if let Some(t) = thread.filter(|t| !t.is_empty()) {
                args["thread"] = json!(t);
            }
            let opts = CallOpts { node: awm_plugin_sdk::config::peer_env("AWM_SOCIAL_PEER"), timeout: Duration::from_secs(30) };
            let out = self.hub.call_with("social", "send", args, &opts).await.map_err(|e| e.to_string())?;
            if failed(&out) {
                return Err(format!("social send refused: {}", out.get("error").cloned().unwrap_or(out.clone())));
            }
            Ok(if out.is_object() { out } else { json!({}) })
        })
    }

    fn request<'a>(&'a self, request_id: &'a str) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move { self.approver.approval_get(request_id).map_err(|e| e.message) })
    }

    fn decide<'a>(&'a self, request_id: &'a str, admin: &'a str, approve: bool) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move { self.approver.decide_by_admin(request_id, admin, approve).await.map_err(|e| e.message) })
    }
}

pub struct HubTools {
    pub hub: Hub,
}

impl Tools for HubTools {
    fn twofa<'a>(&'a self, verb: &'a str, args: Value) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move {
            let opts = CallOpts { timeout: Duration::from_secs(20), ..CallOpts::default() };
            self.hub.call_with("2fa", verb, args, &opts).await.map_err(|e| e.to_string())
        })
    }

    fn tell<'a>(&'a self, node: Option<&'a str>, session: &'a str, line: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(deliver(&self.hub, node, session, line))
    }
}

// -- the verbs ------------------------------------------------------------------------------

/// Everything a verb handler reaches.
pub struct Ops {
    pub front: Arc<Front>,
    pub home: Option<Arc<Home>>,
}

fn stamp(call: &awm_plugin_sdk::Call) -> Stamp {
    let plugin = call.caller_plugin().filter(|_| !call.remote()).map(str::to_string);
    Stamp { session_id: call.caller_session().map(str::to_string), name: call.caller.name.clone(), node: Some(call.caller_node().to_string()), plugin }
}

fn refusal(msg: impl Into<String>) -> Value {
    json!({"ok": false, "error": msg.into()})
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

impl Ops {
    /// One call, after its caller gate.
    pub async fn handle(&self, verb: &str, args: Value, st: Stamp, remote: bool, plugin: Option<&str>) -> Value {
        if NO_PLUGIN.contains(&verb) {
            if let Some(p) = plugin {
                return refusal(format!("{verb} is not open to plugin {p:?}"));
            }
        }
        if ORDER_VERBS.contains(&verb) && plugin.is_some_and(|p| p != "reflection") {
            return refusal(format!("{verb} is not open to plugin {:?}", plugin.unwrap_or_default()));
        }
        if (NO_SESSION.contains(&verb) || NO_PLUGIN.contains(&verb)) && (st.is_session() || remote) {
            return refusal(format!("{verb} takes this node's own services only"));
        }
        let home = || self.home.clone().ok_or_else(|| refusal("this verb lives on the home node (alcor)"));
        match verb {
            "ops_post" => {
                let fields: Vec<Option<&str>> = ["kind", "node", "title", "body"].iter().map(|k| args.get(*k).and_then(Value::as_str).filter(|s| !s.trim().is_empty())).collect();
                if fields.iter().any(Option::is_none) {
                    return refusal("kind, node, title and body are required");
                }
                match self.front.relay.write("ops_post", args).await {
                    Ok(out) => {
                        let mut o = json!({"ok": true});
                        if let (Some(m), Value::Object(x)) = (o.as_object_mut(), out) {
                            m.extend(x);
                        }
                        o
                    }
                    Err(e) => refusal(e.to_string()),
                }
            }
            "devices" | "device_revoke" | "enrol_approve" => {
                let h = match home() { Ok(h) => h, Err(e) => return e };
                let arg = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default();
                let out = match verb {
                    "devices" => h.approver.devices(),
                    "device_revoke" => h.approver.device_revoke(arg("device_id")),
                    _ => h.approver.enrol_approve(arg("code")).await,
                };
                out.unwrap_or_else(|e| e.as_json())
            }
            _ => self.front.call(verb, &args, &st).await,
        }
    }
}

/// Add every verb and the board emitter to `service`.
pub fn register(mut service: Service, ops: Arc<Ops>) -> Service {
    for v in api::verbs() {
        let ops = ops.clone();
        let name = v.name;
        service = service.verb(TOOL, name, &v.description, v.params, move |call: awm_plugin_sdk::Call| {
            let ops = ops.clone();
            async move {
                let st = stamp(&call);
                Ok::<Value, VerbError>(ops.handle(name, call.declared_args(), st, call.remote(), call.caller_plugin()).await)
            }
        });
        if v.hidden {
            service = service.hidden();
        }
        if ["approval_wait", "order_pull"].contains(&name) {
            service = service.timeout(Duration::from_secs(75));
        }
    }
    service.api("description", json!(api::DESCRIPTION))
}

// -- the home node's loops -------------------------------------------------------------------

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|x| !x.is_empty()).map(str::to_string)
}

/// The roster's live sessions per node, from `telemetry nodes` (CONTRACT.md d5c3a3f2).
pub fn roster_of(nodes: &Value) -> Roster {
    nodes["nodes"].as_array().cloned().unwrap_or_default().iter().filter_map(|n| {
        let node = n["node"].as_str()?.to_string();
        let live = n["sessions"].as_array().cloned().unwrap_or_default().iter().filter_map(|s| Some(LiveSession {
            session_id: crate::front::norm(s["session_id"].as_str().filter(|x| !x.is_empty())?),
            name: text(&s["name"]), link: text(&s["link"]), project: text(&s["project"]), scope: text(&s["scope"]),
            state: text(&s["state"]), needs: text(&s["needs"]), private: s["private"] == json!(true),
        })).collect();
        Some((node, live))
    }).collect()
}

/// Fold the roster into the cards. Every session reaches operations this way, private ones
/// included: telemetry streams no event for those. An ended session's pending asks are cancelled.
async fn fold_roster(hub: &Hub, ap: Arc<Approver>) {
    match hub.call("telemetry", "nodes", json!({}), None).await {
        Ok(nodes) => {
            let roster = roster_of(&nodes);
            let store = ap.store.clone();
            match blocking(move || store.reconcile(&roster)).await {
                Ok(out) => {
                    let ended: Vec<String> = serde_json::from_value(out["ended"].clone()).unwrap_or_default();
                    ap.end_asks_of(&ended).await;
                }
                Err(e) => tracing::warn!("operations: roster fold: {e}"),
            }
        }
        Err(e) => tracing::warn!("operations: telemetry nodes: {e}"),
    }
}

/// Fold the roster at every (re)connect and whenever its sessions change.
pub fn follow_roster(hub: Hub, ap: Arc<Approver>) -> SupervisedSubscription {
    let opts = SubscriptionOpts { idle_timeout: Duration::from_secs(3600), ..SubscriptionOpts::default() };
    let (a1, h1) = (ap.clone(), hub.clone());
    SupervisedSubscription::spawn(
        "operations/telemetry.roster",
        opts,
        move || {
            let (hub, ap) = (hub.clone(), a1.clone());
            async move {
                let sub = hub.subscribe("telemetry", "roster", None).await?;
                fold_roster(&hub, ap).await;
                Ok(sub)
            }
        },
        move |event: Value| {
            let (ap, hub) = (ap.clone(), h1.clone());
            async move {
                if event["changed"].as_array().is_some_and(|c| c.contains(&json!("sessions"))) {
                    fold_roster(&hub, ap).await;
                }
                Ok(())
            }
        },
    )
}

/// Expire each pending request at its own expiry, waking early when a new one opens.
pub async fn sweep_loop(ap: Arc<Approver>) {
    loop {
        ap.sweep().await;
        let next = ap.next_expiry().unwrap_or(crate::now() + 3600.0);
        let wait = Duration::from_secs_f64((next - crate::now()).clamp(1.0, 3600.0));
        let woke = ap.sweep_signal();
        let _ = tokio::time::timeout(wait, woke.notified()).await;
    }
}

/// Wire the whole service from the environment and run it.
pub async fn serve() -> anyhow::Result<()> {
    let service = Service::from_env()?;
    let hub = service.context().hub().clone();
    let s = Settings::from_env()?;
    let node = crate::settings::node_name();
    let init = std::env::var("AWM_OPERATIONS_INIT").is_ok_and(|v| v == "1");

    let mut home = None;
    let mut approver_handle = None;
    let client: Arc<dyn StoreClient> = if node == s.home {
        let store = Arc::new(Store::open(&s.queue_db, init)?);
        let keys_dir = s.approver_dir.join("keys");
        let keys = if init && !keys_dir.exists() { Keys::generate(&keys_dir)? } else { Keys::load(&keys_dir)? };
        let cfg = Config { origin: s.origin.clone(), allowed_orders: s.allowed_orders.clone(), rate_max: s.rate_max, portals: s.portals.clone() };
        let tools: Arc<dyn Tools> = Arc::new(HubTools { hub: hub.clone() });
        let ap = Arc::new(Approver::open(&s.approver_dir.join("approver.db"), keys, cfg, store.clone(), tools, init, Arc::new(crate::now))?);
        let a2 = ap.clone();
        store.set_approvals(Arc::new(move |t: &str| a2.approvals_of(t)));
        let h = Arc::new(Home { store, approver: ap.clone() });
        home = Some(h.clone());
        approver_handle = Some(ap);
        Arc::new(LocalClient { home: h })
    } else {
        let argv = crate::door::door_argv().ok_or_else(|| anyhow::anyhow!("set AWM_OPERATIONS_DOOR to alcor's singleton door, user@host:port"))?;
        Arc::new(crate::door::DoorClient { argv, timeout: crate::door::TIMEOUT })
    };
    let relay = Arc::new(Relay::open(&node, &s.relay_db, client)?);
    let arb = home.as_ref().filter(|_| arbutus::approval_channel().is_some())
        .map(|h| Arc::new(Approvals::new(Arc::new(HubArbutus { hub: hub.clone(), approver: h.approver.clone() }))));
    let outside: Arc<dyn Outside> = Arc::new(HubOutside { hub: hub.clone() });
    let front = Arc::new(Front {
        relay: relay.clone(), node: node.clone(), outside, arbutus: arb.clone(),
        approver_origin: s.origin.clone(), remind_s: s.remind_s, clock: Arc::new(crate::now),
    });
    let ops = Arc::new(Ops { front: front.clone(), home: home.clone() });
    let service = register(service, ops);

    let (h2, r2, f2) = (hub.clone(), relay.clone(), front.clone());
    let started = async move {
        let r = r2.clone();
        tokio::spawn(async move {
            loop {
                r.flush().await;
                f2.remind_due().await;
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
        let (hub, f3) = (h2.clone(), front.clone());
        SupervisedSubscription::spawn(
            "operations/social.message",
            SubscriptionOpts::default(),
            move || {
                let hub = hub.clone();
                async move { hub.subscribe("social", "message", awm_plugin_sdk::config::peer_env("AWM_SOCIAL_PEER").as_deref()).await }
            },
            move |event: Value| {
                let f = f3.clone();
                async move {
                    f.heard(&event).await;
                    Ok(())
                }
            },
        );
        if let (Some(h), Some(ap)) = (home, approver_handle) {
            follow_roster(h2.clone(), ap.clone());
            let vault = Arc::new(crate::vault_push::HubVault { hub: h2.clone() });
            tokio::spawn(crate::vault_push::Pusher::attach(h.store.clone(), vault).run());
            tokio::spawn(sweep_loop(ap.clone()));
            let vault = Arc::new(crate::server::Vault {
                approver: ap, board_origins: s.board_origins.clone(),
                forwarded_header: Some(s.forwarded_header.clone()).filter(|f| !f.is_empty()), peers: s.peers.clone(), hub: Some(h2.clone()),
            });
            if let Err(e) = crate::server::serve(vault, &s.bind).await {
                tracing::error!("operations: the vault API did not start on {}: {e}", s.bind);
            }
            if let Err(e) = crate::door::serve(h, &crate::door::socket_path()).await {
                tracing::error!("operations: the door socket did not start: {e}");
            }
        }
    };
    service.on_ready(started).run().await
}
