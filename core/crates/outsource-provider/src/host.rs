//! Where a provider's work dirs and instances live. Every file operation on them is a shell
//! script run there: `sh -s` on this host, or one `ssh -o BatchMode=yes` riding the host's
//! ControlMaster. BatchMode turns a dead master into a failed call instead of a login prompt.

use crate::jobs::{is_local_route, q};
use anyhow::bail;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Semaphore;

/// Most scripts this process runs at once on one ssh destination.
const SESSIONS: usize = 4;
/// Most long scripts (copies, image pulls) this process runs at once on one ssh destination. They
/// share its one connection, so more gain no speed, and the other sessions stay free for short calls.
const COPIES: usize = 2;

/// The process-wide limit named `key`, made with `n` permits the first time it is asked for.
fn limit(key: String, n: usize) -> Arc<Semaphore> {
    static LIMITS: Mutex<Option<HashMap<String, Arc<Semaphore>>>> = Mutex::new(None);
    LIMITS.lock().unwrap().get_or_insert_default().entry(key).or_insert_with(|| Arc::new(Semaphore::new(n))).clone()
}

/// What a script run printed, and whether it exited zero.
pub struct Ran {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Default)]
pub struct Host {
    ssh: Option<String>,
    /// Shared by every `Host` of the same destination.
    sessions: Option<Arc<Semaphore>>,
}

impl Host {
    /// `None` is this host; `Some` is an ssh destination, e.g. `fir`.
    pub fn new(ssh: Option<String>) -> Host {
        let sessions = ssh.as_ref().map(|s| limit(format!("session {s}"), SESSIONS));
        Host { ssh, sessions }
    }

    pub fn is_local(&self) -> bool {
        self.ssh.is_none()
    }

    fn command(&self) -> Command {
        match &self.ssh {
            None => {
                let mut c = Command::new("sh");
                c.arg("-s");
                c
            }
            Some(dest) => {
                let mut c = Command::new("ssh");
                c.args(["-o", "BatchMode=yes", dest, "sh -s"]);
                c
            }
        }
    }

    /// Whether a call there rides a login that is already open. It asks the ControlMaster's socket
    /// here, so it opens no connection and nothing can prompt.
    pub async fn signed_in(&self) -> bool {
        let Some(dest) = &self.ssh else { return true };
        let check = Command::new("ssh").args(["-O", "check", dest]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
        check.is_ok_and(|s| s.success())
    }

    /// Runs `script` there and returns its stdout. Dropping the future kills the run.
    pub async fn sh(&self, script: &str) -> anyhow::Result<String> {
        let ran = self.run(script).await?;
        if !ran.ok {
            bail!("{}", ran.stderr.trim());
        }
        Ok(ran.stdout)
    }

    /// Like `sh`, for a script that copies over `route` or pulls an image: it first waits for one
    /// of the `COPIES` of this host, or, when run here, of `route`.
    pub async fn sh_long(&self, route: &str, script: &str) -> anyhow::Result<String> {
        let dest = self.ssh.as_deref().unwrap_or(route);
        let _copy = match is_local_route(dest) {
            true => None,
            false => Some(limit(format!("copy {dest}"), COPIES).acquire_owned().await?),
        };
        self.sh(script).await
    }

    /// Like `sh`, but a script that exits nonzero still returns what it printed.
    pub async fn run(&self, script: &str) -> anyhow::Result<Ran> {
        let _session = match &self.sessions {
            Some(s) => Some(s.acquire().await?),
            None => None,
        };
        let mut child = self
            .command()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let feed = async move { stdin.write_all(script.as_bytes()).await };
        let (fed, out) = tokio::join!(feed, child.wait_with_output());
        let out = out?;
        let ran = Ran {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        };
        if ran.ok {
            fed?;
        }
        Ok(ran)
    }

    /// The regular files under `path` (a symlink at `path` itself is followed) as relative path
    /// and bytes; a file lists itself as `""`. Fails when `path` is missing.
    pub async fn files(&self, path: &Path) -> anyhow::Result<Vec<(String, u64)>> {
        let out = self.sh(&format!("find -H {} -type f -printf '%P\\t%s\\n'", q(&path.to_string_lossy()))).await?;
        let mut files: Vec<(String, u64)> = out
            .lines()
            .filter_map(|l| l.rsplit_once('\t'))
            .map(|(p, s)| (p.to_string(), s.parse().unwrap_or(0)))
            .collect();
        files.sort();
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_host_never_prompts() {
        let c = Host::new(Some("fir".into())).command();
        let argv: Vec<_> = c.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(c.as_std().get_program(), "ssh");
        assert_eq!(argv, ["-o", "BatchMode=yes", "fir", "sh -s"]);
    }
}
