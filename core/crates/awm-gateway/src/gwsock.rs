//! `<run>/gateway.sock` (mesh-wire § The gateway's socket): the `gateway` tool, its topics and
//! the token verbs, for the plugins on this node.

use std::sync::Arc;

use awm_proto::mesh::{Asked, CallBody, CallerEntry, CallerList, EmitBody, Hello, Link, Op, Reply, GATEWAY_PLUGIN, MAX_LINE};
use awm_proto::{CallContext, Caller, Lane, Surface, WsMsg};
use awm_trust::mesh::{admit, Nonces};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::gateway::Gateway;

impl Gateway {
    /// Serve `gateway.sock` until the listener fails.
    pub async fn serve_gateway_socket(self: Arc<Self>) -> std::io::Result<()> {
        let path = self.catalogue.paths.gateway();
        std::fs::create_dir_all(path.parent().expect("under run"))?;
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(awm_proto::mesh::SOCKET_MODE))?;
        let nonces = Arc::new(Nonces::default());
        loop {
            let (stream, _) = listener.accept().await?;
            let (gw, nonces) = (self.clone(), nonces.clone());
            tokio::spawn(async move { gw.gateway_conn(stream, &nonces).await });
        }
    }

    /// Every local plugin, by its key, may ask the gateway anything it serves.
    fn gateway_callers(&self) -> CallerList {
        let all = vec!["*".to_string()];
        let callers = self
            .catalogue
            .local_plugins()
            .into_iter()
            .map(|(plugin, key)| CallerEntry {
                node: self.node.clone(),
                plugin,
                key,
                verbs: all.clone(),
                user: vec![],
                emits: all.clone(),
                sessions: vec![],
            })
            .collect();
        CallerList { service: GATEWAY_PLUGIN.into(), callers, ..CallerList::default() }
    }

    async fn gateway_conn(&self, stream: UnixStream, nonces: &Nonces) {
        let (r, mut w) = stream.into_split();
        let mut lines = BufReader::new(r).lines();
        let (Ok(Some(hello)), Ok(Some(body))) = (lines.next_line().await, lines.next_line().await) else { return };
        if hello.len() > MAX_LINE || body.len() > MAX_LINE {
            return;
        }
        let send = |reply: &Reply| format!("{}\n", serde_json::to_string(reply).expect("json"));
        let Ok(hello) = serde_json::from_str::<Hello>(&hello) else { return };
        let asked_topic;
        let asked = match hello.op {
            Op::Call => Asked::Verb("*"),
            Op::Emit => {
                asked_topic = serde_json::from_str::<EmitBody>(&body).map(|b| b.topic).unwrap_or_default();
                Asked::Topic(&asked_topic)
            }
            Op::Session => Asked::Session(""),
        };
        if let Err(e) = admit(&hello, &body, GATEWAY_PLUGIN, &self.gateway_callers(), asked, nonces) {
            let _ = w.write_all(send(&Reply::refused(403, e.to_string())).as_bytes()).await;
            return;
        }
        match hello.op {
            Op::Call => {
                let reply = match serde_json::from_str::<CallBody>(&body) {
                    Ok(call) => self.gateway_call(&hello.plugin, call).await,
                    Err(e) => Reply::refused(400, format!("bad call body: {e}")),
                };
                let _ = w.write_all(send(&reply).as_bytes()).await;
            }
            Op::Emit => {
                let topic = serde_json::from_str::<EmitBody>(&body).map(|b| b.topic).unwrap_or_default();
                let Some((service, name)) = topic.split_once('/') else {
                    let _ = w.write_all(send(&Reply::refused(404, format!("no topic {topic:?}"))).as_bytes()).await;
                    return;
                };
                let mut rx = self.topics.subscribe(service, name);
                if w.write_all(send(&Reply::ok(Value::Null)).as_bytes()).await.is_err() {
                    return;
                }
                loop {
                    tokio::select! {
                        msg = rx.recv() => match msg {
                            Some(WsMsg::Text(t)) => if w.write_all(format!("{t}\n").as_bytes()).await.is_err() { return },
                            Some(_) => {}
                            None => return,
                        },
                        // The subscriber closing its side ends the subscription.
                        line = lines.next_line() => if !matches!(line, Ok(Some(_))) { return },
                    }
                }
            }
            Op::Session => {
                let _ = w.write_all(send(&Reply::refused(404, "the gateway opens no session")).as_bytes()).await;
            }
        }
    }

    async fn gateway_call(&self, plugin: &str, call: CallBody) -> Reply {
        let args = &call.args;
        let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let tokens = &self.identities;
        let answer = match call.verb.as_str() {
            "token_resolve" => tokens.resolve(&text("token")).map(|id| json!(id)),
            "token_child" => tokens.child(&self.node, &text("token"), plugin, &text("to")).map(|t| json!({"token": t})),
            "token_link" => {
                let chain: Vec<Link> = serde_json::from_value(args.get("chain").cloned().unwrap_or(json!([]))).unwrap_or_default();
                tokens
                    .link(&self.catalogue.key, &self.catalogue.node_keys(), &self.node, &text("token"), chain, plugin, &text("to"), &text("to_node"))
                    .map(|c| json!({"chain": c}))
            }
            _ => {
                let ctx = CallContext {
                    caller: Caller { node: self.node.clone(), lane: Lane::Service, trust: Some(crate::caller::TRUSTED.into()), ..Caller::default() },
                    plugin: Some(plugin.to_string()),
                    ..CallContext::local(&self.node, Surface::Plugin)
                };
                return match self.native(awm_proto::native::GATEWAY, &call.verb, &call.args, &ctx).await {
                    Ok(v) => Reply::ok(v),
                    Err(e) => Reply::refused(e.status, e.detail.as_str().map(str::to_string).unwrap_or_else(|| e.detail.to_string())),
                };
            }
        };
        match answer {
            Ok(v) => Reply::ok(v),
            Err(e) => Reply::refused(403, e.to_string()),
        }
    }
}
