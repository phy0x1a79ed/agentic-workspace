//! The user surface and generated faces (mesh-wire § Faces and the node argument).
//!
//! An agent sees a tool's user verbs, each derived from a service verb by the manifest: a new
//! name, and fixed, hidden or context arguments gone from its schema. A tool another node
//! serves and no local plugin does becomes a face: a local plugin with no process, whose verbs
//! the gateway dials on the host.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use awm_proto::manifest::{Level, ToolDecl, UserVerb};
use awm_proto::mesh::NodeCatalogue;
use serde_json::{json, Value};

use crate::hub::Verb;
use crate::loader::{LoadResult, Plugin, RemoteTool, ToolSpec};

/// The `@<node>` service a face's verbs carry in a tool listing.
pub const FACE_PREFIX: char = '@';

/// A user verb's schema: its service verb's, renamed, without the arguments the manifest fixes,
/// hides or fills from the caller.
pub fn user_spec(decl: &ToolDecl, user: &UserVerb, spec: &Value) -> Value {
    let mut spec = spec.clone();
    let Some(d) = decl.verb.get(user.of) else { return spec };
    let gone = |name: &str| d.hide.iter().any(|h| h == name) || d.fix.contains_key(name) || d.context.contains_key(name);
    if let Some(params) = spec.get_mut("params").and_then(Value::as_array_mut) {
        params.retain(|p| p.get("name").and_then(Value::as_str).is_none_or(|n| !gone(n)));
    }
    if let Some(schema) = spec.get_mut("input_schema").and_then(|s| s.get_mut("properties")).and_then(Value::as_object_mut) {
        schema.retain(|k, _| !gone(k));
    }
    spec
}

/// A tool's verbs as an agent sees them: each user verb under its own name. A tool whose
/// manifest lists no verbs keeps every verb its services publish.
pub fn user_verbs(decl: Option<&ToolDecl>, verbs: &[(String, Verb)]) -> Vec<(String, Verb)> {
    let Some(decl) = decl.filter(|d| !d.verbs.is_empty()) else { return verbs.to_vec() };
    decl.user_verbs()
        .filter_map(|u| {
            let (service, v) = verbs.iter().find(|(_, v)| v.verb == u.of)?;
            Some((service.clone(), Verb { tool: v.tool.clone(), verb: u.name.to_string(), function: v.function.clone(), spec: user_spec(decl, &u, &v.spec) }))
        })
        .collect()
}

/// Every tool each peer's catalogue holds, for the loader's call check.
pub fn peer_tools(peers: &BTreeMap<String, NodeCatalogue>) -> BTreeMap<String, Vec<RemoteTool>> {
    peers
        .iter()
        .map(|(node, cat)| {
            let tools = cat
                .entries
                .iter()
                .map(|e| RemoteTool { name: e.tool.clone(), major: e.major, plugin: e.plugin.clone(), implements: e.implements.clone() })
                .collect();
            (node.clone(), tools)
        })
        .collect()
}

/// The nodes that serve `tool` user verbs, each node's catalogue holding it once.
pub fn hosts<'a>(peers: &'a BTreeMap<String, NodeCatalogue>, tool: &str) -> Vec<&'a str> {
    peers.iter().filter(|(_, c)| c.entry(tool).is_some_and(|e| e.verbs.iter().any(|v| v.user))).map(|(n, _)| n.as_str()).collect()
}

/// Add a face for each tool that peers serve user verbs of and no local plugin serves.
pub fn add(load: &mut LoadResult, peers: &BTreeMap<String, NodeCatalogue>, faces_dir: &Path) {
    let local: BTreeSet<String> =
        load.plugins.iter().flat_map(|p| p.tools.iter().map(|t| t.name.clone()).chain([p.name.clone()])).collect();
    let mut tools: BTreeSet<&str> = BTreeSet::new();
    for cat in peers.values() {
        tools.extend(cat.entries.iter().map(|e| e.tool.as_str()));
    }
    for tool in tools {
        if local.contains(tool) {
            continue;
        }
        let hosts = hosts(peers, tool);
        let Some(entry) = hosts.first().and_then(|h| peers[*h].entry(tool)) else { continue };
        let verbs: Vec<String> = entry.verbs.iter().filter(|v| v.user).map(|v| v.name.clone()).collect();
        let decl = ToolDecl {
            name: tool.to_string(),
            major: entry.major,
            service: None,
            services: vec![],
            implements: vec![],
            level: Level::Local,
            verbs: verbs.clone(),
            user: true,
            verb: BTreeMap::new(),
            node: hosts.len() > 1,
            tier: None,
        };
        load.plugins.push(Plugin {
            name: tool.to_string(),
            version: entry.manifest_hash.clone(),
            dir: faces_dir.join(tool),
            core: false,
            refresh: None,
            services: vec![],
            tools: vec![ToolSpec {
                name: tool.to_string(),
                major: entry.major,
                services: vec![],
                implements: vec![],
                plugin: tool.to_string(),
                verbs,
                decl,
            }],
            pages: vec![],
            needs: Default::default(),
            calls: vec![],
            exclusive: false,
            face: Some(hosts.join(",")),
            install: vec![],
        });
    }
}

/// A face's verbs for the tool listing, with their schemas, each carried by `@<host>`.
pub fn face_verbs(peers: &BTreeMap<String, NodeCatalogue>, tool: &str) -> Vec<(String, Verb)> {
    let hosts = hosts(peers, tool);
    let Some(host) = hosts.first() else { return vec![] };
    let Some(entry) = peers[*host].entry(tool) else { return vec![] };
    entry
        .verbs
        .iter()
        .filter(|v| v.user)
        .map(|v| {
            let mut spec = if v.spec.is_null() { json!({"name": v.name}) } else { v.spec.clone() };
            if hosts.len() > 1 {
                if let Some(params) = spec.get_mut("params").and_then(Value::as_array_mut) {
                    params.push(json!({"name": "node", "type": "string", "required": true, "enum": hosts,
                                       "description": format!("The node to run on: {}.", hosts.join(", "))}));
                }
            }
            (format!("{FACE_PREFIX}{host}"), Verb { tool: tool.into(), verb: v.name.clone(), function: v.name.clone(), spec })
        })
        .collect()
}
