//! A session's plan and todos on its board card, told to the local `operations` service as the
//! harness's own plugin, since the hook verbs face plugins.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::hub::{Hub, PostError};

const DEADLINE: Duration = Duration::from_secs(8);
const RETRY_GAP: Duration = Duration::from_secs(1);

/// One operations verb for session `sid`. Only a refused connection retries: the gateway
/// restarting. Anything else, a node with no operations included, answers `{}` and the hook
/// stays quiet.
fn report(hub: &dyn Hub, sid: &str, verb: &str, mut args: Value) -> Value {
    args["session_id"] = json!(sid);
    let deadline = Instant::now() + DEADLINE;
    loop {
        let left = deadline.saturating_duration_since(Instant::now()).max(RETRY_GAP);
        match hub.call_as_plugin("operations", verb, &args, left) {
            Ok(body) => return Some(body).filter(Value::is_object).unwrap_or_else(|| json!({})),
            Err(PostError::Failed(why)) if why.contains("refused") && Instant::now() + RETRY_GAP < deadline => {
                std::thread::sleep(RETRY_GAP);
            }
            Err(_) => return json!({}),
        }
    }
}

/// The approved plan of session `sid`.
pub fn plan_approved(hub: &dyn Hub, sid: &str, plan: &str) {
    if !plan.is_empty() {
        report(hub, sid, "hook_plan_approved", json!({"plan_text": plan}));
    }
}

/// The whole todo list of session `sid`, as `{id, subject, status}` rows with the status
/// `pending`, `in_progress` or `completed`.
pub fn todos(hub: &dyn Hub, sid: &str, items: &[Value]) {
    report(hub, sid, "hook_todos", json!({"items": items}));
}

#[cfg(test)]
mod tests {
    use super::super::hub::tests::FakeHub;
    use super::*;

    #[test]
    fn a_report_names_the_session_and_goes_as_the_plugin() {
        let hub = FakeHub::new(|_, _| Err(PostError::Failed("operations is on no node".into())));
        plan_approved(&hub, "s1", "# P");
        plan_approved(&hub, "s1", "");
        todos(&hub, "s1", &[json!({"id": "1", "subject": "a", "status": "pending"})]);
        let calls: Vec<_> = hub.calls.borrow().iter().map(|c| (c.0.clone(), c.1.clone())).collect();
        assert_eq!(calls, [
            ("operations.hook_plan_approved".to_string(), json!({"session_id": "s1", "plan_text": "# P"})),
            ("operations.hook_todos".to_string(), json!({"session_id": "s1", "items": [{"id": "1", "subject": "a", "status": "pending"}]})),
        ]);
    }
}
