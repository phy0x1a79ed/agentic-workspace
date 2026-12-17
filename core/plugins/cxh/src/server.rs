//! The one Codex app-server of this node: found or started on a private socket, checked against
//! the pinned version, and kept connected.
//!
//! The server outlives the plugin. A plugin restart reconnects to it, so a turn in flight is not
//! cut, and a person's `codex resume --remote` terminal keeps working.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, Mutex};

use crate::paths::{Paths, CODEX_VERSION};
use crate::rpc::{Rpc, RpcError};
use crate::threads::{Effect, Tracker};

const SOCKET_WAIT: Duration = Duration::from_secs(90);

pub struct Server {
    paths: Paths,
    conn: Mutex<Option<Arc<Rpc>>>,
    pub tracker: Arc<Tracker>,
    effects: mpsc::UnboundedSender<Effect>,
}

/// Why the server is not there to use.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Unavailable(pub String);

/// What a harness's own server inherits from this service. The rest stays out of its sessions:
/// the service's hub token, its sockets and the proxy that holds it to the plugin's hosts.
fn inherited(name: &str) -> bool {
    const NAMES: [&str; 16] = [
        "PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "TZ", "TMPDIR", "XDG_RUNTIME_DIR", "TERM",
        "AWM_DIR", "AWM_WORKSPACE", "AWM_HUB_URL", "AWM_PORT", "AWM_NODE_NAME",
    ];
    NAMES.contains(&name) || name.starts_with("CXH_")
}

impl From<RpcError> for Unavailable {
    fn from(e: RpcError) -> Self {
        Self(e.to_string())
    }
}

/// `codex-cli 0.178.0` as `0.178.0`.
fn version_in(text: &str) -> Option<&str> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).find(|w| w.matches('.').count() == 2)
}

/// Refuse any release but the pinned one, naming both.
pub fn check_version(found: &str, source: &str) -> Result<(), Unavailable> {
    match version_in(found) {
        Some(CODEX_VERSION) => Ok(()),
        other => Err(Unavailable(format!(
            "{source} is Codex {}, and cxh drives only Codex {CODEX_VERSION}: part of the app-server interface is experimental",
            other.unwrap_or("of unknown version")
        ))),
    }
}

impl Server {
    pub fn new(paths: Paths, effects: mpsc::UnboundedSender<Effect>) -> Self {
        Self { paths, conn: Mutex::new(None), tracker: Arc::default(), effects }
    }

    /// The connection if one is open. It starts nothing.
    pub async fn peek(&self) -> Option<Arc<Rpc>> {
        self.conn.lock().await.clone().filter(|r| !r.is_closed())
    }

    /// The server pid recorded at its start, if that process still runs.
    pub fn pid(&self) -> Option<u32> {
        let pid: u32 = std::fs::read_to_string(self.paths.state_dir.join("app-server.pid")).ok()?.trim().parse().ok()?;
        Path::new(&format!("/proc/{pid}")).exists().then_some(pid)
    }

    /// A connection to a running server, starting the server when none runs and `spawn` is set.
    /// The flag says this call made the connection, so the caller sets up what a new one needs.
    pub async fn connect(&self, spawn: bool) -> Result<(Arc<Rpc>, bool), Unavailable> {
        let mut held = self.conn.lock().await;
        if let Some(rpc) = held.clone().filter(|r| !r.is_closed()) {
            return Ok((rpc, false));
        }
        let socket = self.paths.socket();
        let rpc = match Rpc::connect(&socket).await {
            Ok(rpc) => rpc,
            Err(e) if !spawn => return Err(e.into()),
            Err(_) => {
                self.spawn().await?;
                Rpc::connect(&socket).await?
            }
        };
        check_version(&rpc.agent, "the running Codex server")?;
        self.watch(&rpc);
        *held = Some(rpc.clone());
        Ok((rpc, true))
    }

    /// Feed the connection's notifications to the tracker until it closes.
    fn watch(&self, rpc: &Arc<Rpc>) {
        let (mut sub, tracker, effects, conn) = (rpc.subscribe(), self.tracker.clone(), self.effects.clone(), rpc.clone());
        tracker.clear();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    n = sub.recv() => match n {
                        Ok(n) => {
                            if let Some(e) = tracker.apply(&n) {
                                let _ = effects.send(e);
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => tracing::warn!("cxh: {n} server notices were dropped"),
                        Err(_) => break,
                    },
                    () = conn.closed() => break,
                }
            }
            tracker.clear();
        });
    }

    async fn spawn(&self) -> Result<(), Unavailable> {
        let bin = &self.paths.codex_bin;
        let out = std::process::Command::new(bin)
            .arg("--version")
            .output()
            .map_err(|e| Unavailable(format!("cannot run {}: {e}", bin.display())))?;
        check_version(&String::from_utf8_lossy(&out.stdout), &bin.display().to_string())?;
        std::fs::create_dir_all(&self.paths.state_dir).map_err(|e| Unavailable(e.to_string()))?;
        // Codex refuses a socket whose folder others could write to.
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.paths.state_dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| Unavailable(e.to_string()))?;
        }
        let socket = self.paths.socket();
        let _ = std::fs::remove_file(&socket);
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.paths.server_log())
            .map_err(|e| Unavailable(format!("{}: {e}", self.paths.server_log().display())))?;
        let mut cmd = std::process::Command::new(bin);
        cmd.env_clear()
            .envs(std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(inherited)))
            .env("AWM_HARNESS", crate::app::PLATFORM)
            .args(["app-server", "--listen", &format!("unix://{}", socket.display())])
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone().map_err(|e| Unavailable(e.to_string()))?)
            .stderr(log);
        if let Some(home) = &self.paths.codex_home {
            std::fs::create_dir_all(home).map_err(|e| Unavailable(format!("{}: {e}", home.display())))?;
            cmd.env("CODEX_HOME", home);
        }
        // SAFETY: setsid runs between fork and exec and touches only this process's session.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|e| Unavailable(format!("cannot start {}: {e}", bin.display())))?;
        let _ = std::fs::write(self.paths.state_dir.join("app-server.pid"), child.id().to_string());
        // Reap it when it exits. It is not killed with the plugin.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        let deadline = tokio::time::Instant::now() + SOCKET_WAIT;
        while tokio::net::UnixStream::connect(&socket).await.is_err() {
            if tokio::time::Instant::now() >= deadline {
                return Err(Unavailable(format!("the Codex server did not open {} in {} s; see {}", socket.display(), SOCKET_WAIT.as_secs(), self.paths.server_log().display())));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pinned_release_runs_and_a_refusal_names_both() {
        assert!(check_version("codex-cli 0.178.0\n", "x").is_ok());
        assert!(check_version("awm_cxh/0.178.0 (Ubuntu 24.4.0; x86_64) unknown", "x").is_ok());
        let e = check_version("codex-cli 0.162.1", "/h/.local/bin/codex").unwrap_err().0;
        assert!(e.contains("0.162.1") && e.contains(CODEX_VERSION) && e.contains("/h/.local/bin/codex"), "{e}");
        assert!(check_version("", "x").unwrap_err().0.contains("unknown"));
    }
}
