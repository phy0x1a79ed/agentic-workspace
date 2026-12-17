//! Asking another node's search for the sources named on it, each answer apart.
//!
//! A station runs no search and is never asked, nor is a node with no edge from this one, nor
//! one that an open tag clash stands between. A node that fails or refuses
//! shows as an error on its sources and never fails the search.
//!
//! The journals of a node that is off come from the copy the cache node keeps, marked `cached`
//! with the time the owner last confirmed it.

use crate::hits;
use crate::request::{label, Kinds};
use crate::{BoxFut, CallError};
use awm_kb_source::approval::Approval;
use awm_plugin_sdk::config::EdgeList;
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::time::Duration;

/// Budget for one peer, connect to reply.
pub const PEER_TIMEOUT: Duration = Duration::from_secs(10);
/// A reply larger than this is discarded unread.
pub const MAX_REPLY_BYTES: usize = 2 * 1024 * 1024;
pub const CLASH_REFUSAL: &str = "an open tag clash stands between this node and it; searches wait until an agent renames the tag";

/// The nodes this node holds an edge to, and the call to one. Tests stand in for both.
pub trait Peers: Send + Sync {
    fn edges(&self) -> EdgeList;
    /// Whether `node` can be called: this one, or one whose link is up.
    fn linked(&self, node: &str) -> bool;
    /// `tool`'s `verb` on `peer`, through this node's gateway.
    fn invoke<'a>(&'a self, peer: &'a str, tool: &'a str, verb: &'a str, args: Value, timeout: Duration) -> BoxFut<'a, Result<Value, CallError>>;
}

/// The edge list on disk and the gateway's peer calls.
pub struct HubPeers(pub awm_plugin_sdk::Hub);

impl Peers for HubPeers {
    fn edges(&self) -> EdgeList {
        awm_plugin_sdk::config::edges().unwrap_or_else(|e| {
            tracing::warn!("search: edge list unreadable: {e:#}");
            EdgeList::default()
        })
    }

    fn linked(&self, node: &str) -> bool {
        label(node) == label(&awm_plugin_sdk::config::node_name()) || self.0.catalogue().nodes.get(node).is_some_and(|n| n.connected)
    }

    fn invoke<'a>(&'a self, peer: &'a str, tool: &'a str, verb: &'a str, args: Value, timeout: Duration) -> BoxFut<'a, Result<Value, CallError>> {
        Box::pin(async move {
            let opts = awm_plugin_sdk::CallOpts { node: Some(peer.to_string()), timeout };
            self.0.call_with(tool, verb, args, &opts).await.map_err(CallError::from)
        })
    }
}

/// A node's answer: `found` maps each source asked, by its bare kind, to its part.
#[derive(Debug, Clone)]
pub struct PeerResult {
    pub name: String,
    /// `ok`, `error`, `refused`, `station`, or `off` when the node could not be reached.
    pub status: String,
    pub error: Option<String>,
    pub found: Map<String, Value>,
}

impl PeerResult {
    pub(crate) fn failed(name: &str, status: &str, error: String) -> Self {
        PeerResult { name: name.into(), status: status.into(), error: Some(error), found: Map::new() }
    }
}

/// The node in `edges` that `name` labels, among those `here` holds an edge to.
fn record(edges: &EdgeList, here: &str, name: &str) -> Option<String> {
    let here = label(here);
    edges.reachable_from(&here).into_iter().find(|r| label(r) == label(name))
}

/// `tool`'s `verb` on `node`: the reply taken out of the gateway's `result` when `has` does not
/// find the verb's own keys, refused over [`MAX_REPLY_BYTES`], and decoded from a JSON string.
async fn call(peers: &dyn Peers, node: &str, tool: &str, verb: &str, args: Value, has: impl Fn(&Map<String, Value>) -> bool) -> Result<Value, CallError> {
    if !peers.linked(node) {
        return Err(CallError::unreachable(format!("the link to {node} is down")));
    }
    let call = peers.invoke(node, tool, verb, args, PEER_TIMEOUT);
    let mut raw = match tokio::time::timeout(PEER_TIMEOUT + Duration::from_secs(1), call).await {
        Err(_) => return Err(CallError::unreachable(format!("timeout after {}s", PEER_TIMEOUT.as_secs()))),
        Ok(r) => r?,
    };
    if let Value::Object(m) = &raw {
        if !has(m) && m.contains_key("result") {
            raw = m["result"].clone();
        }
    }
    let size = match &raw {
        Value::String(s) => s.chars().count(),
        other => awm_pycompat::json::dumps(other).chars().count(),
    };
    if size > MAX_REPLY_BYTES {
        return Err(CallError::new("ValueError", format!("reply of {size} bytes exceeds the {MAX_REPLY_BYTES} byte cap")));
    }
    match raw {
        Value::String(s) => serde_json::from_str(&s).map_err(|e| CallError::new("JSONDecodeError", e.to_string())),
        other => Ok(other),
    }
}

/// A reply without what was asked: the error it carries, or `missing`.
fn refusal(raw: &Value, missing: &str) -> CallError {
    let detail = raw.get("error").filter(|e| hits::truthy(e)).map(hits::py_str);
    CallError::new("RuntimeError", detail.unwrap_or_else(|| missing.into()))
}

/// One source's part of a peer's answer, cleaned to the kind's hit fields.
fn answer(raw: Option<&Value>, limit: usize, fields: &[String]) -> Value {
    let Some(Value::Object(m)) = raw else {
        return json!({"exact": [], "error": "the node did not answer for this source"});
    };
    let mut out = Map::new();
    out.insert("exact".into(), Value::Array(hits::section(m.get("exact"), limit, fields)));
    if m.contains_key("related") {
        out.insert("related".into(), Value::Array(hits::section(m.get("related"), limit, fields)));
    }
    if let Some(e) = m.get("error").filter(|e| hits::truthy(e)) {
        out.insert("error".into(), json!(hits::py_str(e).chars().take(300).collect::<String>()));
    }
    Value::Object(out)
}

/// The answers for the sources `args` names, asked of the node that holds them.
pub async fn ask_home(peers: &dyn Peers, here: &str, home: &str, args: Value, limit: usize, kinds: &Kinds, clashed: bool) -> PeerResult {
    let edges = peers.edges();
    let Some(name) = record(&edges, here, home) else {
        return PeerResult::failed(home, "error", format!("no edge from {} to {home}", label(here)));
    };
    if clashed {
        return PeerResult::failed(home, "refused", CLASH_REFUSAL.into());
    }
    if edges.nodes.get(&name).is_some_and(|n| n.role == "station") {
        return PeerResult::failed(&name, "station", "a station runs no search".into());
    }
    let names: Vec<String> = args["query"].as_object().map(|q| q.keys().filter(|k| *k != "text").cloned().collect()).unwrap_or_default();
    let reply = match call(peers, &name, "search", "query", args, |m| names.iter().any(|n| m.contains_key(n))).await {
        Ok(Value::Object(m)) if names.iter().any(|n| m.get(n).is_some_and(Value::is_object)) => m,
        Ok(other) => return PeerResult::failed(&name, "error", refusal(&other, "reply names none of the sources asked").describe()),
        Err(e) => return PeerResult::failed(&name, if e.unreached() { "off" } else { "error" }, e.describe()),
    };
    let found = names.iter().map(|n| (n.clone(), answer(reply.get(n), limit, &kinds.hit_fields(n)))).collect();
    PeerResult { name, status: "ok".into(), error: None, found }
}

/// `journal <verb>` on the node that keeps the copies of other nodes' journals.
async fn copy_call(peers: &dyn Peers, verb: &str, args: Value) -> Result<Value, CallError> {
    let cache = awm_kb_source::cache_node(&peers.edges()).ok_or_else(|| CallError::new("ValueError", "no node keeps copies of journals"))?;
    call(peers, &cache, "journal", verb, args, |_| false).await
}

/// One copy's answer, trimmed to what a hit shows, with when its owner last confirmed it.
fn copied(raw: &Value, limit: usize, fields: &[String]) -> Value {
    let mut out = answer(Some(raw), limit, fields);
    for k in ["cached", "partial"] {
        if let Some(v) = raw.get(k) {
            out[k] = v.clone();
        }
    }
    out
}

/// One section of `owner`'s journals from its copy.
pub async fn ask_copy(peers: &dyn Peers, owner: &str, mut args: Value, limit: usize, fields: &[String]) -> Result<Value, CallError> {
    args["owner"] = json!(label(owner));
    Ok(copied(&copy_call(peers, "cache_query", args).await?, limit, fields))
}

/// The private posts of every copy this node may read, as `{journals@<owner>: section}`.
pub async fn ask_private(peers: &dyn Peers, approval: &Approval, mut args: Value, limit: usize, fields: &[String]) -> Result<Value, CallError> {
    args["approval"] = json!(approval);
    let raw = copy_call(peers, "cache_private", args).await?;
    let sections = raw.as_object().ok_or_else(|| refusal(&raw, "reply has no sections"))?;
    Ok(Value::Object(sections.iter().map(|(owner, s)| (format!("journals@{owner}"), copied(s, limit, fields))).collect()))
}

/// One of `owner`'s posts from its copy, shaped as [`fetch`] gives it. A private post needs the
/// approval.
pub async fn fetch_copy(peers: &dyn Peers, owner: &str, id: &str, approval: Option<&Approval>) -> Result<Value, CallError> {
    let raw = copy_call(peers, "cache_get", json!({"owner": label(owner), "id": id, "approval": approval})).await?;
    let mut out = raw.as_object().cloned().ok_or_else(|| refusal(&raw, "reply has no document"))?;
    out.insert("source".into(), json!("journals"));
    out.insert("origin".into(), json!({"node": label(owner)}));
    Ok(json!({"document": out}))
}

/// The kinds each peer serves, or why it did not say, in edge-list order.
pub type Served = IndexMap<String, Result<Vec<String>, String>>;

/// The kinds one peer's `search sources` lists as its own.
async fn kinds_of(peers: &dyn Peers, name: &str) -> Result<Vec<String>, String> {
    let raw = call(peers, name, "search", "sources", json!({}), |m| m.contains_key("sources")).await.map_err(|e| e.describe())?;
    let rows = raw.get("sources").and_then(Value::as_array).ok_or("reply lists no sources")?;
    Ok(rows.iter().filter(|r| r.get("mode").and_then(Value::as_str) != Some("peer")).filter_map(|r| r.get("kind").and_then(Value::as_str)).map(String::from).collect())
}

/// What every node this one may dial serves, asked in parallel. Stations and nodes behind an
/// open tag clash are not asked.
pub async fn served(peers: &dyn Peers, here: &str, clashed: &HashSet<String>) -> Served {
    let edges = peers.edges();
    let here = label(here);
    let names: Vec<String> = edges
        .dialable_from(&here)
        .into_iter()
        .filter(|n| {
            !clashed.contains(&label(n)) && edges.nodes.get(n).is_none_or(|r| r.role != "station")
        })
        .collect();
    let asked = futures_util::future::join_all(names.iter().map(|n| kinds_of(peers, n))).await;
    names.into_iter().zip(asked).collect()
}

/// One document from a peer's search, stamped with the peer as its origin.
pub async fn fetch(peers: &dyn Peers, here: &str, name: &str, source: &str, id: &str) -> Result<Value, CallError> {
    let edges = peers.edges();
    let Some(node) = record(&edges, here, name) else {
        return Err(CallError::new("ValueError", format!("no edge from {} to {name}", label(here))));
    };
    let raw = call(peers, &node, "search", "get", json!({"source": source, "id": id}), |m| m.contains_key("document")).await?;
    let Some(Value::Object(doc)) = raw.get("document") else {
        return Err(refusal(&raw, "reply has no document"));
    };
    let mut out = doc.clone();
    out.insert("source".into(), json!(source));
    out.insert("id".into(), json!(id));
    out.insert("origin".into(), json!({"node": node}));
    Ok(json!({"document": out}))
}
