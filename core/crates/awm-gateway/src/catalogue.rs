//! The catalogue: what each node serves, who may call each local service, and the host's
//! policy (mesh-wire § The catalogue, § Caller proof, § Policy). The gateway writes it all to
//! files under `<AWM_DIR>/run`, which every plugin's SDK reads before it dials or admits.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;

use awm_proto::manifest::{Callee, Level};
use awm_proto::mesh::{
    self, Build, BuildState, CallEntry, CallerEntry, CallerList, Catalogue as Files, Entry, NodeCatalogue, NodeKeys, Paths, Reach, VerbEntry,
    GATEWAY_PLUGIN,
};
use awm_trust::mesh::Key;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hub::ServiceView;
use crate::loader::{CallSpec, Plugin};

/// The plugin that serves the pages to browsers: the node's portal.
pub const PORTAL_PLUGIN: &str = "auth";
/// The plugin that shows pages as exhibits. It calls only the functions that a page's `exhibit` names.
pub const EXHIBITS_PLUGIN: &str = "houston";

/// One plugin of a near node as it calls this one: its key and its declared calls.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginCalls {
    pub plugin: String,
    pub key: String,
    pub calls: Vec<CallEntry>,
}

/// What a near node tells the far node about its callers, over the edge.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PeerCallers {
    pub node: String,
    /// The near gateway's node key, which signs its faces' calls.
    pub key: String,
    pub plugins: Vec<PluginCalls>,
}

/// `<AWM_DIR>/policy.toml`: the host's level overrides and private grants.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    /// `"<tool>.<verb>"` to its level.
    pub level: BTreeMap<String, Level>,
    pub grant: Vec<Grant>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub tool: String,
    /// Absent: every verb.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verbs: Vec<String>,
    pub node: String,
    /// Absent: every plugin on the node, its gateway included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

impl Policy {
    pub fn load(paths: &Paths) -> anyhow::Result<Self> {
        match std::fs::read_to_string(paths.policy()) {
            Ok(t) => Ok(toml::from_str(&t)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, paths: &Paths) -> std::io::Result<()> {
        crate::survival::write_atomic(&paths.policy(), &toml::to_string_pretty(self).map_err(std::io::Error::other)?)
    }

    pub fn level(&self, tool: &str, verb: &str, manifest: Level) -> Level {
        self.level.get(&format!("{tool}.{verb}")).copied().unwrap_or(manifest)
    }

    /// Whether a grant names `verb` for `node`, and for `plugin` when one is given.
    fn granted(&self, tool: &str, verb: &str, node: &str, plugin: Option<&str>) -> bool {
        self.grant.iter().any(|g| {
            g.tool == tool
                && g.node == node
                && plugin.is_none_or(|p| g.plugin.as_deref().is_none_or(|q| q == p))
                && (g.verbs.is_empty() || g.verbs.iter().any(|v| v == verb))
        })
    }

    /// Whether a plugin on another node may call a verb at this level.
    pub fn admits_remote(&self, tool: &str, verb: &str, level: Level, node: &str, plugin: &str) -> bool {
        match level {
            Level::Local => false,
            Level::Public => true,
            Level::Private => self.granted(tool, verb, node, Some(plugin)),
        }
    }

    /// An emit topic's or session kind's level: its own in `[level]`, else none off this node on
    /// a tool with only local verbs, public on one whose other verbs are all public, and private
    /// on any other.
    fn stream_level(&self, e: &Entry, name: &str) -> Level {
        let off: Vec<Level> = e.verbs.iter().map(|v| v.level).filter(|l| *l != Level::Local).collect();
        let default = match () {
            _ if off.is_empty() => Level::Local,
            _ if off.iter().all(|l| *l == Level::Public) => Level::Public,
            _ => Level::Private,
        };
        self.level(&e.tool, name, default)
    }
}

#[derive(Default)]
struct Inner {
    local: NodeCatalogue,
    /// What each far node told this one it may call.
    peers: BTreeMap<String, NodeCatalogue>,
    /// Who each near node's plugins are, and what they call here.
    callers_from: BTreeMap<String, PeerCallers>,
    /// The callers this node's plugins announce over its own edges.
    announce: PeerCallers,
    /// The local plugins' keys and calls, for the caller lists.
    plugin_calls: Vec<PluginCalls>,
    /// The local services that publish no tool. One that answers its plugin's pages holds the functions
    /// that those pages may call as exhibits. A stable twin has the same name as its experimental build,
    /// so both get the same answer.
    toolless: BTreeMap<String, Option<Vec<String>>>,
    policy: Policy,
    node_keys: NodeKeys,
}

pub struct Catalogue {
    pub node: String,
    pub paths: Paths,
    pub key: Key,
    inner: RwLock<Inner>,
    /// Bumped on every change of what this node serves, so each edge re-sends its cut.
    pub changed: tokio::sync::watch::Sender<u64>,
    /// Bumped when the local callers change, so each edge re-announces them.
    pub announce_changed: tokio::sync::watch::Sender<u64>,
}

impl Catalogue {
    pub fn open(node: &str, paths: Paths) -> anyhow::Result<Self> {
        let key = Key::load_or_create(&paths.node_key())?;
        let policy = Policy::load(&paths).unwrap_or_else(|e| {
            tracing::error!("{}: {e}; no grants apply", paths.policy().display());
            Policy::default()
        });
        // The last catalogue each peer sent stands, marked down, until its edge comes up.
        let last: Files = mesh::read_json(&paths.catalogue());
        let peers = last.nodes.into_iter().filter(|(n, _)| n != node).map(|(n, c)| (n, NodeCatalogue { connected: false, ..c })).collect();
        let inner = Inner { policy, peers, ..Inner::default() };
        Ok(Self {
            node: node.to_string(),
            paths,
            key,
            inner: RwLock::new(inner),
            changed: tokio::sync::watch::channel(0).0,
            announce_changed: tokio::sync::watch::channel(0).0,
        })
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Inner> {
        self.inner.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.inner.write().unwrap_or_else(|p| p.into_inner())
    }

    /// Every node's catalogue, this node's under its own name.
    pub fn snapshot(&self) -> BTreeMap<String, NodeCatalogue> {
        let inner = self.read();
        let mut out = inner.peers.clone();
        out.insert(self.node.clone(), inner.local.clone());
        out
    }

    pub fn local(&self) -> NodeCatalogue {
        self.read().local.clone()
    }

    /// Each local plugin and its public key.
    pub fn local_plugins(&self) -> Vec<(String, String)> {
        self.read().plugin_calls.iter().map(|p| (p.plugin.clone(), p.key.clone())).collect()
    }

    /// What each far node told this one it may call.
    pub fn peers(&self) -> BTreeMap<String, NodeCatalogue> {
        self.read().peers.clone()
    }

    pub fn peer_tools(&self) -> BTreeMap<String, Vec<crate::loader::RemoteTool>> {
        crate::faces::peer_tools(&self.read().peers)
    }

    pub fn policy(&self) -> Policy {
        self.read().policy.clone()
    }

    /// Replace the policy, save it, and rewrite every file it shapes.
    pub fn set_policy(&self, policy: Policy) -> std::io::Result<()> {
        policy.save(&self.paths)?;
        self.write().policy = policy;
        self.publish(true);
        Ok(())
    }

    /// Reread `policy.toml`, as after a hand edit.
    pub fn reload_policy(&self) -> anyhow::Result<()> {
        let policy = Policy::load(&self.paths)?;
        self.write().policy = policy;
        self.publish(true);
        Ok(())
    }

    pub fn node_keys(&self) -> NodeKeys {
        self.read().node_keys.clone()
    }

    pub fn set_node_keys(&self, keys: NodeKeys) {
        let mut keys = keys;
        keys.insert(self.node.clone(), self.key.public());
        self.write().node_keys = keys;
        if let Err(e) = mesh::write_json(&self.paths.nodes(), &self.read().node_keys) {
            tracing::warn!("nodes.json not written: {e}");
        }
    }

    /// Rebuild this node's own entries from the loaded plugins and their registered services.
    pub fn refresh(&self, plugins: &[Plugin], services: &[ServiceView], published: &[(String, crate::hub::Verb)], sdk_of: &dyn Fn(&str) -> (String, Value), external: &dyn Fn(&str) -> bool) {
        let policy = self.policy();
        let mut entries = Vec::new();
        let mut plugin_calls = Vec::new();
        for p in plugins.iter().filter(|p| p.face.is_none()) {
            let key = services
                .iter()
                .find(|s| s.plugin == p.name && s.key.is_some())
                .and_then(|s| s.key.clone())
                .or_else(|| {
                    // An external plugin holds its key in its own account, so only its register names it.
                    let ours = !p.services.iter().any(|s| external(&s.name));
                    ours.then(|| Key::load_or_create(&self.paths.plugin_key(&p.name)).ok().map(|k| k.public())).flatten()
                })
                .unwrap_or_default();
            let calls: Vec<CallEntry> = p.calls.iter().map(call_entry).collect();
            plugin_calls.push(PluginCalls { plugin: p.name.clone(), key: key.clone(), calls: calls.clone() });
            for t in &p.tools {
                let Some(service) = t.services.first() else { continue };
                // A tool whose service this node never runs is a peer's: a local entry would take its calls.
                if !p.services.iter().any(|s| &s.name == service && s.enabled) {
                    continue;
                }
                let svc = services.iter().filter(|s| mesh::instance_parts(&s.name).0 == service);
                // A stable twin lists only the tools its kept build declared. With no twin, a service
                // registered as stable is the only one: a singleton the host runs from the newest binary.
                let twin = p.services.iter().find(|s| s.build == mesh::Build::Stable && &s.name == service);
                let stable_serves = twin.is_none_or(|s| s.tools.contains(&t.name));
                let builds: Vec<BuildState> = svc
                    .clone()
                    .filter(|s| s.build != mesh::Build::Stable || stable_serves)
                    .map(|s| BuildState { build: s.build, version: p.version.clone(), up: s.up(), socket: s.socket.clone() })
                    .collect();
                let (sdk, api) = sdk_of(service);
                let names = |k: &str| -> Vec<String> {
                    api.get(k).and_then(Value::as_array).into_iter().flatten()
                        .filter_map(|e| e.get("topic").or_else(|| e.get("kind")).or(Some(e)).and_then(Value::as_str).map(str::to_string))
                        .collect()
                };
                let mut verbs: Vec<VerbEntry> = t
                    .decl
                    .levels()
                    .map(|(v, lvl)| VerbEntry {
                        name: v.to_string(),
                        level: policy.level(&t.name, v, lvl),
                        user: false,
                        of: None,
                        files: t.decl.verb.get(v).map(|d| d.files.clone()).unwrap_or_default(),
                        identity: t.decl.verb.get(v).is_some_and(|d| d.identity),
                        spec: Value::Null,
                    })
                    .collect();
                for u in t.decl.user_verbs() {
                    let level = verbs.iter().find(|v| v.name == u.of).map(|v| v.level).unwrap_or_default();
                    let spec = published
                        .iter()
                        .find(|(_, v)| v.tool == t.name && v.verb == u.of)
                        .map(|(_, v)| crate::faces::user_spec(&t.decl, &u, &v.spec))
                        .unwrap_or_default();
                    match verbs.iter_mut().find(|v| v.name == u.name) {
                        Some(v) => {
                            v.user = true;
                            v.spec = spec;
                        }
                        None => {
                            let d = t.decl.verb.get(u.of);
                            let (files, identity) = (d.map(|d| d.files.clone()).unwrap_or_default(), d.is_some_and(|d| d.identity));
                            verbs.push(VerbEntry { name: u.name.to_string(), level, user: true, of: Some(u.of.to_string()), files, identity, spec })
                        }
                    }
                }
                entries.push(Entry {
                    tool: t.name.clone(),
                    major: t.major,
                    plugin: p.name.clone(),
                    service: service.clone(),
                    sdk,
                    manifest_hash: crate::lifecycle::manifest_hash(&p.dir),
                    implements: t.implements.iter().map(|(c, m)| format!("{c}@{m}")).collect(),
                    key: key.clone(),
                    verbs,
                    calls: calls.clone(),
                    emits: names("emitters"),
                    sessions: names("sessions"),
                    node_arg: t.decl.node,
                    builds,
                });
            }
        }
        let toolless = plugins
            .iter()
            .flat_map(|p| p.services.iter().filter(|s| s.enabled && s.tools.is_empty()).map(|s| (s.name.clone(), p.page_service().filter(|ps| ps.name == s.name).map(|_| p.pages.iter().flat_map(|pg| pg.exhibit.iter().flatten().cloned()).collect()))))
            .collect();
        let local = NodeCatalogue { node: self.node.clone(), connected: true, key: self.key.public(), entries };
        // The gateway announces the service verbs its own verbs call, so each host admits it.
        let gateway = PluginCalls { plugin: GATEWAY_PLUGIN.into(), key: self.key.public(), calls: crate::native::backend_calls() };
        let plugins = plugin_calls.iter().cloned().chain([gateway]).collect();
        let announce = PeerCallers { node: self.node.clone(), key: self.key.public(), plugins };
        let (served, callers) = {
            let mut inner = self.write();
            let served = inner.local != local;
            let callers = inner.announce != announce || inner.toolless != toolless;
            inner.toolless = toolless;
            inner.local = local;
            inner.plugin_calls = plugin_calls;
            inner.announce = announce;
            (served, callers)
        };
        if callers {
            self.announce_changed.send_modify(|n| *n += 1);
        }
        if served || callers {
            self.publish(served);
        }
    }

    /// What this node tells its far nodes about its callers.
    pub fn announcement(&self) -> PeerCallers {
        self.read().announce.clone()
    }

    /// A far node's catalogue arrived over the edge, whole. True when the tools it holds changed.
    pub fn set_peer(&self, node: &str, mut cat: NodeCatalogue) -> bool {
        cat.node = node.to_string();
        cat.connected = true;
        for e in &mut cat.entries {
            e.builds.iter_mut().for_each(|b| b.socket = None);
        }
        let before = self.write().peers.insert(node.to_string(), cat.clone());
        let tools = |c: &NodeCatalogue| c.entries.iter().map(|e| (e.tool.clone(), e.manifest_hash.clone())).collect::<Vec<_>>();
        if before.as_ref() != Some(&cat) {
            self.write_catalogue();
        }
        before.is_none_or(|b| tools(&b) != tools(&cat))
    }

    /// Forget every far node but `peers`, the nodes this one dials.
    pub fn retain_peers(&self, peers: &[String]) {
        self.write().peers.retain(|n, _| peers.contains(n));
    }

    /// The edge to a far node dropped: keep its entries for the `node` enum, marked down.
    pub fn peer_down(&self, node: &str) {
        let changed = self.write().peers.get_mut(node).is_some_and(|c| std::mem::replace(&mut c.connected, false));
        if changed {
            self.write_catalogue();
        }
    }

    /// A near node's callers arrived over the edge.
    pub fn set_callers(&self, from: PeerCallers) {
        let node = from.node.clone();
        let changed = self.write().callers_from.insert(node, from.clone()).as_ref() != Some(&from);
        if changed {
            self.write_callers();
        }
    }

    /// The catalogue this node sends `near`: what `near` may call, with no socket paths.
    pub fn cut_for(&self, near: &str) -> NodeCatalogue {
        let inner = self.read();
        let mut cut = inner.local.clone();
        for e in &mut cut.entries {
            e.builds.iter_mut().for_each(|b| b.socket = None);
            let tool = e.tool.clone();
            // A verb any plugin on `near` may call is in its cut.
            e.verbs.retain(|v| match v.level {
                Level::Local => false,
                Level::Public => true,
                Level::Private => inner.policy.granted(&tool, v.of.as_deref().unwrap_or(&v.name), near, None),
            });
        }
        cut.entries.retain(|e| !e.verbs.is_empty());
        cut
    }

    /// Write every file: the catalogue, each caller list and the node keys.
    fn publish(&self, served: bool) {
        self.write_catalogue();
        self.write_callers();
        if served {
            self.changed.send_modify(|n| *n += 1);
        }
    }

    /// `catalogue.json` as this node writes it.
    pub fn files(&self) -> Files {
        Files { node: self.node.clone(), nodes: self.snapshot() }
    }

    fn write_catalogue(&self) {
        if let Err(e) = mesh::write_json(&self.paths.catalogue(), &self.files()) {
            tracing::warn!("catalogue.json not written: {e}");
        }
    }

    fn write_callers(&self) {
        let lists = self.caller_lists();
        let dir = self.paths.run().join("callers");
        let keep: BTreeSet<String> = lists.iter().map(|l| format!("{}.json", l.service)).collect();
        for list in &lists {
            if let Err(e) = mesh::write_json(&self.paths.callers(&list.service), list) {
                tracing::warn!("callers for {} not written: {e}", list.service);
            }
        }
        for gone in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = gone.file_name().to_string_lossy().into_owned();
            if name.ends_with(".json") && !keep.contains(&name) {
                let _ = std::fs::remove_file(gone.path());
            }
        }
    }

    /// Each local service's caller list (mesh-wire § Caller proof).
    pub fn caller_lists(&self) -> Vec<CallerList> {
        let inner = self.read();
        let mut lists: BTreeMap<String, CallerList> = BTreeMap::new();
        let all = vec!["*".to_string()];
        let own = |service: &str| CallerList {
            service: service.into(),
            callers: vec![CallerEntry {
                node: self.node.clone(),
                plugin: GATEWAY_PLUGIN.into(),
                key: self.key.public(),
                verbs: all.clone(),
                user: all.clone(),
                emits: all.clone(),
                sessions: all.clone(),
            }],
            ..CallerList::default()
        };
        // The portal serves each page and calls the service that answers it.
        let caller = |plugin: &str, verbs: &[String], sessions: &[String]| {
            let p = inner.plugin_calls.iter().find(|p| p.plugin == plugin)?;
            Some(CallerEntry { node: self.node.clone(), plugin: p.plugin.clone(), key: p.key.clone(), verbs: verbs.to_vec(), sessions: sessions.to_vec(), ..CallerEntry::default() })
        };
        for (s, exhibited) in &inner.toolless {
            let mut list = own(s);
            if let Some(functions) = exhibited {
                list.callers.extend(caller(PORTAL_PLUGIN, &all, &all));
                list.callers.extend(caller(EXHIBITS_PLUGIN, functions, &[]).filter(|c| !c.verbs.is_empty()));
            }
            lists.insert(s.clone(), list);
        }
        for e in &inner.local.entries {
            let list = lists.entry(e.service.clone()).or_insert_with(|| own(&e.service));
            let policy = &inner.policy;
            // The streams of `names` that `node`/`plugin` may open from another node.
            let streams = |names: &[String], have: &[String], node: &str, plugin: &str| -> Vec<String> {
                let names = if names.iter().any(|n| n == "*") { have } else { names };
                names.iter().filter(|t| policy.admits_remote(&e.tool, t, policy.stream_level(e, t), node, plugin)).cloned().collect()
            };
            let grant = |node: &str, plugin: &str, key: &str, calls: &[CallEntry], remote: bool| -> Option<CallerEntry> {
                let mut entry = CallerEntry { node: node.into(), plugin: plugin.into(), key: key.into(), ..CallerEntry::default() };
                for c in calls.iter().filter(|c| calls_entry(c, e)) {
                    for v in &c.verbs {
                        let Some(found) = e.verb(v) else { continue };
                        if remote && !policy.admits_remote(&e.tool, found.of.as_deref().unwrap_or(v), found.level, node, plugin) {
                            continue;
                        }
                        if found.is_service() {
                            entry.verbs.push(v.clone());
                        }
                        if found.user {
                            entry.user.push(v.clone());
                        }
                    }
                    if remote {
                        entry.emits.extend(streams(&c.emits, &e.emits, node, plugin));
                        entry.sessions.extend(streams(&c.sessions, &e.sessions, node, plugin));
                    } else {
                        entry.emits.extend(c.emits.iter().cloned());
                        entry.sessions.extend(c.sessions.iter().cloned());
                    }
                }
                for l in [&mut entry.verbs, &mut entry.user, &mut entry.emits, &mut entry.sessions] {
                    l.sort();
                    l.dedup();
                }
                let empty = entry.verbs.is_empty() && entry.user.is_empty() && entry.emits.is_empty() && entry.sessions.is_empty();
                (!empty).then_some(entry)
            };
            for p in &inner.plugin_calls {
                list.callers.extend(grant(&self.node, &p.plugin, &p.key, &p.calls, false));
            }
            for near in inner.callers_from.values() {
                let mut gateway = None;
                for p in &near.plugins {
                    if p.plugin == GATEWAY_PLUGIN {
                        gateway = grant(&near.node, GATEWAY_PLUGIN, &near.key, &p.calls, true);
                        continue;
                    }
                    let mut calls = p.calls.clone();
                    // A node tool's own plugin relays a call that names this node.
                    if e.node_arg && p.plugin == e.plugin {
                        let verbs = e.verbs.iter().map(|v| v.name.clone()).collect();
                        calls.push(CallEntry { tool: Some(e.tool.clone()), verbs, ..CallEntry::default() });
                    }
                    list.callers.extend(grant(&near.node, &p.plugin, &p.key, &calls, true));
                }
                // The near gateway serves faces: every user verb this node lets it call, and the
                // streams it may open, which a backend with no user verbs still serves. It also
                // calls the service verbs it announced, in one entry.
                let mut entry = gateway.unwrap_or_else(|| CallerEntry { node: near.node.clone(), plugin: GATEWAY_PLUGIN.into(), key: near.key.clone(), ..CallerEntry::default() });
                entry.user = e
                    .verbs
                    .iter()
                    .filter(|v| v.user && policy.admits_remote(&e.tool, v.of.as_deref().unwrap_or(&v.name), v.level, &near.node, GATEWAY_PLUGIN))
                    .map(|v| v.name.clone())
                    .collect();
                entry.emits.extend(streams(&all, &e.emits, &near.node, GATEWAY_PLUGIN));
                entry.sessions.extend(streams(&all, &e.sessions, &near.node, GATEWAY_PLUGIN));
                for l in [&mut entry.emits, &mut entry.sessions] {
                    l.sort();
                    l.dedup();
                }
                if !(entry.verbs.is_empty() && entry.user.is_empty() && entry.emits.is_empty() && entry.sessions.is_empty()) {
                    list.callers.push(entry);
                }
            }
            // A relay reaches what its origin node may call directly: public verbs from any node,
            // and the private verbs a grant names for that node.
            if e.node_arg {
                let reach = |node: &str| -> Reach {
                    let admitted = |v: &&VerbEntry| match node {
                        "*" => v.level == Level::Public,
                        n => v.level == Level::Private && policy.granted(&e.tool, v.of.as_deref().unwrap_or(&v.name), n, None),
                    };
                    let verbs: Vec<_> = e.verbs.iter().filter(admitted).collect();
                    let names = |user: bool| verbs.iter().filter(|v| if user { v.user } else { v.is_service() }).map(|v| v.name.clone()).collect();
                    Reach { node: node.into(), verbs: names(false), user: names(true) }
                };
                let nodes: BTreeSet<&str> = policy.grant.iter().filter(|g| g.tool == e.tool).map(|g| g.node.as_str()).collect();
                list.relayed.extend(std::iter::once("*").chain(nodes).map(reach).filter(|r| !r.verbs.is_empty() || !r.user.is_empty()));
            }
        }
        lists.into_values().collect()
    }
}

fn call_entry(c: &CallSpec) -> CallEntry {
    let (tool, contract) = match &c.target {
        Callee::Tool { name, .. } => (Some(name.clone()), None),
        Callee::Contract { name, major } => (None, Some(format!("{name}@{major}"))),
    };
    CallEntry { tool, contract, verbs: c.verbs.clone(), emits: c.emits.clone(), sessions: c.sessions.clone(), soft: c.soft }
}

/// Whether a declared call names this entry: its tool, or a contract it implements.
fn calls_entry(c: &CallEntry, e: &Entry) -> bool {
    c.tool.as_deref() == Some(e.tool.as_str()) || c.contract.as_ref().is_some_and(|k| e.implements.contains(k))
}

impl ServiceView {
    fn up(&self) -> bool {
        self.status == crate::hub::Status::Ready && self.socket.is_some()
    }
}

/// The build a service registered as, stable when it named none.
pub fn build_of(raw: Option<&str>) -> Build {
    raw.and_then(Build::parse).unwrap_or(Build::Stable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A node whose `journal` serves a public `get`, a private `put` and a local `drop`, with a
    /// user verb `read` of `get`, and whose `scope` tool takes the `node` argument.
    fn catalogue(dir: &std::path::Path) -> Catalogue {
        let cat = Catalogue::open("here", Paths::new(dir)).unwrap();
        let entries = json!([
            {"tool": "journal", "plugin": "journal", "service": "journal", "builds": [], "emits": ["posts"], "sessions": ["tail"],
             "verbs": [{"name": "get", "level": "public"}, {"name": "put", "level": "private"},
                       {"name": "drop", "level": "local"}, {"name": "read", "level": "public", "user": true, "of": "get"}]},
            {"tool": "proxy", "plugin": "proxy", "service": "proxy", "builds": [], "sessions": ["http"],
             "verbs": [{"name": "health", "level": "private"}]},
            {"tool": "scope", "plugin": "scopes", "service": "scopes", "builds": [], "node_arg": true,
             "verbs": [{"name": "search", "level": "public"}, {"name": "pin", "level": "private"}, {"name": "wipe", "level": "local"}]},
        ]);
        let mut inner = cat.write();
        inner.local = NodeCatalogue { node: "here".into(), connected: true, key: String::new(), entries: serde_json::from_value(entries).unwrap() };
        let calls = json!([{"tool": "journal", "verbs": ["get", "put", "drop"]}]);
        inner.plugin_calls = vec![PluginCalls { plugin: "board".into(), key: "kb".into(), calls: serde_json::from_value(calls.clone()).unwrap() }];
        let far = |plugin: &str, calls: Value| PluginCalls { plugin: plugin.into(), key: format!("k-{plugin}"), calls: serde_json::from_value(calls).unwrap() };
        inner.callers_from.insert(
            "far".into(),
            PeerCallers { node: "far".into(), key: "kfar".into(), plugins: vec![far("board", calls), far("scopes", json!([]))] },
        );
        drop(inner);
        cat
    }

    fn entry<'a>(lists: &'a [CallerList], service: &str, node: &str, plugin: &str) -> Option<&'a CallerEntry> {
        lists.iter().find(|l| l.service == service)?.callers.iter().find(|c| c.node == node && c.plugin == plugin)
    }

    #[test]
    fn a_page_service_admits_the_portal_and_houston_only_for_what_an_exhibit_names() {
        let dir = tempfile::tempdir().unwrap();
        let cat = catalogue(dir.path());
        {
            let mut inner = cat.write();
            for plugin in [PORTAL_PLUGIN, EXHIBITS_PLUGIN] {
                inner.plugin_calls.push(PluginCalls { plugin: plugin.into(), key: "k".into(), calls: vec![] });
            }
            inner.toolless = [("shown", Some(vec!["state".to_string()])), ("page", Some(vec![])), ("bare", None)].map(|(s, f)| (s.to_string(), f)).into();
        }
        let lists = cat.caller_lists();
        let verbs = |service: &str, plugin: &str| entry(&lists, service, "here", plugin).map(|c| c.verbs.clone());
        assert_eq!(["shown", "page", "bare"].map(|s| verbs(s, PORTAL_PLUGIN)), [Some(vec!["*".into()]), Some(vec!["*".into()]), None]);
        assert_eq!(["shown", "page", "bare"].map(|s| verbs(s, EXHIBITS_PLUGIN)), [Some(vec!["state".into()]), None, None]);
    }

    #[test]
    fn caller_lists_admit_by_level_grant_and_node_relay() {
        let dir = tempfile::tempdir().unwrap();
        let cat = catalogue(dir.path());
        let lists = cat.caller_lists();
        let local = entry(&lists, "journal", "here", "board").unwrap();
        assert_eq!(local.verbs, ["drop", "get", "put"], "a local caller reaches every level");
        let remote = entry(&lists, "journal", "far", "board").unwrap();
        assert_eq!(remote.verbs, ["get"], "a peer reaches public verbs only, until granted");
        let face = entry(&lists, "journal", "far", GATEWAY_PLUGIN).unwrap();
        assert_eq!((face.user.clone(), face.verbs.is_empty()), (vec!["read".to_string()], true), "the near gateway calls user verbs");
        assert!(face.emits.is_empty() && face.sessions.is_empty(), "a tool with a private verb keeps its streams private");
        assert_eq!(entry(&lists, "journal", "here", GATEWAY_PLUGIN).unwrap().verbs, ["*"]);
        let relay = entry(&lists, "scopes", "far", "scopes").unwrap();
        assert_eq!(relay.verbs, ["search"], "a node tool's own plugin relays, at the levels a peer gets");
        let relayed = &lists.iter().find(|l| l.service == "scopes").unwrap().relayed;
        assert_eq!(relayed.iter().map(|r| (r.node.as_str(), r.verbs.clone())).collect::<Vec<_>>(), [("*", vec!["search".to_string()])], "a relay from any node reaches public verbs");
        assert!(entry(&lists, "journal", "far", "scopes").is_none());

        cat.set_policy(Policy { grant: vec![Grant { tool: "journal".into(), verbs: vec!["put".into()], node: "far".into(), plugin: None }], ..Policy::default() }).unwrap();
        let lists = cat.caller_lists();
        assert_eq!(entry(&lists, "journal", "far", "board").unwrap().verbs, ["get", "put"], "a grant opens a private verb");
        let cut = cat.cut_for("far");
        let journal = cut.entries.iter().find(|e| e.tool == "journal").unwrap();
        let names: Vec<&str> = journal.verbs.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["get", "put", "read"], "the cut holds public and granted verbs");
        assert!(cut.entries.iter().all(|e| e.builds.iter().all(|b| b.socket.is_none())), "a cut carries no socket");

        let grant = |tool: &str, verbs: &[&str], node: &str| Grant { tool: tool.into(), verbs: verbs.iter().map(|v| v.to_string()).collect(), node: node.into(), plugin: None };
        assert!(entry(&cat.caller_lists(), "proxy", "far", GATEWAY_PLUGIN).is_none(), "a private backend's streams stay closed");
        cat.set_policy(Policy { grant: vec![grant("journal", &["read", "posts"], "far"), grant("scope", &["pin"], "elsewhere"), grant("proxy", &[], "far")], ..Policy::default() }).unwrap();
        let lists = cat.caller_lists();
        let face = entry(&lists, "journal", "far", GATEWAY_PLUGIN).unwrap();
        assert_eq!((face.emits.clone(), face.sessions.is_empty()), (vec!["posts".to_string()], true), "a grant names the streams it opens");
        let backend = entry(&lists, "proxy", "far", GATEWAY_PLUGIN).unwrap();
        assert_eq!((backend.user.is_empty(), backend.sessions.clone()), (true, vec!["http".to_string()]), "a backend with no user verbs still opens its granted sessions");
        let relayed = &lists.iter().find(|l| l.service == "scopes").unwrap().relayed;
        assert_eq!(relayed[1], Reach { node: "elsewhere".into(), verbs: vec!["pin".into()], user: vec![] }, "a granted node's relay reaches its private verbs");
    }

    #[test]
    fn a_near_gateway_calls_the_service_verbs_it_announces_at_their_levels() {
        let dir = tempfile::tempdir().unwrap();
        let cat = catalogue(dir.path());
        let calls = serde_json::from_value(json!([{"tool": "journal", "verbs": ["get", "drop"]}])).unwrap();
        cat.write().callers_from.get_mut("far").unwrap().plugins.push(PluginCalls { plugin: GATEWAY_PLUGIN.into(), key: "forged".into(), calls });
        let lists = cat.caller_lists();
        let journal = &lists.iter().find(|l| l.service == "journal").unwrap().callers;
        let gateways: Vec<&CallerEntry> = journal.iter().filter(|c| c.node == "far" && c.plugin == GATEWAY_PLUGIN).collect();
        assert_eq!(gateways.len(), 1, "one entry holds the faces and the announced calls");
        assert_eq!((gateways[0].verbs.clone(), gateways[0].user.clone(), gateways[0].key.as_str()), (vec!["get".to_string()], vec!["read".to_string()], "kfar"),
                   "a local verb stays local, and the entry takes the near node's key");
    }
}
