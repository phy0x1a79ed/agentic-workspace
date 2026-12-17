//! What dsh keeps of a session beyond the fork's own record: who started it, whether it is pinned
//! or retired, and which context its next prompt must carry. One JSON file per session in dsh's
//! state folder, named by the session's awm id.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub session_id: String,
    pub fork_session_id: String,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub lobby: bool,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub started_by: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    /// Stopped without `keep`: the session is unloaded and no longer counts as live.
    #[serde(default)]
    pub retired: bool,
    /// Resumed after a stop: dsh's record outranks the fork's `archived` flag, which the fork
    /// cannot clear.
    #[serde(default)]
    pub resumed: bool,
    #[serde(default)]
    pub replaces: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// The worker brief and the added system prompt, which every prompt after a start or a
    /// compact carries once.
    #[serde(default)]
    pub extra_context: Option<String>,
    #[serde(default)]
    pub started_ms: i64,
    /// What the next prompt must carry: `start`, `compact` or `model`.
    #[serde(default)]
    pub due: Option<String>,
    /// The model the sections were last fetched for.
    #[serde(default)]
    pub sent_model: Option<String>,
    /// The model the session runs on now, as dsh last saw it.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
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

    fn read(path: &Path) -> Option<Record> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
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
    }
}
