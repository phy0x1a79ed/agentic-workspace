//! The platform-neutral half of harness@1: what every harness plugin parses, answers and reports
//! the same way.

pub mod args;
pub mod catalogue;
pub mod context;
pub mod events;
pub mod keys;
pub mod read;
pub mod target;
pub mod work;

pub use events::{lost_notice, HarnessEvent, Kind, Reporter, Sender};
pub use target::{find_params, target_params};

use serde_json::{json, Value};

/// A refusal, answered as a successful reply so the caller sees the reason.
pub fn refusal(error: impl Into<String>) -> Value {
    json!({"ok": false, "error": error.into()})
}

/// The plugin whose calls `plan_answer` and `work_stop` obey: they answer for a person, so an agent
/// that could call them would approve its own plan.
const HOUSTON: &str = "houston";

/// Whether `verb` may be called by `caller_plugin`, or why not.
pub fn houston_only(verb: &str, caller_plugin: Option<&str>) -> Result<(), String> {
    match matches!(verb, "plan_answer" | "work_stop") && caller_plugin != Some(HOUSTON) {
        true => Err(format!("{verb} answers for a person, so only the plugin {HOUSTON} may call it")),
        false => Ok(()),
    }
}

/// The refusal of a verb this platform cannot do.
pub fn unsupported(what: impl Into<String>) -> Value {
    json!({"ok": false, "error": what.into(), "unsupported": true})
}

/// The `platform` verb's answer. `start_options` names every argument `start` honours: reflection
/// refuses a start that sets any other, by name, before the harness is asked.
pub fn platform(code: &str, name: &str, capabilities: &[&str], start_options: &[&str]) -> Value {
    json!({"ok": true, "code": code, "name": name, "contract": "harness@1", "capabilities": capabilities, "start_options": start_options})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_houston_answers_a_plan_or_stops_work() {
        for verb in ["plan_answer", "work_stop"] {
            assert!(houston_only(verb, Some("houston")).is_ok());
            assert!(houston_only(verb, Some("other")).is_err(), "{verb} by another plugin");
            assert!(houston_only(verb, None).is_err(), "{verb} by a session or a person's shell");
        }
        assert!(houston_only("plan", None).is_ok() && houston_only("work", None).is_ok());
    }
}
