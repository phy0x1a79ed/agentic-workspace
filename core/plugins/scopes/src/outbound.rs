//! The calls scopes makes to other plugins. Each one degrades by design, so none is a need:
//! journal writes the brief and answers `search`, reflection reports waiting sessions and
//! types a queue notice, and operations takes the hygiene report.

use std::collections::HashSet;
use std::time::Duration;

use awm_plugin_sdk::{CallOpts, Context};
use serde_json::{json, Value};

/// One call through the gateway, blocking. Swapped for a recorder in tests.
pub trait Outbound: Send + Sync {
    fn call(&self, tool: &str, verb: &str, args: Value, timeout: Duration) -> Result<Value, String>;
}

/// The gateway, called from a blocking thread.
pub struct Hub {
    pub ctx: Context,
    pub rt: tokio::runtime::Handle,
}

impl Outbound for Hub {
    fn call(&self, tool: &str, verb: &str, args: Value, timeout: Duration) -> Result<Value, String> {
        let opts = CallOpts { timeout, ..CallOpts::default() };
        self.rt.block_on(self.ctx.hub().call_with(tool, verb, args, &opts)).map_err(|e| e.to_string())
    }
}

/// The sessions whose claims hold with no process of their own alive.
#[derive(Default)]
pub struct Holders {
    /// Sessions that wait on others (sessions.md R51), and live sessions that share a process.
    sessions: HashSet<String>,
    /// Platform codes whose harness did not answer. Their claims hold until it does.
    unsure: Vec<String>,
    /// reflection did not answer, so a claim with no process to watch holds until it does.
    silent: bool,
}

impl Holders {
    /// Whether the claim of `session` holds. `watched` says the claim names a process.
    pub fn holds(&self, session: &str, watched: bool) -> bool {
        (self.silent && !watched) || self.sessions.contains(session) || self.unsure.iter().any(|code| session.starts_with(code.as_str()))
    }
}

/// What reflection says of [`Holders`].
pub fn holders(out: &dyn Outbound) -> Holders {
    let Ok(v) = out.call("reflection", "waits", json!({}), Duration::from_secs(10)) else {
        return Holders { silent: true, ..Holders::default() };
    };
    let list = |key: &str| v.get(key).and_then(Value::as_array).into_iter().flatten().cloned().collect::<Vec<_>>();
    let waits = list("waits").into_iter().filter_map(|r| r.get("session_id").filter(|s| crate::args::truthy(s)).map(crate::args::py_str));
    Holders {
        sessions: waits.chain(list("live").iter().map(crate::args::py_str)).collect(),
        unsure: list("unsure").iter().map(crate::args::py_str).collect(),
        silent: false,
    }
}

/// Type `text` into the waiting session, named by its canonical id. A notice that fails leaves the waiter queued.
pub fn notify(out: &dyn Outbound, session: &str, text: &str) -> bool {
    match out.call("reflection", "message", json!({"to": {"id": session}, "text": text}), Duration::from_secs(60)) {
        Ok(v) => v.get("ok") != Some(&Value::Bool(false)),
        Err(e) => {
            tracing::warn!("scopes: could not tell {session} its scope is free: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Says(Result<Value, String>);

    impl Outbound for Says {
        fn call(&self, _tool: &str, _verb: &str, _args: Value, _timeout: Duration) -> Result<Value, String> {
            self.0.clone()
        }
    }

    #[test]
    fn a_claim_holds_for_a_waiter_a_live_session_and_a_silent_harness() {
        let got = holders(&Says(Ok(json!({"waits": [{"session_id": "cc1"}], "live": ["cx1"], "unsure": ["ds"]}))));
        assert_eq!(["cc1", "cx1", "ds9", "cx2", "cc2"].map(|s| got.holds(s, false)), [true, true, true, false, false]);
        let silent = holders(&Says(Err("down".into())));
        assert_eq!((silent.holds("cx1", false), silent.holds("cc1", true)), (true, false), "only a claim with no process outlives a silent reflection");
    }
}
