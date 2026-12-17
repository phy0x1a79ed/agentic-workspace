//! Calls from this plugin to another one over the mesh (`docs/mcp-curation/mesh-wire.md`): the
//! catalogue names the socket, the plugin key signs the hello, and a call made while serving one
//! hands its token on.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use awm_proto::mesh::{
    socket_name, BuildState, CallBody, Catalogue, EmitBody, Entry, Face, Link, NodeCatalogue, Op, Paths, Reply, SessionBody, Tunnel, GATEWAY_PLUGIN,
    MAX_FILE_BYTES,
};
use awm_proto::WsMsg;
use awm_trust::mesh::Key;
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

use crate::mesh::{read_line, reached, serving, write_line, Serving, Watched};

const DIAL_TIMEOUT: Duration = Duration::from_secs(10);

/// Why a call to another plugin failed.
#[derive(Debug, Clone, thiserror::Error)]
pub enum HubError {
    /// 404: no plugin serves the tool, or the tool has no such verb.
    #[error("{what}: not installed: {detail}")]
    NotInstalled { what: String, detail: String, body: Box<Value> },
    /// 503: the catalogue holds the tool, but no build of it is up.
    #[error("{what}: not up: {detail}")]
    NotUp { what: String, detail: String, body: Box<Value> },
    /// The verb ran and failed.
    #[error("{what}: {error}")]
    Verb { what: String, error: String, error_class: Option<String>, body: Box<Value> },
    /// Any other refusal: bad arguments (400) or a caller the callee does not admit (403).
    #[error("{what}: HTTP {status}: {detail}")]
    Http { what: String, status: u16, detail: String, body: Box<Value> },
    /// The callee could not be reached, or its answer could not be read.
    #[error("{what}: {reason}")]
    Transport { what: String, reason: String },
}

impl HubError {
    /// The HTTP status the gateway answers an agent with. A verb error is 500. A transport error has none.
    pub fn status(&self) -> Option<u16> {
        match self {
            HubError::NotInstalled { .. } => Some(404),
            HubError::NotUp { .. } => Some(503),
            HubError::Verb { .. } => Some(500),
            HubError::Http { status, .. } => Some(*status),
            HubError::Transport { .. } => None,
        }
    }

    /// The callee's answer, `{ok:false, error, ...}`, or the SDK's own `{error}` for a refusal before any dial.
    pub fn body(&self) -> Option<&Value> {
        match self {
            HubError::NotInstalled { body, .. } | HubError::NotUp { body, .. } | HubError::Verb { body, .. } | HubError::Http { body, .. } => Some(body),
            HubError::Transport { .. } => None,
        }
    }

    pub(crate) fn transport(what: &str, e: impl std::fmt::Display) -> Self {
        HubError::Transport { what: what.into(), reason: e.to_string() }
    }

    fn refused(what: &str, status: u16, detail: String) -> Self {
        answer(what, Reply::refused(status, detail)).unwrap_err()
    }
}

/// A callee's answer as the caller reads it. A null result reads as `{}`.
fn answer(what: &str, reply: Reply) -> Result<Value, HubError> {
    if reply.ok {
        return Ok(if reply.result.is_null() { json!({}) } else { reply.result });
    }
    let body = Box::new(serde_json::to_value(&reply).unwrap_or_default());
    let (what, detail) = (what.to_string(), reply.error.unwrap_or_default());
    Err(match reply.status {
        Some(404) => HubError::NotInstalled { what, detail, body },
        Some(503) => HubError::NotUp { what, detail, body },
        Some(status) => HubError::Http { what, status, detail, body },
        None => HubError::Verb { what, error: detail, error_class: reply.error_class, body },
    })
}

/// How one call runs: on which node, and how long it may take.
#[derive(Debug, Clone)]
pub struct CallOpts {
    /// The node the verb runs on. None, `local` or this node's name runs it here.
    pub node: Option<String>,
    pub timeout: Duration,
}

impl Default for CallOpts {
    fn default() -> Self {
        Self { node: None, timeout: Duration::from_secs(30) }
    }
}

/// How a lease opens.
#[derive(Debug, Clone)]
pub struct LeaseOpts {
    pub kind: String,
    /// The node that holds the lease: it is dialed there, and named in the init and the verdict.
    pub node: Option<String>,
    pub timeout: Duration,
}

impl Default for LeaseOpts {
    fn default() -> Self {
        Self { kind: "lease".into(), node: None, timeout: Duration::from_secs(10) }
    }
}

/// What an exchange asks the catalogue for.
enum Want<'a> {
    Verb { tool: &'a str, verb: &'a str, face: Face },
    Service(&'a str),
}

/// Where one exchange goes. `entry` is None for the gateway's own socket.
struct Route {
    from: String,
    node: String,
    local: bool,
    to: String,
    plugin: String,
    entry: Option<Entry>,
}

/// One open exchange, after its hello and body.
struct Conn {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
}

/// This plugin as a caller on the mesh. Cloning shares it.
#[derive(Clone)]
pub struct Hub(Arc<Inner>);

struct Inner {
    paths: Paths,
    node: String,
    plugin: String,
    key_file: PathBuf,
    key: OnceLock<Result<Key, String>>,
    catalogue: Watched<Catalogue>,
    /// The service's control connection, with its number, while it is up.
    link: Mutex<Option<(u64, mpsc::UnboundedSender<String>)>>,
    /// The calls this plugin made and has not reported yet, by callee tool, verb and outcome.
    calls: Mutex<HashMap<(String, String, bool), u64>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Hub {
    /// The mesh under `AWM_DIR`, as `AWM_PLUGIN` (else `AWM_SERVICE_NAME`) signing with the key
    /// in `AWM_PLUGIN_KEY_FILE` (else the plugin's key under `AWM_DIR`).
    pub fn from_env() -> Self {
        let var = |n: &str| std::env::var(n).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let plugin = var("AWM_PLUGIN").or_else(|| var("AWM_SERVICE_NAME")).unwrap_or_default();
        let awm_dir = crate::config::awm_dir();
        let key_file = var("AWM_PLUGIN_KEY_FILE").map(PathBuf::from).unwrap_or_else(|| Paths::new(&awm_dir).plugin_key(&plugin));
        Self::new(awm_dir, &crate::config::node_name(), &plugin, key_file)
    }

    /// The mesh under `awm_dir`, as `plugin` on `node`. The key is read, or made, on first use.
    pub fn new(awm_dir: impl Into<PathBuf>, node: &str, plugin: &str, key_file: impl Into<PathBuf>) -> Self {
        let paths = Paths::new(awm_dir);
        let catalogue = Watched::new(paths.catalogue());
        Self(Arc::new(Inner {
            paths,
            node: node.into(),
            plugin: plugin.into(),
            key_file: key_file.into(),
            key: OnceLock::new(),
            catalogue,
            link: Mutex::default(),
            calls: Mutex::default(),
        }))
    }

    pub(crate) fn outbox(&self) -> Option<mpsc::UnboundedSender<String>> {
        lock(&self.0.link).as_ref().map(|(_, tx)| tx.clone())
    }

    /// Take control connection `conn` as the way to the gateway, and report the calls counted
    /// while there was none.
    pub(crate) fn set_link(&self, conn: u64, tx: mpsc::UnboundedSender<String>) {
        *lock(&self.0.link) = Some((conn, tx));
        self.report_calls();
    }

    /// Forget control connection `conn`, unless a newer one replaced it.
    pub(crate) fn clear_link(&self, conn: u64) {
        let mut link = lock(&self.0.link);
        if link.as_ref().is_some_and(|(n, _)| *n == conn) {
            *link = None;
        }
    }

    fn count(&self, tool: &str, verb: &str, ok: bool) {
        *lock(&self.0.calls).entry((tool.into(), verb.into(), ok)).or_default() += 1;
        self.report_calls();
    }

    /// Send each counted call as a `usage` frame, which the gateway logs under this plugin as the
    /// caller. While the control connection is down the counts wait for the next one.
    fn report_calls(&self) {
        let Some(tx) = self.outbox() else { return };
        for ((tool, verb, ok), n) in std::mem::take(&mut *lock(&self.0.calls)) {
            let _ = tx.send(json!({"kind": "usage", "surface": "plugin", "tool": tool, "verb": verb, "ok": ok, "n": n}).to_string());
        }
    }

    /// This plugin's key, from its key file.
    pub fn key(&self) -> Result<&Key, String> {
        let file = &self.0.key_file;
        self.0.key.get_or_init(|| Key::load_or_create(file).map_err(|e| format!("plugin key {}: {e}", file.display()))).as_ref().map_err(Clone::clone)
    }

    /// The catalogue as the gateway last wrote it.
    pub fn catalogue(&self) -> Arc<Catalogue> {
        self.0.catalogue.get()
    }

    /// The nodes a call to `tool` can reach now, this node first: one call per node fans out.
    pub fn nodes_with(&self, tool: &str) -> Vec<String> {
        let cat = self.catalogue();
        cat.nodes_with(tool).into_iter().filter(|n| *n == cat.node || cat.nodes.get(n).is_some_and(|c| c.connected)).collect()
    }

    fn reachable(cat: &Catalogue) -> impl Iterator<Item = &NodeCatalogue> {
        let local = cat.local().into_iter();
        local.chain(cat.nodes.values().filter(move |n| n.node != cat.node && n.connected))
    }

    /// The node a call that names none goes to: this one when it serves the tool, else the one
    /// peer that does. A tool on several peers needs `node`.
    fn sole_host(cat: &Catalogue, here: &str, want: &Want) -> Result<Option<String>, HubError> {
        let Want::Verb { tool, .. } = want else { return Ok(None) };
        if cat.nodes.get(here).is_some_and(|n| n.entry(tool).is_some()) {
            return Ok(None);
        }
        let hosts: Vec<&str> =
            cat.nodes.values().filter(|n| n.node != here && n.entry(tool).is_some()).map(|n| n.node.as_str()).collect();
        match hosts.as_slice() {
            [one] => Ok(Some(one.to_string())),
            [] => Ok(None),
            many => Err(HubError::refused(tool, 400, format!("{tool} runs on {}: name one with `node`", many.join(", ")))),
        }
    }

    fn route(&self, what: &str, node: Option<&str>, want: Want) -> Result<Route, HubError> {
        let cat = self.catalogue();
        let here = if cat.node.is_empty() { self.0.node.clone() } else { cat.node.clone() };
        let named = node.map(str::trim).filter(|n| !n.is_empty() && *n != "local");
        let node = match named {
            Some(n) if n != here && n != self.0.node => n.to_string(),
            Some(_) => here.clone(),
            None => Self::sole_host(&cat, &here, &want)?.unwrap_or_else(|| here.clone()),
        };
        let local = node == here;
        let name = match want {
            Want::Verb { tool, .. } => tool,
            Want::Service(s) => s,
        };
        if local && name == GATEWAY_PLUGIN {
            return Ok(Route { from: here, node, local, to: GATEWAY_PLUGIN.into(), plugin: GATEWAY_PLUGIN.into(), entry: None });
        }
        let missing = |detail: String| HubError::refused(what, 404, detail);
        let nc = cat.nodes.get(&node).ok_or_else(|| missing(format!("node {node} is not in the catalogue")))?;
        let entry = match want {
            Want::Verb { tool, verb, face } => {
                let e = nc.entry(tool).ok_or_else(|| missing(format!("no plugin serves {tool} on {node}")))?;
                let found = e.verbs.iter().any(|v| v.name == verb && if face == Face::User { v.user } else { v.is_service() });
                if !found {
                    return Err(missing(format!("{tool} has no verb {verb}")));
                }
                e
            }
            Want::Service(s) => nc.entries.iter().find(|e| e.service == s).ok_or_else(|| missing(format!("no service {s} on {node}")))?,
        };
        Ok(Route { from: here, node, local, to: entry.service.clone(), plugin: entry.plugin.clone(), entry: Some(entry.clone()) })
    }

    /// The builds an exchange dials: the one a call takes, or every one up for an emit.
    fn builds<'r>(what: &str, route: &'r Route, every: bool) -> Result<Vec<Option<&'r BuildState>>, HubError> {
        let Some(entry) = &route.entry else { return Ok(vec![None]) };
        let stable = serving().stable;
        let builds: Vec<_> = if every {
            entry.builds.iter().filter(|b| b.up && (!stable || b.build == awm_proto::mesh::Build::Stable)).map(Some).collect()
        } else {
            entry.dial_build(stable).map(Some).into_iter().collect()
        };
        if builds.is_empty() {
            let which = if stable { "stable build" } else { "build" };
            return Err(HubError::refused(what, 503, format!("no {which} of {} is up", entry.service)));
        }
        Ok(builds)
    }

    async fn open(&self, what: &str, route: &Route, build: Option<&BuildState>, op: Op, body: &impl Serialize) -> Result<Conn, HubError> {
        let paths = &self.0.paths;
        let (socket, tunnel) = match build {
            None => (paths.gateway(), None),
            Some(b) if route.local => (b.socket.as_ref().map(PathBuf::from).unwrap_or_else(|| paths.socket(&route.to, b.build)), None),
            Some(b) => (paths.edge(&route.node), Some(socket_name(&route.to, b.build))),
        };
        let body = serde_json::to_string(body).map_err(|e| HubError::transport(what, e))?;
        let key = self.key().map_err(|e| HubError::transport(what, e))?;
        let hello = awm_trust::mesh::hello(key, &route.from, &self.0.plugin, &route.to, op, &body);
        let stream = match tokio::time::timeout(DIAL_TIMEOUT, UnixStream::connect(&socket)).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => return Err(HubError::transport(what, format!("dial {}: {e}", socket.display()))),
            Err(_) => return Err(HubError::transport(what, format!("dial {}: timed out", socket.display()))),
        };
        let (reader, mut writer) = stream.into_split();
        let mut out = String::new();
        if let Some(tunnel) = tunnel {
            out += &serde_json::to_string(&Tunnel { tunnel, wake: false }).unwrap_or_default();
            out.push('\n');
        }
        out += &serde_json::to_string(&hello).unwrap_or_default();
        out.push('\n');
        out += &body;
        out.push('\n');
        writer.write_all(out.as_bytes()).await.map_err(|e| HubError::transport(what, e))?;
        Ok(Conn { reader: BufReader::new(reader), writer })
    }

    async fn first_reply(what: &str, conn: &mut Conn, timeout: Option<Duration>) -> Result<Reply, HubError> {
        let read = read_line(&mut conn.reader);
        let line = match timeout {
            Some(t) => tokio::time::timeout(t, read).await.map_err(|_| HubError::transport(what, "timed out"))?,
            None => read.await,
        };
        let line = line.map_err(|e| HubError::transport(what, e))?.ok_or_else(|| HubError::transport(what, "closed with no answer"))?;
        let reply: Reply = serde_json::from_str(&line).map_err(|e| HubError::transport(what, format!("answer: {e}")))?;
        reached(reply.experimental);
        Ok(reply)
    }

    /// One call exchange, answering the callee's reply as it came.
    async fn exchange(&self, what: &str, route: &Route, body: &CallBody, timeout: Option<Duration>) -> Result<Reply, HubError> {
        let build = Self::builds(what, route, false)?.remove(0);
        let work = async {
            let mut conn = self.open(what, route, build, Op::Call, body).await?;
            Self::first_reply(what, &mut conn, None).await
        };
        match timeout {
            Some(t) => tokio::time::timeout(t, work).await.map_err(|_| HubError::transport(what, "timed out"))?,
            None => work.await,
        }
    }

    /// Call one of the gateway's own verbs, handing on no token.
    pub(crate) async fn gateway(&self, verb: &str, args: Value) -> Result<Value, HubError> {
        let what = format!("gateway.{verb}");
        let route = self.route(&what, None, Want::Service(GATEWAY_PLUGIN))?;
        let body = CallBody { tool: GATEWAY_PLUGIN.into(), verb: verb.into(), args, ..CallBody::default() };
        answer(&what, self.exchange(&what, &route, &body, Some(DIAL_TIMEOUT)).await?)
    }

    /// The token and chain a call to `route` carries, while this task serves a call with a token
    /// (mesh-wire § Tokens item 3).
    async fn hand_on(&self, serving: &Serving, route: &Route) -> Result<(Option<String>, Vec<Link>), HubError> {
        let Some(token) = serving.token.clone().filter(|_| route.entry.is_some()) else { return Ok((None, vec![])) };
        let minted_here = token.split('.').nth(1) == Some(route.from.as_str());
        if route.local && minted_here && serving.chain.is_empty() {
            let child = self.gateway("token_child", json!({"token": token, "to": route.plugin})).await?;
            let child = child.get("token").and_then(Value::as_str).ok_or_else(|| HubError::transport("gateway.token_child", "no token in the answer"))?;
            return Ok((Some(child.to_string()), vec![]));
        }
        let mut args = json!({"token": token, "to": route.plugin, "to_node": route.node});
        if !serving.chain.is_empty() {
            args["chain"] = json!(serving.chain);
        }
        let linked = self.gateway("token_link", args).await?;
        let chain = serde_json::from_value(linked.get("chain").cloned().unwrap_or_default()).map_err(|e| HubError::transport("gateway.token_link", e))?;
        Ok((Some(token), chain))
    }

    /// Call `tool`'s `verb` and return its result. A null result reads as `{}`.
    pub async fn call(&self, tool: &str, verb: &str, args: Value, node: Option<&str>) -> Result<Value, HubError> {
        self.call_with(tool, verb, args, &CallOpts { node: node.map(str::to_string), ..CallOpts::default() }).await
    }

    /// [`Hub::call`] with every option.
    pub async fn call_with(&self, tool: &str, verb: &str, args: Value, opts: &CallOpts) -> Result<Value, HubError> {
        let what = format!("{tool}.{verb}");
        let reply = self.send(&what, opts.node.as_deref(), tool, verb, Face::Service, args, Some(opts.timeout)).await?;
        answer(&what, reply)
    }

    /// One call with its files uploaded and the served call's token handed on.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn send(&self, what: &str, node: Option<&str>, tool: &str, verb: &str, face: Face, args: Value, timeout: Option<Duration>) -> Result<Reply, HubError> {
        let route = self.route(what, node, Want::Verb { tool, verb, face })?;
        let files = route.entry.as_ref().and_then(|e| e.verbs.iter().find(|v| v.name == verb)).map(|v| v.files.as_slice()).unwrap_or_default();
        let args = upload(what, if args.is_null() { json!({}) } else { args }, files)?;
        let serving = serving();
        let (token, chain) = self.hand_on(&serving, &route).await?;
        let body = CallBody { tool: tool.into(), verb: verb.into(), args, face, stable: serving.stable, token, chain, origin: serving.origin, ..CallBody::default() };
        let reply = self.exchange(what, &route, &body, timeout).await;
        self.count(tool, verb, reply.as_ref().is_ok_and(|r| r.ok));
        reply
    }

    /// The owner of a tool, `{name, plugin, service, node}`, on this node first, or None when no
    /// reachable node serves it.
    pub async fn owner(&self, tool: &str) -> Result<Option<Value>, HubError> {
        let cat = self.catalogue();
        let found = Self::reachable(&cat).find_map(|n| n.entry(tool).map(|e| json!({"name": e.tool, "plugin": e.plugin, "service": e.service, "node": n.node})));
        Ok(found)
    }

    /// Every reachable provider of `contract` at `major`, as `[{name, plugin, service, node}]`, this node's first.
    pub async fn providers(&self, contract: &str, major: u32) -> Result<Vec<Value>, HubError> {
        let want = format!("{contract}@{major}");
        let cat = self.catalogue();
        let found = Self::reachable(&cat).flat_map(|n| {
            let want = want.clone();
            n.entries.iter().filter(move |e| e.implements.contains(&want)).map(|e| json!({"name": e.tool, "plugin": e.plugin, "service": e.service, "node": n.node}))
        });
        Ok(found.collect())
    }

    /// Whether a plugin on this node or a reachable peer provides `contract` at `major`.
    pub async fn provided(&self, contract: &str, major: u32) -> Result<bool, HubError> {
        Ok(!self.providers(contract, major).await?.is_empty())
    }

    /// Return once `contract` at `major` has a provider, checking every `idle`.
    pub async fn until_provided(&self, contract: &str, major: u32, idle: Duration) {
        let mut told = false;
        while !self.provided(contract, major).await.unwrap_or(true) {
            if !told {
                tracing::info!("no plugin provides {contract}@{major} here; checking every {}s", idle.as_secs());
                told = true;
            }
            tokio::time::sleep(idle).await;
        }
    }

    /// The payloads `service` emits on `topic`, from every build of it that is up. A dropped
    /// socket ends it; the caller reconnects, or uses [`crate::SupervisedSubscription`]. The
    /// gateway's own topics are `gateway`'s, such as `awm/services`.
    pub async fn subscribe(&self, service: &str, topic: &str, node: Option<&str>) -> Result<Subscription, HubError> {
        let what = format!("emit {service}/{topic}");
        let route = self.route(&what, node, Want::Service(service))?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut tasks = Vec::new();
        for build in Self::builds(&what, &route, true)? {
            let mut conn = self.open(&what, &route, build, Op::Emit, &EmitBody { topic: topic.into() }).await?;
            answer(&what, Self::first_reply(&what, &mut conn, Some(DIAL_TIMEOUT)).await?)?;
            let (tx, Conn { mut reader, writer }) = (tx.clone(), conn);
            tasks.push(
                tokio::spawn(async move {
                    // Dropping the write half would read as a close at the far end.
                    let _writer = writer;
                    while let Ok(Some(line)) = read_line(&mut reader).await {
                        if tx.send(Some(serde_json::from_str(&line).unwrap_or(Value::String(line)))).is_err() {
                            return;
                        }
                    }
                    let _ = tx.send(None);
                })
                .abort_handle(),
            );
        }
        Ok(Subscription { rx, tasks })
    }

    /// Open a direct session of `kind` on `service`, with `init` as its opening.
    pub async fn open_session(&self, service: &str, kind: &str, init: &Value, node: Option<&str>, timeout: Duration) -> Result<Bridge, HubError> {
        let what = format!("session {service}/{kind}");
        let route = self.route(&what, node, Want::Service(service))?;
        let build = Self::builds(&what, &route, false)?.remove(0);
        let serving = serving();
        let (token, chain) = self.hand_on(&serving, &route).await?;
        let body = SessionBody { kind: kind.into(), init: init.clone(), token, chain, caller: None, origin: serving.origin };
        let mut conn = tokio::time::timeout(timeout, self.open(&what, &route, build, Op::Session, &body)).await.map_err(|_| HubError::transport(&what, "timed out"))??;
        answer(&what, Self::first_reply(&what, &mut conn, Some(timeout)).await?)?;
        Ok(Bridge { reader: conn.reader, writer: conn.writer, what })
    }

    /// Hold a direct-session slot on `service` for `host`: the open socket is the lease.
    pub async fn acquire_lease(&self, service: &str, host: &str, opts: &LeaseOpts) -> Result<Lease, HubError> {
        let mut init = json!({"host": host});
        if let Some(node) = &opts.node {
            init["node"] = json!(node);
        }
        let mut bridge = self.open_session(service, &opts.kind, &init, opts.node.as_deref(), opts.timeout).await?;
        let what = bridge.what.clone();
        let grant = |detail: String| HubError::Http { what: what.clone(), status: 502, body: Box::new(json!({"detail": detail})), detail };
        let frame = match tokio::time::timeout(Duration::from_secs(10), bridge.recv()).await {
            Ok(Some(WsMsg::Text(t))) => serde_json::from_str::<Value>(&t).unwrap_or(Value::Null),
            Ok(Some(WsMsg::Close(reason))) => return Err(grant(format!("lease grant not received: {}", reason.unwrap_or_default()))),
            Ok(_) => Value::Null,
            Err(_) => return Err(grant("lease grant not received: timed out".into())),
        };
        Ok(Lease {
            status: frame.get("lease").and_then(Value::as_str).unwrap_or("error").to_string(),
            reason: frame.get("reason").and_then(Value::as_str).map(str::to_string),
            node: opts.node.clone(),
            bridge: Some(bridge),
        })
    }
}

/// Replace each path in a file argument, or in a list of them, with its bytes (mesh-wire § File
/// arguments). Any other value passes as it is. The files of one call share the 24 MiB.
fn upload(what: &str, mut args: Value, files: &[String]) -> Result<Value, HubError> {
    let Some(map) = args.as_object_mut() else { return Ok(args) };
    let mut total = 0;
    for name in files {
        let Some(arg) = map.get_mut(name) else { continue };
        let slots: Vec<&mut Value> = match arg {
            Value::Array(items) => items.iter_mut().collect(),
            one => vec![one],
        };
        for slot in slots.into_iter().filter(|v| v.is_string()) {
            let path = PathBuf::from(slot.as_str().unwrap_or_default());
            let bytes = std::fs::read(&path).map_err(|e| HubError::refused(what, 400, format!("{name}: {}: {e}", path.display())))?;
            total += bytes.len();
            if total > MAX_FILE_BYTES {
                return Err(HubError::refused(what, 400, format!("{name}: the files of this call are over {MAX_FILE_BYTES} bytes")));
            }
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone());
            *slot = json!({"$file": {"name": file, "b64": base64::engine::general_purpose::STANDARD.encode(bytes)}});
        }
    }
    Ok(args)
}

/// One subscription's payloads. Each [`Subscription::next`] is one.
pub struct Subscription {
    rx: mpsc::UnboundedReceiver<Option<Value>>,
    tasks: Vec<tokio::task::AbortHandle>,
}

impl Subscription {
    /// The next payload, decoded from JSON (a line that is not JSON stays a string). None once
    /// any of its sockets closes.
    pub async fn next(&mut self) -> Option<Value> {
        self.rx.recv().await.flatten()
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.tasks.iter().for_each(tokio::task::AbortHandle::abort);
    }
}

/// One direct session's socket: a client's end from [`Hub::open_session`], or a service's end
/// from [`crate::Session::open_bridge`].
pub struct Bridge {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    what: String,
}

impl Bridge {
    pub(crate) fn new(reader: BufReader<OwnedReadHalf>, writer: OwnedWriteHalf, what: String) -> Self {
        Self { reader, writer, what }
    }

    pub async fn send(&mut self, msg: WsMsg) -> Result<(), HubError> {
        let line = serde_json::to_string(&msg).map_err(|e| HubError::transport(&self.what, e))?;
        write_line(&mut self.writer, &line).await.map_err(|e| HubError::transport(&self.what, e))
    }

    pub async fn send_json(&mut self, value: &impl Serialize) -> Result<(), HubError> {
        let text = serde_json::to_string(value).map_err(|e| HubError::transport(&self.what, e))?;
        self.send(WsMsg::Text(text)).await
    }

    /// The next text or binary message, or `Close` with the peer's reason. None after the socket ends.
    pub async fn recv(&mut self) -> Option<WsMsg> {
        let line = read_line(&mut self.reader).await.ok()??;
        serde_json::from_str(&line).ok()
    }

    pub async fn close(mut self) {
        let _ = self.send(WsMsg::Close(None)).await;
        let _ = self.writer.shutdown().await;
    }
}

/// A held direct-session slot. Report a [`Lease::verdict`], or drop it: the owning service
/// reads a drop without a verdict as a failure.
pub struct Lease {
    /// `granted`, `busy`, `locked` or `error`: the owning service's first frame.
    pub status: String,
    pub reason: Option<String>,
    node: Option<String>,
    bridge: Option<Bridge>,
}

impl Lease {
    pub fn granted(&self) -> bool {
        self.status == "granted"
    }

    /// Report the outcome on the held socket, then close it: a clean release.
    pub async fn verdict(&mut self, ok: bool, reason: &str) {
        let Some(mut bridge) = self.bridge.take() else { return };
        let mut frame = json!({"verdict": if ok { "ok" } else { "fail" }, "reason": reason});
        if let Some(node) = &self.node {
            frame["node"] = json!(node);
        }
        let _ = bridge.send_json(&frame).await;
        bridge.close().await;
    }

    /// Drop the socket without a verdict.
    pub async fn close(&mut self) {
        if let Some(bridge) = self.bridge.take() {
            bridge.close().await;
        }
    }
}

/// A short-lived, positive-only cache over [`Hub::call`], for validating a reference by
/// calling its owner. A falsy result (null, false, empty) is returned but never kept.
pub struct RefCache {
    ttl: Duration,
    store: Mutex<HashMap<String, (Instant, Value)>>,
}

impl RefCache {
    pub fn new(ttl: Duration) -> Self {
        Self { ttl, store: Mutex::new(HashMap::new()) }
    }

    fn key(tool: &str, verb: &str, args: &Value, node: Option<&str>) -> String {
        format!("{}\u{0}{tool}\u{0}{verb}\u{0}{args}", node.unwrap_or(""))
    }

    /// A cached positive result within the TTL, else a fresh call.
    pub async fn validate(&self, hub: &Hub, tool: &str, verb: &str, args: Value, node: Option<&str>) -> Result<Value, HubError> {
        let key = Self::key(tool, verb, &args, node);
        if let Some((at, v)) = self.store.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
            if at.elapsed() < self.ttl {
                return Ok(v.clone());
            }
        }
        let result = hub.call(tool, verb, args, node).await?;
        if truthy(&result) {
            self.store.lock().unwrap_or_else(|p| p.into_inner()).insert(key, (Instant::now(), result.clone()));
        }
        Ok(result)
    }

    /// Drop every entry, or only those of `tool`.
    pub fn invalidate(&self, tool: Option<&str>) {
        let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        match tool {
            None => store.clear(),
            Some(t) => store.retain(|k, _| k.split('\u{0}').nth(1) != Some(t)),
        }
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// A session grant's approver is the `operations` service.
impl awm_trust::session_grant::Approver for Hub {
    fn call<'a>(&'a self, verb: &'a str, args: Value) -> awm_trust::session_grant::Reply<'a> {
        Box::pin(async move { Ok(Hub::call(self, "operations", verb, args, None).await?) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_classify_by_status() {
        let refused = |status, error: &str| answer("x.y", Reply::refused(status, error)).unwrap_err();
        assert!(matches!(refused(404, "no"), HubError::NotInstalled { .. }));
        assert!(matches!(refused(503, "down"), HubError::NotUp { .. }));
        let e = refused(403, "no");
        assert_eq!((e.status(), e.body().and_then(|b| b["error"].as_str())), (Some(403), Some("no")));
        let failed = Reply { ok: false, error: Some("boom".into()), error_class: Some("ValueError".into()), ..Reply::default() };
        match answer("x.y", failed).unwrap_err() {
            HubError::Verb { error, error_class, .. } => assert_eq!((error.as_str(), error_class.as_deref()), ("boom", Some("ValueError"))),
            other => panic!("{other:?}"),
        }
        assert_eq!(answer("x.y", Reply::ok(Value::Null)).unwrap(), json!({}));
    }
}
