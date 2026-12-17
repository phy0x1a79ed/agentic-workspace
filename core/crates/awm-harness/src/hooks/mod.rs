//! The hooks every harness runs, as bodies a harness plugin's own `hook` command calls, and the
//! installer of hook entries.
//!
//! A hook reads one JSON payload on stdin and prints at most one JSON answer. Claude Code and
//! Codex share both shapes. A hook never fails its session: [`main`] exits 0 on every path.

pub mod cap;
pub mod card;
pub mod hub;
pub mod install;
pub mod start;

use std::io::{self, Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

/// A hook payload, or None when it is not a JSON object.
pub fn payload(input: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice(input).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

/// The wall clock in epoch seconds.
pub fn epoch_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Runs a hook: gives `run` the payload from stdin and prints its answer. Always answers exit
/// code 0, and prints nothing on failure, a panic included.
pub fn main(run: impl FnOnce(&[u8]) -> Option<String> + std::panic::UnwindSafe) -> i32 {
    std::panic::set_hook(Box::new(|_| {}));
    let _ = std::panic::catch_unwind(|| {
        let mut input = Vec::new();
        if io::stdin().read_to_end(&mut input).is_err() {
            return;
        }
        if let Some(out) = run(&input) {
            let mut stdout = io::stdout().lock();
            let _ = writeln!(stdout, "{out}");
            let _ = stdout.flush();
        }
    });
    0
}
