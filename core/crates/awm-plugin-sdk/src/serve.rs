//! Being called over the mesh: the service's socket, its callers' proof, and each exchange
//! (`docs/mcp-curation/mesh-wire.md` § The socket protocol, § Tokens, § File arguments).
// A refusal is the answer line itself, so it travels as the error.
#![allow(clippy::result_large_err)]

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use awm_proto::manifest::ContextArg;
use awm_proto::mesh::{Asked, Build, CallBody, EmitBody, Face, Hello, Identity, Link, Op, Reply, SessionBody, GATEWAY_PLUGIN, MAX_FILE_BYTES, SOCKET_MODE};
use awm_proto::{Caller, Lane};
use awm_trust::mesh::Refusal;
use base64::Engine;
use serde_json::{json, Value};
use tokio::io::BufReader;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};

use crate::cancel::CancelToken;
use crate::hub::Bridge;
use crate::mesh::{closed, read_line, write_line, Serving, SERVING};
use crate::service::{run_handler, Session, Shared, CALLER_PREFIX, PLUGIN_KEY, SCOPE_KEY, TRUST_KEY};

/// Listen on the service's socket: a stale file goes first, a live one refuses the start.
pub(crate) fn listen(shared: Arc<Shared>) -> anyhow::Result<tokio::task::AbortHandle> {
    let path = shared.ctx.env().socket.clone();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::os::unix::net::UnixStream::connect(&path).is_ok() {
        anyhow::bail!("{} is in use: another instance of {} is up", path.display(), shared.ctx.env().service);
    }
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(SOCKET_MODE))?;
    let task = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    tokio::spawn(serve(shared.clone(), stream));
                }
                Err(e) => {
                    tracing::warn!("{}: accept: {e}", shared.ctx.env().service);
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }
        }
    });
    Ok(task.abort_handle())
}

async fn serve(shared: Arc<Shared>, stream: UnixStream) {
    let (r, mut w) = stream.into_split();
    let mut r = BufReader::new(r);
    let Ok(Some(hello)) = read_line(&mut r).await else { return };
    let Ok(Some(body)) = read_line(&mut r).await else { return };
    match serde_json::from_str::<Hello>(&hello) {
        Err(e) => {
            finish(&shared, &mut w, Reply::refused(400, format!("hello: {e}")), None).await;
        }
        Ok(hello) => match hello.op {
            Op::Call => serve_call(&shared, &hello, &body, r, w).await,
            Op::Emit => serve_emit(&shared, &hello, &body, r, w).await,
            Op::Session => serve_session(&shared, &hello, &body, r, w).await,
        },
    }
}

/// Write the answer line, with the experimental bit of this build and of every call made for it.
async fn finish(shared: &Shared, w: &mut OwnedWriteHalf, mut reply: Reply, serving: Option<&Serving>) -> bool {
    reply.experimental = shared.ctx.env().build == Build::Experimental || serving.is_some_and(|s| s.experimental.load(Ordering::SeqCst));
    write_line(w, &serde_json::to_string(&reply).unwrap_or_default()).await.is_ok()
}

fn admit(shared: &Shared, hello: &Hello, line: &str, asked: Asked) -> Result<(), Reply> {
    let callers = shared.callers.get();
    awm_trust::mesh::admit(hello, line, &shared.ctx.env().service, &callers, asked, &shared.nonces).map_err(|e| match e {
        Refusal::NotAllowed(_) => Reply::refused(403, format!("{} may not ask {} for this", hello.plugin, hello.to)),
        e => Reply::refused(403, e.to_string()),
    })
}

/// The identity a token carries, checked (mesh-wire § Tokens item 2).
async fn identity(shared: &Shared, hello: &Hello, token: Option<&str>, chain: &[Link]) -> Result<Option<Identity>, Reply> {
    let Some(token) = token else { return Ok(None) };
    let env = shared.ctx.env();
    let refused = |why: String| Reply::refused(403, format!("token: {why}"));
    let now = awm_trust::mesh::now();
    let id = if chain.is_empty() {
        let cached = shared.tokens.lock().unwrap_or_else(|p| p.into_inner()).get(token).cloned();
        match cached {
            Some(id) => id,
            None => {
                let v = shared.ctx.hub().gateway("token_resolve", json!({"token": token})).await.map_err(|e| refused(e.to_string()))?;
                let id: Identity = serde_json::from_value(v).map_err(|e| refused(e.to_string()))?;
                if id.holder != env.plugin {
                    return Err(refused(format!("it is held by {}", id.holder)));
                }
                let mut tokens = shared.tokens.lock().unwrap_or_else(|p| p.into_inner());
                tokens.retain(|_, i| i.expires >= now);
                tokens.insert(token.to_string(), id.clone());
                id
            }
        }
    } else {
        if chain[0].token != token {
            return Err(refused("the chain is another token's".into()));
        }
        let (caller, callee) = (format!("{}/{}", hello.node, hello.plugin), format!("{}/{}", env.node, env.plugin));
        let v = awm_trust::mesh::check_chain(chain, &shared.nodes.get(), &hello.node, &caller, &callee, now).map_err(|e| refused(e.to_string()))?;
        serde_json::from_value(v).map_err(|e| refused(e.to_string()))?
    };
    if id.expires < now {
        return Err(refused("it expired".into()));
    }
    Ok(Some(id))
}

/// Whether the exchange comes from this node's own gateway, the one caller whose `caller` frame
/// and `_caller_*` arguments stand.
fn from_gateway(shared: &Shared, hello: &Hello) -> bool {
    hello.plugin == GATEWAY_PLUGIN && !from_edge(shared, hello)
}

/// The caller a handler reads (mesh-wire § The socket protocol, caller arguments). The call
/// started at its token's minting node, else at the origin the sender names. Another node's
/// gateway, serving a face, is believed only through its token's chain.
fn caller_of(shared: &Shared, hello: &Hello, sent: Option<Caller>, origin: Option<String>, identity: Option<&Identity>) -> Caller {
    let gateway = from_gateway(shared, hello);
    let mut c = sent.filter(|_| gateway).unwrap_or_default();
    c.lane = if from_edge(shared, hello) {
        Lane::Edge
    } else if gateway {
        Lane::Local
    } else {
        Lane::Service
    };
    c.node = hello.node.clone();
    match identity {
        Some(id) => (c.session, c.name, c.kind, c.trust, c.scope) = (id.session.clone(), id.name.clone(), id.kind.clone(), id.trust.clone(), id.scope.clone()),
        None if hello.plugin != GATEWAY_PLUGIN => c.trust = Some("trusted".into()),
        None => {}
    }
    let started = identity.map(|id| id.node.clone()).or(origin).or(c.origin.take());
    c.origin = started.filter(|n| *n != c.node);
    c
}

fn stamp(mut args: Value, gateway: bool, hello: &Hello, caller: &Caller, identity: bool) -> Value {
    if !args.is_object() {
        args = json!({});
    }
    let m = args.as_object_mut().expect("an object");
    if !gateway {
        m.retain(|k, _| !k.starts_with(CALLER_PREFIX));
    }
    // The gateway names a page's plugin. Any other caller is the plugin its hello names.
    if !gateway || !m.contains_key(PLUGIN_KEY) {
        m.insert(PLUGIN_KEY.into(), json!(hello.plugin));
    }
    if identity || !gateway {
        for (k, v) in [(TRUST_KEY, &caller.trust), (SCOPE_KEY, &caller.scope)] {
            match v {
                Some(v) => m.insert(k.into(), json!(v)),
                None => m.remove(k),
            };
        }
    }
    args
}

/// An admitted call, before it runs.
struct Prepared {
    body: CallBody,
    caller: Caller,
    identity: Option<Identity>,
}

async fn prepare(shared: &Shared, hello: &Hello, line: &str) -> Result<Prepared, Reply> {
    let mut body: CallBody = serde_json::from_str(line).map_err(|e| Reply::refused(400, format!("call: {e}")))?;
    if body.function.is_some() && !from_gateway(shared, hello) {
        return Err(Reply::refused(403, "only the gateway calls a function by name"));
    }
    let name = body.function.clone().unwrap_or_else(|| body.verb.clone());
    let asked = if body.face == Face::User { Asked::UserVerb(&name) } else { Asked::Verb(&name) };
    admit(shared, hello, line, asked)?;
    let identity = identity(shared, hello, body.token.as_deref(), &body.chain).await?;
    let caller = caller_of(shared, hello, body.caller.take(), body.origin.take(), identity.as_ref());
    // A node tool's relay reaches only what the node it started at may call here directly.
    let env = shared.ctx.env();
    let relay = hello.plugin == env.plugin && from_edge(shared, hello);
    if let Some(origin) = caller.origin.as_deref().filter(|o| relay && *o != env.node) {
        if !shared.callers.get().admits_relayed(origin, asked) {
            return Err(Reply::refused(403, format!("a call from {origin} may not reach {name} here")));
        }
    }
    body.args = stamp(std::mem::take(&mut body.args), from_gateway(shared, hello), hello, &caller, identity.is_some());
    Ok(Prepared { body, caller, identity })
}

async fn serve_call(shared: &Shared, hello: &Hello, line: &str, mut r: BufReader<OwnedReadHalf>, mut w: OwnedWriteHalf) {
    let p = match prepare(shared, hello, line).await {
        Ok(p) => p,
        Err(reply) => {
            finish(shared, &mut w, reply, None).await;
            return;
        }
    };
    let origin = p.caller.relayed_origin(&shared.ctx.env().node);
    let serving = Serving { token: p.body.token.clone(), chain: p.body.chain.clone(), origin, stable: p.body.stable, ..Serving::default() };
    let cancel = CancelToken::new();
    let work = SERVING.scope(serving.clone(), run_call(shared, &hello.plugin, p, cancel.clone()));
    let reply = tokio::select! {
        reply = work => reply,
        _ = closed(&mut r) => {
            tracing::info!("{}: a call was cancelled: its caller went away", shared.ctx.env().service);
            return cancel.cancel();
        }
    };
    finish(shared, &mut w, reply, Some(&serving)).await;
}

async fn run_call(shared: &Shared, plugin: &str, p: Prepared, cancel: CancelToken) -> Reply {
    match call(shared, plugin, p, cancel).await {
        Ok(reply) | Err(reply) => reply,
    }
}

async fn call(shared: &Shared, plugin: &str, p: Prepared, cancel: CancelToken) -> Result<Reply, Reply> {
    let Prepared { body, caller, identity } = p;
    let (tool, face) = (body.tool.as_str(), body.face);
    if caller.off_node() && shared.marks.refuses(&body.args) {
        return Err(Reply::refused(404, format!("{tool} not installed")));
    }
    if let Some(node) = body.function.is_none().then(|| relay_to(shared, tool, &body.args)).flatten() {
        let what = format!("{tool}.{} on {node}", body.verb);
        let relayed = shared.ctx.hub().send(&what, Some(node.as_str()), tool, &body.verb, face, body.args, None).await;
        return Ok(relayed.unwrap_or_else(|e| e.body().and_then(|b| serde_json::from_value(b.clone()).ok()).unwrap_or_else(|| Reply::refused(502, e.to_string()))));
    }
    let (verb, args) = match face {
        Face::User => derive(shared, tool, &body.verb, body.args, &caller)?,
        Face::Service => (body.verb, body.args),
    };
    let entry = match &body.function {
        Some(f) => shared.verbs.get(f).ok_or_else(|| Reply::refused(404, format!("no function {f}")))?,
        None => shared.verb(tool, &verb).ok_or_else(|| Reply::refused(404, format!("{tool} has no verb {verb}")))?,
    };
    let files = shared.tool(&entry.tool).and_then(|t| t.verb.get(&entry.verb)).map(|d| d.files.as_slice()).unwrap_or_default();
    let (args, _scratch) = unpack(files, args, caller.lane == Lane::Edge)?;
    let call = shared.call(entry, args, caller, plugin, identity, cancel);
    let out = run_handler(shared, entry, call).await;
    shared.ctx.answered(&entry.function);
    Ok(match out {
        Ok(result) => Reply::ok(result),
        Err(e) => {
            tracing::warn!("{}: call {} failed: {e}", shared.ctx.env().service, entry.function);
            Reply { ok: false, error: Some(e.message), error_class: Some(e.error_class), ..Reply::default() }
        }
    })
}

/// The node a call names for a tool that declares `node = true`, when it is another one.
fn relay_to(shared: &Shared, tool: &str, args: &Value) -> Option<String> {
    shared.tool(tool).filter(|t| t.node)?;
    let node = args.get("node")?.as_str()?.trim();
    (!node.is_empty() && node != "local" && node != shared.ctx.env().node).then(|| node.to_string())
}

/// A user verb's service verb and arguments, by its manifest derivation.
fn derive(shared: &Shared, tool: &str, verb: &str, mut args: Value, caller: &Caller) -> Result<(String, Value), Reply> {
    let decl = shared.tool(tool).ok_or_else(|| Reply::refused(404, format!("{tool} has no user verbs here")))?;
    let of = decl.user_verbs().find(|u| u.name == verb).map(|u| u.of.to_string()).ok_or_else(|| Reply::refused(404, format!("{tool} has no user verb {verb}")))?;
    let Some(d) = decl.verb.get(&of) else { return Ok((of, args)) };
    let m = args.as_object_mut().expect("stamped args are an object");
    let trust = m.get(TRUST_KEY).and_then(Value::as_str);
    if !d.callers.is_empty() && !trust.is_some_and(|t| d.callers.iter().any(|c| c == t)) {
        return Err(Reply::refused(403, format!("{verb} takes a caller at {}", d.callers.join(" or "))));
    }
    if let Some(h) = d.hide.iter().find(|h| m.contains_key(*h)) {
        return Err(Reply::refused(400, format!("{verb} takes no argument {h}")));
    }
    for (k, v) in &d.fix {
        m.insert(k.clone(), serde_json::to_value(v).unwrap_or_default());
    }
    for (k, c) in &d.context {
        let fact = match c {
            ContextArg::Session => caller.session.clone(),
            ContextArg::Scope => caller.scope.clone(),
            ContextArg::Node => Some(caller.origin.clone().unwrap_or_else(|| caller.node.clone())),
            ContextArg::Trust => caller.trust.clone(),
        };
        m.insert(k.clone(), json!(fact));
    }
    Ok((of, args))
}

/// The temporary folder a call's file arguments live in, removed when the call ends.
struct Scratch(Option<PathBuf>);

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Write each `{"$file": {name, b64}}` in a file argument, or in a list of them, to a temporary
/// file, and pass its path instead. A path from another node is refused: it names no file
/// here. Any other value passes as it is.
fn unpack(files: &[String], mut args: Value, remote: bool) -> Result<(Value, Scratch), Reply> {
    let mut scratch = Scratch(None);
    let Some(m) = args.as_object_mut() else { return Ok((args, scratch)) };
    let mut n = 0;
    for name in files {
        let Some(arg) = m.get_mut(name) else { continue };
        let slots: Vec<&mut Value> = match arg {
            Value::Array(items) => items.iter_mut().collect(),
            one => vec![one],
        };
        for slot in slots {
            let bad = |why: String| Reply::refused(400, format!("file argument {name}: {why}"));
            if remote && slot.is_string() {
                return Err(bad("a path from another node; send the file's bytes".into()));
            }
            let Some(file) = slot.get("$file") else { continue };
            let b64 = file.get("b64").and_then(Value::as_str).ok_or_else(|| bad("no b64".into()))?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| bad(e.to_string()))?;
            if bytes.len() > MAX_FILE_BYTES {
                return Err(bad(format!("over {MAX_FILE_BYTES} bytes")));
            }
            let base = file.get("name").and_then(Value::as_str).and_then(|n| Path::new(n).file_name()).map(|n| n.to_os_string()).unwrap_or_else(|| name.into());
            let dir = scratch.0.get_or_insert_with(|| std::env::temp_dir().join(format!("awm-files-{}", awm_trust::mesh::nonce()))).join(n.to_string());
            n += 1;
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| bad(e.to_string()))?;
            let path = dir.join(base);
            std::fs::write(&path, bytes).map_err(|e| bad(e.to_string()))?;
            *slot = json!(path.display().to_string());
        }
    }
    Ok((args, scratch))
}

async fn serve_emit(shared: &Shared, hello: &Hello, line: &str, mut r: BufReader<OwnedReadHalf>, mut w: OwnedWriteHalf) {
    let topic = match serde_json::from_str::<EmitBody>(line) {
        Ok(b) => b.topic,
        Err(e) => {
            finish(shared, &mut w, Reply::refused(400, format!("emit: {e}")), None).await;
            return;
        }
    };
    if let Err(reply) = admit(shared, hello, line, Asked::Topic(&topic)) {
        finish(shared, &mut w, reply, None).await;
        return;
    }
    let mut rx = shared.ctx.listen(&topic);
    if !finish(shared, &mut w, Reply::ok(Value::Null), None).await {
        return;
    }
    let edge = from_edge(shared, hello);
    let hidden = |p: &str| edge && serde_json::from_str::<Value>(p).is_ok_and(|v| shared.marks.emit_hidden(&v));
    loop {
        tokio::select! {
            payload = rx.recv() => match payload {
                Some(p) if hidden(&p) => {}
                Some(p) if write_line(&mut w, &p).await.is_ok() => {}
                _ => return,
            },
            _ = closed(&mut r) => return,
        }
    }
}

/// Whether the exchange comes from another node, which no private mark lets through.
fn from_edge(shared: &Shared, hello: &Hello) -> bool {
    hello.node != shared.ctx.env().node
}

async fn serve_session(shared: &Shared, hello: &Hello, line: &str, r: BufReader<OwnedReadHalf>, mut w: OwnedWriteHalf) {
    let opened = async {
        let mut body: SessionBody = serde_json::from_str(line).map_err(|e| Reply::refused(400, format!("session: {e}")))?;
        admit(shared, hello, line, Asked::Session(&body.kind))?;
        let handler = shared.sessions.get(&body.kind).cloned().ok_or_else(|| Reply::refused(404, format!("no session handler for kind {:?}", body.kind)))?;
        shared.await_init(&format!("session {:?}", body.kind)).await.map_err(|e| Reply { ok: false, error: Some(e.message), ..Reply::default() })?;
        let identity = identity(shared, hello, body.token.as_deref(), &body.chain).await?;
        let caller = caller_of(shared, hello, body.caller.take(), body.origin.take(), identity.as_ref());
        if caller.off_node() && shared.marks.refuses(&body.init) {
            return Err(Reply::refused(404, format!("{} not installed", shared.ctx.env().service)));
        }
        Ok::<_, Reply>((body, handler, identity, caller))
    };
    let (mut body, handler, identity, caller) = match opened.await {
        Ok(o) => o,
        Err(reply) => {
            finish(shared, &mut w, reply, None).await;
            return;
        }
    };
    if !finish(shared, &mut w, Reply::ok(Value::Null), None).await {
        return;
    }
    let origin = caller.relayed_origin(&shared.ctx.env().node);
    let serving = Serving { token: body.token.take(), chain: std::mem::take(&mut body.chain), origin, ..Serving::default() };
    let kind = body.kind;
    let session = Session {
        init: if body.init.is_null() { json!({}) } else { body.init },
        bridge: Mutex::new(Some(Bridge::new(r, w, format!("session {kind}")))),
        kind: kind.clone(),
        caller,
        plugin: hello.plugin.clone(),
        ctx: shared.ctx.clone(),
        identity,
    };
    if let Err(e) = SERVING.scope(serving, handler(session)).await {
        tracing::warn!("{}: session {kind} failed: {e:#}", shared.ctx.env().service);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_arguments_land_in_a_folder_that_goes_with_the_call() {
        let one = json!({"$file": {"name": "../x.txt", "b64": "aGk="}});
        let args = json!({"file": one, "files": [one, {"filename": "y", "text": "kept"}], "other": {"$file": {}}});
        let (args, scratch) = unpack(&["file".into(), "files".into()], args, false).unwrap();
        let path = PathBuf::from(args["file"].as_str().unwrap());
        assert_eq!((path.file_name().unwrap().to_str(), std::fs::read_to_string(&path).unwrap().as_str()), (Some("x.txt"), "hi"));
        assert!(args["files"][0].as_str().is_some_and(|p| p != path.to_str().unwrap()), "each file lands apart");
        assert_eq!(args["files"][1], json!({"filename": "y", "text": "kept"}), "a non-file entry stays as sent");
        assert!(args["other"].get("$file").is_some(), "an argument the verb does not mark stays as sent");
        drop(scratch);
        assert!(!path.exists());
        assert_eq!(unpack(&["file".into()], json!({"file": "/etc/passwd"}), true).err().and_then(|r| r.status), Some(400), "a path from another node");
    }
}
