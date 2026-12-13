//! Being a service: register, `ready` and the control WebSocket, the verbs and sessions the
//! mesh socket serves ([`crate::serve`]), and the mount (contract § Service wire protocol,
//! `docs/mcp-curation/mesh-wire.md`). The twin of `gatewayclient/adapter.py`.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use awm_proto::manifest::{Manifest, ToolDecl, MANIFEST_FILE};
use awm_proto::mesh::{Build, CallerList, Identity, NodeKeys, Paths, GATEWAY_PLUGIN};
use awm_proto::Caller;
use futures_util::{FutureExt, SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message;

use crate::cancel::CancelToken;
use crate::hub::{Bridge, Hub, HubError};
use crate::mesh::Watched;

pub(crate) type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type Handler = Arc<dyn Fn(Call) -> BoxFut<Result<Value, VerbError>> + Send + Sync>;
pub(crate) type SessionHandler = Arc<dyn Fn(Session) -> BoxFut<anyhow::Result<()>> + Send + Sync>;

pub const TRUST_KEY: &str = "_caller_trust";
pub const SCOPE_KEY: &str = "_caller_scope";
pub const PLUGIN_KEY: &str = "_caller_plugin";
/// Every argument the SDK sets from the caller starts with it.
pub const CALLER_PREFIX: &str = "_caller_";
/// How many payloads wait for one slow subscriber before it is dropped.
const EMIT_BACKLOG: usize = 1024;

/// A verb's failure, as the reply's `error` and `error_class`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerbError {
    pub message: String,
    pub error_class: String,
}

impl VerbError {
    pub fn new(error_class: impl Into<String>, message: impl Into<String>) -> Self {
        Self { message: message.into(), error_class: error_class.into() }
    }

    /// A usage error: bad or missing arguments.
    pub fn value(message: impl Into<String>) -> Self {
        Self::new("ValueError", message)
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self::new("RuntimeError", message)
    }

    /// An `anyhow` error with its context chain, for `.map_err(VerbError::from_anyhow)`.
    pub fn from_anyhow(e: anyhow::Error) -> Self {
        Self::runtime(format!("{e:#}"))
    }

    /// A refusal: the caller may not do this.
    pub fn permission(message: impl Into<String>) -> Self {
        Self::new("PermissionError", message)
    }
}

impl std::fmt::Display for VerbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl<E: std::error::Error + Send + Sync + 'static> From<E> for VerbError {
    fn from(e: E) -> Self {
        Self::runtime(e.to_string())
    }
}

/// What the gateway told this process when it spawned it.
#[derive(Debug, Clone)]
pub struct Env {
    pub hub_url: String,
    pub service: String,
    /// `AWM_PLUGIN`, else the service name.
    pub plugin: String,
    pub node: String,
    pub awm_dir: PathBuf,
    pub token_file: Option<PathBuf>,
    pub build: Build,
    /// The mesh socket the service listens on.
    pub socket: PathBuf,
    pub key_file: PathBuf,
    /// The plugin folder, which holds `awm-plugin.toml`.
    pub plugin_dir: Option<PathBuf>,
}

impl Env {
    /// A stable build of `service` under `awm_dir`, its plugin named alike, with the default
    /// socket and key file.
    pub fn new(hub_url: &str, service: &str, node: &str, awm_dir: impl Into<PathBuf>) -> Self {
        let awm_dir = awm_dir.into();
        let paths = Paths::new(&awm_dir);
        Self {
            hub_url: hub_url.trim_end_matches('/').to_string(),
            service: service.into(),
            plugin: service.into(),
            node: node.into(),
            socket: paths.socket(service, Build::Stable),
            key_file: paths.plugin_key(service),
            awm_dir,
            token_file: None,
            build: Build::Stable,
            plugin_dir: None,
        }
    }

    /// The service's own state directory, `<AWM_DIR>/services/<service>`, as the Python services keep it.
    pub fn state_dir(&self) -> PathBuf {
        self.awm_dir.join("services").join(&self.service)
    }

    /// Read `AWM_HUB_URL`, `AWM_SERVICE_NAME`, `AWM_PLUGIN`, `AWM_NODE_NAME`, `AWM_DIR`,
    /// `AWM_HUB_TOKEN_FILE`, `AWM_BUILD`, `AWM_SOCKET`, `AWM_PLUGIN_KEY_FILE` and `AWM_PLUGIN_DIR`.
    pub fn from_env() -> anyhow::Result<Self> {
        let var = |n: &str| std::env::var(n).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let hub_url = var("AWM_HUB_URL").ok_or_else(|| anyhow::anyhow!("AWM_HUB_URL is not set; cannot reach the gateway"))?;
        let service = var("AWM_SERVICE_NAME").ok_or_else(|| anyhow::anyhow!("AWM_SERVICE_NAME is not set"))?;
        let build = match var("AWM_BUILD") {
            None => Build::Stable,
            Some(b) => Build::parse(&b).ok_or_else(|| anyhow::anyhow!("AWM_BUILD {b:?} is neither stable nor experimental"))?,
        };
        let mut env = Self::new(&hub_url, &service, &crate::config::node_name(), crate::config::awm_dir());
        let paths = Paths::new(&env.awm_dir);
        env.plugin = var("AWM_PLUGIN").unwrap_or(service);
        env.build = build;
        env.socket = var("AWM_SOCKET").map(PathBuf::from).unwrap_or_else(|| paths.socket(&env.service, build));
        env.key_file = var("AWM_PLUGIN_KEY_FILE").map(PathBuf::from).unwrap_or_else(|| paths.plugin_key(&env.plugin));
        env.token_file = var("AWM_HUB_TOKEN_FILE").map(PathBuf::from);
        env.plugin_dir = var("AWM_PLUGIN_DIR").map(PathBuf::from);
        Ok(env)
    }
}

/// The running service, as handlers and background tasks reach it. Cloning shares it.
#[derive(Clone)]
pub struct Context(Arc<CtxInner>);

struct CtxInner {
    env: Env,
    hub: Hub,
    /// The live control connection's outbox, with the connection's number.
    link: Mutex<Option<(u64, mpsc::UnboundedSender<String>)>>,
    /// The subscribers of each emit topic.
    topics: Mutex<HashMap<String, Vec<mpsc::Sender<String>>>>,
    /// A test's copy of every emit.
    tap: Mutex<Option<mpsc::UnboundedSender<String>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Context {
    fn new(env: Env) -> Self {
        let hub = Hub::new(&env.awm_dir, &env.node, &env.plugin, &env.key_file);
        Self(Arc::new(CtxInner { env, hub, link: Mutex::default(), topics: Mutex::default(), tap: Mutex::default() }))
    }

    pub fn env(&self) -> &Env {
        &self.0.env
    }

    pub fn hub(&self) -> &Hub {
        &self.0.hub
    }

    fn outbox(&self) -> Option<mpsc::UnboundedSender<String>> {
        lock(&self.0.link).as_ref().map(|(_, tx)| tx.clone())
    }

    /// Whether the control connection is up now.
    pub fn connected(&self) -> bool {
        self.outbox().is_some()
    }

    /// Publish `payload` on `topic` to every subscriber now connected. Best effort: false when
    /// nobody got it. A subscriber too slow to keep up is dropped, and reconnects.
    pub fn emit(&self, topic: &str, payload: impl Serialize) -> bool {
        let payload = serde_json::to_value(payload).unwrap_or(Value::Null);
        let tapped = lock(&self.0.tap).as_ref().is_some_and(|t| t.send(json!({"kind": "emit", "topic": topic, "payload": payload}).to_string()).is_ok());
        let line = payload.to_string();
        let mut topics = lock(&self.0.topics);
        let Some(subs) = topics.get_mut(topic) else { return tapped };
        subs.retain(|tx| tx.try_send(line.clone()).is_ok());
        if subs.is_empty() {
            topics.remove(topic);
            return tapped;
        }
        true
    }

    /// A new subscriber to `topic`.
    pub(crate) fn listen(&self, topic: &str) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel(EMIT_BACKLOG);
        lock(&self.0.topics).entry(topic.to_string()).or_default().push(tx);
        rx
    }

    /// Send `frame` on the control connection. False while it is down.
    fn control(&self, frame: Value) -> bool {
        self.outbox().is_some_and(|tx| tx.send(frame.to_string()).is_ok())
    }

    /// Count one background run of `name` on the control connection. Never fails: while the
    /// connection is down the count is lost.
    pub fn usage(&self, name: &str, ok: bool, ms: u64) {
        if !self.control(json!({"kind": "usage", "surface": "background", "name": name, "ok": ok, "ms": ms})) {
            tracing::debug!("background usage for {name:?} dropped: the control connection is down");
        }
    }

    /// Tell the gateway this build answered a call to `function`, toward its promotion.
    pub(crate) fn answered(&self, function: &str) {
        self.control(json!({"kind": "answered", "function": function}));
    }

    /// Run `work` in the background, fire and forget. A failure is logged under `name`.
    pub fn spawn(&self, name: &str, work: impl Future<Output = anyhow::Result<()>> + Send + 'static) -> tokio::task::JoinHandle<()> {
        let name = name.to_string();
        tokio::spawn(async move {
            if let Err(e) = work.await {
                tracing::warn!("background task {name} failed: {e:#}");
            }
        })
    }

    /// Run `work` as one background run of `job`, counted with its outcome and duration.
    pub async fn background<T, E>(&self, job: &str, work: impl Future<Output = Result<T, E>>) -> Result<T, E> {
        let started = Instant::now();
        let out = work.await;
        self.usage(job, out.is_ok(), started.elapsed().as_millis() as u64);
        out
    }
}

/// One inbound call, as its handler gets it.
pub struct Call {
    pub tool: String,
    pub verb: String,
    pub args: Value,
    /// Who called: the node the connection came from, its lane, and the calling session.
    pub caller: Caller,
    /// The calling plugin, proved by its key. `gateway` for an agent's call.
    pub plugin: String,
    pub cancel: CancelToken,
    pub ctx: Context,
    /// The identity of a call that carried a token (`identity.md`).
    pub identity: Option<Identity>,
}

impl Call {
    pub fn hub(&self) -> &Hub {
        self.ctx.hub()
    }

    /// One argument, decoded. Absent or null is None; a value of the wrong type is a usage error.
    pub fn arg<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, VerbError> {
        match self.args.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|e| VerbError::value(format!("{}: argument {name}: {e}", self.verb))),
        }
    }

    /// One argument the verb cannot run without.
    pub fn req<T: DeserializeOwned>(&self, name: &str) -> Result<T, VerbError> {
        self.arg(name)?.ok_or_else(|| VerbError::value(format!("{}: missing required argument(s): {name}.", self.verb)))
    }

    pub fn str_arg(&self, name: &str) -> Option<&str> {
        self.args.get(name).and_then(Value::as_str)
    }

    /// `_caller_trust`: the calling session's level.
    pub fn caller_trust(&self) -> Option<&str> {
        self.str_arg(TRUST_KEY)
    }

    /// The level the call runs at. A call with no `_caller_trust` is untrusted.
    pub fn level(&self) -> awm_trust::Level {
        awm_trust::stamped_level(self.caller_trust(), false)
    }

    pub fn trusted(&self) -> bool {
        self.level() == awm_trust::Level::Trusted
    }

    /// `_caller_scope`: the calling session's `<project>/<scope>`.
    pub fn caller_scope(&self) -> Option<&str> {
        self.str_arg(SCOPE_KEY)
    }

    /// The R9 id of the calling session, from its token or the gateway.
    pub fn caller_session(&self) -> Option<&str> {
        self.caller.session.as_deref().filter(|s| !s.is_empty())
    }

    /// The node the calling session runs on: where its token was minted, else where the call came from.
    pub fn caller_node(&self) -> &str {
        self.caller.origin.as_deref().unwrap_or(&self.caller.node)
    }

    /// The plugin that made the call, or None for an agent's call through the gateway.
    pub fn caller_plugin(&self) -> Option<&str> {
        (self.plugin != GATEWAY_PLUGIN).then_some(self.plugin.as_str())
    }

    /// Whether the call came from another node: over an edge, or relayed by a plugin here.
    pub fn remote(&self) -> bool {
        self.caller.off_node()
    }

    /// The args without the `_caller_*` arguments the SDK sets.
    pub fn declared_args(&self) -> Value {
        let mut a = self.args.clone();
        if let Some(m) = a.as_object_mut() {
            m.retain(|k, _| !k.starts_with(CALLER_PREFIX));
        }
        a
    }
}

/// One direct session a caller opened, as its handler gets it.
pub struct Session {
    pub kind: String,
    /// The caller's opening.
    pub init: Value,
    pub caller: Caller,
    /// The calling plugin, proved by its key.
    pub plugin: String,
    pub ctx: Context,
    pub identity: Option<Identity>,
    pub(crate) bridge: Mutex<Option<Bridge>>,
}

impl Session {
    /// This service's end of the session, once.
    pub async fn open_bridge(&self) -> Result<Bridge, HubError> {
        lock(&self.bridge).take().ok_or_else(|| HubError::transport(&format!("session {}", self.kind), "the bridge is already open"))
    }
}

pub(crate) struct Verb {
    pub function: String,
    pub tool: String,
    pub verb: String,
    spec: Value,
    handler: Handler,
}

/// A plugin service: its verbs, sessions and mount, and the loop that serves them.
pub struct Service {
    ctx: Context,
    verbs: Vec<Verb>,
    sessions: BTreeMap<String, SessionHandler>,
    api: serde_json::Map<String, Value>,
    mount: Option<(u16, axum::Router)>,
    on_start: Option<BoxFut<anyhow::Result<()>>>,
    on_ready: Option<BoxFut<()>>,
    on_shutdown: Option<BoxFut<()>>,
}

/// The init gate: None while `on_start` runs, then its outcome.
type Gate = watch::Receiver<Option<Result<(), String>>>;

/// What the socket and the control loop serve from.
pub(crate) struct Shared {
    pub ctx: Context,
    pub verbs: HashMap<String, Verb>,
    pub sessions: BTreeMap<String, SessionHandler>,
    gate: Gate,
    init_wait: Duration,
    manifest: Option<Manifest>,
    pub callers: Watched<CallerList>,
    pub nodes: Watched<NodeKeys>,
    pub nonces: awm_trust::mesh::Nonces,
    /// Each resolved token's identity, until it expires.
    pub tokens: Mutex<HashMap<String, Identity>>,
    /// The private marks, which keep a marked project from every other node.
    pub marks: awm_trust::privacy::Marks,
}

impl Shared {
    fn new(ctx: Context, verbs: Vec<Verb>, sessions: BTreeMap<String, SessionHandler>, gate: Gate, init_wait: Duration) -> anyhow::Result<Self> {
        let env = ctx.env();
        let manifest = match &env.plugin_dir {
            None => None,
            Some(dir) => {
                let path = dir.join(MANIFEST_FILE);
                let text = std::fs::read_to_string(&path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
                Some(Manifest::parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?)
            }
        };
        let paths = Paths::new(&env.awm_dir);
        let marks = awm_trust::privacy::Marks::new(&env.awm_dir, &crate::config::workspace_root());
        Ok(Self {
            callers: Watched::new(paths.callers(&env.service)),
            nodes: Watched::new(paths.nodes()),
            verbs: verbs.into_iter().map(|v| (v.function.clone(), v)).collect(),
            ctx,
            sessions,
            gate,
            init_wait,
            manifest,
            nonces: Default::default(),
            tokens: Mutex::default(),
            marks,
        })
    }

    /// The handler of `tool`'s `verb`, by its name or the flat name it is published as.
    pub fn verb(&self, tool: &str, verb: &str) -> Option<&Verb> {
        let flat = format!("{tool}_{verb}");
        self.verbs.values().find(|v| (v.tool == tool && v.verb == verb) || v.spec["tool"] == flat.as_str())
    }

    /// The manifest's declaration of `tool`.
    pub fn tool(&self, tool: &str) -> Option<&ToolDecl> {
        self.manifest.as_ref()?.tool.iter().find(|t| t.name == tool)
    }
}

enum Stop {
    /// Stand down: the gateway said so, or another instance holds the name.
    GiveUp(String),
    Retry(String),
}

impl Service {
    /// A service named by the environment the gateway spawned it with ([`Env::from_env`]).
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Self::new(Env::from_env()?))
    }

    pub fn new(env: Env) -> Self {
        Self { ctx: Context::new(env), verbs: vec![], sessions: BTreeMap::new(), api: serde_json::Map::new(), mount: None, on_start: None, on_ready: None, on_shutdown: None }
    }

    /// The handle handlers and background tasks emit and count through.
    pub fn context(&self) -> Context {
        self.ctx.clone()
    }

    /// Publish `tool`'s verb `name`. `params` is the contract's list of `{name, type, required,
    /// description, if_missing?}`. The handler's result is the reply's JSON `result`.
    pub fn verb<F, Fut, R>(mut self, tool: &str, name: &str, description: &str, params: Value, handler: F) -> Self
    where
        F: Fn(Call) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R, VerbError>> + Send + 'static,
        R: Serialize,
    {
        let taken = self.verbs.iter().any(|v| v.function == name);
        let function = if taken { format!("{tool}_{name}") } else { name.to_string() };
        let mut spec = json!({"name": function, "tool": format!("{tool}_{name}"), "description": description});
        if !params.is_null() {
            spec["params"] = params;
        }
        let handler: Handler = Arc::new(move |call| {
            let fut = handler(call);
            Box::pin(async move { fut.await.and_then(|r| serde_json::to_value(r).map_err(|e| VerbError::runtime(format!("result: {e}")))) })
        });
        self.verbs.push(Verb { function, tool: tool.into(), verb: name.into(), spec, handler });
        self
    }

    fn last_spec(&mut self) -> &mut Value {
        &mut self.verbs.last_mut().expect("call .verb() before setting its options").spec
    }

    /// The surfaces the last verb appears on, such as `["cli", "http"]` for a hook-only verb.
    pub fn surfaces<I, S>(mut self, surfaces: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let list: Vec<String> = surfaces.into_iter().map(|s| s.as_ref().to_string()).collect();
        self.last_spec()["surfaces"] = json!(list);
        self
    }

    /// The name the last verb is published as in the `ready` api and called by in a `fn` call
    /// or a `notify` frame, instead of the verb name.
    pub fn function(mut self, function: &str) -> Self {
        let entry = self.verbs.last_mut().expect("call .verb() before setting its options");
        entry.function = function.to_string();
        entry.spec["name"] = json!(function);
        self
    }

    /// The flat name the last verb publishes, instead of `<tool>_<verb>`. The gateway binds it
    /// to the longest tool of the plugin it starts with, and the rest is the verb.
    pub fn published_as(mut self, flat: &str) -> Self {
        self.last_spec()["tool"] = json!(flat);
        self
    }

    /// Keep the last verb off the MCP surface: a hook-only verb the CLI and HTTP still reach.
    pub fn hidden(self) -> Self {
        self.surfaces(["cli", "http"])
    }

    /// How long the gateway waits for the last verb's reply, instead of its default.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.last_spec()["timeout"] = json!(timeout.as_secs_f64());
        self
    }

    /// Serve direct sessions of `kind` on the mesh socket.
    pub fn session<F, Fut>(mut self, kind: &str, handler: F) -> Self
    where
        F: Fn(Session) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        self.sessions.insert(kind.into(), Arc::new(move |s| Box::pin(handler(s)) as BoxFut<anyhow::Result<()>>));
        self
    }

    /// Add a key to the `ready` api beside `functions` and `sessions`, such as `config`.
    pub fn api(mut self, key: &str, value: Value) -> Self {
        self.api.insert(key.into(), value);
        self
    }

    /// Declare an emit topic in the `ready` api's `emitters`, as `{topic, description?}`.
    pub fn emitter(mut self, topic: &str, description: Option<&str>) -> Self {
        let mut e = json!({"topic": topic});
        if let Some(d) = description {
            e["description"] = json!(d);
        }
        let list = self.api.entry("emitters").or_insert_with(|| json!([]));
        if let Some(a) = list.as_array_mut() {
            a.push(e);
        }
        self
    }

    /// Run `hook` once, after the first `ready` frame is queued: work that must start only once
    /// the service is reachable, such as a loop that calls the gateway.
    pub fn on_ready(mut self, hook: impl Future<Output = ()> + Send + 'static) -> Self {
        self.on_ready = Some(Box::pin(hook));
        self
    }

    /// Serve `router` on loopback and register it as the mount the gateway serves at `/s/<service>/`.
    pub fn mount(mut self, router: axum::Router) -> Self {
        self.mount = Some((0, router));
        self
    }

    /// [`Service::mount`] on a chosen loopback port.
    pub fn mount_on(mut self, port: u16, router: axum::Router) -> Self {
        self.mount = Some((port, router));
        self
    }

    /// Run `hook` once when the service stands down, before [`Service::run`] returns.
    pub fn on_shutdown(mut self, hook: impl Future<Output = ()> + Send + 'static) -> Self {
        self.on_shutdown = Some(Box::pin(hook));
        self
    }

    /// Run `init` once, beside registration: the service is ready at once, and calls wait for
    /// `init` up to `AWM_INIT_WAIT_S` (60 s). A failed `init` ends [`Service::run`] with its error.
    pub fn on_start(mut self, init: impl Future<Output = anyhow::Result<()>> + Send + 'static) -> Self {
        self.on_start = Some(Box::pin(init));
        self
    }

    /// The `ready` api this service sends: `functions`, `sessions` and each [`Service::api`] key.
    pub fn manifest(&self) -> Value {
        let mut api = self.api.clone();
        api.insert("functions".into(), Value::Array(self.verbs.iter().map(|v| v.spec.clone()).collect()));
        if !self.sessions.is_empty() {
            let sessions: Vec<Value> = self.sessions.keys().map(|k| json!({"kind": k, "transport": "direct"})).collect();
            api.insert("sessions".into(), Value::Array(sessions));
        }
        Value::Object(api)
    }

    /// Listen on the mesh socket, register, send `ready` and serve until the gateway stands the
    /// service down. A lost control connection reconnects with backoff, and gives up after
    /// `AWM_RECONNECT_DEADLINE_S` (10 s).
    pub async fn run(mut self) -> anyhow::Result<()> {
        let manifest = self.manifest();
        let mount = match self.mount.take() {
            Some((port, router)) => Some(serve_mount(port, router).await?),
            None => None,
        };
        let (gate_tx, gate) = watch::channel(None);
        let init = self.on_start.take();
        if init.is_none() {
            let _ = gate_tx.send(Some(Ok(())));
        }
        let init_wait = Duration::from_secs_f64(env_secs("AWM_INIT_WAIT_S", 60.0));
        let shared = Arc::new(Shared::new(self.ctx.clone(), self.verbs, self.sessions, gate, init_wait)?);
        let key = shared.ctx.hub().key().map_err(anyhow::Error::msg)?.public();
        let socket = shared.ctx.env().socket.clone();
        let server = crate::serve::listen(shared.clone())?;
        let (on_shutdown, on_ready, target) = (self.on_shutdown.take(), self.on_ready.take(), shared.clone());
        let serve = async move {
            let out = run_target(target, manifest, mount, key, on_ready).await;
            if let Some(hook) = on_shutdown {
                hook.await;
            }
            out
        };
        let out = match init {
            None => serve.await,
            Some(init) => {
                let name = shared.ctx.env().service.clone();
                let init = async move {
                    let out = init.await;
                    let _ = gate_tx.send(Some(out.as_ref().map(|_| ()).map_err(|e| format!("{e:#}"))));
                    match &out {
                        Ok(()) => tracing::info!("{name}: initialisation complete"),
                        Err(e) => tracing::error!("{name}: initialisation FAILED: {e:#}"),
                    }
                    out
                };
                tokio::try_join!(serve, init).map(|_| ())
            }
        };
        server.abort();
        let _ = std::fs::remove_file(socket);
        out
    }
}

fn env_secs(name: &str, default: f64) -> f64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

async fn serve_mount(port: u16, router: axum::Router) -> anyhow::Result<String> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let url = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, router).await {
            tracing::error!("mount stopped: {e}");
        }
    });
    Ok(url)
}

async fn run_target(shared: Arc<Shared>, manifest: Value, mount: Option<String>, key: String, mut on_ready: Option<BoxFut<()>>) -> anyhow::Result<()> {
    let name = shared.ctx.env().service.clone();
    let deadline = Duration::from_secs_f64(env_secs("AWM_RECONNECT_DEADLINE_S", 10.0));
    let mut backoff = Duration::from_secs(1);
    // The give-up clock counts from the first failure since the link was last confirmed up.
    // A frame confirms it; a connect the gateway closes at once does not.
    let mut last_up = Instant::now();
    let mut down_since: Option<Instant> = None;
    let mut conn = 0u64;
    loop {
        conn += 1;
        let outcome = async {
            let sid = register(&shared.ctx, mount.as_deref(), &key).await?;
            tracing::info!("{name}: registered service_id={sid}");
            serve(&shared, &sid, &manifest, conn, &mut last_up, &mut on_ready).await
        }
        .await;
        match outcome {
            Ok(()) => {
                last_up = Instant::now();
                backoff = Duration::from_secs(1);
            }
            Err(Stop::GiveUp(why)) => {
                tracing::info!("{name}: giving up: {why}");
                return Ok(());
            }
            Err(Stop::Retry(why)) => {
                let now = Instant::now();
                let since = match down_since {
                    Some(d) if last_up <= d => d,
                    _ => *down_since.insert(now),
                };
                if now.duration_since(since) > deadline {
                    tracing::warn!("{name}: gateway unreachable for >{:.0}s; exiting", deadline.as_secs_f64());
                    return Ok(());
                }
                tracing::warn!("{name}: control WS lost ({why}); retry in {:.1}s", backoff.as_secs_f64());
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

async fn register(ctx: &Context, mount: Option<&str>, key: &str) -> Result<String, Stop> {
    let env = ctx.env();
    let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_else(|_| ".".into());
    let mut body = json!({
        "name": env.service, "pid": std::process::id(), "start": ["bash", "run.sh"], "cwd": cwd,
        "socket": env.socket.display().to_string(), "key": key, "build": env.build, "sdk": env!("CARGO_PKG_VERSION"),
    });
    if let Some(m) = mount {
        body["mount"] = json!(m);
    }
    let mut req = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| Stop::Retry(e.to_string()))?
        .post(format!("{}/hub/service/register", env.hub_url))
        .json(&body);
    let token = env.token_file.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    if let Some(token) = token {
        req = req.header("X-Awm-Service-Token", token);
    }
    let resp = req.send().await.map_err(|e| Stop::Retry(format!("register: {e}")))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if status == 409 {
        return Err(Stop::GiveUp(format!("register rejected (409): {text}")));
    }
    if !(200..300).contains(&status) {
        return Err(Stop::Retry(format!("register: HTTP {status}: {text}")));
    }
    let data: Value = serde_json::from_str(&text).map_err(|e| Stop::Retry(format!("register reply: {e}")))?;
    if let Some(ws) = data.get("canonical_workspace").and_then(Value::as_str) {
        crate::config::set_canonical_workspace(ws);
    }
    data.get("service_id").and_then(Value::as_str).map(str::to_string).ok_or_else(|| Stop::Retry("register reply has no service_id".into()))
}

fn ws_base(hub_url: &str) -> String {
    hub_url.replacen("https://", "wss://", 1).replacen("http://", "ws://", 1)
}

async fn serve(shared: &Arc<Shared>, sid: &str, manifest: &Value, conn: u64, last_up: &mut Instant, on_ready: &mut Option<BoxFut<()>>) -> Result<(), Stop> {
    use tokio_tungstenite::tungstenite::Error;
    let env = shared.ctx.env();
    let url = format!("{}/hub/service/control/{sid}", ws_base(&env.hub_url));
    let ws = match tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(url.as_str())).await {
        Err(_) => return Err(Stop::Retry("control WS open timed out".into())),
        Ok(Ok((ws, _))) => ws,
        Ok(Err(Error::Http(resp))) if matches!(resp.status().as_u16(), 403 | 409) => {
            return Err(Stop::GiveUp(format!("control WS upgrade rejected ({})", resp.status().as_u16())))
        }
        Ok(Err(e)) => return Err(Stop::Retry(e.to_string())),
    };
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let _ = tx.send(json!({"kind": "ready", "api": manifest}).to_string());
    *lock(&shared.ctx.0.link) = Some((conn, tx.clone()));
    tracing::info!("{}: control WS open, ready sent", env.service);
    if let Some(hook) = on_ready.take() {
        tokio::spawn(hook);
    }
    let writer = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });
    let result = loop {
        let Some(msg) = stream.next().await else { break Ok(()) };
        let msg = match msg {
            Ok(m) => m,
            Err(e) => break Err(Stop::Retry(e.to_string())),
        };
        *last_up = Instant::now();
        let text = match msg {
            Message::Text(t) => t,
            Message::Close(frame) => {
                let code = frame.as_ref().map(|f| u16::from(f.code));
                break match code {
                    Some(c @ (4409 | 4404)) => Err(Stop::GiveUp(format!("control WS closed with code {c}"))),
                    Some(c) if c == u16::from(CloseCode::Normal) || c == u16::from(CloseCode::Away) => Ok(()),
                    _ => Err(Stop::Retry(format!("control WS closed ({code:?})"))),
                };
            }
            _ => continue,
        };
        let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) else { continue };
        match frame.get("kind").and_then(Value::as_str) {
            Some("notify") => {
                let shared = shared.clone();
                tokio::spawn(async move {
                    let fun = frame.get("fn").and_then(Value::as_str).unwrap_or_default();
                    let Some(entry) = shared.verbs.get(fun) else { return tracing::warn!("{}: notify of unknown function {fun:?}", shared.ctx.env().service) };
                    let args = frame.get("args").cloned().filter(|a| !a.is_null()).unwrap_or_else(|| json!({}));
                    let call = shared.call(entry, args, Caller::default(), GATEWAY_PLUGIN, None, CancelToken::new());
                    if let Err(e) = run_handler(&shared, entry, call).await {
                        tracing::warn!("{}: notify {fun} failed: {e}", shared.ctx.env().service);
                    }
                });
            }
            Some("shutdown") => {
                tracing::info!("{}: shutdown frame received; standing down", env.service);
                break Err(Stop::GiveUp("gateway requested shutdown".into()));
            }
            other => tracing::debug!("{}: ignored inbound kind={other:?}", env.service),
        }
    };
    {
        let mut link = lock(&shared.ctx.0.link);
        if link.as_ref().is_some_and(|(n, _)| *n == conn) {
            *link = None;
        }
    }
    writer.abort();
    result
}

impl Shared {
    pub fn call(&self, entry: &Verb, args: Value, caller: Caller, plugin: &str, identity: Option<Identity>, cancel: CancelToken) -> Call {
        Call { tool: entry.tool.clone(), verb: entry.verb.clone(), args, caller, plugin: plugin.into(), cancel, ctx: self.ctx.clone(), identity }
    }

    /// Wait for `on_start`, up to the init wait.
    pub async fn await_init(&self, what: &str) -> Result<(), VerbError> {
        let mut gate = self.gate.clone();
        let name = &self.ctx.env().service;
        if gate.borrow().is_none() {
            tracing::info!("{name}: {what} arrived during initialisation; buffering");
            let waited = tokio::time::timeout(self.init_wait, gate.wait_for(Option::is_some)).await;
            if waited.is_err() {
                return Err(VerbError::runtime(format!("{name} is still initialising after {:.0}s", self.init_wait.as_secs_f64())));
            }
        }
        let failed = gate.borrow().as_ref().and_then(|r| r.clone().err());
        match failed {
            Some(e) => Err(VerbError::runtime(format!("{name} failed to initialise: {e}"))),
            None => Ok(()),
        }
    }
}

/// Run one handler: after `on_start`, with its required arguments present, a panic caught.
pub(crate) async fn run_handler(shared: &Shared, entry: &Verb, call: Call) -> Result<Value, VerbError> {
    let fun = &entry.function;
    shared.await_init(&format!("call {fun:?}")).await?;
    let params = entry.spec.get("params").and_then(Value::as_array).cloned().unwrap_or_default();
    let missing: Vec<&Value> = params
        .iter()
        .filter(|p| p.get("required").and_then(Value::as_bool) == Some(true))
        .filter(|p| p.get("name").and_then(Value::as_str).is_some_and(|n| call.args.get(n).is_none()))
        .collect();
    if !missing.is_empty() {
        let names: Vec<&str> = missing.iter().filter_map(|p| p["name"].as_str()).collect();
        let hints = missing.iter().filter_map(|p| p.get("if_missing").and_then(Value::as_str));
        let msg = std::iter::once(format!("{fun}: missing required argument(s): {}.", names.join(", "))).chain(hints.map(str::to_string)).collect::<Vec<_>>().join(" ");
        return Err(VerbError::value(msg));
    }
    match std::panic::AssertUnwindSafe(async { (entry.handler)(call).await }).catch_unwind().await {
        Ok(out) => out,
        Err(panic) => {
            let why = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_default();
            Err(VerbError::new("Panic", format!("{fun} panicked: {why}")))
        }
    }
}

/// A service driven in-process, for a plugin's unit tests: calls go straight to the handlers,
/// with any caller and identity, and emit and usage frames are kept for the test to read.
pub struct TestService {
    shared: Arc<Shared>,
    frames: mpsc::UnboundedReceiver<String>,
}

impl Service {
    /// Run `on_start`, then hand the service to a test instead of the mesh.
    pub async fn into_test(mut self) -> anyhow::Result<TestService> {
        if let Some(init) = self.on_start.take() {
            init.await?;
        }
        let (tx, frames) = mpsc::unbounded_channel();
        *lock(&self.ctx.0.link) = Some((0, tx.clone()));
        *lock(&self.ctx.0.tap) = Some(tx);
        let (_gate_tx, gate) = watch::channel(Some(Ok(())));
        let shared = Arc::new(Shared::new(self.ctx.clone(), self.verbs, self.sessions, gate, Duration::from_secs(1))?);
        Ok(TestService { shared, frames })
    }
}

impl TestService {
    /// Call `verb` (its function name, or its verb name) as the gateway would for a local agent.
    pub async fn call(&self, verb: &str, args: Value) -> Result<Value, VerbError> {
        self.call_as(verb, args, Caller { node: self.shared.ctx.env().node.clone(), ..Caller::default() }, None).await
    }

    /// Call `verb` with the caller and the token identity the mesh would hand the handler.
    pub async fn call_as(&self, verb: &str, args: Value, caller: Caller, identity: Option<Identity>) -> Result<Value, VerbError> {
        self.call_from(GATEWAY_PLUGIN, verb, args, caller, identity).await
    }

    /// [`Self::call_as`], made by plugin `plugin` rather than through the gateway.
    pub async fn call_from(&self, plugin: &str, verb: &str, args: Value, caller: Caller, identity: Option<Identity>) -> Result<Value, VerbError> {
        let verbs = &self.shared.verbs;
        let entry = verbs.get(verb).or_else(|| verbs.values().find(|v| v.verb == verb)).ok_or_else(|| VerbError::runtime(format!("unknown verb {verb:?}")))?;
        let call = self.shared.call(entry, args, caller, plugin, identity, CancelToken::new());
        run_handler(&self.shared, entry, call).await
    }

    /// The emit and usage frames sent since the last read.
    pub fn frames(&mut self) -> Vec<Value> {
        std::iter::from_fn(|| self.frames.try_recv().ok()).filter_map(|t| serde_json::from_str(&t).ok()).collect()
    }

    pub fn context(&self) -> Context {
        self.shared.ctx.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use awm_proto::Lane;

    fn env() -> Env {
        Env::new("http://127.0.0.1:1", "svc", "here", "/tmp")
    }

    #[test]
    fn manifest_names_each_verb_and_session() {
        let svc = Service::new(env())
            .verb("svc", "echo", "Echo.", json!([{"name": "text", "required": true}]), |c: Call| async move { Ok(c.args) })
            .verb("svc-admin", "echo", "Echo again.", Value::Null, |_c: Call| async move { Ok(1) })
            .hidden()
            .timeout(Duration::from_secs(90))
            .session("pcm", |_s| async move { Ok(()) })
            .api("config", json!({"title": "x"}))
            .verb("svc", "seat", "", json!([]), |_c: Call| async move { Ok(0) })
            .function("seat_fn")
            .published_as("svc_seat_take");
        let m = svc.manifest();
        let seat = &m["functions"][2];
        assert_eq!((seat["name"].as_str(), seat["tool"].as_str()), (Some("seat_fn"), Some("svc_seat_take")));
        assert_eq!(svc.verbs[2].function, "seat_fn");
        assert_eq!(svc.ctx.env().state_dir(), PathBuf::from("/tmp/services/svc"));
        let f = m["functions"].as_array().unwrap();
        assert_eq!((f[0]["name"].as_str(), f[0]["tool"].as_str()), (Some("echo"), Some("svc_echo")));
        assert_eq!((f[1]["name"].as_str(), f[1]["tool"].as_str()), (Some("svc-admin_echo"), Some("svc-admin_echo")));
        assert_eq!(f[1]["surfaces"], json!(["cli", "http"]));
        assert_eq!(f[1]["timeout"], json!(90.0));
        assert!(f[1].get("params").is_none() && f[0]["params"].is_array(), "no params key stays absent");
        assert_eq!(m["sessions"], json!([{"kind": "pcm", "transport": "direct"}]));
        assert_eq!(m["config"]["title"], "x");
        assert!(Service::new(env()).manifest().get("sessions").is_none(), "no sessions key unless declared");
        let (_tx, gate) = watch::channel(Some(Ok(())));
        let shared = Shared::new(svc.ctx.clone(), svc.verbs, BTreeMap::new(), gate, Duration::from_secs(1)).unwrap();
        assert_eq!(shared.verb("svc", "seat_take").map(|v| v.function.as_str()), Some("seat_fn"), "a published flat name resolves");
        assert_eq!(shared.verb("svc-admin", "echo").map(|v| v.function.as_str()), Some("svc-admin_echo"));
    }

    #[tokio::test]
    async fn handlers_check_required_args_and_catch_panics() {
        let svc = Service::new(env())
            .verb("svc", "need", "", json!([{"name": "x", "required": true, "if_missing": "Ask Tony."}]), |c: Call| async move { c.req::<i64>("x") })
            .verb("svc", "boom", "", json!([]), |_c: Call| async move {
                if true {
                    panic!("kaboom");
                }
                Ok(0)
            });
        let t = svc.into_test().await.unwrap();
        let e = t.call("need", json!({})).await.unwrap_err();
        assert_eq!(e.error_class, "ValueError");
        assert_eq!(e.message, "need: missing required argument(s): x. Ask Tony.");
        assert_eq!(t.call("need", json!({"x": 3})).await.unwrap(), json!(3));
        assert_eq!(t.call("need", json!({"x": "s"})).await.unwrap_err().error_class, "ValueError");
        let e = t.call("boom", json!({})).await.unwrap_err();
        assert!(e.error_class == "Panic" && e.message.contains("kaboom"), "{e:?}");
        assert!(t.call("nope", json!({})).await.is_err());
    }

    #[test]
    fn call_helpers_read_the_caller() {
        let call = Call {
            tool: "t".into(),
            verb: "v".into(),
            args: json!({"a": 1, "_caller_trust": "trusted", "_caller_scope": "awm/x", "_caller_plugin": "p"}),
            caller: Caller { node: "mira".into(), lane: Lane::Edge, session: Some("ccab".into()), origin: Some("alcor".into()), ..Caller::default() },
            plugin: "p".into(),
            cancel: CancelToken::new(),
            ctx: Context::new(env()),
            identity: None,
        };
        assert!(call.trusted() && call.remote());
        assert_eq!((call.caller_scope(), call.caller_session(), call.caller_node()), (Some("awm/x"), Some("ccab"), "alcor"));
        assert_eq!(call.declared_args(), json!({"a": 1}));
        assert!(!call.ctx.emit("t", 1), "no subscriber, nothing sent");
    }
}
