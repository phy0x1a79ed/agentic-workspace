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

use tokio::io::AsyncWriteExt;

use crate::keeper::{Bus, Host};
use crate::memwatch::meminfo_field;
use crate::paths::{JobsMax, KeepKnobs};

/// The slice every wrapped command's scope lives in. Its dash nests it under `awm.slice`.
pub const SLICE: &str = "awm-jobs.slice";
/// The settings `env` key that points Claude Code at the wrapper.
pub const PREFIX_KEY: &str = "CLAUDE_CODE_SHELL_PREFIX";
/// The wrapper's file name. A prefix that names it is awm's to set and clear.
pub const WRAPPER_NAME: &str = "awm-job";
const WRAPPER: &str = include_str!("../awm-job.sh");
const GIB: u64 = 1 << 30;
/// How many watch ticks in a row the slice must stall before its worst command is killed.
const PRESSURE_STRIKES: u32 = 3;
/// How long a mark outlives its scope. A wrapper writes `.started` as its scope comes up, so a
/// young mark may belong to a scope the watch has not seen yet.
const MARK_GRACE: Duration = Duration::from_secs(60);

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

/// The `awm-jobs.slice` unit file for a slice of `max`.
pub fn slice_unit(max: &str) -> String {
    format!(
        "# Written by awm's cch keeper; edits are overwritten. Set AWM_KEEP_JOBS_MAX instead.\n\
         [Unit]\nDescription=Commands run by Claude sessions, kept apart from awm and the agents\n\n\
         [Slice]\nMemoryMax={max}\nMemorySwapMax=0\n"
    )
}

/// Installs the wrapper and the slice for this node, reloading the user manager when the slice it
/// runs differs. Answers the prefix the settings should carry: none when jobs are off or the
/// layout failed, and none without a user manager, where every command would only pay for the
/// wrapper's fall-back.
pub async fn apply(knobs: &KeepKnobs, host: &impl Host) -> Option<String> {
    let total = meminfo_field(&host.meminfo().await, "MemTotal").unwrap_or(0) * 1024;
    let max = jobs_max(&knobs.jobs_max, total)?;
    install(knobs, host, &max).await.unwrap_or_else(|e| {
        tracing::warn!("cch: the job memory layout stopped: {e}");
        None
    })
}

async fn install(knobs: &KeepKnobs, host: &impl Host, max: &str) -> io::Result<Option<String>> {
    let wrapper = write_if_changed(&knobs.wrapper, WRAPPER, 0o755).await?;
    let slice = write_if_changed(&knobs.unit_dir.join(SLICE), &slice_unit(max), 0o644).await?;
    if wrapper || slice {
        tracing::info!("cch: job memory {max}: wrapper written {wrapper}, slice written {slice}");
    }
    let Some(bus) = host.bus() else { return Ok(None) };
    if slice || live_max(host, &bus).await != size_bytes(max) {
        let ran = host.systemctl(&bus, vec!["daemon-reload".into()]).await;
        if ran.code != 0 {
            return Err(io::Error::other(format!("systemctl --user daemon-reload exited {}: {}", ran.code, ran.stderr.trim())));
        }
    }
    Ok(Some(knobs.wrapper.to_string_lossy().into_owned()))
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

/// A systemd size such as `9523M` or `6G` in bytes, or None for `infinity` and the like.
pub fn size_bytes(size: &str) -> Option<u64> {
    let size = size.trim();
    let (digits, unit) = size.split_at(size.find(|c: char| !c.is_ascii_digit()).unwrap_or(size.len()));
    let shift = match unit.to_ascii_uppercase().as_str() {
        "" => 0,
        "K" => 10,
        "M" => 20,
        "G" => 30,
        "T" => 40,
        _ => return None,
    };
    digits.parse::<u64>().ok().map(|n| n << shift)
}

/// The `MemoryMax` the user manager runs the slice with, in bytes.
async fn live_max(host: &impl Host, bus: &Bus) -> Option<u64> {
    let args = ["show", "-P", "MemoryMax", SLICE].map(String::from).to_vec();
    host.systemctl(bus, args).await.stdout.trim().parse().ok()
}

/// `full avg10` and `full avg60` of the cgroup's `memory.pressure`: the share of the last 10 s and
/// minute that every task in it stalled on memory.
fn full_stall(cgroup: &Path) -> Option<(f64, f64)> {
    let pressure = read(cgroup, "memory.pressure")?;
    let line = pressure.lines().find(|l| l.starts_with("full "))?;
    let avg = |key: &str| line.split_whitespace().find_map(|f| f.strip_prefix(key))?.parse().ok();
    Some((avg("avg10=")?, avg("avg60=")?))
}

fn read(dir: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(file)).ok()
}

fn read_u64(dir: &Path, file: &str) -> Option<u64> {
    read(dir, file)?.trim().parse().ok()
}

/// One wrapped command's scope: `awm-job-<wrapper pid>-<n>`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Scope {
    id: String,
    dir: PathBuf,
    wrapper: u32,
}

/// Every `awm-job-*.scope` under `cgroup`, nested test slices included.
fn scopes(cgroup: &Path) -> Vec<Scope> {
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
        out.push(Scope { id: id.to_string(), dir, wrapper });
    }
    out
}

fn kill(scope: &Scope) -> io::Result<()> {
    std::fs::write(scope.dir.join("cgroup.kill"), "1")
}

/// Kills the command that stalls the slice most once the slice has stalled on memory for
/// [`PRESSURE_STRIKES`] ticks, and every command whose wrapper was killed outright.
///
/// The hard limit alone misses a command that rereads more file data than fits: it never runs
/// out, it just crawls. The scope's kernel kill leaves a `.pressure` mark first, so the wrapper
/// can tell the session why. A wrapper that finished leaves a `.done` mark, and its scope's
/// leftover daemons are let be.
#[derive(Debug, Clone, PartialEq)]
pub struct JobWatch {
    /// The slice's cgroup.
    cgroup: PathBuf,
    /// Where the wrapper and the watch leave marks for a scope.
    marks: PathBuf,
    /// `full avg10` and `avg60`, in percent, at or above which a tick counts as a strike.
    threshold: f64,
    strikes: u32,
}

impl JobWatch {
    /// This user's, at the paths the wrapper uses.
    pub fn system(threshold: f64) -> Self {
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let runtime =
            std::env::var("XDG_RUNTIME_DIR").ok().filter(|r| !r.is_empty()).unwrap_or_else(|| format!("/run/user/{uid}"));
        Self {
            cgroup: PathBuf::from(format!("/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/awm.slice/{SLICE}")),
            marks: Path::new(&runtime).join("awm-job"),
            threshold,
            strikes: 0,
        }
    }

    /// One tick. `alive` says whether a pid still runs. Reads the cgroup tree, which is in memory.
    pub fn tick(&mut self, alive: impl Fn(u32) -> bool) {
        let all = scopes(&self.cgroup);
        let mark = |id: &str, kind: &str| self.marks.join(format!("{id}.{kind}"));
        let orphans: Vec<&Scope> =
            all.iter().filter(|s| !alive(s.wrapper) && !mark(&s.id, "done").exists() && kill(s).is_ok()).collect();
        if !orphans.is_empty() {
            let ids: Vec<&str> = orphans.iter().map(|s| s.id.as_str()).collect();
            tracing::warn!("keep: killed job scopes whose wrapper died: {}", ids.join(", "));
        }
        self.strikes = if self.stalled() { self.strikes + 1 } else { 0 };
        if self.strikes >= PRESSURE_STRIKES {
            self.strikes = 0;
            let live = all.iter().filter(|s| !orphans.contains(s)).map(|s| {
                let stall = full_stall(&s.dir).map_or(0.0, |(_, avg60)| avg60);
                (stall, read_u64(&s.dir, "memory.current").unwrap_or(0), s)
            });
            if let Some((_, _, worst)) = live.max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))) {
                let _ = std::fs::create_dir_all(&self.marks);
                if std::fs::write(mark(&worst.id, "pressure"), "").is_ok() && kill(worst).is_ok() {
                    tracing::warn!("keep: killed {}: it stalled the job memory for {PRESSURE_STRIKES} ticks", worst.id);
                }
            }
        }
        self.sweep_marks(&all);
    }

    /// True while the slice is full and stalls on memory now and over the last minute. A stall
    /// that has passed fades from avg10 first, so a kill does not take a second, innocent command.
    fn stalled(&self) -> bool {
        let cgroup = &self.cgroup;
        read_u64(cgroup, "memory.current").zip(read_u64(cgroup, "memory.max")).is_some_and(|(cur, max)| cur * 10 >= max * 9)
            && full_stall(cgroup).is_some_and(|(avg10, avg60)| avg10.min(avg60) >= self.threshold)
    }

    /// Removes the marks of scopes that are gone, once they are older than [`MARK_GRACE`].
    fn sweep_marks(&self, all: &[Scope]) {
        let Ok(rd) = std::fs::read_dir(&self.marks) else {
            return;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let id = name.rsplit_once('.').map_or(name.as_str(), |(id, _)| id);
            let young = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age < MARK_GRACE));
            if !young && !all.iter().any(|s| s.id == id) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::keeper::testing::{FakeHost, FakeState};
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
    fn sizes_read_as_systemd_reads_them() {
        assert_eq!(size_bytes("9523M"), Some(9523 << 20));
        assert_eq!(size_bytes("6G"), Some(6 << 30));
        assert_eq!(size_bytes("1024"), Some(1024));
        assert_eq!(size_bytes("infinity"), None);
    }

    fn host(has_bus: bool) -> FakeHost {
        FakeHost::with(FakeState { has_bus, meminfo: "MemTotal:        8388608 kB\n".into(), ..FakeState::default() })
    }

    fn calls(host: &FakeHost) -> Vec<Vec<String>> {
        std::mem::take(&mut host.state.lock().unwrap().calls)
    }

    #[tokio::test]
    async fn apply_installs_wrapper_then_slice_then_names_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let knobs = Paths::under(dir.path()).keep;
        assert_eq!(apply(&knobs, &host(false)).await, None, "no user manager, no prefix");
        let mode = std::fs::metadata(&knobs.wrapper).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        let slice = std::fs::read_to_string(knobs.unit_dir.join(SLICE)).unwrap();
        assert!(slice.contains("MemoryMax=4096M\nMemorySwapMax=0\n") && !slice.contains("MemoryHigh"));

        let bus = host(true);
        assert_eq!(apply(&knobs, &bus).await.as_deref(), knobs.wrapper.to_str());
        let reload = vec!["systemctl".to_string(), "daemon-reload".into()];
        assert!(calls(&bus).contains(&reload), "a manager that runs another size reloads");
    }

    #[tokio::test]
    async fn jobs_off_writes_nothing_and_clears_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let mut knobs = Paths::under(dir.path()).keep;
        knobs.jobs_max = JobsMax::Off;
        assert_eq!(apply(&knobs, &host(true)).await, None);
        assert!(!knobs.wrapper.exists() && !knobs.unit_dir.join(SLICE).exists());
    }

    fn watch(dir: &Path) -> JobWatch {
        JobWatch { cgroup: dir.join(SLICE), marks: dir.join("marks"), threshold: 10.0, strikes: 0 }
    }

    fn scope_dir(cgroup: &Path, id: &str, memory: u64) -> PathBuf {
        let dir = cgroup.join(format!("{id}.scope"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("memory.current"), format!("{memory}\n")).unwrap();
        dir
    }

    fn pressure(cgroup: &Path, avg: f64) {
        let text = format!("some avg10={avg:.2} avg60={avg:.2} avg300=0.00 total=1\nfull avg10={avg:.2} avg60={avg:.2} avg300=0.00 total=1\n");
        std::fs::write(cgroup.join("memory.pressure"), text).unwrap();
    }

    fn mark(watch: &JobWatch, name: &str, age: Duration) -> PathBuf {
        std::fs::create_dir_all(&watch.marks).unwrap();
        let path = watch.marks.join(name);
        std::fs::File::create(&path).unwrap().set_modified(SystemTime::now() - age).unwrap();
        path
    }

    #[test]
    fn the_watch_kills_the_stalling_command_after_three_full_stalled_ticks_and_marks_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut watch = watch(dir.path());
        let cgroup = watch.cgroup.clone();
        let big = scope_dir(&cgroup, "awm-job-10-1", 3 << 30);
        let thrasher = scope_dir(&cgroup.join("awm-jobs-test.slice"), "awm-job-11-2", 1 << 30);
        pressure(&thrasher, 40.0);
        std::fs::write(cgroup.join("memory.max"), "4294967296\n").unwrap();
        std::fs::write(cgroup.join("memory.current"), "4000000000\n").unwrap();
        let alive = |_| true;
        let killed = || thrasher.join("cgroup.kill").exists();
        for avg in [12.0, 4.0, 12.0, 12.0] {
            pressure(&cgroup, avg);
            watch.tick(alive);
            assert!(!killed(), "a calm tick restarts the count");
        }
        watch.tick(alive);
        assert!(killed());
        assert!(!big.join("cgroup.kill").exists(), "the stalling command goes, not the biggest");
        assert!(watch.marks.join("awm-job-11-2.pressure").exists());

        std::fs::remove_file(thrasher.join("cgroup.kill")).unwrap();
        std::fs::write(cgroup.join("memory.current"), "1000000000\n").unwrap();
        for _ in 0..PRESSURE_STRIKES {
            watch.tick(alive);
        }
        assert!(!killed(), "a slice with room is not thrashing");
    }

    #[test]
    fn a_scope_whose_wrapper_died_unfinished_is_killed_and_gone_scopes_lose_their_marks() {
        let dir = tempfile::tempdir().unwrap();
        let mut watch = watch(dir.path());
        let orphan = scope_dir(&watch.cgroup, "awm-job-20-1", 1);
        let finished = scope_dir(&watch.cgroup, "awm-job-21-1", 1);
        let running = scope_dir(&watch.cgroup, "awm-job-22-1", 1);
        let old = Duration::from_secs(120);
        let kept = mark(&watch, "awm-job-21-1.done", old);
        let gone = mark(&watch, "awm-job-99-1.done", old);
        let starting = mark(&watch, "awm-job-98-1.started", Duration::ZERO);
        watch.tick(|pid| pid == 22);
        assert!(orphan.join("cgroup.kill").exists());
        assert!(!finished.join("cgroup.kill").exists() && !running.join("cgroup.kill").exists());
        assert!(kept.exists() && starting.exists() && !gone.exists());
    }
}
