//! `awm-plugin.toml`, the manifest at the top of a plugin folder.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const MANIFEST_FILE: &str = "awm-plugin.toml";
pub const DEFAULT_RUN: &str = "run.sh";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub plugin: PluginMeta,
    /// Retired by fleet.md R140: the install config places plugins. Read only to warn.
    #[serde(default, skip_serializing)]
    pub placement: Option<toml::Value>,
    #[serde(default)]
    pub service: Vec<ServiceDecl>,
    #[serde(default)]
    pub tool: Vec<ToolDecl>,
    #[serde(default)]
    pub page: Vec<PageDecl>,
    #[serde(default)]
    pub needs: Needs,
    /// The verbs of other plugins this plugin calls: its edges in the call graph.
    #[serde(default)]
    pub calls: Vec<CallDecl>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginMeta {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub refresh: Option<String>,
    /// Holds state or a single resource, so only one build of it runs at a time (sdk-cutover).
    #[serde(default)]
    pub exclusive: bool,
    /// A generated face: the node that hosts the tool it calls (mesh-wire § Faces).
    #[serde(default)]
    pub face: Option<String>,
}

fn default_version() -> String {
    "0.0.0".into()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceDecl {
    pub name: String,
    #[serde(default = "dot")]
    pub path: String,
    #[serde(default = "default_run")]
    pub run: String,
    /// The hook that builds the plugin's runtime, relative to `path` (plugin-contract § Runtime).
    /// None: the plugin needs no install step.
    #[serde(default)]
    pub install: Option<String>,
    #[serde(default)]
    pub profiles: Option<Vec<String>>,
    #[serde(default)]
    pub front: Vec<FrontDecl>,
}


/// One `[[service.front]]` table: a TLS listener that auth opens for this service, with the
/// node's edge leaf and the edge session gate in front of a loopback upstream (ports/auth.md C2).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FrontDecl {
    #[serde(default = "default_front_name")]
    pub name: String,
    pub port: u16,
    pub upstream: String,
    /// Rewrite the browser's `Origin` to the upstream's, for an upstream that checks it.
    #[serde(default)]
    pub rewrite_origin: bool,
    /// Path prefixes this front sends to another loopback upstream instead.
    #[serde(default)]
    pub paths: std::collections::BTreeMap<String, String>,
    /// A loopback http URL auth sends a GET to as `x-awm-as`, at most once a minute, when an
    /// authenticated request passes, and at once when the upstream refuses the connection. For a
    /// service that starts on demand and stops when idle.
    #[serde(default)]
    pub wake: Option<String>,
}

fn default_front_name() -> String {
    "gui".into()
}

/// `url` when it is plain http to a loopback address, else why not.
pub fn loopback_upstream(url: &str) -> Result<(), String> {
    let rest = url.strip_prefix("http://").ok_or_else(|| format!("{url:?} is not an http:// URL"))?;
    let authority = rest.split('/').next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.rsplit_once(':').map_or(authority, |(h, _)| h),
    };
    match host {
        "127.0.0.1" | "::1" | "localhost" => Ok(()),
        _ => Err(format!("{url:?} is not a loopback upstream")),
    }
}

impl FrontDecl {
    /// Every rule a front table must meet, as one refusal.
    pub fn check(&self) -> Result<(), String> {
        if self.name.is_empty() || !self.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!("front name {:?} must be letters, digits and hyphens", self.name));
        }
        if self.port == 0 {
            return Err(format!("front {:?}: port 0", self.name));
        }
        loopback_upstream(&self.upstream).map_err(|e| format!("front {:?}: {e}", self.name))?;
        for (prefix, up) in &self.paths {
            if !prefix.starts_with('/') || prefix.starts_with("//") {
                return Err(format!("front {:?}: path {prefix:?} must start with one /", self.name));
            }
            loopback_upstream(up).map_err(|e| format!("front {:?}: path {prefix:?}: {e}", self.name))?;
        }
        if let Some(wake) = &self.wake {
            loopback_upstream(wake).map_err(|e| format!("front {:?}: wake: {e}", self.name))?;
        }
        Ok(())
    }
}
fn dot() -> String {
    ".".into()
}
fn default_run() -> String {
    DEFAULT_RUN.into()
}

/// Who may call a service verb (mesh/visibility). The host may override it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Only plugins on this node.
    #[default]
    Local,
    /// Plugins on any node with an edge here.
    Public,
    /// Only the keys the host granted.
    Private,
}

/// A caller fact the gateway fills into a user verb's argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ContextArg {
    Session,
    Scope,
    Node,
    Trust,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDecl {
    /// Unique across the fleet and the tool's permanent id (R117 item 2).
    pub name: String,
    #[serde(default = "one")]
    pub major: u32,
    #[serde(default)]
    pub service: Option<String>,
    /// Several services of the plugin that publish verbs under this one tool.
    #[serde(default)]
    pub services: Vec<String>,
    /// Contracts this tool serves, as `"<contract>@<major>"`, such as `"harness@1"` (R117 item 4).
    #[serde(default)]
    pub implements: Vec<String>,
    /// The default level of the tool's service verbs.
    #[serde(default)]
    pub level: Level,
    /// The service interface: every verb the tool's services publish.
    #[serde(default)]
    pub verbs: Vec<String>,
    /// Whether each service verb is also a user verb by default. False: a backend.
    #[serde(default = "yes")]
    pub user: bool,
    /// Per-verb exceptions, by service verb name.
    #[serde(default)]
    pub verb: BTreeMap<String, VerbDecl>,
    /// Its verbs take a `node` argument, and the SDK relays a call that names another node.
    #[serde(default)]
    pub node: bool,
    /// Retired: the threshold picks which tools load (surface-model/threshold). Read only to warn.
    #[serde(default, skip_serializing)]
    pub tier: Option<toml::Value>,
}

/// One service verb's exceptions to its tool's defaults, and how its user verb derives from it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VerbDecl {
    #[serde(default)]
    pub level: Option<Level>,
    /// Whether the verb is a user verb, overriding the tool's `user`.
    #[serde(default)]
    pub user: Option<bool>,
    /// Arguments that name a file on the caller's node, whose bytes the caller sends.
    #[serde(default)]
    pub files: Vec<String>,
    /// The user verb's name, when it differs from the service verb's.
    #[serde(default)]
    pub rename: Option<String>,
    /// Arguments the user verb does not offer.
    #[serde(default)]
    pub hide: Vec<String>,
    /// Arguments the user verb sets to a fixed value.
    #[serde(default)]
    pub fix: BTreeMap<String, toml::Value>,
    /// Arguments the user verb fills from the caller.
    #[serde(default)]
    pub context: BTreeMap<String, ContextArg>,
    /// The trust levels that may call the user verb. Empty: any the tool admits.
    #[serde(default)]
    pub callers: Vec<String>,
    /// The verb needs the caller's identity, so the gateway mints a token for each agent call.
    #[serde(default)]
    pub identity: bool,
}

impl VerbDecl {
    fn derives(&self) -> bool {
        self.rename.is_some() || !self.hide.is_empty() || !self.fix.is_empty() || !self.context.is_empty() || !self.callers.is_empty()
    }
}

/// One user verb of a tool, derived from the service verb `of`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserVerb<'a> {
    pub name: &'a str,
    pub of: &'a str,
}

impl ToolDecl {
    /// Each service verb with its level, the verb's own or the tool's.
    pub fn levels(&self) -> impl Iterator<Item = (&str, Level)> {
        self.verbs.iter().map(|v| (v.as_str(), self.verb.get(v).and_then(|d| d.level).unwrap_or(self.level)))
    }

    /// The user interface: each service verb that is also a user verb, under its user name.
    pub fn user_verbs(&self) -> impl Iterator<Item = UserVerb<'_>> {
        self.verbs.iter().filter_map(|v| {
            let d = self.verb.get(v);
            d.and_then(|d| d.user).unwrap_or(self.user).then(|| UserVerb { name: d.and_then(|d| d.rename.as_deref()).unwrap_or(v), of: v })
        })
    }

    /// Every rule the tool's verb declarations must meet, as one refusal.
    pub fn check_verbs(&self) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for v in &self.verbs {
            if !crate::valid_verb_name(v) {
                return Err(format!("verb {v:?} must be letters, digits and underscores"));
            }
            if !seen.insert(v.as_str()) {
                return Err(format!("verb {v:?} is listed twice"));
            }
        }
        for (v, d) in &self.verb {
            if !seen.contains(v.as_str()) {
                return Err(format!("[tool.verb.{v}] names a verb that `verbs` does not list"));
            }
            if d.derives() && !d.user.unwrap_or(self.user) {
                return Err(format!("verb {v:?} derives a user verb but is not one"));
            }
        }
        let mut names = std::collections::BTreeSet::new();
        for u in self.user_verbs() {
            if !crate::valid_verb_name(u.name) {
                return Err(format!("verb {:?}: rename {:?} must be letters, digits and underscores", u.of, u.name));
            }
            if u.name != u.of && seen.contains(u.name) {
                return Err(format!("verb {:?}: rename {:?} is another service verb's name", u.of, u.name));
            }
            if !names.insert(u.name) {
                return Err(format!("user verb {:?} is declared twice", u.name));
            }
        }
        Ok(())
    }
}

fn one() -> u32 {
    1
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PageDecl {
    pub name: String,
    /// The built bundle, relative to the plugin folder. Default `pages/<name>/dist`.
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default = "default_entry")]
    pub entry: String,
}

fn default_entry() -> String {
    "index.html".into()
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    #[serde(default)]
    pub secrets: Vec<String>,
    #[serde(default)]
    pub network: Vec<String>,
    /// Operating systems the plugin runs on, as Rust names them (`linux`, `windows`, `macos`).
    /// Empty means any.
    #[serde(default)]
    pub platform: Vec<String>,
    /// Whether the plugin needs a GPU. Recorded, not enforced yet.
    #[serde(default)]
    pub gpu: Option<bool>,
    /// Retired: `[[calls]]` replaces needed tools and contracts. Read only to warn.
    #[serde(default, skip_serializing)]
    pub tool: Option<toml::Value>,
    #[serde(default, skip_serializing)]
    pub contract: Option<toml::Value>,
}

/// One callee of a plugin: a tool, or every provider of a contract, and the verbs called on it.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CallDecl {
    #[serde(default)]
    pub tool: Option<String>,
    /// `"<contract>@<major>"`, such as `"harness@1"`.
    #[serde(default)]
    pub contract: Option<String>,
    /// The tool's major. A contract carries its own.
    #[serde(default)]
    pub major: Option<u32>,
    #[serde(default)]
    pub verbs: Vec<String>,
    /// The emit topics it subscribes to.
    #[serde(default)]
    pub emits: Vec<String>,
    /// The direct-session kinds it opens.
    #[serde(default)]
    pub sessions: Vec<String>,
    /// The plugin works without the callee, so the call never refuses the plugin's install.
    #[serde(default)]
    pub soft: bool,
}

/// The callee of a [`CallDecl`], parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Callee {
    Tool { name: String, major: u32 },
    Contract { name: String, major: u32 },
}

impl CallDecl {
    pub fn callee(&self) -> Result<Callee, String> {
        let callee = match (&self.tool, &self.contract, self.major) {
            (Some(t), None, major) if crate::valid_tool_name(t) => Callee::Tool { name: t.clone(), major: major.unwrap_or(1) },
            (Some(t), None, _) => return Err(format!("calls tool {t:?}, which is not a valid tool name")),
            (None, Some(c), None) => {
                let (name, major) = parse_implements(c).ok_or_else(|| format!("calls contract {c:?}, which is not <contract>@<major>"))?;
                Callee::Contract { name, major }
            }
            (None, Some(c), Some(_)) => return Err(format!("calls contract {c:?} with a major: the contract names its own")),
            _ => return Err("a [[calls]] table names exactly one of tool and contract".into()),
        };
        if self.verbs.is_empty() && self.emits.is_empty() && self.sessions.is_empty() {
            return Err(format!("calls {callee} with no verbs, emits or sessions"));
        }
        if let Some(v) = self.verbs.iter().find(|v| !crate::valid_verb_name(v)) {
            return Err(format!("calls {callee} verb {v:?}, which is not a valid verb name"));
        }
        Ok(callee)
    }
}

impl std::fmt::Display for Callee {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Callee::Tool { name, .. } => write!(f, "tool {name:?}"),
            Callee::Contract { name, major } => write!(f, "contract \"{name}@{major}\""),
        }
    }
}

impl Manifest {
    /// The retired keys the manifest still carries, which the loader ignores with a warning,
    /// so a plugin that predates the per-verb schema still loads.
    pub fn retired_keys(&self) -> Vec<&'static str> {
        let mut keys = Vec::new();
        if self.tool.iter().any(|t| t.tier.is_some()) {
            keys.push("tool.tier");
        }
        if self.needs.tool.is_some() {
            keys.push("needs.tool");
        }
        if self.needs.contract.is_some() {
            keys.push("needs.contract");
        }
        keys
    }

    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }
}

/// Parse `"<contract>@<major>"`.
pub fn parse_implements(raw: &str) -> Option<(String, u32)> {
    let (name, m) = raw.split_once('@')?;
    let name = name.trim();
    crate::valid_tool_name(name).then(|| Some((name.to_string(), m.trim().parse().ok()?)))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_per_verb_schema() {
        let m = Manifest::parse(
            r#"
[plugin]
name = "mic"
version = "0.1.0"
exclusive = true

[[service]]
name = "mic"

[[tool]]
name = "mic"
level = "public"
verbs = ["status", "ensure_sink", "send", "probe"]

[tool.verb.ensure_sink]
level = "local"
user = false

[tool.verb.send]
files = ["file"]
rename = "post"
hide = ["raw"]
fix = { quiet = true }
context = { session_id = "session" }
callers = ["trusted"]

[[page]]
name = "mic"

[needs]
secrets = []
network = []

[[calls]]
tool = "journal"
verbs = ["post"]

[[calls]]
contract = "harness@1"
verbs = ["start"]
soft = true
"#,
        )
        .unwrap();
        assert!(m.plugin.exclusive);
        assert_eq!(m.service[0].run, "run.sh");
        assert!(m.service[0].install.is_none(), "no install key, no install step");
        let t = &m.tool[0];
        t.check_verbs().unwrap();
        assert_eq!(t.levels().collect::<Vec<_>>(), [("status", Level::Public), ("ensure_sink", Level::Local), ("send", Level::Public), ("probe", Level::Public)]);
        let user: Vec<_> = t.user_verbs().map(|u| (u.name, u.of)).collect();
        assert_eq!(user, [("status", "status"), ("post", "send"), ("probe", "probe")]);
        assert_eq!(t.verb["send"].context["session_id"], ContextArg::Session);
        assert!(m.page[0].dir.is_none());
        assert_eq!(m.calls[0].callee().unwrap(), Callee::Tool { name: "journal".into(), major: 1 });
        assert_eq!(m.calls[1].callee().unwrap(), Callee::Contract { name: "harness".into(), major: 1 });
        assert!(m.calls[1].soft && !m.calls[0].soft);
        assert!(m.retired_keys().is_empty());
    }

    #[test]
    fn a_backend_has_no_user_verbs() {
        let m = Manifest::parse("[plugin]\nname='x'\n[[tool]]\nname='x'\nuser=false\nverbs=['a','b']\n[tool.verb.b]\nuser=true\n").unwrap();
        assert_eq!(m.tool[0].user_verbs().map(|u| u.name).collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn verb_declarations_that_break_a_rule_are_refused() {
        let check = |tool: &str| Manifest::parse(&format!("[plugin]\nname='x'\n[[tool]]\nname='x'\n{tool}")).unwrap().tool[0].check_verbs();
        assert!(check("verbs=['a']\n").is_ok());
        for (tool, why) in [
            ("verbs=['a','a']\n", "twice"),
            ("verbs=['a-b']\n", "underscores"),
            ("verbs=['a']\n[tool.verb.b]\nlevel='public'\n", "does not list"),
            ("verbs=['a']\n[tool.verb.a]\nuser=false\nhide=['x']\n", "not one"),
            ("verbs=['a','b']\n[tool.verb.a]\nrename='b'\n", "another service verb"),
        ] {
            assert!(check(tool).unwrap_err().contains(why), "{tool}");
        }
    }

    #[test]
    fn a_call_names_one_callee_and_its_verbs() {
        let call = |body: &str| Manifest::parse(&format!("[plugin]\nname='x'\n[[calls]]\n{body}")).map(|m| m.calls[0].callee());
        assert_eq!(call("tool='j'\nmajor=2\nverbs=['p']\n").unwrap().unwrap(), Callee::Tool { name: "j".into(), major: 2 });
        for (body, why) in [
            ("tool='j'\ncontract='h@1'\nverbs=['p']\n", "exactly one"),
            ("verbs=['p']\n", "exactly one"),
            ("contract='h'\nverbs=['p']\n", "<contract>@<major>"),
            ("contract='h@1'\nmajor=1\nverbs=['p']\n", "names its own"),
            ("tool='j'\nverbs=[]\n", "no verbs"),
            ("tool='j.k'\nverbs=['p']\n", "not a valid tool name"),
        ] {
            assert!(call(body).unwrap().unwrap_err().contains(why), "{body}");
        }
        assert!(call("tool='j'\n").unwrap().unwrap_err().contains("no verbs, emits or sessions"));
        assert!(call("tool='j'\nemits=['news']\n").unwrap().is_ok(), "a subscription alone is a call");
    }

    /// A manifest written before the per-verb schema still parses, so an external plugin not yet
    /// converted loads, and names what it carries for the warning.
    #[test]
    fn an_old_manifest_parses_with_its_retired_keys() {
        let m = Manifest::parse(
            "[plugin]\nname='x'\n[placement]\nnodes=['*']\n[[tool]]\nname='x'\ntier='off'\n[[needs.tool]]\nname='y'\nverbs=['get']\n[[needs.contract]]\nname='z'\noptional=true\n",
        )
        .unwrap();
        assert_eq!(m.retired_keys(), ["tool.tier", "needs.tool", "needs.contract"]);
        assert!(m.placement.is_some());
    }

    #[test]
    fn a_front_wake_is_a_loopback_url() {
        let front = |wake: &str| format!("[plugin]\nname='x'\n[[service]]\nname='x'\n[[service.front]]\nport=1\nupstream='http://127.0.0.1:2'\n{wake}");
        let parsed = Manifest::parse(&front("wake='http://127.0.0.1:3/_wake'")).unwrap();
        let decl = &parsed.service[0].front[0];
        assert_eq!(decl.wake.as_deref(), Some("http://127.0.0.1:3/_wake"));
        assert!(decl.check().is_ok());
        assert!(Manifest::parse(&front("")).unwrap().service[0].front[0].wake.is_none());
        let remote = Manifest::parse(&front("wake='http://example.com/_wake'")).unwrap();
        assert!(remote.service[0].front[0].check().unwrap_err().contains("wake"));
    }

    #[test]
    fn unknown_and_retired_keys_are_errors() {
        for text in [
            "[plugin]\nname='x'\nbogus=1\n",
            "[plugin]\nname='x'\n[[tool]]\nname='x'\nuuid='6f1c2c1e-0d4b-4f3e-9a51-3b8f2d7a9c10'\n",
            "[plugin]\nname='x'\ntrust='own'\n",
            "[plugin]\nname='x'\n[[tool]]\nname='x'\nverbs=['a']\n[tool.verb.a]\nbogus=1\n",
            "[plugin]\nname='x'\n[[tool]]\nname='x'\nlevel='everyone'\n",
            "[plugin]\nname='x'\n[[tool]]\nname='x'\nverbs=['a']\n[tool.verb.a]\ncontext={s='pid'}\n",
            "[plugin]\nname='x'\n[[calls]]\ntool='y'\nverbs=['a']\noptional=true\n",
        ] {
            assert!(Manifest::parse(text).is_err(), "{text}");
        }
    }
}
