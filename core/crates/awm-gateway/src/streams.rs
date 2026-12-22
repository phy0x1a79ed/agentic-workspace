//! Streams beside calls for an HTTP client: a service's emit topics and its direct sessions.
//!
//! A subscriber opens `GET /hub/emit/<service>/<topic>` and gets each payload the service
//! emits on that topic as one JSON text frame. A session opens `GET /hub/session/<service>/<kind>`
//! and sends its init object as the first text frame. The gateway dials the service's socket for
//! either (mesh-wire § The socket protocol). The gateway's own topics, such as `awm/plugins`,
//! publish here.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use awm_proto::mesh::SessionBody;
use awm_proto::{CallContext, WsMsg};
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::gateway::{ApiError, Gateway};
use crate::peer::WsPipe;

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a session waits for its client's init frame.
const INIT_TIMEOUT: Duration = Duration::from_secs(15);

struct Subscriber {
    tx: mpsc::UnboundedSender<WsMsg>,
}

#[derive(Default)]
pub struct Topics {
    subs: Mutex<HashMap<(String, String), Vec<Subscriber>>>,
}

impl Topics {
    pub fn subscribe(&self, service: &str, topic: &str) -> mpsc::UnboundedReceiver<WsMsg> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut subs = self.subs.lock().unwrap_or_else(|p| p.into_inner());
        subs.entry((service.into(), topic.into())).or_default().push(Subscriber { tx });
        rx
    }

    /// Fan one `emit` frame out to the topic's subscribers, dropping those that left.
    pub fn publish(&self, service: &str, topic: &str, payload: &Value) {
        let mut subs = self.subs.lock().unwrap_or_else(|p| p.into_inner());
        let Some(list) = subs.get_mut(&(service.to_string(), topic.to_string())) else { return };
        let text = payload.to_string();
        list.retain(|s| s.tx.send(WsMsg::Text(text.clone())).is_ok());
        if list.is_empty() {
            subs.remove(&(service.to_string(), topic.to_string()));
        }
    }

    pub fn count(&self) -> usize {
        self.subs.lock().unwrap_or_else(|p| p.into_inner()).values().map(Vec::len).sum()
    }
}

/// Split `/hub/emit/<service>/<topic>` or `/hub/session/<service>/<kind>` into its parts.
fn parts(path: &str) -> Option<(&str, &str, &str)> {
    let rest = path.strip_prefix("/hub/")?;
    let mut it = rest.splitn(3, '/');
    let (what, service, name) = (it.next()?, it.next()?, it.next()?);
    let name = name.split('?').next().unwrap_or(name);
    (!service.is_empty() && !name.is_empty() && !name.contains('/')).then_some((what, service, name))
}

/// Where a stream opens: a local socket, or a socket across an edge.
enum At {
    Local(std::path::PathBuf),
    /// With the call token, held while the stream lives, and its first link.
    Edge(std::path::PathBuf, String, bool, (crate::tokens::Minted, Vec<awm_proto::mesh::Link>)),
}

impl Gateway {
    fn knows_service(&self, service: &str) -> bool {
        self.hub.status(service).is_some()
            || self.read_load().plugins.iter().flat_map(|p| &p.services).any(|s| s.name == service)
    }

    /// Open a stream path for `ctx`: the gateway's own topic, the service's socket, or with
    /// `node` the service's socket on that peer. Refusals of the path come back before any socket
    /// opens, and the service's own as the stream's close reason.
    pub fn open_stream(&self, path: &str, node: Option<&str>, ctx: &CallContext) -> Result<WsPipe, ApiError> {
        let Some((what, service, name)) = parts(path) else { return Err(ApiError::new(404, format!("no stream at {path}"))) };
        let remote = node.filter(|n| *n != self.node);
        if remote.is_none() && what == "emit" && service == crate::lifecycle::SERVICE {
            let mut all = self.topics.subscribe(service, name);
            // A subscriber sends nothing: its messages go nowhere.
            let (tx, _) = mpsc::unbounded_channel();
            let (seen, rx) = mpsc::unbounded_channel();
            let (gw, caller) = (self.weak(), ctx.caller.clone());
            tokio::spawn(async move {
                // A private plugin's events reach only the callers its listings do.
                let hides = |m: &WsMsg| {
                    let WsMsg::Text(text) = m else { return false };
                    let event: Value = serde_json::from_str(text).unwrap_or_default();
                    event["plugin"].as_str().is_some_and(|p| gw.upgrade().is_some_and(|gw| gw.hidden_plugins(&caller).contains(p)))
                };
                loop {
                    tokio::select! {
                        m = all.recv() => match m {
                            Some(m) if hides(&m) => {}
                            Some(m) => if seen.send(m).is_err() { return },
                            None => return,
                        },
                        _ = seen.closed() => return,
                    }
                }
            });
            return Ok(WsPipe { tx, rx });
        }
        let at = match remote {
            Some(node) => {
                let peers = self.catalogue.peers();
                let entry = peers.get(node).and_then(|c| c.entries.iter().find(|e| e.service == service));
                let Some(entry) = entry else { return Err(ApiError::new(404, format!("Unknown service {service:?} on {node}"))) };
                let (edge, socket, wake) = self.edge_target(node, entry, ctx)?;
                // The host reads the caller only from the token's chain (mesh-wire § Faces).
                let ttl = Duration::from_secs(crate::tokens::SESSION_TTL_S);
                At::Edge(edge, socket, wake, self.mint_for(node, &entry.plugin, ctx, ttl)?)
            }
            None => {
                if !self.knows_service(service) {
                    return Err(ApiError::new(404, format!("Unknown service {service:?}")));
                }
                use awm_proto::mesh::{instance, Build};
                let up = |build| self.hub.socket_of(&instance(service, build));
                let socket = if ctx.stable { up(Build::Stable) } else { up(Build::Experimental).or_else(|| up(Build::Stable)) };
                match socket {
                    Some(socket) => At::Local(std::path::PathBuf::from(socket)),
                    None if ctx.stable && up(Build::Experimental).is_some() => return Err(ApiError::new(503, self.no_stable_build(service))),
                    None => return Err(ApiError::new(503, format!("service {service:?} is not up"))),
                }
            }
        };
        let (mine, theirs) = WsPipe::pair();
        let Some(gw) = self.weak().upgrade() else { return Err(ApiError::new(503, "the gateway is stopping")) };
        let (what, service, name, ctx) = (what.to_string(), service.to_string(), name.to_string(), ctx.clone());
        tokio::spawn(async move {
            let WsPipe { tx, mut rx } = theirs;
            let target = match &at {
                At::Local(socket) => crate::meshcall::Target::Local(socket),
                At::Edge(edge, socket, wake, _) => crate::meshcall::Target::Edge { edge, socket: socket.clone(), wake: *wake },
            };
            let (key, node) = (&gw.catalogue.key, gw.node.as_str());
            let opened = match what.as_str() {
                "emit" => crate::meshcall::emit(&target, key, node, &service, &name).await,
                _ => {
                    let init = match tokio::time::timeout(INIT_TIMEOUT, rx.recv()).await {
                        Ok(Some(WsMsg::Text(t))) => serde_json::from_str::<Value>(&t).unwrap_or(Value::Null),
                        _ => {
                            let _ = tx.send(WsMsg::Close(Some("the first frame must be the init JSON object".into())));
                            return;
                        }
                    };
                    let mut body = SessionBody { kind: name.clone(), init, caller: Some(ctx.caller.clone()), ..SessionBody::default() };
                    if let At::Edge(_, _, _, (minted, chain)) = &at {
                        (body.caller, body.token, body.chain) = (None, Some(minted.token.clone()), chain.clone());
                    }
                    crate::meshcall::session(&target, key, node, &service, &body, OPEN_TIMEOUT).await
                }
            };
            match opened {
                Ok((reply, conn)) if reply.ok => pump(conn, WsPipe { tx, rx }, what == "emit").await,
                Ok((reply, _)) => {
                    let _ = tx.send(WsMsg::Close(Some(reply.error.unwrap_or_else(|| "refused".into()))));
                }
                Err(e) => {
                    let _ = tx.send(WsMsg::Close(Some(e.to_string())));
                }
            }
        });
        Ok(mine)
    }
}

/// Carry a socket's lines to a pipe and back: an emit's payloads as text, a session's
/// `WsMsg` lines as the messages they encode.
async fn pump(mut conn: crate::meshcall::Conn, pipe: WsPipe, emit: bool) {
    let WsPipe { tx, mut rx } = pipe;
    loop {
        tokio::select! {
            inc = conn.recv() => {
                let msg = match inc {
                    Ok(Some(line)) if emit => WsMsg::Text(line),
                    Ok(Some(line)) => match serde_json::from_str::<WsMsg>(&line) {
                        Ok(m) => m,
                        Err(_) => continue,
                    },
                    _ => WsMsg::Close(None),
                };
                let done = matches!(msg, WsMsg::Close(_));
                if tx.send(msg).is_err() || done {
                    break;
                }
            }
            out = rx.recv(), if !emit => match out {
                Some(m) => {
                    let close = matches!(m, WsMsg::Close(_));
                    if conn.send(&serde_json::to_string(&m).expect("json")).await.is_err() || close {
                        break;
                    }
                }
                None => break,
            },
        }
    }
}

/// Relay an axum WebSocket and a pipe until either ends.
pub async fn relay(ws: WebSocket, pipe: WsPipe) {
    let WsPipe { tx, mut rx } = pipe;
    let (mut sink, mut stream) = ws.split();
    loop {
        tokio::select! {
            out = rx.recv() => {
                let msg = match out {
                    Some(WsMsg::Text(t)) => Message::Text(t.into()),
                    Some(WsMsg::Binary(b)) => Message::Binary(b.into()),
                    Some(WsMsg::Close(reason)) => {
                        let frame = reason.map(|r| CloseFrame { code: 1011, reason: r.into() });
                        let _ = sink.send(Message::Close(frame)).await;
                        break;
                    }
                    None => {
                        let _ = sink.send(Message::Close(None)).await;
                        break;
                    }
                };
                if sink.send(msg).await.is_err() {
                    break;
                }
            }
            inc = stream.next() => {
                let msg = match inc {
                    Some(Ok(Message::Text(t))) => WsMsg::Text(t.to_string()),
                    Some(Ok(Message::Binary(b))) => WsMsg::Binary(b.to_vec()),
                    Some(Ok(Message::Close(f))) => {
                        let _ = tx.send(WsMsg::Close(f.map(|f| f.reason.to_string()).filter(|r| !r.is_empty())));
                        break;
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(_)) | None => {
                        let _ = tx.send(WsMsg::Close(None));
                        break;
                    }
                };
                if tx.send(msg).is_err() {
                    break;
                }
            }
        }
    }
}
