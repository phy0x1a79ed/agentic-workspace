//! The local backend: each job runs detached from the provider in its own session, so a job
//! outlives a dropped link or a restarted provider. With `taskset` on the host, a job is pinned
//! to as many cores as it was granted, the least loaded ones.

use crate::backend::{run_line, Backend, DoneTx, JobSpec};
use async_trait::async_trait;
use outsource_proto::{PromiseId, Resources};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::unix::AsyncFd;
use tokio::io::Interest;
use tokio::process::Command;

struct Job {
    pid: i32,
    cancelled: Arc<AtomicBool>,
}

pub struct LocalBackend {
    done: DoneTx,
    jobs: Arc<Mutex<HashMap<PromiseId, Job>>>,
    /// Jobs pinned to each core; empty when the host has no `taskset`.
    cores: Arc<Mutex<Vec<u32>>>,
}

impl LocalBackend {
    pub fn new(done: DoneTx) -> Self {
        let n = crate::jobs::find_on_path("taskset", &[]).map_or(0, |_| std::thread::available_parallelism().map_or(1, |n| n.get()));
        LocalBackend { done, jobs: Default::default(), cores: Arc::new(Mutex::new(vec![0; n])) }
    }

    /// The `want` least loaded cores, taken; none when pinning would not narrow the job.
    fn pin(&self, want: usize) -> Vec<usize> {
        let mut loads = self.cores.lock().unwrap();
        if want == 0 || want >= loads.len() {
            return vec![];
        }
        let mut order: Vec<usize> = (0..loads.len()).collect();
        order.sort_by_key(|&c| (loads[c], c));
        order.truncate(want);
        for &c in &order {
            loads[c] += 1;
        }
        order
    }

    fn watch(&self, promise: PromiseId, pid: i32, workdir: std::path::PathBuf, cancelled: Arc<AtomicBool>, child: Option<tokio::process::Child>, pinned: Vec<usize>) {
        self.jobs.lock().unwrap().insert(promise.clone(), Job { pid, cancelled: cancelled.clone() });
        let (jobs, cores) = (self.jobs.clone(), self.cores.clone());
        let done = self.done.clone();
        tokio::spawn(async move {
            match child {
                Some(mut c) => drop(c.wait().await),
                None => pid_exit(pid).await,
            }
            jobs.lock().unwrap().remove(&promise);
            let mut loads = cores.lock().unwrap();
            for c in pinned {
                loads[c] = loads[c].saturating_sub(1);
            }
            drop(loads);
            if !cancelled.load(Ordering::SeqCst) {
                let _ = done.send((promise, read_exit(&workdir).unwrap_or(-1)));
            }
        });
    }
}

fn read_exit(workdir: &Path) -> Option<i32> {
    std::fs::read_to_string(workdir.join("exit")).ok()?.trim().parse().ok()
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Resolves when the process ends, woken by the kernel: a pidfd on Linux, a kqueue elsewhere.
async fn pid_exit(pid: i32) {
    let Some(fd) = exit_fd(pid) else { return };
    if let Ok(afd) = unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE) } {
        let _ = afd.readable().await;
    }
}

#[cfg(target_os = "linux")]
fn exit_fd(pid: i32) -> Option<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(not(target_os = "linux"))]
fn exit_fd(pid: i32) -> Option<OwnedFd> {
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return None;
    }
    let kq = unsafe { OwnedFd::from_raw_fd(kq) };
    let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
    ev.ident = pid as libc::uintptr_t;
    ev.filter = libc::EVFILT_PROC;
    ev.flags = libc::EV_ADD | libc::EV_ONESHOT;
    ev.fflags = libc::NOTE_EXIT;
    let added = unsafe { libc::kevent(std::os::fd::AsRawFd::as_raw_fd(&kq), &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
    (added == 0).then_some(kq)
}

#[async_trait]
impl Backend for LocalBackend {
    async fn start_eta(&self, _res: &Resources) -> f64 {
        0.0
    }

    /// Idempotent per work dir: a finished job reports its `exit` file, a live one is awaited
    /// again, and only a job with neither is started.
    async fn launch(&self, job: JobSpec) -> anyhow::Result<()> {
        let JobSpec { promise, workdir, script, res, cmd, .. } = job;
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Some(code) = read_exit(&workdir) {
            let _ = self.done.send((promise, code));
            return Ok(());
        }
        let pid_file = workdir.join("pid");
        if let Some(pid) = std::fs::read_to_string(&pid_file).ok().and_then(|s| s.trim().parse::<i32>().ok()) {
            if alive(pid) {
                self.watch(promise, pid, workdir, cancelled, None, vec![]);
                return Ok(());
            }
        }
        std::fs::create_dir_all(&workdir)?;
        std::fs::write(workdir.join("run.sh"), script)?;
        let pinned = self.pin(res.cpus() as usize);
        let line = match &pinned[..] {
            [] => run_line(&cmd),
            cores => run_line(&format!("taskset -c {} {cmd}", cores.iter().map(usize::to_string).collect::<Vec<_>>().join(","))),
        };
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(line)
            .current_dir(&workdir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The job is the caller's command, not plugin traffic: the gateway's egress proxy is not its.
        for key in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy", "NO_PROXY", "no_proxy"] {
            cmd.env_remove(key);
        }
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        let pid = child.id().ok_or_else(|| anyhow::anyhow!("job exited before it was tracked"))? as i32;
        std::fs::write(&pid_file, pid.to_string())?;
        self.watch(promise, pid, workdir, cancelled, Some(child), pinned);
        Ok(())
    }

    async fn life(&self, promise: &str) -> Value {
        match self.jobs.lock().unwrap().get(promise) {
            Some(j) => json!({"backend": "local", "pid": j.pid, "alive": alive(j.pid)}),
            None => json!({"backend": "local", "alive": false}),
        }
    }

    async fn kill(&self, promise: &str) {
        if let Some(j) = self.jobs.lock().unwrap().remove(promise) {
            j.cancelled.store(true, Ordering::SeqCst);
            unsafe { libc::kill(-j.pid, libc::SIGKILL) };
        }
    }
}
