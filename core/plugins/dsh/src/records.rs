//! What dsh keeps of a session beyond the fork's own record: who started it, whether it is pinned
//! or retired, and which context its next prompt must carry. One JSON file per session in dsh's
//! state folder, named by the session's awm id.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// A session dsh stopped or resumed. The fork cannot clear its `archived` flag, so a resumed
/// session is `Live` and the record outranks the flag. A `Parked` session was stopped with
/// `keep`: still loaded, reads as stopped until a prompt from the fork's own page makes it live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Live,
    Parked,
    Retired,
}

impl Phase {
    pub fn stopped(self) -> bool {
        self != Phase::Live
    }
}

/// What the fork's `plan` projections said of a session's plan mode.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanMode {
    pub on: bool,
    pub since: i64,
    /// A person's `/plan off` is on its way. Only a command leaves this mark, so a plan mode that
    /// ends without it ended by an approval.
    pub leaving: bool,
    pub approved: bool,
}

impl PlanMode {
    /// The state after a projection value `{active, pending}` seen at `now`.
    pub fn after(&self, active: bool, pending: bool, now: i64) -> PlanMode {
        match (self.on, active) {
            (false, true) => PlanMode { on: true, since: now, leaving: pending, approved: self.approved },
            (true, true) => PlanMode { leaving: pending, ..self.clone() },
            (true, false) => PlanMode { on: false, leaving: false, approved: !self.leaving, since: self.since },
            (false, false) => self.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub session_id: String,
    pub fork_session_id: String,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub started_by: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    /// What dsh decided about the session. Absent, the fork's `archived` flag decides.
    #[serde(default)]
    pub phase: Option<Phase>,
    /// The worker brief and the added system prompt, which every prompt after a start or a
    /// compact carries once.
    #[serde(default)]
    pub extra_context: Option<String>,
    /// What the next prompt must carry: `start`, `compact` or `model`.
    #[serde(default)]
    pub due: Option<String>,
    /// The model the sections were last fetched for.
    #[serde(default)]
    pub sent_model: Option<String>,
    /// The model the session runs on now, as dsh last saw it.
    #[serde(default)]
    pub model: Option<String>,
    /// The effort the session runs at, as dsh last set it.
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Absent for a session dsh did not start.
    #[serde(default)]
    pub created_ms: Option<i64>,
    #[serde(default)]
    pub plan: PlanMode,
}

pub struct Records {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl Records {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, lock: Mutex::new(()) }
    }

    fn file(&self, session_id: &str) -> Option<PathBuf> {
        let plain = session_id.bytes().all(|b| b.is_ascii_alphanumeric());
        (plain && !session_id.is_empty()).then(|| self.dir.join(format!("{session_id}.json")))
    }

    /// A record from before `phase` carries `retired` and `resumed` flags instead.
    fn read(path: &Path) -> Option<Record> {
        let mut doc: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let flag = |doc: &mut serde_json::Value, k: &str| doc.as_object_mut().and_then(|o| o.remove(k)).and_then(|v| v.as_bool()).unwrap_or(false);
        let (retired, resumed) = (flag(&mut doc, "retired"), flag(&mut doc, "resumed"));
        let old = if retired { Some("retired") } else if resumed { Some("live") } else { None };
        if let (Some(old), Some(obj)) = (old, doc.as_object_mut()) {
            obj.entry("phase").or_insert(old.into());
        }
        serde_json::from_value(doc).ok()
    }

    pub fn get(&self, session_id: &str) -> Option<Record> {
        Self::read(&self.file(session_id)?)
    }

    fn write(&self, rec: &Record) -> std::io::Result<()> {
        let path = self.file(&rec.session_id).ok_or_else(|| std::io::Error::other("a record needs a plain session id"))?;
        std::fs::create_dir_all(&self.dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(&serde_json::to_vec_pretty(rec)?)?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn put(&self, rec: &Record) -> std::io::Result<()> {
        let _held = self.lock.lock().unwrap();
        self.write(rec)
    }

    /// Change the record of `session_id`, making it from `fork_session_id` when there is none.
    /// A write that fails is logged: a lost note costs one repeated context, never a verb.
    pub fn update<T>(&self, session_id: &str, fork_session_id: &str, change: impl FnOnce(&mut Record) -> T) -> T {
        let _held = self.lock.lock().unwrap();
        let mut rec = self.file(session_id).and_then(|p| Self::read(&p)).unwrap_or_else(|| Record {
            session_id: session_id.into(),
            fork_session_id: fork_session_id.into(),
            due: Some("start".into()),
            ..Record::default()
        });
        let out = change(&mut rec);
        if let Err(e) = self.write(&rec) {
            tracing::warn!("dsh: could not write the record of {session_id}: {e}");
        }
        out
    }

    pub fn all(&self) -> Vec<Record> {
        let Ok(dir) = std::fs::read_dir(&self.dir) else { return vec![] };
        dir.flatten().filter_map(|e| Self::read(&e.path())).collect()
    }

    pub fn remove(&self, session_id: &str) {
        if let Some(p) = self.file(session_id) {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_made_on_first_update_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let r = Records::new(dir.path().to_path_buf());
        assert!(r.get("ds00").is_none());
        r.update("ds00", "session-0", |rec| rec.pinned = true);
        let got = r.get("ds00").unwrap();
        assert_eq!((got.pinned, got.due.as_deref(), got.fork_session_id.as_str()), (true, Some("start"), "session-0"));
        assert!(r.get("../x").is_none());
        assert_eq!(r.all().len(), 1);
        std::fs::write(dir.path().join("ds01.json"), r#"{"session_id":"ds01","fork_session_id":"session-1","retired":true,"tags":["a"]}"#).unwrap();
        std::fs::write(dir.path().join("ds02.json"), r#"{"session_id":"ds02","fork_session_id":"session-2","resumed":true}"#).unwrap();
        assert_eq!((r.get("ds01").unwrap().phase, r.get("ds02").unwrap().phase, got.phase), (Some(Phase::Retired), Some(Phase::Live), None), "an old record still loads");
    }
}
