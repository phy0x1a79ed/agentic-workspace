//! The swarm's roster as alcor keeps it: what each node last reported, folded in report by
//! report. Pure state, so every rule here is tested without a gateway.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// A node's usage is its count of sessions in the last 7 days (fleet.md R147 item 5).
pub const USAGE_WINDOW_DAYS: i64 = 7;

/// A watched node silent this long is down. Its node part beats every minute.
pub const SILENT_FOR: Duration = Duration::minutes(3);
/// The roster's host is cut off when no other node has reported this recently. Nodes beat every
/// minute, so a live fleet always has a report this fresh.
pub const LINK_FRESH: Duration = Duration::seconds(90);
/// How long a node that came back has to send the beat that says whether it rebooted.
pub const SETTLE_FOR: Duration = Duration::seconds(90);
/// How long a rebooted node has to report its harness's revive.
pub const REVIVE_WAIT: Duration = Duration::minutes(15);

pub type Ts = DateTime<Utc>;
/// Calls between plugins: calling plugin → `tool verb` → count.
pub type Calls = BTreeMap<String, BTreeMap<String, u64>>;

/// An RFC 3339 string or unix seconds, as the emit payloads write `ts`.
pub fn parse_ts(v: Option<&Value>) -> Option<Ts> {
    match v? {
        Value::String(s) => DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc)),
        Value::Number(n) => {
            let secs = n.as_f64()?;
            DateTime::from_timestamp(secs.trunc() as i64, ((secs.fract()) * 1e9) as u32)
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The session's claude.ai link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// How a person opens it, as the harness reported: `{kind: "url" | "command", value}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Value>,
    #[serde(default)]
    pub remote_control: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<Ts>,
    /// A background job's state: `working`, `blocked` or `done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// What a blocked session needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<String>,
    /// On a `stopped` event: cch's own stop ended it, not a crash.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retired: bool,
    /// The warm pool's ledger stage: `spare`, `claimed` or `kept`. None for a session the pool did not make.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    /// A private mark covers it (contract § Peer calls item 6): only the Trilium view shows it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
}

/// One service of a node's gateway.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServiceRow {
    pub service: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub up: bool,
    /// None from a node that predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// One plugin a node has loaded.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginRow {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default)]
    pub core: bool,
    /// Whether a private mark covers it. It and its services are shown only to a local plugin.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
}

/// One tool a node can use: its own, or a singleton behind another host's door.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolRow {
    pub tool: String,
    /// The singleton's host when another node serves it; None for a tool of this node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// One outsource provider a node hosts, as `outsource providers` lists it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderRow {
    pub id: String,
    /// The ssh destination its jobs run on, when not the node itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<String>,
    pub slots: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_mb: Option<u64>,
    #[serde(default)]
    pub running: u32,
    /// How full a cluster account's cluster is, as the provider last read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<Value>,
}

/// One connection that a node itself has, from its edge list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkRow {
    pub to: String,
    pub key: String,
    pub network: String,
    /// `up`, `down`, `signed_out`, or `off` when no connection is meant to be there.
    pub state: String,
    pub detail: Option<String>,
    /// Epoch ms.
    pub checked_at: i64,
}

/// One scheduled backup of a node. Times are epoch ms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupRow {
    pub name: String,
    pub enabled: bool,
    pub last_run: Option<i64>,
    /// None while a run is on its way, and before the first.
    pub ok: Option<bool>,
    pub error: Option<String>,
    pub next_run: Option<i64>,
}

/// One fact a node part forwards. A report carries a batch of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Item {
    /// The node's whole state, read once at connect: it replaces what the roster held.
    Hello {
        #[serde(default)]
        role: Option<String>,
        #[serde(default)]
        portal: Option<String>,
        #[serde(default)]
        sessions: Vec<Session>,
        #[serde(default)]
        services: Vec<ServiceRow>,
        #[serde(default)]
        tools: Vec<ToolRow>,
        #[serde(default)]
        plugins: Vec<PluginRow>,
    },
    /// One `reflection/sessions` event.
    Session { event: String, session: Session, #[serde(default)] ts: Option<Ts> },
    /// One `awm/services` event.
    Service { service: String, #[serde(default)] plugin: Option<String>, up: bool, #[serde(default)] ts: Option<Ts> },
    /// The newest use of one tool on the node, coalesced from `awm/usage`.
    Usage { tool: String, #[serde(default)] last_used: Option<Ts>, #[serde(default)] last_ok: Option<Ts> },
    /// The node's services and tools again, after an `awm/plugins` change.
    Tools { services: Vec<ServiceRow>, tools: Vec<ToolRow>, #[serde(default)] plugins: Vec<PluginRow> },
    /// The node's minute beat: its boot, and its harness's revive report once this boot has one.
    Boot(Boot),
    /// The node's outsource providers, read on each beat.
    Providers { rows: Vec<ProviderRow> },
    /// The node's own connections, read on each beat.
    Links { rows: Vec<LinkRow> },
    /// The node's scheduled backups, read with each resync.
    Backups { rows: Vec<BackupRow> },
    /// Each harness of the node with its models and allowance: the answer of `reflection models`.
    Harnesses { rows: Vec<Value> },
    /// The node's own catalogue entries as other nodes may see them, and the calls its plugins
    /// made to other plugins in the force window: caller → `tool verb` → count.
    Mesh { catalogue: Value, #[serde(default)] calls: Calls },
    /// A fact from a newer node that this roster does not know. It changes nothing.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Boot {
    /// The kernel's boot id.
    pub id: String,
    pub at: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revive: Option<Value>,
}

/// A watched node came back, and the operator is owed a message about it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Back {
    pub at: Ts,
    #[serde(default)]
    pub silent_from: Option<Ts>,
    #[serde(default)]
    pub rebooted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServiceState {
    #[serde(default)]
    pub plugin: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    pub up: bool,
    #[serde(default)]
    pub since: Option<Ts>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolUse {
    #[serde(default)]
    pub host: Option<String>,
    /// Whether the node's last check listed the tool. A tool it no longer lists keeps its history.
    #[serde(alias = "available")]
    pub listed: bool,
    #[serde(default)]
    pub last_checked: Option<Ts>,
    #[serde(default)]
    pub last_used: Option<Ts>,
    /// The newest call that succeeded: for a tool the node hosts, its last response.
    #[serde(default)]
    pub last_ok: Option<Ts>,
}

impl ToolUse {
    /// Whether the node's calls get through: `failing` when its newest call is newer than its newest success.
    fn reach(&self) -> &'static str {
        match (self.last_used, self.last_ok) {
            (None, _) => "untried",
            (Some(used), Some(ok)) if ok >= used => "ok",
            _ => "failing",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeState {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub portal: Option<String>,
    #[serde(default)]
    pub last_seen: Option<Ts>,
    #[serde(default)]
    pub sessions: BTreeMap<String, Session>,
    /// Each session seen live in the usage window, by session id, with when it started.
    #[serde(default)]
    pub starts: BTreeMap<String, Ts>,
    #[serde(default)]
    pub services: BTreeMap<String, ServiceState>,
    #[serde(default)]
    pub tools: BTreeMap<String, ToolUse>,
    #[serde(default)]
    pub plugins: Vec<PluginRow>,
    #[serde(default)]
    pub providers: Vec<ProviderRow>,
    #[serde(default)]
    pub links: Vec<LinkRow>,
    #[serde(default)]
    pub backups: Vec<BackupRow>,
    /// The last `reflection models` rows. Empty until the node reports them.
    #[serde(default)]
    pub harnesses: Vec<Value>,
    #[serde(default)]
    pub boot: Option<Boot>,
    /// When the watch told the operator the node went silent.
    #[serde(default)]
    pub down: Option<Ts>,
    #[serde(default)]
    pub back: Option<Back>,
    /// The node's last reported catalogue, kept while it sleeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalogue: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub calls: Calls,
}

/// A session that went live, went, was renamed or changed state, for `telemetry/sessions`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionEvent {
    pub event: &'static str,
    pub session_id: String,
    pub node: String,
    pub ts: Ts,
    /// The new name, on a `renamed` event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs: Option<String>,
    /// On `gone`: the session was retired, not lost.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub retired: bool,
    /// The session is private, so the event stays off the stream.
    #[serde(skip)]
    pub private: bool,
}

/// What one report changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Applied {
    /// The parts of the roster that changed: `nodes`, `sessions`, `services`, `usage`, `seats`, `mesh`.
    pub changed: BTreeSet<&'static str>,
    pub sessions: Vec<SessionEvent>,
    /// The roster does not know the node: it must send a hello first.
    pub resync: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Roster {
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    quotas: crate::quotas::History,
    #[serde(default)]
    pub nodes: BTreeMap<String, NodeState>,
    #[serde(default)]
    pub seats: BTreeMap<String, Value>,
    /// Silence counts from no earlier than this: the watch's start, then each return from a cut-off.
    #[serde(skip)]
    pub link_back: Option<Ts>,
    #[serde(skip)]
    pub cut_off: bool,
}

fn newest(a: Option<Ts>, b: Option<Ts>) -> Option<Ts> {
    a.max(b)
}

impl Roster {
    /// Fold one node's report into the roster.
    pub fn apply(&mut self, node: &str, items: Vec<Item>, now: Ts) -> Applied {
        let mut out = Applied::default();
        let has_hello = items.iter().any(|i| matches!(i, Item::Hello { .. }));
        if !self.nodes.contains_key(node) && !has_hello {
            out.resync = true;
            return out;
        }
        let first_seen = !self.nodes.contains_key(node);
        let state = self.nodes.entry(node.to_string()).or_default();
        if first_seen {
            out.changed.insert("nodes");
        }
        let silent_from = state.last_seen.replace(now);
        if state.down.take().is_some() {
            state.back = Some(Back { at: now, silent_from, rebooted: false });
            out.changed.insert("nodes");
        }
        for item in items {
            if let Item::Harnesses { rows } = &item {
                self.quotas.record(rows, now.timestamp_millis());
            }
            apply_item(state, node, item, silent_from, now, &mut out);
        }
        let cutoff = now - Duration::days(USAGE_WINDOW_DAYS);
        let before = state.starts.len();
        let sessions = &state.sessions;
        state.starts.retain(|id, t| *t >= cutoff && !sessions.get(id).is_some_and(|s| s.private));
        if state.starts.len() != before {
            out.changed.insert("nodes");
        }
        if !out.changed.is_empty() {
            self.rev += 1;
        }
        out
    }

    /// Replace the seats with the seat hosts' `channel list` rows.
    pub fn set_seats(&mut self, rows: &[Value]) -> Applied {
        let seats: BTreeMap<String, Value> = rows.iter().filter_map(seat_row).collect();
        self.seat_change(seats != self.seats, |s| s.seats = seats)
    }

    /// One `social/seats` event.
    pub fn seat_event(&mut self, row: &Value) -> Applied {
        let Some((key, row)) = seat_row(row) else { return Applied::default() };
        let changed = self.seats.get(&key) != Some(&row);
        self.seat_change(changed, |s| {
            s.seats.insert(key, row);
        })
    }

    fn seat_change(&mut self, changed: bool, f: impl FnOnce(&mut Self)) -> Applied {
        let mut out = Applied::default();
        if changed {
            f(self);
            self.rev += 1;
            out.changed.insert("seats");
        }
        out
    }

    /// One tick of the down/up watch: marks every node's silence, and returns the messages the
    /// operator is owed now about the `watched` ones. Silence before `since`, when this roster
    /// started, does not count, and nor does silence while `host` itself is cut off.
    pub fn watch(&mut self, host: &str, watched: &[String], now: Ts) -> Vec<String> {
        let mut others = self.nodes.iter().filter(|(name, _)| *name != host).filter_map(|(_, n)| n.last_seen).peekable();
        let cut_off = others.peek().is_some() && others.all(|t| now - t >= LINK_FRESH);
        if cut_off {
            self.cut_off = true;
            return vec![];
        }
        if std::mem::take(&mut self.cut_off) {
            self.link_back = Some(now);
        }
        let mut changed = false;
        let mut said = vec![];
        for (name, n) in self.nodes.iter_mut() {
            let tell = watched.contains(name);
            let quiet = n.last_seen.max(self.link_back);
            if n.down.is_none() && quiet.is_some_and(|t| now - t >= SILENT_FOR) {
                n.down = Some(now);
                n.back = None;
                changed = true;
                if tell {
                    said.push(format!("{name} has not reported since {}.", clock(n.last_seen)));
                }
            }
            let Some(back) = n.back.as_ref().filter(|b| now - b.at >= SETTLE_FOR) else { continue };
            let revive = n.boot.as_ref().and_then(|b| b.revive.as_ref());
            let text = match (tell, back.rebooted, revive) {
                (false, ..) => None,
                (true, false, _) => Some(format!("{name} is back, with no reboot. It was silent from {}.", clock(back.silent_from))),
                (true, true, Some(report)) => Some(format!("{} {}", rebooted(name, n, back), revive_text(report, &n.sessions))),
                (true, true, None) if now - back.at >= REVIVE_WAIT => Some(format!(
                    "{} Its harness reported no revive within {} min: check cch.log there.",
                    rebooted(name, n, back),
                    REVIVE_WAIT.num_minutes()
                )),
                (true, true, None) => continue,
            };
            n.back = None;
            said.extend(text);
            changed = true;
        }
        if changed {
            self.rev += 1;
        }
        said
    }

    pub fn sessions_in_window(&self, node: &str, now: Ts) -> usize {
        let cutoff = now - Duration::days(USAGE_WINDOW_DAYS);
        self.nodes.get(node).map_or(0, |n| n.starts.values().filter(|t| **t >= cutoff).count())
    }

    /// `telemetry nodes`: each node with its role, last seen, sessions, 7-day count and the
    /// services it can use. Private sessions and plugins show only when `private` is set.
    pub fn nodes_view(&self, only: Option<&str>, private: bool, now: Ts) -> Value {
        let rows: Vec<Value> = self
            .nodes
            .iter()
            .filter(|(name, _)| only.is_none_or(|o| o == name.as_str()))
            .map(|(name, n)| {
                let hidden = |plugin: Option<&str>| !private && n.plugins.iter().any(|p| p.private && Some(p.name.as_str()) == plugin);
                let mut row = json!({
                    "node": name,
                    "role": n.role,
                    "portal": n.portal,
                    "last_seen": n.last_seen,
                    "sessions_7d": self.sessions_in_window(name, now),
                    "sessions": n.sessions.values().filter(|s| s.pool.as_deref() != Some("spare") && (private || !s.private)).collect::<Vec<_>>(),
                    "services": n.services.iter().filter(|(_, st)| !hidden(st.plugin.as_deref())).map(|(s, st)| json!({
                        "service": s, "plugin": st.plugin, "tools": st.tools, "up": st.up, "since": st.since, "enabled": st.enabled,
                    })).collect::<Vec<_>>(),
                    "plugins": n.plugins.iter().filter(|p| !hidden(Some(&p.name))).collect::<Vec<_>>(),
                    "providers": n.providers,
                    "down": n.down,
                    "uses": n.tools.iter().map(|(t, u)| json!({
                        "tool": t, "host": u.host, "listed": u.listed, "reach": u.reach(),
                        "last_checked": u.last_checked, "last_used": u.last_used, "last_ok": u.last_ok,
                    })).collect::<Vec<_>>(),
                });
                if !n.harnesses.is_empty() {
                    row["harnesses"] = json!(n.harnesses);
                }
                row
            })
            .collect();
        let mut view = json!({"rev": self.rev, "nodes": rows});
        if only.is_none() {
            view["quotas"] = self.quotas.summary(now.timestamp_millis());
        }
        view
    }

    /// `telemetry services`: each singleton `(tool, host)` with its health on its host, when its
    /// host last answered a call to it, and when any node last used it.
    pub fn services_view(&self, singletons: &[(String, String)]) -> Value {
        let rows: Vec<Value> = singletons
            .iter()
            .map(|(tool, host)| {
                let on_host = self.nodes.get(host);
                let service = on_host.and_then(|n| n.services.iter().find(|(_, s)| s.tools.iter().any(|t| t == tool)));
                let health = match (on_host, service) {
                    (None, _) | (Some(_), None) => "unknown",
                    (Some(_), Some((_, s))) if s.up => "up",
                    _ => "down",
                };
                let last_used = self.nodes.values().filter_map(|n| n.tools.get(tool).and_then(|u| u.last_used)).max();
                json!({
                    "tool": tool,
                    "host": host,
                    "service": service.map(|(name, _)| name),
                    "health": health,
                    "since": service.and_then(|(_, s)| s.since),
                    "last_response": on_host.and_then(|n| n.tools.get(tool)).and_then(|u| u.last_ok),
                    "last_used": last_used,
                })
            })
            .collect();
        json!({"rev": self.rev, "services": rows})
    }

    /// The mesh as the board draws it: each node's last reported catalogue, and each node `seen`,
    /// the roster host's own catalogue, holds that never reported, both with public verbs only. A
    /// silent node keeps its catalogue with `connected` false. With them, the calls between
    /// plugins, by caller and callee tool, and the faces each node reaches.
    pub fn mesh_view(&self, seen: &Value) -> Value {
        let seen_nodes = seen.get("nodes").and_then(Value::as_object);
        let mut nodes: BTreeMap<String, Value> = BTreeMap::new();
        for (name, n) in &self.nodes {
            let Some(mut cat) = n.catalogue.clone() else { continue };
            let linked = seen_nodes.and_then(|s| s.get(name)).and_then(|c| c["connected"].as_bool()).unwrap_or(true);
            cat["node"] = json!(name);
            cat["connected"] = json!(n.down.is_none() && linked);
            nodes.insert(name.clone(), public_only(cat));
        }
        for (name, cat) in seen_nodes.into_iter().flatten() {
            nodes.entry(name.clone()).or_insert_with(|| public_only(cat.clone()));
        }
        let mut calls: BTreeMap<(&str, &str, &str), u64> = BTreeMap::new();
        for (node, n) in &self.nodes {
            for (caller, made) in &n.calls {
                for (tool_verb, k) in made {
                    let tool = tool_verb.split_once(' ').map_or(tool_verb.as_str(), |(t, _)| t);
                    *calls.entry((node, caller, tool)).or_default() += k;
                }
            }
        }
        let calls: Vec<Value> = calls.into_iter().map(|((node, caller, tool), n)| json!({"node": node, "caller": caller, "tool": tool, "n": n})).collect();
        let faces: Vec<Value> = self
            .nodes
            .iter()
            .flat_map(|(node, n)| n.tools.iter().filter(|(_, u)| u.listed).filter_map(move |(t, u)| Some(json!({"node": node, "tool": t, "host": u.host.as_ref()?}))))
            .collect();
        json!({"nodes": nodes.into_values().collect::<Vec<_>>(), "calls": calls, "faces": faces})
    }

    /// The connections of `node`. A node cannot tell a broken connection from a machine that is
    /// off, and this roster can: nothing has come from that machine.
    pub fn links_view(&self, node: &str) -> Vec<LinkRow> {
        let mut links = self.nodes.get(node).map(|n| n.links.clone()).unwrap_or_default();
        for l in links.iter_mut().filter(|l| l.state == "down") {
            if self.nodes.get(&l.to).is_some_and(|to| to.down.is_some()) {
                (l.state, l.detail) = ("off".into(), Some(format!("{} is silent", l.to)));
            }
        }
        links
    }

    pub fn seats_view(&self) -> Value {
        json!({"rev": self.rev, "seats": self.seats.values().collect::<Vec<_>>()})
    }
}

/// A node's catalogue as the vault and other nodes may see it: only public verbs, and no build's
/// socket path, which names a file on its own node only.
pub fn public_only(mut cat: Value) -> Value {
    for e in cat["entries"].as_array_mut().into_iter().flatten() {
        if let Some(verbs) = e["verbs"].as_array_mut() {
            verbs.retain(|v| v["level"] == "public");
        }
        for b in e["builds"].as_array_mut().into_iter().flatten() {
            if let Some(b) = b.as_object_mut() {
                b.remove("socket");
            }
        }
    }
    cat
}

/// One seat in one shape, keyed by its id. Two readers report a seat: a `channel list` seat row
/// `{kind: "seat", id, name, chat, node, level, state, occupant, link, ..}`, and a `social/seats`
/// event `{seat: "<account>/<channel>", label, state, node, level, scope, remote_control, session_id?, rc_url?, rc_live?,
/// model, effort, refresh, refresh_live?, held, paused, hold_until, ts}`, where `rc_live` answers a Remote Control flip:
/// `applied`, `none` or `failed: <why>`, and `refresh_live` a Refresh: `pending` or `kept`. `held` is
/// `outside:<sender>` or `scope`, and `hold_until` when the start breaker lets the seat start again.
fn seat_row(row: &Value) -> Option<(String, Value)> {
    let m = row.as_object()?;
    let listed = m.get("kind").and_then(Value::as_str) == Some("seat");
    let key = m.get(if listed { "id" } else { "seat" }).and_then(Value::as_str).filter(|k| !k.is_empty())?.to_string();
    let text = |k: &str| m.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
    let mut out = json!({
        "seat": key,
        "label": text("label").or_else(|| text("name")).unwrap_or_default(),
        "state": text("state").unwrap_or_else(|| "empty".into()),
        "remote_control": m.get("remote_control").and_then(Value::as_bool).unwrap_or(false),
        "node": text("node").unwrap_or_default(),
        "refresh": m.get("refresh").and_then(Value::as_bool).unwrap_or(false),
        "paused": m.get("paused").and_then(Value::as_bool).unwrap_or(false),
    });
    if let Some(until) = m.get("hold_until").and_then(Value::as_f64) {
        out["hold_until"] = json!(until);
    }
    for k in ["session_id", "rc_url", "rc_live", "model", "effort", "refresh_live", "level", "scope", "held"] {
        if let Some(v) = text(k) {
            out[k] = json!(v);
        }
    }
    if let Some(v) = text("occupant").filter(|_| listed) {
        out["session_id"] = json!(v);
    }
    if let Some(ts) = text("ts") {
        out["ts"] = json!(ts);
    }
    Some((key, out))
}

/// A time as the operator reads it: local, to the minute.
fn clock(t: Option<Ts>) -> String {
    t.map_or_else(|| "an unknown time".into(), |t| t.with_timezone(&Local).format("%H:%M").to_string())
}

fn rebooted(name: &str, n: &NodeState, back: &Back) -> String {
    format!("{name} rebooted at {} and is back. It was silent from {}.", clock(n.boot.as_ref().map(|b| b.at)), clock(back.silent_from))
}

/// The harness's revive report (`revived`, `live` and `failed`), with each session by its name.
fn revive_text(report: &Value, sessions: &BTreeMap<String, Session>) -> String {
    let name = |id: &str| sessions.get(id).filter(|s| !s.private).and_then(|s| s.name.clone()).unwrap_or_else(|| id.chars().take(8).collect());
    let ids = |k: &str| report.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let revived: Vec<String> = ids("revived").iter().filter_map(Value::as_str).map(name).collect();
    let mut text = format!("It revived {} pinned sessions", revived.len());
    if !revived.is_empty() {
        text += &format!(": {}", revived.join(", "));
    }
    text += &format!(". {} were still live.", ids("live").len());
    let failed: Vec<String> = ids("failed")
        .iter()
        .map(|f| format!("{} ({})", f.get("session_id").and_then(Value::as_str).map_or_else(|| "?".into(), name), f.get("error").and_then(Value::as_str).unwrap_or("")))
        .collect();
    if !failed.is_empty() {
        text += &format!(" {} failed: {}.", failed.len(), failed.join(", "));
    }
    text
}

/// A beat's boot. A new boot id on a node the roster knew means it rebooted.
fn set_boot(state: &mut NodeState, boot: Boot, silent_from: Option<Ts>, now: Ts, out: &mut Applied) {
    match &mut state.boot {
        Some(old) if old.id == boot.id => {
            if old.revive.is_none() && boot.revive.is_some() {
                old.revive = boot.revive;
                out.changed.insert("nodes");
            }
            return;
        }
        Some(_) => state.back.get_or_insert(Back { at: now, silent_from, rebooted: false }).rebooted = true,
        None => {}
    }
    state.boot = Some(boot);
    out.changed.insert("nodes");
}

fn live(node: &str, s: &Session, ts: Ts) -> SessionEvent {
    SessionEvent {
        event: "live",
        session_id: s.session_id.clone(),
        node: node.into(),
        ts,
        name: None,
        state: s.state.clone(),
        needs: s.needs.clone(),
        retired: false,
        private: s.private,
    }
}

/// A `state` event when `new` changed the state or needs that `old` held.
fn state_change(node: &str, old: &Session, new: &Session, ts: Ts, out: &mut Applied) {
    if (&old.state, &old.needs) != (&new.state, &new.needs) {
        out.sessions.push(SessionEvent { event: "state", ..live(node, new, ts) });
    }
}

fn gone(node: &str, s: &Session, ts: Ts) -> SessionEvent {
    SessionEvent { event: "gone", ..live(node, s, ts) }
}

fn set_plugins(state: &mut NodeState, rows: Vec<PluginRow>, out: &mut Applied) {
    if rows != state.plugins {
        state.plugins = rows;
        out.changed.insert("nodes");
    }
}

fn set_services(state: &mut NodeState, rows: Vec<ServiceRow>, now: Ts, out: &mut Applied) {
    let next: BTreeMap<String, ServiceState> = rows
        .into_iter()
        .map(|r| {
            let since = match state.services.get(&r.service) {
                Some(old) if old.up == r.up => old.since,
                _ => Some(now),
            };
            (r.service, ServiceState { plugin: r.plugin, tools: r.tools, up: r.up, since, enabled: r.enabled })
        })
        .collect();
    if next != state.services {
        state.services = next;
        out.changed.insert("services");
    }
}

fn set_tools(state: &mut NodeState, rows: Vec<ToolRow>, now: Ts, out: &mut Applied) {
    let listed: BTreeMap<String, Option<String>> = rows.into_iter().map(|r| (r.tool, r.host)).collect();
    for (tool, u) in state.tools.iter_mut() {
        if !listed.contains_key(tool) && u.listed {
            u.listed = false;
            out.changed.insert("services");
        }
    }
    for (tool, host) in listed {
        let u = state.tools.entry(tool).or_default();
        if !u.listed || u.host != host {
            out.changed.insert("services");
        }
        (u.listed, u.host, u.last_checked) = (true, host, Some(now));
    }
}

fn apply_item(state: &mut NodeState, node: &str, item: Item, silent_from: Option<Ts>, now: Ts, out: &mut Applied) {
    match item {
        Item::Hello { role, portal, sessions, services, tools, plugins } => {
            set_plugins(state, plugins, out);
            if (state.role.as_ref(), state.portal.as_ref()) != (role.as_ref(), portal.as_ref()) {
                (state.role, state.portal) = (role, portal);
                out.changed.insert("nodes");
            }
            let next: BTreeMap<String, Session> = sessions.into_iter().map(|s| (s.session_id.clone(), s)).collect();
            for (id, s) in &state.sessions {
                if !next.contains_key(id) {
                    out.sessions.push(gone(node, s, now));
                }
            }
            for (id, s) in &next {
                match state.sessions.get(id) {
                    Some(old) => state_change(node, old, s, now, out),
                    None => {
                        out.sessions.push(live(node, s, now));
                        if !s.private {
                            state.starts.entry(id.clone()).or_insert(s.started.unwrap_or(now));
                        }
                    }
                }
            }
            if next != state.sessions {
                state.sessions = next;
                out.changed.insert("sessions");
            }
            set_services(state, services, now, out);
            set_tools(state, tools, now, out);
        }
        Item::Session { event, mut session, ts } => {
            let ts = ts.unwrap_or(now);
            match event.as_str() {
                "stopped" => {
                    if let Some(s) = state.sessions.remove(&session.session_id) {
                        out.sessions.push(SessionEvent { retired: session.retired, ..gone(node, &s, ts) });
                        out.changed.insert("sessions");
                    }
                }
                "started" | "remote_control" | "renamed" | "state" | "private" => {
                    let old = state.sessions.get(&session.session_id).cloned();
                    if let Some(old) = &old {
                        // An update event names only what changed; the rest stays as it was.
                        session.name = session.name.or_else(|| old.name.clone());
                        session.project = session.project.or_else(|| old.project.clone());
                        session.scope = session.scope.or_else(|| old.scope.clone());
                        session.kind = session.kind.or_else(|| old.kind.clone());
                        session.pool = session.pool.or_else(|| old.pool.clone());
                        session.open = session.open.or_else(|| old.open.clone());
                        session.started = session.started.or(old.started);
                        if event != "private" {
                            session.private |= old.private;
                        }
                        if session.state.is_none() {
                            (session.state, session.needs) = (old.state.clone(), old.needs.clone());
                        }
                        if event != "remote_control" {
                            session.link = session.link.or_else(|| old.link.clone());
                            session.remote_control = session.remote_control || old.remote_control;
                        }
                        if event == "renamed" && session.name.is_some() && session.name != old.name {
                            out.sessions.push(SessionEvent { event: "renamed", name: session.name.clone(), ..live(node, &session, ts) });
                        }
                        state_change(node, old, &session, ts, out);
                    } else {
                        session.started = session.started.or(Some(ts));
                        out.sessions.push(live(node, &session, ts));
                        if !session.private {
                            state.starts.entry(session.session_id.clone()).or_insert(session.started.unwrap_or(ts));
                        }
                    }
                    if old.as_ref() != Some(&session) {
                        state.sessions.insert(session.session_id.clone(), session);
                        out.changed.insert("sessions");
                    }
                }
                _ => {}
            }
        }
        Item::Service { service, plugin, up, ts } => {
            // A service the node has not listed stays out: only its listing says whether its plugin is private.
            let Some(s) = state.services.get_mut(&service) else { return };
            if s.up != up || s.since.is_none() {
                (s.up, s.since) = (up, Some(ts.unwrap_or(now)));
                out.changed.insert("services");
            }
            if plugin.is_some() {
                s.plugin = plugin;
            }
        }
        Item::Usage { tool, last_used, last_ok } => {
            let u = state.tools.entry(tool).or_default();
            let (used, ok) = (newest(u.last_used, last_used), newest(u.last_ok, last_ok));
            if (used, ok) != (u.last_used, u.last_ok) {
                (u.last_used, u.last_ok) = (used, ok);
                out.changed.insert("usage");
            }
        }
        Item::Tools { services, tools, plugins } => {
            set_plugins(state, plugins, out);
            set_services(state, services, now, out);
            set_tools(state, tools, now, out);
        }
        Item::Boot(boot) => set_boot(state, boot, silent_from, now, out),
        Item::Unknown => {}
        Item::Providers { rows } => {
            if rows != state.providers {
                state.providers = rows;
                out.changed.insert("nodes");
            }
        }
        Item::Links { rows } => {
            // Each check has a new time, which alone is no change to save and publish.
            let states = |rows: &[LinkRow]| rows.iter().map(|l| LinkRow { checked_at: 0, ..l.clone() }).collect::<Vec<_>>();
            if states(&rows) != states(&state.links) {
                out.changed.insert("nodes");
            }
            state.links = rows;
        }
        Item::Backups { rows } => {
            if rows != state.backups {
                state.backups = rows;
                out.changed.insert("nodes");
            }
        }
        Item::Harnesses { rows } => {
            if rows != state.harnesses {
                state.harnesses = rows;
                out.changed.insert("nodes");
            }
        }
        Item::Mesh { catalogue, calls } if catalogue.is_object() => {
            if (state.catalogue.as_ref(), &state.calls) != (Some(&catalogue), &calls) {
                (state.catalogue, state.calls) = (Some(catalogue), calls);
                out.changed.insert("mesh");
            }
        }
        Item::Mesh { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Ts {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn sess(id: &str) -> Session {
        Session { session_id: id.into(), name: Some(format!("{id}-name")), link: Some(format!("https://claude.ai/code/{id}")), ..Session::default() }
    }

    fn hello(sessions: Vec<Session>) -> Item {
        Item::Hello {
            role: Some("home".into()),
            portal: Some("https://mizar:8443".into()),
            sessions,
            services: vec![ServiceRow { service: "social".into(), plugin: Some("social".into()), tools: vec!["social".into()], up: true, enabled: Some(true) }],
            tools: vec![ToolRow { tool: "journal".into(), host: None }, ToolRow { tool: "social".into(), host: Some("alcor".into()) }],
            plugins: vec![],
        }
    }

    #[test]
    fn a_warm_session_is_not_listed_and_a_claimed_one_is() {
        let mut r = Roster::default();
        let now = t("2026-01-01T00:00:00Z");
        let pooled = |id: &str, pool: &str| Session { session_id: id.into(), pool: Some(pool.into()), ..Session::default() };
        r.apply("n", vec![hello(vec![pooled("w", "spare"), pooled("c", "claimed")])], now);
        let v = r.nodes_view(None, false, now);
        assert_eq!(v["nodes"][0]["sessions"].as_array().unwrap().iter().map(|s| s["session_id"].as_str().unwrap()).collect::<Vec<_>>(), ["c"]);
        assert_eq!(v["nodes"][0]["services"][0]["enabled"], true);
    }

    #[test]
    fn hello_then_start_and_stop_change_the_roster_and_name_each_session() {
        let mut r = Roster::default();
        let now = t("2026-11-07T10:00:00Z");
        let a = r.apply("mizar", vec![hello(vec![sess("a1")])], now);
        assert_eq!(a.sessions.iter().map(|e| (e.event, e.session_id.as_str())).collect::<Vec<_>>(), [("live", "a1")]);
        assert!(a.changed.contains("nodes") && a.changed.contains("sessions"));

        let started = Item::Session { event: "started".into(), session: sess("b2"), ts: Some(now) };
        let a = r.apply("mizar", vec![started], now);
        assert_eq!((a.sessions[0].event, a.sessions[0].session_id.as_str()), ("live", "b2"));
        assert_eq!(r.nodes["mizar"].sessions.len(), 2);

        let stopped = Item::Session { event: "stopped".into(), session: Session { session_id: "a1".into(), ..Session::default() }, ts: Some(now) };
        let a = r.apply("mizar", vec![stopped.clone()], now);
        assert_eq!((a.sessions[0].event, a.sessions[0].session_id.as_str()), ("gone", "a1"));
        assert_eq!(r.nodes["mizar"].sessions.keys().collect::<Vec<_>>(), ["b2"]);
        // A second stop of the same session changes nothing.
        let rev = r.rev;
        let a = r.apply("mizar", vec![stopped], now);
        assert!(a.sessions.is_empty() && !a.changed.contains("sessions") && r.rev == rev);
    }

    /// The board reads both from `telemetry nodes`: a node's harness report, and each session's `open`.
    #[test]
    fn the_nodes_view_carries_the_harness_report_and_how_to_open_a_session() {
        let mut r = Roster::default();
        let now = t("2026-11-07T10:00:00Z");
        let open = json!({"kind": "command", "value": "cxh attach cx1"});
        r.apply("mizar", vec![hello(vec![Session { open: Some(open.clone()), ..sess("cx1") }, sess("cc1")])], now);
        assert!(r.nodes_view(None, false, now)["nodes"][0].get("harnesses").is_none(), "a node that sent no report has no key");

        let rows = vec![json!({"harness": "harness-cx", "platform": "cx", "models": [{"id": "gpt-x"}], "allowance": [{"service": "cx"}]})];
        r.apply("mizar", vec![Item::Harnesses { rows: rows.clone() }], now);
        let renamed = Item::Session { event: "renamed".into(), session: Session { name: Some("new".into()), ..sess("cx1") }, ts: Some(now) };
        r.apply("mizar", vec![renamed], now);
        let view = r.nodes_view(None, false, now);
        let sessions = view["nodes"][0]["sessions"].as_array().unwrap();
        assert_eq!(view["nodes"][0]["harnesses"], json!(rows));
        assert_eq!(sessions.iter().find(|s| s["session_id"] == "cx1").unwrap()["open"], open, "a rename keeps it");
        assert!(sessions.iter().find(|s| s["session_id"] == "cc1").unwrap().get("open").is_none());
    }

    #[test]
    fn a_rename_is_a_session_event_only_when_the_name_changes() {
        let mut r = Roster::default();
        let now = t("2026-11-07T10:00:00Z");
        r.apply("mizar", vec![hello(vec![Session { name: Some("old".into()), ..sess("a1") }])], now);
        let renamed = Item::Session { event: "renamed".into(), session: Session { name: Some("new".into()), ..sess("a1") }, ts: Some(now) };
        let a = r.apply("mizar", vec![renamed.clone()], now);
        assert_eq!((a.sessions[0].event, a.sessions[0].name.as_deref()), ("renamed", Some("new")));
        assert!(r.apply("mizar", vec![renamed], now).sessions.is_empty());
    }

    #[test]
    fn a_state_change_is_a_session_event_and_a_retire_marks_the_gone() {
        let mut r = Roster::default();
        let now = t("2026-11-07T10:00:00Z");
        let at = |state: &str, needs: Option<&str>| Session { state: Some(state.into()), needs: needs.map(Into::into), ..sess("a1") };
        r.apply("mizar", vec![hello(vec![at("working", None)])], now);
        let event = |s: Session| Item::Session { event: "state".into(), session: s, ts: Some(now) };
        let a = r.apply("mizar", vec![event(at("blocked", Some("pick")))], now);
        assert_eq!((a.sessions[0].event, a.sessions[0].state.as_deref(), a.sessions[0].needs.as_deref()), ("state", Some("blocked"), Some("pick")));
        let renamed = Item::Session { event: "renamed".into(), session: Session { name: Some("new".into()), ..sess("a1") }, ts: Some(now) };
        let a = r.apply("mizar", vec![renamed], now);
        assert_eq!(a.sessions.iter().map(|e| e.event).collect::<Vec<_>>(), ["renamed"], "an event without a state keeps the old one");
        assert_eq!(r.nodes["mizar"].sessions["a1"].needs.as_deref(), Some("pick"));
        let a = r.apply("mizar", vec![hello(vec![at("done", None)])], now);
        assert_eq!(a.sessions.iter().map(|e| (e.event, e.state.as_deref())).collect::<Vec<_>>(), [("state", Some("done"))], "a hello carries state");
        let stopped = Item::Session { event: "stopped".into(), session: Session { session_id: "a1".into(), retired: true, ..Session::default() }, ts: Some(now) };
        let a = r.apply("mizar", vec![stopped], now);
        assert!(a.sessions[0].event == "gone" && a.sessions[0].retired);
    }

    #[test]
    fn a_fresh_hello_ends_the_sessions_it_no_longer_lists() {
        let mut r = Roster::default();
        let now = t("2026-11-07T10:00:00Z");
        r.apply("mizar", vec![hello(vec![sess("a1"), sess("a2")])], now);
        let a = r.apply("mizar", vec![hello(vec![sess("a2"), sess("a3")])], now);
        let mut got: Vec<_> = a.sessions.iter().map(|e| (e.event, e.session_id.as_str())).collect();
        got.sort();
        assert_eq!(got, [("gone", "a1"), ("live", "a3")]);

        let quiet = r.apply("mizar", vec![hello(vec![sess("a2"), sess("a3")])], now);
        assert!(quiet.changed.is_empty() && quiet.sessions.is_empty(), "a hello that changes nothing says nothing");
    }

    #[test]
    fn a_private_session_shows_only_in_the_private_view() {
        let mut r = Roster::default();
        let now = t("2026-11-07T10:00:00Z");
        let hushed = |id: &str| Session { private: true, ..sess(id) };
        let a = r.apply("mizar", vec![hello(vec![sess("a1"), hushed("p1")])], now);
        assert!(a.sessions.iter().all(|e| e.private == (e.session_id == "p1")), "each event carries its session's flag");
        let ids = |r: &Roster, private: bool| -> Vec<String> {
            let v = r.nodes_view(None, private, now);
            v["nodes"][0]["sessions"].as_array().unwrap().iter().map(|s| s["session_id"].as_str().unwrap().to_string()).collect()
        };
        assert_eq!(ids(&r, false), ["a1"]);
        assert_eq!(ids(&r, true), ["a1", "p1"]);
        assert_eq!(r.sessions_in_window("mizar", now), 1, "a private session does not count");

        let turned = Item::Session { event: "renamed".into(), session: hushed("a1"), ts: Some(now) };
        r.apply("mizar", vec![turned], now);
        assert!(ids(&r, false).is_empty());
        assert_eq!(r.sessions_in_window("mizar", now), 0, "a session that turns private leaves the count");
    }

    #[test]
    fn usage_counts_the_sessions_of_the_last_seven_days() {
        let mut r = Roster::default();
        let day0 = t("2026-11-01T10:00:00Z");
        r.apply("mizar", vec![hello(vec![sess("old")])], day0);
        let day3 = t("2026-11-04T10:00:00Z");
        r.apply("mizar", vec![Item::Session { event: "started".into(), session: sess("mid"), ts: Some(day3) }], day3);
        r.apply("mizar", vec![Item::Session { event: "stopped".into(), session: sess("mid"), ts: Some(day3) }], day3);
        assert_eq!(r.sessions_in_window("mizar", day3), 2, "a stopped session still counts");
        let day8 = t("2026-11-09T11:00:00Z");
        assert_eq!(r.sessions_in_window("mizar", day8), 1);
        r.apply("mizar", vec![Item::Usage { tool: "journal".into(), last_used: Some(day8), last_ok: None }], day8);
        assert_eq!(r.nodes["mizar"].starts.keys().collect::<Vec<_>>(), ["mid"], "a report prunes the window");
        assert_eq!(r.nodes_view(None, false, day8)["nodes"][0]["sessions_7d"], 1);
    }

    #[test]
    fn singleton_health_last_response_and_last_use() {
        let mut r = Roster::default();
        let now = t("2026-11-07T10:00:00Z");
        r.apply("alcor", vec![hello(vec![])], now);
        r.apply("mizar", vec![hello(vec![])], now);
        let used = t("2026-11-07T10:05:00Z");
        r.apply("alcor", vec![Item::Usage { tool: "social".into(), last_used: Some(used), last_ok: Some(used) }], used);
        let later = t("2026-11-07T10:09:00Z");
        r.apply("mizar", vec![Item::Usage { tool: "social".into(), last_used: Some(later), last_ok: None }], later);
        let singles = vec![("social".to_string(), "alcor".to_string()), ("2fa".to_string(), "alcor".to_string()), ("relay".to_string(), "deneb".to_string())];
        let v = r.services_view(&singles);
        let row = &v["services"][0];
        assert_eq!((row["health"].as_str(), row["service"].as_str()), (Some("up"), Some("social")));
        assert_eq!(row["last_response"], json!(used));
        assert_eq!(row["last_used"], json!(later));
        assert_eq!(v["services"][1]["health"], "unknown", "alcor runs no service with the 2fa tool");
        assert_eq!(v["services"][2]["health"], "unknown", "deneb never reported");
        let reach = |r: &Roster, at, i: usize| r.nodes_view(Some("mizar"), false, at)["nodes"][0]["uses"][i]["reach"].clone();
        assert_eq!(reach(&r, later, 0), "untried", "mizar never called journal");
        assert_eq!(reach(&r, later, 1), "failing", "mizar's newest call failed");
        let fixed = t("2026-11-07T10:10:00Z");
        r.apply("mizar", vec![Item::Usage { tool: "social".into(), last_used: Some(fixed), last_ok: Some(fixed) }], fixed);
        assert_eq!(reach(&r, fixed, 1), "ok");

        let down = Item::Service { service: "social".into(), plugin: None, up: false, ts: Some(later) };
        let a = r.apply("alcor", vec![down], later);
        assert!(a.changed.contains("services"));
        let row = &r.services_view(&singles)["services"][0];
        assert_eq!((row["health"].as_str(), &row["since"]), (Some("down"), &json!(later)));
    }

    #[test]
    fn seats_replace_and_update_by_id() {
        let mut r = Roster::default();
        let empty = json!({"seat": "slack/C042", "label": "alice", "state": "empty", "remote_control": false, "node": "alcor", "refresh": false});
        let a = r.set_seats(std::slice::from_ref(&empty));
        assert!(a.changed.contains("seats"));
        assert!(r.set_seats(&[empty]).changed.is_empty());
        r.seat_event(&json!({"seat": "slack/C042", "label": "alice", "state": "occupied", "remote_control": true, "node": "alcor",
                             "session_id": "cc1", "rc_url": "https://claude.ai/code/s", "rc_live": "failed: busy", "ts": "2026-11-07T10:00:00Z",
                             "model": "sonnet", "effort": "low", "refresh": true, "refresh_live": "pending",
                             "held": "outside:bob", "paused": true, "hold_until": 1800000000.0}));
        let v = r.seats_view();
        assert_eq!((v["seats"].as_array().unwrap().len(), v["seats"][0]["state"].as_str()), (1, Some("occupied")), "keyed on the seat id, not the label");
        assert_eq!(v["seats"][0]["rc_live"], json!("failed: busy"), "the answer to a Remote Control flip reaches Ops");
        let row = &v["seats"][0];
        assert_eq!((&row["model"], &row["effort"], &row["refresh"], &row["refresh_live"]), (&json!("sonnet"), &json!("low"), &json!(true), &json!("pending")), "and the pick and a Refresh's answer");
        assert_eq!((&row["held"], &row["paused"], &row["hold_until"]), (&json!("outside:bob"), &json!(true), &json!(1800000000.0)), "and what holds the seat");
        assert!(r.seat_event(&json!({"state": "x", "name": "alice"})).changed.is_empty(), "a row with no seat id is ignored");

        // A `channel list` seat row lands on the same key and shape as the event for that seat.
        let mut r = Roster::default();
        let listed = json!({"kind": "seat", "id": "slack-bot/C042", "name": "alice", "chat": "slack-bot/C042", "node": "alcor",
            "level": "trusted", "scope": "seats/alice", "state": "occupied", "occupant": "cc1", "remote_control": true,
            "rc_url": "https://claude.ai/code/s", "model": "opus", "effort": "high", "refresh": false});
        let unnamed = json!({"kind": "room", "name": "r1", "link": "https://relay/r1"});
        r.set_seats(&[listed, unnamed]);
        let v = r.seats_view();
        assert_eq!(v["seats"].as_array().unwrap().len(), 1, "a row that is no seat has no seat row");
        assert_eq!(v["seats"][0], json!({"seat": "slack-bot/C042", "label": "alice", "state": "occupied", "remote_control": true, "node": "alcor",
                                         "session_id": "cc1", "rc_url": "https://claude.ai/code/s", "model": "opus", "effort": "high", "refresh": false,
                                         "level": "trusted", "scope": "seats/alice", "paused": false}));
        let ev = json!({"seat": "slack-bot/C042", "label": "alice", "state": "occupied", "remote_control": true, "node": "alcor",
                        "level": "trusted", "scope": "seats/alice",
                        "session_id": "cc1", "rc_url": "https://claude.ai/code/s", "model": "opus", "effort": "high", "refresh": false});
        assert!(r.seat_event(&ev).changed.is_empty(), "the live event parses to the row the catch-up made");
    }


    #[test]
    fn the_watch_says_once_when_a_node_goes_silent_and_once_when_it_comes_back() {
        let mut r = Roster::default();
        let start = t("2026-11-17T20:00:00Z");
        let at = |m: i64| start + Duration::minutes(m);
        r.link_back = Some(at(9));
        let boot = |id: &str, revive: Option<Value>| Item::Boot(Boot { id: id.into(), at: start, revive });
        let watched = ["altair".to_string(), "mizar".to_string()];
        r.apply("altair", vec![hello(vec![sess("a1")]), boot("b1", None)], at(0));
        r.apply("capella", vec![hello(vec![])], at(0));
        r.apply("lyra", vec![hello(vec![])], at(0));
        // lyra beats on every tick, so alcor's own link is up unless a row says otherwise.
        let tick = |r: &mut Roster, m: i64| {
            r.apply("lyra", vec![], at(m));
            r.watch("alcor", &watched, at(m))
        };
        assert!(tick(&mut r, 10).is_empty(), "silence before the roster started does not count");

        let down = tick(&mut r, 13);
        assert_eq!(down.len(), 1, "only the watched node, and once: {down:?}");
        assert!(down[0].starts_with("altair has not reported since"));
        assert!(r.nodes["capella"].down.is_some(), "an unwatched node is marked, with no message");
        assert!(tick(&mut r, 20).is_empty());

        // A link that drops and returns, with no reboot.
        r.apply("altair", vec![boot("b1", None)], at(21));
        assert!(tick(&mut r, 21).is_empty(), "the back waits for a beat");
        let back = tick(&mut r, 23);
        assert!(back.len() == 1 && back[0].contains("is back, with no reboot"), "{back:?}");

        // A reboot too quick for a down: the new boot id says it, and the revive report waits.
        r.apply("altair", vec![boot("b2", None)], at(30));
        assert!(tick(&mut r, 32).is_empty(), "the rebooted node has not reported its revive yet");
        let report = json!({"ok": false, "revived": ["a1"], "live": [], "failed": [{"session_id": "zz999999x", "error": "no transcript"}]});
        r.apply("altair", vec![boot("b2", Some(report))], at(33));
        let back = tick(&mut r, 33);
        assert_eq!(back.len(), 1);
        assert!(back[0].contains("rebooted at") && back[0].contains("revived 1 pinned sessions: a1-name"), "{back:?}");
        assert!(back[0].contains("1 failed: zz999999 (no transcript)"), "{back:?}");

        // A reboot whose harness never reports its revive.
        r.apply("altair", vec![boot("b3", None)], at(40));
        r.apply("altair", vec![boot("b3", None)], at(49));
        assert!(tick(&mut r, 50).is_empty());
        r.apply("altair", vec![boot("b3", None)], at(55));
        let back = tick(&mut r, 55);
        assert!(back.len() == 1 && back[0].contains("reported no revive"), "{back:?}");

        // alcor's own link drops: every other node falls silent at once, and nobody is down.
        r.apply("mizar", vec![hello(vec![])], at(56));
        assert!(tick(&mut r, 56).is_empty());
        assert!(r.watch("alcor", &watched, at(60)).is_empty());
        assert!(r.watch("alcor", &watched, at(70)).is_empty(), "a cut-off host says nothing");
        assert!(r.nodes["altair"].down.is_none() && r.nodes["mizar"].down.is_none());
        // The link returns. altair reports and owes no back; mizar is held a full SILENT_FOR from the return.
        assert!(tick(&mut r, 71).is_empty());
        r.apply("altair", vec![boot("b3", None)], at(72));
        assert!(tick(&mut r, 73).is_empty());
        let down = tick(&mut r, 74);
        assert!(down.len() == 1 && down[0].starts_with("mizar has not reported"), "{down:?}");
    }
}
