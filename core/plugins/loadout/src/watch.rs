//! inotify on the folders the shared layer comes from and goes to, so a change is rendered when it
//! happens. inotify is not recursive, so the caller names every folder and names them again after
//! each change. A folder such as Claude's home is busy with files that matter nothing here, so a
//! folder lists the names that count.

use std::collections::HashMap;
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tokio::io::unix::AsyncFd;
use tokio::io::Interest;

use crate::paths::Paths;

const MASK: u32 = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_TO | libc::IN_MOVED_FROM | libc::IN_CLOSE_WRITE | libc::IN_DELETE_SELF | libc::IN_ONLYDIR;

/// The names in a folder whose change matters. An empty list means any name.
type Names = &'static [&'static str];

pub struct Watch {
    fd: AsyncFd<OwnedFd>,
    names: Mutex<HashMap<i32, Names>>,
}

impl Watch {
    pub fn new() -> io::Result<Self> {
        // SAFETY: inotify_init1 takes flags and returns a new fd or -1.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the kernel just returned this fd and nothing else owns it.
        let fd = unsafe { AsyncFd::register_with_interest(OwnedFd::from_raw_fd(raw), Interest::READABLE)? };
        Ok(Self { fd, names: Mutex::default() })
    }

    /// Watch each folder that exists. A folder already watched keeps its one watch.
    pub fn add(&self, dirs: &[(PathBuf, Names)]) {
        for (dir, names) in dirs {
            let Ok(c) = CString::new(dir.as_os_str().as_bytes()) else { continue };
            // SAFETY: the fd is ours and `c` is a NUL-terminated path.
            let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), MASK) };
            if wd >= 0 {
                self.names.lock().unwrap_or_else(|p| p.into_inner()).insert(wd, names);
            }
        }
    }

    /// Wait until a name that matters changes, and take every event that is waiting.
    pub async fn changed(&self) -> io::Result<()> {
        loop {
            let mut ready = self.fd.readable().await?;
            let mut buf = [0u8; 8192];
            let read = ready.try_io(|fd| {
                // SAFETY: the buffer is ours and the length is its size.
                let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
            });
            match read {
                Ok(Ok(n)) if self.matters(&buf[..n]) => return Ok(()),
                Ok(Ok(_)) | Err(_) => {}
                Ok(Err(e)) => return Err(e),
            }
        }
    }

    /// Whether any event of a buffer of `inotify_event` records names something that matters.
    fn matters(&self, mut buf: &[u8]) -> bool {
        const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
        let names = self.names.lock().unwrap_or_else(|p| p.into_inner());
        while buf.len() >= HEAD {
            let wd = i32::from_ne_bytes(buf[0..4].try_into().unwrap_or_default());
            let mask = u32::from_ne_bytes(buf[4..8].try_into().unwrap_or_default());
            let len = u32::from_ne_bytes(buf[12..16].try_into().unwrap_or_default()) as usize;
            let end = (HEAD + len).min(buf.len());
            let name = String::from_utf8_lossy(&buf[HEAD..end]);
            let name = name.trim_end_matches('\0');
            let wanted = names.get(&wd).is_none_or(|n| n.is_empty() || n.contains(&name) || name.is_empty());
            if mask & libc::IN_Q_OVERFLOW != 0 || wanted {
                return true;
            }
            buf = &buf[end..];
        }
        false
    }
}

/// Every folder whose change could change a rendered file or a synced one, with the names in it
/// that matter.
pub fn folders(paths: &Paths) -> Vec<(PathBuf, Names)> {
    let mut out: Vec<(PathBuf, Names)> = vec![
        (paths.claude.clone(), &["CLAUDE.md", "skills"]),
        (paths.workspace.clone(), &["AGENTS.md", "CLAUDE.md"]),
        (paths.codex.clone(), &["AGENTS.md", "skills"]),
        (paths.dsh.clone(), &["global-instructions.md", "skills"]),
        (paths.codex.join("skills"), &[]),
        (paths.dsh.join("skills"), &[]),
    ];
    tree(&paths.skills(), &mut out);
    out
}

fn tree(dir: &Path, out: &mut Vec<(PathBuf, Names)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    out.push((dir.to_path_buf(), &[]));
    for e in entries.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            tree(&e.path(), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn only_a_name_that_matters_wakes_the_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let watch = Watch::new().unwrap();
        watch.add(&[(tmp.path().to_path_buf(), &["CLAUDE.md"])]);
        std::fs::write(tmp.path().join("history.jsonl"), "noise").unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(200), watch.changed()).await.is_err(), "noise woke the wait");
        std::fs::write(tmp.path().join("CLAUDE.md"), "x").unwrap();
        tokio::time::timeout(Duration::from_secs(5), watch.changed()).await.expect("an event").unwrap();
    }
}
