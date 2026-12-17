//! Gateway state and the catalog: which tools exist, how they describe themselves, and dispatch.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use awm_proto::mesh::{CallBody, Face, GATEWAY_PLUGIN};
use awm_proto::{native, CallContext, Caller, Lane, Surface, UsageEvent};
use awm_sight::Sight;
use awm_trust::edges::EdgeList;
use serde_json::{json, Value};

use crate::config::Config;
use crate::hub::{CallError, Hub, Verb};
use crate::install::Home;
use crate::isolated::{Holder, TokenCache};
use crate::loader::{self, LoadResult, Owner, RemoteTool};
use crate::native::is_native;
use crate::pick::Pick;
use crate::peer::{EdgeOpener, NoEdges};
use crate::supervisor::Supervisor;
use crate::usage::UsageStore;

pub const DESCRIBE: &str = "describe";
const DEFAULT_CALL_TIMEOUT_S: f64 = 120.0;
/// Where the workspace keeps each core plugin's pin (plugin-contract § Runtime).
const PLUGIN_PINS: &str = "scripts/plugins";

/// One verb as the MCP list shows it: name, summary, and each argument with whether it is required.
type VerbLine = (String, String, Vec<(String, bool)>);

pub struct Gateway {
    pub state: PathBuf,
    cfg: RwLock<Arc<Config>>,
    pub node: String,
    /// A snapshot per reload: a reader holds an Arc, never the lock, so no reader can wait
    /// behind a queued reload while it holds a read.
    pub load: RwLock<Arc<LoadResult>>,
    pub hub: Hub,
    pub usage: UsageStore,
    /// Opens streams on the peers this node dials (`peer.rs`).
    pub edge_opener: Arc<dyn EdgeOpener>,
    pub url: OnceLock<String>,
    pub stopping: AtomicBool,
    pub started: Instant,
    pub supervisor: Supervisor,
    pub tokens: TokenCache,
    /// What each node serves and who may call each local service (`catalogue.rs`).
    pub catalogue: Arc<crate::catalogue::Catalogue>,
    /// Each plugin's stable and experimental builds.
    pub builds: crate::builds::Builds,
    /// The live identity tokens this node minted.
    pub identities: Arc<crate::tokens::Tokens>,
    reloading: tokio::sync::Mutex<()>,
    /// reflection's `session_of` answers by pid, with when they were fetched.
    sessions: std::sync::Mutex<HashMap<(Option<u32>, Option<String>), (Instant, Value)>>,
    installing: tokio::sync::Mutex<()>,
    /// Each plugin's install hook runs and failures (plugin-contract § Runtime).
    pub hooks: crate::hooks::Hooks,
    /// Each guarded plugin's egress proxy port (R116 item 1).
    pub egress: crate::egress::Egress,
    /// Emit subscribers by service and topic.
    pub topics: crate::streams::Topics,
    /// The node's pick, made daily from the usage log.
    pub pick: RwLock<Pick>,
    pub notices: crate::notice::Notices,
    /// Held across each change to the standby holds.
    pub standby: tokio::sync::Mutex<()>,
    me: Weak<Gateway>,
}

/// What the caller of a reload wants restarted. A reload never restarts a plugin on its own.
#[derive(Debug, Default, Clone)]
pub struct ReloadRequest {
    /// Plugins to restart, even if no file changed.
    pub restart: Vec<String>,
    /// Bypass the crash breaker for the named plugins.
    pub force: bool,
}

impl ReloadRequest {
    /// `restart` is a list or a comma-separated string.
    pub fn from_args(args: &Value) -> Self {
        let names = |v: &Value| -> Vec<String> {
            match v {
                Value::Array(a) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                Value::String(s) => s.split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).collect(),
                _ => vec![],
            }
        };
        Self { restart: names(args.get("restart").unwrap_or(&Value::Null)), force: args.get("force").and_then(Value::as_bool).unwrap_or(false) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Everything,
    Needs,
}

/// An error with the HTTP status `/invoke` answers it with.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub detail: Value,
}

impl ApiError {
    pub fn new(status: u16, detail: impl Into<String>) -> Self {
        Self { status, detail: Value::String(detail.into()) }
    }

    /// A tool that no plugin serves on this node or a peer (plugin-contract § Calls). A gate
    /// that hides a tool answers the same, so a caller cannot tell hidden from absent.
    pub fn not_installed(tool: &str) -> Self {
        Self::new(404, format!("{tool} not installed"))
    }
}

impl From<CallError> for ApiError {
    fn from(e: CallError) -> Self {
        match &e {
            CallError::Refused { status, error } => ApiError::new(*status, error.clone()),
            CallError::NotUp(_) => ApiError::new(503, e.to_string()),
            CallError::Timeout { .. } => ApiError::new(504, e.to_string()),
            CallError::Closed(_) => ApiError::new(502, e.to_string()),
            CallError::Remote { error, error_class } => ApiError {
                status: 500,
                detail: json!({"error": error, "error_class": error_class}),
            },
        }
    }
}

/// One public tool as the catalog sees it right now.
#[derive(Debug, Clone)]
pub struct ToolEntry {
    pub name: String,
    pub plugin: String,
    /// Ready verbs, with the service that answers each. Empty while the services start.
    pub verbs: Vec<(String, Verb)>,
}

impl Gateway {
    /// Read the install config and load the plugins.
    pub async fn open(state: &Path) -> anyhow::Result<Arc<Self>> {
        let cfg = Config::load(state)?;
        Self::open_with(state, cfg, Arc::new(NoEdges)).await
    }

    /// Load the plugins against the last catalogue each peer sent and return at once. The edges
    /// then come up in the background, so a peer that does not answer never holds up the listener.
    pub async fn open_with(state: &Path, cfg: Config, edge_opener: Arc<dyn EdgeOpener>) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(state)?;
        let state = state.canonicalize()?;
        std::fs::create_dir_all(crate::install::installed_root(&state))?;
        let node = cfg.node_name();
        let edges = EdgeList::load(&cfg.edges_path(&state))?;
        let catalogue = Arc::new(crate::catalogue::Catalogue::open(&node, awm_proto::mesh::Paths::new(&state))?);
        catalogue.set_node_keys(edges.node_keys());
        catalogue.retain_peers(&edge_opener.peers());
        let builds = crate::builds::Builds::open(&state);
        builds.apply_pending(None);
        let load = load_plugins(&state, &cfg, &catalogue.peers(), &builds, &BTreeMap::new());
        for r in &load.refused {
            tracing::error!("plugin {} refused: {}", r.plugin, r.reason);
        }
        for w in &load.warnings {
            tracing::warn!("{w}");
        }
        let supervisor = Supervisor::new(&state);
        let gw = Arc::new_cyclic(|me| Self {
            usage: UsageStore::new(state.join("usage")),
            state,
            cfg: RwLock::new(Arc::new(cfg)),
            node,
            load: RwLock::new(Arc::new(load)),
            hub: Hub::default(),
            edge_opener,
            url: OnceLock::new(),
            stopping: AtomicBool::new(false),
            started: Instant::now(),
            supervisor,
            tokens: TokenCache::default(),
            catalogue,
            builds,
            identities: Default::default(),
            reloading: tokio::sync::Mutex::new(()),
            sessions: std::sync::Mutex::new(HashMap::new()),
            installing: tokio::sync::Mutex::new(()),
            hooks: Default::default(),
            egress: Default::default(),
            topics: Default::default(),
            pick: RwLock::new(Pick::default()),
            notices: Default::default(),
            standby: Default::default(),
            me: me.clone(),
        });
        gw.refresh_catalogue();
        gw.start_edges();
        gw.start_standby();
        let sock = gw.clone();
        tokio::spawn(async move {
            if let Err(e) = sock.serve_gateway_socket().await {
                tracing::error!("gateway.sock: {e}");
            }
        });
        gw.repick_daily();
        Ok(gw)
    }

    /// The install config as the last reload read it. `listen` and `isolated_listen` are
    /// read once at start, so a change to them needs a gateway restart.
    pub fn cfg(&self) -> Arc<Config> {
        self.cfg.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn weak(&self) -> Weak<Gateway> {
        self.me.clone()
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    pub fn hub_url(&self) -> String {
        self.url.get().cloned().unwrap_or_else(|| format!("http://{}", self.cfg().listen))
    }

    pub fn read_load(&self) -> Arc<LoadResult> {
        self.load.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The plugin a service belongs to. A service the loader does not know is its own plugin.
    /// The file holding the token `service` proves itself with: its external config's, else
    /// the one the supervisor minted for its spawn. None when it has neither.
    pub fn token_file_of(&self, service: &str) -> Option<PathBuf> {
        match self.cfg().external(service) {
            Some(external) => external.token_file.clone(),
            None => Some(crate::supervisor::service_token_path(&self.state, service)).filter(|p| p.exists()),
        }
    }

    /// Whether `token` is the one `service` proves itself with.
    pub fn token_matches(&self, service: &str, token: &str) -> bool {
        let token = token.trim();
        !token.is_empty()
            && self
                .token_file_of(service)
                .and_then(|p| std::fs::read_to_string(p).ok())
                .is_some_and(|expected| expected.trim() == token)
    }

    /// The registered service whose token is `token`, if any.
    pub fn service_of_token(&self, token: &str) -> Option<String> {
        self.hub.services().into_iter().map(|s| s.name).find(|name| self.token_matches(name, token))
    }

    /// Whether `token` names a registered service, or an `[[external]]` one that may register.
    pub fn knows_token(&self, token: &str) -> bool {
        let externals = self.cfg().external.iter().map(|e| e.service.clone()).collect::<Vec<_>>();
        self.hub.services().into_iter().map(|s| s.name).chain(externals).any(|name| self.token_matches(&name, token))
    }

    pub fn plugin_of_service(&self, service: &str) -> String {
        let service = awm_proto::mesh::instance_parts(service).0;
        self.read_load()
            .plugins
            .iter()
            .find(|p| p.services.iter().any(|s| s.name == service))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| service.to_string())
    }

    /// The tools the service instance `instance` may publish verbs under, and whether a function
    /// under another tool is dropped instead of refused. That holds for a stable twin, whose kept
    /// build may still publish a tool the new build dropped, and it binds only the tools its spec
    /// kept.
    pub fn bindings(&self, instance: &str) -> (Vec<String>, bool) {
        use awm_proto::mesh::{instance_parts, Build};
        let (service, build) = instance_parts(instance);
        let load = self.read_load();
        let specs: Vec<_> = load.plugins.iter().flat_map(|p| &p.services).filter(|s| s.name == service).collect();
        let twin = specs.iter().find(|s| s.build == Build::Stable).filter(|_| specs.len() > 1);
        if let Some(twin) = twin.filter(|_| build == Build::Stable) {
            return (twin.tools.clone(), true);
        }
        match specs.first() {
            // Its functions answer its plugin's pages ([`Gateway::page_call`]) and publish no verb.
            Some(spec) if spec.tools.is_empty() => (vec![], true),
            Some(spec) => (spec.tools.clone(), false),
            None => (vec![service.to_string()], false),
        }
    }

    pub fn page_dir(&self, plugin: &str, page: &str) -> Option<(PathBuf, String)> {
        self.read_load()
            .plugins
            .iter()
            .find(|p| p.name == plugin)?
            .pages
            .iter()
            .find(|pg| pg.name == page)
            .map(|pg| (pg.dir.clone(), pg.entry.clone()))
    }

    /// The plugins the private marks hide from `caller`.
    pub(crate) fn hidden_plugins(&self, caller: &Caller) -> BTreeSet<String> {
        let sight = match caller.lane {
            _ if caller.off_node() => Sight::peer(),
            Lane::Service => Sight::service(),
            _ => Sight::local(caller.scope.as_deref()),
        };
        self.read_load().homes.iter().filter(|(_, h)| sight.hides(&h.project, h.scope.as_deref())).map(|(name, _)| name.clone()).collect()
    }

    /// Every plugin the loader read, as `caller` may see them.
    pub fn plugins_view(&self, caller: &Caller) -> Value {
        let hidden = self.hidden_plugins(caller);
        let mut load = (*self.read_load()).clone();
        load.plugins.retain(|p| !hidden.contains(&p.name));
        for r in &mut load.refused {
            if let Some(alias) = alias(&hidden, &r.plugin, &r.plugin) {
                (r.plugin, r.dir, r.reason) = (alias, PathBuf::new(), "read inside its project".into());
            }
        }
        load.skipped.retain(|s| !hidden.contains(s));
        load.shadowed.retain(|d| !d.file_name().is_some_and(|n| hidden.contains(&*n.to_string_lossy())));
        load.warnings.retain(|w| !hidden.iter().any(|h| w.starts_with(&format!("plugin {h}: "))));
        load.homes.retain(|name, _| !hidden.contains(name));
        json!(load)
    }

    /// The last `days` days of use, as `caller` may see them.
    pub fn usage_view(&self, days: i64, caller: &Caller) -> Value {
        let hidden = self.hidden_plugins(caller);
        let mut tally = self.usage.tally(days);
        tally.plugins.retain(|name, _| !hidden.contains(name));
        tally.detail.retain(|name, _| !hidden.contains(name));
        tally.calls.retain(|name, _| !hidden.contains(name));
        json!(tally)
    }

    /// The tools this node's plugins serve, as `/hub/table` gives them.
    pub fn local_table(&self) -> Vec<RemoteTool> {
        self.read_load()
            .plugins
            .iter()
            .filter(|p| p.face.is_none())
            .flat_map(|p| p.tools.iter())
            .map(|t| RemoteTool {
                name: t.name.clone(),
                major: t.major,
                plugin: t.plugin.clone(),
                implements: t.implements.iter().map(|(c, m)| format!("{c}@{m}")).collect(),
            })
            .collect()
    }

    fn name_table(&self) -> Vec<loader::Provider> {
        let local: Vec<loader::Plugin> = self.read_load().plugins.iter().filter(|p| p.face.is_none()).cloned().collect();
        loader::table(&local, &self.catalogue.peer_tools())
    }

    /// Who owns a tool name right now (R117 item 3).
    pub fn owner(&self, name: &str) -> Option<Owner> {
        loader::owner(&self.name_table(), name).cloned()
    }

    /// Whether any plugin here or on a peer declares `contract` at `major`, enabled or not.
    pub fn offers_contract(&self, contract: &str, major: u32) -> bool {
        !loader::providers(&self.name_table(), contract, major).is_empty()
    }

    /// Every provider of a contract at a major right now (R117 item 4).
    pub fn providers(&self, contract: &str, major: u32) -> Vec<Owner> {
        let enabled = self.service_tools();
        let mut owners = loader::providers(&self.name_table(), contract, major);
        owners.retain(|o| o.peer.is_some() || enabled.contains_key(&o.name));
        owners
    }

    /// The live table as `awm gateway table` shows it.
    pub fn table_view(&self) -> Value {
        let index = self.name_table();
        let mut contracts: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for p in &index {
            for (c, m) in &p.implements {
                contracts.entry(format!("{c}@{m}")).or_default().push(json!(p.owner));
            }
        }
        let tools: Vec<Value> = index.iter().map(|p| json!(p.owner)).collect();
        json!({"tools": tools, "contracts": contracts})
    }

    /// Who owns `pid`, or holds the session key `key`: reflection's `session_of` answer, or `None` when reflection stays down or
    /// silent for `lookup_wait_s`. While reflection or a harness restarts (not registered, its
    /// call fails, or its answer holds an `unknown` mode) the lookup holds and retries until
    /// `lookup_wait_s` runs out. Only a definite answer is kept.
    pub async fn session_of(&self, pid: Option<u32>, key: Option<&str>) -> Option<Value> {
        let cached = (pid, key.map(str::to_string));
        let ttl = Duration::from_secs_f64(self.cfg().session_cache_s);
        if let Some((at, v)) = self.sessions.lock().unwrap_or_else(|p| p.into_inner()).get(&cached) {
            if at.elapsed() < ttl {
                return Some(v.clone());
            }
        }
        let caller = awm_proto::Caller { node: self.node.clone(), lane: Lane::Service, ..Default::default() };
        let deadline = Instant::now() + Duration::from_secs_f64(self.cfg().lookup_wait_s);
        let mut asked = json!({});
        if let Some(pid) = pid {
            asked["pid"] = json!(pid);
        }
        if let Some(key) = key {
            asked["key"] = json!(key);
        }
        let mut last = None;
        let answer = loop {
            let notified = self.hub.changed.notified();
            if let Some((service, verb)) = self.lookup_target() {
                let body = call_body(&verb.tool, &verb.verb, asked.clone(), &caller, false);
                if let Ok((v, _)) = self.dial(&service, &body, Duration::from_secs(5)).await {
                    let v = match v {
                        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
                        v => v,
                    };
                    if crate::caller::is_definite(&v) {
                        break v;
                    }
                    last = Some(v);
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return last;
            }
            let _ = tokio::time::timeout(left.min(Duration::from_millis(250)), notified).await;
        };
        if !ttl.is_zero() {
            let mut kept = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            kept.retain(|_, (at, _)| at.elapsed() < ttl);
            kept.insert(cached, (Instant::now(), answer.clone()));
        }
        Some(answer)
    }

    /// The service and verb that answer `session_of`, once reflection is registered and ready.
    fn lookup_target(&self) -> Option<(String, Verb)> {
        let tools = self.service_tools();
        let entry = tools.get(crate::caller::LOOKUP_TOOL)?;
        entry.verbs.iter().find(|(_, v)| v.verb == crate::caller::LOOKUP_VERB).map(|(s, v)| (s.clone(), v.clone()))
    }

    /// Walk from `pid` up its ancestors to the nearest process a harness owns (`caller.rs`). A
    /// process that runs several sessions needs `key` to say which one calls. A `key` that no
    /// ancestor answers for, as in a detached shell, is looked up by itself. A bad key is never
    /// Tony's shell.
    pub async fn resolve_caller(&self, pid: u32, key: Option<&str>) -> crate::caller::Lookup {
        use crate::caller::Lookup;
        {
            let load = self.read_load();
            if !load.plugins.iter().any(|p| p.tools.iter().any(|t| t.name == crate::caller::LOOKUP_TOOL)) {
                // A node that runs no reflection runs no harness, so no pid is a session's. One
                // that should run it may be restarting it: wait for it below.
                if !crate::caller::lookup_expected(&load, &self.cfg()) {
                    return Lookup::NoOwner { mode: None };
                }
            }
        }
        let (mut first_mode, mut in_harness) = (None, false);
        let mut at = Some(pid);
        for hop in 0..crate::caller::MAX_HOPS {
            let Some(p) = at.filter(|p| *p > 1) else { break };
            let Some(answer) = self.session_of(Some(p), key).await.filter(Value::is_object) else { return Lookup::Unreachable };
            if answer.get("known").and_then(Value::as_bool) == Some(true) {
                let mut answer = answer;
                answer[crate::caller::FOUND_PID] = json!(p);
                return Lookup::Session(answer);
            }
            if answer.get(crate::caller::OWNED).and_then(Value::as_bool) == Some(true) {
                tracing::warn!("a call from pid {p} carries no valid session key: {}", answer.get("reason").and_then(|v| v.as_str()).unwrap_or(""));
                return Lookup::Failed;
            }
            if hop == 0 {
                first_mode = answer.get("mode").and_then(Value::as_str).map(str::to_string);
            }
            in_harness |= crate::caller::in_harness(p);
            at = crate::caller::ppid_of(p);
        }
        if key.is_some() {
            return match self.session_of(None, key).await.filter(Value::is_object) {
                None => Lookup::Unreachable,
                Some(a) if a.get("known").and_then(Value::as_bool) == Some(true) => Lookup::Session(a),
                Some(_) => Lookup::Failed,
            };
        }
        if in_harness {
            tracing::warn!("a call from pid {pid} comes from inside a harness whose plugin does not answer for it");
            return Lookup::Failed;
        }
        Lookup::NoOwner { mode: first_mode }
    }

    /// Fetch each source and load them as one change. A plugin the loader refuses rolls the
    /// whole change back. A change from a git source loads only on Tony's passkey approval of
    /// its commits (R116 item 2): without `approval` the install asks for one, loads nothing,
    /// and finishes on Tony's answer, telling the `waiting` session. With the request id, it
    /// loads once the grant names exactly the change's commits.
    pub async fn install(&self, sources: &[String], approval: Option<&str>, home: Option<Home>, by: &Caller) -> Result<Value, ApiError> {
        use crate::install::{installed_root, source_of, Pending, Pin, Pins};
        if sources.is_empty() {
            return Err(ApiError::new(400, "install needs `source` or `sources`"));
        }
        let _one_at_a_time = self.installing.lock().await;
        let root = installed_root(&self.state);
        let stage = root.join(format!(".staging-{}", uuid::Uuid::new_v4().simple()));
        let cleanup = |dir: &Path| {
            let _ = std::fs::remove_dir_all(dir);
        };
        let mut fetched = Vec::new();
        let mut needs_approval = false;
        for (i, raw) in sources.iter().enumerate() {
            let source = source_of(raw).map_err(|e| ApiError::new(400, e))?;
            let dest = stage.join(i.to_string());
            let (source, got) = tokio::task::spawn_blocking(move || {
                let got = source.fetch(&dest).map(|f| (dest, f));
                (source, got)
            })
            .await
            .map_err(|e| ApiError::new(500, e.to_string()))?;
            let (dest, got) = got.map_err(|e| {
                cleanup(&stage);
                ApiError::new(400, e)
            })?;
            if let Some(p) = self.read_load().plugins.iter().find(|p| p.name == got.name && !p.dir.starts_with(&root)) {
                cleanup(&stage);
                return Err(ApiError::new(409, format!("plugin {:?} is already loaded from {}", got.name, p.dir.display())));
            }
            if fetched.iter().any(|(_, f, _): &(PathBuf, crate::install::Fetched, String)| f.name == got.name) {
                cleanup(&stage);
                return Err(ApiError::new(400, format!("plugin {:?} appears twice in one change", got.name)));
            }
            needs_approval |= source.needs_approval();
            fetched.push((dest, got, source.spec()));
        }
        if needs_approval {
            let pins = Pins::load(&self.state);
            let change: Vec<Pending> = fetched
                .iter()
                .map(|(_, f, spec)| Pending {
                    plugin: f.name.clone(),
                    source: spec.clone(),
                    commit: f.commit.clone().unwrap_or_default(),
                    from: pins.plugin.iter().find(|p| p.name == f.name).and_then(|p| p.commit.clone()).filter(|c| f.commit.as_ref() != Some(c)),
                })
                .collect();
            let approved = self.approve(&change, approval).await;
            if !matches!(approved, Ok(None)) {
                cleanup(&stage);
                if let Ok(Some(asked)) = &approved {
                    let id = asked["approval"]["request_id"].as_str().unwrap_or_default();
                    self.finish_on_approval(sources.to_vec(), id.to_string(), home, by.clone());
                }
                return approved.map(|asked| asked.unwrap_or_default());
            }
        }
        // Each build's snapshot before anything moves: one that fails leaves the install untouched.
        let mut versions = Vec::new();
        for (dest, f, _) in &fetched {
            let version = crate::loader::stamp(dest);
            if let Err(e) = self.builds.snapshot(&f.name, &version, dest, None) {
                cleanup(&stage);
                return Err(ApiError::new(500, format!("keeping the build of {}: {e}", f.name)));
            }
            versions.push(version);
        }
        let mut moved = Vec::new();
        for ((dest, f, _), version) in fetched.iter().zip(&versions) {
            let live = root.join(&f.name);
            let old = root.join(format!(".old-{}", f.name));
            cleanup(&old);
            let had = live.exists() && std::fs::rename(&live, &old).is_ok();
            std::fs::rename(dest, &live).map_err(|e| ApiError::new(500, format!("{}: {e}", live.display())))?;
            let was = self.builds.get(&f.name);
            // The snapshot is in place, so this only records the build.
            self.builds.install(&f.name, version, &live).map_err(|e| ApiError::new(500, format!("keeping the build of {}: {e}", f.name)))?;
            moved.push((f.name.clone(), live, old, had, was));
        }
        cleanup(&stage);
        // Recorded before the load, which reads each plugin's home from the pins: a private
        // plugin is never listed without it.
        let before = Pins::load(&self.state);
        let mut pins = before.clone();
        let installed_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        for (_, f, spec) in &fetched {
            let held = spec.strip_prefix("folder:").and_then(|dir| Home::holding(&self.projects(), Path::new(dir)));
            let was = || before.plugin.iter().find(|p| p.name == f.name).and_then(|p| p.home.clone());
            let home = home.clone().or(held).or_else(was).or_else(|| by.scope.as_deref().map(Home::parse));
            pins.set(Pin { name: f.name.clone(), source: spec.clone(), commit: f.commit.clone(), image: None, installed_at: installed_at.clone(), home });
        }
        pins.save(&self.state).map_err(|e| ApiError::new(500, e.to_string()))?;
        // The install names what it replaced: those plugins restart, and no other.
        let replaced = ReloadRequest { restart: moved.iter().filter(|m| m.3).map(|m| m.0.clone()).collect(), force: false };
        let report = self.reload(&replaced).await?;
        let refused: Vec<String> = report["refused"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| moved.iter().any(|(n, ..)| r["plugin"] == json!(n)))
            .map(|r| format!("{}: {}", r["plugin"].as_str().unwrap_or("?"), r["reason"].as_str().unwrap_or("?")))
            .collect();
        if !refused.is_empty() {
            for (name, live, old, had, was) in &moved {
                cleanup(live);
                if *had {
                    let _ = std::fs::rename(old, live);
                }
                self.builds.restore(name, was.clone());
            }
            before.save(&self.state).map_err(|e| ApiError::new(500, e.to_string()))?;
            self.reload(&replaced).await?;
            return Err(ApiError::new(409, format!("install refused, nothing changed: {}", refused.join("; "))));
        }
        for (_, _, old, ..) in &moved {
            cleanup(old);
        }
        Ok(json!({"installed": moved.iter().map(|(n, ..)| n).collect::<Vec<_>>(), "reload": report}))
    }

    /// `Ok(None)` when `approval` approves `change`. Without one, file a window request for
    /// its commits and answer what to do next.
    async fn approve(&self, change: &[crate::install::Pending], approval: Option<&str>) -> Result<Option<Value>, ApiError> {
        use crate::install::{check_grant, commits_of, grant_key, request_payload, APPROVER_TOOL};
        let cfg = self.cfg();
        let key = grant_key(&cfg.secrets_path(&self.state), &cfg.env).map_err(|e| ApiError::new(403, e))?;
        let ctx = CallContext { plugin: Some(native::GATEWAY.into()), ..CallContext::local(self.node.clone(), Surface::Plugin) };
        let call = |verb: &'static str, args: Value| {
            let ctx = &ctx;
            async move {
                // Boxed: install is itself a verb of the gateway tool, so this call recurses.
                let text = Box::pin(self.invoke(APPROVER_TOOL, json!({"verb": verb, "args": args}), ctx)).await.map_err(|e| {
                    ApiError::new(e.status, format!("{APPROVER_TOOL} {verb}: {}", e.detail.as_str().map_or_else(|| e.detail.to_string(), str::to_string)))
                })?;
                Ok::<Value, ApiError>(serde_json::from_str(&text).unwrap_or(Value::String(text)))
            }
        };
        let Some(request_id) = approval else {
            let names: Vec<&str> = change.iter().map(|p| p.plugin.as_str()).collect();
            let asked = call("approval_request", json!({
                "type": "window", "node": self.node, "reason": format!("install {} on {}", names.join(", "), self.node),
                "payload": request_payload(change)})).await?;
            let id = asked.get("request_id").cloned().unwrap_or(Value::Null);
            return Ok(Some(json!({
                "installed": [], "approval": asked, "commits": commits_of(change),
                "next": format!("Tony approves request {} on the passkey panel. The gateway then finishes this install, and its outcome arrives in this session as a line",
                                id.as_str().unwrap_or("?")),
            })));
        };
        let answer = call("approval_get", json!({"request_id": request_id})).await?;
        check_grant(change, &answer, &key, &self.node, chrono::Utc::now().timestamp()).map_err(|e| ApiError::new(403, format!("request {request_id}: {e}")))?;
        Ok(None)
    }

    /// Wait for Tony's answer to `request_id`, then run the install again with it, so the
    /// gateway checks the grant and loads the whole change or none of it. The outcome goes to
    /// the session that asked as one line. Nothing is staged while the request waits.
    fn finish_on_approval(&self, sources: Vec<String>, request_id: String, home: Option<Home>, by: Caller) {
        const WAIT_UP_TO: Duration = Duration::from_secs(24 * 3600);
        let (Some(gw), false) = (self.me.upgrade(), request_id.is_empty()) else { return };
        tokio::spawn(async move {
            let ctx = CallContext { plugin: Some(native::GATEWAY.into()), ..CallContext::local(gw.node.clone(), Surface::Plugin) };
            let started = Instant::now();
            let status = loop {
                let asked = json!({"verb": "approval_wait", "args": {"request_id": request_id, "wait_s": 55}});
                let answer = Box::pin(gw.invoke(crate::install::APPROVER_TOOL, asked, &ctx)).await;
                let status = answer.ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|a| a["status"].as_str().map(str::to_string));
                match status {
                    Some(s) if s != "pending" => break s,
                    // An approver that did not answer is asked again, after a pause.
                    None => tokio::time::sleep(Duration::from_secs(5)).await,
                    Some(_) => {}
                }
                if gw.stopping() || started.elapsed() > WAIT_UP_TO {
                    break "unanswered".to_string();
                }
            };
            let line = if status == "approved" {
                match Box::pin(gw.install(&sources, Some(&request_id), home, &by)).await {
                    Ok(out) => format!("Tony approved request {request_id}: the gateway on {} installed {}.", gw.node, out["installed"]),
                    Err(e) => format!("Tony approved request {request_id}, but the install on {} refused it, and nothing changed: {}", gw.node, e.detail),
                }
            } else {
                format!("Request {request_id} for the install on {} is {status}, so nothing was installed.", gw.node)
            };
            tracing::info!("install: {line}");
            if let Some(session) = by.session {
                let deliver = json!({"verb": "deliver", "args": {"to": session, "text": line, "from": {"name": "gateway", "node": gw.node}}});
                if let Err(e) = Box::pin(gw.invoke("channel", deliver, &ctx)).await {
                    tracing::warn!("install: the line for {session} was not delivered: {}", e.detail);
                }
            }
        });
    }

    /// Remove an installed plugin: its folder, its pin and its services.
    pub async fn uninstall(&self, name: &str) -> Result<Value, ApiError> {
        use crate::install::{installed_root, Pins};
        let _one_at_a_time = self.installing.lock().await;
        let mut pins = Pins::load(&self.state);
        if !pins.plugin.iter().any(|p| p.name == name) {
            return Err(ApiError::new(404, format!("no installed plugin {name:?}")));
        }
        let dir = installed_root(&self.state).join(name);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| ApiError::new(500, format!("{}: {e}", dir.display())))?;
        }
        self.builds.restore(name, None);
        pins.plugin.retain(|p| p.name != name);
        pins.save(&self.state).map_err(|e| ApiError::new(500, e.to_string()))?;
        Ok(json!({"uninstalled": name, "reload": self.reload(&ReloadRequest::default()).await?}))
    }

    /// Load the plugins again and apply the difference, with no gateway restart (R144).
    /// The caller decides what restarts: a plain reload starts the plugins that were added or
    /// enabled and stops the ones that were removed or disabled. A changed folder restarts
    /// nothing. `request.restart` names the plugins to restart as well.
    pub async fn reload(&self, request: &ReloadRequest) -> Result<Value, ApiError> {
        self.apply_load(request, Scope::Everything).await
    }

    /// A peer's catalogue changed: start the plugins whose calls now resolve and stop those whose
    /// calls no longer do, and regenerate the faces. It reads no config and restarts nothing.
    pub async fn reload_needs(&self) -> Result<Value, ApiError> {
        self.apply_load(&ReloadRequest::default(), Scope::Needs).await
    }

    async fn apply_load(&self, request: &ReloadRequest, scope: Scope) -> Result<Value, ApiError> {
        let Some(gw) = self.me.upgrade() else { return Err(ApiError::new(503, "the gateway is stopping")) };
        if self.stopping() {
            return Err(ApiError::new(503, "the gateway is stopping"));
        }
        let _one_at_a_time = self.reloading.lock().await;
        let old_cfg = self.cfg();
        let cfg = match scope {
            Scope::Everything => {
                let cfg = Arc::new(Config::load(&self.state).map_err(|e| ApiError::new(400, e.to_string()))?);
                *self.cfg.write().unwrap_or_else(|p| p.into_inner()) = cfg.clone();
                cfg
            }
            Scope::Needs => self.cfg(),
        };
        if scope == Scope::Everything {
            let edges = EdgeList::load(&cfg.edges_path(&self.state)).map_err(|e| ApiError::new(400, format!("{e:#}")))?;
            self.catalogue.set_node_keys(edges.node_keys());
            self.catalogue.reload_policy().map_err(|e| ApiError::new(400, format!("policy.toml: {e:#}")))?;
        }
        // A restart names a plugin to try again, its failed install hook included.
        self.hooks.forget(&request.restart);
        self.builds.apply_pending(Some(&request.restart));
        let failed = self.hooks.failed();
        let mut new = load_plugins(&self.state, &cfg, &self.catalogue.peers(), &self.builds, &failed);
        let (old, was_refused, old_stamps): (BTreeMap<String, loader::Plugin>, BTreeSet<String>, BTreeMap<String, String>) = {
            let before = self.read_load();
            (
                before.plugins.iter().map(|p| (p.name.clone(), p.clone())).collect(),
                before.refused.iter().map(|r| r.plugin.clone()).collect(),
                before.stamps.clone(),
            )
        };

        if scope == Scope::Needs {
            // Only a refusal or a face can come from the peers. Every other difference on disk
            // waits for a reload.
            let now_refused: BTreeSet<&str> = new.refused.iter().map(|r| r.plugin.as_str()).collect();
            new.plugins.retain(|p| p.face.is_some() || old.contains_key(&p.name) || was_refused.contains(&p.name));
            for (name, o) in old.iter().filter(|(_, o)| o.face.is_none()) {
                if !new.plugins.iter().any(|p| &p.name == name) && !now_refused.contains(name.as_str()) {
                    new.plugins.push(o.clone());
                    if let Some(v) = old_stamps.get(name) {
                        new.stamps.insert(name.clone(), v.clone());
                    }
                }
            }
        }
        let fresh: BTreeMap<String, &loader::Plugin> = new.plugins.iter().map(|p| (p.name.clone(), p)).collect();

        let added: Vec<String> = fresh.keys().filter(|n| !old.contains_key(*n)).cloned().collect();
        let removed: Vec<String> = old.keys().filter(|n| !fresh.contains_key(*n)).cloned().collect();
        let (restarted, unknown): (Vec<String>, Vec<String>) =
            request.restart.iter().cloned().partition(|n| old.contains_key(n) && fresh.contains_key(n));

        // A service is supervised when it is enabled and not `[[external]]`: its own unit runs the others.
        let services = |plugins: &BTreeMap<String, &loader::Plugin>, cfg: &Config| -> BTreeMap<String, bool> {
            plugins.values().flat_map(|p| p.services.iter().map(|s| (s.instance(), s.enabled && cfg.external(&s.name).is_none()))).collect()
        };
        let old_refs: BTreeMap<String, &loader::Plugin> = old.iter().map(|(k, v)| (k.clone(), v)).collect();
        let (was, now) = (services(&old_refs, &old_cfg), services(&fresh, &cfg));
        let restarting: BTreeSet<String> = restarted.iter().flat_map(|n| old[n].services.iter().map(|s| s.instance())).collect();
        // An external service restarts after its plugin's install hooks, in `install_external`.
        let stopping: Vec<String> = was
            .iter()
            .filter(|(n, was_on)| (restarting.contains(n.as_str()) && cfg.external(n).is_none()) || (**was_on && now.get(*n) != Some(&true)))
            .map(|(n, _)| n.clone())
            .collect();
        let starting: Vec<loader::ServiceSpec> = fresh
            .values()
            .flat_map(|p| p.services.iter())
            .filter(|s| now.get(&s.instance()) == Some(&true) && (restarting.contains(&s.instance()) || was.get(&s.instance()) != Some(&true)))
            .cloned()
            .collect();

        let externals: Vec<String> = fresh
            .values()
            .filter(|p| p.services.iter().any(|s| s.enabled && cfg.external(&s.name).is_some()))
            .map(|p| p.name.clone())
            .collect();
        if !request.restart.is_empty() || !stopping.is_empty() || !starting.is_empty() {
            tracing::info!(
                "reload: restart {:?} (force {}), stop {stopping:?}, start {:?}",
                request.restart, request.force, starting.iter().map(|s| &s.name).collect::<Vec<_>>()
            );
        }
        crate::supervisor::stop(&gw, &stopping).await;
        for s in &stopping {
            if cfg.external(s).is_none() {
                self.hub.forget(s);
            }
        }
        for r in &new.refused {
            tracing::error!("plugin {} refused: {}", r.plugin, r.reason);
        }
        let refused: Vec<Value> = new.refused.iter().map(|r| json!({"plugin": r.plugin, "reason": r.reason})).collect();
        let changes = {
            let mut load = self.load.write().unwrap_or_else(|p| p.into_inner());
            let changes = crate::lifecycle::diff(&load, &new);
            *load = Arc::new(new);
            changes
        };
        self.hub.changed.notify_waiters();
        for p in &externals {
            crate::supervisor::install_external(&gw, p, restarted.contains(p));
        }
        for spec in starting.clone() {
            if request.force && restarting.contains(&spec.instance()) {
                crate::supervisor::force_start(&gw, spec);
            } else {
                crate::supervisor::start(&gw, spec);
            }
        }
        for change in &changes {
            tracing::info!("plugin {} {:?} ({})", change.plugin, change.event, change.version);
            let payload = serde_json::to_value(change).unwrap_or(Value::Null);
            self.topics.publish(crate::lifecycle::SERVICE, crate::lifecycle::TOPIC, &payload);
        }
        let stale_env = self.stale_env(&cfg.env);
        if !(added.is_empty() && removed.is_empty() && restarted.is_empty() && stopping.is_empty()) {
            tracing::info!("reload: added {added:?}, removed {removed:?}, restarted {restarted:?}");
        }
        self.refresh_catalogue();
        Ok(json!({
            "added": added, "removed": removed, "restarted": restarted, "unknown": unknown, "refused": refused,
            "stopped": stopping, "started": starting.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
            "stale_env": stale_env,
        }))
    }

    /// The running plugins that carry an `[env]` older than the config's: each restarts to take it.
    fn stale_env(&self, env: &BTreeMap<String, String>) -> Vec<String> {
        let ran = self.supervisor.env_of_running();
        let load = self.read_load();
        load.plugins
            .iter()
            .filter(|p| p.services.iter().any(|s| ran.get(&s.instance()).is_some_and(|e| e != env)))
            .map(|p| p.name.clone())
            .collect()
    }

    /// Every tool an agent may call here, by its user verbs: each local tool's, derived by its
    /// manifest, and each face's, from its host's catalogue.
    pub fn tools(&self) -> BTreeMap<String, ToolEntry> {
        let load = self.read_load();
        let peers = self.catalogue.peers();
        let mut out = self.service_tools();
        for e in out.values_mut() {
            let decl = load.plugins.iter().flat_map(|p| &p.tools).find(|t| t.name == e.name).map(|t| &t.decl);
            e.verbs = crate::faces::user_verbs(decl, &e.verbs);
            e.verbs.sort_by(|a, b| a.1.verb.cmp(&b.1.verb));
            if decl.is_some_and(|d| d.node) {
                let nodes = self.catalogue_nodes_with(&e.name);
                for (_, v) in &mut e.verbs {
                    if let Some(params) = v.spec.get_mut("params").and_then(Value::as_array_mut) {
                        params.push(json!({"name": "node", "type": "string", "required": false, "enum": nodes,
                                           "description": format!("The node to run on. Default: this node, {}.", self.node)}));
                    }
                }
            }
        }
        for p in load.plugins.iter().filter(|p| p.face.is_some()) {
            for t in &p.tools {
                out.insert(t.name.clone(), ToolEntry { name: t.name.clone(), plugin: p.name.clone(), verbs: crate::faces::face_verbs(&peers, &t.name) });
            }
        }
        out
    }

    /// The nodes whose catalogue holds `tool`, this node first.
    pub fn catalogue_nodes_with(&self, tool: &str) -> Vec<String> {
        let files = awm_proto::mesh::Catalogue { node: self.node.clone(), nodes: self.catalogue.snapshot() };
        files.nodes_with(tool)
    }

    /// The tools of the local plugins by their service verbs, for the gateway's own calls.
    pub fn service_tools(&self) -> BTreeMap<String, ToolEntry> {
        let mut out: BTreeMap<String, ToolEntry> = BTreeMap::new();
        for tool in [native::GATEWAY, native::TOOLS] {
            out.insert(tool.into(), ToolEntry { name: tool.into(), plugin: tool.into(), verbs: self.native_verbs(tool) });
        }
        for p in &self.read_load().plugins {
            let enabled: Vec<&str> = p.services.iter().filter(|s| s.enabled).map(|s| s.name.as_str()).collect();
            for t in &p.tools {
                if !t.services.iter().any(|s| enabled.contains(&s.as_str())) {
                    continue;
                }
                out.entry(t.name.clone()).or_insert_with(|| ToolEntry { name: t.name.clone(), plugin: t.plugin.clone(), verbs: vec![] });
            }
        }
        for (instance, verb) in self.hub.verbs() {
            // Both builds of a service publish the same verbs: `dial` picks the build.
            let service = awm_proto::mesh::instance_parts(&instance).0.to_string();
            if is_native(&verb.tool) || out.get(&verb.tool).is_some_and(|e| e.verbs.iter().any(|(s, v)| *s == service && v.verb == verb.verb)) {
                continue;
            }
            let entry = out.entry(verb.tool.clone()).or_insert_with(|| ToolEntry {
                name: verb.tool.clone(),
                plugin: self.hub.plugin_of(&service).unwrap_or_else(|| service.clone()),
                verbs: vec![],
            });
            entry.verbs.push((service, verb));
        }
        for e in out.values_mut() {
            e.verbs.sort_by(|a, b| a.1.verb.cmp(&b.1.verb));
        }
        out
    }

    /// Each verb with its summary and arguments. On `mcp`, a verb whose `surfaces`
    /// leaves out `mcp`, such as a hook's, is left out. The CLI and HTTP keep every verb.
    fn verb_names(&self, entry: &ToolEntry, mcp: bool) -> Vec<VerbLine> {
        let listed = entry.verbs.iter().filter(|(_, vb)| !mcp || on_mcp(&vb.spec));
        listed.map(|(_, vb)| (vb.verb.clone(), summary(&vb.spec), args(&vb.spec))).collect()
    }

    /// The tools a session may list or load here: every local tool, less `gateway` and `tools`.
    pub fn listable(&self) -> BTreeSet<String> {
        self.tools().into_keys().filter(|t| !is_native(t)).collect()
    }

    /// A session's MCP list: `gateway`, `tools` and the node's pick, less the picked tools the
    /// session unloaded, plus the tools it loaded.
    pub fn session_list(&self, load: &BTreeSet<String>, hide: &BTreeSet<String>) -> Vec<Value> {
        let pick = self.pick.read().unwrap_or_else(|p| p.into_inner()).tools.clone();
        self.domain_list(None, |t| is_native(t) || (pick.iter().any(|p| p == t) && !hide.contains(t)) || load.contains(t))
    }

    /// An isolated session's list: its whitelist.
    pub fn isolated_list(&self, holder: &Holder) -> Vec<Value> {
        self.domain_list(Some(holder), |t| holder.may_use(t))
    }

    /// One `{verb, args}` tool per tool `keep` passes, cut to a holder's verbs when one is given.
    fn domain_list(&self, holder: Option<&Holder>, keep: impl Fn(&str) -> bool) -> Vec<Value> {
        let tools = self.tools();
        let mut out: Vec<Value> = tools
            .values()
            .filter(|e| keep(&e.name))
            .map(|e| {
                let mut verbs = self.verb_names(e, true);
                if let Some(h) = holder {
                    verbs.retain(|(v, _, _)| h.may(&e.name, v));
                }
                // `tools` acts on the calling session, which runs here.
                let runs = if e.name == native::TOOLS { "Acts on this session's own list." } else { "Runs on this node." };
                domain_tool(&e.name, verbs, runs)
            })
            .collect();
        out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        out
    }

    /// `GET /tools`: one tool per verb, named `<tool>_<verb>`, for the CLI.
    pub fn flat_tools(&self) -> Vec<Value> {
        let mut out = Vec::new();
        for e in self.tools().values() {
            for (verb, desc, _) in self.verb_names(e, false) {
                let spec = e.verbs.iter().find(|(_, v)| v.verb == verb).map(|(_, v)| v.spec.clone()).unwrap_or(Value::Null);
                out.push(json!({
                    "name": format!("{}_{verb}", e.name),
                    "description": desc,
                    "inputSchema": input_schema(&spec),
                }));
            }
        }
        out
    }

    fn describe(&self, entry: &ToolEntry, filter: Option<&Value>, mcp: bool) -> Value {
        let wanted: Option<Vec<&str>> = filter.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect());
        let mut verbs = Vec::new();
        for (verb, desc, _) in self.verb_names(entry, mcp) {
            if wanted.as_ref().is_some_and(|w| !w.contains(&verb.as_str())) {
                continue;
            }
            let spec = entry.verbs.iter().find(|(_, v)| v.verb == verb).map(|(_, v)| v.spec.clone()).unwrap_or(Value::Null);
            let params: Vec<Value> = spec
                .get("params")
                .and_then(Value::as_array)
                .map(|ps| {
                    ps.iter()
                        .map(|p| {
                            let mut d = json!({"name": p.get("name"), "required": p.get("required").and_then(Value::as_bool).unwrap_or(false)});
                            for key in ["type", "description", "default"] {
                                if let Some(v) = p.get(key).filter(|v| !(key == "type" && v.as_str() == Some("string"))) {
                                    d[key] = v.clone();
                                }
                            }
                            d
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut v = json!({"verb": verb, "description": desc, "params": params});
            if let Some(surfaces) = spec.get("surfaces") {
                v["surfaces"] = surfaces.clone();
            }
            verbs.push(v);
        }
        json!({"tool": entry.name, "plugin": entry.plugin, "verbs": verbs})
    }

    /// `tools describe`: every tool on this node, each marked when the node's pick lists it.
    fn overview(&self, mcp: bool) -> Value {
        let pick = self.pick.read().unwrap_or_else(|p| p.into_inner()).tools.clone();
        let tools: Vec<Value> = self
            .tools()
            .values()
            .map(|e| {
                json!({"tool": e.name, "plugin": e.plugin, "picked": is_native(&e.name) || pick.contains(&e.name),
                       "verbs": self.verb_names(e, mcp).into_iter().map(|(v, s, a)| {
                           let pick = |want| a.iter().filter(|(_, r)| *r == want).map(|(n, _)| n).collect::<Vec<_>>();
                           json!({"verb": v, "summary": one_line(&s), "required": pick(true), "optional": pick(false)})
                       }).collect::<Vec<_>>()})
            })
            .collect();
        json!({"node": self.node, "tools": tools,
               "how": "A picked tool lists with every session. tools(verb=\"load\", args={name:<tool>}) lists any other tool in this session; tools(verb=\"describe\", args={name:<tool>}) gives a tool's params, loaded or not."})
    }

    /// The workspace's projects. The workspace defaults to the parent of the state dir, `<workspace>/.awm`.
    pub fn projects(&self) -> awm_projects::Projects {
        awm_projects::Projects::of(&self.cfg().workspace_dir(&self.state))
    }

    pub fn status(&self, caller: &Caller) -> Value {
        let hidden = self.hidden_plugins(caller);
        let load = self.read_load();
        let catalogues = self.catalogue.peers();
        // Each singleton this node reaches through a face, per host: up while the host's link
        // holds and some build of the tool runs there. Read from memory, with no call out.
        let singletons: Vec<Value> = load
            .plugins
            .iter()
            .filter_map(|p| Some((p, p.face.as_deref()?)))
            .flat_map(|(p, hosts)| p.tools.iter().flat_map(move |t| hosts.split(',').map(move |h| (t.name.clone(), h.to_string()))))
            .map(|(tool, host)| {
                let up = catalogues.get(&host).is_some_and(|c| c.connected && c.entry(&tool).is_some_and(|e| e.builds.iter().any(|b| b.up)));
                json!({"tool": tool, "host": host, "up": up})
            })
            .collect();
        let links: BTreeMap<&String, bool> = catalogues.iter().map(|(n, c)| (n, c.connected)).collect();
        json!({
            "status": "ok",
            "node": self.node,
            "version": env!("CARGO_PKG_VERSION"),
            "core_pid": std::process::id(),
            "core_uptime_s": self.started.elapsed().as_secs(),
            "plugins": load.plugins.len(),
            "refused": load.refused.len(),
            "services": self.hub.services().len(),
            "connected": self.hub.connected(),
            "hold": self.supervisor.held(),
            "tripped": self.supervisor.failed().into_iter().map(|s| alias(&hidden, &self.plugin_of_service(&s), &s).unwrap_or(s)).collect::<Vec<_>>(),
            "links": links,
            "singletons": singletons,
        })
    }

    /// Wait until `look` finds what serves a call, up to the configured wait (R117 item 7). An error
    /// from `look` is final: what it seeks will not come up.
    async fn wait_up<T>(&self, what: &str, look: impl Fn() -> Result<Option<T>, ApiError>) -> Result<T, ApiError> {
        let deadline = Instant::now() + Duration::from_secs_f64(self.cfg().tool_wait_s);
        loop {
            let notified = self.hub.changed.notified();
            if let Some(found) = look()? {
                return Ok(found);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ApiError::new(503, format!("{what} is not up after {:.0}s", self.cfg().tool_wait_s)));
            }
            let _ = tokio::time::timeout(left.min(Duration::from_millis(500)), notified).await;
        }
    }

    async fn wait_for_verb(&self, tool: &str, verb: &str, user: bool) -> Result<(String, Verb), ApiError> {
        let find = || -> Result<Option<(String, Verb)>, ApiError> {
            let tools = if user { self.tools() } else { self.service_tools() };
            let entry = tools.get(tool).ok_or_else(|| ApiError::not_installed(tool))?;
            Ok(entry.verbs.iter().find(|(_, v)| v.verb == verb).cloned())
        };
        self.wait_up(&format!("tool {tool:?}"), || match find()? {
            None if self.tool_settled(tool) => {
                // The service may have turned ready since the look above.
                find()?.map(Some).ok_or_else(|| ApiError::new(404, format!("Unknown verb {verb:?} for domain {tool:?}")))
            }
            found => Ok(found),
        })
        .await
    }

    /// True when every enabled service behind `tool` has sent its `ready` (or was refused).
    fn tool_settled(&self, tool: &str) -> bool {
        let load = self.read_load();
        let names: BTreeSet<&String> = load.plugins.iter().flat_map(|p| &p.tools).filter(|t| t.name == tool).flat_map(|t| &t.services).collect();
        load.plugins.iter().flat_map(|p| &p.services).filter(|s| s.enabled && names.contains(&s.name)).all(|s| self.settled(s))
    }

    /// Whether a service has sent its `ready`, or was refused.
    fn settled(&self, spec: &loader::ServiceSpec) -> bool {
        use crate::hub::Status;
        matches!(self.hub.status(&spec.instance()), Some(Status::Ready | Status::Refused))
    }

    /// `POST /invoke`. `name` is a tool with a `{verb, args}` envelope, or a flat `<tool>_<verb>`.
    pub async fn invoke(&self, name: &str, args: Value, ctx: &CallContext) -> Result<String, ApiError> {
        let tools = if ctx.surface == Surface::Plugin { self.service_tools() } else { self.tools() };
        let (tool, verb, inner) = if tools.contains_key(name) || !name.contains('_') {
            let verb = args.get("verb").and_then(Value::as_str).map(str::to_string);
            let Some(verb) = verb else { return Err(ApiError::new(400, format!("{name}: missing 'verb'"))) };
            let inner = args.get("args").cloned().unwrap_or_else(|| json!({}));
            (name.to_string(), verb, inner)
        } else {
            let (t, v) = name.split_once('_').expect("checked above");
            (t.to_string(), v.to_string(), args)
        };
        if !inner.is_object() {
            return Err(ApiError::new(400, "'args' must be an object"));
        }
        if tool == crate::caller::LOOKUP_TOOL && verb == crate::caller::HARNESS_EVENT {
            // The event may move the caller's pid to a new session, as a clear does: the next
            // call asks reflection again rather than reading the old session from the cache.
            if let Some(pid) = ctx.pid {
                self.sessions.lock().unwrap_or_else(|p| p.into_inner()).retain(|(p, _), _| *p != Some(pid));
            }
        }
        // A restricted session may not run a verb on another node, by any route: a `node`
        // argument or a face's host.
        let face_host = tools.get(&tool).and_then(|e| e.verbs.iter().find(|(_, v)| v.verb == verb)).and_then(|(s, _)| s.strip_prefix(crate::faces::FACE_PREFIX));
        // `node` routes only for a face, which picks its host by it, and a tool that declares `node = true`.
        let routes_node = face_host.is_some() || self.read_load().plugins.iter().flat_map(|p| &p.tools).any(|t| t.name == tool && t.decl.node);
        let named = inner.get("node").and_then(Value::as_str).filter(|_| routes_node);
        let remote = [named, face_host].into_iter().flatten().find(|n| *n != "local" && *n != self.node);
        if let Some(why) = crate::modes::refusal(ctx.mode.as_deref(), &tool, &verb, remote) {
            tracing::info!("mode gate: refused {tool}.{verb}: {why}");
            return Err(ApiError::new(403, why));
        }
        if let Some(why) = self.level_refusal(&tool, &verb, &inner, ctx) {
            tracing::info!("level gate: refused {tool}.{verb}: {why}");
            return Err(ApiError::new(403, why));
        }
        let started = Instant::now();
        let plugin = tools.get(&tool).map(|e| e.plugin.clone());
        let result = self.invoke_local(&tool, &verb, inner, ctx, &tools).await;
        self.record_call(plugin, &tool, &verb, ctx, result.is_ok(), started);
        result
    }

    /// Why the caller's stamped level may not make this call (channels.md R125).
    pub(crate) fn level_refusal(&self, tool: &str, verb: &str, args: &Value, ctx: &CallContext) -> Option<String> {
        let level = awm_trust::stamped_level(ctx.caller.trust.as_deref(), ctx.caller.lane != Lane::Edge);
        let (contract, major) = crate::isolated::HARNESS_CONTRACT;
        let harness = self.providers(contract, major).iter().any(|o| o.name == tool);
        let names_other = awm_trust::Call::names_other(args);
        awm_trust::call_refusal(level, &awm_trust::Call { tool, verb, harness, names_other })
    }

    /// Make today's pick now unless the stored one is today's, then again at each local 03:00.
    /// Each MCP proxy sees the change on its next poll and tells its client.
    fn repick_daily(self: &Arc<Self>) {
        self.repick();
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        let gw = Arc::downgrade(self);
        rt.spawn(async move {
            loop {
                let now = chrono::Local::now();
                let wait = crate::pick::next_turnover(now).and_then(|t| (t - now).to_std().ok()).unwrap_or(Duration::from_secs(3600));
                tokio::time::sleep(wait).await;
                let Some(g) = gw.upgrade() else { return };
                g.repick();
            }
        });
    }

    fn repick(&self) {
        let today = crate::pick::pick_day(chrono::Local::now()).to_string();
        let pick = match Pick::load(&self.state).filter(|p| p.day == today) {
            Some(p) => p,
            None => {
                let (_, p) = crate::pick::today(&self.state, &self.listable());
                if let Err(e) = p.save(&self.state) {
                    tracing::warn!("pick not saved: {e}");
                }
                tracing::info!("pick for {today}: {:?}", p.tools);
                p
            }
        };
        *self.pick.write().unwrap_or_else(|p| p.into_inner()) = pick;
    }

    /// A page's call to its own plugin: `function` of a service that serves no tool. A tool's
    /// verbs answer only `/invoke`, which gates each by the caller's mode and level. A function has
    /// no such policy, so only a trusted caller in no restricted mode may call one.
    pub async fn page_call(&self, plugin: &str, page: &str, function: &str, mut args: Value, ctx: &CallContext) -> Result<Value, ApiError> {
        let level = awm_trust::stamped_level(ctx.caller.trust.as_deref(), ctx.caller.lane != Lane::Edge);
        if level != awm_trust::Level::Trusted || crate::modes::is_restricted(ctx.mode.as_deref()) {
            return Err(ApiError::new(403, "only a trusted caller may call a page's service"));
        }
        if self.page_dir(plugin, page).is_none() {
            return Err(ApiError::new(404, "no such page"));
        }
        if !args.is_object() {
            return Err(ApiError::new(400, "a page call's body is the arguments, a JSON object"));
        }
        let (service, timeout) = self.wait_for_function(plugin, function).await?;
        crate::caller::stamp(&mut args, &ctx.caller);
        args["_caller_plugin"] = json!(plugin);
        let body = CallBody { function: Some(function.into()), args, caller: Some(ctx.caller.clone()), ..CallBody::default() };
        let started = Instant::now();
        let result = self.dial(&service, &body, timeout).await;
        let mut ev = UsageEvent::new(plugin, Surface::Page);
        ev.name = Some(format!("{page} {function}"));
        ev.ok = Some(result.is_ok());
        ev.ms = Some(started.elapsed().as_millis() as u64);
        self.record_usage(ev);
        Ok(result?.0)
    }

    /// The service of `plugin` with no tool that has `function`, and the call's timeout.
    async fn wait_for_function(&self, plugin: &str, function: &str) -> Result<(String, Duration), ApiError> {
        self.wait_up(&format!("the service of {plugin:?}"), || {
            let load = self.read_load();
            let specs: Vec<_> = load.plugins.iter().filter(|p| p.name == plugin).flat_map(|p| &p.services).filter(|s| s.enabled && s.tools.is_empty()).collect();
            // Read before the functions: a service that settles in between is looked at again.
            let settled = specs.iter().all(|s| self.settled(s));
            for spec in &specs {
                let api = self.hub.api_of(&spec.instance());
                if let Some(f) = api["functions"].as_array().into_iter().flatten().find(|f| f["name"] == function) {
                    return Ok(Some((spec.name.clone(), Duration::from_secs_f64(f["timeout"].as_f64().unwrap_or(DEFAULT_CALL_TIMEOUT_S)))));
                }
            }
            if settled {
                return Err(ApiError::new(404, format!("no service of {plugin:?} answers its pages with {function:?}")));
            }
            Ok(None)
        })
        .await
    }

    /// Append `ev` to the usage log and publish it, as written, on `awm/usage`.
    pub fn record_usage(&self, ev: UsageEvent) {
        let written = self.usage.record(ev);
        let payload = serde_json::to_value(&written).unwrap_or(Value::Null);
        self.topics.publish(crate::telemetry::SERVICE, crate::telemetry::USAGE_TOPIC, &payload);
    }

    /// Publish a service's register or disconnect on `awm/services`.
    pub fn publish_service_event(&self, service: &str, plugin: &str, pid: Option<i64>, event: crate::telemetry::ServiceEvent) {
        let payload = crate::telemetry::service_payload(service, plugin, pid, event);
        self.topics.publish(crate::telemetry::SERVICE, crate::telemetry::SERVICES_TOPIC, &payload);
    }

    fn record_call(&self, plugin: Option<String>, tool: &str, verb: &str, ctx: &CallContext, ok: bool, started: Instant) {
        let Some(plugin) = plugin.filter(|_| verb != DESCRIBE) else { return };
        let mut ev = UsageEvent::new(plugin, ctx.surface);
        ev.tool = Some(tool.to_string());
        ev.verb = Some(verb.to_string());
        ev.name = ctx.plugin.clone();
        ev.ok = Some(ok);
        ev.ms = Some(started.elapsed().as_millis() as u64);
        // The mark the pick counts by: a call a session on this node made.
        ev.session = ctx.caller.session.clone().filter(|_| ctx.caller.lane == Lane::Local);
        self.record_usage(ev);
    }

    /// The isolated session that holds `token`, from the harness plugin, or None for a token
    /// it does not know.
    pub async fn holder_of(&self, token: &str) -> Result<Option<Holder>, ApiError> {
        if let Some(h) = self.tokens.get(token) {
            return Ok(Some(h));
        }
        let ctx = CallContext { plugin: Some(native::GATEWAY.into()), ..CallContext::local(self.node.clone(), Surface::Plugin) };
        let (contract, major) = crate::isolated::HARNESS_CONTRACT;
        let harness: Vec<String> = self.providers(contract, major).into_iter().map(|o| o.name).collect();
        let local: Vec<&String> = harness.iter().filter(|h| self.owner(h).is_some_and(|o| o.peer.is_none())).collect();
        if local.is_empty() {
            return Err(ApiError::new(503, format!("no {contract}@{major} plugin runs on this node")));
        }
        let mut failed = None;
        for tool in local {
            let envelope = json!({"verb": crate::isolated::PROVIDER_VERB, "args": {"token": token}});
            match self.invoke(tool, envelope, &ctx).await {
                Ok(text) => {
                    let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    if let Some(h) = Holder::from_answer(&answer) {
                        let h = Holder { harness: harness.clone(), ..h };
                        self.tokens.put(token, h.clone());
                        return Ok(Some(h));
                    }
                }
                Err(e) => failed = Some(e),
            }
        }
        // A harness that could not answer may hold the token: that is no answer, not "unknown".
        failed.map_or(Ok(None), Err)
    }

    /// A call from an isolated session: its whitelist, its own scope, and this node or the one host
    /// of a single-host tool.
    pub async fn invoke_isolated(&self, holder: &Holder, tool: &str, envelope: &Value) -> Result<String, ApiError> {
        let refuse = |why: String| ApiError::new(403, why);
        let Some(verb) = envelope.get("verb").and_then(Value::as_str) else {
            return Err(ApiError::new(400, format!("{tool}: missing 'verb'")));
        };
        if !holder.may_use(tool) {
            return Err(refuse(format!("tool {tool:?} is not on this isolated session's whitelist")));
        }
        let mut inner = envelope.get("args").cloned().filter(|a| !a.is_null()).unwrap_or_else(|| json!({}));
        let tools = self.tools();
        let ctx = CallContext {
            caller: holder.caller(&self.node),
            as_: None,
            surface: Surface::Mcp,
            plugin: None,
            mode: None,
            pid: None,
            stable: false,
        };
        if verb == DESCRIBE {
            let allowed: Vec<String> = holder.tools.get(tool).into_iter().flatten().filter(|v| holder.may(tool, v)).cloned().collect();
            let wanted: Vec<String> = match inner.get("verbs").and_then(Value::as_array) {
                Some(w) => w.iter().filter_map(Value::as_str).filter(|v| allowed.iter().any(|a| a == v)).map(str::to_string).collect(),
                None => allowed,
            };
            return self.invoke_local(tool, DESCRIBE, json!({"verbs": wanted}), &ctx, &tools).await;
        }
        if !holder.may(tool, verb) {
            return Err(refuse(format!("{tool}.{verb} is not on this isolated session's whitelist")));
        }
        let started = Instant::now();
        let result = async {
            let (service, found) = self.wait_for_verb(tool, verb, true).await?;
            crate::isolated::pin(holder, &found.spec, &mut inner).map_err(refuse)?;
            let declared = strip_stamps(&inner);
            if declared.get("node").and_then(Value::as_str).is_some_and(|n| n != "local" && n != self.node) {
                return Err(refuse(format!("an isolated session may not choose the node {tool} runs on")));
            }
            check_arguments(tool, verb, &found.spec, &declared)?;
            // A tool on one other node is the one remote call an isolated session may make.
            if let Some(host) = service.strip_prefix(crate::faces::FACE_PREFIX) {
                if host.contains(',') {
                    return Err(refuse(format!("an isolated session may not choose the node {tool} runs on")));
                }
                return self.remote_call(host, tool, verb, declared, &ctx, Face::User).await;
            }
            let timeout = found.spec.get("timeout").and_then(Value::as_f64).unwrap_or(DEFAULT_CALL_TIMEOUT_S);
            let body = CallBody { face: Face::User, ..call_body(tool, verb, inner, &ctx.caller, false) };
            let (value, _) = self.dial(&service, &body, Duration::from_secs_f64(timeout)).await?;
            Ok::<_, ApiError>(render(&value))
        }
        .await;
        self.record_call(tools.get(tool).map(|e| e.plugin.clone()), tool, verb, &ctx, result.is_ok(), started);
        result
    }

    async fn invoke_local(
        &self,
        tool: &str,
        verb: &str,
        inner: Value,
        ctx: &CallContext,
        tools: &BTreeMap<String, ToolEntry>,
    ) -> Result<String, ApiError> {
        let user = ctx.surface != Surface::Plugin;
        let Some(entry) = tools.get(tool) else { return Err(ApiError::not_installed(tool)) };
        if verb == DESCRIBE {
            if tool == native::TOOLS {
                if let Some(name) = inner.get("name").and_then(Value::as_str).filter(|n| !n.is_empty() && !is_native(n)) {
                    // One tool's schema, loaded or not, as its own describe gives it. Boxed: it recurses.
                    let filter = inner.get("verbs").map_or_else(|| json!({}), |v| json!({"verbs": v}));
                    return Box::pin(self.invoke(name, json!({"verb": DESCRIBE, "args": filter}), ctx)).await;
                }
            }
            let entry = if entry.verbs.is_empty() {
                // A caller asking for the schema of a starting tool waits for it like a call would.
                let _ = self.wait_for_verb(tool, "\u{0}", user).await;
                (if user { self.tools() } else { self.service_tools() }).get(tool).cloned().unwrap_or_else(|| entry.clone())
            } else {
                entry.clone()
            };
            let named = inner.get("name").and_then(Value::as_str).filter(|_| tool == native::TOOLS).and_then(|n| tools.get(n));
            let answer = match named {
                Some(native) => self.describe(native, inner.get("verbs"), ctx.surface == Surface::Mcp),
                None if tool == native::TOOLS && inner.get("verbs").is_none() => self.overview(ctx.surface == Surface::Mcp),
                None => self.describe(&entry, inner.get("verbs"), ctx.surface == Surface::Mcp),
            };
            return Ok(render(&answer));
        }
        if is_native(tool) {
            return self.native(tool, verb, &inner, ctx).await.map(|v| render(&v));
        }
        let (service, found) = self.wait_for_verb(tool, verb, user).await?;
        check_arguments(tool, verb, &found.spec, &inner)?;
        if let Some(host) = service.strip_prefix(crate::faces::FACE_PREFIX) {
            let host = inner.get("node").and_then(Value::as_str).unwrap_or(host).to_string();
            let mut inner = inner;
            inner.as_object_mut().map(|a| a.remove("node"));
            return self.remote_call(&host, tool, verb, inner, ctx, Face::User).await;
        }
        let mut inner = inner;
        crate::caller::stamp(&mut inner, &ctx.caller);
        let timeout = found.spec.get("timeout").and_then(Value::as_f64).unwrap_or(DEFAULT_CALL_TIMEOUT_S);
        let mut body = call_body(tool, verb, inner, &ctx.caller, ctx.stable);
        // A page calls through the gateway, and the callee reads the page's plugin as its caller.
        if let (Some(plugin), Some(args)) = (&ctx.plugin, body.args.as_object_mut()) {
            args.insert("_caller_plugin".into(), json!(plugin));
        }
        if user {
            body.face = Face::User;
        }
        // Held to the call's end: the token dies when the call returns.
        let minted = self.wants_identity(tool, verb, user).then(|| {
            let holder = self.hub.plugin_of(&service).unwrap_or_else(|| service.clone());
            self.identities.mint(&self.node, &holder, ctx, Duration::from_secs_f64(timeout))
        });
        body.token = minted.as_ref().map(|m| m.token.clone());
        let (value, experimental) = self.dial(&service, &body, Duration::from_secs_f64(timeout)).await?;
        drop(minted);
        if experimental {
            EXPERIMENTAL.try_with(|e| e.set(true)).ok();
        }
        Ok(render(&value))
    }

    /// Call a local service over its socket. Returns the result and the chain's experimental bit.
    /// `service` is a service name or one build's instance key. The experimental build answers
    /// when it is up, unless the call says `stable` and a stable build is up.
    pub async fn dial(&self, service: &str, body: &CallBody, timeout: Duration) -> Result<(Value, bool), CallError> {
        use awm_proto::mesh::{instance, instance_parts, Build};
        let service = instance_parts(service).0;
        let up = |build| self.hub.socket_of(&instance(service, build)).map(|socket| (socket, build));
        // A stable twin serves only the tools its kept build declared. A call by function names none.
        let serving = |build| up(build).filter(|_| build == Build::Experimental || body.function.is_some() || !self.stable_lacks(service, &body.tool));
        let chosen = if body.stable { serving(Build::Stable) } else { serving(Build::Experimental).or_else(|| serving(Build::Stable)) };
        let (socket, build) = match chosen {
            Some(found) => found,
            None if body.stable && up(Build::Stable).is_some() => {
                let error = format!("{} is only in {service}'s experimental build, and a `stable` call runs only stable builds. Call again without `stable`", body.tool);
                return Err(CallError::Refused { status: 503, error });
            }
            None if body.stable && up(Build::Experimental).is_some() => {
                return Err(CallError::Refused { status: 503, error: self.no_stable_build(service) });
            }
            None => return Err(CallError::NotUp(service.into())),
        };
        let target = crate::meshcall::Target::Local(Path::new(&socket));
        let failed = |_: &crate::meshcall::DialError| self.hub.plugin_of(&instance(service, build)).into_iter().for_each(|p| self.builds.failed(&p, build));
        let reply = crate::meshcall::call(&target, &self.catalogue.key, &self.node, service, body, timeout).await.inspect_err(failed).map_err(|e| match e {
            crate::meshcall::DialError::Timeout(secs) => CallError::Timeout { service: service.into(), function: body.verb.clone(), secs },
            crate::meshcall::DialError::Closed => CallError::Closed(service.into()),
            _ => CallError::NotUp(service.into()),
        })?;
        match reply {
            r if r.ok => Ok((r.result, r.experimental)),
            r => Err(match r.status {
                Some(status) if status != 500 => CallError::Refused { status, error: r.error.unwrap_or_default() },
                _ => CallError::Remote { error: r.error.unwrap_or_else(|| "call failed".into()), error_class: r.error_class },
            }),
        }
    }

    /// Whether `service` has a stable twin whose kept build does not serve `tool`. With no twin, a
    /// service registered as stable is the only one, and it serves what the plugin declares.
    fn stable_lacks(&self, service: &str, tool: &str) -> bool {
        let load = self.read_load();
        let twin = load.plugins.iter().flat_map(|p| &p.services).find(|s| s.name == service && s.build == awm_proto::mesh::Build::Stable);
        twin.is_some_and(|s| !s.tools.iter().any(|t| t == tool))
    }

    /// Rebuild this node's catalogue from the loaded plugins and their registered services.
    pub fn refresh_catalogue(&self) {
        let sdk_of = |service: &str| {
            let found = self.hub.services().into_iter().find(|s| awm_proto::mesh::instance_parts(&s.name).0 == service);
            found.map(|s| (s.sdk, self.hub.api_of(&s.name))).unwrap_or_default()
        };
        self.catalogue.refresh(&self.read_load().plugins, &self.hub.services(), &self.hub.verbs(), &sdk_of);
    }

    /// Run a user verb of `tool` on `node`, which serves it: the gateway dials the host's socket
    /// through the edge, as plugin `gateway` (mesh-wire § Faces).
    /// The edge socket, the build's socket name and the wake flag for a call to `entry` on `node`.
    /// Only an agent's MCP or CLI call wakes a sleeping node.
    pub(crate) fn edge_target(&self, node: &str, entry: &awm_proto::mesh::Entry, ctx: &CallContext) -> Result<(PathBuf, String, bool), ApiError> {
        let build = match entry.dial_build(ctx.stable) {
            Some(b) => b.build,
            None if ctx.stable && entry.builds.iter().any(|b| b.up) => {
                return Err(ApiError::new(503, format!("{} on {node}: {}", entry.service, self.no_stable_build(&entry.service))));
            }
            // A sleeping node lists no build up: the wake dials its first.
            None => entry.builds.first().map(|b| b.build).unwrap_or_default(),
        };
        let wake = matches!(ctx.surface, Surface::Mcp | Surface::Cli);
        Ok((self.catalogue.paths.edge(node), awm_proto::mesh::socket_name(&entry.service, build), wake))
    }

    /// Why a `stable` call to `service` is refused: only its experimental build is up.
    pub(crate) fn no_stable_build(&self, service: &str) -> String {
        let exclusive = self.read_load().plugins.iter().find(|p| p.services.iter().any(|s| s.name == service)).filter(|p| p.exclusive).map(|p| p.name.clone());
        match exclusive {
            Some(plugin) => format!("{service} runs only its experimental build while on trial, and a `stable` call runs only stable builds. `awm gateway stable --name {plugin}` switches it to its stable build for every caller; ask Tony first"),
            None => format!("{service} has no stable build up, and a `stable` call runs only stable builds. Call again without `stable`"),
        }
    }

    /// A call token for the gateway's call to `plugin` on `node`, and its first link.
    pub(crate) fn mint_for(&self, node: &str, plugin: &str, ctx: &CallContext, ttl: Duration) -> Result<(crate::tokens::Minted, Vec<awm_proto::mesh::Link>), ApiError> {
        let minted = self.identities.mint(&self.node, GATEWAY_PLUGIN, ctx, ttl);
        let chain = self.identities.link(&self.catalogue.key, &self.catalogue.node_keys(), &self.node, &minted.token, vec![], GATEWAY_PLUGIN, plugin, node);
        Ok((minted, chain.map_err(|e| ApiError::new(500, e.to_string()))?))
    }

    pub async fn remote_call(&self, node: &str, tool: &str, verb: &str, mut args: Value, ctx: &CallContext, face: Face) -> Result<String, ApiError> {
        let peers = self.catalogue.peers();
        let entry = peers.get(node).and_then(|c| c.entry(tool)).ok_or_else(|| ApiError::not_installed(tool))?;
        let Some(found) = entry.verb(verb).filter(|v| if face == Face::User { v.user } else { v.is_service() }) else {
            return Err(ApiError::new(404, format!("Unknown verb {verb:?} for domain {tool:?}")));
        };
        crate::files::upload(&mut args, &found.files).map_err(|e| ApiError::new(400, e))?;
        let (edge, socket, wake) = self.edge_target(node, entry, ctx)?;
        let target = crate::meshcall::Target::Edge { edge: &edge, socket, wake };
        let mut body = CallBody { face, ..call_body(tool, verb, strip_stamps(&args), &ctx.caller, ctx.stable) };
        // The host reads the caller only from the token's chain (mesh-wire § Faces): held to the call's end.
        body.caller = None;
        let timeout = Duration::from_secs_f64(found.spec.get("timeout").and_then(Value::as_f64).unwrap_or(DEFAULT_CALL_TIMEOUT_S));
        let (minted, chain) = self.mint_for(node, &entry.plugin, ctx, timeout)?;
        (body.token, body.chain) = (Some(minted.token.clone()), chain);
        let reply = crate::meshcall::call(&target, &self.catalogue.key, &self.node, &entry.service, &body, timeout)
            .await
            .map_err(|e| ApiError::new(502, format!("{tool} on {node}: {e}")))?;
        if reply.experimental {
            EXPERIMENTAL.try_with(|e| e.set(true)).ok();
        }
        if reply.ok {
            return Ok(render(&reply.result));
        }
        Err(match reply.status {
            Some(status) if status != 500 => ApiError::new(status, reply.error.unwrap_or_default()),
            _ => ApiError { status: 500, detail: json!({"error": reply.error, "error_class": reply.error_class}) },
        })
    }

    /// Whether an agent call to `tool`'s `verb` carries an identity token: its manifest says
    /// `identity = true` on the service verb.
    fn wants_identity(&self, tool: &str, verb: &str, user: bool) -> bool {
        let load = self.read_load();
        let Some(decl) = load.plugins.iter().flat_map(|p| &p.tools).find(|t| t.name == tool).map(|t| &t.decl) else { return false };
        let of = if user { decl.user_verbs().find(|u| u.name == verb).map(|u| u.of) } else { Some(verb) };
        of.and_then(|v| decl.verb.get(v)).is_some_and(|d| d.identity)
    }

    /// Count the answer to `function` that the build `instance` reports, and promote the
    /// experimental build when it is due.
    pub fn answered(&self, instance: &str, function: &str) {
        let Some(plugin) = self.hub.plugin_of(instance) else { return };
        if !self.builds.answered(&plugin, function, awm_proto::mesh::instance_parts(instance).1) {
            return;
        }
        // An exclusive plugin serves one build, so a promotion restarts it: that waits for a window.
        if self.read_load().plugins.iter().any(|p| p.name == plugin && p.exclusive) {
            self.builds.hold_pending(&plugin);
            tracing::info!("{plugin}: the experimental build earned promotion; it lands at the next release, restart or `gateway swap`");
            return;
        }
        let Some(gw) = self.me.upgrade() else { return };
        let plugin = plugin.to_string();
        tokio::spawn(async move {
            match gw.builds.promote(&plugin) {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => {
                    tracing::error!("promoting {plugin}: {e}");
                    return;
                }
            }
            tracing::info!("{plugin}: the experimental build is now stable");
            if let Err(e) = gw.reload(&ReloadRequest { restart: vec![plugin.clone()], force: false }).await {
                tracing::error!("reload after promoting {plugin}: {}", e.detail);
            }
        });
    }

    /// `gateway swap` and `gateway stable`: change a plugin's builds, then restart it.
    pub async fn set_build(&self, verb: &str, plugin: &str, version: Option<&str>) -> Result<Value, ApiError> {
        let changed = match (verb, version) {
            ("swap", Some(v)) => self.builds.swap(plugin, v),
            ("swap", None) => Err("swap needs `version`".into()),
            _ => self.builds.pin_stable(plugin),
        };
        changed.map_err(|e| ApiError::new(400, e))?;
        let report = self.reload(&ReloadRequest { restart: vec![plugin.to_string()], force: false }).await?;
        Ok(json!({"plugin": plugin, "builds": self.builds.get(plugin), "reload": report}))
    }

    /// A peer's catalogue changed what it serves: reload the faces and the calls that need them.
    pub fn reload_faces(self: &Arc<Self>) {
        let gw = self.clone();
        tokio::spawn(async move {
            if let Err(e) = gw.reload_needs().await {
                tracing::warn!("faces after a peer's catalogue: {}", e.detail);
            }
        });
    }

    /// `POST /invoke` with the chain's experimental bit: true when any build the call reached
    /// was experimental.
    pub async fn invoke_marked(&self, name: &str, args: Value, ctx: &CallContext) -> Result<Invoked, ApiError> {
        let mark = std::cell::Cell::new(false);
        let text = EXPERIMENTAL.scope(mark, async { (self.invoke(name, args, ctx).await, EXPERIMENTAL.with(|e| e.get())) }).await;
        let (text, experimental) = text;
        Ok(Invoked { text: text?, experimental })
    }
}

tokio::task_local! {
    /// Set when a call reached an experimental build, for [`Gateway::invoke_marked`].
    static EXPERIMENTAL: std::cell::Cell<bool>;
}

/// An `/invoke` answer: the rendered result and the chain's experimental bit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invoked {
    pub text: String,
    pub experimental: bool,
}

/// A call body as the gateway sends it, with the agent behind it.
fn call_body(tool: &str, verb: &str, args: Value, caller: &Caller, stable: bool) -> CallBody {
    CallBody { tool: tool.into(), verb: verb.into(), args, stable, caller: Some(caller.clone()), ..CallBody::default() }
}

/// A result as `/invoke` returns it: a string verbatim, anything else as indented JSON.
pub fn render(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// One `{verb, args}` tool of the MCP list.
fn domain_tool(name: &str, verbs: Vec<VerbLine>, runs: &str) -> Value {
    let lines: Vec<String> = verbs
        .iter()
        .map(|(v, s, args)| {
            let args: Vec<String> = args.iter().map(|(n, r)| if *r { n.clone() } else { format!("{n}?") }).collect();
            format!("- {v}({}): {}", args.join(", "), one_line(s))
        })
        .collect();
    let mut names: Vec<&str> = verbs.iter().map(|(v, _, _)| v.as_str()).collect();
    if !names.contains(&DESCRIBE) {
        names.push(DESCRIBE);
    }
    json!({
        "name": name,
        "description": format!(
            "The '{name}' tool. Call with {{verb, args}}; verb='describe' (optionally args={{verbs:[<name>, ...]}}) returns full parameter schemas. Verbs, with arguments (? marks optional):\n{}\n{runs}",
            lines.join("\n")),
        "inputSchema": {"type": "object", "properties": {
            "verb": {"type": "string", "enum": names,
                     "description": "The operation to run. verb='describe' (optionally args={verbs:[<name>, ...]}) returns parameter schemas."},
            "args": {"type": "object",
                     "description": "Arguments for the chosen verb. An unknown argument is an error that returns the verb's schema."},
            "stable": {"type": "boolean",
                       "description": "Optional. Run only stable builds along the whole call, with no experimental notice."},
        }, "required": ["verb"]},
    })
}

/// Whether a verb lists on MCP: a manifest `surfaces` list that leaves out `mcp` hides it.
fn on_mcp(spec: &Value) -> bool {
    spec.get("surfaces").and_then(Value::as_array).is_none_or(|s| s.iter().any(|v| v == "mcp"))
}

fn summary(spec: &Value) -> String {
    spec.get("description").and_then(Value::as_str).unwrap_or("").to_string()
}

/// The first sentence of the first line, cut at a word boundary past 160 characters.
fn one_line(s: &str) -> String {
    const CAP: usize = 160;
    let line = s.lines().next().unwrap_or("").trim();
    let end = line.match_indices(". ").map(|(i, _)| i).find(|&i| ends_sentence(&line[..i])).map_or(line.len(), |i| i + 1);
    let sentence = &line[..end];
    if sentence.chars().count() <= CAP {
        return sentence.to_string();
    }
    let head: String = sentence.chars().take(CAP).collect();
    let cut = head.rfind(' ').unwrap_or(head.len());
    format!("{}...", head[..cut].trim_end_matches([',', ';', ':']))
}

/// Whether a period after `before` ends a sentence: not after a one-letter word, as in "e.g.".
fn ends_sentence(before: &str) -> bool {
    before.rsplit([' ', '.', '(']).next().is_none_or(|w| w.chars().count() > 1)
}

/// Each param in declared order, with whether it is required.
fn args(spec: &Value) -> Vec<(String, bool)> {
    spec.get("params")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let name = p.get("name").and_then(Value::as_str)?.to_string();
            Some((name, p.get("required").and_then(Value::as_bool).unwrap_or(false)))
        })
        .collect()
}

/// A manifest's type name as a JSON Schema type.
fn json_type(name: &str) -> &'static str {
    match name {
        "integer" | "int" => "integer",
        "number" | "float" => "number",
        "boolean" | "bool" => "boolean",
        "object" | "dict" => "object",
        "array" | "list" => "array",
        _ => "string",
    }
}

/// A verb's params as JSON Schema. A param's `type` is one name or a list of names, so it may take more than one.
fn input_schema(spec: &Value) -> Value {
    let mut props = serde_json::Map::new();
    let mut req = Vec::new();
    for p in spec.get("params").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = p.get("name").and_then(Value::as_str) else { continue };
        let ty = match p.get("type") {
            Some(Value::Array(types)) => {
                let mut named: Vec<&str> = Vec::new();
                for t in types.iter().map(|t| json_type(t.as_str().unwrap_or("string"))) {
                    if !named.contains(&t) {
                        named.push(t);
                    }
                }
                if named.len() == 1 { json!(named[0]) } else { json!(named) }
            }
            other => json!(json_type(other.and_then(Value::as_str).unwrap_or("string"))),
        };
        props.insert(name.into(), json!({"type": ty, "description": p.get("description").cloned().unwrap_or(json!(""))}));
        if p.get("required").and_then(Value::as_bool).unwrap_or(false) {
            req.push(name.to_string());
        }
    }
    json!({"type": "object", "properties": props, "required": req})
}

/// The args without the `_caller_*` keys the gateway stamps, which no verb declares.
fn strip_stamps(args: &Value) -> Value {
    let mut out = args.clone();
    if let Some(m) = out.as_object_mut() {
        m.retain(|k, _| !k.starts_with("_caller"));
    }
    out
}

/// Refuse an argument the verb does not declare, with the verb's schema (as today's gateway).
fn check_arguments(tool: &str, verb: &str, spec: &Value, args: &Value) -> Result<(), ApiError> {
    let Some(params) = spec.get("params").and_then(Value::as_array) else { return Ok(()) };
    let known: Vec<&str> = params.iter().filter_map(|p| p.get("name").and_then(Value::as_str)).collect();
    // The stamp drops these, so a caller that sends one is not refused for it. A forged `_caller_trust` is.
    let dropped = ["_caller_pid", "_caller_session", "_caller_plugin"];
    let unknown: Vec<&String> = args
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .filter(|k| !known.contains(&k.as_str()) && !dropped.contains(&k.as_str()))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    Err(ApiError {
        status: 400,
        detail: json!({
            "error": format!("{tool}.{verb}: unknown argument(s): {}", unknown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
            "schema": input_schema(spec),
        }),
    })
}

fn load_plugins(
    state: &Path,
    cfg: &Config,
    peers: &BTreeMap<String, awm_proto::mesh::NodeCatalogue>,
    builds: &crate::builds::Builds,
    failed_installs: &BTreeMap<String, (String, String)>,
) -> LoadResult {
    let peer_tools = &crate::faces::peer_tools(peers);
    let enabled: HashMap<String, bool> = std::fs::read_to_string(state.join("enabled.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let reserved = cfg.reserved.clone();
    let wants = |p: &str| cfg.wants(p);
    let wants_service = |p: &str, s: &str| cfg.wants_service(p, s);
    let core_roots = cfg.core_root_dirs(state);
    let mut plugin_roots = cfg.plugin_roots.clone();
    plugin_roots.push(crate::install::installed_root(state));
    let mut load = loader::load(&loader::LoadInput {
        wants: &wants,
        wants_service: &wants_service,
        core_roots: &core_roots,
        plugin_roots: &plugin_roots,
        profiles: &cfg.profiles,
        reserved: &reserved,
        enabled: &enabled,
        peer_tools,
        failed_installs,
    });
    let pins = cfg.workspace_dir(state).join(PLUGIN_PINS);
    crate::lifecycle::stamp_all(&mut load, &core_roots, &pins);
    load.homes = homes(&load, state, &awm_projects::Projects::of(&cfg.workspace_dir(state)));
    builds.add_twins(&mut load, &pins);
    crate::faces::add(&mut load, peers, &awm_proto::mesh::Paths::new(state).faces());
    load
}

/// What a caller outside a private project reads in place of a plugin's or its service's `name`:
/// a failed one still shows in a health check. A service keeps its build's suffix.
pub(crate) fn alias(hidden: &BTreeSet<String>, plugin: &str, name: &str) -> Option<String> {
    let at = hidden.iter().position(|h| h == plugin)?;
    Some(format!("private-{}{}", at + 1, name.find('.').map_or("", |dot| &name[dot..])))
}

/// The project and scope of each plugin that has one.
fn homes(load: &LoadResult, state: &Path, projects: &awm_projects::Projects) -> BTreeMap<String, Home> {
    let held = load.dirs().filter_map(|(name, dir)| Some((name.to_string(), Home::holding(projects, dir)?)));
    let pinned = crate::install::Pins::load(state).plugin.into_iter().filter_map(|p| Some((p.name, p.home?)));
    held.chain(pinned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_tool_verb_lines() {
        let long = format!("{} tail. More.", "word ".repeat(40));
        let rows: [(&str, &[(&str, bool)], &str); 5] = [
            ("Rank hits. Open one with get.", &[("query", true), ("max", false)], "- v(query, max?): Rank hits."),
            ("No arguments.", &[], "- v(): No arguments."),
            ("Find items, e.g. notes. Then more.\nSecond line.", &[], "- v(): Find items, e.g. notes."),
            ("Ends without a period", &[("a", false)], "- v(a?): Ends without a period"),
            (&long, &[], &format!("- v(): {}...", "word ".repeat(32).trim_end())),
        ];
        for (summary, args, want) in rows {
            let args = args.iter().map(|(n, r)| (n.to_string(), *r)).collect();
            let tool = domain_tool("t", vec![("v".into(), summary.into(), args)], "");
            let desc = tool["description"].as_str().unwrap();
            assert!(desc.lines().any(|l| l == want), "{want:?} not in {desc}");
        }
    }
}
