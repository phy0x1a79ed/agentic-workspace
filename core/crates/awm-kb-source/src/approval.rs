//! Tony's approval for one session to search private journals.
//!
//! The session's own node files the request on his board and waits ([`Desk`]). The signed grant
//! then travels with each private search, and the node that holds the copies checks it itself
//! ([`Checker`]), so no caller is believed on its word.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use awm_trust::grant::{load_public_key, verify_grant, Expect};
use awm_trust::requests::{file_request, Request};
use awm_trust::session_grant::Approver;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{Mutex, OnceCell};
use tokio::time::Instant;

pub const GATE: &str = "private_journals";
/// How long one approval lasts.
pub const MINUTES: u32 = 8 * 60;
/// How long one call waits for Tony.
pub const WAIT: Duration = Duration::from_secs(600);
/// One poll of the approver, inside the hub's 30 s limit on a call.
const STEP: Duration = Duration::from_secs(25);

/// A session, with the grant Tony signed for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub session: String,
    pub grant: Value,
}

/// How a request ended, or where it stands.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    Open(Approval),
    /// The status the approver closed it with.
    Closed(String),
    /// The request that still waits for Tony.
    Waiting(String),
}

fn payload(node: &str, session: &str) -> Value {
    json!({"gate": GATE, "node": node, "session_id": session})
}

/// Checks a grant against the approver's public key.
pub struct Checker {
    approver: Arc<dyn Approver>,
    key: OnceCell<String>,
}

impl Checker {
    pub fn new(approver: Arc<dyn Approver>) -> Checker {
        Checker { approver, key: OnceCell::new() }
    }

    /// Whether `approval` is Tony's, is live, and is for this session of `node`.
    pub async fn holds(&self, node: &str, approval: &Approval) -> anyhow::Result<bool> {
        let key = self.key.get_or_try_init(|| async {
            let keys = self.approver.call("keys", json!({})).await?;
            keys["grant_pub"].as_str().map(str::to_string).ok_or_else(|| anyhow::anyhow!("the approver named no grant key"))
        });
        let key = load_public_key(key.await?)?;
        let payload = payload(node, &approval.session);
        let expect = Expect { kind: Some("window"), node: Some(node), subject: None, payload: Some(&payload) };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64;
        Ok(verify_grant(&approval.grant, &key, &expect, now).is_ok())
    }
}

/// Where this node's sessions ask. It keeps each session's last request, so one approval
/// serves the session until it ends.
pub struct Desk {
    node: String,
    checker: Checker,
    store: PathBuf,
    requests: Mutex<HashMap<String, String>>,
    /// [`WAIT`], unless a test shortens it.
    pub wait: Duration,
}

impl Desk {
    pub fn open(node: &str, approver: Arc<dyn Approver>, store: PathBuf) -> Desk {
        let requests = std::fs::read(&store).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Desk { node: awm_plugin_sdk::config::label(node), checker: Checker::new(approver), store, requests: Mutex::new(requests), wait: WAIT }
    }

    async fn call(&self, verb: &str, args: Value) -> anyhow::Result<Value> {
        self.checker.approver.call(verb, args).await
    }

    /// The session's live approval. With none, put one request on Tony's board and wait for him.
    pub async fn ask(&self, session: &str) -> anyhow::Result<Asked> {
        let approved = |rec: &Value| Approval { session: session.into(), grant: rec["grant"].clone() };
        let rid = {
            let mut requests = self.requests.lock().await;
            let mut waiting = None;
            if let Some(rid) = requests.get(session) {
                let rec = self.call("approval_get", json!({"request_id": rid})).await?;
                match rec["status"].as_str() {
                    Some("pending") => waiting = Some(rid.clone()),
                    Some("approved") if self.checker.holds(&self.node, &approved(&rec)).await? => return Ok(Asked::Open(approved(&rec))),
                    _ => {}
                }
            }
            match waiting {
                Some(rid) => rid,
                None => {
                    let rid = self.file(session).await?;
                    requests.insert(session.into(), rid.clone());
                    if let Err(e) = std::fs::write(&self.store, serde_json::to_vec(&*requests)?) {
                        tracing::warn!("could not record the private search requests: {e}");
                    }
                    rid
                }
            }
        };
        let deadline = Instant::now() + self.wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let rec = self.call("approval_wait", json!({"request_id": rid, "wait_s": left.min(STEP).as_secs_f64()})).await?;
            anyhow::ensure!(rec.get("alcor_down_since").is_none_or(Value::is_null), "the node that keeps Tony's board is off");
            match rec["status"].as_str() {
                Some("approved") if self.checker.holds(&self.node, &approved(&rec)).await? => return Ok(Asked::Open(approved(&rec))),
                Some("pending") if left.is_zero() => return Ok(Asked::Waiting(rid)),
                Some("pending") => {}
                status => return Ok(Asked::Closed(status.unwrap_or("unknown").into())),
            }
        }
    }

    async fn file(&self, session: &str) -> anyhow::Result<String> {
        let reason = format!("{session} on {} asks to search your private journals, for {} h", self.node, MINUTES / 60);
        let req = Request { ty: "window", node: &self.node, reason: &reason, minutes: MINUTES, payload: payload(&self.node, session) };
        Ok(file_request(&req, |verb, mut args| async move {
            args["session_id"] = json!(session);
            self.call(verb, args).await.map_err(|e| e.to_string())
        })
        .await?)
    }
}
