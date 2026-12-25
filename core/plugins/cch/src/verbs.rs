//! Tool `harness-cc`, the harness contract over Claude Code sessions: its verbs as one table of
//! specs, and the dispatcher that maps each verb's arguments onto the module that does the work.
//!
//! A verb that acts on a session names it with `session_id` (R9). Without one it acts on the
//! calling session, as the call's identity names it.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use awm_harness::claude::{daemonlog, live, pins, records, ClaudeHome};
use awm_harness::contract::args::{bool_lenient, int_lenient};
use awm_harness::contract::{self, find_params, target_params};
use awm_plugin_sdk::{privacy, procfs, Call, Service, VerbError};
use awm_plugin_sdk::ids::{Platform, SessionId};
use awm_sight::Sight;
use serde_json::{json, Map, Value};

use crate::app::{Backend, Life, Op, PeerCall, PoolOp, Who};
use crate::control::{ControlError, Target};
use crate::isolated::{Record, StartRequest};
use crate::lane::LaneError;
use crate::lifecycle;
use crate::resume::{r9, PLATFORM};
use crate::sender::{SendError, SendRequest};
use crate::target::ResolveError;
use crate::{account, catalogue, plan, read, settings_guard, transcript, watcher, work};

pub const TOOL: &str = "harness-cc";
pub const NAME: &str = "Claude Code";
/// The tool's description in the manifest.
pub const DESCRIPTION: &str = "The Claude Code harness: finds, starts, stops, resumes and types into Claude Code \
                               sessions on this node, and watches a command with a follow-up through to its end. \
                               reflection calls it; it is not on MCP.";
/// The verbs every harness@1 provider serves.
pub const CONTRACT_VERBS: [&str; 12] =
    ["platform", "resolve", "find", "status", "list", "send", "interrupt", "start", "stop", "resume", "set", "compact"];
/// The optional verbs `platform` lists as capabilities: every verb outside the contract.
pub const OPTIONAL_VERBS: [&str; 32] = [
    "models",
    "read",
    "plan",
    "plan_answer",
    "plan_mode",
    "work",
    "work_output",
    "work_stop",
    "take_back",
    "account",
    "sign_in",
    "default_model",
    "allowance",
    "mode",
    "remote_control",
    "mcp",
    "link",
    "adopt",
    "revive_pinned",
    "revive_report",
    "pending",
    "probe",
    "live_session_ids",
    "private",
    "caller_of_token",
    "pool_claim",
    "pool_seed",
    "pool_remove",
    "daemon_status",
    "daemon_ensure",
    "daemon_hold",
    "daemon_release",
];
/// Shorter than a seat keeper's own call to the witness, so a slow peer still gets an answer
/// back to the keeper.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// One published verb.
pub struct Spec {
    pub verb: &'static str,
    pub description: &'static str,
    pub params: Value,
    /// Seconds the gateway waits for the reply, when not its default.
    pub timeout: Option<u64>,
}

fn param(name: &str, ty: &str, description: &str, required: bool) -> Value {
    json!({"name": name, "type": ty, "required": required, "description": description})
}

fn opt(name: &str, ty: &str, description: &str) -> Value {
    param(name, ty, description, false)
}

fn req(name: &str, ty: &str, description: &str) -> Value {
    param(name, ty, description, true)
}

fn targeted(extra: Vec<Value>) -> Value {
    let mut out = target_params();
    out.extend(extra);
    Value::Array(out)
}

fn spec(verb: &'static str, description: &'static str, params: Value, timeout: Option<u64>) -> Spec {
    Spec { verb, description, params, timeout }
}

fn start_params() -> Value {
    json!([
        opt("project", "string", "The project the scope belongs to. Without a scope it is only a hint in the brief."),
        opt("scope", "string", "The scope whose worktree is the session's directory. Omit it to start in the lobby."),
        opt("suggest", "boolean", "Treat project and scope as a suggested route, as for a follow-up session (sessions.md R18): start in the lobby and let the session choose."),
        opt("prompt", "string", "The first task. Without one the session starts empty."),
        opt("system_prompt", "string", "Text appended to the system prompt (claude --append-system-prompt). Unlike the prompt, a compaction never rewrites it."),
        opt("autocompact", "integer", "The auto-compact window in tokens, 100000 to 1000000. Claude Code compacts about 33k below it. Omitted means the model's own window."),
        opt("name", "string", "The session's name, <task>/<descriptor> for the sessions of one task (sessions.md R56). Defaults to the scope, or lobby-<hex> in the lobby."),
        req("model", "string", "A model alias or full name, chosen to fit the task. A call without one is refused."),
        req("effort", "string", "low, medium or high, chosen to fit the task. High is the upper limit; xhigh and max are refused."),
        opt("permission", "string", "A permission mode (plan, acceptEdits, auto, manual, dontAsk, bypassPermissions). Omitted means skip-permissions. The session starts in this mode and can always switch to bypass, so a plan-mode start runs in bypass once its plan is approved."),
        opt("mode", "string", "A label recorded with the session, which a gateway gate can key on. Defaults to worker."),
        opt("disallowed_tools", "array", "Tool names the session may not use."),
        opt("allowed_tools", "array", "Tool names approved without a prompt, which keeps a dontAsk session from having them denied (for example mcp__awm__*)."),
        opt("tools", "array", "The only built-in tools the session holds (claude --tools). Omitted means all."),
        opt("restricted", "boolean", "Confine file tools to the worktree and ignore user settings (claude --restricted)."),
        opt("strict_mcp", "boolean", "Load only the awm MCP server, from the workspace config."),
        opt("remote_control", "boolean", "Remote Control, on unless false, named for the session with each `/` as `-`; a plain label names it instead. The result's `link` is the claude.ai link, null with a `link_reason` if it has not connected within a few seconds."),
        opt("pin", "boolean", "Pin the job, so the daemon's idle retirement passes it over. Default true. Stopping a pinned job unpins it and removes it with `claude rm`."),
        opt("brief", "boolean", "Append the worker lifecycle brief to the system prompt: work in the right scope, how to reach Tony, and close when done unless Tony drives the session. Default true."),
        opt("started_by", "string", "Who the brief says started the session when no session called, such as 'Tony from Discord'. A calling session is named instead."),
        opt("replaces", "string", "The session_id this session replaces. Its last turns are appended to the prompt, it is stopped (and removed when pinned) if cx started it, and the new session's lineage records it."),
        opt("tags", "array", "Tags to set on the scope (scope tag), such as ['lab', '<person>'] for work a lab member asked for. A tagging failure is returned as a warning and does not stop the start."),
        opt("trust", "string", ""),
        opt("isolated", "boolean", "Run the session in a rootless container with a whitelist of awm verbs (fleet.md R109)."),
    ])
}

/// Every verb `harness-cc` publishes, in the Python manifest's order.
pub fn specs() -> Vec<Spec> {
    vec![
        spec("platform", "The platform code, name and optional verbs.", json!([]), None),
        spec(
            "resolve",
            "Whether the session at pid is a Claude Code session, and which.",
            json!([opt("pid", "integer", ""), opt("key", "string", "Not read: a Claude Code process runs one session.")]),
            Some(30),
        ),
        spec("find", "The sessions, live or stopped, whose whole name is name, any case.", Value::Array(find_params()), Some(30)),
        spec("status", "A session's live state.", targeted(vec![]), Some(30)),
        spec(
            "list",
            "Every Claude Code session on this node, with lineage and the warm pool.",
            json!([
                opt("project", "string", "Only sessions in this project."),
                opt("scope", "string", "Only sessions in this scope."),
                opt("include_stopped", "boolean", ""),
            ]),
            None,
        ),
        spec(
            "send",
            "Type text or a slash command into a session and submit it.",
            targeted(vec![
                req("text", "string", ""),
                opt("submit", "boolean", "Press Enter (default true)."),
                opt("confirm", "boolean", "Allow a destructive command."),
                opt("followup", "string", "For the caller's own slash command: the prompt to type once it finishes."),
                opt("delay_ms", "integer", ""),
            ]),
            Some(60),
        ),
        spec("interrupt", "Press Escape in a session.", targeted(vec![]), Some(30)),
        spec("start", "Start a named background session in a scope's worktree.", start_params(), Some(1800)),
        spec(
            "stop",
            "Stop a background session and remove its job, or type /exit into a terminal session, which needs confirm. With keep, the job stays and a resume brings it back: only a wait keeps it.",
            targeted(vec![opt("keep", "boolean", ""), opt("confirm", "boolean", "")]),
            Some(30),
        ),
        spec(
            "resume",
            "Bring back a stopped session, or a retired one in a new job, from its transcript.",
            targeted(vec![
                opt("prompt", "string", ""),
                opt("adopt_lineage", "boolean", "Resume a job that start did not create."),
                opt("model", "string", "A retired session resumes on this model instead of its recorded one."),
                opt("effort", "string", "A retired session resumes at this effort instead of its recorded one."),
            ]),
            Some(90),
        ),
        spec(
            "set",
            "Set a session's model, effort, name or folder.",
            targeted(vec![
                opt("model", "string", ""),
                opt("effort", "string", ""),
                opt("name", "string", ""),
                opt("cwd", "string", ""),
                opt("brief", "string", "With cwd: the line the session gets once the move applied, such as the new scope's brief: the caller's own in its follow-up, another session as a message."),
            ]),
            Some(120),
        ),
        spec(
            "compact",
            "Compact the caller's own session, then type followup.",
            targeted(vec![opt("followup", "string", ""), opt("delay_ms", "integer", "")]),
            Some(60),
        ),
        spec(
            "mode",
            "Put the caller's own session back into bypass permissions.",
            json!([opt("expect_session", "string", "")]),
            Some(60),
        ),
        spec(
            "remote_control",
            "Turn Remote Control on or off.",
            targeted(vec![req("on", "boolean", ""), opt("name", "string", "")]),
            Some(60),
        ),
        spec(
            "mcp",
            "Reconnect, enable or disable a session's MCP servers.",
            targeted(vec![
                req("action", "string", "reconnect, enable or disable."),
                req("server", "string", "An MCP server name, or all."),
            ]),
            Some(60),
        ),
        spec("models", "The models a session can start on, with their effort levels.", json!([]), None),
        spec("allowance", "What is left of the Claude plan, as Claude Code's own /usage prints it.", json!([]), Some(40)),
        spec("link", "A session's claude.ai link.", targeted(vec![]), Some(30)),
        spec("adopt", "Take on a job started outside start.", targeted(vec![]), Some(30)),
        spec("revive_pinned", "Resume each pinned job whose process is gone.", json!([]), Some(600)),
        spec(
            "revive_report",
            "The report of the last revive after a reboot, and whether it is this boot's.",
            json!([]),
            Some(10),
        ),
        spec("pending", "The follow-ups cch still owes.", json!([]), None),
        spec(
            "probe",
            "Whether cch on `node` answers `list` from this node, and its daemon state. Returns no sessions. A seat \
             keeper on another node asks this to tell its own lost contact from the node being down.",
            json!([req("node", "string", "")]),
            Some(30),
        ),
        spec(
            "live_session_ids",
            "The Claude session UUIDs a running Claude Code process holds. Refuses when a record cannot be read, so \
             a caller never acts on a shorter list than the truth.",
            json!([]),
            Some(30),
        ),
        spec(
            "private",
            "Whether a private mark covers the session: its folder, its project or any folder its transcript ran in. \
             A session this node cannot place counts as private, so a caller never leaks one it cannot see.",
            json!([req("session_id", "string", "")]),
            Some(30),
        ),
        spec(
            "read",
            "Pages a session's conversation from its end, and follows it. Never writes. The cursors are opaque; a \
             cursor that no longer fits answers code stale_cursor.",
            json!([
                req("session_id", "string", "The session to read, live or stopped."),
                opt("limit", "integer", "Items to return. Default 60, at most 200."),
                opt("before", "string", "A cursor: the items that end there. Excludes `after`."),
                opt("after", "string", "A cursor: the items past it, oldest first. Excludes `before`."),
                opt("wait_s", "integer", "With `after`, wait up to this many seconds (at most 25) for an item, the state or the queue to change."),
                opt("agent", "string", "A subagent's work id: read its conversation instead, with the same arguments."),
            ]),
            Some(40),
        ),
        spec(
            "plan",
            "The session's plan doc with its state, and whether plan mode is on. Never writes.",
            json!([req("session_id", "string", "")]),
            Some(30),
        ),
        spec(
            "plan_answer",
            "Approve or reject the proposed plan through the session's dialog. Only the plugin houston may call it.",
            json!([
                req("session_id", "string", ""),
                opt("version", "string", "The version of the doc the person read, from `plan`. Required to approve."),
                req("approve", "boolean", ""),
                opt("reason", "string", "What the agent reads when the plan is rejected. Required then."),
            ]),
            Some(40),
        ),
        spec(
            "plan_mode",
            "Put a session in plan mode, or take it out with nothing approved. Only the plugin houston may turn it off or \
             name another session.",
            targeted(vec![req("on", "boolean", "")]),
            Some(60),
        ),
        spec(
            "work",
            "The session's todos, the finished lists before them as `earlier`, newest first, and its subagents and background commands: all running, then the newest 20 that ended.",
            json!([req("session_id", "string", "")]),
            Some(30),
        ),
        spec(
            "work_output",
            "A background command's output: the last 64 KB, or what follows `after`.",
            json!([
                req("session_id", "string", ""),
                req("id", "string", "The work id."),
                opt("after", "string", "The `end` of the last answer."),
                opt("wait_s", "integer", "Wait up to this many seconds (at most 25) for more output or the end."),
            ]),
            Some(40),
        ),
        spec(
            "work_stop",
            "Stop a background command through its process group. Only the plugin houston may call it. A subagent answers `unsupported`.",
            json!([req("session_id", "string", ""), req("id", "string", "The work id.")]),
            Some(30),
        ),
        spec(
            "take_back",
            "Take a person's waiting messages out of the session's queue, and give their `texts`. An agent's stay. Only the plugin houston may call it.",
            json!([req("session_id", "string", "")]),
            Some(60),
        ),
        spec(
            "account",
            "Whether Claude Code is signed in on this node, when that ends, and the saved default model and effort. For a plugin.",
            json!([]),
            Some(30),
        ),
        spec(
            "sign_in",
            "Renew this node's Claude sign-in, in the same account. Answers the page for Tony to approve. Call again with the code that page shows him. Only he approves it: never press it for him.",
            json!([opt("code", "string", "The code Tony brings back, whole, with its #.")]),
            Some(120),
        ),
        spec(
            "default_model",
            "Save the default model and effort of new Claude Code sessions. Only the plugin houston may call it.",
            json!([req("model", "string", "An id from `models`."), opt("effort", "string", "A level the model takes. Left out, the saved one stays.")]),
            Some(30),
        ),
        spec(
            "caller_of_token",
            "The isolated session that holds a caller token, and the verbs it may call.",
            json!([req("token", "string", "")]),
            Some(10),
        ),
        spec(
            "pool_claim",
            "Claim the warm session for a folder.",
            json!([req("cwd", "string", "The directory to move the session to.")]),
            Some(9),
        ),
        spec("pool_seed", "Seed one warm session.", json!([]), Some(60)),
        spec(
            "pool_remove",
            "Plan or apply removal of stale pool sessions.",
            json!([opt("apply", "boolean", "Carry out the plan (default false).")]),
            Some(120),
        ),
        spec(
            "daemon_status",
            "Show the Claude Code daemon on this node: pid, origin, unit, uptime, the unit's restart count and result, \
             why the daemon last stopped, recent starts, whether it is held, and linger.",
            json!([]),
            None,
        ),
        spec(
            "daemon_ensure",
            "Start the Claude Code daemon now if none runs, and wait until it answers. Returns ok=false with \
             reason=daemon_down when it does not come up in time, is held, or cannot run here. Pass node=<node> to \
             bring another node's daemon back with no ssh. When this verb itself does not answer, the node's keep \
             service is down: run `awm gateway service-restart --name cch` on that node.",
            json!([opt("timeout", "number", "Seconds to wait for the daemon. Default 30.")]),
            Some(60),
        ),
        spec(
            "daemon_hold",
            "Stop the Claude Code daemon and keep it stopped until daemon_release or the hold expires. Its sessions \
             keep running for 20 minutes without the daemon, then die, so a hold lasts at most that long. Nothing \
             can start, resume or message a session while it is held.",
            json!([
                req("reason", "string", "Why, shown in daemon_status."),
                opt("seconds", "number", "How long the hold lasts. Default 600, at most 1200."),
            ]),
            Some(60),
        ),
        spec("daemon_release", "End a daemon_hold and start the daemon again.", json!([]), Some(60)),
    ]
}

/// Every verb of [`specs`] bound to `app`, under the tool's description.
pub fn serve<B: Backend>(svc: Service, app: Arc<App<B>>) -> Service {
    let svc = svc.api("description", json!(DESCRIPTION));
    specs().into_iter().fold(svc, |svc, spec| {
        let (verb, app) = (spec.verb, app.clone());
        let svc = svc.verb(TOOL, verb, spec.description, spec.params, move |c: Call| {
            let app = app.clone();
            async move {
                let out = app.handle(verb, &c.args, &Who::of(&c)).await?;
                Ok::<Value, VerbError>(if verb == "list" { Sight::of(&c).trim(out, "sessions") } else { out })
            }
        });
        match spec.timeout {
            Some(t) => svc.timeout(Duration::from_secs(t)),
            None => svc,
        }
    })
}

// --- arguments ---------------------------------------------------------------

/// Python's `repr` of a string, as the refusal texts quote one.
pub(crate) fn py_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `str(v or "")`: a falsy value is empty.
fn text_or_empty(v: Option<&Value>) -> String {
    match v {
        _ if !truthy(v) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(true)) => "True".into(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

/// `v or None` for a string argument.
fn opt_text(v: Option<&Value>) -> Option<String> {
    Some(text_or_empty(v)).filter(|s| !s.is_empty())
}

fn pid_int(args: &Value) -> Option<i64> {
    match args.get("pid")? {
        Value::String(s) => s.trim().parse().ok(),
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}


fn delay_ms(args: &Value) -> u64 {
    u64::try_from(int_lenient(args.get("delay_ms"), 0)).unwrap_or(0)
}

fn flag(args: &Value, key: &str, default: bool) -> bool {
    bool_lenient(args.get(key), default)
}

/// The canonical id in `session_id`, checked to be a Claude Code one, or None for the caller's own.
fn session_ref(args: &Value) -> Result<Option<String>, ResolveError> {
    let sid = text_or_empty(args.get("session_id"));
    if sid.is_empty() {
        return Ok(None);
    }
    match SessionId::parse(&sid) {
        Ok(id) if id.platform() == Platform::Claude => Ok(Some(sid)),
        Ok(_) => Err(ResolveError(format!("{} is not a Claude Code session id", py_repr(&sid)))),
        Err(e) => Err(ResolveError(e.to_string())),
    }
}

/// A raw Claude session id in `session_id` moves to `claude_session_id`, its R9 id taking its place.
fn with_ids(mut out: Value) -> Value {
    let raw = out.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty() && SessionId::parse(s).is_err());
    if let Some(sid) = raw.map(str::to_string) {
        out["claude_session_id"] = json!(sid);
        out["session_id"] = json!(r9(&sid));
    }
    out
}

fn row(t: &Target) -> Value {
    with_ids(json!({
        "session_id": t.session_id, "name": t.name, "pid": t.pid, "live": t.alive, "kind": t.kind.as_str(),
    }))
}

/// A job's own name. The session record keeps the name it was seeded with.
fn job_name(home: &ClaudeHome, job: &str) -> Option<String> {
    opt_text(records::read_json(&home.job_state(job)).get("name"))
}

pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

// --- failures ----------------------------------------------------------------

/// How a verb failed: a refusal the caller reads, or a caller bug the gateway answers as an error.
#[derive(Debug)]
enum Failure {
    Refused { error: String, unknown_ref: Option<String> },
    Caller(String),
}

impl Failure {
    fn refused(e: impl ToString) -> Self {
        Self::Refused { error: e.to_string(), unknown_ref: None }
    }
}

impl From<ResolveError> for Failure {
    fn from(e: ResolveError) -> Self {
        Self::refused(e)
    }
}

impl From<LaneError> for Failure {
    fn from(e: LaneError) -> Self {
        Self::refused(e)
    }
}

impl From<ControlError> for Failure {
    fn from(e: ControlError) -> Self {
        match e {
            ControlError::Unknown(u) => Self::Refused { error: u.to_string(), unknown_ref: Some(u.unknown_ref) },
            ControlError::Empty(e) => Self::Caller(e.to_string()),
            other => Self::refused(other),
        }
    }
}

impl From<SendError> for Failure {
    fn from(e: SendError) -> Self {
        match e {
            SendError::Empty(e) => Self::Caller(e.to_string()),
            other => Self::refused(other),
        }
    }
}

/// The verb's answer with every failure an `ok: false` reply. An unknown ref carries
/// `unknown_ref` on every verb, and on `send` also `code: "gone"`.
fn guarded(verb: &str, who: &Who, out: Result<Value, Failure>) -> Result<Value, VerbError> {
    let caller = who.session.as_deref().unwrap_or("None");
    match out {
        Ok(v) => {
            if v.get("ok") == Some(&Value::Bool(false)) {
                let why = v.get("reason").filter(|r| truthy(Some(r))).or_else(|| v.get("error")).cloned().unwrap_or(Value::Null);
                tracing::info!("cch: {verb} refused for caller {caller}: {why}");
            }
            Ok(v)
        }
        Err(Failure::Refused { error, unknown_ref: Some(unknown) }) => {
            tracing::info!("cch: {verb}: {error}");
            let mut out = json!({"ok": false, "error": error, "unknown_ref": unknown});
            if verb == "send" {
                out["code"] = json!("gone");
            }
            Ok(out)
        }
        Err(Failure::Refused { error, unknown_ref: None }) => {
            tracing::warn!("cch: {verb} failed for caller {caller}: {error}");
            Ok(contract::refusal(error))
        }
        Err(Failure::Caller(m)) => Err(VerbError::value(m)),
    }
}

// --- probe -------------------------------------------------------------------

fn clipped(text: &str) -> String {
    text.chars().take(300).collect()
}

/// Whether cch on `node` answers `list`, seen from `here`. `here` lists itself through `local`,
/// never through the gateway; another node through `peer`. No session rows travel back.
pub async fn probe<L, P>(
    node: &str,
    here: &str,
    local: impl FnOnce() -> L,
    peer: impl FnOnce(PeerCall) -> P,
) -> Value
where
    L: Future<Output = Result<Value, String>>,
    P: Future<Output = Result<Value, String>>,
{
    let reply = if node == here {
        local().await
    } else {
        let call = PeerCall { node: node.into(), tool: TOOL, verb: "list", args: json!({}), timeout: PROBE_TIMEOUT };
        peer(call).await
    };
    let reply = match reply {
        Err(e) => return json!({"ok": true, "node": node, "from": here, "answers": false, "reason": clipped(&e)}),
        Ok(r) => r,
    };
    if !reply.is_object() || reply.get("sessions").is_none() {
        let reason = reply.get("reason").filter(|r| truthy(Some(r))).map(|r| text_or_empty(Some(r)));
        let reason = format!("refused: {}", reason.unwrap_or_else(|| reply.to_string()));
        return json!({"ok": true, "node": node, "from": here, "answers": false, "reason": clipped(&reason)});
    }
    let daemon = reply.get("daemon").filter(|d| d.is_object()).and_then(|d| d.get("state")).cloned();
    json!({"ok": true, "node": node, "from": here, "answers": true, "daemon": daemon})
}

// --- revive after a reboot ---------------------------------------------------

/// The kernel's id of this boot.
pub const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
/// The file under cx's state dir that records the last boot revive: `{boot, report}`.
pub const REVIVE_RECORD: &str = "pinned-revived.json";

pub const REVIVE_TRIES: u32 = 10;
pub const REVIVE_WAIT: Duration = Duration::from_secs(30);

/// The boot a revive is due for: this one, when `record` names an earlier boot.
/// No record is a first install, not a reboot: it records this boot and revives nothing.
pub fn revive_due(boot_id: &std::path::Path, record: &std::path::Path) -> Option<String> {
    let (boot, rec) = boot_and_record(boot_id, record);
    let boot = boot?;
    match rec.get("boot").and_then(Value::as_str) {
        Some(b) if b == boot => None,
        Some(_) => Some(boot),
        None => {
            write_revive_record(record, &boot, &json!({"ok": true, "first_install": true}));
            None
        }
    }
}

/// This boot's id, and the record of the last boot revive.
fn boot_and_record(boot_id: &std::path::Path, record: &std::path::Path) -> (Option<String>, Map<String, Value>) {
    let boot = std::fs::read_to_string(boot_id).ok().map(|b| b.trim().to_string());
    (boot, records::read_json(record))
}

/// Record at `record` that the pinned jobs of `boot` are revived, with the revive's `report`.
pub fn write_revive_record(record: &std::path::Path, boot: &str, report: &Value) {
    let tmp = record.with_extension("tmp");
    let body = json!({"boot": boot, "report": report}).to_string();
    let written = record
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&tmp, body))
        .and_then(|()| std::fs::rename(&tmp, record));
    if let Err(e) = written {
        tracing::warn!("cch: could not record the boot revive: {e}");
    }
}

// --- isolated sessions ---------------------------------------------------------

// --- list ----------------------------------------------------------------------

/// The pool summary as a peer may see it: only its visible sessions, and only those warm.
fn pool_for_peer(mut held: Value) -> Value {
    let sessions = held.get_mut("sessions").map(Value::take).and_then(|v| match v {
        Value::Array(rows) => Some(rows),
        _ => None,
    });
    let shown = privacy::visible_rows(sessions.unwrap_or_default(), true);
    let names: Vec<Value> = shown.iter().filter_map(|r| r.get("session_id").cloned()).collect();
    if let Some(map) = held.as_object_mut() {
        if let Some(Value::Array(warm)) = map.get_mut("warm") {
            warm.retain(|s| names.contains(s));
        }
        map.insert("sessions".into(), Value::Array(shown));
    }
    held
}

// --- the verbs ---------------------------------------------------------------

/// The keys a verb's arguments carry that lifecycle does not take.
const NOT_LIFECYCLE: [&str; 4] = ["pid", "session_id", "keep", "confirm"];

/// The session `session_id` names, None for the caller's own, which it may name too.
fn named(args: &Value, who: &Who) -> Result<Option<String>, ResolveError> {
    Ok(session_ref(args)?.filter(|s| who.session.as_ref() != Some(s)))
}

/// A session as a read verb sees it.
struct Viewed {
    uuid: String,
    path: Option<std::path::PathBuf>,
    target: Option<Target>,
}

impl Viewed {
    fn session<'a>(&'a self, home: &'a ClaudeHome) -> work::Session<'a> {
        work::Session {
            home,
            uuid: &self.uuid,
            transcript: self.path.as_deref(),
            job: self.target.as_ref().and_then(|t| t.job.as_deref()),
            pid: self.target.as_ref().map(|t| t.pid),
        }
    }
}

/// The verb table over its effects.
pub struct App<B> {
    pub backend: B,
    usage: catalogue::Usage,
    renewal: tokio::sync::Mutex<Option<account::Renewal>>,
}

impl<B: Backend> App<B> {
    pub fn new(backend: B) -> Self {
        Self { backend, usage: catalogue::Usage::default(), renewal: Default::default() }
    }

    /// Run one verb for `who`.
    pub async fn handle(&self, verb: &str, args: &Value, who: &Who) -> Result<Value, VerbError> {
        let out = match verb {
            "platform" => {
                let options = start_params();
                let names: Vec<&str> = options.as_array().into_iter().flatten().filter_map(|p| p["name"].as_str()).collect();
                Ok(contract::platform(PLATFORM, NAME, &OPTIONAL_VERBS, &names))
            }
            "models" => Ok(json!({"ok": true, "models": catalogue::models()})),
            "allowance" => Ok(json!({"ok": true, "allowance": [self.usage.read(self.backend.paths()).await]})),
            "resolve" => self.resolve(args).await,
            "find" => self.find(args).await,
            "status" => self.status(args, who).await,
            "list" => Ok(self.list(args, who.peer.as_deref()).await),
            "send" => self.send(args, who).await,
            "interrupt" => self.interrupt(args, who).await,
            "start" => self.start(args, who).await,
            "stop" => self.stop(args, who).await,
            "resume" => self.resume(args, who).await,
            "set" => self.set(args, who).await,
            "compact" => self.compact(args, who).await,
            "mode" => self.mode(args, who).await,
            "remote_control" => self.remote_control(args, who).await,
            "mcp" => {
                let op =
                    Op::Mcp { action: text_or_empty(args.get("action")), server: text_or_empty(args.get("server")) };
                self.control(args, who, op).await
            }
            "link" => self.control(args, who, Op::Link).await,
            "adopt" => self.adopt(args, who).await,
            "revive_pinned" => Ok(self.revive_pinned().await),
            "revive_report" => Ok(self.revive_report().await),
            "pending" => Ok(self.pending().await),
            "probe" => Ok(self.probe(args, who).await),
            "live_session_ids" => Ok(self.live_session_ids().await),
            "private" => Ok(self.private(args).await),
            "read" => self.read(args, who).await,
            "plan" => self.plan(args, who).await,
            "work" => self.work(args, who).await,
            "work_output" => self.work_output(args, who).await,
            "account" if who.plugin.is_none() => Ok(contract::refusal("account answers only a plugin")),
            "account" => Ok(self.account().await),
            "sign_in" => Ok(self.sign_in(opt_text(args.get("code"))).await.unwrap_or_else(contract::refusal)),
            "plan_answer" | "work_stop" | "take_back" | "default_model" if who.plugin.as_deref() != Some("houston") => {
                Ok(contract::refusal(format!("{verb} answers only the plugin houston")))
            }
            "plan_answer" => self.plan_answer(args, who).await,
            "plan_mode" => self.plan_mode(args, who).await,
            "work_stop" => self.work_stop(args, who).await,
            "take_back" => self.take_back(args, who).await,
            "default_model" => Ok(self.default_model(args).await),
            "caller_of_token" => {
                Ok(self.backend.isolated().caller_answer(args.get("token").unwrap_or(&Value::Null)).await)
            }
            "pool_claim" => self.pool(PoolOp::Claim(text_or_empty(args.get("cwd")))).await,
            "pool_seed" => self.pool(PoolOp::Seed).await,
            "pool_remove" => self.pool(PoolOp::Remove { apply: truthy(args.get("apply")) }).await,
            "daemon_status" | "daemon_ensure" | "daemon_hold" | "daemon_release" => {
                Ok(self.backend.daemon(verb, args).await)
            }
            other => return Err(VerbError::value(format!("{TOOL} has no verb {other}"))),
        };
        guarded(verb, who, out)
    }

    async fn account(&self) -> Value {
        let paths = self.backend.paths();
        let login = account::sign_in(&paths.claude_bin, &paths.home.root).await;
        let (model, effort) = settings_guard::default(&paths.home.settings()).await;
        json!({
            "ok": true, "service": "claude", "signed_in": login.signed_in, "expires_at": login.expires_at, "detail": login.detail,
            "default_model": model, "default_effort": effort, "can_set_default": true, "credit": null, "engine": null,
        })
    }

    async fn sign_in(&self, code: Option<String>) -> Result<Value, String> {
        let paths = self.backend.paths();
        let mut renewal = self.renewal.lock().await;
        let Some(code) = code else {
            *renewal = None;
            let (new, page) = account::Renewal::begin(&paths.claude_bin, &paths.home, paths.service_dir.join("sign-in")).await?;
            *renewal = Some(new);
            return Ok(json!({
                "ok": true, "url": page,
                "next": "Give Tony `url`. He approves it in his own browser, and the page then shows him a code. Call sign_in again on this node with that `code`.",
            }));
        };
        let under_way = renewal.take().ok_or("no sign-in is under way here: start one without `code`")?;
        under_way.finish(&paths.home, code.trim()).await?;
        let login = account::sign_in(&paths.claude_bin, &paths.home.root).await;
        Ok(json!({"ok": login.signed_in == Some(true), "signed_in": login.signed_in, "expires_at": login.expires_at, "detail": login.detail}))
    }

    async fn default_model(&self, args: &Value) -> Value {
        let (model, effort) = (text_or_empty(args.get("model")), opt_text(args.get("effort")));
        let models = catalogue::models();
        let Some(found) = models.iter().find(|m| m.id == model) else {
            let known: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
            return contract::refusal(format!("Claude Code has no model {model:?} here; it offers {}", known.join(", ")));
        };
        if effort.as_ref().is_some_and(|e| !found.efforts.contains(e)) {
            return contract::refusal(format!("{} takes the efforts {}", found.label, found.efforts.join(", ")));
        }
        let settings = self.backend.home().settings();
        if let Err(e) = settings_guard::set_default(&settings, &model, effort.as_deref()).await {
            return contract::refusal(format!("could not save the default: {e}"));
        }
        let (model, effort) = settings_guard::default(&settings).await;
        json!({"ok": true, "default_model": model, "default_effort": effort})
    }

    async fn control(&self, args: &Value, who: &Who, op: Op) -> Result<Value, Failure> {
        Ok(self.backend.control(op, named(args, who)?, who.session.clone()).await?)
    }

    /// The live REPL pid of the caller's own session.
    async fn own_pid(&self, who: &Who) -> Result<u32, Failure> {
        Ok(self.backend.resolve(None, who.session.clone()).await?.pid)
    }

    /// Switch Remote Control, and record the switch on the job's lineage record, so a resume or a
    /// relaunch comes back the same way. The record is written first: turning off drops the bridge,
    /// and the dropped-bridge watcher puts back whatever the record says at that moment.
    async fn remote_control(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let (on, name) = (flag(args, "on", false), opt_text(args.get("name")));
        let target = self.control(args, who, Op::Link).await?;
        let Some(id) = opt_text(target.get("session_id")) else {
            return self.control(args, who, Op::RemoteControl { on, name }).await;
        };
        let (paths, sid) = (self.backend.paths().clone(), id.clone());
        let had = blocking(move || lifecycle::read_lineage(&paths, &sid)).await;
        let had = had.and_then(|rec| rec.get("remote_control").cloned()).unwrap_or_default();
        self.record_switch(&id, on, name.clone()).await;
        let out = self.control(args, who, Op::RemoteControl { on, name }).await;
        if !out.as_ref().is_ok_and(|out| truthy(out.get("ok"))) {
            self.record_switch(&id, truthy(Some(&had)), opt_text(Some(&had))).await;
        }
        out
    }

    async fn record_switch(&self, id: &str, on: bool, name: Option<String>) {
        let (paths, id) = (self.backend.paths().clone(), id.to_string());
        if let Err(e) = blocking(move || lifecycle::record_remote_control(&paths, &id, on, name.as_deref())).await {
            tracing::warn!("cch: could not record the Remote Control switch: {e}");
        }
    }

    /// The isolated session that `session_id` or `ref` names, if any.
    async fn isolated(&self, args: &Value) -> Result<Option<Record>, Failure> {
        Ok(match session_ref(args)? {
            Some(reference) => self.backend.isolated().find(&reference).await,
            None => None,
        })
    }

    /// `args` as lifecycle takes them, the session as `session_id`.
    fn lifecycle_args(args: &Value) -> Result<Map<String, Value>, Failure> {
        let mut out = args.as_object().cloned().unwrap_or_default();
        NOT_LIFECYCLE.iter().for_each(|k| drop(out.remove(*k)));
        if let Some(sid) = session_ref(args)? {
            out.insert("session_id".into(), json!(sid));
        }
        Ok(out)
    }

    async fn resolve(&self, args: &Value) -> Result<Value, Failure> {
        let pid = pid_int(args);
        let who = match self.backend.describe_caller(pid.and_then(|p| u32::try_from(p).ok())).await {
            Ok(who) => who,
            Err(LaneError::Resolve(e)) => {
                let mode = self.backend.mode_of(pid).await;
                return Ok(json!({"ok": true, "mine": false, "error": e.to_string(), "mode": mode.as_wire()}));
            }
            Err(e) => return Err(e.into()),
        };
        let at = who.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok()).unwrap_or_default();
        let home = self.backend.home().clone();
        let cwd = transcript::session_and_cwd_for(&home, at).await.1;
        let (name, proc_start) = blocking(move || {
            let name = records::job_of_pid(&home, at).and_then(|j| job_name(&home, &j));
            (name, procfs::start_ticks(at))
        })
        .await;
        let lane = who.get("hosting").cloned().unwrap_or(Value::Null);
        let hosting = match lane.as_str() {
            Some("tmux") => json!("terminal"),
            Some("daemon") => json!("background"),
            _ => lane.clone(),
        };
        // The gateway copies `kind` into the door claim.
        let kind = awm_plugin_sdk::holders::kind_of(hosting.as_str());
        let mode = self.backend.mode_of(pid).await;
        Ok(with_ids(json!({
            "ok": true,
            "mine": true,
            "name": name.map_or_else(|| who.get("session").cloned().unwrap_or(Value::Null), Value::from),
            "session_id": who.get("session_id"),
            "pid": at,
            "lane": lane,
            "hosting": hosting,
            "kind": kind,
            "pane": who.get("pane"),
            "proc_start": proc_start,
            "cwd": cwd,
            "mode": mode.as_wire(),
        })))
    }

    async fn find(&self, args: &Value) -> Result<Value, Failure> {
        let name = text_or_empty(args.get("name"));
        let mut sessions: Vec<Value> = self.backend.named(&name).await.iter().map(row).collect();
        sessions.extend(self.backend.isolated().named(&name).await);
        Ok(json!({"ok": true, "sessions": sessions}))
    }

    async fn status(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        if let Some(rec) = self.isolated(args).await? {
            return Ok(self.backend.isolated().status_answer(&rec).await);
        }
        let t = self.backend.resolve(named(args, who)?, who.session.clone()).await?;
        let home = self.backend.home();
        let (state, cwd) = if t.alive {
            let status = watcher::read_status(home, t.pid).await.map(|(s, _)| s);
            (status.unwrap_or_else(|| "unknown".into()), transcript::session_and_cwd_for(home, t.pid).await.1)
        } else {
            ("stopped".into(), None)
        };
        let mut out = json!({"ok": true});
        if let (Some(o), Value::Object(r)) = (out.as_object_mut(), row(&t)) {
            o.extend(r);
            o.insert("state".into(), json!(state));
            o.insert("cwd".into(), json!(cwd));
        }
        Ok(out)
    }

    /// The session `args` name, as a caller on this node or another may see it: its R9 id,
    /// Claude's own id, and the live target when it runs.
    async fn viewed(&self, args: &Value, who: &Who) -> Result<Result<Viewed, Value>, Failure> {
        let Some(sid) = session_ref(args)? else { return Ok(Err(contract::refusal("a session_id is needed"))) };
        if who.peer.is_some() {
            if let Some(reason) = self.backend.caller_refusal(who.peer.clone()).await {
                return Ok(Err(contract::refusal(reason)));
            }
            // `list` keeps these rows from a peer, so their words stay here too.
            if self.private(&json!({"session_id": sid})).await.get("private") != Some(&json!(false)) {
                return Ok(Err(contract::refusal("no such session here for another node")));
            }
        }
        let uuid = SessionId::parse(&sid).map_err(|e| ResolveError(e.to_string()))?.harness_native();
        let home = self.backend.home();
        let found = self.backend.resolve(named(args, who)?, who.session.clone()).await;
        let path = transcript::path_for(home, &uuid).await;
        if found.is_err() && path.is_none() {
            return Err(found.map(drop).unwrap_err().into());
        }
        Ok(Ok(Viewed { uuid, path, target: found.ok().filter(|t| t.alive) }))
    }

    async fn read(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let request = match read::Request::parse(args) {
            Ok(request) => request,
            Err(why) => return Ok(contract::refusal(why)),
        };
        let agent = opt_text(args.get("agent"));
        if agent.as_deref().is_some_and(|a| !work::is_safe_id(a)) {
            return Ok(contract::refusal("no such subagent"));
        }
        let v = match self.viewed(args, who).await? {
            Ok(v) => v,
            Err(refusal) => return Ok(refusal),
        };
        let subject = read::Subject { uuid: v.uuid, pid: v.target.as_ref().map(|t| t.pid), job: v.target.and_then(|t| t.job), agent };
        Ok(read::serve(self.backend.home(), subject, request).await)
    }

    async fn plan(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let v = match self.viewed(args, who).await? {
            Ok(v) => v,
            Err(refusal) => return Ok(refusal),
        };
        let Some(path) = v.path else { return Ok(awm_plan::answer(Default::default(), None)) };
        let held = match &v.target {
            Some(t) => watcher::read_status(self.backend.home(), t.pid).await.is_none_or(|(s, _)| s == "waiting"),
            None => false,
        };
        let (home, uuid) = (self.backend.home().clone(), v.uuid);
        let seen = blocking(move || plan::look(&home, &uuid, &path, held)).await.map_err(Failure::refused)?;
        Ok(awm_plan::answer(seen.mode, seen.doc.as_ref()))
    }

    async fn plan_answer(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let (version, reason) = (text_or_empty(args.get("version")), text_or_empty(args.get("reason")));
        let op = Op::PlanAnswer { version, approve: bool_lenient(args.get("approve"), false), reason };
        if let Err(refusal) = self.viewed(args, who).await? {
            return Ok(refusal);
        }
        self.control(args, who, op).await
    }

    async fn take_back(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        if let Err(refusal) = self.viewed(args, who).await? {
            return Ok(refusal);
        }
        self.control(args, who, Op::TakeBack).await
    }

    async fn plan_mode(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let on = bool_lenient(args.get("on"), false);
        if let Some(no) = awm_plan::switch_refusal(who.plugin.as_deref() == Some("houston"), named(args, who)?.is_none(), on) {
            return Ok(no);
        }
        if session_ref(args)?.is_some() {
            if let Err(refusal) = self.viewed(args, who).await? {
                return Ok(refusal);
            }
        }
        self.control(args, who, Op::PlanMode(on)).await
    }

    async fn work(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let v = match self.viewed(args, who).await? {
            Ok(v) => v,
            Err(refusal) => return Ok(refusal),
        };
        let home = self.backend.home().clone();
        Ok(blocking(move || work::answer(&v.session(&home))).await)
    }

    async fn work_output(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let v = match self.viewed(args, who).await? {
            Ok(v) => v,
            Err(refusal) => return Ok(refusal),
        };
        let after = opt_text(args.get("after")).and_then(|a| a.parse::<u64>().ok());
        let wait = Duration::from_secs(int_lenient(args.get("wait_s"), 0).clamp(0, 25) as u64);
        let home = self.backend.home();
        Ok(work::output(&v.session(home), &text_or_empty(args.get("id")), after, wait).await)
    }

    async fn work_stop(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let v = match self.viewed(args, who).await? {
            Ok(v) => v,
            Err(refusal) => return Ok(refusal),
        };
        let home = self.backend.home();
        Ok(work::stop(&v.session(home), &text_or_empty(args.get("id"))).await)
    }

    async fn send(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        if let Some(rec) = self.isolated(args).await? {
            let (text, submit) = (text_or_empty(args.get("text")), flag(args, "submit", true));
            return self.backend.isolated().send(&rec, &text, submit).await.map_err(Failure::refused);
        }
        let text = match args.get("text") {
            Some(Value::String(s)) => s.clone(),
            other => text_or_empty(other),
        };
        let confirm = flag(args, "confirm", false);
        if let Some(job) = named(args, who)? {
            return Ok(self.backend.control(Op::Message { text, confirm }, Some(job), who.session.clone()).await?);
        }
        let req = SendRequest {
            enter: flag(args, "submit", true),
            delay_ms: delay_ms(args),
            confirm,
            followup: args.get("followup").and_then(Value::as_str).map(str::to_string),
            ..SendRequest::new(&text, Some(self.own_pid(who).await?))
        };
        Ok(self.backend.send(req).await?)
    }

    async fn interrupt(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        if let Some(rec) = self.isolated(args).await? {
            return self.backend.isolated().interrupt(&rec).await.map_err(Failure::refused);
        }
        self.control(args, who, Op::Interrupt).await
    }

    async fn start(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        if flag(args, "isolated", false) {
            return Ok(self.start_isolated(args, who).await);
        }
        let fwd = Value::Object(Self::lifecycle_args(args)?);
        Ok(with_ids(self.backend.lifecycle(Life::Start, fwd, who.clone()).await))
    }

    /// Start an isolated session (fleet.md R109). It runs in no daemon and has no job.
    async fn start_isolated(&self, args: &Value, who: &Who) -> Value {
        let refusal = match self.backend.station_refusal().await {
            Some(reason) => Some(reason),
            None => self.backend.caller_refusal(who.peer.clone()).await,
        };
        if let Some(reason) = refusal {
            return json!({"ok": false, "reason": reason});
        }
        let spec = match lifecycle::parse(args) {
            Ok(spec) => spec,
            Err(r) => return r.answer(),
        };
        let (project, scope) = match lifecycle::isolated_scope(&spec) {
            Ok(both) => both,
            Err(r) => return r.answer(),
        };
        let req = StartRequest {
            project: Some(project),
            scope: Some(scope),
            name: spec.name.clone(),
            prompt: spec.prompt.clone().unwrap_or_default(),
            model: Some(spec.model.clone()),
            effort: Some(spec.effort.clone()),
        };
        let node = self.backend.node_name();
        let resolve = |project, scope| self.backend.resolve_worktree(project, scope);
        let out = self.backend.isolated().start_isolated(&req, None, &node, resolve).await;
        out
    }

    async fn stop(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        if let Some(rec) = self.isolated(args).await? {
            // The container goes either way. The transcript stays, so a retired isolated session
            // is still resumable (sessions.md R10).
            return self.backend.isolated().stop_answer(&rec).await.map_err(Failure::refused);
        }
        let (job, caller) = (named(args, who)?, who.session.clone());
        let confirm = flag(args, "confirm", false);
        let t = self.backend.resolve(job.clone(), caller.clone()).await.ok();
        let started = match t.as_ref().filter(|t| !t.is_self).and_then(Target::canonical) {
            Some(id) => {
                let paths = self.backend.paths().clone();
                let probe = id.clone();
                blocking(move || lifecycle::read_lineage(&paths, &probe).is_some_and(|r| !r.is_empty())).await.then_some(id)
            }
            None => None,
        };
        let mut out = if !flag(args, "keep", false) {
            self.backend.control(Op::Stop { confirm, keep: false }, job, caller).await?
        } else if let Some(id) = started {
            self.backend.lifecycle(Life::Stop, json!({"session_id": id}), who.clone()).await
        } else {
            self.backend.control(Op::Stop { confirm, keep: true }, job, caller).await?
        };
        // reflection wakes the sessions that wait on this one by its id (sessions.md R51).
        if let Some(sid) = t.and_then(|t| t.session_id).filter(|s| !s.is_empty()) {
            if out.is_object() && out.get("session_id").is_none() {
                out["session_id"] = json!(r9(&sid));
            }
        }
        Ok(out)
    }

    async fn resume(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        if let Some(rec) = self.isolated(args).await? {
            let prompt = text_or_empty(args.get("prompt"));
            return self.backend.isolated().resume_answer(&rec, &prompt).await.map_err(Failure::refused);
        }
        let mut fwd = Self::lifecycle_args(args)?;
        fwd.remove("adopt_lineage");
        if let (true, Some(sid)) = (flag(args, "adopt_lineage", false), opt_text(fwd.get("session_id"))) {
            let paths = self.backend.paths().clone();
            let error = blocking(move || match SessionId::parse(&sid).ok().and_then(|id| lifecycle::job_of_session(&paths, &id)) {
                Some(_) => lifecycle::ensure_lineage(&paths, &sid, "wait", &Map::new()),
                None => Some(format!("no job holds session {sid}")),
            })
            .await;
            if let Some(error) = error {
                return Ok(json!({"ok": false, "reason": error}));
            }
        }
        let mut out = self.backend.lifecycle(Life::Resume, Value::Object(fwd), who.clone()).await;
        let taken = out.as_object_mut().and_then(|o| o.remove("prompt_taken"));
        let (text, job) = (text_or_empty(args.get("prompt")), opt_text(out.get("session_id")));
        if taken == Some(json!(false)) && !text.trim().is_empty() {
            let said = self.backend.control(Op::WakeMessage { text }, job, who.session.clone()).await?;
            if !truthy(said.get("ok")) {
                return Ok(said);
            }
        }
        Ok(out)
    }

    async fn adopt(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let fwd = Value::Object(Self::lifecycle_args(args)?);
        Ok(self.backend.lifecycle(Life::Adopt, fwd, who.clone()).await)
    }

    async fn set(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        if self.isolated(args).await?.is_some() {
            return Ok(crate::isolated::set_refusal());
        }
        let job = named(args, who)?;
        let asked: Vec<(&str, String)> = ["model", "effort", "name", "cwd"]
            .into_iter()
            .filter(|k| truthy(args.get(*k)))
            .map(|k| (k, text_or_empty(args.get(k))))
            .collect();
        if asked.is_empty() {
            return Ok(json!({"ok": false, "error": "set needs one of model, effort, name or cwd"}));
        }
        let brief = text_or_empty(args.get("brief"));
        let mut applied = Map::new();
        for (key, value) in &asked {
            let op = match *key {
                "model" => Op::Model(value.clone()),
                "effort" => Op::Effort(value.clone()),
                "name" => Op::Rename(value.clone()),
                _ => Op::Cd { path: value.clone(), brief: brief.clone() },
            };
            applied.insert((*key).into(), self.backend.control(op, job.clone(), who.session.clone()).await?);
        }
        if let [(only, _)] = asked.as_slice() {
            let mut out = applied[*only].clone();
            if out.is_object() {
                out["applied"] = Value::Object(applied);
            }
            return Ok(out);
        }
        let ok = applied.values().all(|r| truthy(r.get("ok")));
        Ok(json!({"ok": ok, "applied": applied}))
    }

    async fn compact(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        if named(args, who)?.is_some() {
            return Ok(contract::unsupported("cch compacts only the caller's own session"));
        }
        let req = SendRequest {
            delay_ms: delay_ms(args),
            followup: args.get("followup").and_then(Value::as_str).map(str::to_string),
            ..SendRequest::new("/compact", Some(self.own_pid(who).await?))
        };
        Ok(self.backend.send(req).await?)
    }

    async fn mode(&self, args: &Value, who: &Who) -> Result<Value, Failure> {
        let out = self.backend.ensure_bypass(Some(self.own_pid(who).await?), opt_text(args.get("expect_session"))).await?;
        Ok(serde_json::to_value(out).unwrap_or_default())
    }

    /// Resume each pinned job whose process is gone, after a reboot (fleet lane, sessions.md R150).
    pub async fn revive_pinned(&self) -> Value {
        let live = self.backend.live_jobs().await;
        let (mut revived, mut still, mut failed) = (vec![], vec![], vec![]);
        for job in pins::pinned(self.backend.home()).await {
            let (paths, j) = (self.backend.paths().clone(), job.clone());
            let Some(id) = blocking(move || lifecycle::session_of_job(&paths, &j)).await else {
                failed.push(json!({"session_id": null, "error": format!("job {job} has no session on record")}));
                continue;
            };
            if live.contains(&job) {
                still.push(id);
                continue;
            }
            let extra: Map<String, Value> = [("pinned".to_string(), json!(true))].into_iter().collect();
            let (paths, key) = (self.backend.paths().clone(), id.clone());
            if let Some(error) = blocking(move || lifecycle::ensure_lineage(&paths, &key, "revive_pinned", &extra)).await {
                failed.push(json!({"session_id": id, "error": error}));
                continue;
            }
            let out = self.backend.lifecycle(Life::Resume, json!({"session_id": id}), Who::default()).await;
            if truthy(out.get("ok")) {
                revived.push(id);
            } else {
                let why = out.get("reason").filter(|r| truthy(Some(r))).or_else(|| out.get("error"));
                failed.push(json!({"session_id": id, "error": why}));
            }
        }
        json!({"ok": failed.is_empty(), "revived": revived, "live": still, "failed": failed})
    }

    /// Bring back the pinned jobs a host reboot ended, once the daemon is up (fleet.md R139).
    /// `boot_id` is the kernel's boot id, `record` the last boot revive. Only a revive that ends
    /// `ok` records its boot, so a pass the process died in runs again on the next start.
    pub async fn revive_after_boot(&self, boot_id: &std::path::Path, record: &std::path::Path) {
        let (id, rec) = (boot_id.to_path_buf(), record.to_path_buf());
        let Some(boot) = blocking(move || revive_due(&id, &rec)).await else { return };
        for _ in 0..REVIVE_TRIES {
            if let Err(e) = self.backend.ensure_daemon("revived").await {
                tracing::info!("cch: waiting for the daemon to revive pinned jobs: {e}");
                tokio::time::sleep(REVIVE_WAIT).await;
                continue;
            }
            let out = self.revive_pinned().await;
            tracing::info!(
                "cch: after the reboot, revived {}, still live {}, failed {}",
                out["revived"],
                out["live"],
                out["failed"]
            );
            if out["ok"] == true {
                let rec = record.to_path_buf();
                blocking(move || write_revive_record(&rec, &boot, &out)).await;
                return;
            }
            tokio::time::sleep(REVIVE_WAIT).await;
        }
        tracing::error!("cch: pinned jobs not all revived after the reboot");
    }

    /// The last boot revive's report, and whether it is this boot's.
    async fn revive_report(&self) -> Value {
        let record = self.backend.paths().cx_state.join(REVIVE_RECORD);
        blocking(move || {
            let (boot, rec) = boot_and_record(std::path::Path::new(BOOT_ID), &record);
            let this_boot = boot.is_some() && rec.get("boot").and_then(Value::as_str) == boot.as_deref();
            json!({"ok": true, "this_boot": this_boot, "report": rec.get("report")})
        })
        .await
    }

    async fn pool(&self, op: PoolOp) -> Result<Value, Failure> {
        self.backend.pool(op).await.map_err(Failure::Caller)
    }

    async fn pending(&self) -> Value {
        let now = watcher::now_ms();
        let rows: Vec<Value> = self
            .backend
            .pending()
            .await
            .into_iter()
            .map(|p| {
                json!({
                    "session": p.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| p.session_id.clone()),
                    "session_id": if p.session_id.is_empty() { String::new() } else { r9(&p.session_id) },
                    "pid": p.repl_pid,
                    "hosting": p.hosting,
                    "command": p.text,
                    "resume": p.followup,
                    "ticket": p.ticket,
                    "waiting_for_s": (now - p.injected_at_ms).max(0) / 1000,
                    "holds": p.holds,
                    "nudges": p.nudges,
                    "last_outcome": p.last_outcome,
                    "phase": p.phase,
                    "reissues": p.reissues,
                    "state": "pending",
                })
            })
            .collect();
        json!({"ok": true, "pending": rows})
    }

    /// Every session on this node, the warm pool and the daemon. A caller on `peer` sees no row a
    /// private mark covers, in the sessions, the pool or the isolated rows, and no `transcript` paths.
    pub async fn list(&self, args: &Value, peer: Option<&str>) -> Value {
        if let Some(reason) = self.backend.caller_refusal(peer.map(str::to_string)).await {
            return json!({"ok": false, "reason": reason});
        }
        let (project, scope) = (opt_text(args.get("project")), opt_text(args.get("scope")));
        let mut rows = self.backend.collect(project.clone(), scope.clone()).await;
        let held = self.backend.pool(PoolOp::Status).await.unwrap_or_else(|e| json!({"error": e}));
        let iso = self.backend.isolated().list_rows(project.as_deref(), scope.as_deref(), flag(args, "include_stopped", false)).await;
        let peer = peer.is_some();
        let (sessions, held) = blocking(move || {
            let held = if peer { pool_for_peer(held) } else { held };
            if peer {
                rows.retain(|r| r.get("private") != Some(&json!(true)));
            }
            rows.extend(iso);
            let mut sessions = privacy::visible_rows(rows, peer);
            if peer {
                sessions.iter_mut().filter_map(Value::as_object_mut).for_each(|r| drop(r.remove("transcript")));
            }
            (sessions, held)
        })
        .await;
        let pid = held.get("daemon_pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok());
        let home = self.backend.home().clone();
        let daemon = blocking(move || daemonlog::summary(pid, &daemonlog::read_tail(&home, daemonlog::TAIL_BYTES))).await;
        json!({"sessions": sessions, "pool": held, "daemon": daemon})
    }

    async fn probe(&self, args: &Value, who: &Who) -> Value {
        if let Some(reason) = self.backend.caller_refusal(who.peer.clone()).await {
            return json!({"ok": false, "reason": reason});
        }
        let node = text_or_empty(args.get("node")).trim().to_string();
        if node.is_empty() {
            return json!({"ok": false, "reason": "probe needs a node"});
        }
        let here = self.backend.node_name();
        let local = || async { Ok(self.list(&json!({}), None).await) };
        probe(&node, &here, local, |call| self.backend.call_peer(call)).await
    }

    async fn private(&self, args: &Value) -> Value {
        let Some(id) = opt_text(args.get("session_id")).and_then(|s| SessionId::parse(&s).ok()) else {
            return json!({"ok": false, "reason": "private needs a canonical session_id"});
        };
        let canonical = json!(id.canonical());
        let named = |r: &&Value| r.get("session_id") == Some(&canonical);
        let rows = self.backend.collect(None, None).await;
        if let Some(row) = rows.iter().find(named) {
            return json!({"ok": true, "private": row.get("private") == Some(&json!(true))});
        }
        let iso = self.backend.isolated().list_rows(None, None, true).await;
        if let Some(row) = iso.iter().find(named) {
            return json!({"ok": true, "private": privacy::visible_rows(vec![row.clone()], true).is_empty()});
        }
        let paths = self.backend.paths().clone();
        let private = blocking(move || {
            let found: Vec<_> = lifecycle::session_transcripts(&paths, id.job_dir(), Some(&id.harness_native()))
                .into_iter()
                .filter(|t| t.is_file())
                .collect();
            found.is_empty() || found.iter().any(|t| privacy::transcript_entered(t))
        })
        .await;
        json!({"ok": true, "private": private})
    }

    async fn live_session_ids(&self) -> Value {
        let home = self.backend.home().clone();
        match blocking(move || live::live_session_ids(&home)).await {
            Ok(ids) => json!({"ok": true, "session_ids": ids}),
            Err(e) => {
                tracing::error!("cch: live_session_ids: {e}");
                json!({"ok": false, "reason": format!("unreadable {}: {e}", e.path.display())})
            }
        }
    }
}

/// A scripted [`Backend`] over a temp directory and a fake docker CLI, for the verb tests here
/// and in `tests/`.
pub mod testing {
    use std::collections::{BTreeSet, VecDeque};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use awm_plugin_sdk::config::EdgeList;
    use serde_json::{json, Value};

    use super::*;
    use crate::isolated::{Docker, Isolated};
    use crate::lineage::Mode;
    use crate::paths::Paths;
    use crate::permission_mode::ModeResult;
    use crate::promises::Pending;
    use crate::tmux::RunOutput;

    pub type Caller = Box<dyn Fn(Option<u32>) -> Result<Value, LaneError> + Send + Sync>;
    pub type Answer = Box<dyn Fn(&Op) -> Value + Send + Sync>;
    pub type LifeAnswer = Box<dyn Fn(Life, &Value) -> Value + Send + Sync>;
    pub type Called = (Op, Option<String>, Option<String>);
    pub type LifeCalled = (Life, Value, Who);

    /// A docker CLI that runs nothing: `inspect` answers from `running`, every other call works.
    #[derive(Clone, Default)]
    pub struct FakeDocker {
        pub running: Arc<Mutex<BTreeSet<String>>>,
        pub calls: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl FakeDocker {
        /// The docker verbs called, in order.
        pub fn verbs(&self) -> Vec<String> {
            self.calls.lock().unwrap().iter().map(|c| c[1].clone()).collect()
        }
    }

    impl Docker for FakeDocker {
        async fn run(&self, argv: Vec<String>, _: Vec<(String, String)>, _: Option<Vec<u8>>, _: Duration) -> std::io::Result<RunOutput> {
            self.calls.lock().unwrap().push(argv.clone());
            let running = self.running.lock().unwrap();
            let stdout = match argv.get(1).map(String::as_str) {
                Some("inspect") if argv.last().is_some_and(|c| running.contains(c)) => "true\n",
                Some("inspect") => "false\n",
                _ => "",
            };
            Ok(RunOutput { success: true, stdout: stdout.into(), stderr: String::new() })
        }
    }

    /// The effects as a test scripts them: who the caller is, what a ref resolves to, what each
    /// verb answers, and a record of every call.
    pub struct Fake {
        pub paths: Paths,
        pub docker: FakeDocker,
        pub iso: Isolated<FakeDocker>,
        pub caller: Caller,
        pub modes: std::collections::HashMap<i64, Mode>,
        pub target: Option<Target>,
        pub missing: bool,
        pub answer: Answer,
        /// Every caller is refused with this, when set.
        pub refusal: Option<String>,
        /// The fleet the peer check reads, when set ([`crate::app::caller_refusal`]).
        pub edges: Option<EdgeList>,
        pub station: Option<String>,
        pub life: LifeAnswer,
        /// What `collect` answers.
        pub rows: Vec<Value>,
        pub pool_status: Value,
        pub live: BTreeSet<String>,
        /// What each `ensure_daemon` answers in turn; Ok once they run out.
        pub daemon_up: Mutex<VecDeque<Result<(), String>>>,
        pub worktree: Result<PathBuf, String>,
        pub ops: Mutex<Vec<Called>>,
        pub sends: Mutex<Vec<SendRequest>>,
        pub principals: Mutex<Vec<Option<String>>>,
        pub lifes: Mutex<Vec<LifeCalled>>,
        pub ensured: Mutex<Vec<&'static str>>,
        pub pools: Mutex<Vec<PoolOp>>,
    }

    impl Fake {
        /// A fake with every file under `root`.
        pub fn under(root: &Path) -> Self {
            let paths = Paths::under(root);
            let docker = FakeDocker::default();
            let iso = Isolated::new(&paths, docker.clone(), 1000, vec![]);
            Self {
                paths,
                docker,
                iso,
                caller: Box::new(|_| Err(ResolveError("no caller".into()).into())),
                modes: std::collections::HashMap::new(),
                target: None,
                missing: false,
                answer: Box::new(|_| json!({"ok": true})),
                refusal: None,
                edges: None,
                station: None,
                life: Box::new(|verb, args| {
                    let mut out = json!({"ok": true, "via": format!("{verb:?}")});
                    if let (Some(o), Some(a)) = (out.as_object_mut(), args.as_object()) {
                        o.extend(a.clone());
                    }
                    out
                }),
                rows: vec![],
                pool_status: json!({"warm": [], "want": 1, "sessions": [], "daemon_pid": null, "loop": "not started"}),
                live: BTreeSet::new(),
                daemon_up: Mutex::default(),
                worktree: Err("no worktree in a test".into()),
                ops: Mutex::default(),
                sends: Mutex::default(),
                principals: Mutex::default(),
                lifes: Mutex::default(),
                ensured: Mutex::default(),
                pools: Mutex::default(),
            }
        }

        /// Write `value` as JSON at `path`, making its parents.
        pub fn write(path: &Path, value: Value) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, value.to_string()).unwrap();
        }

        /// The per-process session record of `pid`.
        pub fn record(&self, pid: u32, record: Value) {
            Self::write(&self.paths.home.session_record(pid), record);
        }

        /// An isolated session's record, running or not.
        pub fn isolated_session(&self, rec: Value, running: bool) {
            let sid = rec["claude_session_id"].as_str().unwrap().to_string();
            Self::write(&crate::isolated::session_dir(&self.paths.isolated.dir, &sid).join("record.json"), rec);
            if running {
                self.docker.running.lock().unwrap().insert(crate::isolated::container_name(&sid));
            }
        }

        pub fn ops(&self) -> Vec<Called> {
            self.ops.lock().unwrap().clone()
        }

        pub fn lifes(&self) -> Vec<LifeCalled> {
            self.lifes.lock().unwrap().clone()
        }
    }

    impl Backend for Fake {
        type Docker = FakeDocker;

        fn paths(&self) -> &Paths {
            &self.paths
        }

        fn isolated(&self) -> &Isolated<FakeDocker> {
            &self.iso
        }

        async fn describe_caller(&self, pid: Option<u32>) -> Result<Value, LaneError> {
            (self.caller)(pid)
        }

        async fn mode_of(&self, pid: Option<i64>) -> Mode {
            pid.and_then(|p| self.modes.get(&p).cloned()).unwrap_or(Mode::Ungated)
        }

        async fn resolve(&self, job: Option<String>, _caller: Option<String>) -> Result<Target, ControlError> {
            self.target.clone().ok_or_else(|| crate::control::UnknownSession { unknown_ref: job.unwrap_or_default() }.into())
        }

        async fn named(&self, name: &str) -> Vec<Target> {
            self.target.clone().into_iter().filter(|t| t.name.as_deref() == Some(name)).collect()
        }

        async fn control(&self, op: Op, job: Option<String>, caller: Option<String>) -> Result<Value, ControlError> {
            self.ops.lock().unwrap().push((op.clone(), job.clone(), caller));
            if self.missing {
                return Err(crate::control::UnknownSession { unknown_ref: job.unwrap_or_default() }.into());
            }
            Ok((self.answer)(&op))
        }

        async fn send(&self, req: SendRequest) -> Result<Value, SendError> {
            self.sends.lock().unwrap().push(req);
            Ok(json!({"ok": true}))
        }

        async fn ensure_bypass(&self, _pid: Option<u32>, _expect: Option<String>) -> Result<ModeResult, LaneError> {
            Err(ResolveError("no screen in a test".into()).into())
        }

        async fn pending(&self) -> Vec<Pending> {
            vec![]
        }

        async fn caller_refusal(&self, peer: Option<String>) -> Option<String> {
            self.principals.lock().unwrap().push(peer.clone());
            if let Some(edges) = &self.edges {
                return crate::app::caller_refusal(peer.as_deref(), || Ok(edges.clone()));
            }
            self.refusal.clone()
        }

        async fn station_refusal(&self) -> Option<String> {
            self.station.clone()
        }

        fn node_name(&self) -> String {
            "deneb".into()
        }

        async fn call_peer(&self, call: PeerCall) -> Result<Value, String> {
            Err(format!("no peer {} in a test", call.node))
        }

        async fn lifecycle(&self, verb: Life, args: Value, who: Who) -> Value {
            let out = (self.life)(verb, &args);
            self.lifes.lock().unwrap().push((verb, args, who));
            out
        }

        async fn resolve_worktree(&self, _project: String, _scope: String) -> Result<PathBuf, String> {
            self.worktree.clone()
        }

        async fn collect(&self, _project: Option<String>, _scope: Option<String>) -> Vec<Value> {
            self.rows.clone()
        }

        async fn live_jobs(&self) -> BTreeSet<String> {
            self.live.clone()
        }

        async fn ensure_daemon(&self, action: &'static str) -> Result<(), String> {
            self.ensured.lock().unwrap().push(action);
            self.daemon_up.lock().unwrap().pop_front().unwrap_or(Ok(()))
        }

        async fn pool(&self, op: PoolOp) -> Result<Value, String> {
            self.pools.lock().unwrap().push(op.clone());
            Ok(match op {
                PoolOp::Status => self.pool_status.clone(),
                PoolOp::Claim(cwd) => json!({"session_id": null, "reason": format!("nothing warm for {cwd}")}),
                PoolOp::Seed => json!({"session_id": null, "refused": "no daemon in a test"}),
                PoolOp::Remove { apply } => if apply { json!({"applied": []}) } else { json!({"plan": []}) },
            })
        }

        async fn daemon(&self, verb: &str, _args: &Value) -> Value {
            json!({"ok": true, "verb": verb})
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use tempfile::TempDir;

    use super::testing::{Answer, Fake};
    use super::*;
    use crate::control::SessionKind;
    use crate::lineage::Mode;

    const SID: &str = "00000000-0000-4000-8000-000000000001";
    const R9: &str = "cc00000000000040008000000000000001";
    const JOB: &str = "abcd1234";
    const JOB_UUID: &str = "abcd1234-0000-4000-8000-000000000000";
    const JOB_SID: &str = "ccabcd1234000040008000000000000000";
    const ISO_SID: &str = "00000000-0000-4000-8000-0000000000aa";

    /// A fake over a temp dir that lives as long as the app.
    struct Box_ {
        _dir: TempDir,
        app: App<Fake>,
    }

    fn rig(adjust: impl FnOnce(Fake) -> Fake) -> Box_ {
        let dir = TempDir::new().unwrap();
        let fake = adjust(Fake::under(dir.path()));
        Box_ { _dir: dir, app: App::new(fake) }
    }

    fn plain() -> Box_ {
        rig(|f| f)
    }

    fn target() -> Target {
        Target {
            pid: 4242,
            kind: SessionKind::Background,
            job: Some(JOB.into()),
            name: Some("me".into()),
            alive: true,
            is_self: false,
            session_id: Some(SID.into()),
        }
    }

    async fn run(app: &App<Fake>, verb: &str, args: Value) -> Value {
        app.handle(verb, &args, &Who::default()).await.unwrap()
    }

    fn sid_of(job: &str) -> String {
        format!("cc{job}000040008000000000000000")
    }

    fn lineage(fake: &Fake, job: &str, record: Value) {
        Fake::write(&fake.paths.lineage_path(&sid_of(job)), record);
    }

    fn held_job(fake: &Fake, job: &str) {
        Fake::write(&fake.paths.home.job_state(job), json!({"sessionId": format!("{job}-0000-4000-8000-000000000000")}));
    }

    /// The dropped-bridge watcher reads the record while the switch is under way, so an off is on
    /// record before `/rc` runs, and a refused one leaves the old label.
    #[tokio::test]
    async fn a_remote_control_off_is_on_record_before_the_bridge_drops() {
        for (ok, after) in [(true, Value::Null), (false, json!("seat-x"))] {
            let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
            let b = rig(|mut f| {
                lineage(&f, JOB, json!({"mode": "worker", "remote_control": "seat-x"}));
                let (paths, seen) = (f.paths.clone(), seen.clone());
                f.answer = Box::new(move |op| {
                    if matches!(op, Op::RemoteControl { .. }) {
                        *seen.lock().unwrap() = Some(lifecycle::read_lineage(&paths, JOB_SID).unwrap()["remote_control"].clone());
                        return json!({"ok": ok, "session_id": JOB_SID});
                    }
                    json!({"ok": true, "session_id": JOB_SID})
                });
                f
            });
            run(&b.app, "remote_control", json!({"on": false, "session_id": JOB_SID})).await;
            assert_eq!(*seen.lock().unwrap(), Some(Value::Null), "ok={ok}");
            assert_eq!(lifecycle::read_lineage(&b.app.backend.paths, JOB_SID).unwrap()["remote_control"], after, "ok={ok}");
        }
    }

    // --- tests/test_cch_hub.py ---

    #[tokio::test]
    async fn test_stop_with_keep_keeps_the_job_and_stops_the_caller_later() {
        let answer: Answer = Box::new(|_| json!({"ok": true, "stopping": true}));
        let b = rig(|f| Fake { target: Some(Target { is_self: true, ..target() }), answer, ..f });
        let me = Who { session: Some(JOB_SID.into()), ..Who::default() };
        let out = b.app.handle("stop", &json!({"session_id": JOB_SID, "confirm": true, "keep": true}), &me).await.unwrap();
        assert_eq!(out["stopping"], true);
        assert_eq!(b.app.backend.ops(), [(Op::Stop { confirm: true, keep: true }, None, Some(JOB_SID.to_string()))]);
        assert!(b.app.backend.lifes().is_empty());
    }

    #[tokio::test]
    async fn test_stop_removes_the_job_by_default_and_names_the_session() {
        let sid = "00000000-0000-4000-8000-000000000002";
        let b = rig(|f| Fake { target: Some(Target { session_id: Some(sid.into()), ..target() }), ..f });
        let out = run(&b.app, "stop", json!({"session_id": JOB_SID})).await;
        assert_eq!(b.app.backend.ops(), [(Op::Stop { confirm: false, keep: false }, Some(JOB_SID.to_string()), None)]);
        assert_eq!(out["session_id"], "cc00000000000040008000000000000002");
    }

    #[tokio::test]
    async fn test_resume_can_adopt_a_job_with_no_lineage() {
        let b = plain();
        Fake::write(&b.app.backend.paths.home.job_state(JOB), json!({"sessionId": JOB_UUID}));
        let out = run(&b.app, "resume", json!({"session_id": JOB_SID, "adopt_lineage": true})).await;
        assert!(out["ok"] == true && out.get("adopt_lineage").is_none(), "{out}");
        let written: Value =
            serde_json::from_slice(&std::fs::read(b.app.backend.paths.lineage_path(JOB_SID)).unwrap()).unwrap();
        assert_eq!((&written["origin"], &written["mode"]), (&json!("wait"), &json!("worker")));
        assert_eq!(b.app.backend.lifes(), [(Life::Resume, json!({"session_id": JOB_SID}), Who::default())]);
    }

    #[tokio::test]
    async fn a_resume_types_the_prompt_that_the_respawn_could_not_take() {
        for (taken, ops) in [(json!({"prompt_taken": false}), vec![(Op::WakeMessage { text: "carry on".into() }, Some(JOB_SID.to_string()), None)]), (json!({}), vec![])] {
            let b = rig(|f| Fake {
                life: Box::new(move |_, _| {
                    let mut out = json!({"ok": true, "session_id": JOB_SID});
                    out.as_object_mut().unwrap().extend(taken.as_object().unwrap().clone());
                    out
                }),
                ..f
            });
            let out = run(&b.app, "resume", json!({"session_id": JOB_SID, "prompt": "carry on"})).await;
            assert!(out["ok"] == true && out.get("prompt_taken").is_none(), "{out}");
            assert_eq!(b.app.backend.ops(), ops);
        }
    }

    #[tokio::test]
    async fn test_revive_pinned_resumes_every_dead_pinned_job() {
        let b = rig(|f| Fake { live: BTreeSet::from(["aaaa1111".to_string()]), ..f });
        let fake = &b.app.backend;
        Fake::write(&fake.paths.home.pins(), json!(["aaaa1111", "bbbb2222", "cccc3333"]));
        for (job, name) in [("aaaa1111", "seat:discord/x/y"), ("bbbb2222", "seat:slack/dm/tester"), ("cccc3333", "a worker")] {
            held_job(fake, job);
            lineage(fake, job, json!({"session_id": sid_of(job), "mode": "worker", "name": name}));
        }
        let out = run(&b.app, "revive_pinned", json!({})).await;
        let dead = [sid_of("bbbb2222"), sid_of("cccc3333")];
        assert_eq!((&out["revived"], &out["live"], &out["failed"]), (&json!(dead), &json!([sid_of("aaaa1111")]), &json!([])));
        assert_eq!(fake.lifes(), dead.map(|id| (Life::Resume, json!({"session_id": id}), Who::default())));
    }

    #[tokio::test]
    async fn test_resolve_reports_the_mode_for_the_gateways_gate() {
        let b = rig(|f| Fake {
            modes: HashMap::from([(77, Mode::Declared("reader".into()))]),
            caller: Box::new(|_| Err(ResolveError("not a session".into()).into())),
            ..f
        });
        let out = run(&b.app, "resolve", json!({"pid": 77})).await;
        assert_eq!((&out["mine"], &out["mode"]), (&json!(false), &json!("reader")));
    }

    #[tokio::test]
    async fn test_resolve_gives_the_kind_a_door_claim_carries() {
        for (lane, kind) in [("daemon", "bg"), ("tmux", "interactive")] {
            let b = rig(|f| Fake { caller: Box::new(move |_| Ok(json!({"hosting": lane, "session_id": SID, "pid": 77}))), ..f });
            let out = run(&b.app, "resolve", json!({"pid": 77})).await;
            assert_eq!(out["kind"], json!(kind), "{lane}");
        }
    }

    // --- the lifecycle verbs and the pool --------------------------------------

    #[tokio::test]
    async fn start_hands_lifecycle_the_ref_and_the_caller_and_gives_the_r9_id() {
        let b = rig(|f| Fake { life: Box::new(|_, _| json!({"ok": true, "session_id": SID})), ..f });
        let args = json!({"project": "p", "scope": "s", "pid": 31, "keep": true, "confirm": true, "model": "m"});
        let who = Who { session: Some(JOB_SID.into()), peer: Some("altair".into()), ..Who::default() };
        let out = b.app.handle("start", &args, &who).await.unwrap();
        assert_eq!((&out["session_id"], &out["claude_session_id"]), (&json!(R9), &json!(SID)));
        let want = json!({"project": "p", "scope": "s", "model": "m"});
        assert_eq!(b.app.backend.lifes(), [(Life::Start, want, who)]);
    }

    #[tokio::test]
    async fn only_houston_may_answer_a_plan_or_stop_work() {
        let b = rig(|f| f);
        let args = json!({"session_id": R9, "version": "v1", "approve": true, "on": false});
        for (verb, plugin, refused) in [("plan_answer", None, true), ("work_stop", Some("cxh"), true), ("take_back", None, true), ("default_model", Some("cxh"), true), ("work_stop", Some("houston"), false)] {
            let who = Who { plugin: plugin.map(str::to_string), ..Who::default() };
            let out = b.app.handle(verb, &args, &who).await.unwrap();
            let said = out["error"].as_str().is_some_and(|e| e.contains("only the plugin houston"));
            assert_eq!(said, refused, "{verb} from {plugin:?}: {out}");
        }
    }

    #[tokio::test]
    async fn read_gives_another_node_nothing_of_a_private_session() {
        for (private, refused) in [(true, true), (false, false)] {
            let b = rig(|f| Fake { rows: vec![json!({"session_id": R9, "private": private})], ..f });
            let peer = Who { peer: Some("altair".into()), ..Who::default() };
            let ask = |who: Who| { let app = &b.app; async move { app.handle("read", &json!({"session_id": R9}), &who).await } };
            let kept = |out: Result<Value, awm_plugin_sdk::VerbError>| out.is_ok_and(|v| v["error"] == "no such session here for another node");
            assert_eq!(kept(ask(peer).await), refused, "private: {private}");
            assert!(!kept(ask(Who::default()).await), "this node reads its own");
        }
    }

    // --- list --------------------------------------------------------------------

    // tests/test_lifecycle.py

    #[tokio::test]
    async fn list_rows_carry_the_isolated_rows() {
        let b = rig(|f| Fake {
            rows: vec![json!({"session_id": JOB_SID, "transcript": "/t/a.jsonl"}), json!({"session_id": sid_of("bbbb2222")}), json!({"session_id": null})],
            ..f
        });
        b.app.backend.isolated_session(json!({"claude_session_id": ISO_SID, "name": "boxed", "project": "p", "scope": "s"}), true);
        let out = run(&b.app, "list", json!({})).await;
        let rows = out["sessions"].as_array().unwrap();
        assert_eq!(rows[0]["transcript"], "/t/a.jsonl", "a local caller sees the transcript");
        assert_eq!((&rows[3]["kind"], &rows[3]["name"], &rows[3]["live"]), (&json!("isolated"), &json!("boxed"), &json!(true)));
    }

    // --- isolated sessions -------------------------------------------------------

    fn isolated_start() -> Value {
        json!({"isolated": true, "project": "p", "scope": "s", "name": "boxed", "model": "m", "effort": "low"})
    }

    #[tokio::test]
    async fn an_isolated_start_is_refused_on_a_station_and_for_a_foreign_peer() {
        let b = rig(|f| Fake { station: Some("this node is a station".into()), ..f });
        assert_eq!(run(&b.app, "start", isolated_start()).await, json!({"ok": false, "reason": "this node is a station"}));
        let b = rig(|f| Fake { refusal: Some("foreign".into()), ..f });
        assert_eq!(run(&b.app, "start", isolated_start()).await["reason"], "foreign");
        assert!(b.app.backend.lifes().is_empty() && b.app.backend.docker.verbs().is_empty());
    }

    #[tokio::test]
    async fn caller_of_token_answers_from_the_token_store() {
        let b = plain();
        assert_eq!(run(&b.app, "caller_of_token", json!({"token": "made-up"})).await, json!({"ok": true, "known": false}));
    }

    // --- tests/test_revive_after_boot.py ---

    struct Boot {
        dir: TempDir,
    }

    impl Boot {
        fn new() -> Self {
            Self { dir: TempDir::new().unwrap() }
        }

        fn id(&self) -> std::path::PathBuf {
            self.dir.path().join("boot_id")
        }

        fn record(&self) -> std::path::PathBuf {
            self.dir.path().join("state").join("record.json")
        }

        fn set(&self, boot: &str) {
            std::fs::write(self.id(), format!("{boot}\n")).unwrap();
        }

        fn due(&self) -> Option<String> {
            revive_due(&self.id(), &self.record())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn test_after_a_reboot_the_dead_pinned_jobs_are_revived_once() {
        let boot = Boot::new();
        boot.set("boot-1");
        assert_eq!(boot.due(), None, "a first install revives nothing");
        boot.set("boot-2");
        assert_eq!((boot.due(), boot.due()), (Some("boot-2".into()), Some("boot-2".into())), "a dropped pass leaves it due");
        let b = rig(|f| Fake { daemon_up: std::sync::Mutex::new([Err("down".to_string())].into()), ..f });
        Fake::write(&b.app.backend.paths.home.pins(), json!(["bbbb2222"]));
        held_job(&b.app.backend, "bbbb2222");
        b.app.revive_after_boot(&boot.id(), &boot.record()).await;
        assert_eq!(*b.app.backend.ensured.lock().unwrap(), ["revived", "revived"], "it waits for the daemon");
        assert_eq!(b.app.backend.lifes(), [(Life::Resume, json!({"session_id": sid_of("bbbb2222")}), Who::default())]);
        assert_eq!(boot.due(), None, "a revive that ends ok records its boot");
        let rec: Value = serde_json::from_slice(&std::fs::read(boot.record()).unwrap()).unwrap();
        assert_eq!(rec["report"]["revived"], json!([sid_of("bbbb2222")]));
    }

    // --- tests/test_manifest_surface.py, the halves that need a handler ---

    #[tokio::test]
    async fn test_every_declared_function_has_a_handler() {
        let b = plain();
        for s in specs() {
            if let Err(e) = b.app.handle(s.verb, &json!({}), &Who::default()).await {
                assert!(!e.message.contains("has no verb"), "{}: {}", s.verb, e.message);
            }
        }
    }

    // --- tests/test_probe.py ---

    fn no_local() -> std::future::Ready<Result<Value, String>> {
        std::future::ready(Err("listed itself".into()))
    }

    #[tokio::test]
    async fn test_a_node_that_lists_answers_and_no_rows_travel() {
        let peer = |call: PeerCall| {
            assert_eq!((call.node.as_str(), call.tool, call.verb), ("altair", "harness-cc", "list"));
            assert!(call.timeout < Duration::from_secs(30));
            std::future::ready(Ok(json!({"sessions": [{"session_id": "secret"}], "daemon": {"state": "up"}})))
        };
        let out = probe("altair", "deneb", no_local, peer).await;
        assert_eq!(out, json!({"ok": true, "node": "altair", "from": "deneb", "answers": true, "daemon": "up"}));
    }

    #[tokio::test]
    async fn test_a_foreign_caller_is_refused() {
        let b = rig(|f| Fake { refusal: Some("foreign".into()), ..f });
        let out = b.app.handle("probe", &json!({"node": "altair"}), &Who { peer: Some("x".into()), ..Who::default() }).await.unwrap();
        assert_eq!(out, json!({"ok": false, "reason": "foreign"}));
    }

    // --- tests/test_live_sessions.py, at the verb ---

    #[tokio::test]
    async fn test_a_torn_roster_stops_the_sweep_rather_than_emptying_the_list() {
        let b = plain();
        let roster = b.app.backend.paths.home.roster();
        std::fs::create_dir_all(roster.parent().unwrap()).unwrap();
        std::fs::write(&roster, r#"{"workers": "#).unwrap();
        let out = run(&b.app, "live_session_ids", json!({})).await;
        assert_eq!(out["ok"], false);
        assert!(out["reason"].as_str().unwrap().contains(&roster.display().to_string()), "{out}");
    }

}
