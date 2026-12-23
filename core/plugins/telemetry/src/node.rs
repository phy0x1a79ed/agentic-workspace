//! The node part, on every node that opts in: it follows the node's own emit topics and
//! forwards each fact to the roster through `telemetry report`. It reads the node's whole
//! state only at connect, and again when the roster or a dropped stream says it missed some.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use awm_plugin_sdk::supervise::SubscriptionOpts;
use awm_plugin_sdk::{config, procfs, Hub, SupervisedSubscription};
use chrono::Utc;
use futures_util::future::BoxFuture;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::roster::{parse_ts, BackupRow, Boot, Item, LinkRow, PluginRow, ProviderRow, ServiceRow, Session, ToolRow, Ts};

/// The node part reports at least this often, so the roster can tell a silent node.
pub const BEAT: Duration = Duration::from_secs(60);
/// Every this many beats the node part sends its whole state, so a session whose stop event was
/// lost leaves the roster within that period. No event reports a lost event.
pub const RESYNC_BEATS: u32 = 5;

/// The plugins whose own calls the node part does not forward, so a report never reports itself.
const OWN_PLUGINS: [&str; 2] = ["telemetry", "telemetry-node"];

/// The topics the node part follows on its own gateway: `(service, topic)`.
pub const TOPICS: [(&str, &str); 4] = [("reflection", "sessions"), ("gateway", "awm/services"), ("gateway", "awm/usage"), ("gateway", "awm/plugins")];

pub enum Msg {
    Item(Box<Item>),
    Usage { tool: String, ts: Ts, ok: bool },
    /// The plugin set changed: read the node's services and tools again.
    Refresh,
    /// The roster may lack something: send the node's whole state.
    Resync,
}

/// What the node part reads from its own node.
pub trait Probe: Send + Sync + 'static {
    /// The whole state, as a hello.
    fn hello(&self) -> BoxFuture<'_, anyhow::Result<Item>>;
    /// The services and tools alone.
    fn tools(&self) -> BoxFuture<'_, anyhow::Result<Item>>;
    /// The node's catalogue and its plugins' calls, sent beside each hello and tools read.
    fn mesh(&self) -> BoxFuture<'_, anyhow::Result<Option<Item>>> {
        Box::pin(async { Ok(None) })
    }
}

/// The force view's window: a declared call with no traffic in it is a candidate to drop.
pub const CALLS_DAYS: u32 = 31;

/// Where a report goes: `telemetry report` with these args.
pub type Forward = Arc<dyn Fn(Value) -> BoxFuture<'static, anyhow::Result<Value>> + Send + Sync>;

/// Whether a subscription that just connected may have missed events: its first connect, and
/// any connect after a stream that ended other than by the SDK's idle resubscribe.
pub fn missed_events(sub: Option<&SupervisedSubscription>) -> bool {
    sub.is_none_or(|s| s.health()["last_end"] != "idle")
}

/// One emit payload as the message the sender takes, or None for a payload it ignores.
pub fn message(service: &str, topic: &str, payload: &Value, here: &str) -> Option<Msg> {
    let s = |k: &str| payload.get(k).and_then(Value::as_str).map(str::to_string);
    match (service, topic) {
        ("reflection", "sessions") => {
            if s("node").is_some_and(|n| config::label(&n) != here) {
                return None;
            }
            let event = s("event")?;
            let mut session = session_of(payload)?;
            if event == "remote_control" {
                session.remote_control = payload.get("remote_control").and_then(Value::as_bool).unwrap_or(session.link.is_some());
            }
            Some(Msg::Item(Box::new(Item::Session { event, session, ts: parse_ts(payload.get("ts")) })))
        }
        ("gateway", "awm/services") => Some(Msg::Item(Box::new(Item::Service {
            service: s("service")?,
            plugin: s("plugin"),
            up: s("event")? == "up",
            ts: parse_ts(payload.get("ts")),
        }))),
        ("gateway", "awm/usage") => {
            let tool = s("tool")?;
            let own = |k: &str| s(k).is_some_and(|p| OWN_PLUGINS.contains(&p.as_str()));
            if tool == crate::verbs::TOOL || own("plugin") || own("name") {
                return None;
            }
            let ok = payload.get("ok").and_then(Value::as_bool).unwrap_or(true);
            Some(Msg::Usage { tool, ts: parse_ts(payload.get("ts")).unwrap_or_else(Utc::now), ok })
        }
        ("gateway", "awm/plugins") => Some(Msg::Refresh),
        _ => None,
    }
}

/// A session from a `reflection/sessions` payload or a `list_other` row.
pub fn session_of(v: &Value) -> Option<Session> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string);
    let link = s("rc_url").or_else(|| s("link"));
    let open = v.get("open").filter(|o| ["kind", "value"].iter().all(|k| o.get(*k).is_some_and(Value::is_string))).cloned();
    let state = s("state").filter(|x| ["working", "blocked", "done"].contains(&x.as_str()));
    Some(Session {
        session_id: s("session_id")?,
        name: s("name"),
        project: s("project"),
        scope: s("scope"),
        kind: s("kind").or_else(|| s("mode")),
        remote_control: v.get("remote_control").and_then(Value::as_bool).unwrap_or(link.is_some()),
        link,
        open,
        started: parse_ts(v.get("started_at")).or_else(|| parse_ts(v.get("started"))),
        needs: s("needs").filter(|_| state.as_deref() == Some("blocked")),
        state,
        retired: v.get("retired").and_then(Value::as_bool).unwrap_or(false),
        pool: s("pool"),
        private: v.get("private").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// Send every message to the roster, batching what queued while a report was in flight.
pub async fn send_loop(mut rx: mpsc::UnboundedReceiver<Msg>, me: mpsc::UnboundedSender<Msg>, node: String, swarm: String, probe: Arc<dyn Probe>, forward: Forward) {
    let mut dirty = true;
    let mut usage: BTreeMap<String, (Option<Ts>, Option<Ts>)> = BTreeMap::new();
    while let Some(first) = rx.recv().await {
        let mut msgs = vec![first];
        while let Ok(m) = rx.try_recv() {
            msgs.push(m);
        }
        let (mut items, mut refresh) = (vec![], false);
        for m in msgs {
            match m {
                Msg::Item(i) => items.push(*i),
                Msg::Usage { tool, ts, ok } => {
                    let e = usage.entry(tool).or_default();
                    e.0 = e.0.max(Some(ts));
                    if ok {
                        e.1 = e.1.max(Some(ts));
                    }
                }
                Msg::Refresh => refresh = true,
                Msg::Resync => dirty = true,
            }
        }
        let mut hello = false;
        if dirty {
            match probe.hello().await {
                Ok(h) => {
                    items.insert(0, h);
                    hello = true;
                }
                Err(e) => tracing::warn!("could not read this node's state for a hello: {e:#}"),
            }
        } else if refresh {
            match probe.tools().await {
                Ok(t) => items.push(t),
                Err(e) => tracing::warn!("could not read this node's tools: {e:#}"),
            }
        }
        if hello || refresh {
            match probe.mesh().await {
                Ok(m) => items.extend(m),
                Err(e) => tracing::warn!("could not read this node's catalogue: {e:#}"),
            }
        }
        items.extend(usage.iter().map(|(tool, (used, ok))| Item::Usage { tool: tool.clone(), last_used: *used, last_ok: *ok }));
        if items.is_empty() {
            continue;
        }
        match forward(json!({"swarm": swarm, "node": node, "items": items})).await {
            Ok(answer) => {
                usage.clear();
                if hello {
                    dirty = false;
                }
                if answer.get("resync").and_then(Value::as_bool) == Some(true) && !hello {
                    let _ = me.send(Msg::Resync);
                }
            }
            Err(e) => {
                // The next event resends the whole state; the usage waits for it.
                tracing::warn!("telemetry report failed, so the next event resends this node's state: {e:#}");
                dirty = true;
            }
        }
    }
}

/// The node part's handle: the queue the subscriptions feed.
pub struct NodePart {
    pub tx: mpsc::UnboundedSender<Msg>,
    pub subscriptions: Vec<SupervisedSubscription>,
}

/// Start the sender and a subscription per topic. Each handler only queues.
pub fn start(hub: Hub, node: String, swarm: String, probe: Arc<dyn Probe>, forward: Forward) -> NodePart {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(send_loop(rx, tx.clone(), node.clone(), swarm, probe, forward));
    let subscriptions = TOPICS
        .iter()
        .map(|&(service, topic)| {
            let cell: Arc<OnceLock<SupervisedSubscription>> = Arc::default();
            let (hub, seen, tx_c, tx_h, here) = (hub.clone(), cell.clone(), tx.clone(), tx.clone(), node.clone());
            let sub = SupervisedSubscription::spawn(
                &format!("{service}/{topic}"),
                SubscriptionOpts::default(),
                move || {
                    let (hub, seen, tx) = (hub.clone(), seen.clone(), tx_c.clone());
                    async move {
                        let stream = hub.subscribe(service, topic, None).await?;
                        if missed_events(seen.get()) {
                            let _ = tx.send(Msg::Resync);
                        }
                        Ok(stream)
                    }
                },
                move |payload: Value| {
                    let (tx, here) = (tx_h.clone(), here.clone());
                    async move {
                        if let Some(m) = message(service, topic, &payload, &here) {
                            let _ = tx.send(m);
                        }
                        Ok(())
                    }
                },
            );
            let _ = cell.set(sub.clone());
            sub
        })
        .collect();
    NodePart { tx, subscriptions }
}

/// The report goes to the `telemetry` singleton with no peer: the gateway routes it to the
/// roster's host through that host's door, as the edge list names it (fleet.md R140).
pub fn forward_through(hub: Hub) -> Forward {
    Arc::new(move |args: Value| {
        let hub = hub.clone();
        Box::pin(async move {
            let opts = awm_plugin_sdk::CallOpts { timeout: Duration::from_secs(60), ..Default::default() };
            hub.call_with(crate::verbs::TOOL, "report", args, &opts).await.map_err(anyhow::Error::from)
        })
    })
}

/// The probe of a running node: reflection's `list_other`, the gateway's `/hub/table` and
/// `/hub/plugins`, and the catalogue.
pub struct GatewayProbe {
    pub hub: Hub,
    pub node: String,
    /// The gateway's HTTP base and the service token file, from the spawn environment.
    base: String,
    token_file: Option<std::path::PathBuf>,
    http: reqwest::Client,
}

impl GatewayProbe {
    pub fn new(hub: Hub, node: String, env: &awm_plugin_sdk::Env) -> Self {
        let http = reqwest::Client::builder().no_proxy().build().expect("reqwest client builds");
        Self { hub, node, base: env.hub_url.clone(), token_file: env.token_file.clone(), http }
    }

    async fn send(&self, mut req: reqwest::RequestBuilder) -> anyhow::Result<Value> {
        if let Some(t) = self.token_file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            req = req.header("X-Awm-Service-Token", t.trim());
        }
        Ok(req.timeout(Duration::from_secs(10)).send().await?.error_for_status()?.json().await?)
    }

    async fn get(&self, path: &str) -> anyhow::Result<Value> {
        self.send(self.http.get(format!("{}{path}", self.base))).await
    }

    /// A verb of the gateway's own tool, its text answer read as JSON.
    async fn gateway(&self, verb: &str) -> anyhow::Result<Value> {
        let reply = self.send(self.http.post(format!("{}/invoke", self.base)).json(&json!({"name": "gateway", "args": {"verb": verb}}))).await?;
        Ok(serde_json::from_str(reply["result"].as_str().unwrap_or("null"))?)
    }

    async fn read_tools(&self) -> anyhow::Result<(Vec<ServiceRow>, Vec<ToolRow>, Vec<PluginRow>)> {
        let table = self.get("/hub/table").await?;
        let plugins = self.get("/hub/plugins").await?;
        let cat = self.hub.catalogue();
        let here = cat.local().map(|n| n.entries.iter().map(|e| e.tool.as_str()).collect::<Vec<_>>()).unwrap_or_default();
        let mut doors: Vec<(String, String)> = Vec::new();
        for n in cat.nodes.values().filter(|n| n.node != cat.node && n.connected) {
            for e in n.entries.iter().filter(|e| !here.contains(&e.tool.as_str())) {
                if !doors.iter().any(|(t, _)| *t == e.tool) {
                    doors.push((e.tool.clone(), n.node.clone()));
                }
            }
        }
        Ok(services_and_tools(&table, &plugins, &doors))
    }
}

/// This node's own catalogue as another node may see it (`roster::public_only`).
pub fn reported_catalogue(cat: &Value) -> Option<Value> {
    Some(crate::roster::public_only(cat.get("nodes")?.get(cat.get("node")?.as_str()?)?.clone()))
}

/// The node's services, up when enabled and in the live table, and the tools it can use: its
/// own and each peer's tool this node does not serve, with its host.
pub fn services_and_tools(table: &Value, plugins: &Value, doors: &[(String, String)]) -> (Vec<ServiceRow>, Vec<ToolRow>, Vec<PluginRow>) {
    let rows = table.as_array().cloned().unwrap_or_default();
    let live_plugins: Vec<&str> = rows.iter().filter_map(|t| t.get("plugin").and_then(Value::as_str)).collect();
    let services = plugins
        .get("plugins")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|p| p.get("services").and_then(Value::as_array).cloned().unwrap_or_default())
        .filter_map(|s| {
            let name = s.get("name").and_then(Value::as_str)?.to_string();
            let plugin = s.get("plugin").and_then(Value::as_str).map(str::to_string);
            let tools: Vec<String> = s.get("tools").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            let enabled = s.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let in_table = tools.is_empty() || plugin.as_deref().is_some_and(|p| live_plugins.contains(&p));
            Some(ServiceRow { service: name, plugin, tools, up: enabled && in_table, enabled: Some(enabled) })
        })
        .collect();
    let mut tools: Vec<ToolRow> = rows.iter().filter_map(|t| t.get("name").and_then(Value::as_str)).map(|n| ToolRow { tool: n.into(), host: None }).collect();
    tools.extend(doors.iter().map(|(tool, host)| ToolRow { tool: tool.clone(), host: Some(host.clone()) }));
    let loaded = plugins.get("plugins").and_then(Value::as_array).into_iter().flatten().filter_map(|p| {
        let name = p.get("name")?.as_str()?;
        let home = &plugins["homes"][name];
        let private = home["project"].as_str().is_some_and(|project| awm_plugin_sdk::privacy::hidden(project, home["scope"].as_str()));
        Some(PluginRow { name: name.into(), private, version: p.get("version").and_then(Value::as_str).map(str::to_string), core: p.get("core").and_then(Value::as_bool).unwrap_or(false) })
    });
    (services, tools, loaded.collect())
}

/// The reports of every harness as one: the sessions each revived, found live and failed. One
/// report stands as it is.
pub fn merge_revive(mut reports: Vec<Value>) -> Option<Value> {
    if reports.len() <= 1 {
        return reports.pop();
    }
    let join = |key: &str| Value::Array(reports.iter().flat_map(|r| r[key].as_array().cloned().unwrap_or_default()).collect());
    let ok = reports.iter().all(|r| r["ok"] != false);
    Some(json!({"ok": ok, "revived": join("revived"), "live": join("live"), "failed": join("failed")}))
}

/// This boot's id and time.
pub fn this_boot() -> anyhow::Result<(String, Ts)> {
    let id = procfs::boot_id().ok_or_else(|| anyhow::anyhow!("no boot id"))?;
    let at = chrono::DateTime::from_timestamp(procfs::boot_time() as i64, 0).filter(|t| t.timestamp() > 0);
    Ok((id, at.ok_or_else(|| anyhow::anyhow!("/proc/stat has no btime"))?))
}

/// The connections of `here`, one per edge. `linked` holds the peers whose awm link is up, which
/// the gateway keeps open to every node that runs awm. `ssh` is the answer of `ssh status`, which
/// holds the logins to the machines that ask a person.
fn links(edges: &config::EdgeList, here: &str, linked: &[&str], ssh: &Value, now: i64) -> Vec<LinkRow> {
    let awm = edges.dialable_from(here);
    let word = |v: Value| v.as_str().unwrap_or_default().to_string();
    let own = edges.edges.get(here).into_iter().flatten().filter(|(to, _)| edges.nodes.get(*to).is_some_and(|n| !n.planned));
    own.map(|(to, edge)| {
        let login = ssh["connections"][to]["status"].as_str();
        let (state, detail) = match login {
            _ if linked.contains(&to.as_str()) => ("up", None),
            _ if awm.contains(to) => ("down", Some("the awm link is down".into())),
            Some("connected") => ("up", None),
            Some(_) => ("signed_out", ssh["arbiter"]["holds"][to]["reason"].as_str().map(|why| format!("held: {why}"))),
            None if edges.retiring(to) => ("off", Some("the machine is being retired".into())),
            None => ("off", Some("awm keeps no connection to it".into())),
        };
        LinkRow { to: to.clone(), key: word(json!(edge.key)), network: word(json!(edge.network)), state: state.into(), detail, checked_at: now }
    })
    .collect()
}

/// The jobs of `dvc jobs` as backups.
fn backups(jobs: &Value) -> Vec<BackupRow> {
    let ms = |v: &Value| v.as_f64().filter(|t| *t > 0.0).map(|t| (t * 1000.0) as i64);
    let row = |j: &Value| {
        let last = &j["last_run"];
        let ok = match last["status"].as_str() {
            Some("SUCCEEDED") => Some(true),
            None | Some("submitting" | "running") => None,
            Some(_) => Some(false),
        };
        let error = last["error"].as_str().filter(|e| !e.is_empty()).map(|e| e.chars().take(300).collect());
        Some(BackupRow {
            name: j["name"].as_str()?.into(),
            enabled: j["enabled"] == true,
            last_run: ms(&last["started_at"]),
            ok,
            error: error.or_else(|| (ok == Some(false)).then(|| format!("the run ended {}", last["status"].as_str().unwrap_or_default()))),
            // With no timer installed the job is due and never runs.
            next_run: ms(&j["next_due"]).filter(|_| j["registered"] == true),
        })
    };
    jobs["jobs"].as_array().into_iter().flatten().filter_map(row).collect()
}

impl GatewayProbe {
    /// `verb` of this node's own `tool`, or null when the node does not serve the tool: the gateway
    /// would route the call to another node's.
    async fn own(&self, tool: &str, verb: &str) -> Result<Value, awm_plugin_sdk::HubError> {
        if self.hub.catalogue().local().is_none_or(|n| n.entry(tool).is_none()) {
            return Ok(Value::Null);
        }
        self.hub.call_with(tool, verb, json!({}), &awm_plugin_sdk::CallOpts { timeout: Duration::from_secs(20), ..Default::default() }).await
    }

    /// None when the edge list or the ssh plugin cannot be read: the roster keeps the last check,
    /// with its time.
    async fn links(&self) -> Option<Item> {
        let edges = config::edges().inspect_err(|e| tracing::debug!("edges.yml: {e:#}")).ok()?;
        let ssh = self.own("ssh", "status").await.inspect_err(|e| tracing::debug!("ssh status: {e}")).ok()?;
        let cat = self.hub.catalogue();
        let linked: Vec<&str> = cat.nodes.values().filter(|n| n.connected).map(|n| n.node.as_str()).collect();
        Some(Item::Links { rows: links(&edges, &self.node, &linked, &ssh, Utc::now().timestamp_millis()) })
    }

    async fn backups(&self) -> Option<Item> {
        let jobs = self.own("dvc", "jobs").await.inspect_err(|e| tracing::debug!("dvc jobs: {e}")).ok()?;
        Some(Item::Backups { rows: backups(&jobs) })
    }

    /// The harness plugins of this node: a peer's would report that node's sessions.
    async fn local_harnesses(&self) -> Vec<String> {
        let rows = self.hub.providers("harness", 1).await.unwrap_or_default();
        rows.iter().filter(|r| r["node"].as_str().is_some_and(|n| config::label(n) == self.node)).filter_map(|r| r["name"].as_str().map(str::to_string)).collect()
    }

    /// Every harness's revive report, once all of them say it is this boot's.
    async fn revive(&self) -> Option<Value> {
        let mut reports = vec![];
        for tool in self.local_harnesses().await {
            match self.hub.call(&tool, "revive_report", json!({}), None).await {
                Ok(v) if v["unsupported"] == true => {}
                Ok(v) if v["this_boot"] == true => reports.push(v["report"].clone()),
                Ok(_) => return None,
                Err(e) => {
                    tracing::debug!("{tool} revive_report: {e}");
                    return None;
                }
            }
        }
        merge_revive(reports)
    }

    /// The `harnesses` of `reflection models`, or None when reflection did not answer: a node
    /// that cannot be asked keeps the figures it reported last.
    async fn harnesses(&self) -> Option<Vec<Value>> {
        let opts = awm_plugin_sdk::CallOpts { timeout: Duration::from_secs(60), ..Default::default() };
        match self.hub.call_with("reflection", "models", json!({}), &opts).await {
            Ok(v) => v.get("harnesses").and_then(Value::as_array).cloned(),
            Err(e) => {
                tracing::debug!("reflection models: {e}");
                None
            }
        }
    }

    /// Send the node's boot, its connections and its outsource providers to the roster every [`BEAT`],
    /// with the harness's revive report once it says the report is this boot's, and the backups, the
    /// harnesses and the whole state every [`RESYNC_BEATS`].
    pub async fn beat(self: Arc<Self>, tx: mpsc::UnboundedSender<Msg>) {
        let (id, at) = match this_boot() {
            Ok(b) => b,
            Err(e) => return tracing::error!("no beat, the roster will call this node down: {e:#}"),
        };
        let mut every = tokio::time::interval(BEAT);
        for beat in 1u32.. {
            every.tick().await;
            if beat % RESYNC_BEATS == 0 && tx.send(Msg::Resync).is_err() {
                return;
            }
            let revive = self.revive().await;
            if tx.send(Msg::Item(Box::new(Item::Boot(Boot { id: id.clone(), at, revive })))).is_err() {
                return;
            }
            let mut items: Vec<Item> = self.links().await.into_iter().collect();
            if beat % RESYNC_BEATS == 1 {
                items.extend(self.backups().await);
                items.extend(self.harnesses().await.map(|rows| Item::Harnesses { rows }));
            }
            // The gateway routes a node's call to another node's outsource when it has none. That
            // answer names the other node, and this node hosts no providers.
            if let Ok(v) = self.hub.call("outsource", "providers", json!({}), None).await {
                let mine = v["node"].as_str().map(config::label) == Some(self.node.clone());
                let rows: Vec<ProviderRow> = if mine { serde_json::from_value(v["providers"].clone()).unwrap_or_default() } else { vec![] };
                items.push(Item::Providers { rows });
            }
            if items.into_iter().any(|i| tx.send(Msg::Item(Box::new(i))).is_err()) {
                return;
            }
        }
    }
}

impl Probe for GatewayProbe {
    fn hello(&self) -> BoxFuture<'_, anyhow::Result<Item>> {
        Box::pin(async move {
            let (services, tools, plugins) = self.read_tools().await?;
            let listed = self.hub.call("reflection", "list_other", json!({}), None).await?;
            // A harness that did not answer lists none of its sessions: a hello would end them all.
            if let Some(errors) = listed.get("errors").filter(|e| e.as_array().is_some_and(|a| !a.is_empty())) {
                anyhow::bail!("list_other is partial: {errors}");
            }
            let sessions = listed
                .get("sessions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|r| r.get("node").and_then(Value::as_str).is_none_or(|n| config::label(n) == self.node))
                .filter_map(session_of)
                .collect();
            let role = config::edges().ok().and_then(|e| e.nodes.get(&self.node).map(|n| n.role.clone()));
            Ok(Item::Hello { role, portal: config::edge_url(), sessions, services, tools, plugins })
        })
    }

    fn tools(&self) -> BoxFuture<'_, anyhow::Result<Item>> {
        Box::pin(async move {
            let (services, tools, plugins) = self.read_tools().await?;
            Ok(Item::Tools { services, tools, plugins })
        })
    }

    fn mesh(&self) -> BoxFuture<'_, anyhow::Result<Option<Item>>> {
        Box::pin(async move {
            let cat = self.gateway("catalogue").await?;
            let Some(catalogue) = reported_catalogue(&cat) else { return Ok(None) };
            let usage = self.get(&format!("/usage?days={CALLS_DAYS}")).await?;
            let calls = serde_json::from_value(usage["calls"].clone()).unwrap_or_default();
            Ok(Some(Item::Mesh { catalogue, calls }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_map_to_messages() {
        let ev = json!({"event": "started", "session_id": "s1", "name": "x", "node": "mizar", "project": "awm",
                        "scope": "lobby", "kind": "worker", "rc_url": "https://claude.ai/code/s1", "ts": "2026-11-07T10:00:00Z"});
        let Some(Msg::Item(item)) = message("reflection", "sessions", &ev, "mizar") else { panic!() };
        let Item::Session { event, session, ts } = *item else { panic!() };
        assert_eq!((event.as_str(), Some(session.session_id.as_str()), session.link.as_deref()), ("started", Some("s1"), Some("https://claude.ai/code/s1")));
        assert!(session.remote_control && ts.is_some());
        assert!(message("reflection", "sessions", &ev, "lyra").is_none(), "another node's session is not ours to report");

        let up = json!({"service": "social", "plugin": "social", "event": "down", "pid": 9, "ts": 1});
        assert!(matches!(message("gateway", "awm/services", &up, "m"), Some(Msg::Item(i)) if matches!(*i, Item::Service { up: false, .. })));

        let own = json!({"plugin": "telemetry-node", "surface": "plugin", "tool": "telemetry", "verb": "report", "ok": true});
        assert!(message("gateway", "awm/usage", &own, "m").is_none(), "a report never reports itself");
        let push = json!({"plugin": "trilium", "surface": "plugin", "tool": "trilium", "verb": "ops_render", "name": "telemetry"});
        assert!(message("gateway", "awm/usage", &push, "m").is_none(), "nor does the roster's own push to the vault");
        let used = json!({"plugin": "journal", "surface": "mcp", "tool": "journal", "verb": "post", "ok": false, "ts": "2026-11-07T10:00:00Z"});
        assert!(matches!(message("gateway", "awm/usage", &used, "m"), Some(Msg::Usage { ok: false, .. })));
        assert!(matches!(message("gateway", "awm/plugins", &json!({"plugin": "kb", "event": "updated"}), "m"), Some(Msg::Refresh)));
    }

    #[test]
    fn the_reported_catalogue_is_the_nodes_own_public_verbs_with_no_socket() {
        let cat = json!({"node": "mizar", "nodes": {
            "mizar": {"node": "mizar", "connected": true, "entries": [{"tool": "relay", "verbs": [
                {"name": "issue", "level": "private"}, {"name": "list", "level": "public"}, {"name": "gc", "level": "local"}],
                "builds": [{"build": "stable", "up": true, "socket": "/run/relay.sock"}]}]},
            "alcor": {"node": "alcor", "connected": true, "entries": []}}});
        let own = reported_catalogue(&cat).unwrap();
        assert_eq!(own["node"], "mizar");
        assert_eq!(own["entries"][0]["verbs"], json!([{"name": "list", "level": "public"}]));
        assert_eq!(own["entries"][0]["builds"], json!([{"build": "stable", "up": true}]));
    }

    #[test]
    fn the_revive_reports_of_all_harnesses_are_one() {
        let cc = json!({"ok": true, "revived": ["a1"], "live": ["l1"], "failed": []});
        let cx = json!({"ok": false, "revived": ["c1"], "live": [], "failed": [{"session_id": "c2", "error": "no thread"}]});
        assert_eq!(merge_revive(vec![cc.clone()]), Some(cc.clone()));
        assert_eq!(merge_revive(vec![cc, cx]), Some(json!({"ok": false, "revived": ["a1", "c1"], "live": ["l1"], "failed": [{"session_id": "c2", "error": "no thread"}]})));
        assert_eq!(merge_revive(vec![]), None);
    }

    #[test]
    fn a_session_row_keeps_how_to_open_it_only_when_it_has_one() {
        let url = json!({"session_id": "cx1", "open": {"kind": "command", "value": "cxh cx1"}});
        assert_eq!(session_of(&url).unwrap().open, Some(json!({"kind": "command", "value": "cxh cx1"})));
        for bare in [json!({"session_id": "cc1"}), json!({"session_id": "cc1", "open": null}), json!({"session_id": "cc1", "open": {"kind": "url"}})] {
            let row = session_of(&bare).unwrap();
            assert!(row.open.is_none() && serde_json::to_value(&row).unwrap().get("open").is_none(), "{bare}");
        }
    }

    #[test]
    fn a_link_says_what_already_knows_of_it_and_a_backup_what_its_last_run_did() {
        let edges = config::EdgeList::parse(
            "nodes: {oak: {role: homebase}, fern: {role: laptop}, moss: {role: work}, old: {role: retiring}, hpc: {role: station, managed: false}, hpc2: {role: station, managed: false}, soon: {role: work, planned: true}}\n\
             edges: {oak: {fern: tailscale, moss: {network: lan, key: service}, old: lan, hpc: internet, hpc2: internet, soon: lan}, fern: {oak: lan}}\n",
        )
        .unwrap();
        let ssh = json!({"connections": {"hpc": {"status": "connected"}, "hpc2": {"status": "disconnected"}}, "arbiter": {"holds": {"hpc2": {"reason": "no answer"}}}});
        let rows = links(&edges, "oak", &["oak", "fern"], &ssh, 5);
        let seen: Vec<_> = rows.iter().map(|l| (l.to.as_str(), l.key.as_str(), l.network.as_str(), l.state.as_str(), l.detail.as_deref())).collect();
        assert_eq!(seen, [
            ("fern", "user", "tailscale", "up", None),
            ("hpc", "user", "internet", "up", None),
            ("hpc2", "user", "internet", "signed_out", Some("held: no answer")),
            ("moss", "service", "lan", "down", Some("the awm link is down")),
            ("old", "user", "lan", "off", Some("the machine is being retired")),
        ]);

        let jobs = json!({"jobs": [
            {"name": "a", "enabled": true, "registered": true, "next_due": 9.5, "last_run": {"status": "SUCCEEDED", "started_at": 1.0, "error": ""}},
            {"name": "b", "enabled": false, "registered": false, "next_due": null, "last_run": {"status": "FAILED", "started_at": 2.0, "error": ""}},
            {"name": "c", "enabled": true, "registered": false, "next_due": 9.0, "last_run": null}]});
        let row = |name: &str, enabled, last_run, ok, error: Option<&str>, next_run| BackupRow { name: name.into(), enabled, last_run, ok, error: error.map(str::to_string), next_run };
        assert_eq!(backups(&jobs), [
            row("a", true, Some(1000), Some(true), None, Some(9500)),
            row("b", false, Some(2000), Some(false), Some("the run ended FAILED"), None),
            row("c", true, None, None, None, None)]);
    }

    #[test]
    fn a_private_session_leaves_flagged() {
        let ev = json!({"event": "renamed", "session_id": "s1", "name": "secret", "node": "m", "private": true});
        let Some(Msg::Item(item)) = message("reflection", "sessions", &ev, "m") else { panic!() };
        let Item::Session { session, .. } = *item else { panic!() };
        assert!(session.private && session.name.as_deref() == Some("secret"));
    }

}
