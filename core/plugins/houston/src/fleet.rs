//! What Houston asks of the mesh, behind a trait so the router and the loops run without a gateway.

use std::time::Duration;

use async_trait::async_trait;
use awm_plugin_sdk::{CallOpts, Hub, HubError, WsMsg};
use serde_json::{json, Value};
use tokio::sync::mpsc;

/// Why a call did not return a result.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// No plugin on that node serves the tool or the verb.
    #[error("not supported there")]
    Unsupported,
    #[error("{0}")]
    Failed(String),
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
        self.0.call_with(tool, verb, args, &opts).await.map_err(|e| match e {
            HubError::NotInstalled { .. } => CallError::Unsupported,
            other => CallError::Failed(other.to_string()),
        })
    }

    async fn open_voice(&self) -> Result<Voice, CallError> {
        let mut bridge = self.0.open_session("stt", "listen", &json!({}), Some(STT_NODE), STT_OPEN).await.map_err(|e| match e {
            HubError::NotInstalled { .. } => CallError::Unsupported,
            other => CallError::Failed(other.to_string()),
        })?;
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

#[cfg(test)]
pub mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};

    use super::*;

    type Script = VecDeque<Result<Value, CallError>>;

    /// A mesh that answers from a script, per node and verb: each call takes the next answer, and the last one repeats.
    pub struct Fake {
        nodes: Vec<(String, bool)>,
        scripts: Mutex<HashMap<(String, String), Script>>,
        stalls: Mutex<HashMap<String, Duration>>,
        /// The dictation the next `open_voice` hands out.
        pub voice: Mutex<Option<Voice>>,
        /// Every call made: node, tool, verb, args.
        pub calls: Mutex<Vec<(String, String, String, Value)>>,
    }

    impl Fake {
        pub fn new(nodes: &[(&str, bool)]) -> Arc<Fake> {
            let nodes = nodes.iter().map(|(n, up)| (n.to_string(), *up)).collect();
            Arc::new(Fake { nodes, scripts: Mutex::default(), stalls: Mutex::default(), voice: Mutex::default(), calls: Mutex::default() })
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
            self.calls.lock().unwrap().push((node.into(), tool.into(), verb.into(), args));
            let stall = self.stalls.lock().unwrap().get(node).copied();
            if let Some(wait) = stall {
                tokio::time::sleep(wait).await;
            }
            let mut scripts = self.scripts.lock().unwrap();
            let script = scripts.get_mut(&(node.to_string(), verb.to_string())).ok_or(CallError::Unsupported)?;
            if script.len() > 1 { script.pop_front().unwrap() } else { script.front().cloned().unwrap() }
        }

        async fn open_voice(&self) -> Result<Voice, CallError> {
            self.voice.lock().unwrap().take().ok_or(CallError::Unsupported)
        }
    }
}
