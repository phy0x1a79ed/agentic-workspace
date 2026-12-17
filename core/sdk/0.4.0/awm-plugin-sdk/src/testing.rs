//! A stand-in mesh for a plugin's tests: stub tools on this node or a peer, answered by a
//! closure, with every call recorded and emit topics a test publishes on. It admits every
//! hello, so a test needs no caller lists or keys.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use awm_proto::mesh::{parse_socket_name, GATEWAY_PLUGIN, write_json, Build, BuildState, CallBody, Catalogue, EmitBody, Entry, Hello, NodeCatalogue, Op, Paths, Reply, Tunnel, VerbEntry};
use awm_proto::manifest::Level;
use serde_json::Value;
use tokio::io::BufReader;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

use crate::hub::Hub;
use crate::mesh::{read_line, write_line};

/// One call a stub tool answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub node: String,
    pub tool: String,
    pub verb: String,
    pub args: Value,
    /// The calling plugin.
    pub plugin: String,
    pub token: Option<String>,
}

type Answer = Arc<dyn Fn(&Seen) -> Result<Value, String> + Send + Sync>;

#[derive(Default)]
struct State {
    catalogue: Catalogue,
    answers: HashMap<(String, String), Answer>,
    calls: Vec<Seen>,
    subscribers: HashMap<(String, String), Vec<mpsc::UnboundedSender<String>>>,
}

/// The mesh under one `AWM_DIR`, as the gateway would write it, served by stubs.
#[derive(Clone)]
pub struct StubMesh {
    paths: Paths,
    node: String,
    state: Arc<Mutex<State>>,
}

impl StubMesh {
    /// An empty mesh for `node` under `awm_dir`.
    pub fn new(awm_dir: &Path, node: &str) -> Self {
        let state = State { catalogue: Catalogue { node: node.into(), nodes: Default::default() }, ..State::default() };
        Self { paths: Paths::new(awm_dir), node: node.into(), state: Arc::new(Mutex::new(state)) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A [`Hub`] for `plugin` on this node.
    pub fn hub(&self, plugin: &str) -> Hub {
        Hub::new(&self.paths.awm_dir, &self.node, plugin, self.paths.plugin_key(plugin))
    }

    /// Serve `tool` (its plugin and service of the same name) on `node`, with these verbs, each
    /// call answered by `answer`: an error is the verb's failure. Tool `gateway` serves the
    /// gateway's own socket, for its verbs and topics.
    pub fn tool(&self, tool: &str, node: &str, verbs: &[&str], answer: impl Fn(&Seen) -> Result<Value, String> + Send + Sync + 'static) -> &Self {
        let local = node == self.node;
        let socket = match (tool == GATEWAY_PLUGIN, local) {
            (true, _) => self.paths.gateway(),
            (false, true) => self.paths.socket(tool, Build::Stable),
            (false, false) => self.paths.edge(node),
        };
        let first = {
            let mut st = self.lock();
            st.answers.insert((node.into(), tool.into()), Arc::new(answer));
            if tool == GATEWAY_PLUGIN {
                true
            } else {
                self.listed(&mut st, tool, node, verbs, local.then(|| socket.display().to_string()))
            }
        };
        if first {
            if let Some(dir) = socket.parent() {
                std::fs::create_dir_all(dir).expect("the socket's folder");
            }
            let _ = std::fs::remove_file(&socket);
            let listener = UnixListener::bind(&socket).expect("bind a stub socket");
            let (me, node) = (self.clone(), node.to_string());
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(me.clone().serve(stream, node.clone(), !local));
                }
            });
        }
        self
    }

    /// Add `tool` to the catalogue. True when its socket needs a listener.
    fn listed(&self, st: &mut State, tool: &str, node: &str, verbs: &[&str], socket: Option<String>) -> bool {
        let local = socket.is_some();
        {
            let nc = st.catalogue.nodes.entry(node.into()).or_insert_with(|| NodeCatalogue { node: node.into(), connected: true, ..NodeCatalogue::default() });
            nc.entries.retain(|e| e.tool != tool);
            let first = nc.entries.is_empty() || local;
            nc.entries.push(Entry {
                tool: tool.into(),
                plugin: tool.into(),
                service: tool.into(),
                major: 1,
                sdk: String::new(),
                manifest_hash: String::new(),
                implements: vec![],
                key: String::new(),
                verbs: verbs.iter().map(|v| VerbEntry { name: v.to_string(), level: Level::Public, user: true, of: None, files: vec![], identity: false, spec: Value::Null }).collect(),
                calls: vec![],
                emits: vec![],
                sessions: vec![],
                node_arg: false,
                builds: vec![BuildState { build: Build::Stable, version: "0".into(), up: true, socket }],
            });
            write_json(&self.paths.catalogue(), &st.catalogue).expect("write the catalogue");
            first
        }
    }

    /// Every call answered so far, oldest first.
    pub fn calls(&self) -> Vec<Seen> {
        self.lock().calls.clone()
    }

    /// How many subscribers `service`'s `topic` has now.
    pub fn subscribers(&self, service: &str, topic: &str) -> usize {
        self.lock().subscribers.get(&(service.into(), topic.into())).map_or(0, |s| s.iter().filter(|t| !t.is_closed()).count())
    }

    /// Publish `payload` to each subscriber of `service`'s `topic`. Answers how many got it.
    pub fn emit(&self, service: &str, topic: &str, payload: &Value) -> usize {
        let mut st = self.lock();
        let subs = st.subscribers.entry((service.into(), topic.into())).or_default();
        subs.retain(|tx| tx.send(payload.to_string()).is_ok());
        subs.len()
    }

    async fn serve(self, stream: UnixStream, node: String, edge: bool) {
        let (r, mut w) = stream.into_split();
        let mut r = BufReader::new(r);
        let mut service = None;
        if edge {
            let Ok(Some(line)) = read_line(&mut r).await else { return };
            let Some(tunnel) = serde_json::from_str::<Tunnel>(&line).ok() else { return };
            service = parse_socket_name(&tunnel.tunnel).map(|(s, _)| s.to_string());
        }
        let (Ok(Some(hello)), Ok(Some(body))) = (read_line(&mut r).await, read_line(&mut r).await) else { return };
        let Ok(hello) = serde_json::from_str::<Hello>(&hello) else { return };
        let service = service.unwrap_or_else(|| hello.to.clone());
        let reply = |r: Reply| serde_json::to_string(&r).unwrap_or_default();
        match hello.op {
            Op::Call => {
                let body: CallBody = serde_json::from_str(&body).unwrap_or_default();
                let seen = Seen { node: node.clone(), tool: body.tool, verb: body.verb, args: body.args, plugin: hello.plugin, token: body.token };
                let answer = {
                    let mut st = self.lock();
                    st.calls.push(seen.clone());
                    st.answers.get(&(node, service)).cloned()
                };
                let out = match answer.map(|a| a(&seen)) {
                    Some(Ok(result)) => Reply::ok(result),
                    Some(Err(error)) => Reply { ok: false, error: Some(error), ..Reply::default() },
                    None => Reply::refused(404, "no stub serves this"),
                };
                let _ = write_line(&mut w, &reply(out)).await;
            }
            Op::Emit => {
                let topic = serde_json::from_str::<EmitBody>(&body).unwrap_or_default().topic;
                let (tx, mut rx) = mpsc::unbounded_channel();
                self.lock().subscribers.entry((service, topic)).or_default().push(tx);
                if write_line(&mut w, &reply(Reply::ok(Value::Null))).await.is_err() {
                    return;
                }
                while let Some(line) = rx.recv().await {
                    if write_line(&mut w, &line).await.is_err() {
                        return;
                    }
                }
            }
            Op::Session => {
                let _ = write_line(&mut w, &reply(Reply::refused(404, "the stub mesh serves no sessions"))).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn stubs_answer_on_this_node_and_across_an_edge() {
        let dir = tempfile::tempdir().unwrap();
        let mesh = StubMesh::new(dir.path(), "here");
        mesh.tool("journal", "here", &["post"], |s| Ok(json!({"got": s.args["text"]})));
        mesh.tool("reflection", "far", &["message"], |_| Err("gone".into()));
        let hub = mesh.hub("routine");
        assert_eq!(hub.call("journal", "post", json!({"text": "hi"}), None).await.unwrap(), json!({"got": "hi"}));
        assert!(hub.call("reflection", "message", json!({}), Some("far")).await.is_err());
        let calls = mesh.calls();
        assert_eq!((calls[1].node.as_str(), calls[1].plugin.as_str()), ("far", "routine"));
        let mut sub = hub.subscribe("journal", "posts", None).await.unwrap();
        assert_eq!(mesh.emit("journal", "posts", &json!({"n": 1})), 1);
        assert_eq!(sub.next().await, Some(json!({"n": 1})));
    }
}
