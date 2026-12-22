//! `cch hook report`: tells the local `operations` service a session's plan and todos, as the
//! cch plugin, since the hook verbs face plugins. The session's state moves its card, so no
//! hook moves one.

use std::path::Path;

use awm_harness::hooks::card;
use awm_harness::hooks::hub::Hub;
use serde_json::{json, Value};

fn item_id(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// The full task list `list` holds on disk: TaskCreate and TaskUpdate payloads are deltas.
pub(crate) fn task_items(home: &Path, list: &str) -> Vec<Value> {
    let Ok(dir) = std::fs::read_dir(home.join("tasks").join(list)) else { return vec![] };
    let mut items: Vec<(String, Value)> = dir
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str::<Value>(&std::fs::read_to_string(e.path()).ok()?).ok())
        .filter_map(|t| {
            let id = item_id(t.get("id"))?;
            let row = json!({"id": id, "subject": t["subject"].as_str()?, "status": t["status"].as_str()?});
            Some((id, row))
        })
        .collect();
    items.sort_by(|a, b| (a.0.len(), &a.0).cmp(&(b.0.len(), &b.0)));
    items.into_iter().map(|(_, v)| v).collect()
}

pub(crate) fn todowrite_items(todos: Option<&Value>) -> Vec<Value> {
    let Some(todos) = todos.and_then(Value::as_array) else { return vec![] };
    todos
        .iter()
        .enumerate()
        .filter(|(_, t)| t.is_object())
        .map(|(n, t)| {
            let id = item_id(t.get("id")).unwrap_or_else(|| (n + 1).to_string());
            json!({"id": id, "subject": t["content"].as_str().unwrap_or_default(), "status": t["status"].as_str().unwrap_or_default()})
        })
        .collect()
}

fn list_of(session_id: &str) -> String {
    std::env::var("CLAUDE_CODE_TASK_LIST_ID").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| session_id.to_string())
}

/// One hook payload, against the gateway `hub` and the Claude config root `home`.
pub fn handle(hub: &dyn Hub, home: &Path, p: &Value) {
    let Some(sid) = p.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return };
    let tool = p.get("tool_name").and_then(Value::as_str).unwrap_or_default();
    let input = p.get("tool_input").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({}));
    let subagent = p.get("agent_id").is_some_and(|v| !v.is_null() && v != "");
    match tool {
        "ExitPlanMode" if !subagent => {
            let plan = p.get("tool_response").and_then(|r| r.get("plan")).and_then(Value::as_str).unwrap_or_default();
            card::plan_approved(hub, sid, plan);
        }
        "TaskCreate" | "TaskUpdate" | "TodoWrite" => {
            let items = if tool == "TodoWrite" { todowrite_items(input.get("todos")) } else { task_items(home, &list_of(sid)) };
            if !items.is_empty() || input.get("status").and_then(Value::as_str) == Some("deleted") {
                card::todos(hub, sid, &items);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::time::Duration;

    use awm_harness::hooks::hub::PostError;

    use super::*;

    struct Stub {
        calls: RefCell<Vec<(String, Value)>>,
        result: Value,
    }

    impl Hub for Stub {
        fn invoke(&self, name: &str, args: &Value, _pid: u32, _t: Duration) -> Result<Value, PostError> {
            self.calls.borrow_mut().push((name.to_string(), args.clone()));
            Ok(json!({"result": self.result}))
        }

        fn call_as_plugin(&self, tool: &str, verb: &str, args: &Value, _t: Duration) -> Result<Value, PostError> {
            self.calls.borrow_mut().push((format!("{tool}.{verb}"), args.clone()));
            Ok(self.result.clone())
        }
    }

    fn stub(result: Value) -> Stub {
        Stub { calls: RefCell::default(), result }
    }

    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().to_path_buf();
        (t, home)
    }

    #[test]
    fn a_plan_approval_reports_but_a_plan_write_does_not() {
        let (_t, home) = fixture();
        let hub = stub(json!({"card_id": "T1"}));
        let write = json!({"session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "Write",
                           "tool_input": {"file_path": home.join("plans/p.md")}});
        handle(&hub, &home, &write);
        assert!(hub.calls.borrow().is_empty());
        let approved = json!({"session_id": "s1", "hook_event_name": "PostToolUse", "tool_name": "ExitPlanMode", "tool_response": {"plan": "# P"}});
        handle(&hub, &home, &approved);
        assert_eq!(*hub.calls.borrow(), [("operations.hook_plan_approved".to_string(), json!({"session_id": "s1", "plan_text": "# P"}))],
                   "a hook verb goes as the cch plugin, not the agent route");
    }
}
