//! The roster part, on alcor: it takes each node part's reports, keeps the roster in a JSON
//! file in its state dir, serves it, and publishes `telemetry/roster` and `telemetry/sessions`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use awm_plugin_sdk::supervise::SubscriptionOpts;
use awm_plugin_sdk::config::EdgeList;
use awm_plugin_sdk::{config, Call, CallOpts, Context, Hub, Lane, Service, SupervisedSubscription, VerbError};
use chrono::Utc;
use serde_json::{json, Value};
use tokio::sync::Notify;

use crate::history::{self, Store};
use crate::roster::{Applied, Item, Roster, Ts};
use crate::verbs;

/// The fleet, read fresh at each use: `telemetry services` lists its singletons, and the vault's push carries it.
pub type Edges = Arc<dyn Fn() -> Fleet + Send + Sync>;

/// The edge list, each singleton as `(tool, host)`: a tool the catalogue holds on one node only,
/// and the catalogue itself.
#[derive(Default)]
pub struct Fleet {
    pub edges: EdgeList,
    pub singles: Vec<(String, String)>,
    pub seen: Value,
}

pub struct RosterPart {
    roster: Mutex<Roster>,
    file: PathBuf,
    swarm: Option<String>,
    edges: Edges,
    /// Rings at each roster change, for the push to the vault (fleet.md R79).
    changed: Notify,
    /// Each node's machine figures, while someone watches the Fleet status page.
    desk: crate::metrics::Desk,
    history: Store,
}

/// This node's edge list and its catalogue's singletons. An unreadable edge list is no edges.
pub fn edge_list(hub: Hub) -> Edges {
    Arc::new(move || {
        let edges = config::edges().unwrap_or_else(|e| {
            tracing::warn!("edges.yml unreadable, so no edge is listed: {e:#}");
            EdgeList::default()
        });
        let cat = hub.catalogue();
        let mut tools: Vec<&str> = cat.nodes.values().flat_map(|n| n.entries.iter().map(|e| e.tool.as_str())).collect();
        tools.sort_unstable();
        tools.dedup();
        let singles = tools.into_iter().filter_map(|t| match cat.nodes_with(t).as_slice() {
            [host] => Some((t.to_string(), host.clone())),
            _ => None,
        });
        let singles = singles.collect();
        Fleet { edges, singles, seen: serde_json::to_value(&*cat).unwrap_or_default() }
    })
}

/// Fleet status's permissions table: each directed edge between live nodes.
fn edges_view(f: &Fleet) -> Value {
    let e = &f.edges;
    let live = |n: &str| e.nodes.get(n).is_some_and(|n| !n.planned);
    let edges: Vec<Value> = e
        .edges
        .iter()
        .flat_map(|(from, tos)| tos.iter().map(move |(to, edge)| (from, to, edge)))
        .filter(|(from, to, _)| live(from) && live(to))
        .map(|(from, to, edge)| json!({"from": from, "to": to, "network": edge.network, "key": edge.key}))
        .collect();
    json!({"edges": edges})
}

/// Fleet status for Houston's Machines page: the roster with each node's sessions counted and never named, the
/// singleton services, the edge list and the plugins' declared calls without their verbs or builds.
fn fleet_view(roster: &Roster, f: &Fleet, now: Ts) -> Value {
    let mut view = roster.nodes_view(None, false, now);
    let mut nodes = view["nodes"].take();
    for n in nodes.as_array_mut().into_iter().flatten() {
        let sessions = n["sessions"].as_array().cloned().unwrap_or_default();
        let need = sessions.iter().filter(|s| s["state"] == "blocked").count();
        n["sessions"] = json!({"all": sessions.len(), "need": need});
        let name = n["node"].as_str().unwrap_or_default().to_string();
        n["links"] = json!(roster.links_view(&name));
        n["backups"] = json!(roster.nodes.get(&name).map(|s| &s.backups));
        n.as_object_mut().map(|m| m.remove("uses"));
    }
    let mut mesh = roster.mesh_view(&f.seen);
    for n in mesh["nodes"].as_array_mut().into_iter().flatten() {
        let entries: Vec<Value> = n["entries"].as_array().into_iter().flatten().map(|e| json!({"tool": e["tool"], "plugin": e["plugin"], "implements": e["implements"], "calls": e["calls"]})).collect();
        n["entries"] = json!(entries);
    }
    let tailscale: serde_json::Map<String, Value> =
        f.edges.nodes.iter().filter_map(|(name, n)| Some((name.clone(), json!(n.addresses.get("tailscale")?.as_ref()?)))).collect();
    json!({"nodes": nodes, "quotas": view["quotas"], "services": roster.services_view(&f.singles)["services"], "edges": edges_view(f)["edges"], "mesh": mesh, "tailscale": tailscale})
}

impl RosterPart {
    /// Load the roster kept in `<state_dir>/roster.json`, and the machine history in
    /// `<state_dir>/history`. A missing file is an empty roster.
    pub fn load(state_dir: PathBuf, swarm: Option<String>, edges: Edges) -> anyhow::Result<Arc<Self>> {
        let file = state_dir.join("roster.json");
        let roster = match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Roster::default(),
            Err(e) => return Err(anyhow::anyhow!("{}: {e}", file.display())),
        };
        Ok(Arc::new(Self { roster: Mutex::new(roster), file, swarm, edges, changed: Notify::new(), desk: Default::default(), history: Store::load(state_dir.join("history")) }))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Roster> {
        self.roster.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn save(&self, roster: &Roster) {
        let write = || -> anyhow::Result<()> {
            if let Some(dir) = self.file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.file.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(roster)?)?;
            std::fs::rename(&tmp, &self.file)?;
            Ok(())
        };
        if let Err(e) = write() {
            tracing::error!("could not save the roster to {}: {e:#}", self.file.display());
        }
    }

    /// Persist and publish what one change did.
    fn publish(&self, ctx: &Context, node: Option<&str>, applied: &Applied, roster: &Roster) {
        for ev in applied.sessions.iter().filter(|e| !e.private) {
            ctx.emit("sessions", ev);
        }
        if applied.changed.is_empty() {
            return;
        }
        self.save(roster);
        ctx.emit("roster", json!({"rev": roster.rev, "node": node, "changed": applied.changed, "ts": Utc::now()}));
        // The vault's roster carries no tool uses, so a change of uses alone pushes nothing.
        if applied.changed.iter().any(|c| *c != "usage") {
            self.changed.notify_one();
        }
    }

    /// The roster as the vault's Ops note takes it, private sessions included.
    fn ops_push(&self) -> Value {
        let edges = (self.edges)();
        let roster = self.lock();
        json!({
            "nodes": roster.nodes_view(None, true, Utc::now())["nodes"],
            "services": roster.services_view(&edges.singles)["services"],
            "seats": roster.seats_view()["seats"],
            "edges": edges_view(&edges),
            "mesh": roster.mesh_view(&edges.seen),
        })
    }

    /// Carry each roster change to the vault on deneb, which makes no outbound call. A failed
    /// push waits for the next change, which sends the whole roster again.
    pub async fn push_to_vault(self: Arc<Self>, hub: Hub) {
        let opts = CallOpts { timeout: Duration::from_secs(120), ..CallOpts::default() };
        self.changed.notify_one();
        loop {
            self.changed.notified().await;
            if let Err(e) = hub.call_with("trilium", "ops_render", self.ops_push(), &opts).await {
                tracing::warn!("the roster push to the vault failed, and the next change retries it: {e}");
            }
        }
    }

    fn report(&self, call: &Call) -> Result<Value, VerbError> {
        let Some(swarm) = &self.swarm else {
            return Err(VerbError::permission("this node keeps no roster: its install config names no [telemetry] swarm"));
        };
        let theirs: String = call.req("swarm")?;
        if &theirs != swarm {
            return Err(VerbError::permission(format!("swarm {theirs:?} is not this roster's swarm {swarm:?}")));
        }
        let node = config::label(&call.req::<String>("node")?);
        let from = config::label(call.caller.origin.as_deref().unwrap_or(&call.caller.node));
        if !from.is_empty() && from != node {
            return Err(VerbError::permission(format!("a report for {node} must come from {node}, not {from}")));
        }
        let items: Vec<Item> = call.req("items")?;
        let mut roster = self.lock();
        let applied = roster.apply(&node, items, Utc::now());
        self.publish(&call.ctx, Some(&node), &applied, &roster);
        Ok(json!({"ok": true, "rev": roster.rev, "resync": applied.resync}))
    }

    /// Mark, once a minute, which nodes went silent and which came back, and tell the operator
    /// about the watched ones.
    pub async fn watch_nodes(self: Arc<Self>, ctx: Context, watched: Vec<String>) {
        self.lock().link_back = Some(Utc::now());
        let host = config::label(&ctx.env().node);
        let mut every = tokio::time::interval(Duration::from_secs(60));
        loop {
            every.tick().await;
            let said = {
                let mut roster = self.lock();
                let rev = roster.rev;
                let said = roster.watch(&host, &watched, Utc::now());
                if roster.rev != rev {
                    self.publish(&ctx, None, &Applied { changed: ["nodes"].into(), ..Applied::default() }, &roster);
                }
                said
            };
            for text in said {
                tell_operator(ctx.hub(), &text).await;
            }
        }
    }

    fn seats(&self, ctx: &Context, f: impl FnOnce(&mut Roster) -> Applied) {
        let mut roster = self.lock();
        let applied = f(&mut roster);
        self.publish(ctx, None, &applied, &roster);
    }

    /// Follow `social/seats` here, reading every seat host's `channel list` at each connect that
    /// may have missed events: the first, and every one after a dropped stream.
    pub fn follow_seats(self: &Arc<Self>, ctx: Context) -> SupervisedSubscription {
        let me = self.clone();
        let sub: Arc<OnceLock<SupervisedSubscription>> = Arc::default();
        let cell = sub.clone();
        let hub = ctx.hub().clone();
        let snap_ctx = ctx.clone();
        let handle = SupervisedSubscription::spawn(
            "social/seats",
            SubscriptionOpts::default(),
            move || {
                let (hub, me, ctx, cell) = (hub.clone(), me.clone(), snap_ctx.clone(), cell.clone());
                async move {
                    let stream = hub.subscribe("social", "seats", None).await?;
                    if crate::node::missed_events(cell.get()) {
                        tokio::spawn(async move { me.read_seats(&hub, &ctx).await });
                    }
                    Ok(stream)
                }
            },
            {
                let me = self.clone();
                move |payload: Value| {
                    let (me, ctx) = (me.clone(), ctx.clone());
                    async move {
                        me.seats(&ctx, |r| r.seat_event(&payload));
                        Ok(())
                    }
                }
            },
        );
        let _ = sub.set(handle.clone());
        handle
    }

    /// Read every seat host's `channel list` of seats. A host that fails logs and leaves the
    /// others in.
    async fn read_seats(&self, hub: &Hub, ctx: &Context) {
        let mut rows = vec![];
        for node in hub.nodes_with("channel") {
            let opts = CallOpts { node: Some(node.clone()), timeout: Duration::from_secs(30) };
            match hub.call_with("channel", "list", json!({"kind": "seat"}), &opts).await {
                Ok(v) => rows.extend(seat_rows(&v)),
                Err(e) => tracing::warn!("channel list on {node}: {e}"),
            }
        }
        self.seats(ctx, |r| r.set_seats(&rows));
    }
}

/// Send the operator one message through social. A failure is logged: the watch goes on.
async fn tell_operator(hub: &Hub, text: &str) {
    let (account, channel) = config::operator_dm();
    let opts = CallOpts { node: config::peer_env("AWM_SOCIAL_PEER"), timeout: Duration::from_secs(60) };
    tracing::info!("telling the operator: {text}");
    if let Err(e) = hub.call_with("social", "send", json!({"account": account, "channel": channel, "text": text}), &opts).await {
        tracing::warn!("could not tell the operator {text:?}: {e}");
    }
}

/// The seat rows of a `channel list` reply.
fn seat_rows(reply: &Value) -> impl Iterator<Item = Value> + '_ {
    reply.get("channels").and_then(Value::as_array).into_iter().flatten().filter(|r| r["kind"] == "seat").cloned()
}

/// Whether a call may see private sessions: only a plugin of this node acting on its own
/// account, which on alcor is operations drawing the board. Sessions, peers and the CLI may not.
fn sees_private(c: &Call) -> bool {
    c.caller.lane == Lane::Service && c.caller.session.is_none() && c.caller.node == c.ctx.env().node
}

/// The `telemetry` tool on alcor.
pub fn service(svc: Service, part: Arc<RosterPart>) -> Service {
    let (p1, p2, p4, p5) = (part.clone(), part.clone(), part.clone(), part.clone());
    let (p6, p7, p8) = (part.clone(), part.clone(), part);
    svc.emitter("roster", Some(verbs::ROSTER_TOPIC))
        .emitter("sessions", Some(verbs::SESSIONS_TOPIC))
        .verb(verbs::TOOL, "nodes", verbs::NODES, verbs::params("nodes"), move |c: Call| {
            let p = p1.clone();
            async move {
                let only = c.str_arg("node").map(config::label);
                Ok::<Value, VerbError>(p.lock().nodes_view(only.as_deref(), sees_private(&c), Utc::now()))
            }
        })
        .verb(verbs::TOOL, "services", verbs::SERVICES, verbs::params("services"), move |_c: Call| {
            let p = p2.clone();
            async move {
                let fleet = (p.edges)();
                Ok::<Value, VerbError>(p.lock().services_view(&fleet.singles))
            }
        })
        .verb(verbs::TOOL, "fleet", verbs::FLEET, verbs::params("fleet"), move |c: Call| {
            let p = p7.clone();
            async move {
                if !crate::metrics::serves_pages(&c) {
                    return Err(VerbError::permission("fleet answers this node's own plugins and houston only"));
                }
                let fleet = (p.edges)();
                Ok(fleet_view(&p.lock(), &fleet, Utc::now()))
            }
        })
        .hidden()
        .verb(verbs::TOOL, "report", verbs::REPORT, verbs::params("report"), move |c: Call| {
            let p = p4.clone();
            async move { p.report(&c) }
        })
        .verb(verbs::TOOL, "metrics_sync", verbs::METRICS_SYNC, verbs::params("metrics_sync"), move |c: Call| {
            let p = p5.clone();
            async move { crate::metrics::sync_verb(&p.desk, &p.history, p.swarm.as_deref(), &c).await }
        })
        .hidden()
        .timeout(crate::metrics::HOLD + Duration::from_secs(20))
        .verb(verbs::TOOL, "metrics", verbs::METRICS, verbs::params("metrics"), move |c: Call| {
            let p = p6.clone();
            async move { crate::metrics::ask_verb(&p.desk, &c).await }
        })
        .hidden()
        .timeout(Duration::from_secs(40))
        .verb(verbs::TOOL, "history", verbs::HISTORY, verbs::params("history"), move |c: Call| {
            let p = p8.clone();
            async move { history::verb(&p.history, &c) }
        })
        .hidden()
}

#[cfg(test)]
mod tests {
    use super::*;
    use awm_plugin_sdk::{Caller, Env};

    pub(crate) fn env(dir: &std::path::Path, node: &str) -> Env {
        Env::new("http://127.0.0.1:1", "telemetry", node, dir)
    }

    fn fleet() -> Edges {
        Arc::new(|| Fleet {
            edges: EdgeList::parse(
                "nodes: {alcor: {role: homebase, addresses: {tailscale: 100.64.0.1, lan: null}}, mizar: {role: desktop}, vega: {role: work, planned: true}}\n\
                 edges: {mizar: {alcor: tailscale, vega: lan}, alcor: {mizar: {network: lan, key: service}}}\n",
            )
            .unwrap(),
            singles: vec![("social".into(), "alcor".into())],
            seen: json!({"node": "alcor", "nodes": {
                "alcor": {"node": "alcor", "connected": true, "entries": [{"tool": "telemetry", "plugin": "telemetry",
                    "verbs": [{"name": "nodes", "level": "private"}], "builds": [{"build": "stable", "up": true, "socket": "/run/t.sock"}]}]},
                "vega": {"node": "vega", "connected": false, "entries": [{"tool": "relay", "plugin": "relay",
                    "verbs": [{"name": "issue", "level": "private"}, {"name": "list", "level": "public"}], "builds": []}]},
            }}),
        })
    }

    fn from(node: &str) -> Caller {
        Caller { node: node.into(), ..Caller::default() }
    }

    #[test]
    fn a_shared_weekly_limit_survives_a_reload_and_appears_once_in_both_views() {
        let mut roster: Roster = serde_json::from_str("{}").unwrap();
        let now = Utc::now();
        let report = |age: i64, used: u32| {
            let weekly = json!({"label": "Current week (all models)", "used_percent": used,
                "resets_at_ms": now.timestamp_millis() + 5 * 86_400_000});
            let session = json!({"label": "Current session", "used_percent": 88, "resets_at_ms": now.timestamp_millis() + 60_000});
            let allowance = json!({"service": "claude", "at_ms": now.timestamp_millis() - age, "windows": [session, weekly]});
            vec![serde_json::from_value(json!({"type": "hello"})).unwrap(),
                 Item::Harnesses { rows: vec![json!({"allowance": [allowance]})] }]
        };
        roster.apply("mizar", report(0, 20), now);
        roster.apply("lyra", report(60_000, 19), now);
        let restored: Roster = serde_json::from_value(serde_json::to_value(&roster).unwrap()).unwrap();
        let view = restored.nodes_view(None, false, now);
        assert_eq!(view["quotas"], fleet_view(&restored, &Fleet::default(), now)["quotas"]);
        assert_eq!(view["quotas"].as_array().unwrap().len(), 1);
        let q = &view["quotas"][0];
        assert_eq!(q["used_percent"], 20.0);
        assert_eq!((q["projected_percent"].as_f64(), q["basis"].as_str()), (Some(70.0), Some("pace")));
        assert!(q["rate_24h"].is_null() && q["rate_7d"].is_null());
        assert!(restored.nodes_view(Some("mizar"), false, now).get("quotas").is_none());
    }

    #[tokio::test]
    async fn reports_are_checked_kept_and_published() {
        let tmp = tempfile::tempdir().unwrap();
        let part = RosterPart::load(tmp.path().join("services/telemetry"), Some("tony".into()), fleet()).unwrap();
        let mut t = service(Service::new(env(tmp.path(), "alcor")), part.clone()).into_test().await.unwrap();
        let hello = json!({"swarm": "tony", "node": "mizar", "items": [{"type": "hello", "role": "home",
            "sessions": [{"session_id": "a1", "link": "https://claude.ai/code/a1"}]}]});

        let e = t.call_as("report", hello.clone(), from("lyra"), None).await.unwrap_err();
        assert!(e.message.contains("must come from mizar"), "{e:?}");
        let e = t.call_as("report", json!({"swarm": "other", "node": "mizar", "items": []}), from("mizar"), None).await.unwrap_err();
        assert!(e.message.contains("not this roster's swarm"), "{e:?}");

        let got = t.call_as("report", hello, from("mizar"), None).await.unwrap();
        assert_eq!((got["ok"].as_bool(), got["resync"].as_bool()), (Some(true), Some(false)));
        let frames = t.frames();
        let topics: Vec<_> = frames.iter().map(|f| f["topic"].as_str().unwrap_or("")).collect();
        assert_eq!(topics, ["sessions", "roster"]);
        assert_eq!(frames[0]["payload"]["event"], "live");
        assert_eq!(frames[0]["payload"]["session_id"], "a1");
        assert!(tmp.path().join("services/telemetry/roster.json").is_file());

        let nodes = t.call("nodes", json!({})).await.unwrap();
        assert_eq!(nodes["nodes"][0]["sessions"][0]["link"], "https://claude.ai/code/a1");
        assert_eq!(nodes["nodes"][0]["sessions_7d"], 1);

        // A fact this roster does not know is dropped alone.
        let rows = json!([{"id": "mizar", "slots": 4, "running": 1}]);
        let items = json!([{"type": "providers", "rows": rows}, {"type": "from_a_newer_node"}]);
        t.call_as("report", json!({"swarm": "tony", "node": "mizar", "items": items}), from("mizar"), None).await.unwrap();
        let push = part.ops_push();
        assert_eq!(push["nodes"][0]["providers"], rows);
        assert_eq!(push["edges"]["edges"], json!([
            {"from": "alcor", "to": "mizar", "network": "lan", "key": "service"},
            {"from": "mizar", "to": "alcor", "network": "tailscale", "key": "user"}]), "a planned node's edges are left out");
        t.frames();

        // A report from a node the roster lost asks for a hello, and changes nothing.
        let got = t.call_as("report", json!({"swarm": "tony", "node": "lyra", "items": [{"type": "usage", "tool": "journal"}]}), from("lyra"), None).await.unwrap();
        assert_eq!(got["resync"], true);
        assert!(t.frames().is_empty());
    }

    #[tokio::test]
    async fn only_a_local_plugin_sees_private_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let part = RosterPart::load(tmp.path().join("state"), Some("tony".into()), fleet()).unwrap();
        let mut t = service(Service::new(env(tmp.path(), "alcor")), part).into_test().await.unwrap();
        t.call_as("report", json!({"swarm": "tony", "node": "mizar", "items": [{"type": "hello",
            "sessions": [{"session_id": "a1"}, {"session_id": "p1", "private": true}],
            "services": [{"service": "open"}, {"service": "hid", "plugin": "hid"}],
            "plugins": [{"name": "open"}, {"name": "hid", "private": true}]},
            {"type": "service", "service": "unlisted", "plugin": "unlisted", "up": true}]}), from("mizar"), None).await.unwrap();
        let events: Vec<_> = t.frames().into_iter().filter(|f| f["topic"] == "sessions").map(|f| f["payload"]["session_id"].clone()).collect();
        assert_eq!(events, [json!("a1")], "no stream names a private session");

        let ids = |v: Value| v["nodes"][0]["sessions"].as_array().unwrap().iter().map(|s| s["session_id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let plugin = Caller { node: "alcor".into(), lane: Lane::Service, ..Caller::default() };
        let names = |v: &Value| [("services", "service"), ("plugins", "name")].map(|(list, key)| v["nodes"][0][list].as_array().unwrap().iter().map(|r| r[key].as_str().unwrap().to_string()).collect::<Vec<_>>().join(" "));
        assert_eq!(names(&t.call_as("nodes", json!({}), plugin.clone(), None).await.unwrap()), ["hid open", "open hid"]);
        assert_eq!(names(&t.call_as("nodes", json!({}), from("alcor"), None).await.unwrap()), ["open", "open"], "nor a private plugin, nor a service no listing named");
        assert_eq!(ids(t.call_as("nodes", json!({}), plugin.clone(), None).await.unwrap()), ["a1", "p1"]);
        let session = Caller { session: Some("s9".into()), ..from("alcor") };
        assert_eq!(ids(t.call_as("nodes", json!({}), session, None).await.unwrap()), ["a1"]);
        assert_eq!(ids(t.call_as("nodes", json!({}), Caller { lane: Lane::Edge, ..plugin }, None).await.unwrap()), ["a1"], "a plugin on another node does not");
        assert_eq!(ids(t.call_as("nodes", json!({}), from("alcor"), None).await.unwrap()), ["a1"], "the CLI does not");
    }

    #[tokio::test]
    async fn houston_reads_the_fleet_with_sessions_counted_and_no_other_node_does() {
        let tmp = tempfile::tempdir().unwrap();
        let part = RosterPart::load(tmp.path().join("state"), Some("tony".into()), fleet()).unwrap();
        let t = service(Service::new(env(tmp.path(), "alcor")), part).into_test().await.unwrap();
        t.call_as("report", json!({"swarm": "tony", "node": "mizar", "items": [{"type": "hello",
            "sessions": [{"session_id": "a1", "name": "invented title", "project": "invented", "state": "blocked"}, {"session_id": "p1", "private": true}],
            "plugins": [{"name": "open"}, {"name": "hid", "private": true}]}]}), from("mizar"), None).await.unwrap();
        let edge = Caller { node: "mizar".into(), lane: Lane::Edge, ..Caller::default() };
        let seen = t.call_from("houston", "fleet", json!({}), edge.clone(), None).await.unwrap();
        let mizar = seen["nodes"].as_array().unwrap().iter().find(|n| n["node"] == "mizar").unwrap();
        assert_eq!(mizar["sessions"], json!({"all": 1, "need": 1}), "counted, a private one left out");
        assert!(!seen.to_string().contains("invented"), "no session's name or project leaves alcor");
        assert!(!seen.to_string().contains("\"hid\""), "nor a private plugin");
        assert_eq!(seen["tailscale"], json!({"alcor": "100.64.0.1"}));
        assert!(seen["edges"].is_array() && seen["services"].is_array() && seen["mesh"]["nodes"].is_array());
        for verb in ["fleet", "history", "metrics"] {
            assert!(t.call_from("houston", verb, json!({}), edge.clone(), None).await.is_ok(), "{verb} for houston");
            assert!(t.call_from("reflection", verb, json!({}), edge.clone(), None).await.is_err(), "{verb} for another node's plugin");
            assert!(t.call_from("houston", verb, json!({}), Caller { session: Some("s9".into()), ..edge.clone() }, None).await.is_err(), "{verb} for an agent");
            assert!(t.call_from("operations", verb, json!({}), from("alcor"), None).await.is_ok(), "{verb} for a plugin here");
            assert!(t.call_as(verb, json!({}), from("alcor"), None).await.is_err(), "{verb} for an agent here");
        }
    }

    /// Two nodes report their catalogues and calls; vega then goes silent and keeps its own.
    #[tokio::test]
    async fn the_push_merges_each_nodes_catalogue_and_keeps_a_silent_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let part = RosterPart::load(tmp.path().join("state"), Some("tony".into()), fleet()).unwrap();
        let t = service(Service::new(env(tmp.path(), "alcor")), part.clone()).into_test().await.unwrap();
        let mesh = |node: &str, entries: Value, calls: Value| {
            json!({"swarm": "tony", "node": node, "items": [{"type": "hello", "tools": [{"tool": "relay", "host": "vega"}]},
                {"type": "mesh", "catalogue": {"node": node, "connected": true, "entries": entries}, "calls": calls}]})
        };
        let channel = json!([{"tool": "channel", "plugin": "channel", "verbs": [{"name": "list", "level": "public"}],
            "calls": [{"tool": "relay", "verbs": ["issue"]}, {"tool": "social", "verbs": ["send"], "soft": true}], "builds": []}]);
        t.call_as("report", mesh("mizar", channel, json!({"channel": {"relay issue": 4}})), from("mizar"), None).await.unwrap();
        let relay = json!([{"tool": "relay", "plugin": "relay", "verbs": [{"name": "list", "level": "public"}], "builds": []}]);
        t.call_as("report", mesh("vega", relay, json!({})), from("vega"), None).await.unwrap();
        part.lock().nodes.get_mut("vega").unwrap().down = Some(Utc::now());

        let push = part.ops_push();
        let nodes = push["mesh"]["nodes"].as_array().unwrap();
        let names: Vec<_> = nodes.iter().map(|n| (n["node"].as_str().unwrap(), n["connected"].as_bool().unwrap())).collect();
        assert_eq!(names, [("alcor", true), ("mizar", true), ("vega", false)], "alcor's own view fills in alcor, which never reported");
        assert_eq!(nodes[1]["entries"][0]["calls"][1]["soft"], true);
        assert_eq!(nodes[2]["entries"][0]["verbs"], json!([{"name": "list", "level": "public"}]), "alcor's view adds no private verb");
        assert_eq!(nodes[0]["entries"][0]["verbs"], json!([]), "alcor's own private verb stays out of the vault");
        assert_eq!(nodes[0]["entries"][0]["builds"][0].get("socket"), None, "no socket path leaves its node");
        assert_eq!(push["mesh"]["calls"], json!([{"node": "mizar", "caller": "channel", "tool": "relay", "n": 4}]));
        assert!(push["mesh"]["faces"].as_array().unwrap().contains(&json!({"node": "mizar", "tool": "relay", "host": "vega"})));
        assert!(push["edges"].get("singletons").is_none());
    }

    #[tokio::test]
    async fn the_roster_survives_a_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        let part = RosterPart::load(dir.clone(), Some("tony".into()), fleet()).unwrap();
        let t = service(Service::new(env(tmp.path(), "alcor")), part).into_test().await.unwrap();
        t.call_as("report", json!({"swarm": "tony", "node": "alcor", "items": [{"type": "hello",
            "services": [{"service": "social", "tools": ["social"], "up": true}]}]}), from("alcor"), None).await.unwrap();
        drop(t);
        let part = RosterPart::load(dir, Some("tony".into()), fleet()).unwrap();
        let t = service(Service::new(env(tmp.path(), "alcor")), part).into_test().await.unwrap();
        let v = t.call("services", json!({})).await.unwrap();
        assert_eq!(v["services"][0]["health"], "up");
    }
}
