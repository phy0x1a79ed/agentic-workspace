//! outsource's wire contract, shared by the market, providers, surfaces and the Nextflow executor.
//!
//! Design: `docs/dex-poc/DECISIONS.md`. The envelope and reply selectors follow `envelope-mapping`,
//! versions follow `version-policy`, offer sets and facts follow `mutation`, `storage` and
//! `deliverable`, identity follows `cache-identity`, and the verbs follow `tool-surface`.
//! Every struct refuses unknown keys. Nothing here hashes content: ids hash declared properties.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub mod vocab;

/// The contract versions this build speaks, inclusive. v2: provider facts and ingress, consumable
/// resources, clearance, internet and omit. v3: scoring presets and weights, `est_s`, cpu ranges,
/// bids by leg, results that carry their error, and the caller.
pub const SUPPORTED: [u32; 2] = [3, 3];
pub const V: u32 = SUPPORTED[1];
/// The handshake (`vocab`, `register`) is how parties learn each other's versions, so every build
/// reads it at any version, and a `vocab` goes out at the first one, which every build reads.
pub const HELLO_V: u32 = 1;
const HANDSHAKE: [&str; 2] = ["vocab", "register"];

pub type PropSet = BTreeMap<String, String>;
pub type Id = String;
pub type ProviderId = String;
pub type PromiseId = String;

pub mod raise {
    pub const NO_BIDS: &str = "NoBids";
    /// Every award broke before its job started, and nobody else bid.
    pub const STAGING_FAILED: &str = "StagingFailed";
    pub const BROKEN_PROMISE: &str = "BrokenPromise";
    /// How a provider records an award it gave up to a `release`.
    pub const RELEASED: &str = "Released";
    pub const CANCELLED: &str = "Cancelled";
    pub const UNSUPPORTED_VERSION: &str = "UnsupportedVersion";
    pub const BAD_ARGS: &str = "BadArgs";
    pub const UNKNOWN_PROMISE: &str = "UnknownPromise";
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Envelope {
    pub v: u32,
    pub id: String,
    pub from: String,
    pub to: String,
    pub selector: String,
    pub args: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

/// Every selector, with typed args. Replies are `Return`, `Raise` and `DoesNotUnderstand`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "selector", content = "args", rename_all = "camelCase")]
pub enum Msg {
    // Caller verbs. `Offer` also goes market to provider, with `promise` set.
    Offer(OfferArgs),
    Status(PromiseRef),
    Cancel(PromiseRef),
    Dispose(DisposeArgs),
    Import(ImportArgs),
    #[serde(rename = "property_add")]
    PropertyAdd(PropertyAddArgs),
    #[serde(rename = "preset_add")]
    PresetAdd(PresetAddArgs),
    #[serde(rename = "image_add")]
    ImageAdd(ImageAddArgs),
    Properties(PropertiesArgs),
    /// Entry to a node's providers and back: the sender's whole vocabulary, to merge.
    Vocab(VocabArgs),
    Review(ReviewArgs),
    Watch(WatchArgs),
    // Provider verbs.
    Register(RegisterArgs),
    Bid(BidArgs),
    Started(StartedArgs),
    Settle(SettleArgs),
    /// A provider that frees room on a shared host says how much, so a job held elsewhere can move.
    Room(RoomArgs),
    Transfer(TransferArgs),
    // Market to provider and market to watcher.
    Award(AwardArgs),
    Event(PromiseStatus),
    /// Market to holder: give up an award it has not started; it returns whether it did.
    Release(PromiseRef),
    // Replies.
    Return(Value),
    Raise(RaiseArgs),
    DoesNotUnderstand(DnuArgs),
}

pub const SELECTORS: &[&str] = &[
    "offer", "status", "cancel", "dispose", "import", "property_add", "preset_add", "image_add", "properties", "vocab", "review", "watch", "register", "bid", "started", "settle", "room", "transfer",
    "award", "event", "release", "return", "raise", "doesNotUnderstand",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferArgs {
    pub set: OfferSet,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promise: Option<PromiseId>,
    /// Market to provider: the providers whose registered routes reach the recipient, so a holder
    /// it cannot reach can still push to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inbound: Vec<ProviderId>,
    /// Caller to entry: who posted it, for the record only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<Caller>,
}

/// The awm session that posted an offer, as its gateway stamped it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Caller {
    pub node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl std::fmt::Display for Caller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.session.as_deref().unwrap_or("?"))?;
        if let (Some(p), Some(s)) = (&self.project, &self.scope) {
            write!(f, " ({p}/{s})")?;
        }
        write!(f, " on {}", self.node)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromiseRef {
    pub promise: PromiseId,
}

/// Disposal names exact ids. The market routes each to its holder: `holder` when given, else the
/// provider that settled it. An id nobody holds settles as done.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisposeArgs {
    pub ids: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<ProviderId>,
}

/// Registers material that already sits at provider `to`. The market sends it straight there,
/// with no bid round. A material with a `ty` is held under the id of that property set; any
/// other is held under its stat or commit identity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportArgs {
    pub to: ProviderId,
    pub materials: Vec<ImportItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportItem {
    pub path: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub ty: Option<PropSet>,
}

/// Adds a key to the market's property vocabulary, or extends an existing one: the description is
/// replaced, and `values` are added to its allowed list (a key with no list accepts any value;
/// naming values on such a key closes it to them).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyAddArgs {
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    /// The key names a consumable that offers count in `resources`, not a type property.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub consumable: bool,
}

/// Adds a scoring preset, or replaces one added before: weights per axis of `scoring::AXES`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetAddArgs {
    pub name: String,
    pub description: String,
    pub weights: BTreeMap<String, f64>,
}

/// Names a ready image, or points a name added before at another container.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageAddArgs {
    pub name: String,
    pub description: String,
    pub container: String,
}

/// Reads the property vocabulary: each key with its description and allowed values, if listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertiesArgs {}

/// The first `vocab` an entry sends on a link to a node's providers names the entry by its `from`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VocabArgs {
    pub properties: vocab::Properties,
    /// The keys marked consumable at run time; the seeded ones are known to every build.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub consumables: BTreeSet<String>,
    /// The scoring presets added at run time; the seeded ones are known to every build.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub presets: BTreeMap<String, vocab::Preset>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub images: BTreeMap<String, vocab::Image>,
}

/// A type's values are case-folded before its id is taken; keys are exact.
pub fn fold_type(ty: &PropSet) -> PropSet {
    ty.iter().map(|(k, v)| (k.clone(), v.to_lowercase())).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewArgs {
    pub promise: PromiseId,
    pub scores: BTreeMap<String, f64>,
}

/// An empty list watches every promise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchArgs {
    #[serde(default)]
    pub promises: Vec<PromiseId>,
}

/// `props` describe the provider. An offer's place type must be a subset of them. `routes` names
/// the providers its rsync reaches. `facts` let the market leave the provider out of a round it
/// can only decline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterArgs {
    pub provider: ProviderId,
    pub versions: [u32; 2],
    #[serde(default)]
    pub props: PropSet,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<ProviderId>,
    #[serde(default)]
    pub facts: Facts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ingress: Option<Ingress>,
}

/// What a provider can never take, whatever the job. `consumables` holds the most of each that
/// one job may ask for; an undeclared one is none, but an undeclared base one has no limit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Facts {
    pub clearance: u32,
    pub consumables: BTreeMap<String, u64>,
    pub apptainer: bool,
    pub internet: bool,
}

impl Facts {
    /// Why a provider with these facts must decline `set`, if it must.
    pub fn admits(&self, set: &OfferSet) -> Result<(), String> {
        if set.clearance < self.clearance {
            return Err(format!("needs clearance {}", self.clearance));
        }
        if set.steps.iter().any(|s| !s.is_move()) {
            for (name, want) in set.resources.asked() {
                match self.consumables.get(name) {
                    Some(have) if *have < want => return Err(format!("needs {want} {name}, has {have}")),
                    None if !BASE.iter().any(|b| b.0 == name) => return Err(format!("has no {name}")),
                    _ => {}
                }
            }
            if set.internet && !self.internet {
                return Err("no internet".into());
            }
        }
        if !self.apptainer && set.steps.iter().any(|s| s.spec.get("env").is_some()) {
            return Err("no apptainer".into());
        }
        Ok(())
    }

    /// The one change that would make these facts admit `set`, when one is enough, ranked so the
    /// least costly to the caller sorts first.
    pub fn fix(&self, set: &OfferSet) -> Option<(u32, String)> {
        let enough = |change: &dyn Fn(&mut OfferSet)| {
            let mut changed = set.clone();
            change(&mut changed);
            self.admits(&changed).is_ok()
        };
        if set.clearance < self.clearance && enough(&|s| s.clearance = self.clearance) {
            let level = match self.clearance {
                1 => "1 if this is research",
                2 => "2 if this is the lab's academic research",
                n => return Some((n, format!("set clearance {n}"))),
            };
            return Some((self.clearance, format!("set clearance {level}")));
        }
        let over: Vec<(String, u64)> = set
            .resources
            .asked()
            .filter_map(|(name, want)| Some((name.to_string(), *self.consumables.get(name).filter(|have| (1..want).contains(*have))?)))
            .collect();
        let lower = |s: &mut OfferSet| s.resources.0.extend(over.iter().map(|(name, have)| (name.clone(), Count::Exact(*have))));
        if !over.is_empty() && enough(&lower) {
            let asks: Vec<String> = over.iter().map(|(name, have)| format!("{have} {name}")).collect();
            return Some((10, format!("ask for at most {}", asks.join(" and "))));
        }
        (set.internet && enough(&|s| s.internet = false)).then(|| (11, "drop internet if the command itself downloads nothing".into()))
    }
}

/// How a holder that cannot reach a cluster provider reaches it anyway: through the ssh of the
/// provider `node` that fronts it, to its ssh host `ssh`, with no write on `node`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ingress {
    pub node: ProviderId,
    pub ssh: String,
}

/// Copies `src` on provider `from` into the directory `dest` on provider `to`: under its base name,
/// or, with `files`, each listed relative path under `src` to the same path under `dest`. One end
/// asks the market, which asks the other end to run rsync over its own route to the asker, or,
/// with no such route, through the asker's `via`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferArgs {
    pub from: ProviderId,
    pub to: ProviderId,
    pub src: String,
    pub dest: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Ingress>,
}

/// `values` is `None` for a decline. A bid states the seconds of each leg (`LEGS`) and its
/// `utilization`. A hit bids `Done`; an in-flight duplicate bids `InFlight` with its exec leg set
/// to the remaining time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BidArgs {
    pub promise: PromiseId,
    pub provider: ProviderId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<BTreeMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit: Option<Hit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Hit {
    Done,
    InFlight,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomArgs {
    pub provider: ProviderId,
    pub cpus: u64,
    pub mem_mb: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartedArgs {
    pub promise: PromiseId,
    pub provider: ProviderId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettleArgs {
    pub promise: PromiseId,
    pub provider: ProviderId,
    pub outcome: Outcome,
}

/// What running a promise's protocol cost and printed, as the provider measured it. Every field is
/// `None` when the backend could not measure it. A result that was reused rather than run has no
/// `exec_s`, and carries the exit and log of the run that made it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunStats {
    /// Peak resident memory of the largest single process of the protocol, in KiB. Processes that
    /// ran side by side used more together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rss_kb: Option<u64>,
    /// User plus system CPU seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_s: Option<f64>,
    /// Wall seconds of the protocol alone, queue wait excluded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall_s: Option<f64>,
    /// Seconds to bring the inputs in and the image up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_s: Option<f64>,
    /// Seconds from handing the job to the executor to its exit, a Slurm queue included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec_s: Option<f64>,
    /// Seconds to send the results out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_s: Option<f64>,
    /// The protocol's exit code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// The end of what the protocol printed, stdout and stderr together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
}

impl RunStats {
    /// Folds the stats of a later run step in: peak memory is the larger, times add, and its
    /// exit and log replace the earlier ones.
    pub fn merge(&mut self, o: &RunStats) {
        self.max_rss_kb = self.max_rss_kb.max(o.max_rss_kb);
        self.cpu_s = sum(self.cpu_s, o.cpu_s);
        self.wall_s = sum(self.wall_s, o.wall_s);
        self.stage_s = sum(self.stage_s, o.stage_s);
        self.exec_s = sum(self.exec_s, o.exec_s);
        self.return_s = sum(self.return_s, o.return_s);
        self.exit = o.exit.or(self.exit);
        self.log = o.log.clone().or(self.log.take());
    }

    /// The measured seconds of `leg`, one of `LEGS`.
    pub fn leg(&self, leg: &str) -> Option<f64> {
        match leg {
            STAGE => self.stage_s,
            EXEC => self.exec_s,
            RETURN => self.return_s,
            _ => None,
        }
    }
}

fn sum(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        (a, b) => a.or(b),
    }
}

/// `Kept` is a job that was handed over and reported back: the facts made true, `(id, at,
/// provider)`, each id's true size in bytes, for an instance that is a directory the relative
/// paths of its files, the run's stats, and `error` when it ran and failed (a non-zero exit, an
/// image that would not pull), which is the caller's result like any other. `Broken` is a job
/// that never ran: staging failed, or the provider lost it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Outcome {
    Kept {
        facts: Vec<Fact>,
        sizes: BTreeMap<Id, u64>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        listing: BTreeMap<Id, Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stats: Option<RunStats>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Broken { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwardArgs {
    pub promise: PromiseId,
    pub set: OfferSet,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RaiseArgs {
    pub name: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported: Option<[u32; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnuArgs {
    pub selector: String,
}

/// The caller's view of a promise, and the payload of `event`. `life` is the provider's answer
/// to `status` while the work runs: a fact for the caller, never a trigger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromiseStatus {
    pub promise: PromiseId,
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub life: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<Caller>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Phase {
    Open,
    Awarded { provider: ProviderId },
    Started { provider: ProviderId },
    Settled {
        provider: ProviderId,
        facts: Vec<Fact>,
        sizes: BTreeMap<Id, u64>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        listing: BTreeMap<Id, Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stats: Option<RunStats>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Failed { name: String, message: String },
}

impl Phase {
    pub fn is_final(&self) -> bool {
        matches!(self, Phase::Settled { .. } | Phase::Failed { .. })
    }
}

/// A knowledge triple. Each element is a type set from its own namespace: subjects name data
/// (`id`), predicates name relations (`rel`), objects name places (`provider`) or data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact {
    pub s: PropSet,
    pub p: PropSet,
    pub o: PropSet,
}

impl Fact {
    pub fn at(id: &str, provider: &str) -> Self {
        Fact {
            s: props([("id", id)]),
            p: props([("rel", "at")]),
            o: props([("provider", provider)]),
        }
    }

    /// An `at` fact that also names where the holder keeps the item, so a fetcher needs no `src`.
    pub fn at_path(id: &str, provider: &str, path: &str) -> Self {
        let mut f = Fact::at(id, provider);
        f.o.insert("path".into(), path.into());
        f
    }

    pub fn path(&self) -> Option<&str> {
        self.o.get("path").map(String::as_str)
    }

    /// `(id, provider)` when this is an `at` fact.
    pub fn as_at(&self) -> Option<(&str, &str)> {
        (self.p.get("rel").map(String::as_str) == Some("at"))
            .then(|| Some((self.s.get("id")?.as_str(), self.o.get("provider")?.as_str())))
            .flatten()
    }
}

pub fn props<'a>(kv: impl IntoIterator<Item = (&'a str, &'a str)>) -> PropSet {
    kv.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// One unit of work: a chain of steps sharing the place variable L, bound to the one provider
/// that wins the whole set. `start` lists `(input, at, place)` facts, several per input allowed.
/// `place` narrows providers to those whose registered props hold it, and `omit` leaves out any
/// whose props hold one of its sets. `to` runs the bid round with that one provider alone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferSet {
    pub steps: Vec<Step>,
    #[serde(default)]
    pub start: Vec<Fact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PropSet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omit: Vec<PropSet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ProviderId>,
    /// What the bids are scored on: a preset's name or weights per axis.
    #[serde(default)]
    pub scoring: Scoring,
    /// The job's runtime alone on one core of mizar, in seconds.
    #[serde(default = "default_est")]
    pub est_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checker: Option<Box<Step>>,
    #[serde(default = "default_window")]
    pub window_ms: u64,
    #[serde(default)]
    pub resources: Resources,
    /// The most-shared provider class the job may use; levels in the offer verb's schema.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub clearance: u32,
    /// The job itself needs the internet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub internet: bool,
    /// The requester's estimate of input size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// What the job is bottlenecked by; empty means cpu.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bottleneck: Vec<Axis>,
}

impl OfferSet {
    /// The axes in `bottleneck`, each once and in order; cpu when it names none.
    pub fn axes(&self) -> Vec<Axis> {
        let named: BTreeSet<Axis> = self.bottleneck.iter().copied().collect();
        if named.is_empty() { vec![Axis::Cpu] } else { named.into_iter().collect() }
    }
}

/// A provider speed a job's runtime can scale with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    Cpu,
    Memory,
    Disk,
}

/// `op` names the job kind; `docs/outsource/JOBS.md` defines each kind's `spec` and slots. `props` is the declared request set:
/// contract, version when it matters, output-affecting params. `inputs` are exact ids; a
/// placement step names the slot ids of earlier steps. `spec` is the job payload, opaque to the
/// market. `to` is the destination provider of a placement step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub op: String,
    #[serde(default)]
    pub props: PropSet,
    #[serde(default)]
    pub inputs: Vec<Id>,
    #[serde(default)]
    pub slots: Vec<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub spec: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ProviderId>,
}

impl Step {
    pub fn is_placement(&self) -> bool {
        self.op == "place"
    }

    /// A step that only moves data: a placement or a `prep`.
    pub fn is_move(&self) -> bool {
        self.is_placement() || self.op == "prep"
    }

    pub fn key(&self) -> Id {
        offer_key(self)
    }

    pub fn slot_ids(&self) -> Vec<(String, Id)> {
        let key = self.key();
        self.slots.iter().map(|s| (s.clone(), slot_id(&key, s))).collect()
    }
}

/// A preset's name, or weights per axis of `scoring::AXES`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Scoring {
    Preset(String),
    Weights(BTreeMap<String, f64>),
}

impl Default for Scoring {
    fn default() -> Self {
        Scoring::Preset(scoring::DEFAULT.into())
    }
}

/// How many of a consumable a job takes: exactly `n`, or what the provider can spare in a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Count {
    Exact(u64),
    Range { min: u64, max: u64 },
}

impl Count {
    pub fn min(&self) -> u64 {
        match *self {
            Count::Exact(n) | Count::Range { min: n, .. } => n,
        }
    }

    pub fn max(&self) -> u64 {
        match *self {
            Count::Exact(n) | Count::Range { max: n, .. } => n,
        }
    }
}

/// What a job uses up while it runs: counts of named consumables, each a key of the shared
/// vocabulary marked `consumable` (`cpus`, `mem_mb`, `gpu`, ...). A name left out asks for none,
/// except the two every host has: `cpus` 1 and `mem_mb` 2048.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Resources(pub BTreeMap<String, Count>);

pub const CPUS: &str = "cpus";
pub const MEM_MB: &str = "mem_mb";
/// Consumables every host has: a provider that declares no count of one has no limit on it.
const BASE: [(&str, u64); 2] = [(CPUS, 1), (MEM_MB, 2048)];

impl Resources {
    pub fn of<'a>(counts: impl IntoIterator<Item = (&'a str, u64)>) -> Resources {
        Resources(counts.into_iter().map(|(k, v)| (k.to_string(), Count::Exact(v))).collect())
    }

    /// The count asked for `name`: its range's low end, or the base default.
    pub fn get(&self, name: &str) -> u64 {
        self.count(name).min()
    }

    pub fn count(&self, name: &str) -> Count {
        let base = BASE.iter().find(|(b, _)| *b == name).map_or(0, |b| b.1);
        self.0.get(name).copied().unwrap_or(Count::Exact(base))
    }

    /// These resources with exactly `cpus` cores, as a provider granted them.
    pub fn granted(&self, cpus: u64) -> Resources {
        let mut r = self.clone();
        r.0.insert(CPUS.into(), Count::Exact(cpus));
        r
    }

    pub fn cpus(&self) -> u32 {
        self.get(CPUS).try_into().unwrap_or(u32::MAX)
    }

    pub fn mem_mb(&self) -> u64 {
        self.get(MEM_MB)
    }

    /// Every name with a nonzero count, the base ones included.
    pub fn asked(&self) -> impl Iterator<Item = (&str, u64)> {
        let names: BTreeSet<&str> = self.0.keys().map(String::as_str).chain(BASE.iter().map(|b| b.0)).collect();
        names.into_iter().map(|n| (n, self.get(n))).filter(|(_, c)| *c > 0)
    }
}

/// The legs of a job's time, each bid and measured in seconds.
pub const STAGE: &str = "stage";
pub const EXEC: &str = "exec";
pub const RETURN: &str = "return";
pub const LEGS: [&str; 3] = [STAGE, EXEC, RETURN];
/// Share of the allocated cores a job uses: `requested / allocated`.
pub const UTILIZATION: &str = "utilization";
/// Bid values beside the legs: the seconds of the exec leg before the job runs (for room, a
/// scheduler or a result in flight), and the speed per core the rest was priced at.
pub const WAIT: &str = "wait";
pub const SPEED: &str = "speed";
/// An offer's `est` when it gives none: 40 minutes on one mizar core.
pub const DEFAULT_EST_S: f64 = 2400.0;

/// The bid axes an offer may weight, and the presets the market seeds.
pub mod scoring {
    pub const TIME: &str = "time";
    pub const UTILIZATION: &str = super::UTILIZATION;
    /// The spread of the provider's measured time around its bids, in doublings.
    pub const TIME_SPREAD: &str = "time.spread";
    pub const AXES: [&str; 3] = [TIME, UTILIZATION, TIME_SPREAD];
    pub const DEFAULT: &str = "balanced";
    /// Weights over time / utilization.
    pub const SEED: [(&str, &str, [f64; 2]); 3] = [
        ("balanced", "the default: time and half as much utilization", [1.0, 0.5]),
        ("fast", "time alone", [1.0, 0.0]),
        ("frugal", "utilization first, time at half weight", [0.5, 2.0]),
    ];
}

/// Seconds in `90`, `90s`, `40m`, `2h` or `1.5d`.
pub fn parse_duration(s: &str) -> Result<f64, String> {
    let s = s.trim();
    let (num, unit) = s.find(|c: char| c.is_ascii_alphabetic()).map_or((s, ""), |i| s.split_at(i));
    let n: f64 = num.trim().parse().map_err(|_| format!("duration {s:?}: give seconds or a number with s, m, h or d"))?;
    let unit = match unit {
        "" | "s" => 1.0,
        "m" => 60.0,
        "h" => 3600.0,
        "d" => 86400.0,
        u => return Err(format!("duration {s:?}: unknown unit {u:?}; use s, m, h or d")),
    };
    (n > 0.0).then_some(n * unit).ok_or_else(|| format!("duration {s:?} must be positive"))
}

fn default_est() -> f64 {
    DEFAULT_EST_S
}
fn default_window() -> u64 {
    500
}
fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn h(bytes: &[u8]) -> Id {
    hex::encode(&Sha256::digest(bytes)[..16])
}

/// The id of an instance: the hash of its declared property set. `PropSet` is ordered, so two
/// providers that declare the same set agree without talking.
pub fn instance_id(props: &PropSet) -> Id {
    h(&serde_json::to_vec(props).expect("a string map serializes"))
}

/// The hash of a step's canonical request content. The job payload is part of it.
pub fn offer_key(step: &Step) -> Id {
    let canon = (&step.op, &step.props, &step.inputs, &step.spec, &step.to);
    h(&serde_json::to_vec(&canon).expect("step serializes"))
}

/// `H(offer key, slot)`: lets a later offer consume one slot alone.
pub fn slot_id(offer_key: &str, slot: &str) -> Id {
    h(&serde_json::to_vec(&(offer_key, slot)).expect("strings serialize"))
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Why a decoded envelope gets no normal handling. Each maps to one reply.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    UnsupportedVersion,
    DoesNotUnderstand(String),
    BadArgs(String),
}

impl Envelope {
    pub fn new(from: &str, to: &str, msg: &Msg) -> Self {
        let (selector, args) = split(msg);
        Envelope { v: V, id: new_id(), from: from.into(), to: to.into(), selector, args, reply_to: None }
    }

    /// One line of the carrier. Refuses unknown keys.
    pub fn decode(line: &str) -> Result<Self, String> {
        serde_json::from_str(line).map_err(|e| e.to_string())
    }

    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("envelope serializes")
    }

    pub fn msg(&self) -> Result<Msg, Refusal> {
        if !self.supported() && !HANDSHAKE.contains(&self.selector.as_str()) {
            return Err(Refusal::UnsupportedVersion);
        }
        if !SELECTORS.contains(&self.selector.as_str()) {
            return Err(Refusal::DoesNotUnderstand(self.selector.clone()));
        }
        let tagged = serde_json::json!({ "selector": self.selector, "args": self.args });
        serde_json::from_value(tagged).map_err(|e| Refusal::BadArgs(e.to_string()))
    }

    pub fn supported(&self) -> bool {
        (SUPPORTED[0]..=SUPPORTED[1]).contains(&self.v)
    }

    /// A reply carries the `v` of the message it answers.
    pub fn reply(&self, msg: &Msg) -> Envelope {
        let (selector, args) = split(msg);
        Envelope {
            v: self.v,
            id: new_id(),
            from: self.to.clone(),
            to: self.from.clone(),
            selector,
            args,
            reply_to: Some(self.id.clone()),
        }
    }

    pub fn refusal_reply(&self, r: &Refusal) -> Envelope {
        let msg = match r {
            Refusal::UnsupportedVersion => Msg::Raise(RaiseArgs {
                name: raise::UNSUPPORTED_VERSION.into(),
                message: format!("v{} not in {:?}", self.v, SUPPORTED),
                supported: Some(SUPPORTED),
            }),
            Refusal::DoesNotUnderstand(s) => Msg::DoesNotUnderstand(DnuArgs { selector: s.clone() }),
            Refusal::BadArgs(e) => {
                Msg::Raise(RaiseArgs { name: raise::BAD_ARGS.into(), message: e.clone(), supported: None })
            }
        };
        let mut env = self.reply(&msg);
        if matches!(r, Refusal::UnsupportedVersion) {
            env.v = V;
        }
        env
    }
}

pub fn raise_msg(name: &str, message: impl Into<String>) -> Msg {
    Msg::Raise(RaiseArgs { name: name.into(), message: message.into(), supported: None })
}

fn split(msg: &Msg) -> (String, Value) {
    let mut v = serde_json::to_value(msg).expect("msg serializes");
    let selector = v["selector"].as_str().expect("tagged").to_string();
    (selector, v.get_mut("args").map(Value::take).unwrap_or(Value::Null))
}

/// One caller verb of the generated surfaces. `cli_only` verbs are absent from MCP and HTTP.
pub struct VerbSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub cli_only: bool,
    /// JSON schema of the verb's args.
    pub schema: &'static str,
}

const OFFER_SUMMARY: &str = "Post one job to the compute market; returns a promise id at once (poll `status`). The market picks the provider; a batch spreads on its own. \
For a simple job use `run`. \
`requires`: an absolute path on this node (file or folder; only the `outsource` command line knows the cwd) that appears in the work dir under its base name, or `{path?, type?, name?}`. \
A `type` is a property set (string to string, keys from `properties`) that is the material's identity in place of its stat or commit, so a provider that holds it fetches nothing; a type with no `path` names material already at a provider. \
A `.env` file in `requires` (YAML `container: docker://...`, or `container: <name>` of a .sif in `requires`) is the environment: the protocol runs inside it with apptainer. `image` names one without a file. Pass each git repo as its own path. \
`protocol`: one bash command run in the work dir; `$OUTSOURCE_CPUS` and the thread variables hold the cores granted. `produces`: paths relative to the work dir, copied back into the absolute path `dest`, or `{path, type}` kept at the provider. \
`est`: the job's runtime alone on one core of mizar, e.g. `90s`, `40m`, `2h`, `1.5d` (default `40m`). Estimate it from what you know; never run or time the job to find it. \
A job that runs and fails (non-zero exit, bad image) settles with its `error`; it is not re-run. \
Example: \
{\"requires\":[\"/data/iphop.env\",\"/data/counts.tsv\",{\"type\":{\"db\":\"uniref50\",\"release\":\"2024_01\"},\"name\":\"uniref50\"}],\"produces\":[\"out/fit.rds\"],\"protocol\":\"mkdir out && Rscript fit.R counts.tsv uniref50 out/fit.rds\",\"est\":\"6h\",\"resources\":{\"cpus\":{\"min\":4,\"max\":16},\"mem_mb\":32000},\"clearance\":1}. \
A download keeps a typed output at the provider: {\"requires\":[],\"produces\":[{\"path\":\"uniref50.dmnd\",\"type\":{\"db\":\"uniref50\",\"release\":\"2024_01\"}}],\"protocol\":\"wget -q https://example.org/uniref50.fa.gz && diamond makedb --in uniref50.fa.gz -d uniref50\",\"to\":\"sockeye\",\"clearance\":1,\"internet\":true}";

const OFFER_SCHEMA: &str = r#"{"type":"object","properties":{"requires":{"type":"array","items":{"oneOf":[{"type":"string"},{"type":"object","properties":{"path":{"type":"string"},"type":{"type":"object","additionalProperties":{"type":"string"}},"name":{"type":"string"}},"additionalProperties":false}]},"description":"Inputs: a path on the caller's node (file or folder, lands in the work dir under its base name), or {path?, type?, name?}. One may be a .env file."},"produces":{"type":"array","items":{"oneOf":[{"type":"string"},{"type":"object","properties":{"path":{"type":"string"},"type":{"type":"object","additionalProperties":{"type":"string"}}},"required":["path","type"],"additionalProperties":false}]},"description":"Paths relative to the work dir to copy back (a folder brings its files), or {path, type} to keep at the provider under that type."},"protocol":{"type":"string","description":"One bash command, run in the work dir."},"image":{"type":"string","description":"Container to run in, in place of a .env file: a ready image's name (see `properties`) or an address with a fixed version, e.g. python:3.12-slim or docker://quay.io/org/name:1.0."},"est":{"type":["string","number"],"description":"Runtime alone on one mizar core: seconds, or 90s, 40m, 2h, 1.5d. Default 40m. Estimate; never time the job first."},"resources":{"type":"object","additionalProperties":{"oneOf":[{"type":"integer"},{"type":"object","properties":{"min":{"type":"integer"},"max":{"type":"integer"}},"required":["min","max"],"additionalProperties":false}]},"description":"Counts of consumables (see `properties`): cpus, mem_mb, gpu, ...; default {cpus:1, mem_mb:2048}. mem_mb covers every process of the job together, and a cluster ends a job that passes it. cpus may be {min, max}: the provider grants what it can spare."},"clearance":{"type":"integer","description":"0 (default) any job, on Tony's own machines only; 1 research, including chasing ideas, may also use general research accelerators (altair, sockeye); 2 the lab's academic research, may also use DRAC HPCs (fir, nibi, trillium)."},"internet":{"type":"boolean","description":"The protocol itself downloads; image pulls need no flag. Default false."},"bottleneck":{"type":"array","items":{"enum":["cpu","memory","disk"]},"description":"What the job is bottlenecked by, which picks the machine speeds its runtime scales with. Default [cpu]. Name another only when it limits the job."},"scoring":{"type":["string","object"],"description":"A preset (balanced default, fast, frugal, or any in `properties`), or weights {time, utilization, time.spread}; lowest weighted cost wins."},"place":{"type":"object","additionalProperties":{"type":"string"},"description":"Provider properties a provider must have."},"omit":{"type":"array","items":{"type":"object","additionalProperties":{"type":"string"}},"description":"Property sets; a provider that has every property of any one is left out, e.g. [{\"name\":\"fir\"}]."},"to":{"type":"string","description":"Provider id: only it is asked to bid."},"dest":{"type":"string","description":"Absolute path of the directory the produces are copied into; required when any come back."}},"required":["requires","produces","protocol"],"additionalProperties":false}"#;

const RUN_SUMMARY: &str = "Run one command on whichever machine wins, as easily as over ssh: posts the job, waits up to 45 s, and returns its `exit` code, the end of its printed `output` and the `provider`. A longer job returns its promise id; poll `status`, whose `stats` hold the same `exit` and `log`. \
`files` land in the work dir under their base names, and `out` lists the paths to copy back into `dest`. Count on nothing being installed beyond a bare shell: name an `image` that holds the programs. \
The same command on unchanged files returns the stored result, marked `reused`, without running again. Use `offer` for typed materials, scoring or a choice of providers. Example: \
{\"command\":\"python fit.py data.csv > fit.json\",\"files\":[\"/home/me/fit.py\",\"/home/me/data.csv\"],\"image\":\"python:3.12-slim\",\"out\":[\"fit.json\"],\"dest\":\"/home/me/results\",\"est\":\"20m\",\"resources\":{\"cpus\":8}}";

const RUN_SCHEMA: &str = r#"{"type":"object","properties":{"command":{"type":"string","description":"One bash command, run in the work dir."},"files":{"type":"array","items":{"type":"string"},"description":"Inputs: absolute paths of files or folders on this node."},"image":{"type":"string","description":"Container to run in: a ready image's name (see `properties`) or an address with a fixed version, e.g. python:3.12-slim."},"out":{"type":"array","items":{"type":"string"},"description":"Paths relative to the work dir to copy back into dest."},"dest":{"type":"string","description":"Absolute path of the directory `out` is copied into; required with `out`."},"est":{"type":["string","number"],"description":"Runtime alone on one mizar core, e.g. 90s, 40m, 2h. Default 40m."},"resources":{"type":"object","description":"As in `offer`, e.g. {\"cpus\":8,\"mem_mb\":16000,\"gpu\":1}; default 1 cpu, 2048 MB."},"clearance":{"type":"integer","description":"As in `offer`: 0 (default) any job, 1 research, 2 the lab's academic research."},"internet":{"type":"boolean","description":"The command itself downloads. Default false."},"to":{"type":"string","description":"Provider id: only it is asked to bid."}},"required":["command"],"additionalProperties":false}"#;

const PREP_SUMMARY: &str = "Stage materials at one provider ahead of the jobs that need them: the data-transfer form of a directed offer, with no protocol. \
The provider fetches each material it lacks (rsync) and pulls a `.env` image into its cache; material it holds, or has in flight, costs nothing. Returns a promise id like `offer`. \
`requires` takes the same entries as `offer`. Example: \
{\"to\":\"sockeye\",\"clearance\":1,\"requires\":[\"/data/iphop.env\",\"/data/counts.tsv\",{\"type\":{\"db\":\"uniref50\",\"release\":\"2024_01\"}}]}";

const PREP_SCHEMA: &str = r#"{"type":"object","properties":{"requires":{"type":"array","items":{"oneOf":[{"type":"string"},{"type":"object","properties":{"path":{"type":"string"},"type":{"type":"object","additionalProperties":{"type":"string"}},"name":{"type":"string"}},"additionalProperties":false}]},"description":"Materials to stage, as in `offer`."},"to":{"type":"string","description":"Provider id that stages them."},"clearance":{"type":"integer","description":"As in `offer`; a provider above it is refused."}},"required":["requires","to"],"additionalProperties":false}"#;

const IMPORT_SUMMARY: &str = "Register material that already sits at a provider; it checks, where `prep` moves. Goes straight to that provider with no bid round. \
Each path (absolute, on the provider) must exist, else the call fails. A material with a `type` is held under that property set (keys and values are checked against `properties`), so later offers can require it by type; one without is held under its stat or commit identity. \
Returns the ids and the holder facts. Example: \
{\"to\":\"sockeye\",\"materials\":[{\"path\":\"/scratch/db/uniref50.dmnd\",\"type\":{\"db\":\"uniref50\",\"release\":\"2024_01\"}}]}";

const IMPORT_SCHEMA: &str = r#"{"type":"object","properties":{"to":{"type":"string","description":"Provider id that holds the paths."},"materials":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string"},"type":{"type":"object","additionalProperties":{"type":"string"}}},"required":["path"],"additionalProperties":false}}},"required":["to","materials"],"additionalProperties":false}"#;

const PROPERTY_ADD_SUMMARY: &str = "Add a key to the market's property vocabulary, or extend one; the vocabulary decides which `type` keys and values `offer`, `prep` and `import` accept. \
Check `properties` first: reuse a key before adding a near twin. `values` is the allowed list (omit it to accept any value); naming values on an existing key adds them to its list. Values are lower-cased. Example: \
{\"name\":\"organism\",\"description\":\"source organism of a reference set\",\"values\":[\"human\",\"mouse\"]}";

const PROPERTY_ADD_SCHEMA: &str = r#"{"type":"object","properties":{"name":{"type":"string","description":"The property key."},"description":{"type":"string","description":"What the key means, so the next agent reuses it."},"values":{"type":"array","items":{"type":"string"},"description":"Allowed values; omit to accept any."},"consumable":{"type":"boolean","description":"A consumable that offers count in resources (e.g. gpu), not a type property."}},"required":["name","description"],"additionalProperties":false}"#;

const PRESET_ADD_SUMMARY: &str = "Add a scoring preset that any offer can name in `scoring`, or replace one you added. Weights are over the axes time (log2 seconds), utilization (log2 odds) and time.spread (how far its measured times stray from its bids); lowest weighted cost wins. Check `properties` first for one that fits. Example: \
{\"name\":\"steady\",\"description\":\"jobs that must finish when their bid says\",\"weights\":{\"time\":1,\"time.spread\":2}}";

const PRESET_ADD_SCHEMA: &str = r#"{"type":"object","properties":{"name":{"type":"string"},"description":{"type":"string","description":"When to use it, so the next agent reuses it."},"weights":{"type":"object","additionalProperties":{"type":"number"},"description":"Weight per axis: time, utilization, time.spread."}},"required":["name","description","weights"],"additionalProperties":false}"#;

const IMAGE_ADD_SUMMARY: &str = "Name a ready image that any `run` or `offer` can use in `image`, or point a name at a new version. The container needs a full address with a fixed version that every provider can pull without a login. Check `properties` first for one that fits. Example: \
{\"name\":\"samtools\",\"description\":\"samtools 1.21 and htslib\",\"container\":\"docker://quay.io/biocontainers/samtools:1.21--h50ea8bc_0\"}";

const IMAGE_ADD_SCHEMA: &str = r#"{"type":"object","properties":{"name":{"type":"string"},"description":{"type":"string","description":"The programs in it and their versions, so the next agent reuses it."},"container":{"type":"string","description":"Its address, e.g. docker://quay.io/org/name:1.0."}},"required":["name","description","container"],"additionalProperties":false}"#;

const PROPERTIES_SUMMARY: &str = "List the property vocabulary for typed materials and outputs (each key with its description and, when it has one, its allowed values), the consumables `resources` counts, the scoring presets, and the ready images that `image` can name. Read it before typing a material or writing a container. Example reply: \
{\"properties\":{\"db\":{\"description\":\"reference database name\"},\"format\":{\"description\":\"file format\",\"values\":[\"fasta\",\"tsv\"]}},\"consumables\":[\"cpus\",\"gpu\",\"mem_mb\"],\"presets\":{\"balanced\":{\"description\":\"...\",\"weights\":{\"time\":1,\"utilization\":0.5}}},\"images\":{\"samtools\":{\"description\":\"...\",\"container\":\"docker://...\"}}}";

/// The single catalog the CLI, MCP and HTTP surfaces are generated from. Provider verbs are absent.
pub const CALLER_VERBS: &[VerbSpec] = &[
    VerbSpec {
        name: "run",
        summary: RUN_SUMMARY,
        cli_only: false,
        schema: RUN_SCHEMA,
    },
    VerbSpec {
        name: "offer",
        summary: OFFER_SUMMARY,
        cli_only: false,
        schema: OFFER_SCHEMA,
    },
    VerbSpec {
        name: "prep",
        summary: PREP_SUMMARY,
        cli_only: false,
        schema: PREP_SCHEMA,
    },
    VerbSpec {
        name: "import",
        summary: IMPORT_SUMMARY,
        cli_only: false,
        schema: IMPORT_SCHEMA,
    },
    VerbSpec {
        name: "property_add",
        summary: PROPERTY_ADD_SUMMARY,
        cli_only: false,
        schema: PROPERTY_ADD_SCHEMA,
    },
    VerbSpec {
        name: "preset_add",
        summary: PRESET_ADD_SUMMARY,
        cli_only: false,
        schema: PRESET_ADD_SCHEMA,
    },
    VerbSpec {
        name: "image_add",
        summary: IMAGE_ADD_SUMMARY,
        cli_only: false,
        schema: IMAGE_ADD_SCHEMA,
    },
    VerbSpec {
        name: "properties",
        summary: PROPERTIES_SUMMARY,
        cli_only: false,
        schema: r#"{"type":"object","properties":{},"additionalProperties":false}"#,
    },
    VerbSpec {
        name: "status",
        summary: "A promise's phase and caller; once settled, its facts, true sizes, `error` if the job ran and failed, and run stats (`stats`: max_rss_kb of the largest single process, not the total, cpu_s user+sys, wall_s of the protocol, and the legs stage_s, exec_s with any queue, return_s, the protocol's `exit` code and `log`, the end of what it printed; a field is absent when not measured, and a reused result has no exec_s).",
        cli_only: false,
        schema: r#"{"type":"object","properties":{"promise":{"type":"string"}},"required":["promise"],"additionalProperties":false}"#,
    },
    VerbSpec {
        name: "cancel",
        summary: "Withdraw before award; after award, stop the work and break the promise.",
        cli_only: false,
        schema: r#"{"type":"object","properties":{"promise":{"type":"string"}},"required":["promise"],"additionalProperties":false}"#,
    },
    VerbSpec {
        name: "dispose",
        summary: "Delete instances at their holder, with no bid round.",
        cli_only: false,
        schema: r#"{"type":"object","properties":{"ids":{"type":"array","items":{"type":"string"}},"holder":{"type":"string"}},"required":["ids"],"additionalProperties":false}"#,
    },
    VerbSpec {
        name: "review",
        summary: "Score a settled promise per axis; never fails the result.",
        cli_only: false,
        schema: r#"{"type":"object","properties":{"promise":{"type":"string"},"scores":{"type":"object","additionalProperties":{"type":"number"}}},"required":["promise","scores"],"additionalProperties":false}"#,
    },
    VerbSpec {
        name: "watch",
        summary: "Stream events for promise ids, or all promises when none are named.",
        cli_only: true,
        schema: r#"{"type":"object","properties":{"promises":{"type":"array","items":{"type":"string"}}},"additionalProperties":false}"#,
    },
];

#[cfg(test)]
mod tests;
