//! The gateway's HTTP surface on loopback.

use std::collections::BTreeSet;
use std::sync::Arc;

use awm_proto::{CallContext, Caller, Lane, Surface, UsageEvent};
use axum::body::Body;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::gateway::{ApiError, Gateway};
use crate::hub::Claim;
use crate::loopback::Peer;
use crate::supervisor;

const SERVICE_TOKEN_HEADER: &str = "x-awm-service-token";

type Gw = State<Arc<Gateway>>;

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(json!({"detail": self.detail}))).into_response()
    }
}

pub fn router(gw: Arc<Gateway>) -> Router {
    Router::new()
        .route("/status", get(status))
        .route("/tools", get(tools))
        .route("/invoke", post(invoke))
        .route("/mcp", post(mcp).get(mcp_no_stream).delete(mcp_no_stream))
        .route("/usage", get(usage_get).post(usage_post))
        .route("/hub/service/register", post(register))
        .route("/hub/service/control/{id}", get(control))
        .route("/hub/edge/{node}", get(edge_link))
        .route("/hub/standby/{node}", get(standby_link))
        .route("/hub/emit/{service}/{topic}", get(stream))
        .route("/hub/session/{service}/{kind}", get(stream))
        .route("/s/{service}", any(crate::mount::handle))
        .route("/s/{service}/{*rest}", any(crate::mount::handle))
        .route("/hub/table", get(table))
        .route("/hub/tool/{name}", get(tool_owner))
        .route("/hub/contract/{contract}", get(contract_providers))
        .route("/hub/plugins", get(plugins))
        .route("/hub/reload", post(reload))
        .route("/hub/install", post(install))
        .route("/hub/uninstall", post(uninstall))
        .route("/p/{plugin}/{page}", get(page_root))
        .route("/p/{plugin}/{page}/", get(page_root))
        .route("/p/{plugin}/{page}/{*path}", get(page_file).post(page_call))
        // A call can carry a file inline (`files.rs`).
        .layer(DefaultBodyLimit::max(crate::files::MAX_REQUEST_BYTES))
        .layer(axum::middleware::from_fn_with_state(gw.clone(), admit))
        .with_state(gw)
}

/// Only the gateway's own Unix account reaches the main listener, plus a service that proves
/// itself with its token, and the sockets of an `[[external]]` service that registered so.
async fn admit(State(gw): Gw, ConnectInfo(peer): ConnectInfo<Peer>, req: Request, next: Next) -> Response {
    if peer.uid == Some(crate::loopback::own_uid()) || admits_foreign(&gw, req.uri().path(), req.headers()) {
        return next.run(req).await;
    }
    let who = peer.uid.map_or_else(|| "a client off this host's loopback".to_string(), |uid| format!("uid {uid}"));
    tracing::warn!("refused {} {} from {who}", req.method(), req.uri().path());
    ApiError::new(403, format!("{who} is not this gateway's account, and sent no service token")).into_response()
}

fn admits_foreign(gw: &Gateway, path: &str, h: &HeaderMap) -> bool {
    match header(h, SERVICE_TOKEN_HEADER) {
        Some(token) => gw.knows_token(token),
        None => service_socket(path).and_then(|id| gw.hub.name_of_id(id)).is_some_and(|name| gw.cfg().external(&name).is_some()),
    }
}

/// The service id in a control or bridge socket path.
fn service_socket(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/hub/service/control/").or_else(|| path.strip_prefix("/hub/service/bridge/"))?;
    rest.split('/').next().filter(|id| !id.is_empty())
}

/// The isolated door's own listener: `/mcp` and nothing else, so a container that reaches it
/// cannot reach `/invoke` or the hub.
pub fn door_router(gw: Arc<Gateway>) -> Router {
    Router::new().route("/mcp", post(mcp).get(mcp_no_stream).delete(mcp_no_stream)).with_state(gw)
}

/// Bind, start the services, serve until SIGINT or SIGTERM, then stand everything down.
pub async fn serve(gw: Arc<Gateway>) -> anyhow::Result<()> {
    let _lock = crate::survival::StateLock::acquire(&gw.state)?;
    let starts = crate::survival::log_start(&gw.state, crate::survival::unix_now());
    let hold = starts > crate::survival::START_BUDGET;
    let listener = tokio::net::TcpListener::bind(&gw.cfg().listen).await?;
    let addr = listener.local_addr()?;
    let url = format!("http://{addr}");
    let _ = gw.url.set(url.clone());
    let token = uuid::Uuid::new_v4().simple().to_string();
    write_private(&gw.state.join("edge.token"), &token)?;
    let mut door_url = Value::Null;
    if let Some(addr) = &gw.cfg().isolated_listen {
        let door = tokio::net::TcpListener::bind(addr).await?;
        door_url = json!(format!("http://{}", door.local_addr()?));
        tracing::info!("isolated door on {door_url}");
        let app = door_router(gw.clone());
        let stop = gw.clone();
        tokio::spawn(async move {
            let until = async move {
                while !stop.stopping() {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            };
            if let Err(e) = axum::serve(door, app).with_graceful_shutdown(until).await {
                tracing::error!("isolated door stopped: {e}");
            }
        });
    }
    std::fs::write(
        gw.state.join("gateway.json"),
        serde_json::to_string_pretty(&json!({"url": url, "isolated_url": door_url, "pid": std::process::id(), "node": gw.node}))?,
    )?;
    tracing::info!("gateway on {url}, node {}", gw.node);
    if hold {
        tracing::error!(
            "HOLD MODE: {starts} gateway starts within {}s (budget {}); adopting live services, spawning none. `awm gateway hold-leave` ends it",
            crate::survival::START_WINDOW_S,
            crate::survival::START_BUDGET
        );
        tokio::spawn(report_hold(gw.clone(), starts));
    }
    supervisor::start_all(&gw, hold).await;
    let app = router(gw.clone());
    axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
        .with_graceful_shutdown(shutdown_signal(gw.clone()))
        .await?;
    gw.usage.flush();
    let _ = std::fs::remove_file(gw.state.join("gateway.json"));
    Ok(())
}

/// SIGINT or SIGTERM is a restart: the services keep running. A drain request has stood them
/// down already by the time it ends the gateway.
async fn shutdown_signal(gw: Arc<Gateway>) {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => supervisor::leave_running(&gw),
        _ = term.recv() => supervisor::leave_running(&gw),
        _ = gw.supervisor.drained.notified() => {}
    }
}

/// Ask Tony for help through the operations card, once its tool is up. A gateway cannot always
/// reach it, so the loud log above stands as the report.
async fn report_hold(gw: Arc<Gateway>, starts: usize) {
    let reason = format!(
        "The awm gateway on {} restarted {starts} times within {} minutes and came up in hold mode: it adopted the live services and spawned none. Find why it restarts, then run `awm gateway hold-leave`.",
        gw.node,
        crate::survival::START_WINDOW_S / 60
    );
    let caller = Caller { node: gw.node.clone(), lane: Lane::Service, trust: Some(crate::caller::TRUSTED.into()), ..Default::default() };
    let ctx = CallContext { caller, as_: None, surface: Surface::Http, plugin: None, mode: None, pid: None, stable: false };
    for _ in 0..12 {
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        if gw.stopping() {
            return;
        }
        let args = json!({"verb": "request_human", "args": {"kind": "blocked", "reason": reason}});
        match gw.invoke("operations", args, &ctx).await {
            Ok(_) => {
                tracing::warn!("hold mode: blocked card posted for Tony");
                return;
            }
            Err(e) => tracing::debug!("hold mode: request_human not yet possible: {}", e.detail),
        }
    }
    tracing::error!("HOLD MODE: no blocked card could be posted; the gateway log is the only report");
}

fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(path);
    let mut f = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(path)?;
    f.write_all(text.as_bytes())
}

fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty())
}

/// The caller context of an inbound request. `X-Awm-Trust`, `X-Awm-Lane` and `X-Awm-Caller`
/// are never read: another node's calls arrive over the socket protocol. A local request gets the id, trust level, mode and scope of the session its pid header
/// leads to (`caller.rs`).
async fn context(gw: &Gateway, h: &HeaderMap, default: Surface) -> Result<CallContext, ApiError> {
    // A service names itself by the token its spawn was given. A wrong token is refused,
    // since a caller that sends one means to be that service.
    let service = match header(h, SERVICE_TOKEN_HEADER) {
        Some(token) => match gw.service_of_token(token) {
            Some(name) => Some(name),
            None => return Err(ApiError::new(401, "unknown service token")),
        },
        None => None,
    };
    // A page names its plugin by the path it was served from.
    let plugin = match &service {
        Some(name) => Some(gw.plugin_of_service(name)),
        None => header(h, "referer").and_then(page_plugin),
    };
    // Only a valid service token reaches the service face: a `plugin` surface header without
    // one reads as the default user surface.
    let surface = if service.is_some() {
        Surface::Plugin
    } else {
        header(h, "x-awm-surface").and_then(Surface::parse).filter(|s| *s != Surface::Plugin).unwrap_or(default)
    };
    let mut caller = Caller { node: gw.node.clone(), lane: Lane::Local, ..Caller::default() };
    let mut mode = None;
    let mut session_pid = None;
    let pid = header(h, "x-awm-session-pid").or_else(|| header(h, "x-awm-caller-pid"));
    if service.is_some() && pid.is_none() {
        // A service acting on its own account: trusted, on the service lane.
        caller.lane = Lane::Service;
        caller.trust = Some(crate::caller::TRUSTED.into());
    } else {
        // A local request with no pid comes from no session: a user's tool on this node.
        // A service that forwards a session's pid acts for that session.
        let lookup = match pid.map(str::parse::<u32>) {
            Some(Ok(pid)) => gw.resolve_caller(pid, header(h, awm_proto::native::SESSION_KEY_HEADER)).await,
            Some(Err(_)) => crate::caller::Lookup::Failed,
            None => crate::caller::Lookup::NoOwner { mode: None },
        };
        if let crate::caller::Lookup::Session(a) = &lookup {
            session_pid = a.get(crate::caller::FOUND_PID).and_then(Value::as_u64).map(|p| p as u32);
        }
        mode = crate::caller::fill(&mut caller, &lookup, &gw.projects());
    }
    let as_ = header(h, "x-awm-as").map(str::to_string);
    Ok(CallContext { caller, as_, surface, plugin, mode, pid: session_pid, stable: false })
}

/// The plugin whose page sent a request, from its Referer `<origin>/p/<plugin>/<page>/...`.
fn page_plugin(referer: &str) -> Option<String> {
    let path = referer.split_once("://").map_or(referer, |(_, rest)| rest.find('/').map_or("", |i| &rest[i..]));
    let mut parts = path.strip_prefix("/p/")?.splitn(3, '/');
    let plugin = parts.next().filter(|p| awm_proto::valid_tool_name(p))?;
    parts.next().filter(|page| !page.is_empty())?;
    Some(plugin.to_string())
}

/// A probe that names no session sees no private plugin.
async fn status(State(gw): Gw) -> Json<Value> {
    Json(gw.status(&Caller::default()))
}

#[derive(Deserialize)]
struct ToolsQuery {
    view: Option<String>,
    /// For `view=session`: the tools the session loaded, and the picked tools it unloaded, each comma-separated.
    #[serde(default)]
    load: String,
    #[serde(default)]
    hide: String,
}

/// `view=session` is a session's MCP list, from the loads its proxy holds; no view is the
/// CLI's flat list.
async fn tools(State(gw): Gw, Query(q): Query<ToolsQuery>) -> Json<Value> {
    let tools = match q.view.as_deref() {
        Some("session") => {
            let names = |s: &str| s.split(',').filter(|n| !n.is_empty()).map(str::to_string).collect::<BTreeSet<String>>();
            gw.session_list(&names(&q.load), &names(&q.hide))
        }
        _ => gw.flat_tools(),
    };
    Json(json!({"tools": tools}))
}

/// A caller token belongs on `/mcp`. Anywhere else it would pass as a trusted local caller.
fn refuse_token(h: &HeaderMap) -> Result<(), ApiError> {
    match header(h, crate::isolated::TOKEN_HEADER) {
        Some(_) => Err(ApiError::new(403, "an isolated session calls awm only through /mcp")),
        None => Ok(()),
    }
}

async fn invoke(State(gw): Gw, h: HeaderMap, body: Option<Json<Value>>) -> Result<Json<Value>, ApiError> {
    refuse_token(&h)?;
    let Some(Json(body)) = body else { return Err(ApiError::new(422, "body must be a JSON object")) };
    let Some(name) = body.get("name").and_then(Value::as_str) else {
        return Err(ApiError::new(400, "missing 'name' in payload"));
    };
    let args = body.get("args").cloned().filter(|a| !a.is_null()).unwrap_or_else(|| json!({}));
    let mut ctx = context(&gw, &h, Surface::Http).await?;
    ctx.stable = body.get("stable").and_then(Value::as_bool).unwrap_or(false);
    let session = ctx.caller.lane == Lane::Local && matches!(ctx.surface, Surface::Mcp | Surface::Cli);
    let again = session.then(|| args.clone());
    let invoked = gw.invoke_marked(name, args, &ctx).await?;
    let mut result = invoked.text;
    // The session's node is where inline file content lands; a plugin or a peer takes it as sent.
    // Each further piece is the session's own call again, through every gate.
    if let Some(args) = &again {
        let (gw, ctx) = (&gw, &ctx);
        let more = |overlay: Value| async move { gw.invoke(name, crate::files::with_more(args, &overlay), ctx).await.map_err(|e| e.detail.to_string()) };
        result = crate::files::localize(&result, &gw.node, more).await;
    }
    let mut reply = json!({"result": result});
    if invoked.experimental {
        reply["experimental"] = json!(true);
        reply["notice"] = json!(gw.notices.first(ctx.caller.session.as_deref(), name));
    }
    Ok(Json(reply))
}

#[derive(Deserialize)]
struct UsageQuery {
    days: Option<i64>,
}

async fn usage_get(State(gw): Gw, h: HeaderMap, Query(q): Query<UsageQuery>) -> Result<Json<Value>, ApiError> {
    let ctx = context(&gw, &h, Surface::Http).await?;
    Ok(Json(gw.usage_view(q.days.unwrap_or(crate::usage::WINDOW_DAYS), &ctx.caller)))
}

async fn usage_post(State(gw): Gw, Json(ev): Json<UsageEvent>) -> Result<Json<Value>, ApiError> {
    if ev.plugin.trim().is_empty() {
        return Err(ApiError::new(400, "usage event needs a plugin"));
    }
    gw.record_usage(ev);
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct RegisterReq {
    name: String,
    #[serde(default)]
    pid: Option<i64>,
    #[serde(default)]
    overlay: bool,
    /// The loopback URL of the service's own HTTP server, served at `/s/<name>/`.
    #[serde(default)]
    mount: Option<String>,
    /// Its mesh socket, public key, build and SDK version (mesh-wire § A service's start).
    #[serde(default)]
    socket: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    build: Option<String>,
    #[serde(default)]
    sdk: Option<String>,
}

async fn register(State(gw): Gw, h: HeaderMap, Json(req): Json<RegisterReq>) -> Result<Json<Value>, ApiError> {
    if req.overlay {
        return Err(ApiError::new(409, "the Rust gateway does not run shadow overlays"));
    }
    // Each build of a service registers under its own key and proves its own token.
    let build = crate::catalogue::build_of(req.build.as_deref());
    let key = awm_proto::mesh::instance(&req.name, build);
    // A token that is not this service's is refused, so one service cannot register as another.
    let sent = header(&h, SERVICE_TOKEN_HEADER);
    let must_prove = sent.is_some() || gw.token_file_of(&key).is_some();
    if must_prove && !gw.token_matches(&key, sent.unwrap_or_default()) {
        tracing::warn!("service {}: register without its service token; refused", req.name);
        return Err(ApiError::new(403, format!("service {:?} needs its service token", req.name)));
    }
    if let Some(m) = req.mount.as_deref().filter(|m| !crate::mount::valid_mount(m)) {
        return Err(ApiError::new(400, format!("mount {m:?} is not a loopback http URL")));
    }
    let plugin = gw.plugin_of_service(&req.name);
    let mesh = crate::hub::MeshReg {
        socket: req.socket.clone(),
        key: req.key.clone(),
        build,
        sdk: req.sdk.clone().unwrap_or_default(),
    };
    let Ok(id) = gw.hub.register(&key, &plugin, req.pid, req.mount.clone(), mesh) else {
        return Err(ApiError::new(409, format!("service {:?} already has a live instance connected", req.name)));
    };
    tracing::info!("registered service {key} (plugin {plugin}) pid {:?}", req.pid);
    gw.supervisor.journal.update_existing(&key, |e| e.service_id = Some(id.clone()));
    gw.publish_service_event(&key, &plugin, req.pid, crate::telemetry::ServiceEvent::Up);
    gw.refresh_catalogue();
    let workspace = gw.cfg().workspace.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    Ok(Json(json!({
        "service_id": id,
        "name": req.name,
        "control_ws_path": format!("/hub/service/control/{id}"),
        "canonical_workspace": workspace,
    })))
}

/// A socket that takes a full inline file in one frame.
fn sized(ws: WebSocketUpgrade) -> WebSocketUpgrade {
    ws.max_message_size(awm_proto::CONTROL_WS_BYTES).max_frame_size(awm_proto::CONTROL_WS_BYTES)
}

async fn control(State(gw): Gw, Path(id): Path<String>, ws: WebSocketUpgrade) -> Response {
    // Refuse before the upgrade, as today: the Python adapter reads 403 and 409 as "stand down".
    if !gw.hub.services().iter().any(|s| s.id == id) {
        return (StatusCode::FORBIDDEN, "unknown service").into_response();
    }
    sized(ws).on_upgrade(move |socket| control_socket(gw, id, socket))
}

async fn control_socket(gw: Arc<Gateway>, id: String, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (name, mut rx) = match gw.hub.claim(&id) {
        Claim::Claimed { name, rx } => (name, rx),
        Claim::Held => {
            let _ = sink.send(Message::Close(Some(CloseFrame { code: 4409, reason: "lease already held".into() }))).await;
            return;
        }
        Claim::Unknown => {
            let _ = sink.send(Message::Close(Some(CloseFrame { code: 4404, reason: "unknown service".into() }))).await;
            return;
        }
    };
    tracing::info!("control WS open for {name}");
    let writer = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let (bindings, drop_unbound) = gw.bindings(&name);
    while let Some(Ok(msg)) = stream.next().await {
        let text = match msg {
            Message::Text(t) => t.to_string(),
            Message::Close(_) => break,
            _ => continue,
        };
        let Ok(frame) = serde_json::from_str::<Value>(&text) else { continue };
        match frame.get("kind").and_then(Value::as_str) {
            Some("ready") => {
                gw.hub.ready(&name, frame.get("api").unwrap_or(&Value::Null), &bindings, drop_unbound);
                gw.refresh_catalogue();
            }
            Some("usage") => {
                let mut f = frame.clone();
                let plugin = gw.plugin_of_service(&name);
                // An SDK's count of the calls it made: the line is the callee's, named by its caller.
                if let Some(tool) = frame.get("tool").and_then(Value::as_str) {
                    f["plugin"] = json!(gw.owner(tool).map_or_else(|| tool.to_string(), |o| o.plugin));
                    f["name"] = json!(plugin);
                } else {
                    f["plugin"] = json!(plugin);
                }
                match serde_json::from_value::<UsageEvent>(f) {
                    Ok(ev) => gw.record_usage(ev),
                    Err(e) => tracing::warn!("{name}: bad usage frame: {e}"),
                }
            }
            Some("answered") => gw.answered(&name, frame["function"].as_str().unwrap_or_default()),
            Some(other) => tracing::debug!("{name}: ignored frame kind {other}"),
            None => {}
        }
    }
    if let Some((plugin, pid)) = gw.hub.disconnected(&name, &id) {
        gw.publish_service_event(&name, &plugin, pid, crate::telemetry::ServiceEvent::Down);
        gw.refresh_catalogue();
    }
    writer.abort();
    tracing::info!("control WS closed for {name}");
}

/// `GET /hub/emit/<service>/<topic>` and `GET /hub/session/<service>/<kind>` (`streams.rs`).
#[derive(Deserialize)]
struct StreamQuery {
    /// Open the stream on this peer's socket.
    node: Option<String>,
    /// Open it on the stable build only.
    #[serde(default)]
    stable: bool,
}

async fn stream(State(gw): Gw, h: HeaderMap, uri: axum::http::Uri, Query(q): Query<StreamQuery>, ws: WebSocketUpgrade) -> Result<Response, ApiError> {
    refuse_token(&h)?;
    let mut ctx = context(&gw, &h, Surface::Http).await?;
    ctx.stable = q.stable;
    if crate::modes::is_restricted(ctx.mode.as_deref()) {
        return Err(ApiError::new(403, format!("mode {:?} may not open a stream", ctx.mode.as_deref().unwrap_or_default())));
    }
    let pipe = gw.open_stream(uri.path(), q.node.as_deref(), &ctx)?;
    Ok(sized(ws).on_upgrade(move |socket| crate::streams::relay(socket, pipe)))
}

/// `GET /hub/edge/<node>`: the far end of `node`'s catalogue link, opened by `awm edge-serve`
/// with the edge token. It sends the catalogue cut for `node` on open and on each change, and
/// takes the callers `node` announces.
async fn edge_link(State(gw): Gw, Path(node): Path<String>, h: HeaderMap, ws: WebSocketUpgrade) -> Result<Response, ApiError> {
    from_edge_serve(&gw, &h)?;
    Ok(sized(ws).on_upgrade(move |mut socket| async move {
        let mut changed = gw.catalogue.changed.subscribe();
        let cut = |gw: &Gateway| Message::Text(serde_json::to_string(&gw.catalogue.cut_for(&node)).expect("json").into());
        if socket.send(cut(&gw)).await.is_err() {
            return;
        }
        loop {
            tokio::select! {
                inc = socket.recv() => match inc {
                    Some(Ok(Message::Text(t))) => match serde_json::from_str::<crate::catalogue::PeerCallers>(&t) {
                        Ok(callers) if callers.node == node => gw.catalogue.set_callers(callers),
                        Ok(callers) => tracing::warn!("edge {node}: callers named {:?}; ignored", callers.node),
                        Err(e) => tracing::warn!("edge {node}: bad callers: {e}"),
                    },
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                c = changed.changed() => {
                    if c.is_err() || socket.send(cut(&gw)).await.is_err() {
                        break;
                    }
                }
            }
        }
    }))
}

fn from_edge_serve(gw: &Gateway, h: &HeaderMap) -> Result<(), ApiError> {
    let expected = std::fs::read_to_string(gw.state.join(crate::peer::EDGE_TOKEN)).unwrap_or_default();
    if expected.trim().is_empty() || header(h, crate::peer::EDGE_TOKEN_HEADER) != Some(expected.trim()) {
        return Err(ApiError::new(403, "only awm edge-serve opens an edge link"));
    }
    Ok(())
}

/// `GET /hub/standby/<node>`: one `standby_take` or `standby_release` from the partner `node`,
/// opened by `awm edge-serve` with the edge token. One request in, one answer out.
async fn standby_link(State(gw): Gw, Path(node): Path<String>, h: HeaderMap, ws: WebSocketUpgrade) -> Result<Response, ApiError> {
    from_edge_serve(&gw, &h)?;
    Ok(sized(ws).on_upgrade(move |mut socket| async move {
        let Some(Ok(Message::Text(t))) = socket.recv().await else { return };
        let request: Value = serde_json::from_str(&t).unwrap_or_default();
        let answer = gw.standby_from(&node, &request).await;
        let _ = socket.send(Message::Text(answer.to_string().into())).await;
    }))
}

/// This node's tools.
async fn table(State(gw): Gw) -> Json<Value> {
    Json(json!(gw.local_table()))
}

/// The owner of a tool name, looked up now.
async fn tool_owner(State(gw): Gw, Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    gw.owner(&name).map(|o| Json(json!(o))).ok_or_else(|| ApiError::new(404, format!("no plugin serves tool {name:?}")))
}

/// Every provider of `<contract>@<major>`, looked up now. A bare name means major 1.
async fn contract_providers(State(gw): Gw, Path(contract): Path<String>) -> Result<Json<Value>, ApiError> {
    let (name, major) = match contract.split_once('@') {
        Some((n, m)) => (n.to_string(), m.parse().map_err(|_| ApiError::new(400, format!("bad major in {contract:?}")))?),
        None => (contract.clone(), 1),
    };
    Ok(Json(json!(gw.providers(&name, major))))
}

async fn plugins(State(gw): Gw, h: HeaderMap) -> Result<Json<Value>, ApiError> {
    let ctx = context(&gw, &h, Surface::Http).await?;
    Ok(Json(gw.plugins_view(&ctx.caller)))
}

async fn reload(State(gw): Gw, h: HeaderMap, body: Option<Json<Value>>) -> Result<Json<Value>, ApiError> {
    refuse_token(&h)?;
    let request = crate::gateway::ReloadRequest::from_args(&body.map(|b| b.0).unwrap_or(Value::Null));
    gw.reload(&request).await.map(Json)
}

#[derive(Deserialize)]
struct InstallBody {
    sources: Vec<String>,
    #[serde(default)]
    approval: Option<String>,
    #[serde(flatten)]
    home: Option<crate::install::Home>,
}

async fn install(State(gw): Gw, h: HeaderMap, Json(body): Json<InstallBody>) -> Result<Json<Value>, ApiError> {
    refuse_token(&h)?;
    let ctx = context(&gw, &h, Surface::Http).await?;
    gw.install(&body.sources, body.approval.as_deref(), body.home, &ctx.caller).await.map(Json)
}

#[derive(Deserialize)]
struct UninstallBody {
    name: String,
}

async fn uninstall(State(gw): Gw, h: HeaderMap, Json(body): Json<UninstallBody>) -> Result<Json<Value>, ApiError> {
    refuse_token(&h)?;
    gw.uninstall(&body.name).await.map(Json)
}

async fn page_root(State(gw): Gw, Path((plugin, page)): Path<(String, String)>) -> Response {
    serve_page(&gw, &plugin, &page, "")
}

async fn page_file(State(gw): Gw, Path((plugin, page, path)): Path<(String, String, String)>) -> Response {
    serve_page(&gw, &plugin, &page, &path)
}

/// `POST /p/<plugin>/<page>/<function>`: a page calls its own plugin's service, with the
/// arguments as the body. The JSON body type keeps another site's form from posting here.
async fn page_call(State(gw): Gw, Path((plugin, page, function)): Path<(String, String, String)>, h: HeaderMap, Json(args): Json<Value>) -> Result<Json<Value>, ApiError> {
    refuse_token(&h)?;
    let ctx = context(&gw, &h, Surface::Page).await?;
    gw.page_call(&plugin, &page, &function, args, &ctx).await.map(Json)
}

fn serve_page(gw: &Gateway, plugin: &str, page: &str, path: &str) -> Response {
    let Some((dir, entry)) = gw.page_dir(plugin, page) else {
        return (StatusCode::NOT_FOUND, "no such page").into_response();
    };
    if path.split('/').any(|seg| seg == "..") {
        return (StatusCode::BAD_REQUEST, "bad path").into_response();
    }
    let mut file = dir.join(path);
    if path.is_empty() || file.is_dir() {
        file = file.join(&entry);
    }
    // A client-side route has no extension: answer with the entry document.
    if !file.is_file() && std::path::Path::new(path).extension().is_none() {
        file = dir.join(&entry);
    }
    let Ok(bytes) = std::fs::read(&file) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let mime = mime_guess::from_path(&file).first_or_octet_stream();
    if mime.essence_str() == "text/html" {
        let mut ev = UsageEvent::new(plugin, Surface::Page);
        ev.name = Some(page.to_string());
        gw.record_usage(ev);
    }
    ([(header::CONTENT_TYPE, mime.to_string())], Body::from(bytes)).into_response()
}

async fn mcp_no_stream() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, "this MCP door answers POST only").into_response()
}

/// `POST /mcp`: MCP over streamable HTTP with JSON replies, for an isolated session.
async fn mcp(State(gw): Gw, h: HeaderMap, body: axum::body::Bytes) -> Response {
    use crate::isolated::rpc_error;
    let Some(token) = header(&h, crate::isolated::TOKEN_HEADER) else {
        return (StatusCode::UNAUTHORIZED, Json(json!({"detail": "X-Awm-Caller-Token is required"}))).into_response();
    };
    let holder = match gw.holder_of(token).await {
        Ok(Some(holder)) => holder,
        Ok(None) => return (StatusCode::UNAUTHORIZED, Json(json!({"detail": "unknown caller token"}))).into_response(),
        Err(e) => {
            tracing::warn!("isolated door: token lookup failed: {}", e.detail);
            return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"detail": format!("cannot check the caller token: {}", e.detail)})))
                .into_response();
        }
    };
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(rpc_error(&Value::Null, -32700, e.to_string()))).into_response(),
    };
    let batch = msg.is_array();
    let mut replies = Vec::new();
    for m in msg.as_array().cloned().unwrap_or_else(|| vec![msg]) {
        if let Some(r) = mcp_message(&gw, &holder, &m).await {
            replies.push(r);
        }
    }
    match (batch, replies.len()) {
        (_, 0) => StatusCode::ACCEPTED.into_response(),
        (false, _) => Json(replies.remove(0)).into_response(),
        (true, _) => Json(Value::Array(replies)).into_response(),
    }
}

async fn mcp_message(gw: &Gateway, holder: &crate::isolated::Holder, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let method = msg.get("method").and_then(Value::as_str)?;
    let result = match method {
        "initialize" => json!({
            "protocolVersion": msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "awm", "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": gw.isolated_list(holder)}),
        "tools/call" => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            let tool = params.get("name").and_then(Value::as_str).unwrap_or("");
            let envelope = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let (text, is_error) = match gw.invoke_isolated(holder, tool, &envelope).await {
                Ok(text) => (text, false),
                Err(e) => {
                    let detail = match e.detail {
                        Value::String(s) => s,
                        other => other.to_string(),
                    };
                    (format!("Error {}: {detail}", e.status), true)
                }
            };
            json!({"content": [{"type": "text", "text": text}], "isError": is_error})
        }
        other => return Some(crate::isolated::rpc_error(&id, -32601, format!("method {other:?} not found"))),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}
