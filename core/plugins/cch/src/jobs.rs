//! Splits the node's memory into a reserved core and a fixed work area for the commands agents run.
//!
//! Every Bash command of a Claude session goes through `CLAUDE_CODE_SHELL_PREFIX`, the
//! `awm-job` wrapper, which runs it in its own scope under `awm-jobs.slice`. The slice has a hard
//! `MemoryMax` and no swap, so a command that outgrows it is killed at once instead of starving the
//! daemon, awm and ssh. It has no `MemoryHigh`: a soft limit throttles the whole slice instead of
//! killing anything, which is how one job once stalled every session for 90 minutes.
//!
//! The layout goes in wrapper first, then slice, then prefix, so the prefix never names a missing
//! file. The wrapper runs the command unwrapped when the slice or the user bus is missing.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use tokio::io::AsyncWriteExt;

use crate::keeper::Bus;
use crate::paths::{JobsMax, KeepKnobs};

/// The slice every wrapped command's scope lives in.
pub const SLICE: &str = "awm-jobs.slice";
/// The settings `env` key that points Claude Code at the wrapper.
pub const PREFIX_KEY: &str = "CLAUDE_CODE_SHELL_PREFIX";
/// The wrapper's source, installed at [`KeepKnobs::wrapper`].
pub const WRAPPER: &str = include_str!("../awm-job.sh");

const GIB: u64 = 1 << 30;
/// How many watch ticks in a row the slice must stall before its biggest command is killed.
pub const PRESSURE_STRIKES: u32 = 3;

/// The memory kept back for core: 40 % of `total`, held between 4 and 12 GiB, and never more than
/// 60 % of `total`, so a small node still has room for work.
pub fn reserve(total: u64) -> u64 {
    (total * 2 / 5).clamp(4 * GIB, 12 * GIB).min(total * 3 / 5)
}

/// `bytes` in whole MiB, as systemd takes a size.
pub fn mib(bytes: u64) -> String {
    format!("{}M", bytes >> 20)
}

/// The slice's `MemoryMax` on a node of `total` bytes, or None when the knob turns jobs off.
pub fn jobs_max(knob: &JobsMax, total: u64) -> Option<String> {
    match knob {
        JobsMax::Off => None,
        JobsMax::Fixed(size) => Some(size.clone()),
        JobsMax::Auto if total == 0 => None,
        JobsMax::Auto => Some(mib(total - reserve(total))),
    }
}

/// The daemon unit's default limits on a node of `total` bytes: a hard cap 1 GiB under the node,
/// a leak backstop only, and no soft limit.
pub fn daemon_memory(total: u64) -> Vec<String> {
    if total <= 2 * GIB {
        return Vec::new();
    }
    vec!["MemoryHigh=infinity".into(), format!("MemoryMax={}", mib(total - GIB)), "MemorySwapMax=512M".into()]
}

/// The `awm-jobs.slice` unit file for a slice of `max`.
pub fn slice_unit(max: &str) -> String {
    format!(
        "# Written by awm's cch keeper; edits are overwritten. Set AWM_KEEP_JOBS_MAX instead.\n\
         [Unit]\nDescription=Commands run by Claude sessions, kept apart from awm and the agents\n\n\
         [Slice]\nMemoryMax={max}\nMemorySwapMax=0\n"
    )
}

/// What one [`apply`] did. It never fails: an error stops it and lands in `error`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Layout {
    /// The slice's `MemoryMax`, or None when jobs are off.
    pub jobs_max: Option<String>,
    pub wrapper_written: bool,
    pub slice_written: bool,
    /// The wrapper path settings should name, or None to clear awm's prefix from settings.
    pub prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Installs the wrapper and the slice for a node of `total` bytes, reloading the user manager
/// over `bus` when the slice changed. Answers the prefix the settings should carry.
pub async fn apply(knobs: &KeepKnobs, total: u64, bus: Option<&Bus>) -> Layout {
    let mut out = Layout { jobs_max: jobs_max(&knobs.jobs_max, total), ..Layout::default() };
    let Some(max) = out.jobs_max.clone() else {
        return out;
    };
    let slice = knobs.unit_dir.join(SLICE);
    let steps = async {
        out.wrapper_written = write_if_changed(&knobs.wrapper, WRAPPER, 0o755).await?;
        out.prefix = Some(knobs.wrapper.to_string_lossy().into_owned());
        out.slice_written = write_if_changed(&slice, &slice_unit(&max), 0o644).await?;
        if out.slice_written {
            daemon_reload(bus).await?;
        }
        io::Result::Ok(())
    };
    if let Err(e) = steps.await {
        out.error = Some(e.to_string());
        tracing::warn!("cch: the job memory layout stopped: {e}");
    }
    out
}

/// Writes `body` to `path` through a temp file renamed into place, unless it already holds it.
/// The rename keeps a bash already reading the old wrapper on the old inode.
async fn write_if_changed(path: &Path, body: &str, mode: u32) -> io::Result<bool> {
    if tokio::fs::read_to_string(path).await.is_ok_and(|now| now == body) {
        return Ok(false);
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    tokio::fs::create_dir_all(dir).await?;
    let tmp = dir.join(format!(".awm-jobs-{}", uuid::Uuid::new_v4().simple()));
    let result = async {
        let mut fh = tokio::fs::File::create(&tmp).await?;
        fh.write_all(body.as_bytes()).await?;
        fh.flush().await?;
        drop(fh);
        tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode)).await?;
        tokio::fs::rename(&tmp, path).await
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    result.map(|()| true)
}

async fn daemon_reload(bus: Option<&Bus>) -> io::Result<()> {
    let Some(bus) = bus else { return Ok(()) };
    let mut cmd = tokio::process::Command::new("systemctl");
    cmd.args(["--user", "daemon-reload"]).envs(bus.iter().cloned()).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(30), cmd.status()).await {
        Ok(Ok(s)) if s.success() => Ok(()),
        Ok(Ok(s)) => Err(io::Error::other(format!("systemctl --user daemon-reload exited {s}"))),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(io::Error::other("systemctl --user daemon-reload timed out")),
    }
}

/// The slice's cgroup, and the folder where the wrapper and the watch leave marks for a scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobDirs {
    pub cgroup: PathBuf,
    pub marks: PathBuf,
}

impl JobDirs {
    /// This user's, at the paths the wrapper uses.
    pub fn system() -> Self {
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let runtime =
            std::env::var("XDG_RUNTIME_DIR").ok().filter(|r| !r.is_empty()).unwrap_or_else(|| format!("/run/user/{uid}"));
        Self {
            cgroup: PathBuf::from(format!("/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/{SLICE}")),
            marks: Path::new(&runtime).join("awm-job"),
        }
    }
}

/// `full avg60` of a cgroup's `memory.pressure`: the share of the last minute that every task in
/// it stalled on memory.
pub fn full_avg60(pressure: &str) -> Option<f64> {
    let line = pressure.lines().find(|l| l.starts_with("full "))?;
    line.split_whitespace().find_map(|f| f.strip_prefix("avg60="))?.parse().ok()
}

/// One wrapped command's scope: `awm-job-<wrapper pid>-<n>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub id: String,
    pub dir: PathBuf,
    pub wrapper: u32,
    pub memory: u64,
}

/// Every `awm-job-*.scope` under `cgroup`, nested test slices included.
pub fn scopes(cgroup: &Path) -> Vec<Scope> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(cgroup) else {
        return out;
    };
    for entry in rd.flatten() {
        let dir = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".slice") {
            out.extend(scopes(&dir));
            continue;
        }
        let Some(id) = name.strip_suffix(".scope").filter(|n| n.starts_with("awm-job-")) else {
            continue;
        };
        let Some(wrapper) = id.split('-').nth(2).and_then(|p| p.parse().ok()) else {
            continue;
        };
        let memory = std::fs::read_to_string(dir.join("memory.current")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        out.push(Scope { id: id.to_string(), dir, wrapper, memory });
    }
    out
}

fn kill(scope: &Scope) -> io::Result<()> {
    std::fs::write(scope.dir.join("cgroup.kill"), "1")
}

/// What one [`JobWatch::tick`] killed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Swept {
    /// The scope killed for stalling the slice, if any.
    pub thrashed: Option<String>,
    /// Scopes whose wrapper died without finishing.
    pub orphans: Vec<String>,
}

/// Kills the biggest command once the slice has stalled on memory for [`PRESSURE_STRIKES`] ticks,
/// and every command whose wrapper was killed outright.
///
/// The hard limit alone misses a command that rereads more file data than fits: it never runs
/// out, it just crawls. The scope's kernel kill leaves a `.pressure` mark first, so the wrapper
/// can tell the session why. A wrapper that finished leaves a `.done` mark, and its scope's
/// leftover daemons are let be.
#[derive(Debug, Clone, PartialEq)]
pub struct JobWatch {
    pub dirs: JobDirs,
    /// `full avg60`, in percent, at or above which a tick counts as a strike.
    pub threshold: f64,
    pub strikes: u32,
}

impl JobWatch {
    pub fn new(dirs: JobDirs, threshold: f64) -> Self {
        Self { dirs, threshold, strikes: 0 }
    }

    /// One tick. `alive` says whether a pid still runs. Blocking reads of the cgroup tree.
    pub fn tick(&mut self, alive: impl Fn(u32) -> bool) -> Swept {
        let mut out = Swept::default();
        let all = scopes(&self.dirs.cgroup);
        let mark = |id: &str, kind: &str| self.dirs.marks.join(format!("{id}.{kind}"));
        for scope in all.iter().filter(|s| !alive(s.wrapper) && !mark(&s.id, "done").exists()) {
            if kill(scope).is_ok() {
                out.orphans.push(scope.id.clone());
            }
        }
        let pressure = std::fs::read_to_string(self.dirs.cgroup.join("memory.pressure")).ok();
        let stalled = pressure.as_deref().and_then(full_avg60).is_some_and(|p| p >= self.threshold);
        self.strikes = if stalled { self.strikes + 1 } else { 0 };
        if self.strikes >= PRESSURE_STRIKES {
            self.strikes = 0;
            if let Some(big) = all.iter().filter(|s| !out.orphans.contains(&s.id)).max_by_key(|s| s.memory) {
                let _ = std::fs::create_dir_all(&self.dirs.marks);
                if std::fs::write(mark(&big.id, "pressure"), "").is_ok() && kill(big).is_ok() {
                    out.thrashed = Some(big.id.clone());
                }
            }
        }
        self.sweep_marks(&all);
        out
    }

    /// Removes the marks of scopes that are gone.
    fn sweep_marks(&self, all: &[Scope]) {
        let Ok(rd) = std::fs::read_dir(&self.dirs.marks) else {
            return;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let id = name.rsplit_once('.').map_or(name.as_str(), |(id, _)| id);
            if !all.iter().any(|s| s.id == id) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Paths;

    #[test]
    fn the_reserve_follows_the_node() {
        let gib = |n: f64| (n * GIB as f64) as u64;
        for (total, want_jobs) in [(gib(4.0), "1638M"), (gib(8.0), "4096M"), (gib(15.5), "9523M"), (gib(64.0), "53248M")] {
            assert_eq!(jobs_max(&JobsMax::Auto, total).as_deref(), Some(want_jobs), "{total}");
        }
        assert_eq!(jobs_max(&JobsMax::Auto, 0), None);
        assert_eq!(jobs_max(&JobsMax::Off, gib(16.0)), None);
        assert_eq!(jobs_max(&JobsMax::Fixed("6G".into()), gib(16.0)).as_deref(), Some("6G"));
    }

    #[test]
    fn the_daemon_gets_a_backstop_and_no_soft_limit() {
        assert_eq!(daemon_memory(16 * GIB), ["MemoryHigh=infinity", "MemoryMax=15360M", "MemorySwapMax=512M"]);
        assert!(daemon_memory(0).is_empty());
    }

    #[tokio::test]
    async fn apply_installs_wrapper_then_slice_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let knobs = Paths::under(dir.path()).keep;
        let first = apply(&knobs, 8 * GIB, None).await;
        assert_eq!(first.error, None);
        assert!(first.wrapper_written && first.slice_written);
        assert_eq!(first.prefix.as_deref(), Some(knobs.wrapper.to_str().unwrap()));
        let mode = std::fs::metadata(&knobs.wrapper).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        let slice = std::fs::read_to_string(knobs.unit_dir.join(SLICE)).unwrap();
        assert!(slice.contains("MemoryMax=4096M\nMemorySwapMax=0\n") && !slice.contains("MemoryHigh"));

        let again = apply(&knobs, 8 * GIB, None).await;
        assert!(!again.wrapper_written && !again.slice_written);
        assert_eq!(again.prefix, first.prefix);
    }

    fn scope_dir(cgroup: &Path, id: &str, memory: u64) -> PathBuf {
        let dir = cgroup.join(format!("{id}.scope"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("memory.current"), format!("{memory}\n")).unwrap();
        dir
    }

    fn pressure(cgroup: &Path, avg60: f64) {
        let text = format!(
            "some avg10=0.00 avg60={avg60:.2} avg300=0.00 total=1\nfull avg10=0.00 avg60={avg60:.2} avg300=0.00 total=1\n"
        );
        std::fs::write(cgroup.join("memory.pressure"), text).unwrap();
    }

    #[test]
    fn the_watch_kills_the_biggest_after_three_stalled_ticks_and_marks_it() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = JobDirs { cgroup: dir.path().join(SLICE), marks: dir.path().join("marks") };
        let small = scope_dir(&dirs.cgroup, "awm-job-10-1", 1 << 20);
        let big = scope_dir(&dirs.cgroup.join("awm-jobs-test.slice"), "awm-job-11-2", 3 << 30);
        let mut watch = JobWatch::new(dirs.clone(), 10.0);
        let alive = |_| true;
        pressure(&dirs.cgroup, 12.0);
        assert_eq!(watch.tick(alive), Swept::default());
        pressure(&dirs.cgroup, 4.0);
        watch.tick(alive);
        pressure(&dirs.cgroup, 12.0);
        watch.tick(alive);
        watch.tick(alive);
        assert_eq!(watch.tick(alive).thrashed.as_deref(), Some("awm-job-11-2"));
        assert_eq!(std::fs::read_to_string(big.join("cgroup.kill")).unwrap(), "1");
        assert!(!small.join("cgroup.kill").exists());
        assert!(dirs.marks.join("awm-job-11-2.pressure").exists());
    }

    #[test]
    fn a_scope_whose_wrapper_died_unfinished_is_killed() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = JobDirs { cgroup: dir.path().join(SLICE), marks: dir.path().join("marks") };
        let orphan = scope_dir(&dirs.cgroup, "awm-job-20-1", 1);
        let finished = scope_dir(&dirs.cgroup, "awm-job-21-1", 1);
        let running = scope_dir(&dirs.cgroup, "awm-job-22-1", 1);
        std::fs::create_dir_all(&dirs.marks).unwrap();
        std::fs::write(dirs.marks.join("awm-job-21-1.done"), "").unwrap();
        std::fs::write(dirs.marks.join("awm-job-99-1.done"), "").unwrap();
        let swept = JobWatch::new(dirs.clone(), 10.0).tick(|pid| pid == 22);
        assert_eq!(swept.orphans, ["awm-job-20-1"]);
        assert!(orphan.join("cgroup.kill").exists());
        assert!(!finished.join("cgroup.kill").exists() && !running.join("cgroup.kill").exists());
        assert!(dirs.marks.join("awm-job-21-1.done").exists());
        assert!(!dirs.marks.join("awm-job-99-1.done").exists(), "a gone scope's mark is swept");
    }

    #[tokio::test]
    async fn jobs_off_writes_nothing_and_clears_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let mut knobs = Paths::under(dir.path()).keep;
        knobs.jobs_max = JobsMax::Off;
        let out = apply(&knobs, 8 * GIB, None).await;
        assert_eq!(out, Layout::default());
        assert!(!knobs.wrapper.exists() && !knobs.unit_dir.join(SLICE).exists());
    }
}
