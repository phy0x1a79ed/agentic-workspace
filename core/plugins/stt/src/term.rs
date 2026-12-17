//! The hot Claude Code process: `docker run -t` on a pseudo-terminal, its screen replayed into a
//! virtual terminal, and the pipe that carries audio to the stand-in `arecord`.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::io::unix::AsyncFd;
use tokio::io::AsyncWriteExt;
use tokio::net::unix::pipe;
use tokio::sync::{mpsc, watch, Notify};

use crate::screen::{self, Snapshot};

pub const CONTAINER: &str = "awm-stt";

/// Audio kept for a dictation that has not started listening yet: 10 s of 16 kHz s16le.
const PENDING_MAX: usize = 320_000;

/// The dictation as the recording flow sees it. [`Hot`] is the real one.
pub trait Term: Send + Sync {
    fn press(&self, keys: &[u8]);
    fn screen(&self) -> watch::Receiver<Snapshot>;
    /// A fresh pipe for one recording, so no audio of an earlier one is left in it.
    fn open_audio(&self) -> io::Result<Audio>;
    /// Drop the process: it is not in a state the next recording can start from.
    fn restart(&self);
}

/// The sending end of a recording's audio. It keeps at most [`PENDING_MAX`] bytes that the
/// pipe has not taken, and drops what comes after.
#[derive(Clone)]
pub struct Audio {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    pending: Arc<AtomicUsize>,
    taken: Arc<Notify>,
}

impl Audio {
    /// The sender, and the receiving end that a writer drains: it calls [`Audio::taken`] after each chunk.
    pub fn channel() -> (Audio, mpsc::UnboundedReceiver<Vec<u8>>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Audio { tx, pending: Arc::default(), taken: Arc::default() }, rx)
    }

    pub fn taken(&self, chunk_len: usize) {
        self.pending.fetch_sub(chunk_len, Ordering::Relaxed);
        self.taken.notify_waiters();
    }

    /// Resolves once the pipe has taken everything pushed so far.
    pub async fn drained(&self) {
        loop {
            let taken = self.taken.notified();
            if self.pending.load(Ordering::Relaxed) == 0 {
                return;
            }
            taken.await;
        }
    }

    pub fn push(&self, chunk: Vec<u8>) {
        if self.pending.load(Ordering::Relaxed) + chunk.len() > PENDING_MAX {
            return;
        }
        self.pending.fetch_add(chunk.len(), Ordering::Relaxed);
        let _ = self.tx.send(chunk);
    }
}

/// Where the process runs and what it runs from.
#[derive(Debug, Clone)]
pub struct Config {
    pub image: String,
    /// Holds `claude/` (the sign-in) and `audio/`.
    pub state: PathBuf,
    /// `--user` of the container, for a Docker that is not rootless.
    pub user: Option<String>,
}

impl Config {
    fn claude_dir(&self) -> PathBuf {
        self.state.join("claude")
    }

    fn audio_dir(&self) -> PathBuf {
        self.state.join("audio")
    }

    fn docker_args(&self) -> Vec<String> {
        let mount = |from: PathBuf, to: &str| format!("{}:{to}", from.display());
        let mut a: Vec<String> = ["run", "-it", "--rm", "--name", CONTAINER, "--cpus", "1", "--memory", "1g", "--memory-swap", "1g", "--pids-limit", "256", "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "-e", "HOME=/tmp"]
            .map(String::from)
            .into();
        if let Some(u) = &self.user {
            a.extend(["--user".into(), u.clone()]);
        }
        // The transcript Claude writes at start lands in a tmpfs, so nothing of it outlives the process.
        a.extend(["-v".into(), mount(self.claude_dir(), "/claude"), "-v".into(), mount(self.audio_dir(), "/audio"), "--tmpfs".into(), "/claude/projects:mode=1777".into(), self.image.clone()]);
        a.extend(
            ["claude", "--model", "haiku", "--safe-mode", "--tools", "", "--strict-mcp-config", "--disable-slash-commands", "--permission-mode", "dontAsk", "--settings", r#"{"voice":{"enabled":true,"mode":"hold"}}"#]
                .map(String::from),
        );
        a
    }
}

/// One run of the process. Dropping it ends the run.
pub struct Hot {
    master: Arc<AsyncFd<OwnedFd>>,
    screen: watch::Receiver<Snapshot>,
    audio_dir: PathBuf,
    done: watch::Receiver<bool>,
    kill: Arc<Notify>,
}

impl Hot {
    pub async fn spawn(cfg: &Config) -> anyhow::Result<Hot> {
        std::fs::create_dir_all(cfg.claude_dir())?;
        std::fs::create_dir_all(cfg.audio_dir())?;
        remove_container().await;
        let (master, slave) = open_pty()?;
        let mut cmd = tokio::process::Command::new("docker");
        cmd.args(cfg.docker_args()).stdin(slave.try_clone()?).stdout(slave.try_clone()?).stderr(slave).kill_on_drop(true);
        // docker needs a controlling terminal, and takes the window size from it.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        drop(cmd);
        // SAFETY: the descriptor is owned here and closes only with the AsyncFd.
        let master = Arc::new(unsafe { AsyncFd::register(master) }?);
        let (snap_tx, screen) = watch::channel(Snapshot::default());
        let (done_tx, done) = watch::channel(false);
        let kill = Arc::new(Notify::new());
        let reader = master.clone();
        let k = kill.clone();
        tokio::spawn(async move {
            let mut term = screen::terminal();
            let mut buf = vec![0u8; 16384];
            loop {
                tokio::select! {
                    _ = k.notified() => break,
                    r = read(&reader, &mut buf) => match r {
                        Ok(n) if n > 0 => {
                            term.process(&buf[..n]);
                            snap_tx.send_if_modified(|s| {
                                let now = screen::read(term.screen());
                                (*s != now) && { *s = now; true }
                            });
                        }
                        _ => break,
                    },
                }
            }
            let _ = child.kill().await;
            remove_container().await;
            let _ = done_tx.send(true);
        });
        Ok(Hot { master, screen, audio_dir: cfg.audio_dir(), done, kill })
    }

    /// Resolves once the process is gone.
    pub async fn gone(&self) {
        let mut d = self.done.clone();
        let _ = d.wait_for(|g| *g).await;
    }

    pub fn kill(&self) {
        self.kill.notify_one();
    }
}

impl Drop for Hot {
    fn drop(&mut self) {
        self.kill.notify_one();
    }
}

impl Term for Hot {
    fn press(&self, keys: &[u8]) {
        // A key is a few bytes: the terminal takes it at once, or the process is wedged.
        let _ = unsafe { libc::write(self.master.as_raw_fd(), keys.as_ptr().cast(), keys.len()) };
    }

    fn screen(&self) -> watch::Receiver<Snapshot> {
        self.screen.clone()
    }

    fn open_audio(&self) -> io::Result<Audio> {
        let path = self.audio_dir.join("pcm");
        let _ = std::fs::remove_file(&path);
        let name = CString::new(path.as_os_str().as_encoded_bytes())?;
        if unsafe { libc::mkfifo(name.as_ptr(), 0o666) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // Read and write at once, so the open does not wait for `arecord` and the reader sees no end.
        let sender = pipe::OpenOptions::new().read_write(true).open_sender(&path)?;
        let (audio, rx) = Audio::channel();
        tokio::spawn(feed(sender, rx, audio.clone()));
        Ok(audio)
    }

    fn restart(&self) {
        self.kill();
    }
}

async fn feed(mut pipe: pipe::Sender, mut rx: mpsc::UnboundedReceiver<Vec<u8>>, audio: Audio) {
    while let Some(chunk) = rx.recv().await {
        let ok = pipe.write_all(&chunk).await.is_ok();
        audio.taken(chunk.len());
        if !ok {
            break;
        }
    }
}

async fn read(fd: &AsyncFd<OwnedFd>, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        let mut ready = fd.readable().await?;
        match ready.try_io(|f| {
            let n = unsafe { libc::read(f.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
        }) {
            Ok(r) => return r,
            Err(_would_block) => continue,
        }
    }
}

fn open_pty() -> io::Result<(OwnedFd, OwnedFd)> {
    let ws = libc::winsize { ws_row: screen::ROWS, ws_col: screen::COLS, ws_xpixel: 0, ws_ypixel: 0 };
    let (mut m, mut s): (RawFd, RawFd) = (0, 0);
    if unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), &ws) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let (m, s) = unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
    unsafe {
        let flags = libc::fcntl(m.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(m.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
    Ok((m, s))
}

/// A container left by an earlier run holds the name.
async fn remove_container() {
    let _ = tokio::process::Command::new("docker").args(["rm", "-f", CONTAINER]).output().await;
}
