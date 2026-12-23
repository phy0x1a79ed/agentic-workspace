//! Slurm backend run off-cluster: every cluster call is one shell script over the provider's
//! `Host` (a one-shot ssh) and passes one per-cluster gate. Queries are cached, launched jobs are
//! batched into job arrays, and completion is read from `exit` files in the gated tick. Nothing
//! outsource runs on the cluster but the job scripts. What `sbatch` is asked for comes from the
//! config's templates; the code adds only the array, the job name and the output path.

use async_trait::async_trait;
use outsource_proto::{PromiseId, Resources};
use outsource_provider::backend::{fill, run_line, template_vars, Backend, DoneTx, End, JobSpec};
use outsource_provider::{q, Host};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{sleep_until, Instant};

/// Minimum spacing between calls to one cluster. Each call does everything that is due.
const GATE: Duration = Duration::from_secs(10);
/// A queue waits this long after its first job so a burst of launches lands in one array.
const HOLD: Duration = Duration::from_secs(2);
/// How long a task may stay unlisted by `squeue` with no `exit` before it counts as failed.
const MISSING_GRACE: Duration = Duration::from_secs(150);
/// The final states that leave no `exit` behind; any other waits out `MISSING_GRACE` for it.
const KILLED: [&str; 7] = [OOM, "TIMEOUT", "NODE_FAIL", "CANCELLED", "BOOT_FAIL", "DEADLINE", "PREEMPTED"];
const OOM: &str = "OUT_OF_MEMORY";
const OOM_POLL_S: u64 = 5;
/// The name of each job this backend sends.
const JOB_NAME: &str = "outsource";
/// How long a reading of the cluster's load serves.
const LOAD_EVERY: Duration = Duration::from_secs(3600);
/// Queue wait at fair-share factor 0; the wait scales with `(1 - factor)^2`.
const MAX_QUEUE_WAIT: f64 = 3600.0;
/// Fair-share factor assumed before the first `sshare` answer.
const DEFAULT_SHARE: f64 = 0.5;
/// Walltime as a multiple of the estimate.
const WALLTIME_FACTOR: f64 = 2.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlurmConfig {
    pub account: String,
    /// Longest `--time` an array gets, e.g. `02:00:00`.
    pub walltime: String,
    /// The `sbatch` options of every array, filled per job: `{cpus}`, `{mem_mb}` and any other
    /// consumable the job counts, `{time}` and `{account}`. A whole-node cluster names no cpus or memory.
    #[serde(default = "default_flags")]
    pub flags: String,
    /// Options added for a job that counts a consumable, by name, e.g. `gpu = "--gres=gpu:{gpu}"`.
    #[serde(default)]
    pub consumables: BTreeMap<String, String>,
    /// On the cluster: holds each batch's list file and task script, and every call runs from it.
    pub scratch: PathBuf,
    /// Directory of the Slurm binaries; the plain command names on `PATH` when `None`.
    #[serde(default)]
    pub bin_dir: Option<PathBuf>,
    /// Cores of a whole node, on a cluster that allocates whole nodes: what a job gets there, for
    /// the `utilization` bid axis.
    #[serde(default)]
    pub node_cpus: Option<u32>,
}

fn default_flags() -> String {
    "--nodes=1 --cpus-per-task={cpus} --mem={mem_mb}M --account={account} --time={time}".into()
}

/// What one array shares: its filled `sbatch` options and the command its tasks run.
type Profile = (Vec<String>, String);

enum Slot {
    Queued,
    /// The `<jobid>_<index>` name `squeue` and `scancel` use.
    Sent(String),
}

struct Queue {
    profile: Profile,
    since: Instant,
    jobs: Vec<JobSpec>,
}

/// A submitted array task as persisted in `jobs.json`; `key` is `<jobid>_<index>`.
#[derive(Serialize, Deserialize)]
struct Saved {
    key: String,
    promise: PromiseId,
    workdir: PathBuf,
}

#[derive(Default)]
struct State {
    /// Work dir on the cluster and slot.
    jobs: HashMap<PromiseId, (PathBuf, Slot)>,
    queues: Vec<Queue>,
    kills: Vec<String>,
    squeue: Option<(Instant, HashMap<String, String>)>,
    share: Option<(Instant, f64)>,
    load: Option<Value>,
    /// When the load was last asked for, whether or not an answer came.
    load_asked: Option<Instant>,
    /// The load is due and the login is open.
    load_wanted: bool,
    /// A bid or sign-of-life asked about a stale cache; refresh at the next free slot.
    wanted: bool,
    next_ok: Option<Instant>,
    calls: Vec<(Instant, String)>,
    /// When `squeue` first stopped listing a task that has no `exit` yet.
    missing: HashMap<PromiseId, Instant>,
    /// Why the last call failed, until one succeeds; a dead ssh master shows here.
    error: Option<String>,
}

struct Inner {
    cfg: SlurmConfig,
    host: Host,
    /// `jobs.json`, on this host.
    saved: PathBuf,
    done: DoneTx,
    st: Mutex<State>,
    wake: Notify,
}

pub struct SlurmBackend {
    inner: Arc<Inner>,
    tasks: Vec<JoinHandle<()>>,
}

impl SlurmBackend {
    /// Starts the scheduler; must run inside a tokio runtime. `saved` is where submitted tasks
    /// persist, so a restarted provider picks them up.
    pub fn new(cfg: SlurmConfig, host: Host, saved: PathBuf, done: DoneTx) -> Self {
        let inner = Arc::new(Inner { cfg, host, saved, done, st: Mutex::default(), wake: Notify::new() });
        inner.recover();
        let tasks = vec![tokio::spawn(schedule(inner.clone()))];
        SlurmBackend { inner, tasks }
    }

    /// Every cluster call made so far: start time and label.
    pub fn calls(&self) -> Vec<(Instant, String)> {
        self.inner.st.lock().unwrap().calls.clone()
    }
}

impl Drop for SlurmBackend {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

fn due_at(fetched: Option<Instant>, now: Instant) -> Instant {
    fetched.map_or(now, |t| t + GATE)
}

fn stale(fetched: Option<Instant>, now: Instant) -> bool {
    due_at(fetched, now) <= now
}

/// Seconds in a Slurm time limit: `[d-]h:m:s`, `m:s` or minutes.
fn limit_secs(t: &str) -> Option<u64> {
    let (days, rest) = t.split_once('-').map_or((0, t), |(d, r)| (d.parse().unwrap_or(0), r));
    let f: Vec<u64> = rest.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let secs = match f[..] {
        [m] => m * 60,
        [m, s] => m * 60 + s,
        [h, m, s] => h * 3600 + m * 60 + s,
        _ => return None,
    };
    Some(days * 86400 + secs)
}

impl State {
    /// Marks the caches for a lazy refresh when either is stale.
    fn touch(&mut self, now: Instant) -> bool {
        let want = stale(self.squeue.as_ref().map(|c| c.0), now) || stale(self.share.as_ref().map(|c| c.0), now);
        self.wanted |= want;
        want
    }

    fn load_due(&self) -> bool {
        self.load_asked.is_none_or(|t| t.elapsed() >= LOAD_EVERY)
    }

    fn has_sent(&self) -> bool {
        self.jobs.values().any(|(_, s)| matches!(s, Slot::Sent(_)))
    }

    /// When `sshare` is next worth asking, `None` unless a bid or sign-of-life wants it.
    fn share_at(&self, now: Instant) -> Option<Instant> {
        self.wanted.then(|| due_at(self.share.as_ref().map(|c| c.0), now))
    }

    /// When the next slot is worth taking, `None` if nothing is due ever.
    fn next_slot(&self, now: Instant) -> Option<Instant> {
        let kills = (!self.kills.is_empty()).then_some(now);
        let holds = self.queues.iter().map(|q| q.since + HOLD).min();
        // Outstanding tasks keep the `squeue` listing fresh, which is how a vanished task is noticed.
        let squeue = (self.wanted || self.has_sent()).then(|| due_at(self.squeue.as_ref().map(|c| c.0), now));
        let load = self.load_wanted.then_some(now);
        let t = [kills, holds, squeue, load, self.share_at(now)].into_iter().flatten().min()?;
        Some(t.max(self.next_ok.unwrap_or(now)))
    }
}

/// The only place cluster calls run: it owns the gate. One loop, one call per slot, so
/// nothing else can reach the cluster.
async fn schedule(inner: Arc<Inner>) {
    loop {
        let next = inner.st.lock().unwrap().next_slot(Instant::now());
        match next {
            Some(t) if t <= Instant::now() => inner.slot().await,
            Some(t) => tokio::select! { _ = sleep_until(t) => {}, _ = inner.wake.notified() => {} },
            None => inner.wake.notified().await,
        }
    }
}

/// What came back from one slot script, split by its marker lines.
#[derive(Default)]
struct Reply {
    /// `sbatch` answer per group key: the job id or Slurm's error text.
    sbatch: HashMap<String, String>,
    /// `<jobid>_<index> <state>`; `None` when `squeue` itself failed.
    queue: Option<HashMap<String, String>>,
    exits: HashMap<String, End>,
    /// Final state of each task that is unlisted and has no `exit`, where `sacct` knows it.
    ended: HashMap<String, String>,
    share: Option<f64>,
    /// `sinfo`'s `allocated/idle/other/total`, then the size of each of the account's running jobs.
    load: Vec<String>,
}

fn parse_reply(text: &str) -> Reply {
    let mut r = Reply::default();
    let mut section = "";
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("#sbatch ") {
            if let Some((key, ans)) = rest.split_once(' ') {
                r.sbatch.insert(key.into(), ans.trim().into());
            }
        } else if let Some(name) = line.strip_prefix('#') {
            section = match name {
                "queue" => {
                    r.queue = Some(HashMap::new());
                    "queue"
                }
                "exits" => "exits",
                "ended" => "ended",
                "share" => "share",
                "load" => "load",
                _ => "",
            };
        } else if section == "load" {
            r.load.push(line.trim().into());
        } else if let Some((k, v)) = line.split_once(' ').map(|(k, v)| (k.trim(), v.trim())) {
            match (section, r.queue.as_mut()) {
                ("queue", Some(m)) => {
                    m.insert(k.into(), v.into());
                }
                ("exits", _) => {
                    if let Some(end) = End::parse(v) {
                        r.exits.insert(k.into(), end);
                    }
                }
                ("ended", _) => {
                    // `CANCELLED by <uid>` names the state first.
                    r.ended.insert(k.into(), v.split(' ').next().unwrap_or(v).into());
                }
                _ => {}
            }
        } else if section == "share" {
            r.share = line.trim().parse().ok().or(r.share);
        }
    }
    r
}

/// `{mine, jobs, others, unit, total, at}` from the `#load` section: the person's running jobs, how
/// much of that is outsourced, and everybody else's on the whole cluster. A default account has no share of its own to fill.
fn parse_load(lines: &[String], unit: &str) -> Option<Value> {
    let (states, mine) = lines.split_first()?;
    let states: Vec<u64> = states.split('/').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let [allocated, _, _, total] = states[..] else { return None };
    let mine: Vec<(u64, &str)> = mine.iter().filter_map(|l| l.split_once(' ')).filter_map(|(n, name)| Some((n.parse().ok()?, name))).collect();
    let jobs: u64 = mine.iter().filter(|(_, name)| *name == JOB_NAME).map(|(n, _)| n).sum();
    let mine: u64 = mine.iter().map(|(n, _)| n).sum();
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
    Some(json!({"mine": mine, "jobs": jobs, "others": allocated.saturating_sub(mine), "unit": unit, "total": total, "at": at}))
}

/// The task script's job part: `cmd` run beside a watcher that ends the task once the kernel
/// killed any of its processes for memory, which would otherwise leave a parent waiting on a dead
/// worker until the time limit. It polls the kill counters because a cgroup v1 gives a shell no
/// event, and sbatch's `--oom-kill-step` does nothing there. Slurm ends what the script leaves
/// running. `proc` is `/proc/self/cgroup` and `root` the cgroup mount.
fn watched(cmd: &str, proc: &str, root: &str) -> String {
    format!(
        r#"g=$(sed -n 's|^[0-9]*:memory:\(.*/job_[^/]*\).*|{root}/memory\1|p; s|^0::\(.*/job_[^/]*\).*|{root}\1|p' {proc} | head -n 1)
oom() {{ [ -n "$g" ] && find "$g" '(' -name memory.oom_control -o -name memory.events ')' -exec cat '{{}}' + 2>/dev/null | awk '$1 == "oom_kill" && $2 > 0 {{ f = 1 }} END {{ if (f) print " {OOM}" }}'; }}
( while sleep {OOM_POLL_S}; do
  [ -n "$(oom)" ] || continue
  [ -f exit ] || {{ echo '137 {OOM}' > exit.oom && mv exit.oom exit; }}
  kill -9 $$
  exit
done ) >/dev/null 2>&1 &
w=$!
{}
kill $w
"#,
        run_line(cmd, "$(oom)")
    )
}

impl Inner {
    /// Rewrites `jobs.json` with the submitted tasks.
    fn persist(&self, st: &State) {
        let saved: Vec<Saved> = st
            .jobs
            .iter()
            .filter_map(|(p, (w, s))| match s {
                Slot::Sent(k) => Some(Saved { key: k.clone(), promise: p.clone(), workdir: w.clone() }),
                Slot::Queued => None,
            })
            .collect();
        if let Err(e) = outsource_provider::backend::write_json(&self.saved, &saved) {
            tracing::warn!("persist jobs: {e}");
        }
    }

    /// Reloads persisted tasks; the next slot settles them.
    fn recover(&self) {
        let Ok(bytes) = std::fs::read(&self.saved) else { return };
        let Ok(saved) = serde_json::from_slice::<Vec<Saved>>(&bytes) else { return };
        let mut st = self.st.lock().unwrap();
        for s in saved {
            st.jobs.insert(s.promise, (s.workdir, Slot::Sent(s.key)));
        }
    }

    /// A Slurm command line, its arguments quoted.
    fn cmd(&self, name: &str, args: &[String]) -> String {
        let prog = match &self.cfg.bin_dir {
            Some(d) => d.join(name).to_string_lossy().into_owned(),
            None => name.to_string(),
        };
        std::iter::once(q(&prog)).chain(args.iter().map(|a| q(a))).collect::<Vec<_>>().join(" ")
    }

    /// `--time` for a job: twice its expected run rounded up to whole hours, never past the cluster cap.
    fn walltime(&self, runtime_s: f64) -> String {
        let Some(cap) = limit_secs(&self.cfg.walltime).filter(|_| runtime_s > 0.0) else { return self.cfg.walltime.clone() };
        let hours = (WALLTIME_FACTOR * runtime_s / 3600.0).ceil().max(1.0) as u64;
        if hours * 3600 < cap { format!("{hours}:00:00") } else { self.cfg.walltime.clone() }
    }

    /// What the cluster hands out, and the `sinfo` and `squeue` formats that count it.
    fn unit(&self) -> (&'static str, &'static str, &'static str) {
        if self.cfg.node_cpus.is_some() { ("nodes", "%F", "%D %j") } else { ("cores", "%C", "%C %j") }
    }

    /// The job's `sbatch` options: `flags`, then each consumable option the job counts.
    fn profile(&self, job: &JobSpec) -> Result<Profile, String> {
        let mut vars = template_vars(&job.res);
        vars.insert("time".into(), self.walltime(job.runtime_s));
        vars.insert("account".into(), self.cfg.account.clone());
        let mut flags: Vec<String> = fill(&self.cfg.flags, &vars)?.split_whitespace().map(String::from).collect();
        for (name, _) in job.res.asked() {
            if let Some(t) = self.cfg.consumables.get(name) {
                flags.extend(fill(t, &vars)?.split_whitespace().map(String::from));
            }
        }
        Ok((flags, job.cmd.clone()))
    }

    /// The script for one array: its files, then one `sbatch` answering `#sbatch <key> <answer>`.
    fn batch(&self, key: &str, queue: &Queue) -> String {
        let dir = self.cfg.scratch.join(format!("batch-{}", outsource_proto::new_id()));
        let list: String = queue.jobs.iter().map(|j| format!("{}\n", j.workdir.display())).collect();
        let list_path = dir.join("workdirs");
        // A task whose work dir already holds `exit` (resubmitted
        // after a restart) keeps it rather than running again.
        let (flags, cmd) = &queue.profile;
        let task = format!(
            "#!/bin/sh\nd=$(sed -n \"$((SLURM_ARRAY_TASK_ID + 1))p\" {})\ncd \"$d\" || exit 1\n[ -f exit ] && exit 0\n{}",
            q(&list_path.to_string_lossy()),
            watched(cmd, "/proc/self/cgroup", "/sys/fs/cgroup")
        );
        let script_path = dir.join("task.sh");
        let write = |path: &Path, text: &str| format!("printf '%s' {} > {}\n", q(text), q(&path.to_string_lossy()));
        let mut body = format!("mkdir -p {}\n", q(&dir.to_string_lossy()));
        for j in &queue.jobs {
            body += &format!("mkdir -p {}\n", q(&j.workdir.to_string_lossy()));
            body += &write(&j.workdir.join("run.sh"), &j.script);
        }
        body += &write(&list_path, &list);
        body += &write(&script_path, &task);
        let mut args = vec![format!("--array=0-{}", queue.jobs.len() - 1)];
        args.extend(flags.iter().cloned());
        args.extend([format!("--job-name={JOB_NAME}"), format!("--output={}/slurm-%A_%a.out", dir.display()), script_path.display().to_string()]);
        body + &format!("r=$({} 2>&1 | tr '\\n' ' ')\necho \"#sbatch {key} $r\"\n", self.cmd("sbatch", &args))
    }

    /// One slot: everything due, as one script in one ssh. Sections run in order and none stops
    /// the others: pending `scancel`, one `sbatch` per due group, the `squeue` and exit-file
    /// listing, `sacct` for the tasks in neither, `sshare` when stale, the
    /// cluster's load when wanted. Slurm gives a login node no completion event and
    /// compute-node writes on a parallel filesystem raise no inotify event, so the listing is
    /// also the completion check.
    async fn slot(&self) {
        let now = Instant::now();
        let (kills, queues, sent, share, load) = {
            let mut st = self.st.lock().unwrap();
            let due: Vec<Queue> = {
                let (due, rest) = std::mem::take(&mut st.queues).into_iter().partition(|q| q.since + HOLD <= now);
                st.queues = rest;
                due
            };
            let sent: Vec<(String, PathBuf)> = st
                .jobs
                .values()
                .filter_map(|(w, s)| match s {
                    Slot::Sent(k) => Some((k.clone(), w.join("exit"))),
                    Slot::Queued => None,
                })
                .collect();
            let share = st.share_at(now).is_some_and(|t| t <= now);
            let load = std::mem::take(&mut st.load_wanted);
            if load {
                st.load_asked = Some(now);
            }
            (std::mem::take(&mut st.kills), due, sent, share, load)
        };
        let mut body = String::new();
        if !kills.is_empty() {
            body += &(self.cmd("scancel", &kills) + "\n");
        }
        let keyed: Vec<(String, Queue)> = queues.into_iter().enumerate().map(|(i, q)| (format!("g{i}"), q)).collect();
        for (key, queue) in &keyed {
            body += &self.batch(key, queue);
        }
        let squeue = self.cmd("squeue", &["-h", "-r", "--me", "-o", "%i %T"].map(String::from));
        body += &format!("n='\n'\nm=\nk=\nl=$({squeue}) && k=1 && {{ echo '#queue'; echo \"$l\"; }}\necho '#exits'\n");
        for (key, exit) in &sent {
            let e = q(&exit.to_string_lossy());
            body += &format!("if [ -f {e} ]; then echo \"{key} $(cat {e})\"; else case \"$n$l\" in *\"${{n}}{key} \"*) ;; *) m=$m,{key} ;; esac; fi\n");
        }
        if !sent.is_empty() {
            let sacct = self.cmd("sacct", &["-n", "-X", "-P", "--delimiter= ", "-o", "JobID,State"].map(String::from));
            body += &format!("[ -n \"$k\" ] && [ -n \"$m\" ] && a=$({sacct} -j \"${{m#,}}\") && {{ echo '#ended'; echo \"$a\"; }}\n");
        }
        if share {
            // `$USER` expands on the cluster, where the account name differs from this host's.
            let args = ["-h", "-P", "-A", &self.cfg.account, "-o", "FairShare"].map(String::from);
            body += &format!("s=$({} -u \"$USER\") && {{ echo '#share'; echo \"$s\"; }}\n", self.cmd("sshare", &args));
        }
        if load {
            let (_, all, mine) = self.unit();
            let sinfo = self.cmd("sinfo", &["-h", "-o", all].map(String::from));
            let squeue = self.cmd("squeue", &["-h", "--me", "-t", "R", "-o", mine].map(String::from));
            body += &format!("t=$({sinfo}) && u=$({squeue}) && {{ echo '#load'; echo \"$t\"; echo \"$u\"; }}\n");
        }
        let label = format!("slot {} sbatch, {} scancel, {} tracked", keyed.len(), kills.len(), sent.len());
        let Some(text) = self.call(label, &body).await else {
            // Nothing came back (the header failed): requeue and retry next slot.
            let mut st = self.st.lock().unwrap();
            st.kills.extend(kills);
            st.queues.extend(keyed.into_iter().map(|(_, q)| q));
            return;
        };
        self.settle(parse_reply(&text), keyed, share);
    }

    /// One gated call: `body` runs on the cluster from scratch, as one ssh. `label` is what
    /// `calls` records. A script that dies midway still returns what it printed, so the groups
    /// it submitted are not lost; `None` means it printed nothing.
    async fn call(&self, label: String, body: &str) -> Option<String> {
        {
            let mut st = self.st.lock().unwrap();
            let now = Instant::now();
            st.next_ok = Some(now + GATE);
            st.calls.push((now, label.clone()));
        }
        // sockeye refuses an sbatch run from /arc/home, so every call runs from scratch. No `set -e`:
        // a failing section must not skip the rest.
        let scratch = q(&self.cfg.scratch.to_string_lossy());
        let ran = self.host.run(&format!("mkdir -p {scratch} && cd {scratch} || exit 1\n{body}exit 0\n")).await;
        let mut st = self.st.lock().unwrap();
        let (ok, text, err) = match ran {
            Ok(r) => (r.ok, r.stdout, r.stderr),
            Err(e) => (false, String::new(), e.to_string()),
        };
        st.error = (!ok).then(|| format!("{label}: {}", err.trim()));
        if let Some(e) = &st.error {
            tracing::warn!("{e}");
        }
        (ok || !text.is_empty()).then_some(text)
    }

    fn settle(&self, reply: Reply, queues: Vec<(String, Queue)>, share_asked: bool) {
        let now = Instant::now();
        let mut st = self.st.lock().unwrap();
        let mut changed = false;
        for (key, queue) in queues {
            let answer = reply.sbatch.get(&key);
            match (answer, answer.and_then(|a| submitted(a))) {
                (_, Some(id)) => {
                    changed = true;
                    for (i, j) in queue.jobs.iter().enumerate() {
                        let task = format!("{id}_{i}");
                        match st.jobs.get_mut(&j.promise) {
                            Some(e) => e.1 = Slot::Sent(task),
                            None => st.kills.push(task), // killed while sbatch was running
                        }
                    }
                }
                // Slurm answered with an error: the group's jobs fail with its text.
                (Some(err), None) => {
                    tracing::warn!("sbatch: {err}");
                    st.error = Some(format!("sbatch: {err}"));
                    for j in &queue.jobs {
                        if st.jobs.remove(&j.promise).is_some() {
                            changed = true;
                            let _ = self.done.send((j.promise.clone(), End { code: -1, reason: Some(format!("sbatch: {err}")) }));
                        }
                    }
                }
                // No answer at all: the script ended before it; try the group again.
                (None, None) => st.queues.push(queue),
            }
        }
        if share_asked {
            let f = reply.share.unwrap_or(DEFAULT_SHARE).clamp(0.0, 1.0);
            st.share = Some((now, f));
        }
        if let Some(load) = parse_load(&reply.load, self.unit().0) {
            st.load = Some(load);
        }
        let mut ended: Vec<(PromiseId, End)> = vec![];
        let mut missing = HashMap::new();
        for (promise, (_, slot)) in &st.jobs {
            let Slot::Sent(key) = slot else { continue };
            if let Some(end) = reply.exits.get(key.as_str()) {
                ended.push((promise.clone(), end.clone()));
            } else if reply.queue.as_ref().is_some_and(|m| !m.contains_key(key)) {
                // Unlisted with no `exit`. A state Slurm ends a task with settles it. Otherwise it fails
                // only once it stays missing past the grace: squeue can omit a task just submitted,
                // sacct lags squeue, and a compute node's `exit` reaches the login node late on a
                // shared filesystem.
                let state = reply.ended.get(key.as_str());
                let killed = state.is_some_and(|s| KILLED.contains(&s.as_str()));
                let since = st.missing.get(promise).copied().unwrap_or(now);
                if !killed && now < since + MISSING_GRACE {
                    missing.insert(promise.clone(), since);
                } else {
                    ended.push((promise.clone(), End { code: -1, reason: state.cloned() }));
                }
            }
        }
        changed |= !ended.is_empty();
        for (promise, _) in &ended {
            st.jobs.remove(promise);
        }
        for end in ended {
            let _ = self.done.send(end);
        }
        if let Some(map) = reply.queue {
            st.squeue = Some((now, map));
            st.missing = missing;
        }
        st.wanted = false;
        if changed {
            self.persist(&st);
        }
    }
}

/// The job id in an `sbatch` reply (`Submitted batch job <id>`).
fn submitted(ans: &str) -> Option<u64> {
    ans.split("Submitted batch job ").nth(1)?.split_whitespace().next()?.parse().ok()
}

#[async_trait]
impl Backend for SlurmBackend {
    /// Queue wait plus batching wait, from the caches only. Queue wait is
    /// `MAX_QUEUE_WAIT * (1 - fair-share)^2`; the provider adds the load of the jobs it has won.
    /// Batching wait is the time to the next slot: the hold of the oldest queued launch, or the gate.
    async fn start_eta(&self, _res: &Resources) -> f64 {
        let now = Instant::now();
        let (queue_wait, batch_wait, want) = {
            let mut st = self.inner.st.lock().unwrap();
            let want = st.touch(now);
            let share = st.share.map_or(DEFAULT_SHARE, |c| c.1);
            let queue_wait = MAX_QUEUE_WAIT * (1.0 - share).powi(2);
            let ready = st.queues.iter().map(|q| q.since).min().unwrap_or(now) + HOLD;
            let slot = ready.max(st.next_ok.unwrap_or(now));
            (queue_wait, (slot - now).as_secs_f64(), want)
        };
        if want {
            self.inner.wake.notify_one();
        }
        queue_wait + batch_wait
    }

    /// Whole-node clusters allocate `node_cpus` whatever the job asks for.
    fn utilization(&self, res: &Resources) -> f64 {
        match self.inner.cfg.node_cpus {
            Some(node) => (res.cpus() as f64 / node as f64).clamp(0.0, 1.0),
            None => 1.0,
        }
    }

    fn pooled(&self) -> bool {
        false
    }

    /// Reads the load again once the last reading is an hour old, but only over an open login.
    fn load(&self) -> Option<Value> {
        let st = self.inner.st.lock().unwrap();
        if st.load_due() {
            let inner = self.inner.clone();
            tokio::spawn(async move {
                if inner.host.signed_in().await {
                    let mut st = inner.st.lock().unwrap();
                    st.load_wanted = st.load_due();
                    drop(st);
                    inner.wake.notify_one();
                }
            });
        }
        st.load.clone()
    }

    /// A promise already submitted (recovered from `jobs.json`) is left to the next slot.
    async fn launch(&self, job: JobSpec) -> anyhow::Result<()> {
        {
            let mut st = self.inner.st.lock().unwrap();
            if matches!(st.jobs.get(&job.promise), Some((_, Slot::Sent(_)))) {
                return Ok(());
            }
            let p = self.inner.profile(&job).map_err(|e| anyhow::anyhow!("sbatch options: {e}"))?;
            st.jobs.insert(job.promise.clone(), (job.workdir.clone(), Slot::Queued));
            match st.queues.iter_mut().find(|q| q.profile == p) {
                Some(q) => q.jobs.push(job),
                None => st.queues.push(Queue { profile: p, since: Instant::now(), jobs: vec![job] }),
            }
        }
        self.inner.wake.notify_one();
        Ok(())
    }

    async fn life(&self, promise: &str) -> Value {
        let now = Instant::now();
        let (state, task, error, want) = {
            let mut st = self.inner.st.lock().unwrap();
            let want = st.touch(now);
            let Some((_, slot)) = st.jobs.get(promise) else {
                return json!({"backend": "slurm", "state": "unknown"});
            };
            let (state, task) = match slot {
                Slot::Queued => ("queued".to_string(), None),
                Slot::Sent(k) => {
                    let s = match &st.squeue {
                        None => "submitted".to_string(),
                        Some((_, m)) => m.get(k).cloned().unwrap_or_else(|| "not-in-queue".into()),
                    };
                    (s, Some(k.clone()))
                }
            };
            (state, task, st.error.clone(), want)
        };
        if want {
            self.inner.wake.notify_one();
        }
        json!({"backend": "slurm", "state": state, "task": task, "error": error})
    }

    async fn kill(&self, promise: &str) {
        let mut st = self.inner.st.lock().unwrap();
        let Some((_, slot)) = st.jobs.remove(promise) else { return };
        match slot {
            Slot::Queued => {
                for q in &mut st.queues {
                    q.jobs.retain(|j| j.promise != promise);
                }
                st.queues.retain(|q| !q.jobs.is_empty());
            }
            Slot::Sent(key) => {
                st.kills.push(key);
                self.inner.persist(&st);
                drop(st);
                self.inner.wake.notify_one();
            }
        }
    }
}

#[cfg(test)]
mod tests;
