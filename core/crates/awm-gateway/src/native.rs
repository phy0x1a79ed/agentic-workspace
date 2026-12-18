//! The gateway's own tools: `gateway`, which runs the node, and `tools`, which runs each
//! session's MCP list. The verb tables, their dispatch and the bodies of the service, config and
//! machine verbs.

use std::collections::BTreeMap;
use std::time::Duration;

use awm_proto::mesh::{CallEntry, Face};
use awm_proto::{native, CallContext, Caller, Lane, Surface};
use serde_json::{json, Value};

use crate::gateway::{alias, ApiError, Gateway, ReloadRequest, DESCRIBE};
use crate::hub::{Status, Verb};
use crate::install::Home;
use crate::loader::ServiceSpec;

const CONFIG_TIMEOUT: Duration = Duration::from_secs(10);
/// The contract every machine backend implements (docs/contracts/machines.md).
pub const MACHINES_CONTRACT: (&str, u32) = ("machines", 1);
/// The service verbs the gateway's own verbs call on other nodes: each machines backend's, and
/// the routed verbs of a tool that runs on one node. Announced over each edge, so the host's
/// caller list admits the gateway for them at their levels.
pub fn backend_calls() -> Vec<CallEntry> {
    let (contract, major) = MACHINES_CONTRACT;
    let machine_verbs = std::iter::once("list").chain(GATEWAY_VERBS.iter().filter(|v| v.4 == Shown::Machines && v.0 != "machines").map(|v| v.0));
    let mut calls = vec![CallEntry { contract: Some(format!("{contract}@{major}")), verbs: machine_verbs.map(str::to_string).collect(), ..CallEntry::default() }];
    for (_, tool, verb) in ROUTED.iter().filter(|r| r.1 != BACKUPS) {
        match calls.iter_mut().find(|c| c.tool.as_deref() == Some(*tool)) {
            Some(c) => c.verbs.push(verb.to_string()),
            None => calls.push(CallEntry { tool: Some(tool.to_string()), verbs: vec![verb.to_string()], ..CallEntry::default() }),
        }
    }
    calls
}

/// The tool that holds the swarm's backups and data cache: each node's own.
const BACKUPS: &str = "dvc";
/// The gateway verbs that are one backend's verb: (gateway verb, tool, its verb). telemetry on
/// alcor holds the roster and the machine samples.
const ROUTED: [(&str, &str, &str); 8] = [
    ("nodes", "telemetry", "nodes"),
    ("samples", "telemetry", "metrics"),
    ("backup_run", BACKUPS, "run"),
    ("backup_schedule", BACKUPS, "schedule"),
    ("gc", BACKUPS, "gc"),
    ("coverage", BACKUPS, "coverage"),
    ("sync", BACKUPS, "sync"),
    ("task", BACKUPS, "task"),
];

/// Where a native verb lists. Every native verb runs on every surface; this only says which
/// lists show it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    Everywhere,
    /// Plugin-facing or CLI-only: left off the MCP list and the MCP describe.
    NotMcp,
    /// A machine verb: listed only while a machines backend is reachable.
    Machines,
}

/// One native verb: its name, summary, arguments (name, required), whether it changes the node
/// (a trusted caller on this node only) and where it lists.
type NativeVerb = (&'static str, &'static str, &'static [(&'static str, bool)], bool, Shown);

const NAME: &[(&str, bool)] = &[("name", true)];
const GRANT: &[(&str, bool)] = &[("tool", true), ("node", true), ("verbs", false), ("plugin", false)];
const MACHINE: &[(&str, bool)] = &[("name", true), ("confirm", false)];

const GATEWAY_VERBS: [NativeVerb; 41] = [
    ("status", "The gateway's status: node, uptime, plugins and services, each peer link, and whether each singleton this node reaches is up on its host.", &[], false, Shown::Everywhere),
    ("plugins", "Every plugin the loader read: loaded, refused with the reason, and skipped.", &[], false, Shown::Everywhere),
    ("services", "Every service of the loaded plugins and every one the hub knows: status, pid, enabled, tools and mount.", &[], false, Shown::Everywhere),
    ("service_start", "Start the service `name` and clear its crash breaker.", NAME, true, Shown::Everywhere),
    ("service_stop", "Stop the service `name` until it is started again or the gateway restarts.", NAME, true, Shown::Everywhere),
    ("service_restart", "Restart the service `name`: its plugin's refresh hook and an operator both use it.", NAME, true, Shown::Everywhere),
    ("enable", "Enable the service `name` in <state>/enabled.json and start it.", NAME, true, Shown::Everywhere),
    ("disable", "Disable the service `name` in <state>/enabled.json and stop it.", NAME, true, Shown::Everywhere),
    ("usage", "Usage per plugin and surface over the last `days` days (default 60).", &[("days", false)], false, Shown::Everywhere),
    ("reload", "Read the plugin roots and the install config again, with no gateway restart. Starts added plugins and stops removed or disabled ones. It restarts nothing unless `restart` (a list of plugin names) names it, with `force` to bypass the crash breaker. The result lists the running plugins whose `[env]` is stale.", &[("restart", false), ("force", false)], true, Shown::Everywhere),
    ("install", "Install or update plugins from `sources` (a list) or `source`: each a plugin folder or git:<url>@<commit>. All of them load as one change, or none does. A git change asks for Tony's passkey approval first; run it again with `approval`=<request_id> once approved. They belong to the `project` and `scope` named, else to the scope that holds the folder, else to yours. A plugin of a private project is listed only inside it.", &[("source", false), ("sources", false), ("approval", false), ("project", false), ("scope", false)], true, Shown::Everywhere),
    ("uninstall", "Remove an installed plugin by `name` and stop its services.", NAME, true, Shown::Everywhere),
    ("machines", "Every machine each machines backend knows, up or down, with what it can do. Lists only; it wakes nothing.", &[], false, Shown::Machines),
    ("start", "Start the machine `name` through the backend that owns it. A guarded machine refuses until you ask Tony, then takes `confirm`=true.", MACHINE, true, Shown::Machines),
    ("stop", "Stop the machine `name` through the backend that owns it. A guarded machine refuses until you ask Tony, then takes `confirm`=true.", MACHINE, true, Shown::Machines),
    ("create", "Create the machine `name` on `backend`, which must offer create. Any other argument goes to the backend as is.", &[("name", true), ("backend", false)], true, Shown::Machines),
    ("destroy", "Destroy the machine `name` through the backend that owns it, where it offers destroy.", MACHINE, true, Shown::Machines),
    ("nodes", "The swarm's roster, from telemetry on alcor: each node's role, last report, live sessions, services and the tools it can use. `node` cuts it to one node.", &[("node", false)], false, Shown::Everywhere),
    ("samples", "Machine samples from telemetry on alcor: `node`'s after `after` (epoch seconds), waiting up to `wait_s` for the first, or every node's held samples at once.", &[("node", false), ("after", false), ("wait_s", false)], false, Shown::Everywhere),
    ("backups", "This node's two scheduled backups, each with its cron, enabled state and next due time, then its `limit` latest runs (default 5). `job` cuts it to one job.", &[("job", false), ("limit", false)], false, Shown::Everywhere),
    ("backup_run", "Run the backup `job` (cache_sync or workspace_backup) now, out of schedule. `force` submits beside one in flight. `dry_run` submits nothing.", &[("job", true), ("force", false), ("dry_run", false), ("trigger", false)], false, Shown::Everywhere),
    ("backup_schedule", "Change the backup `job`'s 5-field local `cron`, or turn it off with `enabled`=false. Turning cache_sync off while workspace_backup runs loses data.", &[("job", true), ("cron", false), ("enabled", false)], false, Shown::Everywhere),
    ("gc", "Reclaim shared-cache space. A dry run unless `dry_run`=false. Name every DVC-wired project in `projects` (kept) or `exclude` (dropped), or it refuses.", &[("projects", true), ("exclude", false), ("accept_missing", false), ("dry_run", false), ("keep", false)], false, Shown::Everywhere),
    ("coverage", "What this node would lose if it died: per scope, uncommitted and untracked files, branches not pushed and pins missing from the shared cache. `all` lists every scope.", &[("all", false)], false, Shown::Everywhere),
    ("sync", "Submit the shared DVC cache's append-only sync to chinook now, and return its task_id. `force` submits beside one in flight.", &[("dry_run", false), ("force", false), ("trigger", false)], false, Shown::NotMcp),
    ("task", "A Globus task's state by `task_id`. `wait` blocks up to that many seconds for it to end.", &[("task_id", true), ("wait", false)], false, Shown::NotMcp),
    ("handover", "Before this node restarts: have the standby partner hold a session that answers Tony, then reboot when `reboot` is true. Refuses, and leaves this node up, when the partner does not take it. Give Tony the returned link before the reboot.", &[("reason", true), ("expect_down_s", false), ("reboot", false)], false, Shown::NotMcp),
    ("standby_take", "Hold a standby session for the partner `down`, which goes down for `reason`. The partner's handover calls it. An open hold is kept.", &[("down", true), ("reason", true), ("expect_down_s", false)], false, Shown::NotMcp),
    ("standby_release", "End the hold for `down` and pass its `report` to the standby session. The returning node's boot routine calls it.", &[("down", true), ("report", false)], false, Shown::NotMcp),
    ("standby_status", "The standby holds on this node and the partner's missed probes.", &[], false, Shown::NotMcp),
    ("boot", "Run the boot routine by hand: wait for the harness's revive report for this boot, then release the partner's hold. The gateway runs it once per boot.", &[], false, Shown::NotMcp),
    ("swap", "Make `version` the stable build of the plugin `name`, and restart it. The experimental build's version promotes it now; the stable build's version starts its trial again and lifts a hold.", &[("name", true), ("version", true)], true, Shown::NotMcp),
    ("stable", "Hold the promotion of the plugin `name`, run its stable build for every caller when it is exclusive, and restart it. Ask Tony first.", NAME, true, Shown::NotMcp),
    ("grant", "Let `node`, or one `plugin` there, call the private `verbs` of `tool` on this node: every private verb when `verbs` is absent. Writes policy.toml.", GRANT, true, Shown::NotMcp),
    ("revoke", "Take back each grant on this node that names `tool` and `node`, and `plugin` when given. Writes policy.toml.", GRANT, true, Shown::NotMcp),
    ("catalogue", "This node's catalogue.json: its own entries, and each peer's as cut for this node, with whether its link is up.", &[], false, Shown::NotMcp),
    ("table", "The live name table: each tool's owner plugin and node, and each contract's providers.", &[], false, Shown::NotMcp),
    ("config_contracts", "Every service config contract a service's ready api opts into, with its live values, for the settings page.", &[], false, Shown::NotMcp),
    ("config_set", "Save `values` to the config contract `key`, through its service's config_set.", &[("key", true), ("values", true)], true, Shown::NotMcp),
    ("drain", "The deliberate stop: stand every service down, empty the services journal and end the gateway. A plain restart or SIGTERM leaves the services running for the next gateway to adopt.", &[], true, Shown::NotMcp),
    ("hold_leave", "Leave hold mode, which a gateway enters when it restarts too often: spawn the services that are down and clear the start log.", &[], true, Shown::NotMcp),
];

const TOOLS_VERBS: [NativeVerb; 3] = [
    (DESCRIBE, "Every tool on this node, loaded or not, with its verbs: each verb's first sentence and its required and optional arguments. With `name`, that tool's full parameters; `verbs` cuts them to the verbs named.", &[("name", false), ("verbs", false)], false, Shown::Everywhere),
    (native::LOAD, "Add the tool `name` to this session's MCP list. Find it with search or describe first. The CLI calls any tool with no load.", NAME, false, Shown::Everywhere),
    (native::UNLOAD, "Take the tool `name` off this session's MCP list until a load puts it back.", NAME, false, Shown::Everywhere),
];

pub fn is_native(tool: &str) -> bool {
    tool == native::GATEWAY || tool == native::TOOLS
}

/// Whether the native `tool` answers `verb`.
pub fn serves(tool: &str, verb: &str) -> bool {
    is_native(tool) && table(tool).iter().any(|v| v.0 == verb)
}

fn table(tool: &str) -> &'static [NativeVerb] {
    if tool == native::TOOLS { &TOOLS_VERBS } else { &GATEWAY_VERBS }
}

/// A native verb as the catalog holds a service's: its spec carries the summary, the arguments
/// and, for a verb the MCP list leaves out, `surfaces`.
fn verb_of(tool: &str, (name, summary, params, _, shown): &NativeVerb) -> Verb {
    let mut spec = json!({"description": summary, "params": params.iter().map(|(n, r)| json!({"name": n, "required": r})).collect::<Vec<_>>()});
    if *shown == Shown::NotMcp {
        spec["surfaces"] = json!(["cli", "http", "plugin"]);
    }
    Verb { tool: tool.into(), verb: name.to_string(), function: String::new(), spec }
}

impl Gateway {
    /// The verbs of a native tool, as `tools()` lists them. The machine verbs list only while a
    /// machines backend is reachable.
    pub fn native_verbs(&self, tool: &str) -> Vec<(String, Verb)> {
        // The name table, not `providers`, which reads `tools()` and so these verbs.
        let (contract, major) = MACHINES_CONTRACT;
        let machines = tool == native::GATEWAY && self.offers_contract(contract, major);
        table(tool).iter().filter(|v| v.4 != Shown::Machines || machines).map(|v| (String::new(), verb_of(tool, v))).collect()
    }

    /// Run a verb of `gateway` or `tools`, other than `describe`.
    pub async fn native(&self, tool: &str, verb: &str, args: &Value, ctx: &CallContext) -> Result<Value, ApiError> {
        let Some(&(_, _, _, write, _)) = table(tool).iter().find(|v| v.0 == verb) else {
            return Err(ApiError::new(404, format!("Unknown verb {verb:?} for domain {tool:?}")));
        };
        if write && (ctx.caller.lane != Lane::Local || ctx.caller.trust.as_deref() != Some(crate::caller::TRUSTED)) {
            return Err(ApiError::new(403, format!("{verb} takes a trusted caller on this node")));
        }
        if tool == native::TOOLS {
            return self.session_list_change(verb, args, ctx);
        }
        let routed = ROUTED.iter().find(|r| r.0 == verb);
        if verb == "backups" || routed.is_some_and(|r| r.1 == BACKUPS) {
            self.own_backups(verb)?;
        }
        if let Some((_, backend, backend_verb)) = routed {
            return self.backend_call(backend, backend_verb, args.clone()).await;
        }
        let name = || args.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string);
        let named = || name().ok_or_else(|| ApiError::new(400, format!("{verb} needs `name`")));
        match verb {
            "status" => Ok(self.status(&ctx.caller)),
            "plugins" => Ok(self.plugins_view(&ctx.caller)),
            "services" => Ok(self.services_view(&ctx.caller)),
            "usage" => {
                let days = args.get("days").and_then(Value::as_i64).unwrap_or(crate::usage::WINDOW_DAYS);
                Ok(self.usage_view(days, &ctx.caller))
            }
            "table" => Ok(self.table_view()),
            "catalogue" => Ok(json!(self.catalogue.files())),
            "grant" | "revoke" => self.policy_change(verb == "grant", args),
            "swap" | "stable" => self.set_build(verb, &named()?, args.get("version").and_then(Value::as_str)).await,
            "config_contracts" => Ok(self.config_contracts().await),
            "config_set" => {
                let key = args.get("key").and_then(Value::as_str).unwrap_or_default();
                self.config_set(key, args.get("values").cloned().unwrap_or_else(|| json!({}))).await
            }
            "reload" => self.reload(&ReloadRequest::from_args(args)).await,
            "service_start" | "service_stop" | "service_restart" | "enable" | "disable" => self.service_control(verb, &named()?).await,
            "install" => {
                let mut sources: Vec<String> =
                    args.get("sources").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
                sources.extend(args.get("source").and_then(Value::as_str).map(str::to_string));
                let text = |k: &str| args.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
                let home = text("project").map(|p| Home { project: p.into(), scope: text("scope").map(str::to_string) });
                self.install(&sources, text("approval"), home, &ctx.caller).await
            }
            "uninstall" => self.uninstall(&named()?).await,
            "drain" => self.drain(),
            "hold_leave" => self.hold_leave(),
            "machines" => Ok(self.machines().await),
            "backups" => self.backups(args).await,
            "handover" | "standby_take" | "standby_release" | "standby_status" | "boot" => self.standby_verb(verb, args).await,
            _ => self.machine(verb, &named()?, args).await,
        }
    }

    /// `tools load` and `tools unload`: check the change the session's MCP proxy then makes to the
    /// list it holds. Only that proxy holds a list.
    fn session_list_change(&self, verb: &str, args: &Value, ctx: &CallContext) -> Result<Value, ApiError> {
        let name = args.get("name").and_then(Value::as_str).filter(|n| !n.is_empty());
        let Some(name) = name else { return Err(ApiError::new(400, format!("tools {verb} needs `name`"))) };
        if ctx.surface != Surface::Mcp {
            return Err(ApiError::new(400, format!("tools {verb}: only an MCP session holds a tool list; the CLI and HTTP call any tool with no load")));
        }
        if is_native(name) {
            return Err(ApiError::new(400, format!("{} and {} stay on every session's list", native::GATEWAY, native::TOOLS)));
        }
        if !self.listable().contains(name) {
            return Err(ApiError::new(404, format!("tools {verb}: no tool {name:?} on {}; search finds the tools there are", self.node)));
        }
        if verb == native::LOAD {
            if let Some(why) = self.level_refusal(name, DESCRIBE, &json!({}), ctx) {
                return Err(ApiError::new(403, why));
            }
        }
        Ok(json!({"tool": name, "listed": verb == native::LOAD}))
    }

    /// `grant` and `revoke`: change policy.toml, then republish the catalogue and caller lists.
    fn policy_change(&self, grant: bool, args: &Value) -> Result<Value, ApiError> {
        let text = |k: &str| args.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
        let (Some(tool), Some(node)) = (text("tool"), text("node")) else { return Err(ApiError::new(400, "needs `tool` and `node`")) };
        let plugin = text("plugin");
        let mut policy = self.catalogue.policy();
        if grant {
            let verbs = args.get("verbs").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            policy.grant.push(crate::catalogue::Grant { tool, verbs, node, plugin });
        } else {
            policy.grant.retain(|g| !(g.tool == tool && g.node == node && (plugin.is_none() || g.plugin == plugin)));
        }
        self.catalogue.set_policy(policy.clone()).map_err(|e| ApiError::new(500, format!("policy.toml: {e}")))?;
        Ok(json!(policy))
    }

    /// The gateway's own context for a call to a machines backend: a plugin call, trusted.
    fn own_ctx(&self) -> CallContext {
        CallContext { plugin: Some(native::GATEWAY.into()), ..CallContext::local(self.node.clone(), Surface::Plugin) }
    }

    /// Call a service verb of `backend`: on this node when a plugin here serves it, else on the
    /// first linked peer whose catalogue holds it.
    pub(crate) async fn backend_call(&self, backend: &str, verb: &str, args: Value) -> Result<Value, ApiError> {
        let host = if self.runs_here(backend) { None } else { self.catalogue.peers().into_iter().find(|(_, c)| c.connected && c.entry(backend).is_some()).map(|(n, _)| n) };
        self.backend_call_on(host.as_deref(), backend, verb, args).await
    }

    /// Whether a plugin on this node serves `tool`, rather than a face for another node's.
    fn runs_here(&self, tool: &str) -> bool {
        self.read_load().plugins.iter().any(|p| p.face.is_none() && p.tools.iter().any(|t| t.name == tool))
    }

    /// Call a service verb of `backend` on `host`, or on this node for `None`.
    async fn backend_call_on(&self, host: Option<&str>, backend: &str, verb: &str, args: Value) -> Result<Value, ApiError> {
        let text = match host.filter(|h| *h != self.node) {
            Some(h) => self.remote_call(h, backend, verb, args, &self.own_ctx(), Face::Service).await?,
            // Boxed: a machine verb is itself a native verb, so this call recurses into invoke.
            None => Box::pin(self.invoke(backend, json!({"verb": verb, "args": args}), &self.own_ctx())).await?,
        };
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    /// Refuse a backup verb on a node whose dvc is another node's, reached through a face: a
    /// backup is of the data on the node it runs on.
    fn own_backups(&self, verb: &str) -> Result<(), ApiError> {
        if self.runs_here(BACKUPS) {
            return Ok(());
        }
        Err(ApiError::new(503, format!("{} runs no {BACKUPS}, so it holds no backups. Run `gateway {verb}` on the node that holds the data", self.node)))
    }

    /// dvc's jobs, each with its latest runs.
    async fn backups(&self, args: &Value) -> Result<Value, ApiError> {
        let job = args.get("job").and_then(Value::as_str);
        let mut jobs = self.backend_call(BACKUPS, "jobs", json!({})).await?;
        let limit = args.get("limit").cloned().unwrap_or(json!(5));
        if let Some(rows) = jobs.get_mut("jobs").and_then(Value::as_array_mut) {
            rows.retain(|row| job.is_none_or(|j| row["name"] == j));
            for row in rows {
                let name = row["name"].clone();
                let runs = self.backend_call(BACKUPS, "runs", json!({"job": name, "limit": limit})).await?;
                row["runs"] = runs.get("runs").cloned().unwrap_or_default();
            }
        }
        Ok(jobs)
    }

    /// Each machines backend's list, merged, each row named with its backend and the node that
    /// runs it. A backend that does not answer is named in `unreachable`.
    async fn machines(&self) -> Value {
        let (contract, major) = MACHINES_CONTRACT;
        let (mut rows, mut unreachable) = (Vec::new(), Vec::new());
        for backend in self.providers(contract, major) {
            let node = backend.peer.clone().unwrap_or_else(|| self.node.clone());
            match self.backend_call_on(Some(node.as_str()), &backend.name, "list", json!({})).await {
                Ok(list) => rows.extend(list.get("machines").and_then(Value::as_array).into_iter().flatten().map(|row| {
                    let mut row = row.clone();
                    row["backend"] = json!(backend.name);
                    row["node"] = json!(node);
                    row
                })),
                Err(e) => unreachable.push(json!({"backend": backend.name, "error": e.detail})),
            }
        }
        json!({"machines": rows, "unreachable": unreachable})
    }

    /// `start`, `stop`, `create` or `destroy` one machine, on the backend that owns it. The
    /// backend holds the guard; `confirm` passes through as the caller sent it.
    async fn machine(&self, verb: &str, name: &str, args: &Value) -> Result<Value, ApiError> {
        let mut forward = args.clone();
        let named = forward.as_object_mut().and_then(|a| a.remove("backend")).and_then(|b| b.as_str().map(str::to_string));
        // Backends on two nodes may share a name, so a machine goes to the node that lists it.
        let (backend, node) = match (verb, named) {
            ("create", Some(b)) => {
                let (contract, major) = MACHINES_CONTRACT;
                let Some(owner) = self.providers(contract, major).into_iter().find(|o| o.name == b) else {
                    return Err(ApiError::new(404, format!("{b:?} is no {contract}@{major} backend that {} reaches", self.node)));
                };
                (b, owner.peer.unwrap_or_else(|| self.node.clone()))
            }
            ("create", None) => return Err(ApiError::new(400, "create needs `backend`: the machines backend to create on")),
            _ => {
                let list = self.machines().await;
                let row = list["machines"].as_array().into_iter().flatten().find(|m| m["name"] == name);
                let text = |k: &str| row.and_then(|m| m[k].as_str()).map(str::to_string);
                match (text("backend"), text("node")) {
                    (Some(b), Some(n)) => (b, n),
                    _ => return Err(ApiError::new(404, format!("no machines backend lists {name:?}: {}", list["unreachable"]))),
                }
            }
        };
        self.backend_call_on(Some(node.as_str()), &backend, verb, forward).await
    }

    fn spec_of(&self, name: &str) -> Option<ServiceSpec> {
        self.read_load().plugins.iter().flat_map(|p| p.services.iter()).find(|s| s.name == name).cloned()
    }

    /// One row per service: each the loaded plugins run, then each other one the hub knows. A
    /// private plugin's carry only an alias and their state for a caller outside its project.
    pub fn services_view(&self, caller: &Caller) -> Value {
        let hidden = self.hidden_plugins(caller);
        let live: BTreeMap<String, crate::hub::ServiceView> = self.hub.services().into_iter().map(|s| (s.name.clone(), s)).collect();
        let failed = self.supervisor.failed();
        let mut rows = Vec::new();
        let mut seen = Vec::new();
        for spec in self.read_load().plugins.iter().flat_map(|p| p.services.iter()) {
            seen.push(spec.name.clone());
            let hub = live.get(&spec.name);
            let status = match hub {
                Some(h) => json!(h.status),
                None if !spec.enabled => json!("disabled"),
                None => json!("stopped"),
            };
            // The breaker is per build: the loaded build's state, never its idle twin's.
            let build = spec.instance();
            rows.push(json!({
                "name": spec.name, "plugin": spec.plugin, "enabled": spec.enabled, "status": status,
                "id": hub.map(|h| h.id.clone()), "pid": hub.and_then(|h| h.pid), "verbs": hub.map_or(0, |h| h.verbs),
                "refusal": hub.and_then(|h| h.refusal.clone()), "mount": hub.and_then(|h| h.mount.clone()),
                "tools": spec.tools, "front": spec.front, "external": self.cfg().external(&spec.name).is_some(),
                "failed": failed.contains(&build), "tripped": self.supervisor.journal.tripped(&build),
                "installing": self.hooks.installing(&spec.plugin),
            }));
        }
        for (name, h) in live.iter().filter(|(n, _)| !seen.contains(n)) {
            rows.push(json!({
                "name": name, "plugin": h.plugin, "enabled": true, "status": h.status, "id": h.id, "pid": h.pid,
                "verbs": h.verbs, "refusal": h.refusal, "mount": h.mount, "tools": [], "front": [],
                "external": false, "failed": false, "tripped": false, "installing": false,
            }));
        }
        for r in &mut rows {
            let (plugin, name) = (r["plugin"].as_str().unwrap_or_default(), r["name"].as_str().unwrap_or_default());
            if let Some(alias) = alias(&hidden, plugin, name) {
                let state = ["enabled", "status", "external", "failed", "tripped", "installing"].map(|k| (k.to_string(), r[k].take()));
                *r = Value::Object(state.into_iter().collect());
                r["name"] = json!(alias);
            }
        }
        json!(rows)
    }

    /// `drain`: the deliberate stop. Stand every service down, empty the journal, then end the
    /// gateway. The reply comes first, since the gateway exits when the services are gone.
    pub fn drain(&self) -> Result<Value, ApiError> {
        let Some(gw) = self.weak().upgrade() else { return Err(ApiError::new(503, "the gateway is stopping")) };
        if self.stopping() {
            return Err(ApiError::new(409, "the gateway is already stopping"));
        }
        tracing::warn!("drain requested: standing every service down");
        tokio::spawn(async move {
            crate::supervisor::stop_all(&gw).await;
            gw.supervisor.drained.notify_one();
        });
        Ok(json!({"draining": true}))
    }

    /// `hold_leave`: leave hold mode and start the services that are down.
    pub fn hold_leave(&self) -> Result<Value, ApiError> {
        let Some(gw) = self.weak().upgrade() else { return Err(ApiError::new(503, "the gateway is stopping")) };
        let was = crate::supervisor::leave_hold(&gw);
        Ok(json!({"hold": false, "was_held": was}))
    }

    /// `service_start`, `service_stop`, `service_restart`, `enable` or `disable` one service.
    pub async fn service_control(&self, verb: &str, name: &str) -> Result<Value, ApiError> {
        let Some(gw) = self.weak().upgrade() else { return Err(ApiError::new(503, "the gateway is stopping")) };
        let Some(spec) = self.spec_of(name) else { return Err(ApiError::new(404, format!("no service {name:?} on this node"))) };
        if self.cfg().external(name).is_some() {
            return Err(ApiError::new(409, format!("service {name:?} is external: its own unit runs it")));
        }
        match verb {
            "enable" | "disable" => {
                let path = self.state.join("enabled.json");
                let mut map: BTreeMap<String, bool> =
                    std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
                map.insert(name.to_string(), verb == "enable");
                let text = serde_json::to_string_pretty(&map).map_err(|e| ApiError::new(500, e.to_string()))?;
                std::fs::write(&path, text).map_err(|e| ApiError::new(500, format!("{}: {e}", path.display())))?;
                let reload = self.reload(&ReloadRequest::default()).await?;
                Ok(json!({"service": name, "enabled": verb == "enable", "reload": reload}))
            }
            "service_start" => {
                if !spec.enabled {
                    return Err(ApiError::new(409, format!("service {name:?} is disabled; enable it")));
                }
                crate::supervisor::force_start(&gw, spec);
                Ok(json!({"service": name, "started": true}))
            }
            "service_stop" => {
                crate::supervisor::stop(&gw, &[name.to_string()]).await;
                Ok(json!({"service": name, "stopped": true}))
            }
            _ => {
                crate::supervisor::stop(&gw, &[name.to_string()]).await;
                let started = spec.enabled;
                if started {
                    crate::supervisor::force_start(&gw, spec);
                }
                Ok(json!({"service": name, "restarted": started}))
            }
        }
    }

    /// Every service whose ready api carries a `config` block, with its live values. A service
    /// that does not answer shows its declared schema, marked unavailable.
    pub async fn config_contracts(&self) -> Value {
        let mut out = Vec::new();
        for s in self.hub.services() {
            let api = self.hub.api_of(&s.name);
            let Some(cfg) = api.get("config").filter(|c| !c.is_null() && *c != &json!(false)) else { continue };
            let mut entry = json!({"key": s.name, "title": cfg.get("title").cloned().unwrap_or(json!(s.name)),
                                   "schema": cfg.get("schema").cloned().unwrap_or(json!({})), "values": null, "unavailable": true});
            if s.status == Status::Ready {
                if let Ok(got) = self.config_call(&s.name, "config_get", json!({})).await {
                    for k in ["title", "schema"] {
                        if let Some(v) = got.get(k) {
                            entry[k] = v.clone();
                        }
                    }
                    entry["values"] = got.get("values").cloned().unwrap_or(json!({}));
                    entry["unavailable"] = json!(false);
                }
            }
            out.push(entry);
        }
        json!({"contracts": out})
    }

    pub async fn config_set(&self, key: &str, values: Value) -> Result<Value, ApiError> {
        if self.hub.api_of(key).get("config").is_none_or(Value::is_null) {
            return Err(ApiError::new(404, format!("no config contract {key:?}")));
        }
        let saved = self.config_call(key, "config_set", json!({"values": values})).await?;
        Ok(json!({"key": key, "unavailable": false, "title": saved.get("title").cloned().unwrap_or(json!(key)),
                  "schema": saved.get("schema").cloned().unwrap_or(json!({})), "values": saved.get("values").cloned().unwrap_or(json!({}))}))
    }

    async fn config_call(&self, service: &str, function: &str, args: Value) -> Result<Value, ApiError> {
        let caller = Caller { node: self.node.clone(), lane: Lane::Service, trust: Some(crate::caller::TRUSTED.into()), ..Default::default() };
        let body = awm_proto::mesh::CallBody { function: Some(function.into()), args, caller: Some(caller), ..Default::default() };
        let (v, _) = self.dial(service, &body, CONFIG_TIMEOUT).await?;
        Ok(match v {
            Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
            other => other,
        })
    }
}
