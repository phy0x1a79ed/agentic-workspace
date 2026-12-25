//! The live objects behind the verb table: the [`Backend`] every verb acts through, [`Live`] over
//! this host's sessions, daemon, warm pool and containers, and the boot that migrates the old
//! state, re-arms the follow-ups an earlier process still owed and starts the background loops.

use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use awm_plan::DROPPED;
use awm_harness::claude::cli::{self, JobProbe, Probe, ProcessRunner, Runner, StopOutcome};
use awm_harness::claude::launch::LaunchError;
use awm_harness::claude::roster::{self, JobId};
use awm_harness::claude::ClaudeHome;
use awm_harness::contract::Reporter;
use awm_plugin_sdk::config::{self, EdgeList};
use awm_plugin_sdk::ids::SessionId;
use awm_plugin_sdk::{spawn_supervised, Call, CallOpts, Hub};
use serde_json::{json, Value};

use crate::claim::DaemonKeys;
use crate::control::{self, ControlError, RemoveJob, Remover, Target};
use crate::isolated::{self, Isolated};
use crate::jobs::{self, JobWatch};
use crate::keeper::{self, Keeper};
use crate::lane::{Host, LaneError};
use crate::lifecycle::{self, DaemonGate, Effects as _};
use crate::lineage::{self, Mode, Procfs};
use crate::memwatch::{self, MemWatch, Notify, SystemNode};
use crate::paths::{JobsMax, Paths};
use crate::permission_mode::{self, ModeResult};
use crate::target::Resolve;
use crate::pool::{self, LiveTerminals, Pool};
use crate::promises::{Pending, Promises};
use crate::reconcile::{self, Bookkeeping, LivePool};
use crate::resume::{self, LiveLiveness, LiveWatch, LiveWorld, Resumer};
use crate::seed::{self, LiveLauncher};
use crate::sender::{SendError, SendRequest, Sender};
use crate::sessions::Sessions;
use crate::transcript::Tail;
use crate::verbs::{py_repr, App};
use crate::watcher::{self, LiveProbe};
use crate::{claim, hooks_reconcile, migrate, remove, session_events};

/// How long a supervised loop waits before it is started again after it died.
pub const RESPAWN: Duration = Duration::from_secs(5);
/// The user unit the Python cch synced isolated logins with; the watch in-process replaces it.
pub const LOGIN_SYNC_UNIT: &str = "awm-isolated-login-sync.service";
const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long after a relaunch a job with no bridge change has its recorded switch compared.
pub const RC_SETTLE: Duration = Duration::from_secs(20);
/// How long after a relaunch a bridge change still counts as the relaunch settling.
pub const RC_WINDOW: Duration = Duration::from_secs(120);

/// One control verb, as the verb table hands it to [`Backend::control`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Message { text: String, confirm: bool },
    /// The first message of a session that was just resumed.
    WakeMessage { text: String },
    Interrupt,
    Model(String),
    Effort(String),
    Rename(String),
    Cd { path: String, brief: String },
    RemoteControl { on: bool, name: Option<String> },
    Mcp { action: String, server: String },
    Link,
    /// Answer the plan that waits in the dialog. An approval counts for `version` of the doc.
    PlanAnswer { version: String, approve: bool, reason: String },
    /// Put the session in plan mode, or take it out with nothing approved.
    PlanMode(bool),
    TakeBack,
    /// Stop the session. Without `keep` its job is removed; with it the job stays to resume.
    Stop { confirm: bool, keep: bool },
}

/// A lifecycle verb, as the verb table hands it to [`Backend::lifecycle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Life {
    Start,
    Adopt,
    Resume,
    Stop,
}

/// A warm-pool verb, as the verb table hands it to [`Backend::pool`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolOp {
    /// The pool summary `list` carries.
    Status,
    Claim(String),
    Seed,
    Remove { apply: bool },
}

/// A verb called on another node's cch.
#[derive(Debug, Clone, PartialEq)]
pub struct PeerCall {
    pub node: String,
    pub tool: &'static str,
    pub verb: &'static str,
    pub args: Value,
    pub timeout: Duration,
}

/// Who called a verb, from the call's identity and its connection: never from its arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Who {
    /// The calling session's canonical id.
    pub session: Option<String>,
    /// The calling session's name.
    pub name: Option<String>,
    /// The node the caller runs on, when it is not this one.
    pub peer: Option<String>,
    /// The calling session's mode, as its token carries it. Unknown without a token.
    pub mode: Mode,
    /// The plugin that made the call, which only a plugin can be.
    pub plugin: Option<String>,
}

impl Who {
    pub fn of(call: &Call) -> Self {
        let node = call.caller_node();
        Self {
            session: call.caller_session().and_then(SessionId::checked),
            name: call.caller.name.clone().filter(|n| !n.is_empty()),
            peer: (call.remote() || node != call.ctx.env().node).then(|| node.to_string()),
            mode: call.identity.as_ref().map_or(Mode::Unknown, |id| Mode::from_wire(id.mode.as_deref())),
            plugin: call.caller_plugin().map(str::to_string),
        }
    }
}

/// Everything the verbs do beyond reading cch's and Claude Code's files under [`Backend::paths`].
/// [`Live`] is the real one; the tests fake it.
pub trait Backend: Send + Sync + 'static {
    type Docker: isolated::Docker;

    fn paths(&self) -> &Paths;
    fn home(&self) -> &ClaudeHome {
        &self.paths().home
    }
    /// This node's isolated sessions.
    fn isolated(&self) -> &Isolated<Self::Docker>;
    /// What cch takes the session at `pid` to be: `session`, `session_id`, `pid`, `hosting`, `pane`.
    fn describe_caller(&self, pid: Option<u32>) -> impl Future<Output = Result<Value, LaneError>> + Send;
    /// The mode the session at `pid` was started with, for the gateway's gate.
    fn mode_of(&self, pid: Option<i64>) -> impl Future<Output = Mode> + Send;
    /// The session `job` names, or the caller's own ([`control::resolve`]).
    fn resolve(&self, job: Option<String>, caller: Option<String>) -> impl Future<Output = Result<Target, ControlError>> + Send;
    /// Every session whose whole name is `name` ([`control::named`]).
    fn named(&self, name: &str) -> impl Future<Output = Vec<Target>> + Send;
    fn control(&self, op: Op, job: Option<String>, caller: Option<String>) -> impl Future<Output = Result<Value, ControlError>> + Send;
    /// Type into the caller's own session, arming the resume a slash command is owed.
    fn send(&self, req: SendRequest) -> impl Future<Output = Result<Value, SendError>> + Send;
    fn ensure_bypass(&self, pid: Option<u32>, expect: Option<String>) -> impl Future<Output = Result<ModeResult, LaneError>> + Send;
    /// Every promise still worth keeping, clearing the ones that are not.
    fn pending(&self) -> impl Future<Output = Vec<Pending>> + Send;
    /// Why a caller on `peer` may not act on this node's sessions, or None if it may.
    fn caller_refusal(&self, peer: Option<String>) -> impl Future<Output = Option<String>> + Send;
    /// Why this node runs no sessions for others, or None when it does.
    fn station_refusal(&self) -> impl Future<Output = Option<String>> + Send;
    fn node_name(&self) -> String;
    fn call_peer(&self, call: PeerCall) -> impl Future<Output = Result<Value, String>> + Send;
    /// `lifecycle`'s `start`, `adopt`, `resume` or `stop` over `args`, its own refusals included.
    fn lifecycle(&self, verb: Life, args: Value, who: Who) -> impl Future<Output = Value> + Send;
    /// The scope's worktree, created through the scopes service when absent; else why not.
    fn resolve_worktree(&self, project: String, scope: String) -> impl Future<Output = Result<PathBuf, String>> + Send;
    /// The session rows of `list` ([`lifecycle::collect`]).
    fn collect(&self, project: Option<String>, scope: Option<String>) -> impl Future<Output = Vec<Value>> + Send;
    /// The short ids of the background jobs whose process still runs.
    fn live_jobs(&self) -> impl Future<Output = BTreeSet<String>> + Send;
    /// Return once a daemon runs, asking the keeper first; else the refusal.
    fn ensure_daemon(&self, action: &'static str) -> impl Future<Output = Result<(), String>> + Send;
    /// One warm-pool verb's answer; an error is a failure the gateway answers as one.
    fn pool(&self, op: PoolOp) -> impl Future<Output = Result<Value, String>> + Send;
    /// One of the keeper's `daemon_*` verbs.
    fn daemon(&self, verb: &str, args: &Value) -> impl Future<Output = Value> + Send;
}

/// Why a caller on `peer` may not start or stop sessions here, or None if it may: a peer must
/// hold an edge to this node.
pub fn caller_refusal(peer: Option<&str>, edges: impl FnOnce() -> anyhow::Result<EdgeList>) -> Option<String> {
    let node = config::label(peer?);
    let admitted = match edges() {
        Ok(edges) => edges.reaches(&node, &config::here()),
        Err(e) => return Some(format!("the fleet edge list is invalid: {e}")),
    };
    (!admitted).then(|| {
        format!(
            "peer {} holds no edge to this node; only a peer that reaches this node may start or stop sessions",
            py_repr(&node)
        )
    })
}

/// A kept stop: `claude stop` alone, so the job resumes by its session id (`sessions.md` R10). A
/// job whose worker is already gone counts as stopped, and a stop is recorded in its state file.
#[derive(Debug, Clone)]
pub struct StopKeeping<R, P> {
    pub paths: Paths,
    pub runner: R,
    pub probe: P,
}

impl<R, P> Remover for StopKeeping<R, P>
where
    R: Runner + Send + Sync + 'static,
    P: Probe + Clone + Send + Sync + 'static,
{
    async fn remove(&self, job: &JobId) -> StopOutcome {
        let mut out = cli::stop_keeping(job, &self.paths.claude_bin, &self.runner).await;
        if !out.stopped {
            let (probe, id) = (self.probe.clone(), job.clone());
            if !tokio::task::spawn_blocking(move || probe.worker_alive(&id)).await.unwrap_or(true) {
                out.stopped = true;
                out.detail = "it had already stopped".into();
            }
        }
        if out.stopped {
            let (paths, short) = (self.paths.clone(), job.to_string());
            let _ = tokio::task::spawn_blocking(move || lifecycle::record_stop(&paths, &short)).await;
        }
        out
    }
}

/// The keeper as lifecycle's daemon gate: in-process, never a call back through the gateway.
pub struct KeeperGate {
    pub keeper: Arc<Keeper>,
    pub home: ClaudeHome,
}

impl DaemonGate for KeeperGate {
    async fn pid(&self) -> Option<u32> {
        let home = self.home.clone();
        tokio::task::spawn_blocking(move || roster::daemon_pid(&home)).await.ok().flatten()
    }

    async fn ensure(&self, timeout: Duration) -> Result<Value, String> {
        Ok(self.keeper.ensure(timeout.as_secs_f64().min(keeper::ENSURE_CAP_S)).await)
    }
}

/// Lifecycle's bookkeeping for the pool loop. The sync two run on the blocking pool.
#[derive(Clone)]
pub struct Books<E> {
    pub fx: E,
}

impl<E: lifecycle::Effects> Bookkeeping for Books<E> {
    async fn adopt_pending(&self) -> anyhow::Result<Vec<String>> {
        let fx = self.fx.clone();
        Ok(tokio::task::spawn_blocking(move || lifecycle::adopt_pending(&fx, None)).await?)
    }

    async fn prune_pins(&self) -> anyhow::Result<Vec<String>> {
        Ok(lifecycle::prune_pins(&self.fx).await)
    }

    async fn prune_lineage(&self) -> anyhow::Result<Vec<String>> {
        let fx = self.fx.clone();
        Ok(tokio::task::spawn_blocking(move || lifecycle::prune_lineage(&fx, None)).await?)
    }
}

fn station() -> Option<String> {
    lifecycle::station_refusal(config::edges(), &config::node_name())
}

/// The live resume watcher: one detached task per promise.
pub type Watch = LiveWatch<Host, Host, LiveProbe, LiveWorld>;
/// Lifecycle over this host, the in-process keeper and the hub.
pub type LifeFx = lifecycle::Live<KeeperGate, Hub>;
type PoolLauncher = LiveLauncher<fn() -> Option<String>>;
type PoolLoop = reconcile::Loop<LivePool<Procfs, LiveTerminals, PoolLauncher, ProcessRunner>, Books<LifeFx>>;

/// The real [`Backend`]: this host's records, tmux server, daemon, warm pool and containers, the
/// promise store, and the hub.
pub struct Live {
    pub paths: Arc<Paths>,
    pub host: Host,
    pub promises: Promises,
    pub reporter: Reporter,
    pub watch: Watch,
    pub hub: Hub,
    pub keeper: Arc<Keeper>,
    pub life: LifeFx,
    pub iso: Arc<Isolated>,
    pub pool: Pool<Procfs, LiveTerminals>,
    pub pool_loop: Arc<PoolLoop>,
    launcher: PoolLauncher,
    fx: control::Live<Watch>,
}

impl Live {
    /// The live objects over `paths`, reporting to reflection through `hub`.
    pub fn new(paths: Paths, hub: Hub) -> Self {
        let home = paths.home.clone();
        let host = Host::live(home.clone(), None);
        let promises = Promises::new(paths.promises_dir());
        let reporter = resume::reporter(hub.clone(), &promises);
        let sender = Sender { detect: host.clone(), opener: host.clone(), probe: LiveProbe { home: home.clone() } };
        let resumer = Resumer::new(sender, LiveWorld { home: home.clone() }, promises.clone(), reporter.clone());
        let watch = LiveWatch { resumer };
        let fx = control::Live::new(paths.clone(), host.clone(), promises.clone(), watch.clone());
        let keeper = Arc::new(Keeper::system(&paths));
        let life = lifecycle::Live::new(paths.clone(), KeeperGate { keeper: keeper.clone(), home }, hub.clone());
        let iso = Arc::new(Isolated::live(&paths));
        let paths = Arc::new(paths);
        let pool = Pool::new(paths.clone(), Procfs, LiveTerminals);
        let launcher: PoolLauncher = LiveLauncher::new(station as fn() -> Option<String>);
        let tend = LivePool { pool: pool.clone(), launcher: launcher.clone(), runner: ProcessRunner };
        let pool_loop = Arc::new(reconcile::Loop::new(paths.clone(), tend, Books { fx: life.clone() }));
        Self { paths, host, promises, reporter, watch, hub, keeper, life, iso, pool, pool_loop, launcher, fx }
    }

    fn sender(&self) -> Sender<Host, Host, LiveProbe> {
        Sender { detect: self.host.clone(), opener: self.host.clone(), probe: LiveProbe { home: self.paths.home.clone() } }
    }

    fn liveness(&self) -> LiveLiveness {
        LiveLiveness { home: self.paths.home.clone(), reporter: self.reporter.clone() }
    }

    /// Move the old state over, re-arm the follow-ups the process this one replaced still owed,
    /// resend the events reflection did not take, put the hooks in place, then start the loops.
    /// The service answers no verb until this returns.
    pub async fn boot(&self) {
        // The promise store moved to `<service dir>/pending`: the replay reads the migrated one.
        migrate::migrate(&self.paths).await;
        self.replay().await;
        let prefix = jobs::apply(&self.paths.keep, &self.keeper.host).await;
        let hooks = hooks_reconcile::reconcile(&self.paths, prefix.as_deref()).await;
        for change in &hooks.changes {
            tracing::info!("cch: hooks: {change}");
        }
        if let Some(e) = &hooks.error {
            tracing::warn!("cch: the hook reconcile failed: {e}");
        }
        tokio::spawn(disable_login_sync_unit());
        let paths = self.paths.clone();
        if let Ok(Err(r)) = tokio::task::spawn_blocking(move || lifecycle::ensure_starts_dir(&paths)).await {
            tracing::warn!("cx: {r}");
        }
        self.spawn_loops();
    }

    async fn replay(&self) {
        let home = self.paths.home.clone();
        let mut watch = self.watch.clone();
        let out = resume::replay_pending(
            &self.promises,
            &self.liveness(),
            watcher::now_ms(),
            |pid| Tail::new(home.clone(), pid),
            &mut watch,
        )
        .await;
        if out["pending"].as_u64().unwrap_or(0) > 0 {
            tracing::info!("cch: {} pending resume(s) found on boot, {} re-armed", out["pending"], out["resumed"]);
        }
        let reporter = self.reporter.clone();
        tokio::spawn(async move {
            let sent = reporter.resend().await;
            if sent > 0 {
                tracing::info!("cch: resent {sent} spooled harness events");
            }
        });
    }

    /// The keeper, the memory and job watches, the pool loop, the isolated login sync and the session
    /// events, each respawned if it dies.
    fn spawn_loops(&self) {
        let k = self.keeper.clone();
        spawn_supervised("keep.reconcile", RESPAWN, move || keep_daemon_running(k.clone()));
        let (home, hub) = (self.paths.home.clone(), self.hub.clone());
        let notify =
            Notify { node: config::node_name(), operator: self.paths.operator_dm.clone(), social_peer: self.paths.social_peer.clone() };
        let low = self.paths.keep.memory_low;
        spawn_supervised("keep.memory", RESPAWN, move || {
            watch_memory(MemWatch::new(low), SystemNode { home: home.clone() }, hub.clone(), notify.clone())
        });
        if self.paths.keep.jobs_max != JobsMax::Off {
            let threshold = self.paths.keep.jobs_pressure;
            spawn_supervised("keep.jobs", RESPAWN, move || watch_jobs(JobWatch::system(threshold)));
        }
        // Spawned even when the pool is off: the bookkeeping in its tick runs regardless.
        if let Some(why) = self.pool_loop.enabled() {
            tracing::info!("cx: not tending the warm pool — {why}");
        }
        let l = self.pool_loop.clone();
        spawn_supervised("cx.reconcile", RESPAWN, move || {
            let l = l.clone();
            async move {
                l.run().await;
                Ok(())
            }
        });
        let iso = self.iso.clone();
        spawn_supervised("cch.isolated-login", RESPAWN, move || {
            let iso = iso.clone();
            async move {
                iso.watch(isolated::WATCH_EVERY).await;
                Ok(())
            }
        });
        let (rc, rc_events) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(restore_after_relaunch(self.fx.clone(), self.paths.clone(), rc_events));
        let (paths, gw) = (self.paths.clone(), Arc::new(self.hub.clone()));
        spawn_supervised("cch.session-events", RESPAWN, move || {
            let (paths, gw, rc) = (paths.clone(), gw.clone(), rc.clone());
            async move {
                session_events::run(paths, gw, rc).await;
                Ok(())
            }
        });
    }
}

/// Put each relaunched job's Remote Control back to its last recorded switch, once per relaunch.
/// Claude Code relaunches a job with the flags it was created with, so a switch made since would
/// otherwise be lost. The compare runs on each bridge change within [`RC_WINDOW`], and once at
/// [`RC_SETTLE`] for a bridge that never changes. A bridge change that matches the switch, or one
/// put back, ends the relaunch, so a later `/rc` is left alone. A session still booting refuses
/// the switch, so a refused try is made again after [`RC_SETTLE`] until the window closes. A
/// dropped bridge is put back at once, one try per drop. A deliberate off can read as a drop for a
/// moment, so the switch must be on record before the bridge goes.
async fn restore_after_relaunch(fx: control::Live<Watch>, paths: Arc<Paths>, mut events: tokio::sync::mpsc::UnboundedReceiver<session_events::Rc>) {
    let mut open: std::collections::HashMap<String, tokio::time::Instant> = Default::default();
    let (settle, mut settled) = tokio::sync::mpsc::unbounded_channel::<String>();
    let look_again = |job: String| {
        let settle = settle.clone();
        tokio::spawn(async move {
            tokio::time::sleep(RC_SETTLE).await;
            let _ = settle.send(job);
        });
    };
    loop {
        let (job, bridged) = tokio::select! {
            Some(event) = events.recv() => match event {
                session_events::Rc::Relaunched(job) => {
                    open.insert(job.clone(), tokio::time::Instant::now() + RC_WINDOW);
                    look_again(job);
                    continue;
                }
                session_events::Rc::Bridge(job) => (job, true),
                session_events::Rc::Dropped(job) => {
                    restore_switch(&fx, &paths, &job, "dropped").await;
                    continue;
                }
            },
            Some(job) = settled.recv() => (job, false),
            else => return,
        };
        let now = tokio::time::Instant::now();
        open.retain(|_, end| now < *end);
        if !open.contains_key(&job) {
            continue;
        }
        match restore_switch(&fx, &paths, &job, "relaunched").await {
            Some(false) => look_again(job),
            None if !bridged => {}
            _ => drop(open.remove(&job)),
        }
    }
}

/// Compare `job`'s bridge with its recorded switch and put the switch back if they differ. None
/// when there was nothing to put back, else whether the session took it.
async fn restore_switch(fx: &control::Live<Watch>, paths: &Arc<Paths>, job: &str, cause: &str) -> Option<bool> {
    let (paths, j) = (paths.clone(), job.to_string());
    let recorded = tokio::task::spawn_blocking(move || {
        let id = lifecycle::session_of_job(&paths, &j)?;
        lifecycle::read_lineage(&paths, &id).map(|rec| (id, rec))
    })
    .await
    .ok()
    .flatten();
    let (id, want) = recorded.and_then(|(id, rec)| Some((id, rec.get("remote_control").cloned()?)))?;
    let on = want.as_bool().unwrap_or_else(|| want.as_str().is_some_and(|s| !s.is_empty()));
    let out = control::restore_remote_control(fx, job, &id, on, want.as_str()).await?;
    let shown = if on { "on" } else { "off" };
    let took = out.as_ref().is_ok_and(|out| out.get("ok").and_then(serde_json::Value::as_bool) == Some(true));
    match out {
        Ok(out) => tracing::info!("cch: {cause} {job}: Remote Control put back {shown}: {out}"),
        Err(e) => tracing::warn!("cch: {cause} {job}: Remote Control could not be put back {shown}: {e}"),
    }
    Some(took)
}

async fn keep_daemon_running(keeper: Arc<Keeper>) -> anyhow::Result<()> {
    loop {
        keeper.tick().await;
        tokio::time::sleep(keeper::TICK).await;
    }
}

async fn watch_memory(mut watch: MemWatch, node: SystemNode, hub: Hub, notify: Notify) -> anyhow::Result<()> {
    loop {
        memwatch::memory_tick(&mut watch, &node, &hub, &notify, epoch_now()).await;
        tokio::time::sleep(memwatch::TICK).await;
    }
}

async fn watch_jobs(mut watch: JobWatch) -> anyhow::Result<()> {
    loop {
        watch.tick(|pid| awm_plugin_sdk::procfs::start_ticks(pid).is_some());
        tokio::time::sleep(memwatch::TICK).await;
    }
}

/// Boot `app` ([`Live::boot`]), then bring back the pinned jobs a host reboot ended, in the
/// background once the daemon is up.
pub async fn boot(app: Arc<App<Live>>) {
    app.backend.boot().await;
    let record = app.backend.paths.cx_state.join(crate::verbs::REVIVE_RECORD);
    spawn_supervised("cch.revive", RESPAWN, move || {
        let (app, record) = (app.clone(), record.clone());
        async move {
            app.revive_after_boot(std::path::Path::new(crate::verbs::BOOT_ID), &record).await;
            // One pass a boot: parked, so the supervisor does not run it again.
            std::future::pending::<()>().await;
            Ok(())
        }
    });
}

/// Disable the Python cch's login-sync user unit when it is installed; best effort, logged.
async fn disable_login_sync_unit() {
    let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) else { return };
    let config = std::env::var_os("XDG_CONFIG_HOME").filter(|c| !c.is_empty()).map_or_else(|| PathBuf::from(&home).join(".config"), PathBuf::from);
    if !tokio::fs::try_exists(config.join("systemd").join("user").join(LOGIN_SYNC_UNIT)).await.unwrap_or(false) {
        return;
    }
    let run = tokio::process::Command::new("systemctl")
        .args(["--user", "disable", "--now", LOGIN_SYNC_UNIT])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(SYSTEMCTL_TIMEOUT, run).await {
        Ok(Ok(out)) if out.status.success() => tracing::info!("cch: disabled {LOGIN_SYNC_UNIT}; cch syncs isolated logins itself"),
        Ok(Ok(out)) => tracing::warn!("cch: could not disable {LOGIN_SYNC_UNIT}: {}", String::from_utf8_lossy(&out.stderr).trim()),
        Ok(Err(e)) => tracing::warn!("cch: could not disable {LOGIN_SYNC_UNIT}: {e}"),
        Err(_) => tracing::warn!("cch: disabling {LOGIN_SYNC_UNIT} timed out"),
    }
}

fn epoch_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

impl Live {
    /// Walk the session's permission mode to plan mode, or out of it. Leaving rejects a proposed
    /// plan first, because its dialog covers the prompt, and the rejection tells the agent.
    async fn plan_mode(&self, on: bool, job: Option<&str>, caller: Option<&str>) -> Result<Value, ControlError> {
        let t = control::resolve(&self.fx, job, caller).await?;
        let uuid = t.session_id.clone().unwrap_or_default();
        let path = crate::transcript::path_for(&self.paths.home, &uuid).await;
        let mut told = false;
        if !on {
            let (home, id, from) = (self.paths.home.clone(), uuid.clone(), path.clone());
            let seen = crate::verbs::blocking(move || from.and_then(|p| crate::plan::look(&home, &id, &p, true).ok())).await;
            match seen {
                Some(seen) if seen.call.is_some() => {
                    let out = crate::plan::answer(&self.fx, "", false, DROPPED, job, caller).await?;
                    if out["ok"] != json!(true) {
                        return Ok(out);
                    }
                    told = true;
                }
                Some(seen) if !seen.mode.on => return Ok(json!({"ok": true, "plan_mode": false})),
                _ => {}
            }
        }
        let want = if on { "plan" } else { permission_mode::TARGET_MODE };
        let lane = self.host.resolve(t.pid, None).await?;
        let walked = permission_mode::switch(&self.host, &lane, want).await?;
        if !walked.ok {
            return Ok(json!({"ok": false, "error": walked.error.unwrap_or_else(|| "the mode did not change".into())}));
        }
        crate::plan::note_switch(&uuid, path.as_deref(), on);
        if !on && !told {
            let sent = control::message(&self.fx, t.job.as_deref().or(job), DROPPED, caller, false).await?;
            if sent["ok"] == json!(false) {
                tracing::warn!("cch: the session was not told that its plan was dropped: {sent}");
            }
        }
        Ok(json!({"ok": true, "plan_mode": on}))
    }
}

impl Backend for Live {
    type Docker = isolated::DockerCli;

    fn paths(&self) -> &Paths {
        &self.paths
    }

    fn isolated(&self) -> &Isolated {
        &self.iso
    }

    async fn describe_caller(&self, pid: Option<u32>) -> Result<Value, LaneError> {
        self.sender().describe_caller(pid).await
    }

    async fn mode_of(&self, pid: Option<i64>) -> Mode {
        let Some(pid) = pid else { return Mode::Unknown };
        let paths = self.paths.clone();
        match tokio::task::spawn_blocking(move || lineage::mode_of(&paths, &Procfs, pid)).await {
            Ok(mode) => mode,
            Err(e) => {
                // A mode that cannot be read restricts hardest.
                tracing::warn!("cch: could not read the mode of pid {pid}: {e}");
                Mode::Unknown
            }
        }
    }

    async fn resolve(&self, job: Option<String>, caller: Option<String>) -> Result<Target, ControlError> {
        control::resolve(&self.fx, job.as_deref(), caller.as_deref()).await
    }

    async fn named(&self, name: &str) -> Vec<Target> {
        control::named(&self.fx, name).await
    }

    async fn control(&self, op: Op, job: Option<String>, caller: Option<String>) -> Result<Value, ControlError> {
        let (fx, job, caller) = (&self.fx, job.as_deref(), caller.as_deref());
        match op {
            Op::Message { text, confirm } => control::message(fx, job, &text, caller, confirm).await,
            Op::WakeMessage { text } => control::wake_message(fx, job, &text, caller).await,
            Op::Interrupt => control::interrupt(fx, job, caller).await,
            Op::Model(name) => control::model(fx, &name, job, caller).await,
            Op::Effort(level) => control::effort(fx, &level, job, caller).await,
            Op::Rename(name) => control::rename(fx, &name, job, caller).await,
            Op::Cd { path, brief } => control::cd(fx, &path, job, caller, &brief).await,
            Op::RemoteControl { on, name } => control::remote_control(fx, on, name.as_deref(), job, caller).await,
            Op::Mcp { action, server } => control::mcp(fx, &action, &server, job, caller).await,
            Op::Link => control::link(fx, job, caller).await,
            Op::TakeBack => control::take_back(fx, job, caller).await,
            Op::PlanAnswer { version, approve, reason } => crate::plan::answer(fx, &version, approve, &reason, job, caller).await,
            Op::PlanMode(on) => self.plan_mode(on, job, caller).await,
            Op::Stop { confirm, keep: false } => {
                let remove = RemoveJob { home: self.paths.home.clone(), claude: self.paths.claude_bin.clone() };
                control::stop(fx, job, caller, confirm, remove).await
            }
            Op::Stop { confirm, keep: true } => {
                let probe = JobProbe { home: self.paths.home.clone() };
                let remove = StopKeeping { paths: (*self.paths).clone(), runner: ProcessRunner, probe };
                control::stop(fx, job, caller, confirm, remove).await
            }
        }
    }

    async fn send(&self, req: SendRequest) -> Result<Value, SendError> {
        let tail = Tail::new(self.paths.home.clone(), req.caller_pid.unwrap_or_default());
        let mut watch = self.watch.clone();
        self.sender().send(&req, &self.promises, tail, &mut watch).await
    }

    async fn ensure_bypass(&self, pid: Option<u32>, expect: Option<String>) -> Result<ModeResult, LaneError> {
        permission_mode::ensure_bypass(&self.host, pid, expect.as_deref()).await
    }

    async fn pending(&self) -> Vec<Pending> {
        self.promises.load_all(watcher::now_ms(), &self.liveness()).await
    }

    async fn caller_refusal(&self, peer: Option<String>) -> Option<String> {
        tokio::task::spawn_blocking(move || caller_refusal(peer.as_deref(), config::edges))
            .await
            .unwrap_or_else(|e| Some(format!("could not check the caller: {e}")))
    }

    async fn station_refusal(&self) -> Option<String> {
        tokio::task::spawn_blocking(station).await.unwrap_or_else(|e| Some(format!("could not read the fleet: {e}")))
    }

    fn node_name(&self) -> String {
        config::node_name()
    }

    async fn call_peer(&self, call: PeerCall) -> Result<Value, String> {
        let opts = CallOpts { node: Some(call.node), timeout: call.timeout };
        self.hub.call_with(call.tool, call.verb, call.args, &opts).await.map_err(|e| e.to_string())
    }

    async fn lifecycle(&self, verb: Life, args: Value, who: Who) -> Value {
        let fx = &self.life;
        match verb {
            Life::Start => lifecycle::start(fx, &args, &who).await,
            Life::Adopt => lifecycle::adopt(fx, &args, &who).await,
            Life::Resume => lifecycle::resume(fx, &args, &who).await,
            Life::Stop => lifecycle::stop(fx, &args, &who).await,
        }
    }

    async fn resolve_worktree(&self, project: String, scope: String) -> Result<PathBuf, String> {
        lifecycle::resolve_worktree(&self.life, &project, &scope).await.map_err(|f| match f {
            lifecycle::Failure::Refused(r) => r.reason,
            lifecycle::Failure::Os(e) => format!("isolated start failed: {e}"),
        })
    }

    async fn collect(&self, project: Option<String>, scope: Option<String>) -> Vec<Value> {
        lifecycle::collect(&self.life, project.as_deref(), scope.as_deref()).await
    }

    async fn live_jobs(&self) -> BTreeSet<String> {
        let paths = self.paths.clone();
        tokio::task::spawn_blocking(move || {
            let sessions = Sessions::new(&paths, &Procfs);
            sessions.load().into_iter().filter(|s| sessions.is_alive(s)).map(|s| s.short).collect()
        })
        .await
        .unwrap_or_default()
    }

    async fn ensure_daemon(&self, action: &'static str) -> Result<(), String> {
        lifecycle::ensure_daemon(self.life.daemon(), action, lifecycle::ENSURE_TIMEOUT).await.map_err(|r| r.reason)
    }

    async fn pool(&self, op: PoolOp) -> Result<Value, String> {
        match op {
            PoolOp::Status => {
                let held = self.pool_loop.status();
                let now = epoch_now();
                Ok(self.pool.read(move |p| pool::status(p, now, Some(held))).await)
            }
            PoolOp::Claim(cwd) => {
                let out = claim::claim(&self.pool, &DaemonKeys, &cwd).await;
                if out.get("session_id").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
                    // Seed the replacement while the caller is still starting up, rather than up
                    // to a tick later.
                    self.pool_loop.kick();
                }
                Ok(out)
            }
            PoolOp::Seed => match seed::seed_one(&self.pool, &self.launcher).await {
                Ok(id) => Ok(json!({"session_id": id})),
                Err(LaunchError::Refused(why)) => Ok(json!({"session_id": null, "refused": why})),
                Err(e) => Err(e.to_string()),
            },
            PoolOp::Remove { apply: true } => {
                let done = remove::apply(&self.pool, &ProcessRunner, None).await;
                Ok(json!({"applied": done}))
            }
            PoolOp::Remove { apply: false } => Ok(json!({"plan": self.pool.read(|p| remove::plan(p, None)).await})),
        }
    }

    async fn daemon(&self, verb: &str, args: &Value) -> Value {
        keeper::handle(&self.keeper, verb, args).await.unwrap_or_else(|| json!({"ok": false, "error": format!("no daemon verb {verb}")}))
    }
}

#[cfg(test)]
mod tests {

    

    use super::*;

    #[test]
    fn caller_refusal_fails_closed_on_a_peer_it_cannot_place() {
        let empty = || Ok(EdgeList::default());
        assert_eq!(caller_refusal(None, empty), None);
        let far = caller_refusal(Some("far"), empty).unwrap();
        assert!(far.starts_with("peer 'far' holds no edge to this node"), "{far}");
        let broken = caller_refusal(Some("far"), || Err(anyhow::anyhow!("bad yaml"))).unwrap();
        assert!(broken.contains("bad yaml"), "{broken}");
    }

    // --- tests/test_cch_hub.py ---

}
