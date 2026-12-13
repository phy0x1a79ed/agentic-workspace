//! The one `operations` tool: the verbs the gateway publishes (queue.md R145).

use serde_json::{json, Value};

pub const TOOL: &str = "operations";

pub const DESCRIPTION: &str = "Reach Tony: request_human for a problem only a human can solve, and his passkey approvals (queue.md, fleet.md R97, R106). \
Each answer arrives in your session as a line.";

fn p(name: &str, ty: &str, required: bool, desc: &str) -> Value {
    json!({"name": name, "type": ty, "required": required, "description": desc})
}

fn s(name: &str) -> Value {
    p(name, "string", false, "")
}

fn sid_req() -> Value {
    p("session_id", "string", true, "An R9 session id (cc + hex) or a Claude session UUID. Default: the calling session.")
}

fn rid() -> Value {
    p("request_id", "string", true, "")
}

/// What approving a request does (approval-fulfils). The task is the reason and the payload,
/// so a new task needs no new type.
pub const TYPES: [&str; 3] = ["ask", "window", "credential"];
/// The window whose grant opens the Ops service switches. Only the Ops page opens it.
pub const VAULT_ONLY_GATE: &str = "service_window";

const TYPE_HELP: &str = "ask: Tony does a task himself, such as a sign-in. Put any link in reason. It needs no passkey and grants nothing. \
It ends when you call approval_cancel, file a newer ask or end. window: Tony's passkey signs a grant for `minutes`. payload names the gate \
and what it opens, for example {gate, node, session_id} for one session, or {gate: plugin_commits, change, plugins} where plugins is \
[{plugin, commit, source?, from?}]. credential: approving also mints a credential and returns it. payload.mint names it: \
ssh_cert {pubkey, nodes} for admin ssh.";

pub struct VerbSpec {
    pub name: &'static str,
    pub description: String,
    pub params: Value,
    pub hidden: bool,
    pub timeout_s: Option<f64>,
}

fn v(name: &'static str, description: &str, params: Value) -> VerbSpec {
    VerbSpec { name, description: description.into(), params, hidden: false, timeout_s: None }
}

fn h(name: &'static str, description: &str, params: Value) -> VerbSpec {
    VerbSpec { hidden: true, ..v(name, description, params) }
}

/// Every verb, in Python's order, with the port's additions at the end.
pub fn verbs() -> Vec<VerbSpec> {
    vec![
        v("request_human", "Ask Tony about a problem you absolutely cannot solve yourself and that needs a human: kind blocked \
with a reason. Try every other way first. kind review with a summary hands him finished work to look at. It DMs Tony on Discord and \
puts your card in Needs you. His reply arrives in this session as a line, so end your turn after this call. urgent:true on a block \
reminds him once if it is still open an hour later. kind approval posts your pending admin ssh credential request for shogun alone \
to Slack, where Tony or Ryan can approve it.",
          json!([p("kind", "string", false, "blocked, review or approval."), s("reason"), s("summary"),
                 p("urgent", "boolean", false, ""), p("request_id", "string", false, "kind approval: your approval_request's id.")])),
        h("hook_plan_approved", "The ExitPlanMode hook: put the approved plan on the session's card.", json!([sid_req(), s("plan_text")])),
        h("hook_todos", "The task hooks: the session's todo list changed. It shows on the session's card.",
          json!([sid_req(), p("items", "array", true, "The full list, each item {id, subject, status}.")])),
        h("hook_session_clear", "The SessionStart hook on clear: the session keeps the card of `parent`, the session before the clear.",
          json!([p("parent", "string", false, "The session id from before the clear.")])),
        v("approval_request", "Ask Tony for something: a task he does himself, or an action he approves with his passkey. It goes on your card \
and DMs him. Returns request_id and modal_url. When he approves or denies it, the answer arrives in this session as a line, with any \
credential it mints, so end your turn after this call. Expires after 24 h. Only your session can cancel it.",
          json!([p("type", "string", true, TYPE_HELP), s("node"), p("reason", "string", true, "What you need, as Tony reads it on your card."),
                 p("minutes", "integer", false, "Grant length, 15 to 1440. Default 15."), p("payload", "object", false, ""),
                 p("session_id", "string", false, "A plugin of this node filing for a session: that session's R9 id. The request goes on its card. From a session it is ignored.")])),
        v("approval_get", "A request's status, with its grant and ssh certificate once approved.", json!([rid()])),
        v("approval_wait", "Wait up to wait_s (at most 55) for a decision.", json!([rid(), p("wait_s", "number", false, "")])),
        v("approval_cancel", "Withdraw your own pending request, or end your ask once its task is done.", json!([rid()])),
        v("order_pull", "Signed orders waiting for a node. Long-polls up to wait_s (at most 55).",
          json!([p("node", "string", false, "Default: this node."), p("kinds", "array", false, ""), p("wait_s", "number", false, "")])),
        v("order_done", "Report how an order went.", json!([p("order_id", "string", true, ""), p("ok", "boolean", true, ""), s("note")])),
        v("keys", "alcor's public keys: the grant key, the ack key and the ssh user CA.", json!([])),
        v("status", "This node's outbox and how long alcor has been unreachable.", json!([])),
        h("ops_post", "A service's notice in the Ops book, one per kind and node. For this node's services, not for sessions.",
          json!([p("kind", "string", true, ""), p("node", "string", true, ""), p("title", "string", true, ""), p("body", "string", true, "")])),
        h("devices", "Enrolled devices. On alcor, for its operator only.", json!([])),
        h("device_revoke", "Revoke a device, its passkey and its sign-ins. On alcor, for its operator only.", json!([p("device_id", "string", true, "")])),
        h("enrol_approve", "Approve the device enrolment request that shows this code. On alcor, for its operator only.", json!([p("code", "string", true, "the 5-character code the new device shows, in any case")])),
    ]
}

/// Python's `str(v)` for a JSON scalar, as the todo items keep it.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Null => "None".into(),
        other => other.to_string(),
    }
}
