//! The sessions cxh started, one JSON file each under `sessions/`, named by the Codex thread id.
//!
//! A session's key is signed from its launch id, which exists before the thread does. The record
//! pairs the two. Nothing else maps a key to a session, so a key the secret did not sign names none.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use awm_harness::contract::keys::Keys;
use awm_plugin_sdk::ids::{Platform, SessionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub launch: String,
    pub thread: String,
    pub name: String,
    pub cwd: String,
    pub project: Option<String>,
    pub scope: Option<String>,
    pub model: String,
    pub effort: Option<String>,
    /// A pinned session stays loaded in the server and comes back after a reboot.
    pub pinned: bool,
    pub started_by: Option<String>,
    pub parent: Option<String>,
    /// The developer instructions the thread started with, which a resume passes again.
    pub instructions: Option<String>,
    #[serde(default)]
    pub plan_mode: bool,
    /// When plan mode last began, in epoch ms.
    #[serde(default)]
    pub plan_since: i64,
    /// The agent proposed its plan and no message came since.
    #[serde(default)]
    pub plan_proposed: bool,
    /// The last plan mode that ended was ended by an approval.
    #[serde(default)]
    pub plan_approved: bool,
    /// When the last message of a person or an agent came, in epoch ms.
    #[serde(default)]
    pub asked_ms: i64,
    /// The rollout file Codex writes, which the transcript archive reads.
    pub rollout: Option<String>,
    pub created_ms: i64,
    #[serde(default)]
    pub phase: Phase,
}

/// Where a session is in its life.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Live,
    /// Stopped with `keep`: unloaded, still resumable.
    Parked,
    /// Archived: the thread is gone from the server until a resume unarchives it.
    Retired,
}

impl Record {
    /// Epoch seconds of the last line Codex wrote of the session, or of its start.
    pub fn active_at(&self) -> f64 {
        let written = self.rollout.as_ref().and_then(|p| std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok());
        written.map_or(self.created_ms as f64 / 1000.0, |t| t.as_secs_f64())
    }

    pub fn is_live(&self) -> bool {
        self.phase == Phase::Live
    }

    /// A record from its file. A record written before `phase` held two booleans, which it replaces.
    pub fn parse(bytes: &[u8]) -> serde_json::Result<Self> {
        let mut doc: serde_json::Value = serde_json::from_slice(bytes)?;
        if let Some(map) = doc.as_object_mut() {
            let (retired, parked) = ["retired", "stopped"].map(|k| map.remove(k).and_then(|v| v.as_bool()).unwrap_or(false)).into();
            let old = if retired { "retired" } else if parked { "parked" } else { "live" };
            map.entry("phase").or_insert_with(|| old.into());
        }
        serde_json::from_value(doc)
    }

    /// Take the settings the thread now has. A folder names the scope it is a worktree of.
    pub fn take(&mut self, model: Option<&str>, effort: Option<&str>, cwd: Option<&str>) {
        self.model = model.map_or_else(|| self.model.clone(), str::to_string);
        self.effort = effort.map(str::to_string).or(self.effort.take());
        if let Some(cwd) = cwd.filter(|c| *c != self.cwd) {
            self.cwd = cwd.to_string();
            (self.project, self.scope) = awm_harness::hooks::start::scope_of(cwd).unzip();
        }
    }

    pub fn session_id(&self) -> String {
        r9(&self.thread).unwrap_or_default()
    }
}

/// The R9 id of a Codex thread id.
pub fn r9(thread: &str) -> Option<String> {
    SessionId::canonical_of_native(Platform::Codex, thread)
}

/// The Codex thread id an R9 id names.
pub fn thread_of(r9: &str) -> Option<String> {
    SessionId::parse(r9).ok().filter(|s| s.platform() == Platform::Codex).map(|s| s.harness_native())
}

pub fn new_launch_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub struct Store {
    dir: PathBuf,
    keys: Keys,
    map: Mutex<BTreeMap<String, Record>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Store {
    /// Open the store in `state_dir`, making the folder and the signing secret on first use.
    pub fn open(state_dir: &std::path::Path, secret: &std::path::Path, sessions: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(state_dir)?;
        std::fs::create_dir_all(&sessions)?;
        let keys = Keys::open(secret)?;
        let mut map = BTreeMap::new();
        for entry in std::fs::read_dir(&sessions)?.flatten() {
            let Ok(bytes) = std::fs::read(entry.path()) else { continue };
            match Record::parse(&bytes) {
                Ok(r) => {
                    map.insert(r.thread.clone(), r);
                }
                Err(e) => tracing::warn!("cxh: {} is not a session record: {e}", entry.path().display()),
            }
        }
        Ok(Self { dir: sessions, keys, map: Mutex::new(map) })
    }

    pub fn key_of(&self, launch: &str) -> String {
        self.keys.sign(launch)
    }

    /// The record whose key this is, or None for a key this secret did not sign.
    pub fn by_key(&self, key: &str) -> Option<Record> {
        let launch = self.keys.verify(key)?;
        lock(&self.map).values().find(|r| r.launch == launch).cloned()
    }

    pub fn get(&self, thread: &str) -> Option<Record> {
        lock(&self.map).get(thread).cloned()
    }

    pub fn all(&self) -> Vec<Record> {
        lock(&self.map).values().cloned().collect()
    }

    pub fn save(&self, rec: &Record) -> std::io::Result<()> {
        let file = self.dir.join(format!("{}.json", rec.thread));
        let tmp = self.dir.join(format!(".{}.tmp", rec.thread));
        std::fs::write(&tmp, serde_json::to_vec_pretty(rec).expect("a record serializes"))?;
        std::fs::rename(&tmp, file)?;
        lock(&self.map).insert(rec.thread.clone(), rec.clone());
        Ok(())
    }

    pub fn update(&self, thread: &str, change: impl FnOnce(&mut Record)) -> Option<Record> {
        let mut rec = self.get(thread)?;
        change(&mut rec);
        self.save(&rec).ok()?;
        Some(rec)
    }

    pub fn remove(&self, thread: &str) {
        let _ = std::fs::remove_file(self.dir.join(format!("{thread}.json")));
        lock(&self.map).remove(thread);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const THREAD: &str = "01a2836b-fee1-7e72-a275-0e9764d429e7";
    pub const R9: &str = "cx01a2836bfee17e72a2750e9764d429e7";

    pub fn record(launch: &str, thread: &str) -> Record {
        Record { launch: launch.into(), thread: thread.into(), name: "n".into(), cwd: "/w".into(), model: "gpt-6-luna".into(), ..Record::default() }
    }

    pub fn store(dir: &std::path::Path) -> Store {
        Store::open(dir, &dir.join("session.key"), dir.join("sessions")).unwrap()
    }

    /// A record written before `phase` held `retired` and `stopped`.
    #[test]
    fn an_old_record_loads_with_the_phase_its_booleans_meant() {
        let old = |extra: &str| format!(r#"{{"launch":"l","thread":"{THREAD}","name":"n","cwd":"/w","model":"m","pinned":true,"created_ms":1{extra}}}"#);
        let phase = |extra: &str| Record::parse(old(extra).as_bytes()).unwrap().phase;
        assert_eq!(phase(""), Phase::Live);
        assert_eq!(phase(r#","stopped":true"#), Phase::Parked);
        assert_eq!(phase(r#","retired":true,"stopped":true"#), Phase::Retired);
        assert_eq!(phase(r#","phase":"parked""#), Phase::Parked);
    }

    #[test]
    fn a_thread_id_and_its_r9_id_map_both_ways_and_a_key_names_its_own_session() {
        assert_eq!(r9(THREAD).as_deref(), Some(R9));
        assert_eq!(thread_of(R9).as_deref(), Some(THREAD));
        assert_eq!(thread_of("cc01a2836bfee17e72a2750e9764d429e7"), None, "another platform's id");
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        s.save(&record("launch-a", THREAD)).unwrap();
        s.save(&record("launch-b", "01a2836b-3798-78c2-8dae-e2584065e782")).unwrap();
        assert_eq!(s.by_key(&s.key_of("launch-a")).unwrap().thread, THREAD);
        assert_eq!(s.by_key(&s.key_of("launch-nobody")), None, "signed but paired with no thread");
        assert_eq!(s.by_key("launch-a.00"), None);
        assert_eq!(store(dir.path()).all().len(), 2, "records and the secret survive a restart");
        assert_eq!(store(dir.path()).by_key(&s.key_of("launch-a")).unwrap().thread, THREAD);
    }
}
