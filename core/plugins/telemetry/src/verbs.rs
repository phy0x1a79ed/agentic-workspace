//! The `telemetry` tool's verbs, as one table that the service registers and the describe
//! baseline (`docs/plugin-redux/ports/baseline/telemetry.describe.json`) is checked against.

use serde_json::{json, Value};

pub const TOOL: &str = "telemetry";

pub const NODES: &str = "Each node of the swarm that reports to this roster: its role, portal link and when it last reported; its live sessions, each with its claude.ai link and task id; its count of sessions in the last 7 days; its services with whether each is up; and the tools it can use, each with when it was last checked and last used.";
pub const SERVICES: &str = "Each singleton service of the edge list, with its host node, its health there (up, down, or unknown while the host has not reported it), when its host last answered a call to it, and when any node last used it.";
pub const REPORT: &str = "Take a batch of facts from one node's telemetry-node part: a hello with its whole state, or session, service, usage and tool changes. Answers resync true when the roster needs a hello first. Only that node may report for itself.";

pub const FLEET: &str = "The roster as Houston's Machines page draws it: each node with its sessions counted and never named, its services, plugins and outsource providers; the singleton services; the edge list; and the plugins' declared calls. For this node's plugins and houston.";
pub const METRICS_SYNC: &str = "A node's telemetry-node part sends its new machine samples and waits until someone watches it. Answers want and the last live and coarse sample alcor holds. Only that node may sync for itself.";
pub const HISTORY: &str = "Every node's last hour of coarse machine samples, one per 30 s, with the biggest processes and their sessions. A machine that stopped keeps the hour before it did. For this node's plugins and houston.";
pub const METRICS: &str = "One node's machine samples after a time, waiting up to wait_s for the first, or every node's held samples at once. Asking keeps the node sending while you ask. For this node's plugins.";

pub const ROSTER_TOPIC: &str = "Each change of the roster: {rev, node, changed, ts}, where changed names the parts that changed (nodes, sessions, services, usage, seats).";
pub const SESSIONS_TOPIC: &str = "Each session that goes live, goes, is renamed or changes state: {event: live | gone | renamed | state, session_id, node, ts, name?, state?, needs?, retired?}. state is working, blocked or done, needs is why while blocked, and retired marks a gone that was a retire.";

pub fn params(verb: &str) -> Value {
    match verb {
        "nodes" => json!([{"name": "node", "type": "string", "required": false,
                           "description": "Only this node."}]),
        "report" => json!([
            {"name": "swarm", "type": "string", "required": true, "description": "The swarm the node opted in to, from its install config's [telemetry] swarm."},
            {"name": "node", "type": "string", "required": true, "description": "The reporting node."},
            {"name": "items", "type": "array", "required": true, "description": "The facts, each {type: hello | session | service | usage | tools, ...}."},
        ]),
        "metrics_sync" => json!([
            {"name": "swarm", "type": "string", "required": true, "description": "The swarm the node opted in to."},
            {"name": "node", "type": "string", "required": true, "description": "The syncing node."},
            {"name": "samples", "type": "array", "required": false, "description": "Samples after the last one alcor holds, each {ts, cpu?, mem?, drives, net?, gpus?}."},
            {"name": "coarse", "type": "array", "required": false, "description": "Coarse samples after the last one alcor holds, which the history keeps."},
            {"name": "ssh", "type": "object", "required": false, "description": "The node's SSH connections, as ssh status lists them."},
        ]),
        "metrics" => json!([
            {"name": "node", "type": "string", "required": false, "description": "The node. Without it, every node's held samples at once, with no wait."},
            {"name": "after", "type": "number", "required": false, "description": "Only samples after this time, in epoch seconds."},
            {"name": "wait_s", "type": "number", "required": false, "description": "How long to wait for the first sample, up to 25."},
        ]),
        "history" => json!([
            {"name": "after", "type": "number", "required": false, "description": "Only samples after this time, in epoch ms."},
        ]),
        _ => json!([]),
    }
}

/// The tool's describe, as the baseline file holds it: verbs sorted by name.
pub fn describe() -> Value {
    let mut verbs: Vec<(&str, &str)> = vec![("nodes", NODES), ("report", REPORT), ("services", SERVICES)];
    verbs.sort();
    json!({
        "plugin": TOOL,
        "tool": TOOL,
        "verbs": verbs.iter().map(|(v, d)| json!({"description": d, "params": params(v), "verb": v})).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_describe_matches_its_baseline() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/plugin-redux/ports/baseline/telemetry.describe.json");
        let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let baseline: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(super::describe(), baseline, "update the baseline with the verb change");
    }
}
