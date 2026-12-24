//! The vault's desk for agents (secretary plan, T8). [`vault`] reads the two shared places of the
//! vault through Bitwarden's client. [`desk`] decides who may use an item and when Tony's
//! passkey is due. [`door`] hands a secret to the browser plugin's system account and nobody else.

pub mod desk;
pub mod door;
pub mod vault;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use awm_plugin_sdk::hub::{CallOpts, Hub};
use awm_plugin_sdk::{Call, Level as Trust, Service, VerbError};
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{json, Value};

use desk::{Desk, Outside};

/// `<AWM_DIR>/secrets.json`, as alcor's cloud role writes it.
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub server: String,
    pub bw: PathBuf,
    pub door: PathBuf,
    /// The system account that may collect a secret: the browser plugin's.
    pub browser_uid: u32,
    /// The seat whose session uses everyday logins with no tap, and the node that keeps it.
    pub seat: String,
    pub seat_node: String,
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Config> {
        let text = std::fs::read(path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        Ok(serde_json::from_slice(&text)?)
    }
}

/// The rest of awm, over the mesh.
pub struct Mesh {
    pub hub: Hub,
    pub seat_node: String,
}

impl Outside for Mesh {
    fn call<'a>(&'a self, tool: &'a str, verb: &'a str, args: Value) -> BoxFuture<'a, Result<Value, String>> {
        let node = (tool == "channel").then(|| self.seat_node.clone());
        Box::pin(async move { self.hub.call_with(tool, verb, args, &CallOpts { node, timeout: Duration::from_secs(30) }).await.map_err(|e| e.to_string()) })
    }
}

pub fn service(svc: Service, desk: Arc<Desk>) -> Service {
    svc.verb(
        "secrets",
        "list",
        "The logins and cards you may use: each one's name, kind, sites and level, never its secret. To use a login, open its site in alcor's browser and call channel post kind=browser action=login item=<name>. An `everyday` login needs Tony's passkey unless you are his secretary. An `ask` login and every card always need it.",
        json!([{"name": "site", "type": "string", "required": false, "description": "Only items for this site, such as github.com."}]),
        move |call: Call| {
            let desk = desk.clone();
            async move {
                if call.level() != Trust::Trusted {
                    return Err(VerbError::permission("only a trusted session sees the vault's list"));
                }
                desk.list(call.str_arg("site")).await.map_err(VerbError::runtime)
            }
        },
    )
    .timeout(Duration::from_secs(120))
}

#[cfg(test)]
mod tests;
