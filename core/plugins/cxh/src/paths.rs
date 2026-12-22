//! Where cxh keeps its state and finds Codex, read once from the environment.

use std::path::PathBuf;

/// The one Codex release the plugin drives: part of the app-server interface is experimental.
pub const CODEX_VERSION: &str = "0.178.0";

#[derive(Debug, Clone)]
pub struct Paths {
    pub awm_dir: PathBuf,
    pub workspace: PathBuf,
    /// `<AWM_DIR>/services/cxh`: the socket, the logs, the session records and the signing secret.
    pub state_dir: PathBuf,
    /// `CXH_CODEX_HOME`, else Codex's own default home.
    pub codex_home: Option<PathBuf>,
    pub codex_bin: PathBuf,
    /// The `awm` binary that Codex runs as each thread's MCP server.
    pub awm_bin: PathBuf,
    /// Where a session with no scope starts, shared with cch.
    pub lobby_dir: PathBuf,
}

fn var(name: &str) -> Option<PathBuf> {
    std::env::var(name).ok().filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn home() -> PathBuf {
    var("HOME").unwrap_or_else(|| PathBuf::from("/"))
}

impl Paths {
    pub fn from_env() -> Self {
        let awm_dir = awm_plugin_sdk::config::awm_dir();
        let user = home();
        let awm_bin = var("CXH_AWM_BIN").unwrap_or_else(|| {
            let local = user.join(".local/bin/awm");
            if local.exists() { local } else { PathBuf::from("awm") }
        });
        Self {
            workspace: awm_plugin_sdk::config::workspace_root(),
            state_dir: var("CXH_STATE_DIR").unwrap_or_else(|| awm_dir.join("services").join("cxh")),
            codex_home: var("CXH_CODEX_HOME"),
            codex_bin: var("CXH_CODEX_BIN")
                .unwrap_or_else(|| user.join(".local/lib/codex").join(CODEX_VERSION).join("bin/codex")),
            awm_bin,
            lobby_dir: var("AWM_CX_LOBBY").unwrap_or_else(|| user.join(".local/state/awm/lobby")),
            awm_dir,
        }
    }

    /// The folder Codex reads its config, sign-in and `hooks.json` from.
    pub fn home_dir(&self) -> PathBuf {
        self.codex_home.clone().unwrap_or_else(|| home().join(".codex"))
    }

    /// The session's plan doc, named by its launch id, which its instructions hold from the start.
    pub fn plan_doc(&self, launch: &str) -> PathBuf {
        self.home_dir().join("plans").join(format!("{launch}.md"))
    }

    pub fn socket(&self) -> PathBuf {
        self.state_dir.join("app.sock")
    }

    pub fn server_log(&self) -> PathBuf {
        self.state_dir.join("app-server.log")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.state_dir.join("sessions")
    }

    pub fn secret(&self) -> PathBuf {
        self.state_dir.join("session.key")
    }

    pub fn spool(&self) -> PathBuf {
        self.state_dir.join("unsent.jsonl")
    }

    pub fn promises_dir(&self) -> PathBuf {
        self.state_dir.join("pending")
    }

    pub fn revive_record(&self) -> PathBuf {
        self.state_dir.join("revive.json")
    }

    /// One file per session, written by the hooks, holding the model the session last named.
    pub fn hook_state_dir(&self) -> PathBuf {
        self.state_dir.join("hook-state")
    }

    /// This binary as the hook command and the `open` command name it.
    pub fn cxh_bin(&self) -> PathBuf {
        self.awm_dir.join("bin").join("cxh")
    }

    /// The release's tracked hooks in the deployed checkout.
    pub fn tracked_hooks(&self) -> PathBuf {
        self.workspace.join("core/hooks")
    }

    /// `codex resume <thread> --remote unix://<socket>`: how a person opens a session in a terminal.
    pub fn open_command(&self, thread: &str) -> String {
        let home = self.codex_home.as_ref().map(|h| format!("CODEX_HOME={} ", h.display())).unwrap_or_default();
        format!("{home}{} resume {thread} --remote unix://{}", self.codex_bin.display(), self.socket().display())
    }

    #[cfg(test)]
    pub fn under(dir: &std::path::Path) -> Self {
        Self {
            awm_dir: dir.join("awm"),
            workspace: dir.join("ws"),
            state_dir: dir.join("state"),
            codex_home: Some(dir.join("codex-home")),
            codex_bin: dir.join("codex"),
            awm_bin: PathBuf::from("/bin/awm"),
            lobby_dir: dir.join("lobby"),
        }
    }
}
