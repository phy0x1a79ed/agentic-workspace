//! The `harness-cx` tool: harness@1 over Codex sessions, as one table of specs and one dispatcher.

use std::sync::Arc;

use awm_harness::contract::args::{int_lenient, text as arg_text};
use awm_harness::contract::{self, find_params, target_params};
use awm_plugin_sdk::VerbError;
use serde_json::{json, Value};

use crate::app::{App, Done, Who, START_OPTIONS};

pub const HARNESS_TOOL: &str = "harness-cx";

/// One published verb.
pub struct Spec {
    pub verb: &'static str,
    pub description: String,
    pub params: Value,
    pub timeout: u64,
}

fn p(name: &str, ty: &str) -> Value {
    json!({"name": name, "type": ty, "required": false})
}

fn target_plus(extra: &[(&str, &str)]) -> Value {
    let mut out = target_params();
    out.extend(extra.iter().map(|(n, t)| p(n, t)));
    Value::Array(out)
}

// A verb's timeout is the sum of its slowest steps: a cold server (90 s), the connection's setup
// (about three calls of 60 s), then its own calls of 60 s each. `start` adds a scope creation of up to 600 s.
const VERBS: [(&str, &str, u64); 29] = [
    ("platform", "The harness's name, its optional verbs and the arguments its start honours.", 10),
    ("resolve", "Whose session a process or key is. A key signed for a Codex thread names it, and a Codex process with none names no session.", 10),
    ("find", "The sessions answering to a name.", 10),
    ("status", "One session's row.", 200),
    ("list", "The sessions this plugin started or resumed.", 200),
    ("send", "Type text into a session: a turn when it is idle, the server's queue when it is busy.", 400),
    ("interrupt", "Stop the turn a session is running.", 330),
    ("start", "Start a Codex session in a scope's worktree or the lobby.", 1500),
    ("stop", "Archive a session, or with keep let its thread go and keep it resumable.", 400),
    ("resume", "Bring a stopped session back, with its key and instructions.", 450),
    ("set", "Change a session's model, effort, name or folder, from its next turn.", 800),
    ("compact", "Compact a session, then type the follow-up when it ends.", 330),
    ("models", "The models a Codex session can start on, with their effort levels.", 630),
    ("allowance", "What is left of the ChatGPT plan's Codex limits.", 510),
    ("mcp", "Reload the tools of every Codex session on the node.", 330),
    ("pending", "The follow-ups cxh still owes.", 10),
    ("revive_pinned", "Bring back each pinned session the server does not hold.", 600),
    ("revive_report", "The report of the last revive after a reboot, and whether it is this boot's.", 10),
    ("read", "Pages a session's conversation from its end, and follows it. Never writes. The cursors are opaque; a cursor that no longer fits answers code stale_cursor.", 40),
    ("plan", "The session's plan doc with its state, and whether plan mode is on. Never writes.", 10),
    ("plan_answer", "Approve the proposed plan, which leaves plan mode and tells the session to implement it, or reject it with a reason that stays in plan mode. Houston only.", 400),
    ("plan_mode", "Put a session in plan mode, or take it out with nothing approved. A session that asks for itself gets its next turn in plan mode at once. Only Houston turns it off or names another session.", 400),
    ("work", "The session's todo list, its subagents and its background commands.", 100),
    ("work_output", "The output of one background command, from an offset, with an optional wait for more.", 40),
    ("work_stop", "Stop a background command or interrupt a subagent. Houston only.", 100),
    ("take_back", "Take a person's waiting messages out of the session's queue, and give their `texts`. An agent's stay. Houston only.", 100),
    ("account", "Whether Codex is signed in on this node, and the model and effort a new session gets. For a plugin.", 630),
    ("default_model", "Set the model and effort in Codex's own config. Houston only.", 630),
    ("live_session_ids", "The Codex thread ids a running process holds.", 200),
];

fn params(verb: &str) -> Value {
    match verb {
        "resolve" => json!([p("pid", "integer"), p("key", "string")]),
        "read" => json!([
            {"name": "session_id", "type": "string", "required": true, "description": "The session to read, live or stopped."},
            {"name": "limit", "type": "integer", "required": false, "description": "Items to return. Default 60, at most 200."},
            {"name": "before", "type": "string", "required": false, "description": "A cursor: the items that end there. Excludes `after`."},
            {"name": "after", "type": "string", "required": false, "description": "A cursor: the items past it, oldest first. Excludes `before`."},
            {"name": "wait_s", "type": "integer", "required": false, "description": "With `after`, wait up to this many seconds (at most 25) for an item, the state, the queue or the live text to change."},
            {"name": "agent", "type": "string", "required": false, "description": "A subagent's work id: read its conversation instead."},
        ]),
        "plan" | "work" | "take_back" => target_plus(&[]),
        "plan_answer" => target_plus(&[("version", "string"), ("approve", "boolean"), ("reason", "string")]),
        "plan_mode" => target_plus(&[("on", "boolean")]),
        "work_output" => target_plus(&[("id", "string"), ("after", "string"), ("wait_s", "integer")]),
        "work_stop" => target_plus(&[("id", "string")]),
        "default_model" => json!([
            {"name": "model", "type": "string", "required": true, "description": "An id from `models`."},
            {"name": "effort", "type": "string", "required": false, "description": "A level the model takes. Left out, the saved one stays when the model takes it."},
        ]),
        "find" => Value::Array(find_params()),
        "status" | "interrupt" => target_plus(&[]),
        "stop" => target_plus(&[("keep", "boolean"), ("confirm", "boolean")]),
        "list" => json!([p("project", "string"), p("scope", "string"), p("include_stopped", "boolean")]),
        "send" => target_plus(&[("text", "string"), ("submit", "boolean"), ("confirm", "boolean"), ("followup", "string"), ("delay_ms", "integer")]),
        "start" => Value::Array(
            START_OPTIONS
                .iter()
                .map(|n| p(n, if matches!(*n, "pin" | "suggest" | "brief") { "boolean" } else if *n == "tags" { "array" } else { "string" }))
                .collect(),
        ),
        "resume" => target_plus(&[("prompt", "string")]),
        "set" => target_plus(&[("model", "string"), ("effort", "string"), ("name", "string"), ("cwd", "string"), ("brief", "string")]),
        "compact" => target_plus(&[("followup", "string"), ("delay_ms", "integer")]),
        "mcp" => target_plus(&[("action", "string")]),
        _ => json!([]),
    }
}

pub fn specs() -> Vec<Spec> {
    VERBS.iter().map(|&(verb, d, timeout)| Spec { verb, description: d.to_string(), params: params(verb), timeout }).collect()
}

fn answer(done: Done) -> Value {
    match done {
        Ok(v) => v,
        Err(f) => f.json(),
    }
}

impl App {
    /// Run one verb for `who`. A refusal is an answer with `ok: false`, never a verb error.
    pub async fn handle(self: &Arc<Self>, verb: &str, args: &Value, who: &Who) -> Result<Value, VerbError> {
        Ok(match verb {
            "platform" => self.platform(),
            "resolve" => {
                let pid = Some(int_lenient(args.get("pid"), 0)).filter(|p| *p > 1).map(|p| p as u32);
                crate::identity::resolve(self, pid, arg_text(args.get("key")).as_deref())
            }
            "find" => self.find(&arg_text(args.get("name")).unwrap_or_default()),
            "status" => answer(self.status(args, who).await),
            "list" => self.list(args).await,
            "send" => answer(self.send(args, who).await),
            "interrupt" => answer(self.interrupt(args, who).await),
            "start" => answer(self.start(args, who).await),
            "stop" => answer(self.stop(args, who).await),
            "resume" => answer(self.resume(args, who).await),
            "set" => answer(self.set(args, who).await),
            "compact" => answer(self.compact(args, who).await),
            "models" => answer(self.models().await),
            "allowance" => answer(self.allowance().await),
            "mcp" => answer(self.mcp(args).await),
            "read" => answer(self.read(args, who).await),
            "plan" => answer(self.plan(args, who).await),
            "plan_answer" => answer(self.plan_answer(args, who).await),
            "plan_mode" => answer(self.plan_mode(args, who).await),
            "work" => answer(self.work(args, who).await),
            "work_output" => answer(self.work_output(args, who).await),
            "work_stop" => answer(self.work_stop(args, who).await),
            "take_back" => answer(self.take_back(args, who).await),
            "account" => answer(self.account(who).await),
            "default_model" => answer(self.default_model(args, who).await),
            "pending" => self.pending(),
            "revive_pinned" => self.revive_pinned().await,
            "revive_report" => self.revive_report(),
            "live_session_ids" => answer(self.live_session_ids().await),
            other => contract::refusal(format!("{HARNESS_TOOL} has no verb {other}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A verb outlasts the steps it can wait on: a cold server, a scope creation, and its calls.
    #[test]
    fn start_outlasts_a_scope_creation_and_a_cold_server_and_resume_a_cold_server() {
        let timeout = |verb: &str| specs().iter().find(|s| s.verb == verb).unwrap().timeout;
        let (server, scope) = (crate::server::SOCKET_WAIT.as_secs(), crate::start::SCOPE_CREATE_TIMEOUT.as_secs());
        assert!(timeout("start") > scope + server + 4 * 60);
        for verb in ["resume", "send", "set", "compact", "stop"] {
            assert!(timeout(verb) > server + 2 * 60, "{verb}");
        }
    }
}
