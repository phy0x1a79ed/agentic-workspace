//! The cap on how many subagents a session below trusted runs at once.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::Path;

use serde_json::{json, Map, Value};

/// The most subagents a session below trusted runs at a time (channels.md R125 item 7).
pub const CAP: usize = 5;
/// A reservation whose subagent never starts, because another hook refused the call, lapses.
pub const RESERVE_S: f64 = 60.0;
/// A running subagent whose stop never comes, because the session was killed, lapses.
pub const RUNNING_S: f64 = 4.0 * 3600.0;

/// One session's subagents: the running ones by agent id with their start, and the reservations.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CapState {
    /// Agent id to start, in epoch seconds.
    pub running: Map<String, Value>,
    /// When each reservation was made, oldest first.
    pub reserved: Vec<f64>,
}

/// Applies `change` to the session's counter under `flock`, dropping lapsed entries first, and
/// saves it.
fn update<T>(dir: &Path, session_id: &str, now: f64, change: impl FnOnce(&mut CapState, f64) -> T) -> io::Result<T> {
    fs::create_dir_all(dir)?;
    let mut fh = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(format!("{session_id}.json")))?;
    // SAFETY: flock on an fd this function owns; the lock drops with the file.
    if unsafe { libc::flock(fh.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut text = String::new();
    fh.read_to_string(&mut text)?;
    let old: Value = serde_json::from_str(if text.is_empty() { "{}" } else { &text }).unwrap_or_else(|_| json!({}));
    let running = match old.get("running") {
        Some(Value::Object(r)) => r
            .iter()
            .filter(|(_, t)| t.as_f64().is_some_and(|t| now - t < RUNNING_S))
            .map(|(a, t)| (a.clone(), t.clone()))
            .collect(),
        _ => Map::new(),
    };
    let mut reserved: Vec<f64> = old
        .get("reserved")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_f64).filter(|t| now - t < RESERVE_S).collect())
        .unwrap_or_default();
    reserved.sort_by(f64::total_cmp);
    let mut state = CapState { running, reserved };
    let out = change(&mut state, now);
    fh.seek(SeekFrom::Start(0))?;
    fh.set_len(0)?;
    fh.write_all(json!({"running": state.running, "reserved": state.reserved}).to_string().as_bytes())?;
    Ok(out)
}

fn started(state: &mut CapState, agent_id: Option<&str>, now: f64) {
    let id = match agent_id.filter(|a| !a.is_empty()) {
        Some(a) => a.to_string(),
        None => format!("anon-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
    };
    state.running.insert(id, json!(now));
    if !state.reserved.is_empty() {
        state.reserved.remove(0);
    }
}

/// A stop with no agent id stands for the oldest running subagent.
fn stopped(state: &mut CapState, agent_id: Option<&str>) {
    match agent_id {
        None => {
            let oldest = state
                .running
                .iter()
                .filter_map(|(a, t)| Some((a, t.as_f64()?)))
                .fold(None::<(&String, f64)>, |min, (a, t)| match min {
                    Some((_, m)) if m <= t => min,
                    _ => Some((a, t)),
                })
                .map(|(a, _)| a.clone());
            if let Some(a) = oldest {
                state.running.shift_remove(&a);
            }
        }
        Some(a) => {
            state.running.shift_remove(a);
        }
    }
}

/// Reserves a slot, or answers why not. The level is asked only when the cap is full.
fn reserve(state: &mut CapState, now: f64, level: impl FnOnce() -> String) -> Option<String> {
    let busy = state.running.len() + state.reserved.len();
    if busy >= CAP {
        let lv = level();
        if lv != "trusted" {
            return Some(format!(
                "A {lv} session runs at most {CAP} subagents at a time, and {busy} are running or starting. \
                 Wait for one to finish (channels.md R125 item 7)."
            ));
        }
    }
    state.reserved.push(now);
    None
}

/// The subagent-cap hook on a PreToolUse, SubagentStart or SubagentStop payload: the deny it
/// prints, if any. `tools` are the harness's names for the tool that starts a subagent, `dir`
/// holds one `<session id>.json` counter per session, and `now` is the clock in epoch seconds.
pub fn subagent_cap(
    payload: &Map<String, Value>,
    tools: &[&str],
    dir: &Path,
    now: impl FnOnce() -> f64,
    level: impl FnOnce() -> String,
) -> Option<String> {
    let session_id = payload.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty() && !s.contains('/'))?;
    let agent_id = payload.get("agent_id").and_then(Value::as_str);
    match payload.get("hook_event_name").and_then(Value::as_str) {
        Some("SubagentStart") => {
            let _ = update(dir, session_id, now(), |s, t| started(s, agent_id, t));
            None
        }
        Some("SubagentStop") => {
            let _ = update(dir, session_id, now(), |s, _| stopped(s, agent_id));
            None
        }
        Some("PreToolUse") if payload.get("tool_name").and_then(Value::as_str).is_some_and(|t| tools.contains(&t)) => {
            let why = update(dir, session_id, now(), |s, t| reserve(s, t, level)).ok()??;
            Some(
                json!({"hookSpecificOutput": {
                    "hookEventName": "PreToolUse", "permissionDecision": "deny",
                    "permissionDecisionReason": why}})
                .to_string(),
            )
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    struct Cap {
        dir: tempfile::TempDir,
        clock: Cell<f64>,
        level: &'static str,
    }

    impl Cap {
        fn new(level: &'static str) -> Self {
            Self { dir: tempfile::tempdir().unwrap(), clock: Cell::new(1.7e9), level }
        }

        fn fire(&self, event: &str, extra: Value) -> Option<Value> {
            let mut input = json!({"session_id": "s1", "hook_event_name": event});
            for (k, v) in extra.as_object().unwrap() {
                input[k] = v.clone();
            }
            let dir = self.dir.path().join("subagents");
            let out = subagent_cap(input.as_object().unwrap(), &["Agent"], &dir, || self.clock.get(), || self.level.to_string())?;
            Some(serde_json::from_str::<Value>(&out).unwrap()["hookSpecificOutput"].clone())
        }

        fn agent(&self) -> Option<Value> {
            self.fire("PreToolUse", json!({"tool_name": "Agent", "tool_input": {}}))
        }

        fn advance(&self, secs: f64) {
            self.clock.set(self.clock.get() + secs);
        }
    }

    #[test]
    fn a_cooperative_session_gets_five_at_a_time() {
        let cap = Cap::new("cooperative");
        for _ in 0..5 {
            assert_eq!(cap.agent(), None);
            cap.fire("SubagentStart", json!({}));
        }
        let denied = cap.agent().unwrap();
        assert_eq!(denied["permissionDecision"], "deny");
        assert!(denied["permissionDecisionReason"].as_str().unwrap().contains("at most 5"));
        cap.fire("SubagentStop", json!({}));
        assert_eq!(cap.agent(), None);
    }

    #[test]
    fn a_reservation_that_never_starts_lapses() {
        let cap = Cap::new("cooperative");
        cap.clock.set(1000.0);
        for _ in 0..5 {
            cap.agent();
        }
        assert!(cap.agent().is_some());
        cap.advance(RESERVE_S + 1.0);
        assert_eq!(cap.agent(), None);
    }

    #[test]
    fn a_trusted_session_is_not_capped() {
        let cap = Cap::new("trusted");
        for _ in 0..7 {
            assert_eq!(cap.agent(), None);
            cap.fire("SubagentStart", json!({}));
        }
    }
}
