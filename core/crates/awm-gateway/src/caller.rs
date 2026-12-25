//! Who a local call comes from: the calling session's R9 id, trust level, mode and own scope.
//!
//! A caller names a pid: `awm mcp` its session's (`X-Awm-Session-Pid`), the CLI its own
//! (`X-Awm-Caller-Pid`). The gateway walks that pid's ancestors and asks reflection
//! `session_of` for each, which asks the harness plugins (install.md R135 item 6). The first
//! session found is the caller. A harness that runs many sessions in one process owns the pid
//! but needs the session's key to name one, so a call that brings no valid key
//! (`X-Awm-Session-Key`) is untrusted. A chain no harness claims is a user's shell, which passes
//! as trusted. A lookup that fails is untrusted with mode `unknown` (fleet.md R103 item 2), and so
//! is every lookup on a node whose plugin set holds reflection but did not load it.

use std::path::Path;

use awm_projects::Projects;
use awm_proto::Caller;
use serde_json::Value;

pub const TRUST_KEY: &str = "_caller_trust";
pub const SCOPE_KEY: &str = "_caller_scope";
/// The R9 id of an isolated session, which has no pid. Only the isolated door writes it.
pub const SESSION_KEY: &str = "_caller_session_id";
/// Where `resolve_caller` records which pid of the walk the session answered for.
pub const FOUND_PID: &str = "_found_pid";
/// The `session_of` key that says a harness owns the pid, though not which session calls.
pub const OWNED: &str = "owned";
pub const FAILED_LOOKUP_TRUST: &str = "untrusted";
/// A caller that is no session: a user's shell on this node, or a plugin's service.
pub const NO_SESSION_TRUST: &str = "trusted";
pub const TRUSTED: &str = "trusted";
/// The tool and verb the gateway asks who owns a pid.
pub const LOOKUP_TOOL: &str = "reflection";
pub const LOOKUP_VERB: &str = "session_of";
/// The reflection verb a harness hook calls when its session changes under the same pid.
pub const HARNESS_EVENT: &str = "harness_event";
/// The plugin that serves `LOOKUP_TOOL`.
pub const LOOKUP_PLUGIN: &str = "reflection";
/// How many ancestors the walk asks about, as `mcp_caller.MAX_ANCESTRY_HOPS`.
pub const MAX_HOPS: usize = 8;

/// What the walk from a caller's pid found.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    /// reflection's `session_of` answer for the nearest session in the chain.
    Session(Value),
    /// reflection answered for every pid and no harness claims any: a user's shell. `mode` is
    /// what the harnesses said of the first pid.
    NoOwner { mode: Option<String> },
    /// A harness owns the pid but no valid key names the session, or reflection answered nonsense.
    Failed,
    /// reflection is not registered, or did not answer within the lookup wait.
    Unreachable,
}

/// Whether a `session_of` answer is worth keeping: it names a session with a readable mode, or
/// says a pid is nobody's. An `unknown` or missing mode may be a harness mid-restart.
pub fn is_definite(answer: &Value) -> bool {
    answer.is_object() && answer.get("mode").is_some_and(|m| m.as_str() != Some(crate::modes::UNKNOWN))
}

/// Whether the node's plugin set holds the lookup plugin: the install config names it, or the
/// loader found it in a root and refused it. Only a node without it runs no harness, so only
/// there a pid nobody serves the lookup for is a user's shell.
pub fn lookup_expected(load: &crate::loader::LoadResult, cfg: &crate::config::Config) -> bool {
    let named = cfg.wants(LOOKUP_PLUGIN) && cfg.plugins.iter().any(|p| p == LOOKUP_PLUGIN);
    named || load.refused.iter().any(|r| r.plugin == LOOKUP_PLUGIN)
}

/// Whether this node runs a plugin that hosts sessions, or should run one. A plugin the loader
/// refused counts when its manifest claims the contract, and one the config names but no root
/// holds counts always, because its sessions may still be alive.
pub fn harness_expected(load: &crate::loader::LoadResult, cfg: &crate::config::Config) -> bool {
    let claims = |dir: &std::path::Path| std::fs::read_to_string(dir.join("awm-plugin.toml")).map_or(true, |text| text.contains("\"harness@"));
    let missing = |name: &String| {
        name != "*" && cfg.wants(name) && !load.plugins.iter().any(|p| p.name == *name) && !load.refused.iter().any(|r| r.plugin == *name)
    };
    load.plugins.iter().flat_map(|p| &p.tools).any(|t| t.implements.iter().any(|(c, _)| c == "harness"))
        || load.refused.iter().any(|r| cfg.wants(&r.plugin) && claims(r.dir.as_ref()))
        || cfg.plugins.iter().any(missing)
}

/// The variable a harness plugin sets on the process that runs its sessions. Their shells and
/// tools inherit it, so a caller is a session's even while the plugin is down.
pub const HARNESS_ENV: &str = "AWM_HARNESS";

/// Whether `pid` started inside a process that runs a harness's sessions. The kernel keeps the
/// environment a process started with, so a later `unset` hides nothing.
pub fn in_harness(pid: u32) -> bool {
    let prefix = format!("{HARNESS_ENV}=");
    std::fs::read(format!("/proc/{pid}/environ"))
        .is_ok_and(|env| env.split(|b| *b == 0).any(|v| v.starts_with(prefix.as_bytes()) && v.len() > prefix.len()))
}

/// The parent of `pid`, from `/proc/<pid>/stat` field 4. The comm field may hold spaces
/// and parens, so the fields are counted from the last `)`.
pub fn ppid_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat[stat.rfind(')')? + 2..].split_whitespace().nth(1)?.parse().ok()
}

/// Fill `session`, `trust` and `scope` of a local caller from what the walk found, and
/// return the mode the session runs in, when a mode may gate it.
pub fn fill(caller: &mut Caller, lookup: &Lookup, projects: &Projects) -> Option<String> {
    let text = |a: &Value, k: &str| a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    match lookup {
        Lookup::Session(a) => {
            caller.session = text(a, "session_id");
            caller.trust = Some(text(a, "trust").unwrap_or_else(|| FAILED_LOOKUP_TRUST.to_string()));
            caller.scope = text(a, "cwd").and_then(|cwd| projects.scope_of(Path::new(&cwd))).and_then(|(p, s)| Some(format!("{p}/{}", s?)));
            caller.name = text(a, "name");
            caller.kind = text(a, "kind");
            // reflection says `null` for a session no restricted mode started, and leaves the
            // key out only when it could not tell.
            match a.get("mode") {
                None => Some(crate::modes::UNKNOWN.to_string()),
                Some(m) => m.as_str().map(str::to_string),
            }
        }
        Lookup::NoOwner { mode } => {
            caller.session = None;
            caller.name = None;
            caller.kind = None;
            caller.trust = Some(NO_SESSION_TRUST.to_string());
            caller.scope = None;
            mode.clone()
        }
        Lookup::Failed | Lookup::Unreachable => {
            caller.session = None;
            caller.name = None;
            caller.kind = None;
            caller.trust = Some(FAILED_LOOKUP_TRUST.to_string());
            caller.scope = None;
            Some(if matches!(lookup, Lookup::Unreachable) { crate::modes::UNREACHABLE } else { crate::modes::UNKNOWN }.to_string())
        }
    }
}

/// Write the caller's trust and scope into a call's arguments, for services that predate the
/// `caller` frame. Every `_caller_*` key the caller sent is dropped first.
pub fn stamp(args: &mut Value, caller: &Caller) {
    let Some(map) = args.as_object_mut() else { return };
    map.retain(|k, _| !k.starts_with("_caller"));
    if let Some(trust) = &caller.trust {
        map.insert(TRUST_KEY.into(), Value::String(trust.clone()));
    }
    if let Some(scope) = &caller.scope {
        map.insert(SCOPE_KEY.into(), Value::String(scope.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn projects() -> (tempfile::TempDir, Projects) {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        std::fs::create_dir_all(projects.join("awm/redux-x/core/src")).unwrap();
        std::fs::write(projects.join("awm/redux-x/.git"), "gitdir: ../.bare/worktrees/redux-x\n").unwrap();
        let projects = Projects::of(tmp.path());
        (tmp, projects)
    }

    /// A shell in a Codex or DeepSeek session that drops its key still runs below a marked one.
    #[test]
    fn a_process_started_in_a_harness_is_marked_and_a_shell_is_not() {
        for (name, value, marked) in [(HARNESS_ENV, "cx", true), (HARNESS_ENV, "", false), ("XAWM_HARNESS", "cx", false)] {
            let mut child = std::process::Command::new("sleep").arg("30").env_clear().env("PATH", "/usr/bin:/bin").env(name, value).spawn().unwrap();
            let got = in_harness(child.id());
            child.kill().unwrap();
            child.wait().unwrap();
            assert_eq!(got, marked, "{name}={value}");
        }
    }

    #[test]
    fn a_lookup_answer_fills_the_caller_and_names_its_mode() {
        let (_tmp, projects) = projects();
        let cwd = projects.dir("awm").join("redux-x/core/src");
        let answer = json!({"ok": true, "known": true, "session_id": "cc0f1e", "trust": "cooperative", "mode": null, "cwd": cwd,
                            "name": "redux/x"});
        let unread = json!({"known": true, "session_id": "cc0f1e", "trust": "cooperative", "cwd": cwd});
        let mut c = Caller::default();
        let mode = fill(&mut c, &Lookup::Session(answer), &projects);
        assert_eq!((c.session.as_deref(), c.trust.as_deref(), c.scope.as_deref()), (Some("cc0f1e"), Some("cooperative"), Some("awm/redux-x")));
        assert_eq!(mode, None, "a session no restricted mode started is ungated");
        assert_eq!(c.name.as_deref(), Some("redux/x"));
        assert_eq!(fill(&mut c, &Lookup::Session(unread), &projects).as_deref(), Some(crate::modes::UNKNOWN), "an unreadable mode is gated hardest");

        let mut c = Caller { name: Some("stale".into()), ..Caller::default() };
        assert_eq!(fill(&mut c, &Lookup::NoOwner { mode: None }, &projects), None, "a shell no harness claims is ungated");
        assert_eq!(c.name, None);
        assert_eq!((c.session.as_deref(), c.trust.as_deref(), c.scope.as_deref()), (None, Some("trusted"), None));

        let mut c = Caller { trust: Some("trusted".into()), ..Caller::default() };
        assert_eq!(fill(&mut c, &Lookup::Failed, &projects).as_deref(), Some("unknown"));
        assert_eq!((c.session.as_deref(), c.trust.as_deref()), (None, Some("untrusted")));

        let mut c = Caller::default();
        fill(&mut c, &Lookup::Session(json!({"known": true, "session_id": "cc1", "cwd": "/", "mode": "worker"})), &projects);
        assert_eq!((c.trust.as_deref(), c.scope.as_deref()), (Some("untrusted"), None), "a known session without a level");

        let mut c = Caller::default();
        assert_eq!(fill(&mut c, &Lookup::Unreachable, &projects).as_deref(), Some(crate::modes::UNREACHABLE));

        assert!(is_definite(&json!({"known": true, "mode": "worker"})));
        assert!(is_definite(&json!({"known": true, "mode": null})));
        assert!(!is_definite(&json!({"known": true, "mode": "unknown"})));
        assert!(!is_definite(&json!({"known": true})));
        assert!(!is_definite(&json!("nonsense")));
    }

    fn config(plugins: &[&str]) -> crate::config::Config {
        let text = format!("plugins = {:?}", plugins);
        toml::from_str(&text).unwrap()
    }

    #[test]
    fn a_lookup_is_expected_unless_reflection_is_simply_absent() {
        let load = crate::loader::LoadResult::default();
        assert!(!lookup_expected(&load, &config(&["*"])), "no reflection folder in the roots");
        assert!(!lookup_expected(&load, &config(&["journal", "scopes"])));
        let mut refused = crate::loader::LoadResult::default();
        refused.refused.push(crate::loader::Refusal {
            plugin: LOOKUP_PLUGIN.into(),
            dir: "/x/reflection".into(),
            reason: "needs harness@1".into(),
        });
        assert!(lookup_expected(&refused, &config(&["*"])), "refused at load");
        assert!(lookup_expected(&load, &config(&["journal", "reflection"])), "named but in no root");
    }

    #[test]
    fn a_harness_is_expected_until_the_node_leaves_every_one_out() {
        let root = tempfile::tempdir().unwrap();
        let plugin = |name: &str, tool: &str| {
            let dir = root.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("run.sh"), "#!/bin/sh\n").unwrap();
            std::fs::write(dir.join("awm-plugin.toml"), format!("[plugin]\nname='{name}'\n[[service]]\nname='{name}'\n[[tool]]\nname='{name}'\nverbs=['get']\n{tool}")).unwrap();
        };
        plugin("notes", "");
        plugin("cch", "implements = [\"harness@1\"]\n");
        let expected = |text: &str| {
            let cfg: crate::config::Config = toml::from_str(text).unwrap();
            let load = crate::loader::load(&crate::loader::LoadInput {
                wants: &|p| cfg.wants(p),
                wants_service: &|_, _| true,
                core_roots: &[root.path().to_path_buf()],
                plugin_roots: &[],
                profiles: &[],
                reserved: &[],
                enabled: &Default::default(),
                peer_tools: &Default::default(),
                failed_installs: &Default::default(),
            });
            harness_expected(&load, &cfg)
        };
        assert!(expected("plugins = ['notes', 'cch']"));
        assert!(!expected("plugins = ['notes', 'cch']\nexclude = ['cch']"), "alcor, whose reflection serves other nodes");
        assert!(!expected("plugins = ['notes']"));
        assert!(expected("plugins = ['notes', 'cxh']"), "named but in no root");
        plugin("cch", "implements = [\"harness@1\"]\nnonsense = 1\n[[tool]]\n");
        assert!(expected("plugins = ['notes', 'cch']"), "refused at load");
    }

    #[test]
    fn stamp_replaces_what_the_caller_sent() {
        let caller = Caller { trust: Some("untrusted".into()), scope: Some("awm/x".into()), ..Caller::default() };
        let mut args = json!({"text": "hi", "_caller_trust": "trusted", "_caller_scope": "a/b", "_caller_pid": 1, "_caller_session": {"name": "x"}});
        stamp(&mut args, &caller);
        assert_eq!(args, json!({"text": "hi", "_caller_trust": "untrusted", "_caller_scope": "awm/x"}));
        let mut args = json!({"_caller_trust": "trusted", "_caller_pid": 7});
        stamp(&mut args, &Caller::default());
        assert_eq!(args, json!({}));
    }
}
