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
    /// The session started in plan mode and has not left it.
    #[serde(default)]
    pub plan_mode: bool,
    /// The rollout file Codex writes, which the transcript archive reads.
    pub rollout: Option<String>,
    pub created_ms: i64,
    /// Archived: the thread is gone from the server until a resume unarchives it.
    #[serde(default)]
    pub retired: bool,
    /// Stopped with `keep`: unloaded, still resumable.
    #[serde(default)]
    pub stopped: bool,
}

impl Record {
    /// Neither retired nor parked with `stop keep`.
    pub fn is_live(&self) -> bool {
        !self.retired && !self.stopped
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
            match serde_json::from_slice::<Record>(&bytes) {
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
