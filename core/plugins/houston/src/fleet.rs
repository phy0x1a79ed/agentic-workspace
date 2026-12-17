//! What Houston asks of the mesh, behind a trait so the router and the loops run without a gateway.

use std::time::Duration;

use async_trait::async_trait;
use awm_plugin_sdk::{CallOpts, Hub, HubError};
use serde_json::Value;

/// Why a call did not return a result.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// No plugin on that node serves the tool or the verb.
    #[error("not supported there")]
    Unsupported,
    #[error("{0}")]
    Failed(String),
}

#[async_trait]
pub trait Fleet: Send + Sync + 'static {
    /// Each node whose catalogue holds `tool`, and whether a call can reach it now.
    fn nodes_with(&self, tool: &str) -> Vec<(String, bool)>;

    /// Run `tool`'s `verb` on `node`. The verb's own `{ok: false}` answer is a result, not an error.
    async fn call(&self, tool: &str, verb: &str, args: Value, node: &str, timeout: Duration) -> Result<Value, CallError>;
}

/// The real mesh, through this plugin's [`Hub`].
pub struct Mesh(pub Hub);

#[async_trait]
impl Fleet for Mesh {
    fn nodes_with(&self, tool: &str) -> Vec<(String, bool)> {
        let catalogue = self.0.catalogue();
        let reachable = |node: &str| node == catalogue.node || catalogue.nodes.get(node).is_some_and(|n| n.connected);
        catalogue.nodes_with(tool).into_iter().map(|n| (n.clone(), reachable(&n))).collect()
    }

    async fn call(&self, tool: &str, verb: &str, args: Value, node: &str, timeout: Duration) -> Result<Value, CallError> {
        let opts = CallOpts { node: Some(node.into()), timeout };
        self.0.call_with(tool, verb, args, &opts).await.map_err(|e| match e {
            HubError::NotInstalled { .. } => CallError::Unsupported,
            other => CallError::Failed(other.to_string()),
        })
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
        /// Every call made: node, tool, verb, args.
        pub calls: Mutex<Vec<(String, String, String, Value)>>,
    }

    impl Fake {
        pub fn new(nodes: &[(&str, bool)]) -> Arc<Fake> {
            let nodes = nodes.iter().map(|(n, up)| (n.to_string(), *up)).collect();
            Arc::new(Fake { nodes, scripts: Mutex::default(), stalls: Mutex::default(), calls: Mutex::default() })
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
        fn nodes_with(&self, _tool: &str) -> Vec<(String, bool)> {
            self.nodes.clone()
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
    }
}
