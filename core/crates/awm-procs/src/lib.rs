//! This machine's processes: how big and how busy each is, and the agent session it belongs to.
//!
//! One read of `/proc/<pid>/stat` per process gives its parent, its CPU time and its memory. A
//! process belongs to the Claude Code session whose own process is above it. Codex and DeepSeek
//! run all their sessions in one server, so no parent tells those apart, and the variables that
//! each harness puts in a session's shells do. The same variables name the session of a Claude
//! process that outlived its parents. A process of a harness with neither names its harness alone.

use std::collections::HashMap;

use awm_harness::claude::records::session_by_pid;
use awm_harness::claude::ClaudeHome;
use awm_plugin_sdk::ids::{Platform, SessionId};

/// The session a process belongs to, or its harness alone when nothing proves which session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub platform: Platform,
    /// The canonical id of the session.
    pub session: Option<String>,
    /// The session's name, where its harness keeps one beside the process.
    pub name: Option<String>,
}

/// The variable that marks an outsourced job, for every process it starts.
const JOB_MARK: &str = "OUTSOURCE_PROMISE";
/// How the control group of awm's services, of its singletons and of each agent's command begins.
const AWM_GROUP: &str = "/awm";

/// Whose work a process does, when that is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// An outsourced job.
    Job,
    /// An agent, or awm itself.
    Agent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: u32,
    /// The program alone: never an argument.
    pub name: String,
    /// Resident memory in bytes.
    pub rss: u64,
    /// The share of the whole machine's CPU since the scan before, in percent. 0 on the first scan.
    pub cpu: f64,
    pub owner: Option<Owner>,
    pub work: Option<Work>,
}

#[derive(Debug, PartialEq)]
struct Stat {
    name: String,
    ppid: u32,
    ticks: u64,
    start: u64,
    pages: u64,
}

/// What a scan keeps of a process for the next one. The pid and the start time name a process.
struct Seen {
    start: u64,
    ticks: u64,
    env: Option<Owner>,
    work: Option<Work>,
}

/// Reads every process, and remembers their CPU time between scans.
pub struct Scanner {
    home: ClaudeHome,
    seen: HashMap<u32, Seen>,
    machine: Option<u64>,
}

impl Scanner {
    pub fn new(home: ClaudeHome) -> Self {
        Self { home, seen: HashMap::new(), machine: None }
    }

    /// Every process of the machine. Blocking reads of `/proc`.
    pub fn scan(&mut self) -> Vec<Proc> {
        let machine = machine_ticks();
        let spent = self.machine.and_then(|before| machine?.checked_sub(before)).filter(|t| *t > 0);
        let stats: HashMap<u32, Stat> = std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let pid = e.file_name().to_str()?.parse().ok()?;
                Some((pid, parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)?))
            })
            .collect();
        let claude = claude_sessions(&self.home, &stats);
        // SAFETY: sysconf cannot fail for the page size.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
        let mut seen = HashMap::with_capacity(stats.len());
        let procs = stats
            .iter()
            .map(|(&pid, s)| {
                let old = self.seen.remove(&pid).filter(|o| o.start == s.start);
                let used = s.ticks.saturating_sub(old.as_ref().map_or(0, |o| o.ticks));
                let (env, work) = old.map_or_else(|| marks(pid), |o| (o.env, o.work));
                let owner = above(pid, &stats, &claude).or(env.as_ref()).cloned();
                seen.insert(pid, Seen { start: s.start, ticks: s.ticks, env, work });
                let work = work.or(owner.as_ref().map(|_| Work::Agent));
                Proc { pid, name: program(pid, &s.name), rss: s.pages * page, cpu: spent.map_or(0.0, |t| 100.0 * used as f64 / t as f64), owner, work }
            })
            .collect();
        (self.seen, self.machine) = (seen, machine);
        procs
    }
}

/// The CPU time of the whole machine since boot, idle time included.
fn machine_ticks() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    Some(text.lines().next()?.split_whitespace().skip(1).take(8).filter_map(|f| f.parse::<u64>().ok()).sum())
}

fn parse_stat(raw: &str) -> Option<Stat> {
    // The name is in parentheses and may hold spaces and parentheses of its own.
    let (head, rest) = raw.rsplit_once(") ")?;
    let f: Vec<&str> = rest.split_whitespace().collect();
    let num = |i: usize| f.get(i)?.parse::<u64>().ok();
    Some(Stat { name: head.split_once('(')?.1.to_string(), ppid: num(1)? as u32, ticks: num(11)? + num(12)?, start: num(19)?, pages: num(21)? })
}

/// The kernel's name of the process, or its executable's when that says nothing: Claude Code runs
/// `claude/versions/<version>`, and some runtimes call themselves `MainThread`.
fn program(pid: u32, comm: &str) -> String {
    let vague = |n: &str| ["", "versions", "MainThread"].contains(&n) || n.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let exe = if vague(comm) { awm_plugin_sdk::procfs::exe(pid) } else { None };
    exe.and_then(|e| e.rsplit('/').find(|part| !vague(part)).map(str::to_string)).unwrap_or_else(|| comm.into())
}

/// Each running Claude Code session, by the pid of its own process.
fn claude_sessions(home: &ClaudeHome, stats: &HashMap<u32, Stat>) -> HashMap<u32, Owner> {
    std::fs::read_dir(home.sessions())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let pid = e.path().file_stem()?.to_str()?.parse().ok().filter(|p| stats.contains_key(p))?;
            let rec = session_by_pid(home, pid)?;
            let session = SessionId::canonical_of_native(Platform::Claude, rec.get("sessionId")?.as_str()?)?;
            let name = rec.get("name").and_then(|n| n.as_str()).filter(|n| !n.is_empty()).map(str::to_string);
            Some((pid, Owner { platform: Platform::Claude, session: Some(session), name }))
        })
        .collect()
}

/// The session whose own process is `pid` or the nearest above it.
fn above<'a>(mut pid: u32, stats: &HashMap<u32, Stat>, sessions: &'a HashMap<u32, Owner>) -> Option<&'a Owner> {
    for _ in 0..64 {
        if let Some(owner) = sessions.get(&pid) {
            return Some(owner);
        }
        pid = stats.get(&pid)?.ppid;
    }
    None
}

/// Who the environment that `pid` started with names, and whose work it does. Another user's process does not show
/// its environment, and shows its control group.
fn marks(pid: u32) -> (Option<Owner>, Option<Work>) {
    let env = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    let group = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    (owner_in(&env), work_in(&env, &group))
}

fn work_in(env: &[u8], group: &str) -> Option<Work> {
    let job = env.split(|b| *b == 0).any(|kv| kv.strip_prefix(JOB_MARK.as_bytes()).is_some_and(|v| v.starts_with(b"=")));
    job.then_some(Work::Job).or_else(|| group.contains(AWM_GROUP).then_some(Work::Agent))
}

/// The variables only label a process here, so a session key is read and not checked.
fn owner_in(env: &[u8]) -> Option<Owner> {
    let var = |name: &str| {
        env.split(|b| *b == 0).find_map(|kv| std::str::from_utf8(kv.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?).ok()).filter(|v| !v.is_empty())
    };
    let native = |name: &str, platform| SessionId::from_harness_native(platform, var(name)?).ok();
    // A DeepSeek key is signed for the session's id, and a Codex key for a launch id.
    let id = var("AWM_SESSION_KEY")
        .and_then(|key| SessionId::parse(key.split_once('.')?.0).ok())
        .or_else(|| native("CODEX_THREAD_ID", Platform::Codex))
        .or_else(|| native("CLAUDE_CODE_SESSION_ID", Platform::Claude));
    let platform = id.as_ref().map(SessionId::platform).or_else(|| Platform::from_code(var("AWM_HARNESS")?).ok())?;
    Some(Owner { platform, session: id.map(|id| id.canonical()), name: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_variable_names_its_session_and_a_harness_mark_the_harness_alone() {
        let uuid = "01a2836b-3798-78c2-8dae-e2584065e782";
        let hex = uuid.replace('-', "");
        let tag = "0".repeat(64);
        for (env, platform, session) in [
            (format!("AWM_HARNESS=cx\0CODEX_THREAD_ID={uuid}\0AWM_SESSION_KEY=launch.{tag}\0"), Platform::Codex, Some(format!("cx{hex}"))),
            (format!("AWM_HARNESS=ds\0AWM_SESSION_KEY=ds{hex}.{tag}\0"), Platform::DeepSeek, Some(format!("ds{hex}"))),
            (format!("HOME=/home/u\0CLAUDE_CODE_SESSION_ID={uuid}\0"), Platform::Claude, Some(format!("cc{hex}"))),
            ("AWM_HARNESS=cx\0".into(), Platform::Codex, None),
        ] {
            assert_eq!(owner_in(env.as_bytes()), Some(Owner { platform, session, name: None }), "{env:?}");
        }
        assert_eq!(owner_in(b"HOME=/home/u\0AWM_HARNESS=\0XAWM_HARNESS=cx\0"), None);
    }

    #[test]
    fn a_job_is_a_job_also_under_awm_and_a_strange_process_is_nobodys() {
        let awm = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/awm.service\n";
        assert_eq!(work_in(b"HOME=/h\0OUTSOURCE_PROMISE=p1\0", awm), Some(Work::Job));
        assert_eq!(work_in(b"HOME=/h\0", awm), Some(Work::Agent));
        assert_eq!(work_in(b"XOUTSOURCE_PROMISE=p1\0", "0::/system.slice/docker.service\n"), None);
    }

    #[test]
    fn a_child_of_a_claude_session_is_the_sessions() {
        let me = std::process::id();
        let dir = tempfile::tempdir().unwrap();
        let home = ClaudeHome::at(dir.path(), dir.path().join("trust.json"));
        std::fs::create_dir_all(home.sessions()).unwrap();
        let rec = serde_json::json!({"pid": me, "procStart": awm_plugin_sdk::procfs::start_ticks(me), "sessionId": "01a2836b-3798-78c2-8dae-e2584065e782", "name": "sample"});
        std::fs::write(home.session_record(me), rec.to_string()).unwrap();
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let mut scanner = Scanner::new(home);
        let procs = scanner.scan();
        child.kill().unwrap();
        child.wait().unwrap();
        let row = |pid| procs.iter().find(|p| p.pid == pid).unwrap();
        assert_eq!(row(child.id()).owner, row(me).owner);
        assert_eq!(row(me).owner.as_ref().unwrap().name.as_deref(), Some("sample"));
        assert!(row(me).rss > 0);

        let busy = std::time::Instant::now();
        while busy.elapsed() < std::time::Duration::from_millis(200) {}
        let again = scanner.scan();
        assert!(again.iter().find(|p| p.pid == me).unwrap().cpu > 0.0);
    }

    #[test]
    fn a_program_name_may_hold_parentheses() {
        let s = parse_stat("7 (a) (b c) S 3 7 7 0 -1 0 0 0 0 0 50 25 0 0 20 0 1 0 900 1000 12 0").unwrap();
        assert_eq!(s, Stat { name: "a) (b c".into(), ppid: 3, ticks: 75, start: 900, pages: 12 });
    }
}
