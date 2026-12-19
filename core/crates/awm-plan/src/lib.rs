//! A session's plan doc, as every harness answers `plan` with it (docs/harness-chat/API.md).

use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// What the agent reads when the person leaves plan mode with nothing approved.
pub const DROPPED: &str = "Tony turned plan mode off and dropped the plan. Nothing is approved: do not start on it. The plan doc stays as it is.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Drafting,
    Proposed,
    Approved,
    Dropped,
}

/// What a harness knows of a session's plan mode, apart from the doc.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mode {
    pub on: bool,
    /// When plan mode last began, in epoch ms, or 0.
    pub since: i64,
    /// The agent waits for the answer to its proposal.
    pub proposed: bool,
    /// The last plan that ended was approved.
    pub approved: bool,
}

impl Mode {
    /// The state of a doc that last changed at `at`. An approved doc stays approved in a new plan
    /// mode until the agent edits it.
    pub fn state(&self, at: i64) -> State {
        match *self {
            Mode { on: true, proposed: true, .. } => State::Proposed,
            Mode { on: true, since, approved, .. } if at >= since || !approved => State::Drafting,
            Mode { approved: true, .. } => State::Approved,
            _ => State::Dropped,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    pub text: String,
    pub path: Option<PathBuf>,
    pub at: i64,
}

impl Doc {
    /// The doc at `path`, or None when it is missing or holds nothing.
    pub fn read(path: &Path) -> Option<Doc> {
        let text = std::fs::read_to_string(path).ok().filter(|t| !t.trim().is_empty())?;
        let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
        let at = changed.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        Some(Doc { text, path: Some(path.to_path_buf()), at })
    }

    pub fn version(&self) -> String {
        hex::encode(&Sha256::digest(self.text.as_bytes())[..8])
    }

    /// Make `text` the doc at `path`, whole through a rename, because a reader may look at any time.
    pub fn write(path: &Path, text: &str) -> io::Result<()> {
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new("")))?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }
}

/// The result of `plan`.
pub fn answer(mode: Mode, doc: Option<&Doc>) -> Value {
    let plan = doc.map(|d| {
        let state = match mode.state(d.at) {
            State::Drafting => "drafting",
            State::Proposed => "proposed",
            State::Approved => "approved",
            State::Dropped => "dropped",
        };
        json!({"text": d.text, "path": d.path, "at": d.at, "state": state, "version": d.version()})
    });
    json!({"ok": true, "plan_mode": mode.on, "plan": plan})
}

/// Why `plan_answer` may not act on `doc`, or None when it may.
pub fn refusal(mode: Mode, doc: Option<&Doc>, approve: bool, reason: &str, version: &str) -> Option<Value> {
    if !mode.on || !mode.proposed {
        return Some(json!({"ok": false, "code": "not_proposed", "error": "no plan waits for an answer"}));
    }
    if !approve && reason.trim().is_empty() {
        return Some(json!({"ok": false, "error": "rejecting a plan needs a reason"}));
    }
    if approve && doc.is_none_or(|d| d.version() != version) {
        return Some(json!({"ok": false, "code": "changed", "error": "the plan doc is not the version that was read"}));
    }
    None
}

/// Why `plan_mode` may not switch, or None when it may. `houston` and `own` say who asks: the
/// person, or the agent of that same session.
pub fn switch_refusal(houston: bool, own: bool, on: bool) -> Option<Value> {
    (!houston && !(on && own)).then(|| json!({"ok": false, "error": "an agent can only put its own session in plan mode"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_doc_reads_by_the_mode_and_by_when_it_was_edited() {
        let on = Mode { on: true, since: 10, ..Mode::default() };
        for (mode, at, want) in [
            (on, 11, State::Drafting),
            (Mode { proposed: true, ..on }, 11, State::Proposed),
            (Mode { approved: true, ..on }, 5, State::Approved),
            (Mode { approved: true, ..on }, 11, State::Drafting),
            (on, 5, State::Drafting),
            (Mode { on: false, approved: true, ..on }, 11, State::Approved),
            (Mode { on: false, ..on }, 11, State::Dropped),
        ] {
            assert_eq!(mode.state(at), want, "{mode:?} at {at}");
        }
    }

    #[test]
    fn only_the_version_that_was_read_can_be_approved() {
        let doc = Doc { text: "# P".into(), path: None, at: 1 };
        let mode = Mode { on: true, proposed: true, ..Mode::default() };
        let v = doc.version();
        assert_eq!(refusal(mode, Some(&doc), true, "", &v), None);
        assert_eq!(refusal(mode, Some(&doc), true, "", "old").unwrap()["code"], "changed");
        assert_eq!(refusal(mode, None, true, "", "").unwrap()["code"], "changed");
        assert_eq!(refusal(mode, Some(&doc), false, "shorter", ""), None);
        assert!(refusal(mode, Some(&doc), false, " ", "").is_some());
        assert!(refusal(Mode { proposed: false, ..mode }, Some(&doc), true, "", &v).unwrap()["code"] == "not_proposed");
    }

    #[test]
    fn an_agent_can_only_put_its_own_session_in_plan_mode() {
        for (houston, own, on, may) in [(true, false, false, true), (false, true, true, true), (false, true, false, false), (false, false, true, false)] {
            assert_eq!(switch_refusal(houston, own, on).is_none(), may, "{houston} {own} {on}");
        }
    }

    #[test]
    fn a_written_doc_reads_back() {
        let dir = std::env::temp_dir().join(format!("awm-plan-{}", std::process::id()));
        let path = dir.join("plans/a.md");
        Doc::write(&path, "# One").unwrap();
        Doc::write(&path, "# Two").unwrap();
        assert_eq!(Doc::read(&path).unwrap().text, "# Two");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
