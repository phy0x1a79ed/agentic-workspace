//! The provider: prices offer sets against its cache and the load of the jobs it has won, runs
//! awarded sets through its backend, and keeps promises, instances and reviews on disk so a
//! restart recovers. A job is handed over once its inputs are staged; from then on whatever it
//! ends with is its result. Finished promises and their work dirs go after `PRUNE_AFTER`.

use crate::backend::{fill, parse_stats, template_vars, Backend, Done, End, JobSpec, RUN_SH};
use crate::config::ProviderConfig;
use crate::host::Host;
use crate::index::{normalize, Entry, Flight, Found, Index, Pair};
use crate::jobs::{find_cargo, find_on_path, glob_match, is_local_route, once, q};
use crate::local::LocalBackend;
use crate::speed::{self, Profile};
use outsource_proto::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch, Notify, OnceCell};

pub type DoneRx = mpsc::UnboundedReceiver<Done>;

const LOCAL_BANDWIDTH: f64 = 1e9;
const SPEED_FILE: &str = "speed.json";
/// The benchmark's name among the running jobs.
const BENCH: &str = "bench";
/// How long a finished promise and its work dirs stay. Held materials stay.
const PRUNE_AFTER_S: u64 = 7 * 86400;
/// Days a pulled image stays after the last job that ran in it.
const IMAGE_KEEP_DAYS: u32 = 14;
const IMAGE_SWEEP: Duration = Duration::from_secs(24 * 3600);
/// Bytes of an image whose registry did not say, and the bytes a second one is pulled at, unpacked
/// and checked, until this provider has pulled one.
const IMAGE_BYTES: f64 = 500e6;
const PULL_RATE: f64 = 10e6;
/// The variables a job reads its granted cores from.
const THREAD_VARS: [&str; 7] = ["OUTSOURCE_CPUS", "OMP_NUM_THREADS", "MKL_NUM_THREADS", "OPENBLAS_NUM_THREADS", "NUMEXPR_NUM_THREADS", "RAYON_NUM_THREADS", "CARGO_BUILD_JOBS"];

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Instance {
    pub path: PathBuf,
    pub listing: Vec<String>,
    /// Bytes on disk, measured once when the instance is made.
    #[serde(default)]
    pub size: u64,
}

impl Instance {
    /// From `Host::files` of `path`: listing and counting the bytes of the files `keep` accepts (a lone file, named "", always counts).
    pub fn of(path: PathBuf, files: &[(String, u64)], keep: impl Fn(&str) -> bool) -> Instance {
        let listing = files.iter().map(|f| &f.0).filter(|f| keep(f)).cloned().collect();
        Instance { path, listing, size: files.iter().filter(|f| f.0.is_empty() || keep(&f.0)).map(|f| f.1).sum() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PromiseRec {
    set: OfferSet,
    phase: Phase,
    /// What the award was granted.
    #[serde(default)]
    load: Load,
    /// The entry that awarded it, which every message about it goes back to.
    #[serde(default)]
    entry: String,
    /// Unix seconds when it reached its final phase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Review {
    promise: PromiseId,
    scores: BTreeMap<String, f64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Saved {
    promises: BTreeMap<PromiseId, PromiseRec>,
    entries: Vec<Entry>,
    instances: BTreeMap<Id, Instance>,
    reviews: BTreeMap<String, Vec<Review>>,
    held: Vec<PromiseId>,
    #[serde(default)]
    pull_rate: Option<f64>,
    #[serde(default)]
    used: BTreeMap<Id, u64>,
}

#[derive(Serialize)]
struct SavedView<'a> {
    promises: &'a BTreeMap<PromiseId, PromiseRec>,
    entries: Vec<&'a Entry>,
    instances: &'a BTreeMap<Id, Instance>,
    reviews: &'a BTreeMap<String, Vec<Review>>,
    held: &'a [PromiseId],
    pull_rate: Option<f64>,
    used: &'a BTreeMap<Id, u64>,
}

#[derive(Default)]
pub(crate) struct State {
    promises: BTreeMap<PromiseId, PromiseRec>,
    pub instances: BTreeMap<Id, Instance>,
    reviews: BTreeMap<String, Vec<Review>>,
    pub index: Index,
    /// What each open bid would load this provider with if it won.
    open: HashMap<PromiseId, Load>,
    /// The won jobs started and not yet finished, with when they started.
    running: HashMap<PromiseId, (Instant, Load)>,
    /// The won jobs waiting for room, oldest first.
    held: Vec<PromiseId>,
    tasks: HashMap<PromiseId, tokio::task::AbortHandle>,
    /// One per running entry; dropping the sender wakes everyone waiting on it.
    waiters: HashMap<u64, watch::Sender<()>>,
    /// The file names of the images on the host, as the last script that touched them listed them.
    images: HashSet<String>,
    images_swept: Option<Instant>,
    /// Bytes a second of past pulls, the newest weighing half.
    pull_rate: Option<f64>,
    /// When a job last ran in each container file that a job brought here. One staged by a `prep`
    /// is not listed: entries know its place, so it stays until it is disposed of.
    used: BTreeMap<Id, u64>,
    /// What a job does before it is launched.
    doing: HashMap<PromiseId, &'static str>,
}

pub(crate) struct Inner {
    pub(crate) cfg: ProviderConfig,
    state_dir: PathBuf,
    /// Holds the work dirs and instances, and runs prep and placement steps: a move needs no queue slot.
    pub host: Host,
    work_dir: PathBuf,
    /// Runs compute steps.
    backend: Arc<dyn Backend>,
    pub state: Mutex<State>,
    /// Each attached entry's link, by entry name.
    out: Mutex<HashMap<String, mpsc::UnboundedSender<Envelope>>>,
    jobs: Arc<Mutex<HashMap<PromiseId, oneshot::Sender<End>>>>,
    /// This provider's own asks to entries, by envelope id, with the entry asked, awaiting replies.
    asks: Mutex<HashMap<String, (String, oneshot::Sender<Msg>)>>,
    cargo: Option<PathBuf>,
    apptainer: Option<PathBuf>,
    /// What this provider registers and declines by.
    facts: Facts,
    cargo_ver: OnceCell<String>,
    /// Notified when no job runs or waits here.
    idle: Notify,
    /// Woken when held jobs get their room.
    turns: watch::Sender<()>,
    /// Kept in `speed.json`; mizar's until `seed_speed` measures this provider.
    speed: Mutex<Profile>,
}

#[derive(Clone)]
pub struct Provider {
    pub(crate) inner: Arc<Inner>,
}

/// What a won job holds and the seconds it is expected to hold it, at `speed` per core. The default
/// is a job that runs nothing on the backend: a move or a stored result.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Load {
    cores: u64,
    mem_mb: u64,
    runtime_s: f64,
    speed: f64,
}

struct Quote {
    /// Seconds of each leg, `LEGS` order, before any backend start wait.
    legs: [f64; 3],
    hit: Option<Hit>,
    /// What the set loads the backend with; `None` when nothing runs there.
    load: Option<Load>,
    /// Seconds of the exec leg spent waiting: for room, or for a result in flight.
    wait: f64,
}

/// One promise's run as it goes: whether the job was handed over, and what each leg measured.
#[derive(Default)]
struct Run {
    handed: bool,
    stats: RunStats,
}

fn add(leg: &mut Option<f64>, since: Instant) {
    *leg = Some(leg.unwrap_or(0.0) + since.elapsed().as_secs_f64());
}

type JobWaiters = Arc<Mutex<HashMap<PromiseId, oneshot::Sender<End>>>>;

/// The image a step runs in: one this provider makes and keeps under `key`, or a `.sif` among the
/// step's own materials.
enum Image {
    /// Pulled from `address`, with its size when the caller's node knew it, or converted from the
    /// archive held under `key`.
    Made { key: String, address: Option<String>, bytes: Option<f64> },
    Given { id: Id, name: String },
}

/// The file that keeps the image of a container that is not a `.sif` itself: one per address or
/// archive id, whoever asks for it.
fn sif_name(container: &str) -> String {
    format!("{}.sif", instance_id(&[("container".to_string(), container.to_string())].into()))
}

/// A line that prints the end of what the job in `workdir` printed.
fn log_end(workdir: &Path) -> String {
    format!("tail -n 80 {} 2>/dev/null | tail -c 4000", q(&workdir.join("log").to_string_lossy()))
}

fn images_in(listing: &str) -> HashSet<String> {
    listing.lines().filter(|l| l.ends_with(".sif")).map(String::from).collect()
}

/// The end of a failed run's output, past apptainer's progress lines.
fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text.trim().lines().filter(|l| !l.starts_with("INFO:")).collect();
    lines[lines.len().saturating_sub(5)..].join("\n")
}

/// What a step runs as: the `(route, shell line)` copies that fetch its inputs, and its `run.sh`.
#[derive(Default)]
struct Compiled {
    fetch: Vec<(String, String)>,
    script: String,
}

type Resolved = HashMap<Id, Id>;

/// Whether a holder with no route here can push to this provider.
type Pushes<'a> = &'a dyn Fn(&str) -> bool;

/// Where a material comes from: `route` is `None` when the holder must push it.
struct Source<'a> {
    cost: f64,
    holder: &'a str,
    route: Option<&'a str>,
    path: Option<&'a str>,
}

/// A claimed copy: its index entry, and where the material comes from as in `Source`.
struct Copy {
    eid: u64,
    holder: ProviderId,
    route: Option<String>,
    src: String,
}

fn resolve(resolved: &Resolved, id: &str) -> Id {
    resolved.get(id).cloned().unwrap_or_else(|| id.to_string())
}

fn request_pairs(step: &Step, inputs: &[Id]) -> Vec<Pair> {
    normalize(
        step.props
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .chain([("op".to_string(), step.op.clone())])
            .chain(inputs.iter().map(|i| ("input".to_string(), i.clone()))),
    )
}

const OUT: &str = "out";
const TRANSFER_FAILED: &str = "TransferFailed";

/// The shell line that copies `src` into the directory `dest`: both on this host over a local
/// route, else from this host to `route` (`push`) or from `route` to this host. With `hop`, `route`
/// is an ssh host reached through the ssh host `hop`, which streams and writes nothing. With
/// `list`, a shell word naming a file of relative paths under `src`, only those paths are copied.
fn copy_line(route: &str, hop: Option<&str>, push: bool, src: &str, dest: &str, list: Option<&str>) -> String {
    let (d, src) = (q(dest), if list.is_some() { format!("{}/", src.trim_end_matches('/')) } else { src.to_string() });
    let only = list.map(|l| format!(" --files-from={l}")).unwrap_or_default();
    // Through a hop the remote command crosses one more shell, so it is quoted once more, and
    // `-s` sends the paths inside rsync's protocol instead of on any command line.
    let (rsh, mkdir) = match hop {
        Some(hop) => (format!(" -s -e {}", q(&format!("ssh -o BatchMode=yes {hop} ssh -o BatchMode=yes"))), q(&format!("mkdir -p {d} && rsync"))),
        None => (String::new(), format!("mkdir -p {d} && rsync")),
    };
    match (hop.is_none() && is_local_route(route), list) {
        (true, Some(l)) => format!("mkdir -p {d} && tar -C {} -cf - -T {l} | tar -C {d} -xf -", q(&src)),
        (true, None) => format!("mkdir -p {d} && cp -a {} {d}/", q(&src)),
        _ if push => format!("rsync -a{only}{rsh} --rsync-path={} {} {}", q(&mkdir), q(&src), q(&format!("{route}:{dest}/"))),
        _ => format!("mkdir -p {d} && rsync -a{only}{rsh} {} {d}/", q(&format!("{route}:{src}"))),
    }
}

/// The index pairs a staged material answers to: its type's properties when it has one (a
/// held instance with more properties still hits), else its own id.
fn stage_pairs(item: &Value, id: &str) -> Vec<Pair> {
    match serde_json::from_value::<PropSet>(item["type"].clone()) {
        Ok(ty) => normalize(ty),
        Err(_) => vec![("id".into(), id.into())],
    }
}

/// A material to hold here. `pull` has this provider fetch it over its own route too: without it,
/// each job copies such a material into its work dir.
struct Receipt {
    id: Id,
    src: Option<String>,
    pairs: Vec<Pair>,
    pull: bool,
    container: bool,
}

/// Each material a step stages, with ids as `resolved` maps them. The container file is pulled, so
/// the next job finds it here.
fn stage_sources(step: &Step, resolved: &Resolved) -> Vec<Receipt> {
    let container = step.spec["env"]["image"].as_str();
    step.spec["stage"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, item)| {
            let id = item["id"].as_str()?;
            let container = container == Some(name);
            Some(Receipt { id: resolve(resolved, id), src: item["src"].as_str().map(String::from), pairs: stage_pairs(item, id), pull: container, container })
        })
        .collect()
}

/// The `(id, pairs)` of each material a step stages.
fn staged(step: &Step) -> Vec<(Id, Vec<Pair>)> {
    step.spec["stage"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(|item| item["id"].as_str().map(|id| (id.to_string(), stage_pairs(item, id))))
        .collect()
}

#[derive(Deserialize)]
struct Typed {
    path: String,
    #[serde(rename = "type")]
    ty: PropSet,
}

/// The outputs a task keeps under a type: `(id, pairs, path)`.
fn typed_outputs(step: &Step) -> Vec<(Id, Vec<Pair>, String)> {
    let typed: Vec<Typed> = serde_json::from_value(step.spec["typed"].clone()).unwrap_or_default();
    typed.into_iter().map(|t| (instance_id(&t.ty), normalize(t.ty), t.path)).collect()
}

fn contract_of(set: &OfferSet) -> String {
    set.steps
        .iter()
        .find(|s| !s.is_placement())
        .map(|s| s.props.get("contract").cloned().unwrap_or_else(|| s.op.clone()))
        .unwrap_or_else(|| "place".into())
}

impl Provider {
    /// `done` receives the `Done`s of the channel `backend` was built with.
    pub fn new(cfg: ProviderConfig, backend: Arc<dyn Backend>, done: DoneRx) -> Provider {
        let state_dir = cfg.resolved_state_dir();
        let _ = std::fs::create_dir_all(&state_dir);
        let state_dir = state_dir.canonicalize().unwrap_or(state_dir);
        let saved = load_state(&state_dir.join("state.json"));
        let host = cfg.host();
        // A remote host's tools are taken on trust: a bid cannot afford the ssh to check them.
        let trusted = |p: &PathBuf| (!host.is_local() || p.exists()).then(|| p.clone());
        let cargo = match &cfg.cargo {
            Some(p) => trusted(p),
            None if host.is_local() => find_cargo(),
            None => None,
        };
        let apptainer = match &cfg.apptainer {
            Some(p) => trusted(p),
            None if host.is_local() => find_on_path("apptainer", &[]),
            None => None,
        };
        let base = [(CPUS, cfg.cpus.map(u64::from).or_else(|| host.is_local().then(local_cpus))), (MEM_MB, cfg.mem_mb.or_else(|| host.is_local().then(local_mem_mb).flatten()))];
        let mut consumables = cfg.consumables.clone();
        for (name, count) in base.into_iter().filter_map(|(k, v)| Some((k, v?))) {
            consumables.entry(name.into()).or_insert(count);
        }
        let facts = Facts { clearance: cfg.clearance, consumables, apptainer: apptainer.is_some(), internet: cfg.internet.unwrap_or(host.is_local()) };
        let work_dir = if cfg.work_dir.as_os_str().is_empty() { state_dir.join("work") } else { cfg.work_dir.clone() };
        let jobs: JobWaiters = Default::default();
        let state = State {
            promises: saved.promises,
            instances: saved.instances,
            reviews: saved.reviews,
            held: saved.held,
            pull_rate: saved.pull_rate,
            used: saved.used,
            index: Index::from_entries(saved.entries),
            ..Default::default()
        };
        let inner = Arc::new(Inner {
            cfg,
            host,
            work_dir,
            backend,
            state: Mutex::new(state),
            out: Mutex::default(),
            jobs: jobs.clone(),
            asks: Mutex::default(),
            cargo,
            apptainer,
            facts,
            cargo_ver: OnceCell::new(),
            idle: Notify::new(),
            turns: watch::channel(()).0,
            speed: Mutex::new(Profile::load(&state_dir.join(SPEED_FILE)).unwrap_or_default()),
            state_dir,
        });
        tokio::spawn(route_done(done, jobs));
        let me = Provider { inner };
        me.resume();
        let i = me.inner.clone();
        tokio::spawn(async move {
            i.sweep_images().await;
            i.prune().await
        });
        me
    }

    /// A provider whose jobs run on this host.
    pub fn local(cfg: ProviderConfig) -> Provider {
        let (tx, rx) = mpsc::unbounded_channel();
        Provider::new(cfg, Arc::new(LocalBackend::new(tx)), rx)
    }

    pub fn id(&self) -> &str {
        &self.inner.cfg.id
    }

    /// What Fleet status shows of this provider: its capacity, how many jobs it runs now, and the load
    /// of its cluster account.
    pub fn summary(&self) -> serde_json::Value {
        let i = &self.inner;
        let running = i.state.lock().unwrap().running.len();
        serde_json::json!({"id": i.cfg.id, "ssh": i.cfg.ssh, "slots": i.cfg.slots, "cpus": i.facts.consumables.get(CPUS), "mem_mb": i.facts.consumables.get(MEM_MB), "running": running, "load": i.backend.load()})
    }

    /// Stops this process's work on running promises. Jobs keep running; a new `Provider` on the
    /// same state dir picks them up.
    pub fn shutdown(&self) {
        let mut st = self.inner.state.lock().unwrap();
        for (_, h) in st.tasks.drain() {
            h.abort();
        }
    }

    /// Measures this provider once, when it keeps no profile: as one job through the backend, or in
    /// process for a backend that runs jobs on this host. A failed job is tried again
    /// when another job ends.
    pub async fn seed_speed(&self) {
        let i = &self.inner;
        let path = i.state_dir.join(SPEED_FILE);
        if path.exists() {
            return;
        }
        let measured = loop {
            let measured = if i.backend.pooled() { i.bench_here().await } else { i.bench_job().await };
            match measured {
                Ok(p) => break p,
                Err(e) => tracing::warn!("{}: benchmark failed, pricing at mizar's speed: {e}", i.cfg.id),
            }
            if i.backend.pooled() {
                return;
            }
            // A cluster with no open login fails; the end of a job shows it has one.
            i.idle.notified().await;
        };
        tracing::info!("{}: speed {measured:?}", i.cfg.id);
        if let Err(e) = crate::backend::write_json(&path, &measured) {
            tracing::error!("{}: keeping speed: {e}", i.cfg.id);
        }
        *i.speed.lock().unwrap() = measured;
    }

    pub(crate) fn attach(&self, entry: &str, tx: mpsc::UnboundedSender<Envelope>) {
        self.inner.out.lock().unwrap().insert(entry.into(), tx);
    }

    /// Forgets `entry` unless it has attached again on a newer link than `tx`.
    pub(crate) fn detach(&self, entry: &str, tx: &mpsc::UnboundedSender<Envelope>) {
        let mut out = self.inner.out.lock().unwrap();
        if out.get(entry).is_some_and(|t| t.same_channel(tx)) {
            out.remove(entry);
            self.inner.asks.lock().unwrap().retain(|_, (e, _)| e != entry);
        }
    }

    pub(crate) fn register(&self, entry: &str) {
        let c = &self.inner.cfg;
        self.inner.send(
            entry,
            Msg::Register(RegisterArgs {
                provider: c.id.clone(),
                versions: c.versions,
                props: c.props.clone(),
                routes: c.routes.keys().cloned().collect(),
                facts: self.inner.facts.clone(),
                ingress: c.ingress.clone(),
            }),
        );
        // A machine that joins with room can take what waits elsewhere.
        self.inner.offer_room();
    }

    /// Picks up every promise not yet final: a held one stages and waits its turn again, any other runs.
    fn resume(&self) {
        {
            let mut guard = self.inner.state.lock().unwrap();
            let st = &mut *guard;
            st.held.retain(|p| st.promises.get(p).is_some_and(|r| !r.phase.is_final()));
            for (p, r) in st.promises.iter_mut().filter(|(p, r)| !r.phase.is_final() && !st.held.contains(p)) {
                // A record from before grants were kept.
                if r.load.cores == 0 && !r.set.steps.iter().all(Step::is_move) {
                    r.load = self.inner.load_of(&r.set);
                }
                st.running.insert(p.clone(), (Instant::now(), r.load));
            }
            for p in st.running.keys().chain(&st.held).cloned().collect::<Vec<_>>() {
                self.inner.spawn_run(st, p);
            }
        }
        self.inner.start_held(self.inner.state.lock().unwrap());
    }

    /// Handles one envelope addressed to this provider.
    pub(crate) async fn handle(&self, env: Envelope) {
        let me = &self.inner;
        let msg = match env.msg() {
            Ok(m) => m,
            Err(r) => return me.reply_env(env.refusal_reply(&r)),
        };
        if let Some((_, waiter)) = env.reply_to.as_ref().and_then(|id| me.asks.lock().unwrap().remove(id)) {
            let _ = waiter.send(msg);
            return;
        }
        match msg {
            Msg::Transfer(a) => {
                let p = self.clone();
                tokio::spawn(async move {
                    let reply = p.inner.on_transfer(a).await;
                    p.inner.reply_env(env.reply(&reply));
                });
            }
            Msg::Offer(a) => me.on_offer(&env, a).await,
            Msg::Award(a) => me.on_award(&env.from, a),
            Msg::Release(r) => me.on_release(&env, r),
            Msg::Event(s) => me.on_event(s),
            Msg::Status(r) => me.on_status(&env, r).await,
            Msg::Cancel(r) => me.on_cancel(&env, r).await,
            Msg::Dispose(a) => me.on_dispose(&env, a).await,
            Msg::Import(a) => {
                let reply = match self.import_materials(&a.materials).await {
                    Ok(v) => Msg::Return(v),
                    Err(e) => raise_msg(raise::BAD_ARGS, e),
                };
                me.reply_env(env.reply(&reply));
            }
            Msg::Review(a) => me.on_review(&env, a),
            Msg::Return(_) => {}
            Msg::Raise(r) => tracing::warn!("{} raised {}: {}", env.from, r.name, r.message),
            Msg::DoesNotUnderstand(d) => tracing::warn!("{} does not understand {}", env.from, d.selector),
            _ => me.reply_env(env.reply(&raise_msg(raise::BAD_ARGS, format!("a provider does not take {}", env.selector)))),
        }
    }
}

/// Reads `state.json`. Sets stored before scoring replaced `axes` and `picker` lose those keys;
/// a final promise from before `ended` was kept counts as ended now. A file this build cannot
/// read is moved aside, never silently dropped.
fn load_state(path: &Path) -> Saved {
    let Ok(bytes) = std::fs::read(path) else { return Saved::default() };
    let parsed = serde_json::from_slice::<Value>(&bytes).map_err(|e| e.to_string()).and_then(|mut v| {
        for rec in v["promises"].as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
            if let Some(set) = rec["set"].as_object_mut() {
                set.remove("axes");
                set.remove("picker");
            }
        }
        serde_json::from_value::<Saved>(v).map_err(|e| e.to_string())
    });
    match parsed {
        Ok(mut saved) => {
            for rec in saved.promises.values_mut().filter(|r| r.phase.is_final() && r.ended.is_none()) {
                rec.ended = Some(unix_now());
            }
            saved
        }
        Err(e) => {
            let aside = path.with_extension("unreadable");
            tracing::error!("{}: {e}; moved to {}", path.display(), aside.display());
            let _ = std::fs::rename(path, aside);
            Saved::default()
        }
    }
}

fn local_cpus() -> u64 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u64)
}

fn local_mem_mb() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = info.lines().find_map(|l| l.strip_prefix("MemTotal:"))?.trim().trim_end_matches("kB").trim().parse::<u64>().ok()?;
    Some(kb / 1024)
}

async fn route_done(mut rx: DoneRx, jobs: JobWaiters) {
    while let Some((promise, end)) = rx.recv().await {
        if let Some(tx) = jobs.lock().unwrap().remove(&promise) {
            let _ = tx.send(end);
        }
    }
}

impl Inner {
    fn send(&self, to: &str, msg: Msg) {
        self.reply_env(Envelope::new(&self.cfg.id, to, &msg));
    }

    fn reply_env(&self, env: Envelope) {
        if let Some(tx) = self.out.lock().unwrap().get(&env.to) {
            let _ = tx.send(env);
        }
    }

    fn entry_of(&self, promise: &str) -> String {
        self.state.lock().unwrap().promises.get(promise).map(|r| r.entry.clone()).unwrap_or_default()
    }

    pub(crate) fn persist(&self, st: &State) {
        let view = SavedView {
            promises: &st.promises,
            entries: st.index.finished(),
            instances: &st.instances,
            reviews: &st.reviews,
            held: &st.held,
            pull_rate: st.pull_rate,
            used: &st.used,
        };
        if let Err(e) = crate::backend::write_json(&self.state_dir.join("state.json"), &view) {
            tracing::error!("persisting state failed: {e}");
        }
    }

    // ---- pricing -------------------------------------------------------------------------

    /// The cores `set` gets here and the seconds it runs on them: `est_s ÷ (speed × cores)`, with
    /// the speed of the axes the set is bottlenecked by at the cores in use once it runs. A
    /// backend that shares this host grants what its running jobs leave free, within the
    /// offer's range; any other grants the most the range and the cap allow, on cores of its own.
    fn grant(&self, st: &State, set: &OfferSet) -> Load {
        let (count, cap) = (set.resources.count(CPUS), self.facts.consumables.get(CPUS).copied());
        let top = cap.map_or(count.max(), |c| count.max().min(c)).max(count.min());
        let (cores, busy) = match cap.filter(|_| self.backend.pooled()) {
            Some(cap) => {
                let used: u64 = st.running.values().map(|r| r.1.cores).sum();
                let cores = cap.saturating_sub(used).clamp(count.min(), top);
                (cores, used + cores)
            }
            None => (top, top),
        };
        self.load(set, cores, busy)
    }

    /// The least `set` can be granted, for a job whose bid counted on running nothing or is unknown here.
    fn load_of(&self, set: &OfferSet) -> Load {
        let cores = set.resources.count(CPUS).min().max(1);
        self.load(set, cores, cores)
    }

    /// What `promise` was granted, or the least it can run on when it was granted nothing.
    fn load_now(&self, st: &State, promise: &str, set: &OfferSet) -> Load {
        st.promises.get(promise).map(|r| r.load).filter(|l| l.cores > 0).unwrap_or_else(|| self.load_of(set))
    }

    fn load(&self, set: &OfferSet, cores: u64, busy: u64) -> Load {
        let speed = self.speed.lock().unwrap().speed(&set.axes(), busy);
        Load { cores, mem_mb: set.resources.mem_mb(), runtime_s: set.est_s / (speed * cores.max(1) as f64), speed }
    }

    /// Seconds until `load` can start, from the work this provider has already won. On a shared
    /// host the held jobs start in turn, oldest first, each once the cores and memory it takes
    /// are free, and `load` starts after them. On a cluster, once `slots` jobs run, the remaining
    /// run time over the slots.
    fn queue_wait(&self, st: &State, load: Load) -> f64 {
        let left = |since: &Instant, l: &Load| (l.runtime_s - since.elapsed().as_secs_f64()).max(0.0);
        if !self.backend.pooled() {
            let slots = self.cfg.slots.max(1) as usize;
            return if st.running.len() >= slots { st.running.values().map(|(t, l)| left(t, l)).sum::<f64>() / slots as f64 } else { 0.0 };
        }
        let mut active: Vec<(f64, Load)> = st.running.values().map(|(t, l)| (left(t, l), *l)).collect();
        let mut now = 0.0f64;
        for next in st.held.iter().map(|p| st.promises[p].load).chain([load]) {
            while !self.fits(active.iter().map(|a| &a.1), &next) {
                let Some(first) = (0..active.len()).min_by(|&a, &b| active[a].0.total_cmp(&active[b].0)) else { break };
                now = now.max(active.remove(first).0);
            }
            active.push((now + next.runtime_s, next));
        }
        now
    }

    /// Whether `load` fits beside the jobs holding `used`: always on a cluster, where each job has
    /// its own allocation, and always when nothing runs.
    fn fits<'a>(&self, used: impl Iterator<Item = &'a Load>, load: &Load) -> bool {
        let (mut n, mut cores, mut mem) = (0, 0, 0);
        for u in used {
            (n, cores, mem) = (n + 1, cores + u.cores, mem + u.mem_mb);
        }
        let cap = |name: &str| self.facts.consumables.get(name).copied().unwrap_or(u64::MAX);
        !self.backend.pooled() || n == 0 || (cores + load.cores <= cap(CPUS) && mem + load.mem_mb <= cap(MEM_MB))
    }

    /// What a shared host has free for one more job, when it holds no job waiting for room.
    fn room(&self, st: &State) -> Option<RoomArgs> {
        let cap = |name: &str| self.facts.consumables.get(name).copied();
        let (cpus, mem) = (cap(CPUS)?, cap(MEM_MB)?);
        let used = |f: fn(&Load) -> u64| st.running.values().map(|r| f(&r.1)).sum::<u64>();
        let room = RoomArgs { provider: self.cfg.id.clone(), cpus: cpus.saturating_sub(used(|l| l.cores)), mem_mb: mem.saturating_sub(used(|l| l.mem_mb)) };
        (self.backend.pooled() && st.held.is_empty() && room.cpus > 0).then_some(room)
    }

    /// Seconds to move `bytes` over `route`; `None` is a holder pushing over its own route.
    fn transfer_secs(&self, route: Option<&str>, bytes: f64) -> f64 {
        match route {
            Some(r) if is_local_route(r) => bytes / LOCAL_BANDWIDTH,
            _ => bytes / self.cfg.bandwidth + self.cfg.route_overhead_s,
        }
    }

    /// The holder listed in `start` for `id` that costs least to move from, preferring one this
    /// provider pulls from over one that `pushes` says can push to it.
    fn nearest<'a>(&'a self, set: &'a OfferSet, id: &str, bytes: f64, pushes: Pushes) -> Option<Source<'a>> {
        set.start
            .iter()
            .filter_map(|f| f.as_at().map(|(i, holder)| (i, holder, f.path())))
            .filter(|(i, holder, _)| *i == id && *holder != self.cfg.id)
            .filter_map(|(_, holder, path)| {
                let route = self.cfg.routes.get(holder).map(String::as_str);
                (route.is_some() || pushes(holder)).then(|| Source { cost: self.transfer_secs(route, bytes), holder, route, path })
            })
            .min_by(|a, b| a.route.is_none().cmp(&b.route.is_none()).then(a.cost.total_cmp(&b.cost)))
    }

    /// The path a `start` fact gives for `id` on this provider's own filesystem.
    fn held_here<'a>(&self, set: &'a OfferSet, id: &str) -> Option<&'a str> {
        set.start.iter().find(|f| f.as_at() == Some((id, self.cfg.id.as_str()))).and_then(Fact::path)
    }

    /// Maps each material the step stages to the instance this provider holds under its type, and
    /// returns the longest time a transfer of one still has to run.
    fn resolve_stage(&self, st: &State, step: &Step, resolved: &mut Resolved, made: &mut HashSet<Id>) -> Option<f64> {
        let mut flying: Option<f64> = None;
        for (id, pairs) in staged(step) {
            let slots = match st.index.lookup(&pairs, &[OUT.to_string()]) {
                Some(Found::Done(slots)) => slots,
                Some(Found::Flying { remaining, slots, .. }) => {
                    flying = Some(flying.map_or(remaining, |f| f.max(remaining)));
                    slots
                }
                None => continue,
            };
            made.insert(slots[OUT].clone());
            resolved.insert(id, slots[OUT].clone());
        }
        flying
    }

    /// Like `resolve_stage` at run time: waits out each transfer in flight, then maps what is held.
    async fn resolve_staged(&self, step: &Step, resolved: &mut Resolved) {
        for (id, pairs) in staged(step) {
            loop {
                let found = self.state.lock().unwrap().index.lookup(&pairs, &[OUT.to_string()]);
                match found {
                    Some(Found::Done(slots)) => {
                        resolved.insert(id, slots[OUT].clone());
                        break;
                    }
                    Some(Found::Flying { eid, .. }) => {
                        let Some(mut rx) = self.state.lock().unwrap().waiters.get(&eid).map(|w| w.subscribe()) else { break };
                        while rx.changed().await.is_ok() {}
                    }
                    None => break,
                }
            }
        }
    }

    /// Seconds a bid adds for pulling the step's environment, zero when held, staged or absent.
    fn pull_secs(&self, st: &State, step: &Step) -> Result<f64, String> {
        let Some(Image::Made { key, address: Some(_), bytes }) = self.env_of(step, &Resolved::new())? else { return Ok(0.0) };
        if st.images.contains(&sif_name(&key)) {
            return Ok(0.0);
        }
        Ok(bytes.unwrap_or(IMAGE_BYTES) / st.pull_rate.unwrap_or(PULL_RATE))
    }

    fn fetch_cost(&self, st: &State, set: &OfferSet, inputs: &[Id], made: &HashSet<Id>, pushes: Pushes) -> Result<f64, String> {
        let each = set.size.unwrap_or(0) as f64 / inputs.len().max(1) as f64;
        let mut total = 0.0;
        for id in inputs {
            if made.contains(id) || st.instances.contains_key(id) || self.held_here(set, id).is_some() {
                continue;
            }
            total += self.nearest(set, id, each, pushes).ok_or_else(|| format!("no source for input {id}"))?.cost;
        }
        Ok(total)
    }

    fn place_cost(&self, st: &State, set: &OfferSet, step: &Step, inputs: &[Id], pushes: Pushes) -> Result<f64, String> {
        let to = step.to.as_deref().ok_or("place without a destination")?;
        if to == self.cfg.id {
            return Ok(0.0);
        }
        let route = self.cfg.routes.get(to).map(String::as_str);
        if route.is_none() && !pushes(to) {
            return Err(format!("no route to {to}"));
        }
        let each = set.size.unwrap_or(0) as f64 / inputs.len().max(1) as f64;
        let bytes: f64 = inputs
            .iter()
            .map(|i| st.instances.get(i).map(|n| n.size as f64).unwrap_or(each))
            .sum();
        Ok(self.transfer_secs(route, bytes))
    }

    /// `inbound` names the providers that can push to this one.
    fn quote(&self, promise: &str, set: &OfferSet, inbound: &[ProviderId]) -> Result<Quote, String> {
        let pushes: Pushes = &|p| inbound.iter().any(|i| i == p);
        if set.steps.is_empty() {
            return Err("empty set".into());
        }
        if self.cfg.placement_only && set.steps.iter().any(|s| !s.is_move()) {
            return Err("placement only".into());
        }
        self.facts.admits(set)?;
        let mut st = self.state.lock().unwrap();
        let mut resolved = Resolved::new();
        let mut made: HashSet<Id> = HashSet::new();
        let load = self.grant(&st, set);
        let (mut stage, mut exec, mut ret, mut flying) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let (mut all_hit, mut all_done, mut places, mut runs) = (true, true, false, false);
        for step in &set.steps {
            if let Some(remaining) = self.resolve_stage(&st, step, &mut resolved, &mut made) {
                all_done = false;
                flying = flying.max(remaining);
            }
            let inputs: Vec<Id> = step.inputs.iter().map(|i| resolve(&resolved, i)).collect();
            match step.op.as_str() {
                "prep" => {
                    let lacks = inputs.iter().any(|i| !made.contains(i) && !st.instances.contains_key(i) && self.held_here(set, i).is_none());
                    let pull = self.pull_secs(&st, step)?;
                    if lacks || pull > 0.0 {
                        all_hit = false;
                        all_done = false;
                        stage += self.fetch_cost(&st, set, &inputs, &made, pushes)? + pull;
                    }
                }
                "place" => {
                    places = true;
                    stage += self.fetch_cost(&st, set, &inputs, &made, pushes)?;
                    ret += self.place_cost(&st, set, step, &inputs, pushes)?;
                }
                "task" | "cargo" => {
                    if step.op == "cargo" && self.cargo.is_none() {
                        return Err("no cargo".into());
                    }
                    let found = st.index.lookup(&request_pairs(step, &inputs), &step.slots);
                    let stored = match found {
                        Some(Found::Done(s)) => Some(s),
                        Some(Found::Flying { remaining, slots, .. }) => {
                            all_done = false;
                            flying = flying.max(remaining);
                            Some(slots)
                        }
                        None => None,
                    };
                    for (slot, rid) in step.slot_ids() {
                        made.insert(rid.clone());
                        if let Some(sid) = stored.as_ref().and_then(|s| s.get(&slot)) {
                            made.insert(sid.clone());
                            resolved.insert(rid, sid.clone());
                        }
                    }
                    if stored.is_none() {
                        all_hit = false;
                        all_done = false;
                        runs = true;
                        exec += load.runtime_s;
                        stage += self.fetch_cost(&st, set, &inputs, &made, pushes)? + self.pull_secs(&st, step)?;
                    }
                }
                other => return Err(format!("unknown op {other}")),
            }
        }
        let hit = (all_hit && !places).then_some(if all_done { Hit::Done } else { Hit::InFlight });
        let load = (runs && hit.is_none()).then_some(load);
        st.open.insert(promise.to_string(), load.unwrap_or_default());
        if hit.is_some() {
            return Ok(Quote { legs: [0.0, flying, 0.0], hit, load: None, wait: flying });
        }
        let wait = flying + load.map_or(0.0, |l| self.queue_wait(&st, l));
        Ok(Quote { legs: [stage, exec + wait, ret], hit, load, wait })
    }

    async fn on_offer(&self, env: &Envelope, a: OfferArgs) {
        let Some(promise) = a.promise else {
            return self.reply_env(env.reply(&raise_msg(raise::BAD_ARGS, "offer carries no promise")));
        };
        let bid = match self.quote(&promise, &a.set, &a.inbound) {
            Ok(Quote { mut legs, hit, load, mut wait }) => {
                let granted = a.set.resources.granted(load.map_or(1, |l| l.cores));
                if load.is_some() {
                    let eta = self.backend.start_eta(&granted).await;
                    legs[1] += eta;
                    wait += eta;
                }
                let mut values: BTreeMap<String, f64> = LEGS.iter().zip(legs).map(|(l, v)| (l.to_string(), v)).collect();
                values.insert(UTILIZATION.into(), self.backend.utilization(&granted));
                values.insert(WAIT.into(), wait);
                if let Some(l) = load {
                    values.insert(SPEED.into(), l.speed);
                }
                BidArgs { promise, provider: self.cfg.id.clone(), values: Some(values), hit, reason: None }
            }
            Err(reason) => {
                BidArgs { promise, provider: self.cfg.id.clone(), values: None, hit: None, reason: Some(reason) }
            }
        };
        self.send(&env.from, Msg::Bid(bid));
    }

    fn on_event(&self, s: PromiseStatus) {
        let release = match &s.phase {
            Phase::Awarded { provider } => *provider != self.cfg.id,
            Phase::Failed { .. } => true,
            _ => false,
        };
        if release {
            self.state.lock().unwrap().open.remove(&s.promise);
        }
    }

    // ---- running -------------------------------------------------------------------------

    fn on_award(self: &Arc<Self>, entry: &str, a: AwardArgs) {
        let mut st = self.state.lock().unwrap();
        if st.promises.get(&a.promise).is_some_and(|r| !r.phase.is_final()) {
            return;
        }
        let load = st.open.remove(&a.promise).unwrap_or_else(|| self.load_of(&a.set));
        st.held.push(a.promise.clone());
        let phase = Phase::Awarded { provider: self.cfg.id.clone() };
        st.promises.insert(a.promise.clone(), PromiseRec { set: a.set, phase, load, entry: entry.into(), ended: None });
        self.spawn_run(&mut st, a.promise);
        self.start_held(st);
    }

    /// Gives the held jobs their room in turn, oldest first, while the next one fits; a job that
    /// takes no room has it at once. Persists `st`.
    fn start_held(&self, mut st: MutexGuard<State>) {
        let free = |st: &State, p: &PromiseId| st.promises[p].load.cores == 0;
        while let Some(i) = st.held.iter().position(|p| free(&st, p)).or_else(|| (!st.held.is_empty()).then_some(0)) {
            let load = st.promises[&st.held[i]].load;
            if load.cores > 0 && !self.fits(st.running.values().map(|r| &r.1), &load) {
                break;
            }
            let p = st.held.remove(i);
            st.running.insert(p, (Instant::now(), load));
        }
        self.turns.send_replace(());
        if st.running.is_empty() && st.held.is_empty() {
            self.idle.notify_one();
        }
        self.persist(&st);
    }

    /// Measures this host once no job runs here, holding every core meanwhile.
    async fn bench_here(self: &Arc<Self>) -> Result<Profile, String> {
        let all = Load { cores: self.facts.consumables.get(CPUS).copied().unwrap_or(1), runtime_s: speed::TAKES_S, speed: 1.0, ..Load::default() };
        while !self.take_all(all) {
            self.idle.notified().await;
        }
        let dir = self.work_dir.clone();
        let measured = tokio::task::spawn_blocking(move || std::fs::create_dir_all(&dir).and_then(|()| speed::measure(&dir))).await;
        let mut st = self.state.lock().unwrap();
        st.running.remove(BENCH);
        self.start_held(st);
        self.offer_room();
        measured.map_err(|e| e.to_string())?.map(|raw| Profile::from(&raw)).map_err(|e| e.to_string())
    }

    /// Takes the whole host for the benchmark, if no job runs or waits.
    fn take_all(&self, load: Load) -> bool {
        let mut st = self.state.lock().unwrap();
        let idle = st.running.is_empty() && st.held.is_empty();
        if idle {
            st.running.insert(BENCH.into(), (Instant::now(), load));
        }
        idle
    }

    /// Copies the inputs and readies the environment of a job that waits for room, so a broken image
    /// ends it now, not at its turn. It claims nothing but the container's copy. The run
    /// repeats the steps, finds them done, and reports an input that fails to copy.
    async fn stage_early(&self, promise: &str, set: &OfferSet) -> Result<(), String> {
        for (idx, step) in set.steps.iter().enumerate().filter(|(_, s)| s.op == "task") {
            self.doing(promise, "copying inputs");
            let resolved = Resolved::new();
            let container = stage_sources(step, &resolved).into_iter().filter(|r| r.pull).collect();
            if self.receive(promise, set, container).await.is_err() {
                continue;
            }
            let workdir = self.workdir(promise, idx);
            let Compiled { fetch, .. } = self.compile_task(set, step, &resolved, &workdir, &set.resources).unwrap_or_default();
            let copied = self.fetch(fetch).await;
            if copied.is_ok() {
                self.ready_env(promise, set, step, &resolved).await?;
            }
        }
        self.state.lock().unwrap().doing.remove(promise);
        Ok(())
    }

    /// Waits until `promise` has its room.
    async fn turn(&self, promise: &str) {
        let mut turns = self.turns.subscribe();
        while self.state.lock().unwrap().held.iter().any(|h| h == promise) {
            let _ = turns.changed().await;
        }
    }

    /// Stops this process's task for `promise`, wakes whoever waits on what it was making, and
    /// frees its room.
    fn drop_run(&self, st: &mut State, promise: &str) {
        if let Some(h) = st.tasks.remove(promise) {
            h.abort();
        }
        for eid in st.index.remove_owned(promise) {
            st.waiters.remove(&eid);
        }
        st.doing.remove(promise);
        st.running.remove(promise);
        st.held.retain(|h| h != promise);
    }

    /// Gives up a held award, which then never runs here; one already started stays.
    fn on_release(&self, env: &Envelope, r: PromiseRef) {
        let mut st = self.state.lock().unwrap();
        let held = st.held.contains(&r.promise);
        if held {
            self.drop_run(&mut st, &r.promise);
            if let Some(rec) = st.promises.get_mut(&r.promise) {
                rec.phase = Phase::Failed { name: raise::RELEASED.into(), message: "moved to another provider".into() };
                rec.ended = Some(unix_now());
            }
            self.start_held(st);
        }
        self.reply_env(env.reply(&Msg::Return(json!(held))));
    }

    /// Under the lock that marks it running, so a cancel always finds the task.
    fn spawn_run(self: &Arc<Self>, st: &mut State, promise: PromiseId) {
        let me = self.clone();
        let p = promise.clone();
        let h = tokio::spawn(async move { me.run_promise(p).await });
        st.tasks.insert(promise, h.abort_handle());
    }

    async fn run_promise(self: Arc<Self>, promise: PromiseId) {
        let Some((set, handed)) = self.state.lock().unwrap().promises.get(&promise).map(|r| (r.set.clone(), matches!(r.phase, Phase::Started { .. }))) else { return };
        let mut run = Run { handed, ..Run::default() };
        let ran = async {
            let held = self.state.lock().unwrap().held.contains(&promise);
            if held {
                if let Err(e) = self.stage_early(&promise, &set).await {
                    self.hand_over(&promise, &mut run);
                    return Err(e);
                }
                self.turn(&promise).await;
            }
            self.execute(&promise, &set, &mut run).await
        }
        .await;
        let outcome = match ran {
            Ok(o) => o,
            Err(error) if run.handed => Outcome::Kept { facts: vec![], sizes: BTreeMap::new(), listing: BTreeMap::new(), stats: Some(run.stats), error: Some(error) },
            Err(message) => Outcome::Broken { message },
        };
        let phase = match &outcome {
            Outcome::Kept { facts, sizes, listing, stats, error } => Phase::Settled {
                provider: self.cfg.id.clone(),
                facts: facts.clone(),
                sizes: sizes.clone(),
                listing: listing.clone(),
                stats: stats.clone(),
                error: error.clone(),
            },
            Outcome::Broken { message } => {
                Phase::Failed { name: raise::BROKEN_PROMISE.into(), message: message.clone() }
            }
        };
        let entry = {
            let mut st = self.state.lock().unwrap();
            st.running.remove(&promise);
            st.held.retain(|h| *h != promise);
            st.doing.remove(&promise);
            st.tasks.remove(&promise);
            let entry = match st.promises.get_mut(&promise) {
                Some(r) if !r.phase.is_final() => {
                    r.phase = phase;
                    r.ended = Some(unix_now());
                    r.entry.clone()
                }
                _ => return,
            };
            self.start_held(st);
            entry
        };
        self.send(&entry, Msg::Settle(SettleArgs { promise, provider: self.cfg.id.clone(), outcome }));
        self.offer_room();
        self.prune().await;
        self.sweep_images().await;
    }

    /// Offers the room no held job here takes to the entries.
    fn offer_room(&self) {
        let room = self.room(&self.state.lock().unwrap());
        if let Some(room) = room {
            let entries: Vec<String> = self.out.lock().unwrap().keys().cloned().collect();
            for e in entries {
                self.send(&e, Msg::Room(room.clone()));
            }
        }
    }

    /// Marks the job handed over, once: its inputs are staged, so from now on whatever it ends
    /// with is its result.
    fn hand_over(&self, promise: &str, run: &mut Run) {
        if std::mem::replace(&mut run.handed, true) {
            return;
        }
        let entry = {
            let mut st = self.state.lock().unwrap();
            let Some(r) = st.promises.get_mut(promise).filter(|r| !r.phase.is_final()) else { return };
            r.phase = Phase::Started { provider: self.cfg.id.clone() };
            let entry = r.entry.clone();
            self.persist(&st);
            entry
        };
        self.send(&entry, Msg::Started(StartedArgs { promise: promise.into(), provider: self.cfg.id.clone() }));
    }

    /// Deletes each promise that ended more than `PRUNE_AFTER_S` ago, with its work dirs and the
    /// cached results inside them. A work dir that holds a typed output is a held material, so it stays.
    async fn prune(&self) {
        let dirs: Vec<PathBuf> = {
            let mut st = self.state.lock().unwrap();
            let cutoff = unix_now().saturating_sub(PRUNE_AFTER_S);
            let old: Vec<PromiseId> = st.promises.iter().filter(|(_, r)| r.ended.is_some_and(|e| e < cutoff)).map(|(p, _)| p.clone()).collect();
            if old.is_empty() {
                return;
            }
            let mut dirs = vec![];
            for p in old {
                let rec = st.promises.remove(&p).expect("listed");
                let typed: HashSet<Id> = rec.set.steps.iter().flat_map(typed_outputs).map(|t| t.0).collect();
                for idx in 0..rec.set.steps.len() {
                    let dir = self.work_dir.join(format!("{p}-{idx}"));
                    if st.instances.iter().any(|(id, n)| typed.contains(id) && n.path.starts_with(&dir)) {
                        continue;
                    }
                    let cached: Vec<Id> = st.instances.iter().filter(|(_, n)| n.path.starts_with(&dir)).map(|(id, _)| id.clone()).collect();
                    st.index.drop_ids(&cached);
                    for id in &cached {
                        st.instances.remove(id);
                    }
                    dirs.push(dir);
                }
            }
            self.persist(&st);
            dirs
        };
        self.delete(&dirs, "pruning work dirs").await;
    }

    async fn execute(self: &Arc<Self>, promise: &str, set: &OfferSet, run: &mut Run) -> Result<Outcome, String> {
        let mut resolved = Resolved::new();
        let mut facts = vec![];
        let mut here: Vec<Id> = vec![];
        let mut placed: Vec<Id> = vec![];
        for (idx, step) in set.steps.iter().enumerate() {
            let t = Instant::now();
            match step.op.as_str() {
                "place" => {
                    let to = step.to.clone().ok_or("place without a destination")?;
                    for (id, path) in self.place(promise, idx, step, set, &resolved).await? {
                        facts.push(Fact::at_path(&id, &to, &path));
                        placed.push(id);
                    }
                    add(&mut run.stats.return_s, t);
                }
                "task" | "cargo" => here.extend(self.compute(promise, idx, step, set, &mut resolved, run).await?),
                "prep" => {
                    here.extend(self.prep(promise, step, set, &mut resolved).await?);
                    add(&mut run.stats.stage_s, t);
                }
                other => return Err(format!("unknown op {other}")),
            }
        }
        let st = self.state.lock().unwrap();
        let stats = Some(std::mem::take(&mut run.stats)).filter(|s| *s != RunStats::default());
        let mut sizes = BTreeMap::new();
        let mut listing = BTreeMap::new();
        for id in &here {
            match st.instances.get(id) {
                Some(n) => facts.push(Fact::at_path(id, &self.cfg.id, &n.path.to_string_lossy())),
                None => facts.push(Fact::at(id, &self.cfg.id)),
            }
        }
        for id in here.iter().chain(&placed) {
            if let Some(n) = st.instances.get(id) {
                sizes.insert(id.clone(), n.size);
                if !n.listing.is_empty() {
                    listing.insert(id.clone(), n.listing.clone());
                }
            }
        }
        Ok(Outcome::Kept { facts, sizes, listing, stats, error: None })
    }

    async fn cargo_version(&self) -> Result<String, String> {
        let path = self.cargo.as_ref().ok_or("no cargo")?;
        self.cargo_ver
            .get_or_try_init(|| async {
                let out = self.host.sh(&format!("{} --version", q(&path.to_string_lossy()))).await;
                Ok(out.map_err(|e| format!("cargo --version: {e}"))?.trim().to_string())
            })
            .await
            .cloned()
    }

    /// Settles one compute step: a stored result, a wait on a running duplicate, or a run.
    /// Returns the instance ids of its slots.
    async fn compute(
        self: &Arc<Self>,
        promise: &str,
        idx: usize,
        step: &Step,
        set: &OfferSet,
        resolved: &mut Resolved,
        run: &mut Run,
    ) -> Result<Vec<Id>, String> {
        self.resolve_staged(step, resolved).await;
        let inputs: Vec<Id> = step.inputs.iter().map(|i| resolve(resolved, i)).collect();
        let pairs = request_pairs(step, &inputs);
        let extras: Vec<Pair> =
            if step.op == "cargo" { vec![("cargo".into(), self.cargo_version().await?)] } else { vec![] };
        let wanted = step.slot_ids();
        loop {
            enum Act {
                Hit(BTreeMap<String, Id>),
                Wait(watch::Receiver<()>),
                Run(u64, Vec<u64>),
            }
            let act = {
                let mut st = self.state.lock().unwrap();
                let est = self.load_now(&st, promise, set).runtime_s;
                match st.index.lookup(&pairs, &step.slots) {
                    Some(Found::Done(s)) => Act::Hit(s),
                    Some(Found::Flying { eid, .. }) => Act::Wait(st.waiters[&eid].subscribe()),
                    None => {
                        let eid = st.index.insert(Entry {
                            pairs: normalize(pairs.iter().cloned().chain(extras.iter().cloned())),
                            slots: wanted.iter().cloned().collect(),
                            flight: Some(Flight { since: Instant::now(), est, owner: promise.into() }),
                        });
                        st.waiters.insert(eid, watch::channel(()).0);
                        let kept = typed_outputs(step)
                            .into_iter()
                            .map(|(id, pairs, _)| {
                                st.index.drop_ids(std::slice::from_ref(&id));
                                let flight = Some(Flight { since: Instant::now(), est, owner: promise.into() });
                                let teid = st.index.insert(Entry { pairs, slots: [(OUT.to_string(), id)].into(), flight });
                                st.waiters.insert(teid, watch::channel(()).0);
                                teid
                            })
                            .collect();
                        Act::Run(eid, kept)
                    }
                }
            };
            match act {
                Act::Hit(stored) => {
                    let mut ids = vec![];
                    for (slot, rid) in &wanted {
                        let sid = stored[slot].clone();
                        resolved.insert(rid.clone(), sid.clone());
                        ids.push(sid);
                    }
                    let made_in = {
                        let st = self.state.lock().unwrap();
                        let made_in = ids.first().and_then(|id| st.instances.get(id)).map(|n| n.path.clone());
                        ids.extend(typed_outputs(step).into_iter().map(|t| t.0).filter(|id| st.instances.contains_key(id)));
                        made_in
                    };
                    if let Some(dir) = made_in.filter(|_| step.op == "task") {
                        run.stats.merge(&RunStats { exit: Some(0), log: Some(self.host.sh(&log_end(&dir)).await.unwrap_or_default()), ..RunStats::default() });
                    }
                    return Ok(ids);
                }
                Act::Wait(mut rx) => while rx.changed().await.is_ok() {},
                Act::Run(eid, typed) => {
                    let t = Instant::now();
                    let received = self.receive(promise, set, stage_sources(step, resolved)).await;
                    add(&mut run.stats.stage_s, t);
                    let made = match received {
                        Ok(()) => self.run_job(promise, idx, step, set, resolved, run).await,
                        Err(e) => Err(e),
                    };
                    let mut st = self.state.lock().unwrap();
                    for e in std::iter::once(&eid).chain(&typed) {
                        match &made {
                            Ok(_) => st.index.finish(*e),
                            Err(_) => st.index.remove(*e),
                        }
                        st.waiters.remove(e);
                    }
                    if let Ok(instances) = &made {
                        st.instances.extend(instances.iter().cloned());
                    }
                    self.persist(&st);
                    return made.map(|m| m.into_iter().map(|(id, _)| id).collect());
                }
            }
        }
    }

    async fn run_job(
        &self,
        promise: &str,
        idx: usize,
        step: &Step,
        set: &OfferSet,
        resolved: &Resolved,
        run: &mut Run,
    ) -> Result<Vec<(Id, Instance)>, String> {
        let t = Instant::now();
        let workdir = self.workdir(promise, idx);
        let load = self.load_now(&self.state.lock().unwrap(), promise, set);
        let res = set.resources.granted(load.cores);
        let Compiled { fetch, script } = match step.op.as_str() {
            "cargo" => Compiled { script: self.compile_cargo(step, &res)?, ..Compiled::default() },
            _ => self.compile_task(set, step, resolved, &workdir, &res)?,
        };
        // A job launched before a restart holds its inputs, which may be the job's own files by now.
        if !(self.host.is_local() && workdir.join("run.sh").exists()) {
            self.doing(promise, "copying inputs");
            self.fetch(fetch).await.map_err(|e| format!("staging inputs: {e}"))?;
            self.hand_over(promise, run);
            self.ready_env(promise, set, step, resolved).await?;
        }
        self.state.lock().unwrap().doing.remove(promise);
        self.hand_over(promise, run);
        add(&mut run.stats.stage_s, t);
        let mut vars = template_vars(&res);
        let mut cmd = RUN_SH.to_string();
        for (name, _) in res.asked() {
            if let Some(w) = self.cfg.wrap.get(name) {
                vars.insert("cmd".into(), cmd);
                cmd = fill(w, &vars).map_err(|e| format!("wrap.{name}: {e}"))?;
            }
        }
        let t = Instant::now();
        let mem_mb = res.mem_mb();
        let end = self.exec(JobSpec { promise: promise.into(), workdir: workdir.clone(), script, res, cmd, runtime_s: load.runtime_s }).await;
        add(&mut run.stats.exec_s, t);
        let End { code, reason } = end?;
        let stats = q(&workdir.join("stats").to_string_lossy());
        let out = self.host.sh(&format!("cat {stats} 2>/dev/null; echo '#log'; {}", log_end(&workdir))).await.unwrap_or_default();
        let (stats, log) = out.split_once("#log\n").unwrap_or((&out, ""));
        run.stats.merge(&RunStats { exit: Some(code), log: Some(log.into()), ..parse_stats(stats).unwrap_or_default() });
        if code != 0 {
            let why = reason.map(|r| format!("{r} (mem_mb asked for: {mem_mb}): ")).unwrap_or_default();
            return Err(format!("{why}{} exited {code}: {}", step.op, last_lines(log)));
        }
        let slots = step.slot_ids();
        if step.op == "cargo" {
            let bin = workdir.join("bin");
            let files = self.host.files(&bin).await.map_err(|_| "build produced no binary".to_string())?;
            let made = Instance::of(bin, &files, |_| false);
            return Ok(slots.into_iter().map(|(_, id)| (id, made.clone())).collect());
        }
        let globs: Vec<&str> = step.spec["outputs"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        const BOOKKEEPING: [&str; 6] = ["run.sh", "exit", "exit.tmp", "pid", "log", "stats"];
        let files = self.host.files(&workdir).await.map_err(|e| format!("listing outputs: {e}"))?;
        let made = Instance::of(workdir.clone(), &files, |f| !BOOKKEEPING.contains(&f) && globs.iter().any(|g| glob_match(g, f)));
        if !globs.is_empty() && made.listing.is_empty() {
            return Err("task made none of its outputs".into());
        }
        let mut kept = vec![];
        for (id, _, path) in typed_outputs(step) {
            let at = workdir.join(&path);
            let files = self.host.files(&at).await.map_err(|_| format!("task made no {path}, typed output"))?;
            kept.push((id, Instance::of(at, &files, |f| !f.is_empty())));
        }
        Ok(slots.into_iter().map(|(_, id)| (id, made.clone())).chain(kept).collect())
    }

    /// Hands the job to the backend and returns how it ended. Backends report a work dir that
    /// already holds `exit` (a job from before a restart) without rerunning it.
    async fn exec(&self, spec: JobSpec) -> Result<End, String> {
        let (tx, rx) = oneshot::channel();
        let promise = spec.promise.clone();
        self.jobs.lock().unwrap().insert(promise.clone(), tx);
        if let Err(e) = self.backend.launch(spec).await {
            self.jobs.lock().unwrap().remove(&promise);
            return Err(format!("launch failed: {e}"));
        }
        rx.await.map_err(|_| "job result lost".to_string())
    }

    // ---- job scripts ---------------------------------------------------------------------

    /// A local path for `id`, adding its copy to `fetch` when it is held elsewhere.
    fn locate(
        &self,
        st: &State,
        set: &OfferSet,
        id: &str,
        src: Option<&str>,
        fetched: &Path,
        fetch: &mut Vec<(String, String)>,
    ) -> Result<String, String> {
        if let Some(n) = st.instances.get(id) {
            return Ok(n.path.to_string_lossy().into_owned());
        }
        let (route, from) = if let Some(path) = self.held_here(set, id) {
            ("", path.to_string())
        } else {
            let Some(Source { route: Some(route), path, .. }) = self.nearest(set, id, 0.0, &|_| false) else {
                return Err(format!("cannot stage {id}: no route to a holder"));
            };
            let src = src.or(path).ok_or_else(|| format!("cannot stage {id}: no path in its fact or spec"))?;
            if is_local_route(route) { ("", src.to_string()) } else { (route, format!("{route}:{src}")) }
        };
        if route.is_empty() && !self.cfg.isolated {
            return Ok(from);
        }
        let dest = fetched.to_string_lossy().into_owned();
        let parent = q(&fetched.parent().unwrap_or(Path::new(".")).to_string_lossy());
        fetch.push((route.to_string(), format!("mkdir -p {parent} && rsync -a {} {}", q(&from), q(&dest))));
        Ok(dest)
    }

    async fn fetch(&self, copies: Vec<(String, String)>) -> anyhow::Result<()> {
        for (route, line) in copies {
            self.host.sh_long(&route, &line).await?;
        }
        Ok(())
    }

    /// The environment a task runs in, if its spec names one. Declines without apptainer.
    fn env_of(&self, step: &Step, resolved: &Resolved) -> Result<Option<Image>, String> {
        let Some(env) = step.spec.get("env") else { return Ok(None) };
        if self.apptainer.is_none() {
            return Err("no apptainer".into());
        }
        let Some(name) = env["image"].as_str() else {
            let address = env["container"].as_str().ok_or("env names no container")?;
            return Ok(Some(Image::Made { key: address.into(), address: Some(address.into()), bytes: env["bytes"].as_f64() }));
        };
        let id = step.spec["stage"][name]["id"].as_str().ok_or_else(|| format!("env image {name} is not among the materials"))?;
        let id = resolve(resolved, id);
        Ok(Some(match env["archive"].as_bool() {
            Some(true) => Image::Made { key: id, address: None, bytes: None },
            _ => Image::Given { id, name: name.into() },
        }))
    }

    fn workdir(&self, promise: &str, idx: usize) -> PathBuf {
        self.work_dir.join(format!("{promise}-{idx}"))
    }

    fn image_dir(&self) -> PathBuf {
        self.work_dir.with_file_name("env")
    }

    fn sif_path(&self, key: &str) -> String {
        self.image_dir().join(sif_name(key)).to_string_lossy().into_owned()
    }

    /// Export that keeps apptainer's scratch beside the images, never in /tmp or $HOME (a compute
    /// node may not write there), and keeps no layers, a second copy of every image.
    fn apptainer_env(&self, tmp: Option<&Path>) -> String {
        let tmp = tmp.map_or_else(|| self.image_dir().join("tmp"), Path::to_path_buf);
        format!("export APPTAINER_TMPDIR={} APPTAINER_DISABLE_CACHE=1", q(&tmp.to_string_lossy()))
    }

    fn doing(&self, promise: &str, what: &'static str) {
        self.state.lock().unwrap().doing.insert(promise.into(), what);
    }

    /// Makes the step's environment ready on the host itself (a cluster's login node, because
    /// compute nodes may have no route to the registry): pulls its image unless it is held, and
    /// starts `bash` in it, which every job needs. An image that fails is not kept. A container
    /// file is already held here, and an archive is converted the way an address is pulled.
    async fn ready_env(&self, promise: &str, set: &OfferSet, step: &Step, resolved: &Resolved) -> Result<(), String> {
        let (Some(image), Some(apptainer)) = (self.env_of(step, resolved)?, &self.apptainer) else { return Ok(()) };
        let app = q(&apptainer.to_string_lossy());
        let check = |sif: &str| format!("{app} exec --containall {sif} bash -c true");
        let held = |id: &str| {
            let mut st = self.state.lock().unwrap();
            if let Some(used) = st.used.get_mut(id) {
                *used = unix_now();
            }
            let path = st.instances.get(id).map(|n| n.path.to_string_lossy().into_owned());
            path.or_else(|| self.held_here(set, id).map(String::from)).ok_or_else(|| format!("container {id} is not held here"))
        };
        let (key, container, bytes) = match image {
            Image::Given { id, name } => {
                self.doing(promise, "checking image");
                let line = check(&q(&held(&id)?));
                return self.host.sh(&format!("{}\n{line}\n", self.apptainer_env(None))).await.map(drop).map_err(|e| format!("starting {name}: {}", last_lines(&e.to_string())));
            }
            Image::Made { key, address: Some(address), bytes } => {
                self.doing(promise, "pulling image");
                (key, address, bytes)
            }
            Image::Made { key, address: None, .. } => {
                self.doing(promise, "converting image");
                let archive = format!("docker-archive:{}", held(&key)?);
                (key, archive, None)
            }
        };
        let name = sif_name(&key);
        let held = self.state.lock().unwrap().images.contains(&name);
        let sif = q(&self.sif_path(&key));
        let build = format!("s=$(date +%s); {app} pull --force \"$t\" {} >&2 && {} && echo \"pulled $(($(date +%s) - s))\"", q(&container), check("\"$t\""));
        let script = [
            "set -e".into(),
            self.apptainer_env(self.cfg.apptainer_tmp.as_deref()),
            "mkdir -p \"$APPTAINER_TMPDIR\"".into(),
            format!("mkdir -p {}", q(&self.image_dir().to_string_lossy())),
            // The sweep counts the days from here.
            format!("touch -c {sif}"),
            once(&sif, &build),
            self.list_images(),
        ];
        let script = script.join("\n") + "\n";
        // Nothing to copy when it is held, so no wait behind the host's copies.
        let ran = if held { self.host.sh(&script).await } else { self.host.sh_long("", &script).await };
        let out = ran.map_err(|e| format!("pulling {container}: {}", last_lines(&e.to_string())))?;
        let mut st = self.state.lock().unwrap();
        st.images = images_in(&out);
        let took = out.lines().find_map(|l| l.strip_prefix("pulled ")?.parse::<f64>().ok());
        if let (Some(secs), Some(bytes)) = (took, bytes) {
            let rate = bytes / secs.max(1.0);
            st.pull_rate = Some(st.pull_rate.map_or(rate, |old| (old + rate) / 2.0));
            self.persist(&st);
        }
        Ok(())
    }

    fn list_images(&self) -> String {
        format!("cd {} 2>/dev/null && ls || true", q(&self.image_dir().to_string_lossy()))
    }

    /// Once a day, deletes each image and each container file from a job that no job ran in for
    /// `IMAGE_KEEP_DAYS`, and learns which images the host holds. An image goes under the lock its
    /// pull takes.
    async fn sweep_images(&self) {
        {
            let mut st = self.state.lock().unwrap();
            if self.apptainer.is_none() || st.images_swept.is_some_and(|t| t.elapsed() < IMAGE_SWEEP) {
                return;
            }
            st.images_swept = Some(Instant::now());
        }
        self.sweep_containers().await;
        let old = format!("-mtime +{IMAGE_KEEP_DAYS}");
        let script = format!(
            "cd {} 2>/dev/null || exit 0\nfind . -maxdepth 1 -name '*.sif' {old} | while read -r f; do ( flock 9; [ -z \"$(find \"$f\" {old})\" ] || rm -f \"$f\" ) 9>\"$f.lock\"; done\n{}\n",
            q(&self.image_dir().to_string_lossy()),
            self.list_images()
        );
        match self.host.sh(&script).await {
            Ok(out) => self.state.lock().unwrap().images = images_in(&out),
            Err(e) => {
                tracing::warn!("{}: sweeping images: {e}", self.cfg.id);
                self.state.lock().unwrap().images_swept = None;
            }
        }
    }

    /// Each file is in flight while it goes, so a job that wants it waits and then copies it anew.
    async fn sweep_containers(&self) {
        let (paths, eids) = {
            let mut st = self.state.lock().unwrap();
            let cutoff = unix_now().saturating_sub(u64::from(IMAGE_KEEP_DAYS) * 24 * 3600);
            let wanted: HashSet<&Id> = st.promises.values().filter(|r| !r.phase.is_final()).flat_map(|r| &r.set.steps).flat_map(|s| &s.inputs).collect();
            let old: Vec<Id> = st.used.iter().filter(|(id, used)| **used < cutoff && !wanted.contains(id)).map(|(id, _)| id.clone()).collect();
            let paths = self.forget(&mut st, &old);
            let mut eids = vec![];
            for id in &old {
                let flight = Some(Flight { since: Instant::now(), est: 0.0, owner: String::new() });
                let eid = st.index.insert(Entry { pairs: vec![("id".into(), id.clone())], slots: [(OUT.to_string(), id.clone())].into(), flight });
                st.waiters.insert(eid, watch::channel(()).0);
                eids.push(eid);
            }
            (paths, eids)
        };
        self.delete(&paths, "sweeping containers").await;
        let mut st = self.state.lock().unwrap();
        for eid in eids {
            st.index.remove(eid);
            st.waiters.remove(&eid);
        }
    }

    /// Drops what this provider knows of `ids`, and returns the paths to delete: for a file under
    /// `held/`, its folder, which would read as a finished copy.
    fn forget(&self, st: &mut State, ids: &[Id]) -> Vec<PathBuf> {
        let mut paths = vec![];
        let held: Vec<Id> = ids.iter().filter(|id| st.instances.contains_key(*id)).cloned().collect();
        st.index.drop_ids(&held);
        st.used.retain(|id, _| !ids.contains(id));
        for id in &held {
            if let Some(n) = st.instances.remove(id) {
                let dir = self.held_dir(id);
                paths.push(if n.path.starts_with(&dir) { dir } else { n.path });
            }
        }
        self.persist(st);
        paths
    }

    async fn delete(&self, paths: &[PathBuf], what: &str) {
        if paths.is_empty() {
            return;
        }
        let rm: Vec<String> = paths.iter().map(|p| q(&p.to_string_lossy())).collect();
        if let Err(e) = self.host.sh(&format!("rm -rf {}", rm.join(" "))).await {
            tracing::warn!("{}: {what}: {e}", self.cfg.id);
        }
    }

    /// The first lines of every job: the granted cores in the thread variables, then the
    /// provider's prelude.
    fn job_head(&self, res: &Resources) -> Vec<String> {
        let cpus = res.cpus();
        let exports = THREAD_VARS.iter().map(|v| format!("{v}={cpus}")).collect::<Vec<_>>().join(" ");
        ["set -e".to_string(), "cd \"$(dirname \"$0\")\"".to_string(), format!("export {exports}")].into_iter().chain(self.cfg.prelude.iter().cloned()).collect()
    }

    fn compile_task(&self, set: &OfferSet, step: &Step, resolved: &Resolved, workdir: &Path, res: &Resources) -> Result<Compiled, String> {
        let script = step.spec["script"].as_str().ok_or("task needs a script")?;
        let env = self.env_of(step, resolved)?;
        let (mut fetch, mut lines) = (vec![], self.job_head(res));
        let (mut opts, mut targets) = (vec![], HashMap::new());
        let st = self.state.lock().unwrap();
        for (name, item) in step.spec["stage"].as_object().into_iter().flatten() {
            let id = resolve(resolved, item["id"].as_str().ok_or_else(|| format!("stage {name} has no id"))?);
            let base = self.locate(&st, set, &id, item["src"].as_str(), &workdir.join("in").join(name), &mut fetch)?;
            let target = match item["path"].as_str() {
                Some(p) => format!("{base}/{p}"),
                None => base,
            };
            lines.push(format!("ln -s {} {}", q(&target), q(name)));
            opts.push(format!("--bind {}", q(&target)));
            targets.insert(name.as_str(), target);
        }
        match (env, &self.apptainer) {
            (Some(env), Some(apptainer)) => {
                let sif = match env {
                    Image::Made { key, .. } => self.sif_path(&key),
                    Image::Given { name, .. } => targets.remove(name.as_str()).ok_or_else(|| format!("env image {name} is not among the materials"))?,
                };
                let vars = template_vars(res);
                for (name, _) in res.asked() {
                    if let Some(t) = self.cfg.apptainer_flags.get(name) {
                        opts.insert(0, fill(t, &vars).map_err(|e| format!("apptainer_flags.{name}: {e}"))?);
                    }
                }
                lines.push(self.apptainer_env(None));
                lines.push(format!("{} exec {} {} bash -c {}", q(&apptainer.to_string_lossy()), opts.join(" "), q(&sif), q(script)));
            }
            _ => lines.push(script.to_string()),
        }
        Ok(Compiled { fetch, script: lines.join("\n") + "\n" })
    }

    fn compile_cargo(&self, step: &Step, res: &Resources) -> Result<String, String> {
        let cargo = self.cargo.as_ref().ok_or("no cargo")?;
        let s = &step.spec;
        let field = |k: &str| s[k].as_str().ok_or_else(|| format!("cargo spec needs {k}"));
        let (git, rev, bin) = (field("git")?, field("rev")?, field("bin")?);
        let target = s["target"].as_str();
        let mut build = format!("{} build --release", q(&cargo.to_string_lossy()));
        if let Some(t) = target {
            build += &format!(" --target {}", q(t));
        }
        if let Some(f) = s["features"].as_str() {
            build += &format!(" --features {}", q(f));
        }
        let built = match target {
            Some(t) => format!("target/{t}/release/{bin}"),
            None => format!("target/release/{bin}"),
        };
        Ok(format!(
            "{}\ngit clone -q {} src\ncd src\ngit checkout -q {}\n{build}\ncp {} ../bin\n",
            self.job_head(res).join("\n"),
            q(git),
            q(rev),
            q(&built)
        ))
    }

    /// Runs `outsource bench` as one job through the backend, with this process's own binary
    /// copied beside the work dir, and reads the profile it prints.
    async fn bench_job(&self) -> Result<Profile, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let bin_dir = self.work_dir.with_file_name("bin");
        let route = self.cfg.ssh.as_deref().unwrap_or("local");
        let copy = copy_line(route, None, true, &exe.to_string_lossy(), &bin_dir.to_string_lossy(), None);
        Host::new(None).sh_long(route, &copy).await.map_err(|e| format!("copying the binary: {e}"))?;
        let name = exe.file_name().ok_or("the binary has no name")?.to_string_lossy().into_owned();
        // A work dir of its own: a backend reports one that already holds `exit` without running it.
        let promise = format!("bench-{}-{}", self.cfg.id, unix_now());
        let workdir = self.work_dir.join(&promise);
        let cpus = self.facts.consumables.get(CPUS).copied().unwrap_or(4).min(4);
        let script = format!("{} bench . > speed.json\n", q(&bin_dir.join(name).to_string_lossy()));
        let spec = JobSpec { promise, workdir: workdir.clone(), script, res: Resources::of([(CPUS, cpus), (MEM_MB, 2048)]), cmd: RUN_SH.into(), runtime_s: 60.0 };
        match self.exec(spec).await? {
            End { code: 0, .. } => {}
            End { code, reason } => return Err(format!("bench exited {code}: {}", reason.unwrap_or_default())),
        }
        let dir = q(&workdir.to_string_lossy());
        let out = self.host.sh(&format!("cat {dir}/speed.json && rm -rf {dir}")).await.map_err(|e| e.to_string())?;
        serde_json::from_str(out.trim()).map_err(|e| format!("bench printed {out:?}: {e}"))
    }

    fn held_dir(&self, id: &str) -> PathBuf {
        self.work_dir.with_file_name("held").join(id)
    }

    /// Brings each material not held here into `held/<id>/`, one at a time, and holds it under its
    /// pairs: a holder this provider has no route to pushes it, asked through the market.
    async fn receive(&self, promise: &str, set: &OfferSet, items: Vec<Receipt>) -> Result<(), String> {
        for Receipt { id, src, pairs, pull, container } in items {
            let Some(copy) = self.claim(promise, set, &id, src, pairs, pull).await? else { continue };
            let made = self.copy_in(promise, &id, &copy).await;
            let mut st = self.state.lock().unwrap();
            st.waiters.remove(&copy.eid);
            match made {
                Ok(instance) => {
                    st.index.finish(copy.eid);
                    if container {
                        st.used.insert(id.clone(), unix_now());
                    }
                    st.instances.insert(id, instance);
                    self.persist(&st);
                }
                Err(e) => {
                    st.index.remove(copy.eid);
                    return Err(format!("cannot stage {id}: {e}"));
                }
            }
        }
        Ok(())
    }

    /// Waits out any copy of `id` in flight, then claims its copy for `promise`, so later callers
    /// wait on this one; `None` when there is nothing to copy. A caller finishes one claim before
    /// it makes the next, so two jobs never wait on each other. A copier that fails or is
    /// cancelled wakes its waiters, and one of them claims.
    async fn claim(&self, promise: &str, set: &OfferSet, id: &str, src: Option<String>, pairs: Vec<Pair>, pull: bool) -> Result<Option<Copy>, String> {
        loop {
            let mut in_flight = {
                let mut st = self.state.lock().unwrap();
                if st.instances.contains_key(id) || self.held_here(set, id).is_some() {
                    return Ok(None);
                }
                match st.index.flying(id, promise).and_then(|eid| st.waiters.get(&eid)) {
                    Some(w) => w.subscribe(),
                    None => {
                        let (holder, route, path) = match self.nearest(set, id, 0.0, &|_| true) {
                            Some(Source { route, holder, path, .. }) if pull || route.is_none() => (holder.to_string(), route.map(String::from), path),
                            None if pull => return Err(format!("cannot stage {id}: no route to a holder")),
                            _ => return Ok(None),
                        };
                        let src = src.or(path.map(String::from)).ok_or_else(|| format!("cannot stage {id}: no path in its fact or spec"))?;
                        let flight = Some(Flight { since: Instant::now(), est: self.cfg.route_overhead_s, owner: promise.into() });
                        let eid = st.index.insert(Entry { pairs, slots: [(OUT.to_string(), id.to_string())].into(), flight });
                        st.waiters.insert(eid, watch::channel(()).0);
                        return Ok(Some(Copy { eid, holder, route, src }));
                    }
                }
            };
            while in_flight.changed().await.is_ok() {}
        }
    }

    async fn copy_in(&self, promise: &str, id: &str, copy: &Copy) -> Result<Instance, String> {
        let (dir, src) = (self.held_dir(id), &copy.src);
        let base = Path::new(src.trim_end_matches('/')).file_name().ok_or_else(|| format!("{src} has no base name"))?;
        match &copy.route {
            None => {
                let ask = TransferArgs { from: copy.holder.clone(), to: self.cfg.id.clone(), src: src.clone(), dest: dir.to_string_lossy().into(), files: vec![], via: self.cfg.ingress.clone() };
                self.ask_market(promise, Msg::Transfer(ask)).await?;
            }
            Some(route) => {
                let copy = if is_local_route(route) { format!("cp -a {} \"$t\"/", q(src)) } else { format!("rsync -a {} \"$t\"/", q(&format!("{route}:{src}"))) };
                let made = once(&q(&dir.to_string_lossy()), &format!("mkdir -p \"$t\" && {copy}"));
                let parent = q(&dir.parent().expect("under held").to_string_lossy());
                self.host.sh_long(route, &format!("set -e\nmkdir -p {parent}\n{made}\n")).await.map_err(|e| e.to_string())?;
            }
        }
        let path = dir.join(base);
        let files = self.host.files(&path).await.map_err(|e| e.to_string())?;
        Ok(Instance::of(path, &files, |f| !f.is_empty()))
    }

    /// Settles a `prep` step: brings in each staged material not already held and pulls the
    /// environment image. Returns the ids now held here.
    async fn prep(self: &Arc<Self>, promise: &str, step: &Step, set: &OfferSet, resolved: &mut Resolved) -> Result<Vec<Id>, String> {
        self.resolve_staged(step, resolved).await;
        let items: Vec<Receipt> = stage_sources(step, resolved).into_iter().map(|r| Receipt { pull: true, container: false, ..r }).collect();
        let ids: Vec<Id> = items.iter().map(|r| r.id.clone()).collect();
        self.receive(promise, set, items).await?;
        self.state.lock().unwrap().used.retain(|id, _| !ids.contains(id));
        self.ready_env(promise, set, step, resolved).await?;
        Ok(ids)
    }

    /// The first lines of a script run on the host: stop at the first failure, in the step's work dir.
    fn script_head(&self, promise: &str, idx: usize) -> Vec<String> {
        let w = q(&self.workdir(promise, idx).to_string_lossy());
        vec!["set -e".to_string(), format!("mkdir -p {w} && cd {w}")]
    }

    async fn place(
        &self,
        promise: &str,
        idx: usize,
        step: &Step,
        set: &OfferSet,
        resolved: &Resolved,
    ) -> Result<Vec<(Id, String)>, String> {
        let to = step.to.as_deref().ok_or("place without a destination")?;
        let dest = step.spec["path"].as_str().ok_or("place needs a path")?;
        let route = if to == self.cfg.id { Some("") } else { self.cfg.routes.get(to).map(String::as_str) };
        let ids: Vec<Id> = step.inputs.iter().map(|i| resolve(resolved, i)).collect();
        let files_only = step.spec["files"].as_bool().unwrap_or(false);
        if !files_only {
            let items = ids.iter().map(|id| Receipt { id: id.clone(), src: step.spec["src"][id].as_str().map(String::from), pairs: stage_pairs(&Value::Null, id), pull: false, container: false }).collect();
            self.receive(promise, set, items).await?;
        }
        let workdir = self.workdir(promise, idx);
        let mut lines = self.script_head(promise, idx);
        let (mut placed, mut pulls, mut fetch) = (vec![], vec![], vec![]);
        {
            let st = self.state.lock().unwrap();
            for (n, id) in ids.iter().enumerate() {
                let (from, files) = if files_only {
                    let inst = st.instances.get(id).ok_or_else(|| format!("{id} is not held here"))?;
                    placed.push((id.clone(), dest.to_string()));
                    if inst.listing.is_empty() {
                        continue;
                    }
                    (inst.path.to_string_lossy().into_owned(), inst.listing.clone())
                } else {
                    let from = self.locate(&st, set, id, step.spec["src"][id].as_str(), &workdir.join("in").join(id), &mut fetch)?;
                    let name = Path::new(&from).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    placed.push((id.clone(), format!("{dest}/{name}")));
                    (from, vec![])
                };
                let Some(route) = route else {
                    pulls.push(TransferArgs { from: self.cfg.id.clone(), to: to.into(), src: from, dest: dest.into(), files, via: self.cfg.ingress.clone() });
                    continue;
                };
                let list = (!files.is_empty()).then(|| q(&workdir.join(format!("files-{n}.txt")).to_string_lossy()));
                if let Some(list) = &list {
                    lines.push(format!("printf '%s\\n' {} > {list}", files.iter().map(|f| q(f)).collect::<Vec<_>>().join(" ")));
                }
                lines.push(copy_line(route, None, true, &from, dest, list.as_deref()));
            }
        }
        self.fetch(fetch).await.map_err(|e| format!("place failed: {e}"))?;
        self.host.sh_long(route.unwrap_or_default(), &(lines.join("\n") + "\n")).await.map_err(|e| format!("place failed: {e}"))?;
        for pull in pulls {
            self.ask_market(promise, Msg::Transfer(pull)).await.map_err(|e| format!("place failed: {e}"))?;
        }
        Ok(placed)
    }

    /// Runs the copy a transfer asks of this provider, over its own route to the other end, else
    /// over its route to the node in the other end's `via`.
    async fn on_transfer(&self, a: TransferArgs) -> Msg {
        let me = self.cfg.id.as_str();
        let (other, push) = match me {
            m if m == a.from => (&a.to, true),
            m if m == a.to => (&a.from, false),
            _ => return raise_msg(raise::BAD_ARGS, format!("{me} is neither end of the transfer")),
        };
        let routes = &self.cfg.routes;
        let (route, hop) = match (routes.get(other), a.via.as_ref().and_then(|v| Some((v, routes.get(&v.node)?)))) {
            (Some(r), _) => (r.as_str(), None),
            // A local route to the fronting node needs no hop: its ssh host is reachable from here.
            (None, Some((v, hop))) => (v.ssh.as_str(), Some(hop.as_str()).filter(|h| !is_local_route(h))),
            (None, None) => return raise_msg(TRANSFER_FAILED, format!("{me} has no route to {other}")),
        };
        let mut lines = vec!["set -e".to_string()];
        if !a.files.is_empty() {
            lines.push("l=$(mktemp) && trap 'rm -f \"$l\"' EXIT".into());
            lines.push(format!("printf '%s\\n' {} > \"$l\"", a.files.iter().map(|f| q(f)).collect::<Vec<_>>().join(" ")));
        }
        lines.push(copy_line(route, hop, push, &a.src, &a.dest, (!a.files.is_empty()).then_some("\"$l\"")));
        match self.host.sh_long(route, &(lines.join("\n") + "\n")).await {
            Ok(_) => Msg::Return(Value::Null),
            Err(e) => raise_msg(TRANSFER_FAILED, e.to_string()),
        }
    }

    /// Asks the entry that owns `promise` and waits for its reply; `Ok` holds a `return`'s value.
    async fn ask_market(&self, promise: &str, msg: Msg) -> Result<Value, String> {
        let entry = self.entry_of(promise);
        let env = Envelope::new(&self.cfg.id, &entry, &msg);
        let (tx, rx) = oneshot::channel();
        self.asks.lock().unwrap().insert(env.id.clone(), (entry, tx));
        self.reply_env(env);
        match rx.await {
            Ok(Msg::Return(v)) => Ok(v),
            Ok(Msg::Raise(r)) => Err(format!("{}: {}", r.name, r.message)),
            Ok(other) => Err(format!("market answered {other:?}")),
            Err(_) => Err("market link dropped".into()),
        }
    }

    // ---- caller verbs --------------------------------------------------------------------

    async fn on_status(&self, env: &Envelope, r: PromiseRef) {
        let (rec, before) = {
            let st = self.state.lock().unwrap();
            let ahead = st.held.iter().position(|h| *h == r.promise);
            let before = st.doing.get(&r.promise).map(|doing| json!({"backend": "provider", "doing": doing, "ahead": ahead}));
            (st.promises.get(&r.promise).map(|p| (p.phase.clone(), p.set.steps.iter().all(Step::is_move))), before.or_else(|| ahead.map(|n| json!({"backend": "held", "ahead": n}))))
        };
        let Some((phase, moves_only)) = rec else {
            return self.reply_env(env.reply(&raise_msg(raise::UNKNOWN_PROMISE, r.promise)));
        };
        let life = match (phase.is_final(), moves_only) {
            (true, _) => None,
            _ if before.is_some() => before,
            (false, true) => Some(json!({"backend": "place"})),
            (false, false) => Some(self.backend.life(&r.promise).await),
        };
        let status = PromiseStatus { promise: r.promise, phase, life, caller: None };
        self.reply_env(env.reply(&Msg::Return(serde_json::to_value(status).expect("status serializes"))));
    }

    async fn on_cancel(self: &Arc<Self>, env: &Envelope, r: PromiseRef) {
        {
            let mut st = self.state.lock().unwrap();
            let Some(rec) = st.promises.get_mut(&r.promise) else {
                drop(st);
                return self.reply_env(env.reply(&raise_msg(raise::UNKNOWN_PROMISE, r.promise)));
            };
            if !rec.phase.is_final() {
                rec.phase = Phase::Failed { name: raise::CANCELLED.into(), message: "cancelled".into() };
                rec.ended = Some(unix_now());
            }
            st.open.remove(&r.promise);
            self.drop_run(&mut st, &r.promise);
            self.persist(&st);
        }
        self.jobs.lock().unwrap().remove(&r.promise);
        self.backend.kill(&r.promise).await;
        self.start_held(self.state.lock().unwrap());
        self.offer_room();
        self.reply_env(env.reply(&Msg::Return(Value::Null)));
    }

    async fn on_dispose(&self, env: &Envelope, a: DisposeArgs) {
        let paths = self.forget(&mut self.state.lock().unwrap(), &a.ids);
        self.delete(&paths, "dispose").await;
        self.reply_env(env.reply(&Msg::Return(Value::Null)));
    }

    fn on_review(&self, env: &Envelope, a: ReviewArgs) {
        let mut st = self.state.lock().unwrap();
        let Some(contract) = st.promises.get(&a.promise).map(|r| contract_of(&r.set)) else {
            drop(st);
            return self.reply_env(env.reply(&raise_msg(raise::UNKNOWN_PROMISE, a.promise)));
        };
        st.reviews.entry(contract).or_default().push(Review { promise: a.promise, scores: a.scores });
        self.persist(&st);
        drop(st);
        self.reply_env(env.reply(&Msg::Return(json!(null))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Runs `line` under `sh` with a fake `ssh` first on PATH that, like ssh, drops its options
    /// and host and hands its command words, joined by spaces, to a shell.
    fn run_with_fake_ssh(dir: &Path, line: &str) {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let ssh = bin.join("ssh");
        std::fs::write(&ssh, "#!/bin/sh\nwhile [ \"$1\" = -o ]; do shift 2; done\nshift\nexec sh -c \"$*\"\n").unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        let out = std::process::Command::new("sh").arg("-c").arg(line).env("PATH", path).output().unwrap();
        assert!(out.status.success(), "{line}\n{}", String::from_utf8_lossy(&out.stderr));
    }

    /// A transfer through a fronting node crosses two remote shells: paths with spaces, quotes
    /// and `$` arrive intact both ways, and nothing lands outside `dest`.
    #[test]
    fn a_hop_streams_both_ways_with_paths_quoted_for_its_extra_shell() {
        let d = tempfile::tempdir().unwrap();
        let d = d.path();
        let src = d.join("it's in");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/a b.txt"), "data").unwrap();
        let dest = d.join("dest $HOME \"x\"");
        let push = copy_line("cluster", Some("front"), true, &src.to_string_lossy(), &dest.to_string_lossy(), None);
        assert!(push.contains(" -s -e "), "{push}");
        run_with_fake_ssh(d, &push);
        assert_eq!(std::fs::read_to_string(dest.join("it's in/sub/a b.txt")).unwrap(), "data");

        let back = d.join("back; touch pwned");
        let pull = copy_line("cluster", Some("front"), false, &dest.join("it's in").to_string_lossy(), &back.to_string_lossy(), None);
        run_with_fake_ssh(d, &pull);
        assert_eq!(std::fs::read_to_string(back.join("it's in/sub/a b.txt")).unwrap(), "data");
        assert!(!Path::new("pwned").exists() && !d.join("pwned").exists());
    }
}
