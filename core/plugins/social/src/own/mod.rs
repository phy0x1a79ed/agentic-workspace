//! Tony's own mail, chats and drives, read, drafted and staged, never sent (DECISIONS §
//! tool-review/channels: social absorbs productivity).
//!
//! channel's `inbox` and `drive` kinds are the only callers, and each call carries the calling
//! session's token. [`admit`] gates every verb on that session's trust: untrusted is refused,
//! trusted (a trusted seat included) is served, and a cooperative session may read and add to
//! the lab drives (`cooperative = true`) as it is, and reach the rest once Tony approves a grant
//! for it, with [`NOTICE`] on each reply. No verb sends: Gmail takes a draft and a chat site
//! takes staged files, which Tony sends himself.

pub mod buckets;
pub mod chat;
pub mod config;
pub mod gmail;
pub mod slack;
pub mod tab;
pub mod verbs;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use awm_chat::{permission, unsupported, Channel, Downloaded, Identity, Inbound, Result};
use awm_plugin_sdk::{Call, VerbError};
use awm_trust::session_grant::{self, Approval, Approver, SessionGrants};
use awm_trust::Level;
use serde_json::{json, Value};

pub use verbs::Own;

/// The verbs this module serves, as social's manifest names them.
pub const VERBS: [&str; 19] = [
    "tony_accounts", "tony_channels", "tony_fetch", "tony_search", "tony_download", "tony_draft",
    "tony_chat_read", "tony_chat_download", "tony_chat_stage", "buckets", "bucket_ls", "bucket_stat",
    "bucket_mkdir", "bucket_get", "bucket_put", "bucket_rm", "bucket_mv", "bucket_cp", "bucket_search",
];

/// One of Tony's accounts, read on demand. No account has a send.
#[async_trait]
pub trait Account: Send + Sync {
    fn platform(&self) -> &str;
    /// One cheap authenticated round trip, for `tony_accounts`.
    async fn probe(&self) -> Result<()>;
    /// Existing messages, oldest first. `before` pages backwards.
    async fn fetch(&self, channel: &str, limit: usize, before: Option<&str>) -> Result<Vec<Inbound>>;
    async fn search(&self, query: &str, limit: usize, channel: Option<&str>) -> Result<Vec<Inbound>>;
    /// Re-fetch one message and return its attachments' bytes, or only attachment `idx`.
    async fn download_attachments(&self, channel: &str, message_id: &str, idx: Option<i64>) -> Result<Vec<Downloaded>>;
    async fn list_channels(&self, include_dms: bool) -> Result<Vec<Channel>>;
    async fn identity(&self) -> Result<Identity>;
    fn as_gmail(&self) -> Option<&gmail::GmailConnector> {
        None
    }
}

pub use awm_plugin_sdk::privacy::CONFIDENTIAL as NOTICE;

/// The grant a cooperative session needs, one session at a time.
pub const GATE: &str = "tony_accounts";

/// Tony's mail, chats and drives for one cooperative session, for 24 hours.
pub fn session_grants(approver: Arc<dyn Approver>, store: Option<PathBuf>) -> SessionGrants {
    SessionGrants::load(session_grant::Gate { gate: GATE, minutes: 24 * 60, what: "your mail, chats and drives, confidential to that session" }, approver, store)
}

/// The verbs a cooperative session holds on a lab drive with no grant: read and add, never
/// remove, move or overwrite.
pub const LAB_VERBS: [&str; 8] = ["buckets", "bucket_ls", "bucket_stat", "bucket_search", "bucket_get", "bucket_put", "bucket_mkdir", "bucket_cp"];

pub enum Gate {
    Served,
    Granted,
    /// A cooperative session on the lab drives alone, held to [`Own::lab_refusal`].
    Lab,
    Pending(Value),
}

/// Admit the session behind `call` to verb `name` by its token's trust. A call with no session
/// behind it is refused, so a plugin's own call never reads as Tony.
pub async fn admit(own: &Own, grants: &SessionGrants, name: &str, call: &Call) -> std::result::Result<Gate, VerbError> {
    let who = call.identity.as_ref().and_then(|id| Some((id, id.session.as_deref().filter(|s| !s.is_empty())?)));
    let Some((id, session)) = who else {
        return Err(permission("Tony's own accounts serve a session's call through `channel`; this call carries no session"));
    };
    match id.trust.as_deref().and_then(|t| t.parse::<Level>().ok()).unwrap_or(Level::Untrusted) {
        Level::Untrusted => Err(permission("an untrusted session cannot reach Tony's own accounts")),
        Level::Trusted => Ok(Gate::Served),
        Level::Cooperative if name == "buckets" => {
            let granted = matches!(grants.check(&id.node, session, false).await, Ok(Approval::Live));
            Ok(if granted { Gate::Granted } else { Gate::Lab })
        }
        Level::Cooperative if name.starts_with("bucket_") && own.is_lab(call.str_arg("bucket").unwrap_or_default()) => {
            if !LAB_VERBS.contains(&name) {
                return Err(permission(format!("a cooperative session reads and adds to a lab drive, and may not call {name}")));
            }
            own.lab_refusal(name, &call.args).await?;
            Ok(Gate::Lab)
        }
        Level::Cooperative => match grants.check(&id.node, session, true).await.map_err(|e| VerbError::runtime(format!("could not ask the approver: {e:#}")))? {
            Approval::Live => Ok(Gate::Granted),
            Approval::Pending(rid) => Ok(Gate::Pending(json!({"pending": true, "request_id": rid, "confidential": NOTICE,
                "why": format!("a cooperative session reaches Tony's accounts once he approves it. Request {rid} waits for him, and a line arrives in this session when he decides.")}))),
            Approval::None => Err(permission("Tony declined this session's use of his accounts")),
        },
    }
}

/// A granted reply carries [`NOTICE`]. A reply that is no object is wrapped as `result`.
fn confidential(out: Value) -> Value {
    let mut out = if out.is_object() { out } else { json!({"result": out}) };
    out["confidential"] = json!(NOTICE);
    out
}

/// Run one of [`VERBS`] for an admitted caller.
pub async fn dispatch(own: Arc<Own>, grants: Arc<SessionGrants>, name: &str, call: Call) -> std::result::Result<Value, VerbError> {
    let (granted, lab) = match admit(&own, &grants, name, &call).await? {
        Gate::Served => (false, false),
        Gate::Granted => (true, false),
        Gate::Lab => (false, true),
        Gate::Pending(v) => return Ok(v),
    };
    let out = route(&own, name, call, lab).await?;
    Ok(if granted { confidential(out) } else { out })
}

/// `probe`, true unless the call says false.
fn probe(call: &Call) -> bool {
    !matches!(call.args.get("probe"), Some(Value::Bool(false)))
}

async fn route(own: &Own, name: &str, call: Call, lab: bool) -> std::result::Result<Value, VerbError> {
    match name {
        "tony_accounts" => own.accounts(probe(&call)).await,
        "tony_channels" => own.channels(call).await,
        "tony_fetch" => own.fetch(call).await,
        "tony_search" => own.search(call).await,
        "tony_download" => own.download_attachments(call).await,
        "tony_draft" => own.draft(call).await,
        "tony_chat_read" => own.chat_read(call).await,
        "tony_chat_download" => own.chat_download(call).await,
        "tony_chat_stage" => own.chat_stage(call).await,
        "buckets" => own.buckets_verb(probe(&call), lab).await,
        "bucket_ls" => own.bucket_ls(call).await,
        "bucket_stat" => own.bucket_stat(call).await,
        "bucket_mkdir" => own.bucket_mkdir(call).await,
        "bucket_get" => own.bucket_get(call).await,
        "bucket_put" => own.bucket_put(call).await,
        "bucket_rm" => own.bucket_rm(call).await,
        "bucket_mv" => own.bucket_mv(call).await,
        "bucket_cp" => own.bucket_cp(call).await,
        "bucket_search" => own.bucket_search(call).await,
        other => Err(unsupported(format!("no handler for {other}"))),
    }
}

/// Publish [`VERBS`] from social's manifest on `svc`, each gated by [`admit`].
pub fn register(mut svc: awm_plugin_sdk::Service, own: Arc<Own>, grants: Arc<SessionGrants>) -> awm_plugin_sdk::Service {
    let manifest: Value = serde_json::from_str(crate::MANIFEST).expect("manifest.json parses");
    for f in manifest["functions"].as_array().unwrap().iter().filter(|f| f["name"].as_str().is_some_and(|n| VERBS.contains(&n))) {
        let name = f["name"].as_str().unwrap().to_string();
        let (o, g, n) = (own.clone(), grants.clone(), name.clone());
        svc = svc.verb("social", &name, f["description"].as_str().unwrap(), f.get("params").cloned().unwrap_or(Value::Null), move |call| {
            let (o, g, n) = (o.clone(), g.clone(), n.clone());
            async move { dispatch(o, g, &n, call).await }
        });
        if let Some(t) = f.get("timeout").and_then(Value::as_f64) {
            svc = svc.timeout(std::time::Duration::from_secs_f64(t));
        }
    }
    svc
}

fn arg(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

/// `social gdrive-auth --client-id <id> (--client-secret <s> | --client-secret-file <path>) [--port N] [--no-browser]`
pub async fn gdrive_auth(args: &[String]) -> anyhow::Result<()> {
    let id = arg(args, "--client-id").ok_or_else(|| anyhow::anyhow!("--client-id is required"))?;
    let secret = match (arg(args, "--client-secret"), arg(args, "--client-secret-file")) {
        (Some(s), _) => s,
        (None, Some(f)) => std::fs::read_to_string(f)?.split_whitespace().collect(),
        _ => anyhow::bail!("--client-secret or --client-secret-file is required"),
    };
    let port = arg(args, "--port").map(|p| p.parse()).transpose()?.unwrap_or(0);
    let token = buckets::gdrive::gdrive_auth(&id, &secret, port, !args.iter().any(|a| a == "--no-browser")).await?;
    println!("{token}");
    Ok(())
}

#[cfg(test)]
mod tests;
