//! Each session's own changes to its MCP list: the tools it loaded beside the node's pick, and
//! the picked tools it unloaded. Kept by session id on disk, so a resumed session and a gateway
//! restart keep them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

const FILE: &str = "session-tools.json";
/// A session whose list has not changed for this long is forgotten.
const KEEP_DAYS: i64 = 60;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Changes {
    pub load: BTreeSet<String>,
    pub hide: BTreeSet<String>,
    /// The UTC day of the last change.
    pub day: String,
}

pub struct SessionTools {
    path: PathBuf,
    sessions: Mutex<BTreeMap<String, Changes>>,
}

impl SessionTools {
    pub fn open(state: &Path) -> Self {
        let path = state.join(FILE);
        let mut sessions: BTreeMap<String, Changes> =
            std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let oldest = (chrono::Utc::now() - chrono::Duration::days(KEEP_DAYS)).format("%Y-%m-%d").to_string();
        sessions.retain(|_, c| c.day >= oldest);
        Self { path, sessions: Mutex::new(sessions) }
    }

    pub fn of(&self, session: &str) -> Changes {
        self.sessions.lock().unwrap_or_else(|p| p.into_inner()).get(session).cloned().unwrap_or_default()
    }

    /// Put `tool` on the session's list (`load`) or take it off (`!load`).
    pub fn set(&self, session: &str, tool: &str, load: bool) {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let c = sessions.entry(session.to_string()).or_default();
        let (add, drop) = if load { (&mut c.load, &mut c.hide) } else { (&mut c.hide, &mut c.load) };
        add.insert(tool.to_string());
        drop.remove(tool);
        c.day = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let tmp = self.path.with_extension("json.tmp");
        let written = serde_json::to_string_pretty(&*sessions).map_err(std::io::Error::other).and_then(|t| std::fs::write(&tmp, t)).and_then(|_| std::fs::rename(&tmp, &self.path));
        if let Err(e) = written {
            tracing::warn!("{}: {e}", self.path.display());
        }
    }
}
