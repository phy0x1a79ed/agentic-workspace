//! What Houston asks of the mesh, behind a trait so the router and the loops run without a gateway.

use std::time::Duration;

use async_trait::async_trait;
use awm_plugin_sdk::{CallOpts, Hub, HubError, WsMsg};
use awm_proto::mesh::{Build, CallBody, Op, Paths, Reply};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

use crate::util::refusal;

/// Why a call did not return a result.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// No plugin on that node serves the tool or the verb.
    #[error("not supported there")]
    Unsupported,
    #[error("{0}")]
    Failed(String),
}

impl From<HubError> for CallError {
    fn from(e: HubError) -> CallError {
        match e {
            HubError::NotInstalled { .. } => CallError::Unsupported,
            other => CallError::Failed(other.to_string()),
        }
    }
}

/// Which terminal to open: the name of its tmux session, the folder that a new one starts in, and the size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermSpec {
    pub name: String,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
}

/// A terminal on a node: what the browser types goes in, and the terminal's bytes and its end come out.
/// Either side closing ends the terminal.
pub struct TermLink {
    pub input: mpsc::Sender<WsMsg>,
    pub output: mpsc::Receiver<WsMsg>,
}

/// What the page sends into a dictation.
#[derive(Debug, PartialEq, Eq)]
pub enum ToVoice {
    Audio(Vec<u8>),
    /// `stop` or `cancel`.
    Op(&'static str),
}

/// One open `listen` session of `stt`. The answers are its JSON frames; the channel ends with the session.
pub struct Voice {
    pub to: mpsc::Sender<ToVoice>,
    pub from: mpsc::Receiver<Value>,
}

/// The node `stt` runs on.
const STT_NODE: &str = "alcor";
const STT_OPEN: Duration = Duration::from_secs(10);

#[async_trait]
pub trait Fleet: Send + Sync + 'static {
    /// Every harness plugin of the fleet.
    fn harnesses(&self) -> Vec<Harness>;

    /// Run `tool`'s `verb` on `node`. The verb's own `{ok: false}` answer is a result, not an error.
    async fn call(&self, tool: &str, verb: &str, args: Value, node: &str, timeout: Duration) -> Result<Value, CallError>;

    /// Call a function of the service behind a page of this node, which publishes no tool. A refusal is its status and why.
    async fn page(&self, service: &str, function: &str, args: Value, timeout: Duration) -> Result<Value, (u16, String)>;

    /// The nodes that serve `tool` now.
    fn serving(&self, tool: &str) -> Vec<String>;

    /// Open a terminal of `node`'s `houston-node`.
    async fn terminal(&self, node: &str, spec: &TermSpec) -> Result<TermLink, CallError>;
    /// Open a dictation: `stt`'s direct session `listen`.
    async fn open_voice(&self) -> Result<Voice, CallError>;
}

const CONTRACT: &str = "harness@1";

/// One harness plugin on one node, and whether a call can reach it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Harness {
    pub node: String,
    pub tool: String,
    pub up: bool,
}

impl Harness {
    /// `cc`, `cx` or `ds`.
    pub fn platform(&self) -> &str {
        self.tool.strip_prefix("harness-").unwrap_or(&self.tool)
    }
}

/// The real mesh, through this plugin's [`Hub`].
pub struct Mesh(pub Hub);

#[async_trait]
impl Fleet for Mesh {
    fn harnesses(&self) -> Vec<Harness> {
        let catalogue = self.0.catalogue();
        let mut found = vec![];
        for n in catalogue.nodes.values() {
            let up = n.node == catalogue.node || n.connected;
            let serving = n.entries.iter().filter(|e| e.implements.iter().any(|c| c == CONTRACT));
            found.extend(serving.map(|e| Harness { node: n.node.clone(), tool: e.tool.clone(), up }));
        }
        found
    }

    async fn call(&self, tool: &str, verb: &str, args: Value, node: &str, timeout: Duration) -> Result<Value, CallError> {
        let opts = CallOpts { node: Some(node.into()), timeout };
        Ok(self.0.call_with(tool, verb, args, &opts).await?)
    }

    /// The catalogue lists no such service, so this dials its socket itself, as the portal does. The service admits Houston
    /// for the functions that the page's manifest names.
    async fn page(&self, service: &str, function: &str, args: Value, timeout: Duration) -> Result<Value, (u16, String)> {
        let failed = |e: std::io::Error| (502, format!("{service}: {e}"));
        let body = CallBody { tool: service.into(), verb: function.into(), args, ..CallBody::default() };
        let line = serde_json::to_string(&body).map_err(|e| (500, e.to_string()))?;
        let key = self.0.key().map_err(|e| (500, e))?;
        let hello = awm_trust::mesh::hello(key, &self.0.catalogue().node, "houston", service, Op::Call, &line);
        let hello = serde_json::to_string(&hello).map_err(|e| (500, e.to_string()))?;
        let paths = Paths::new(awm_plugin_sdk::config::awm_dir());
        let mut stream = None;
        for build in [Build::Experimental, Build::Stable] {
            if stream.is_none() {
                stream = UnixStream::connect(paths.socket(service, build)).await.ok();
            }
        }
        let mut stream = BufReader::new(stream.ok_or_else(|| (503, format!("{service} is not up")))?);
        let exchange = async {
            stream.write_all(format!("{hello}\n{line}\n").as_bytes()).await?;
            let mut answer = String::new();
            stream.read_line(&mut answer).await?;
            Ok(serde_json::from_str::<Reply>(&answer)?)
        };
        let reply = tokio::time::timeout(timeout, exchange).await.map_err(|_| (504, format!("{service} did not answer in time")))?.map_err(failed)?;
        if reply.ok { Ok(reply.result) } else { Err((reply.status.unwrap_or(500), reply.error.unwrap_or_default())) }
    }

    fn serving(&self, tool: &str) -> Vec<String> {
        self.0.nodes_with(tool)
    }

    /// A terminal is two sessions, one that reads and one that writes: a session's socket cannot do both at once.
    async fn terminal(&self, node: &str, spec: &TermSpec) -> Result<TermLink, CallError> {
        let id = format!("{:032x}", rand::random::<u128>());
        let open = |half: &str| {
            let init = json!({"id": id, "half": half, "name": spec.name, "cwd": spec.cwd, "cols": spec.cols, "rows": spec.rows});
            let hub = self.0.clone();
            let node = node.to_string();
            let half = half.to_string();
            async move { hub.open_session(TERMINAL.0, TERMINAL.1, &init, Some(&node), OPEN_TIMEOUT).await.map_err(|e| CallError::Failed(format!("{half}: {e}"))) }
        };
        let output = open("out").await?;
        let input = open("in").await?;
        let ((to_node, from_page), (to_page, from_node)) = (mpsc::channel(QUEUE), mpsc::channel(QUEUE));
        read_half(output, to_page);
        write_half(input, from_page);
        Ok(TermLink { input: to_node, output: from_node })
    }

    async fn open_voice(&self) -> Result<Voice, CallError> {
        let mut bridge = self.0.open_session("stt", "listen", &json!({}), Some(STT_NODE), STT_OPEN).await?;
        let (to, mut outgoing) = mpsc::channel::<ToVoice>(64);
        let (incoming, from) = mpsc::channel(16);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    out = outgoing.recv() => {
                        let sent = match out {
                            Some(ToVoice::Audio(pcm)) => bridge.send(WsMsg::Binary(pcm)).await,
                            Some(ToVoice::Op(op)) => bridge.send_json(&json!({"op": op})).await,
                            None => break,
                        };
                        if sent.is_err() {
                            break;
                        }
                    }
                    msg = bridge.recv() => match msg {
                        Some(WsMsg::Text(t)) => {
                            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                                if incoming.send(v).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Some(WsMsg::Binary(_)) => {}
                        Some(WsMsg::Close(_)) | None => break,
                    },
                }
            }
            bridge.close().await;
        });
        Ok(Voice { to, from })
    }
}

const QUEUE: usize = 32;
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
const TERMINAL: (&str, &str) = ("houston-node", "terminal");

/// One half of a terminal: a task that only reads the session's socket, or only writes it.
fn read_half(mut bridge: awm_plugin_sdk::Bridge, to: mpsc::Sender<WsMsg>) {
    tokio::spawn(async move {
        loop {
            // A read cancelled mid-frame could lose it, so the loop gives way only to the end of the terminal.
            tokio::select! {
                msg = bridge.recv() => match msg {
                    Some(msg) => {
                        if to.send(msg).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                },
                _ = to.closed() => break,
            }
        }
        bridge.close().await;
    });
}

fn write_half(mut bridge: awm_plugin_sdk::Bridge, mut from: mpsc::Receiver<WsMsg>) {
    tokio::spawn(async move {
        while let Some(msg) = from.recv().await {
            if bridge.send(msg).await.is_err() {
                break;
            }
        }
        bridge.close().await;
    });
}

/// What `node` answers to a verb within `timeout`, or why there is no answer.
pub async fn ask(fleet: &dyn Fleet, tool: &str, verb: &str, args: Value, node: &str, timeout: Duration) -> Result<Value, String> {
    let call = fleet.call(tool, verb, args, node, timeout);
    let answer = tokio::time::timeout(timeout, call).await.map_err(|_| "no answer in time".to_string())?.map_err(|e| e.to_string())?;
    if answer.get("ok") == Some(&Value::Bool(false)) || !answer.is_object() {
        return Err(refusal(&answer, "it refused"));
    }
    Ok(answer)
}

#[cfg(test)]
pub mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};

    use super::*;

    type Script = VecDeque<Result<Value, CallError>>;
    /// A terminal's far end: where it was opened, what the browser typed, and the way to send bytes back.
    pub type FarEnd = (String, mpsc::Receiver<WsMsg>, mpsc::Sender<WsMsg>);

    /// A mesh that answers from a script, per node and verb: each call takes the next answer, and the last one repeats.
    pub struct Fake {
        nodes: Vec<(String, bool)>,
        scripts: Mutex<HashMap<(String, String), Script>>,
        stalls: Mutex<HashMap<String, Duration>>,
        /// The dictation the next `open_voice` hands out.
        pub voice: Mutex<Option<Voice>>,
        /// Every call made: node, tool, verb, args.
        pub calls: Mutex<Vec<(String, String, String, Value)>>,
        /// The far ends of the terminals opened: what the browser typed comes out of `.0`, and `.1` sends bytes back.
        pub terminals: Mutex<Vec<FarEnd>>,
        /// Answers a tool's verb before the scripts do.
        pub desk: Mutex<Option<Desk>>,
    }

    pub type Desk = Box<dyn Fn(&str, &str, &Value) -> Option<Value> + Send>;

    impl Fake {
        pub fn new(nodes: &[(&str, bool)]) -> Arc<Fake> {
            let nodes = nodes.iter().map(|(n, up)| (n.to_string(), *up)).collect();
            Arc::new(Fake { nodes, scripts: Mutex::default(), stalls: Mutex::default(), voice: Mutex::default(), calls: Mutex::default(), terminals: Mutex::default(), desk: Mutex::default() })
        }

        pub fn say(&self, node: &str, verb: &str, answer: Value) {
            self.script(node, verb, vec![Ok(answer)]);
        }

        pub fn script(&self, node: &str, verb: &str, answers: Vec<Result<Value, CallError>>) {
            self.scripts.lock().unwrap().insert((node.into(), verb.into()), answers.into());
        }

        /// Every call to `node` waits this long first.
        pub fn stall(&self, node: &str, wait: Duration) {
            self.stalls.lock().unwrap().insert(node.into(), wait);
        }
    }

    #[async_trait]
    impl Fleet for Fake {
        fn harnesses(&self) -> Vec<Harness> {
            self.nodes.iter().map(|(node, up)| Harness { node: node.clone(), tool: "harness-cc".into(), up: *up }).collect()
        }

        async fn call(&self, tool: &str, verb: &str, args: Value, node: &str, _timeout: Duration) -> Result<Value, CallError> {
            if let Some(answer) = self.desk.lock().unwrap().as_ref().and_then(|desk| desk(tool, verb, &args)) {
                return Ok(answer);
            }
            self.calls.lock().unwrap().push((node.into(), tool.into(), verb.into(), args));
            let stall = self.stalls.lock().unwrap().get(node).copied();
            if let Some(wait) = stall {
                tokio::time::sleep(wait).await;
            }
            let mut scripts = self.scripts.lock().unwrap();
            let script = scripts.get_mut(&(node.to_string(), verb.to_string())).ok_or(CallError::Unsupported)?;
            if script.len() > 1 { script.pop_front().unwrap() } else { script.front().cloned().unwrap() }
        }

        /// Answers from the script of the node `page`.
        async fn page(&self, service: &str, function: &str, args: Value, timeout: Duration) -> Result<Value, (u16, String)> {
            self.call(service, function, args, "page", timeout).await.map_err(|e| (500, e.to_string()))
        }

        fn serving(&self, _tool: &str) -> Vec<String> {
            self.nodes.iter().filter(|(_, up)| *up).map(|(n, _)| n.clone()).collect()
        }

        async fn terminal(&self, node: &str, spec: &TermSpec) -> Result<TermLink, CallError> {
            let ((to_node, from_page), (to_page, from_node)) = (mpsc::channel(8), mpsc::channel(8));
            self.terminals.lock().unwrap().push((format!("{node}:{}:{}", spec.name, spec.cwd), from_page, to_page));
            Ok(TermLink { input: to_node, output: from_node })
        }

        async fn open_voice(&self) -> Result<Voice, CallError> {
            self.voice.lock().unwrap().take().ok_or(CallError::Unsupported)
        }
    }
}
