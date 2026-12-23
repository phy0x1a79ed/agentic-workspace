//! The terminal: a tmux client on a pty, attached to a tmux session that Houston names, one per scope and one for the node.
//!
//! The tmux server holds the sessions, so it must outlive this plugin: it starts in a transient systemd
//! scope of its own, where a restart of the plugin's unit does not reach it. Closing the pty only
//! detaches the client.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;

const CHUNK: usize = 16 * 1024;
const QUEUE: usize = 64;
const PREFIX: &str = "houston";
const NAME_MAX: usize = 160;
const SHELLS: [&str; 5] = ["bash", "zsh", "fish", "sh", "dash"];

/// The name of a tmux session of Houston's, `houston` or `houston-…`: nothing in it is a target's syntax or an option, and
/// no other session of the node has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name(String);

impl Name {
    pub fn new(name: &str) -> Option<Name> {
        let ours = name == PREFIX || name.strip_prefix(PREFIX).is_some_and(|rest| rest.starts_with('-'));
        let plain = name.len() <= NAME_MAX && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
        (ours && plain).then(|| Name(name.into()))
    }

    /// The name as a target that means this session alone. A bare one also matches a longer name that starts with it.
    fn target(&self) -> String {
        format!("={}", self.0)
    }
}

/// Which tmux server to use: the node's own, or the one named by `-L` (for a test).
#[derive(Clone, Default)]
pub struct Tmux {
    pub socket: Option<String>,
}

/// A variable that carries this plugin's tokens or awm's own settings stays out of the shell.
fn secret_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    up.starts_with("AWM_") || ["TOKEN", "SECRET", "PASSWORD", "_KEY", "KEY_FILE"].iter().any(|w| up.contains(w))
}

impl Tmux {
    fn env() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
        let kept = std::env::vars_os().filter(|(k, _)| !secret_name(&k.to_string_lossy()));
        kept.chain([("TERM".into(), "xterm-256color".into())]).collect()
    }

    fn args(&self, args: &[&str]) -> Vec<String> {
        let socket = self.socket.iter().flat_map(|s| ["-L".to_string(), s.clone()]);
        ["-u".to_string()].into_iter().chain(socket).chain(args.iter().map(|a| a.to_string())).collect()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("tmux");
        cmd.env_clear().envs(Self::env()).args(self.args(args));
        cmd
    }

    /// Make sure the server and the session are there. A new server starts in a scope of its own.
    pub fn ensure(&self, name: &Name, cwd: &Path) -> std::io::Result<()> {
        let quiet = |cmd: &mut Command| cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success());
        if quiet(&mut self.command(&["has-session", "-t", &name.target()]))? {
            return Ok(());
        }
        let cwd = cwd.to_string_lossy();
        let new = ["new-session", "-d", "-s", &name.0, "-c", &cwd];
        let mut scoped = Command::new("systemd-run");
        scoped.env_clear().envs(Self::env()).args(["--user", "--scope", "--quiet", "--collect", "--description=houston terminal", "--", "tmux"]).args(self.args(&new));
        if quiet(&mut scoped).unwrap_or(false) {
            return Ok(());
        }
        // No user systemd here: a session of its own is the most that is left.
        let mut plain = self.command(&new);
        // SAFETY: setsid runs in the child between fork and exec and touches no memory of the parent.
        unsafe { plain.pre_exec(|| if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) }) };
        quiet(&mut plain)?.then_some(()).ok_or_else(|| std::io::Error::other("tmux did not start"))
    }

    /// Whether the session runs.
    pub fn runs(&self, name: &Name) -> std::io::Result<bool> {
        Ok(self.command(&["has-session", "-t", &name.target()]).output()?.status.success())
    }

    /// End the session and all that runs in it.
    pub fn end(&self, name: &Name) -> std::io::Result<()> {
        self.command(&["kill-session", "-t", &name.target()]).output().map(|_| ())
    }

    /// Whether the session's pane shows a shell's prompt, and no program that reads the keys itself.
    pub fn at_prompt(&self, name: &Name) -> bool {
        let shown = self.command(&["display-message", "-p", "-t", &format!("{}:", name.target()), "#{pane_current_command}"]).output();
        shown.is_ok_and(|o| SHELLS.contains(&String::from_utf8_lossy(&o.stdout).trim()))
    }

    /// End the server of a named socket, for a test to clean up. The node's own server is never touched.
    #[cfg(test)]
    pub fn kill_server(&self) {
        if self.socket.is_some() {
            let _ = self.command(&["kill-server"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
}

/// A client on a pty. Dropping it detaches the client and leaves the session.
pub struct Pty {
    master: OwnedFd,
    child: Arc<Mutex<Child>>,
    input: std::sync::mpsc::SyncSender<Vec<u8>>,
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_col: cols.max(1), ws_row: rows.max(1), ws_xpixel: 0, ws_ypixel: 0 }
}

impl Pty {
    /// The client, and the terminal's bytes, which end when the client ends.
    pub fn attach(tmux: &Tmux, name: &Name, cwd: &Path, cols: u16, rows: u16) -> std::io::Result<(Pty, mpsc::Receiver<Vec<u8>>)> {
        tmux.ensure(name, cwd)?;
        let size = winsize(cols, rows);
        let pty = nix::pty::openpty(Some(&size), None).map_err(std::io::Error::from)?;
        let mut cmd = tmux.command(&["attach-session", "-t", &name.target()]);
        let (slave_in, slave_out, slave_err) = (pty.slave.try_clone()?, pty.slave.try_clone()?, pty.slave);
        cmd.stdin(Stdio::from(slave_in)).stdout(Stdio::from(slave_out)).stderr(Stdio::from(slave_err));
        // SAFETY: setsid and the ioctl run in the child between fork and exec, on its own descriptor 0.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            })
        };
        let child = Arc::new(Mutex::new(cmd.spawn()?));
        drop(cmd);
        let (mut reader, mut writer) = (File::from(pty.master.try_clone()?), File::from(pty.master.try_clone()?));
        let (tx, output) = mpsc::channel::<Vec<u8>>(QUEUE);
        let reaper = child.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; CHUNK];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.blocking_send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
            let _ = reaper.lock().map(|mut c| c.kill().and_then(|_| c.wait()));
        });
        let (input, typed) = std::sync::mpsc::sync_channel::<Vec<u8>>(QUEUE);
        std::thread::spawn(move || {
            while let Ok(bytes) = typed.recv() {
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
        });
        Ok((Pty { master: pty.master, child, input }, output))
    }

    /// Type bytes. False when the queue is full or the client is gone.
    pub fn write(&self, bytes: Vec<u8>) -> bool {
        self.input.try_send(bytes).is_ok()
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let size = winsize(cols, rows);
        // SAFETY: the descriptor is the open master and `size` lives through the call.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &size) };
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A tmux server of the test's own, on its own socket, ended when the test ends.
    struct Own(Tmux);

    impl Own {
        fn new(name: &str) -> Own {
            Own(Tmux { socket: Some(format!("houston-test-{name}-{}", std::process::id())) })
        }
    }

    impl Drop for Own {
        fn drop(&mut self) {
            self.0.kill_server();
        }
    }

    fn name(name: &str) -> Name {
        Name::new(name).unwrap()
    }

    /// Read the terminal's bytes until the pane of `houston-p-s`, as tmux draws it, shows `want`.
    async fn until(own: &Own, out: &mut mpsc::Receiver<Vec<u8>>, want: &str) -> String {
        let mut pane = String::new();
        let wait = async {
            loop {
                pane = String::from_utf8_lossy(&own.0.command(&["capture-pane", "-p", "-t", "=houston-p-s:"]).output().unwrap().stdout).into_owned();
                if pane.contains(want) {
                    return pane.clone();
                }
                let _ = tokio::time::timeout(Duration::from_millis(100), out.recv()).await;
            }
        };
        match tokio::time::timeout(Duration::from_secs(15), wait).await {
            Ok(pane) => pane,
            Err(_) => panic!("never saw {want:?} in the pane:\n{pane}"),
        }
    }

    fn cgroup(pid: &str) -> String {
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default()
    }

    #[test]
    fn a_name_is_houstons_and_holds_no_target_syntax() {
        for good in ["houston", "houston-lab_x-fix_a_b"] {
            assert!(Name::new(good).is_some(), "{good}");
        }
        for bad in ["", "main", "houstonx", "houston-a:1", "houston-a.0", "houston-*", "=houston", "-houston", "houston-a b", "houston-é"] {
            assert!(Name::new(bad).is_none(), "{bad}");
        }
    }

    #[tokio::test]
    async fn the_shell_outlives_the_page_and_runs_clean_and_resizes() {
        let own = Own::new("a");
        std::env::set_var("AWM_HOUSTON_TEST_TOKEN", "leak");
        std::env::set_var("SOME_API_KEY", "leak");
        let dir = tempfile::tempdir().unwrap();
        let (pty, mut out) = Pty::attach(&own.0, &name("houston-p-s"), dir.path(), 100, 30).unwrap();
        pty.write(b"echo mark-$((6*7)); echo env-[$(env | grep -e AWM_HOUSTON -e SOME_API -e leak | cut -d= -f1 | tr -d '\\n')]; echo size-$(stty size | tr -d ' ')\r".to_vec());
        let pane = until(&own, &mut out, "size-29100").await;
        assert!(pane.contains("mark-42\n") && pane.contains("env-[]"), "the plugin's own AWM_ and key variables stay out of the shell:\n{pane}");
        pty.resize(60, 12);
        // tmux tells the shell of the new size a moment after it takes it, so ask again until the shell says it.
        let asked = async {
            loop {
                pty.write(b"echo size-$(stty size | tr -d ' ')\r".to_vec());
                let pane = until(&own, &mut out, "size-").await;
                if pane.contains("size-1160") {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(15), asked).await.expect("the shell never saw the new size");

        let server = String::from_utf8(own.0.command(&["display-message", "-p", "#{pid}"]).output().unwrap().stdout).unwrap();
        let (server, mine) = (cgroup(server.trim()), cgroup("self"));
        if Command::new("systemd-run").arg("--version").output().is_ok() {
            assert_ne!(server, mine, "the server is in the scope of its own, not the plugin's");
        }

        drop(pty);
        let sessions = || {
            let listed = own.0.command(&["list-sessions", "-F", "#{session_name} #{session_path}"]).output().unwrap().stdout;
            String::from_utf8(listed).unwrap().lines().map(str::to_string).collect::<Vec<_>>()
        };
        let (here, there) = (dir.path().display().to_string(), tempfile::tempdir().unwrap());
        assert_eq!(sessions(), [format!("houston-p-s {here}")], "closing the page detaches and keeps the session");
        let (again, mut out) = Pty::attach(&own.0, &name("houston-p-s"), there.path(), 80, 24).unwrap();
        until(&own, &mut out, "mark-42").await;
        assert!(own.0.at_prompt(&name("houston-p-s")));
        again.write(b"cat\r".to_vec());
        let reads = async { while own.0.at_prompt(&name("houston-p-s")) { tokio::time::sleep(Duration::from_millis(50)).await } };
        tokio::time::timeout(Duration::from_secs(15), reads).await.expect("a program that reads the keys is no prompt");
        let _node = Pty::attach(&own.0, &name("houston"), there.path(), 80, 24).unwrap();
        assert_eq!(sessions(), [format!("houston {}", there.path().display()), format!("houston-p-s {here}")], "the node's own is another session");
        own.0.end(&name("houston-p")).unwrap();
        assert!(own.0.runs(&name("houston-p-s")).unwrap(), "a name ends only the session that has it whole");
        own.0.end(&name("houston-p-s")).unwrap();
        assert_eq!(["houston-p-s", "houston"].map(|n| own.0.runs(&name(n)).unwrap()), [false, true]);
    }

    #[tokio::test]
    async fn a_shell_that_exits_closes_the_output() {
        let own = Own::new("b");
        let dir = tempfile::tempdir().unwrap();
        let (pty, mut out) = Pty::attach(&own.0, &name("houston"), dir.path(), 80, 24).unwrap();
        pty.write(b"exit\r".to_vec());
        let ended = tokio::time::timeout(Duration::from_secs(15), async { while out.recv().await.is_some() {} }).await;
        assert!(ended.is_ok(), "the output closes when the session ends");
    }
}
