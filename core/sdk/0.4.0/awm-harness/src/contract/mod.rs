//! The platform-neutral half of harness@1: what every harness plugin parses, answers and reports
//! the same way.

pub mod args;
pub mod catalogue;
pub mod context;
pub mod events;
pub mod keys;
pub mod target;

pub use events::{lost_notice, HarnessEvent, Kind, Reporter, Sender};
pub use target::{find_params, target_params};

use serde_json::{json, Value};

/// A refusal, answered as a successful reply so the caller sees the reason.
pub fn refusal(error: impl Into<String>) -> Value {
    json!({"ok": false, "error": error.into()})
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
