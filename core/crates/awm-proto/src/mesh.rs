//! The plugin mesh's wire and files (`docs/mcp-curation/mesh-wire.md`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::Level;

pub const MESH_VERSION: u32 = 1;
/// The longest line either side of a socket sends: a call that carries a full 24 MiB file.
pub const MAX_LINE: usize = crate::wire::CONTROL_WS_BYTES;
/// How far a hello's `ts` may stray from the callee's clock, and how long its nonce is kept.
pub const HELLO_WINDOW_S: i64 = 120;
/// The plugin name the gateway signs as.
pub const GATEWAY_PLUGIN: &str = "gateway";
/// The largest file a call carries inline.
pub const MAX_FILE_BYTES: usize = 24 << 20;
/// Every mesh socket's mode: its owner, and the group of the directory it lives in.
pub const SOCKET_MODE: u32 = 0o660;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Build {
    #[default]
    Stable,
    Experimental,
}

impl Build {
    pub fn as_str(self) -> &'static str {
        match self {
            Build::Stable => "stable",
            Build::Experimental => "experimental",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "stable" => Some(Build::Stable),
            "experimental" => Some(Build::Experimental),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Call,
    Emit,
    Session,
}

impl Op {
    pub fn as_str(self) -> &'static str {
        match self {
            Op::Call => "call",
            Op::Emit => "emit",
            Op::Session => "session",
        }
    }
}

/// Which interface a call names. A user verb goes through its manifest derivation first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Face {
    #[default]
    Service,
    User,
}

/// The first line of every connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub mesh: u32,
    pub node: String,
    pub plugin: String,
    pub to: String,
    pub op: Op,
    pub ts: i64,
    pub nonce: String,
    pub sig: String,
}

impl Hello {
    /// The string the caller signs: the hello's fields and the body line's hash.
    pub fn signed_text(node: &str, plugin: &str, to: &str, op: Op, ts: i64, nonce: &str, body_sha256_hex: &str) -> String {
        format!("awm-mesh/1\n{node}\n{plugin}\n{to}\n{}\n{ts}\n{nonce}\n{body_sha256_hex}", op.as_str())
    }
}

/// One link of a token's chain (`identity.md` § Resolution on the inbound connection).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub token: String,
    /// The hash of the link before, hex, or None on the first link.
    #[serde(default)]
    pub prev: Option<String>,
    pub signer: String,
    /// `<node>/<plugin>` of the plugin the link vouches for.
    pub holder: String,
    pub audience: String,
    pub audience_node: String,
    /// The resolved identity, as `Identity`.
    pub identity: Value,
    pub iat: i64,
    pub exp: i64,
    #[serde(default)]
    pub sig: String,
}

impl Link {
    /// The text a link's signer signs: every field but `sig`, in a fixed order.
    pub fn signed_text(&self) -> String {
        format!(
            "awm-link/1\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.token,
            self.prev.as_deref().unwrap_or(""),
            self.signer,
            self.holder,
            self.audience,
            self.audience_node,
            serde_json::to_string(&self.identity).unwrap_or_default(),
            self.iat,
            self.exp
        )
    }
}

/// What a token resolves to (`identity.md` § What a token resolves to).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub node: String,
    pub session: Option<String>,
    pub name: Option<String>,
    pub kind: Option<String>,
    pub scope: Option<String>,
    pub trust: Option<String>,
    pub mode: Option<String>,
    pub surface: Option<String>,
    pub holder: String,
    pub via: Vec<String>,
    pub expires: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallBody {
    pub tool: String,
    pub verb: String,
    pub args: Value,
    #[serde(skip_serializing_if = "is_service")]
    pub face: Face,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<Link>,
    /// The agent behind a call the gateway admits. A callee reads it only from the gateway.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caller: Option<crate::wire::Caller>,
    /// The node a call relayed by a plugin started from, when it is not the sender's. A plugin's
    /// SDK sends it while serving a call from another node. It only ever marks a call as remote.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// A published function by its own name, in place of `tool` and `verb`: the config contract's
    /// `config_get` and `config_set`. Only the gateway sends it.
    #[serde(rename = "fn", skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
}

fn is_service(f: &Face) -> bool {
    *f == Face::Service
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmitBody {
    pub topic: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionBody {
    pub kind: String,
    pub init: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<Link>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caller: Option<crate::wire::Caller>,
    /// The node a call relayed by a plugin started from, when it is not the sender's. A plugin's
    /// SDK sends it while serving a call from another node. It only ever marks a call as remote.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// The callee's answer line.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub result: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub experimental: bool,
}

impl Reply {
    pub fn ok(result: Value) -> Self {
        Self { ok: true, result, ..Self::default() }
    }

    pub fn refused(status: u16, error: impl Into<String>) -> Self {
        Self { ok: false, error: Some(error.into()), status: Some(status), ..Self::default() }
    }
}

/// The first line a client sends into `<run>/edge/<node>.sock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tunnel {
    pub tunnel: String,
    /// The edge may wake a sleeping node to carry it: an interactive call's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wake: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerbEntry {
    pub name: String,
    pub level: Level,
    /// An agent may call it: a user verb, listed by its own name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub user: bool,
    /// A user verb renamed from a service verb: that service verb. Absent on a service verb.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    /// The arguments the verb marks as files, which the caller's SDK uploads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// An agent call to it carries the caller's identity token (identity.md).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub identity: bool,
    /// A user verb's schema as an agent sees it: `{description, params}`, for a peer's face.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub spec: Value,
}

impl VerbEntry {
    pub fn is_service(&self) -> bool {
        self.of.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contract: Option<String>,
    pub verbs: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub emits: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<String>,
    /// The caller works without the callee.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub soft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildState {
    pub build: Build,
    pub version: String,
    pub up: bool,
    /// The socket path, in the local node's entries only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<String>,
}

/// One tool on one node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub tool: String,
    #[serde(default = "one")]
    pub major: u32,
    pub plugin: String,
    pub service: String,
    #[serde(default)]
    pub sdk: String,
    #[serde(default)]
    pub manifest_hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub implements: Vec<String>,
    /// The plugin's public key.
    #[serde(default)]
    pub key: String,
    pub verbs: Vec<VerbEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<CallEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emits: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<String>,
    /// Its verbs take a `node` argument.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub node_arg: bool,
    pub builds: Vec<BuildState>,
}

fn one() -> u32 {
    1
}

impl Entry {
    pub fn verb(&self, name: &str) -> Option<&VerbEntry> {
        self.verbs.iter().find(|v| v.name == name)
    }

    /// The build a call dials: experimental when it is up and the call does not ask for stable.
    pub fn dial_build(&self, stable: bool) -> Option<&BuildState> {
        let up = |b: Build| self.builds.iter().find(|s| s.build == b && s.up);
        if stable {
            return up(Build::Stable);
        }
        up(Build::Experimental).or_else(|| up(Build::Stable))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeCatalogue {
    pub node: String,
    pub connected: bool,
    /// The node's public key.
    pub key: String,
    pub entries: Vec<Entry>,
}

impl NodeCatalogue {
    pub fn entry(&self, tool: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.tool == tool)
    }
}

/// `<run>/catalogue.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Catalogue {
    pub node: String,
    pub nodes: BTreeMap<String, NodeCatalogue>,
}

impl Catalogue {
    pub fn local(&self) -> Option<&NodeCatalogue> {
        self.nodes.get(&self.node)
    }

    /// The nodes whose catalogue holds `tool`, this node first.
    pub fn nodes_with(&self, tool: &str) -> Vec<String> {
        let mut out: Vec<String> = self.nodes.values().filter(|n| n.entry(tool).is_some()).map(|n| n.node.clone()).collect();
        out.sort_by_key(|n| (*n != self.node, n.clone()));
        out
    }
}

/// What a caller's hello asks the callee for, as a caller list names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked<'a> {
    Verb(&'a str),
    UserVerb(&'a str),
    Topic(&'a str),
    Session(&'a str),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallerEntry {
    pub node: String,
    pub plugin: String,
    pub key: String,
    pub verbs: Vec<String>,
    pub user: Vec<String>,
    pub emits: Vec<String>,
    pub sessions: Vec<String>,
}

impl CallerEntry {
    pub fn admits(&self, asked: Asked) -> bool {
        let named = |list: &[String], name: &str| list.iter().any(|v| v == "*" || v == name);
        match asked {
            Asked::Verb(v) => named(&self.verbs, v),
            Asked::UserVerb(v) => named(&self.user, v),
            Asked::Topic(t) => named(&self.emits, t),
            Asked::Session(k) => named(&self.sessions, k),
        }
    }
}

/// `<run>/callers/<service>.json`. `relayed` lists what a call a node tool relays may reach,
/// by the node it started at: `*` for any node.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallerList {
    pub service: String,
    pub callers: Vec<CallerEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub relayed: Vec<Reach>,
}

/// The verbs a call that started at `node` may reach through a relay.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reach {
    pub node: String,
    pub verbs: Vec<String>,
    pub user: Vec<String>,
}

impl CallerList {
    /// The entry for `node`/`plugin` with this key, when it admits what is asked.
    pub fn admits(&self, node: &str, plugin: &str, key: &str, asked: Asked) -> bool {
        self.callers.iter().any(|c| c.node == node && c.plugin == plugin && c.key == key && c.admits(asked))
    }

    /// Whether a relayed call that started at `origin` may reach what is asked.
    pub fn admits_relayed(&self, origin: &str, asked: Asked) -> bool {
        let named = |list: &[String], name: &str| list.iter().any(|v| v == name);
        self.relayed.iter().filter(|r| r.node == "*" || r.node == origin).any(|r| match asked {
            Asked::Verb(v) => named(&r.verbs, v),
            Asked::UserVerb(v) => named(&r.user, v),
            Asked::Topic(_) | Asked::Session(_) => false,
        })
    }
}

/// `<run>/nodes.json`: each node's public key.
pub type NodeKeys = BTreeMap<String, String>;

/// The mesh's files under one `AWM_DIR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub awm_dir: PathBuf,
}

impl Paths {
    pub fn new(awm_dir: impl Into<PathBuf>) -> Self {
        Self { awm_dir: awm_dir.into() }
    }

    pub fn run(&self) -> PathBuf {
        self.awm_dir.join("run")
    }

    pub fn socket(&self, service: &str, build: Build) -> PathBuf {
        self.run().join("sock").join(socket_name(service, build))
    }

    pub fn edge(&self, node: &str) -> PathBuf {
        self.run().join("edge").join(format!("{node}.sock"))
    }

    pub fn gateway(&self) -> PathBuf {
        self.run().join("gateway.sock")
    }

    pub fn catalogue(&self) -> PathBuf {
        self.run().join("catalogue.json")
    }

    pub fn callers(&self, service: &str) -> PathBuf {
        self.run().join("callers").join(format!("{service}.json"))
    }

    pub fn nodes(&self) -> PathBuf {
        self.run().join("nodes.json")
    }

    pub fn node_key(&self) -> PathBuf {
        self.awm_dir.join("keys").join("node.key")
    }

    pub fn plugin_key(&self, plugin: &str) -> PathBuf {
        self.awm_dir.join("keys").join("plugins").join(format!("{plugin}.key"))
    }

    pub fn policy(&self) -> PathBuf {
        self.awm_dir.join("policy.toml")
    }

    pub fn builds(&self) -> PathBuf {
        self.awm_dir.join("builds.json")
    }

    pub fn faces(&self) -> PathBuf {
        self.awm_dir.join("faces")
    }
}

/// `<service>.<build>.sock`, the name a tunnel asks for.
/// The key a gateway keeps one running build of a service under: the service's own name for
/// its stable build, as before builds existed, and `<service>.experimental` for the other.
pub fn instance(service: &str, build: Build) -> String {
    match build {
        Build::Stable => service.to_string(),
        Build::Experimental => format!("{service}.experimental"),
    }
}

/// The service and build an [`instance`] key names.
pub fn instance_parts(instance: &str) -> (&str, Build) {
    match instance.strip_suffix(".experimental") {
        Some(service) => (service, Build::Experimental),
        None => (instance, Build::Stable),
    }
}

pub fn socket_name(service: &str, build: Build) -> String {
    format!("{service}.{}.sock", build.as_str())
}

/// Split a tunnel's socket name back into its service and build.
pub fn parse_socket_name(name: &str) -> Option<(&str, Build)> {
    let stem = name.strip_suffix(".sock")?;
    let (service, build) = stem.rsplit_once('.')?;
    Some((service, Build::parse(build)?))
}

/// Read a JSON file the gateway writes, or the default when it is missing or unreadable.
pub fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Write a JSON file atomically: a temporary sibling, then a rename.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_names_round_trip() {
        for b in [Build::Stable, Build::Experimental] {
            let n = socket_name("telemetry-node", b);
            assert_eq!(parse_socket_name(&n), Some(("telemetry-node", b)));
        }
        assert_eq!(parse_socket_name("x.sock"), None);
        assert_eq!(parse_socket_name("x.beta.sock"), None);
    }

    #[test]
    fn a_call_dials_experimental_unless_stable() {
        let e = Entry {
            tool: "t".into(),
            major: 1,
            plugin: "t".into(),
            service: "t".into(),
            sdk: String::new(),
            manifest_hash: String::new(),
            implements: vec![],
            key: String::new(),
            verbs: vec![],
            calls: vec![],
            emits: vec![],
            sessions: vec![],
            node_arg: false,
            builds: vec![
                BuildState { build: Build::Stable, version: "1".into(), up: true, socket: None },
                BuildState { build: Build::Experimental, version: "2".into(), up: true, socket: None },
            ],
        };
        assert_eq!(e.dial_build(false).unwrap().version, "2");
        assert_eq!(e.dial_build(true).unwrap().version, "1");
        let mut down = e.clone();
        down.builds[1].up = false;
        assert_eq!(down.dial_build(false).unwrap().version, "1");
    }

    #[test]
    fn a_caller_entry_admits_what_it_names() {
        let c = CallerEntry { verbs: vec!["get".into()], user: vec!["*".into()], emits: vec!["news".into()], ..Default::default() };
        assert!(c.admits(Asked::Verb("get")) && !c.admits(Asked::Verb("put")));
        assert!(c.admits(Asked::UserVerb("anything")));
        assert!(c.admits(Asked::Topic("news")) && !c.admits(Asked::Session("x")));
    }
}
