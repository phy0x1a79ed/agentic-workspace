//! Messages from `docs/cxh/probes/dsh/`, verbatim, by name. Test data comes from here and never
//! from a guess at what the fork sends.

use serde_json::Value;

/// The recorded message called `name`.
pub fn recorded(name: &str) -> Value {
    include_str!("../fixtures/recorded.jsonl")
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no recorded message {name}"))["msg"]
        .clone()
}

/// The `value` of a recorded `server-response`.
pub fn value(name: &str) -> Value {
    recorded(name)["result"]["value"].clone()
}

/// The first `session.list` item of a recorded listing.
pub fn item(name: &str) -> Value {
    value(name)["items"][0].clone()
}

/// The fork id every recorded session carries.
pub const FORK: &str = "session-5bef7a49-fad6-45af-a2c9-4d8c2668f3e9";
/// Its awm id.
pub const R9: &str = "ds5bef7a49fad645afa2c94d8c2668f3e9";
