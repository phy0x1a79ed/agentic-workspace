//! One node's entry to the outsource market: runs bid rounds over the providers it reaches and keeps its own promises, across restarts when given a folder.
//! Undirected rounds close one at a time, so each bid sees the awards before it.

mod jobs;
mod score;
mod store;
#[cfg(test)]
mod tests;

use outsource_proto::{
    fold_type, raise, raise_msg, vocab, AwardArgs, BidArgs, Caller, DnuArgs, DisposeArgs, Envelope, Fact, Facts, Id, ImportArgs, Ingress, Msg, OfferArgs, OfferSet,
    Outcome, Phase, PresetAddArgs, PromiseId, PromiseRef, PromiseStatus, PropSet, PropertyAddArgs, ProviderId, ReviewArgs, RunStats, Scoring, SettleArgs,
    RoomArgs, StartedArgs, Step, TransferArgs, CPUS, EXEC, LEGS, DEFAULT_EST_S, MEM_MB, RETURN, SPEED, STAGE, UTILIZATION, WAIT,
};
use score::{err_key, Ledger};
use tokio::time::Instant;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use outsource_proto::vocab::Vocab;
use tokio::time::Duration;

pub type LinkId = u64;
type Values = BTreeMap<String, f64>;

const UNAVAILABLE: &str = "unavailable";
/// A directed offer waits this long for its one provider, which may sit behind a slow link.
const DIRECTED_WINDOW_MS: u64 = 300_000;
/// A caller's offers this close together form one batch, whose spread over providers teaches
/// their relative speed.
const BATCH_GAP: Duration = Duration::from_secs(600);
/// An ended promise is forgotten after as long as its provider keeps it.
const PRUNE_AFTER_MS: u64 = 7 * 86_400_000;

/// Wall-clock milliseconds, which mean the same after a restart.
fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn window_ms(set: &OfferSet) -> u64 {
    if set.to.is_some() { set.window_ms.max(DIRECTED_WINDOW_MS) } else { set.window_ms }
}

/// Cheap handle to one market. Carriers attach links and feed it envelopes.
#[derive(Clone)]
pub struct Market {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    name: String,
    me: Weak<Mutex<Inner>>,
    next_link: LinkId,
    links: HashMap<LinkId, UnboundedSender<Envelope>>,
    providers: HashMap<ProviderId, Prov>,
    promises: HashMap<PromiseId, Promise>,
    /// The `at` fact of the latest settle or import that named each id.
    holders: HashMap<Id, Fact>,
    /// Where promises, holders and the ledger are kept, if they are.
    dir: Option<PathBuf>,
    /// No round opens yet: after a restart the providers have still to register.
    closed: bool,
    ledger: Ledger,
    vocab: Vocab,
    /// Undirected promises waiting for their round, in order, and the one whose round is open.
    line: VecDeque<PromiseId>,
    current: Option<PromiseId>,
    /// Promises whose every provider was busy with a scarce consumable, until an award ends.
    waiting: Vec<PromiseId>,
    watchers: Vec<Watch>,
    pending: HashMap<String, (LinkId, oneshot::Sender<Envelope>)>,
    /// Each caller session's open batch, named by its first promise, and when it last posted.
    batches: HashMap<String, (PromiseId, Instant)>,
}

struct Prov {
    link: Option<LinkId>,
    versions: [u32; 2],
    props: PropSet,
    routes: Vec<ProviderId>,
    facts: Facts,
    ingress: Option<Ingress>,
}

impl Prov {
    /// Whether a provider with these `routes` can push to this one: directly, or to the node
    /// that fronts it.
    fn reached_by(&self, pid: &str, routes: &[ProviderId]) -> bool {
        routes.iter().any(|r| r == pid || self.ingress.as_ref().is_some_and(|i| *r == i.node))
    }
}

fn holds(props: &PropSet, wanted: &PropSet) -> bool {
    wanted.iter().all(|(k, v)| props.get(k) == Some(v))
}

struct Watch {
    link: LinkId,
    to: String,
    promises: Vec<PromiseId>,
}

/// The skipped fields belong to a round, and a restart ends every round.
#[derive(Serialize, Deserialize)]
struct Promise {
    /// Its place in the order the promises were posted.
    seq: u64,
    /// None on a promise kept by a build that did not record it, as is `started_ms`.
    asked_ms: Option<u64>,
    /// When the provider that holds it now took its job up.
    started_ms: Option<u64>,
    ended_ms: Option<u64>,
    set: OfferSet,
    v: u32,
    caller: Option<Caller>,
    weights: Values,
    phase: Phase,
    #[serde(skip)]
    round: u32,
    #[serde(skip)]
    eligible: BTreeSet<ProviderId>,
    #[serde(skip)]
    bids: BTreeMap<ProviderId, Option<Values>>,
    /// Each provider that failed to stage this promise, with its reason, in order; no later round asks it.
    excluded: Vec<(ProviderId, String)>,
    /// Each provider the last round left out by its facts or versions, with the reason.
    #[serde(skip)]
    left_out: Vec<String>,
    award: Option<Award>,
    batch: Option<PromiseId>,
    /// The provider that held the award when the caller cancelled. It is told again each time it
    /// registers, because it may have been away.
    cancelled_at: Option<ProviderId>,
    /// The provider asked to take this award over from its holder, while it is asked.
    #[serde(skip)]
    moving: Option<ProviderId>,
}

/// The raw bid an award won with, and when it was awarded.
#[derive(Serialize, Deserialize)]
struct Award {
    bid: Values,
    at_ms: u64,
}

impl Promise {
    fn who(&self) -> String {
        self.caller.as_ref().map_or_else(|| "an unknown caller".into(), Caller::to_string)
    }
}

enum Answer {
    Status(PromiseStatus),
    Lost,
    Down,
}

fn answer(env: &Envelope) -> Answer {
    match env.msg() {
        Ok(Msg::Return(v)) => serde_json::from_value(v).map_or(Answer::Down, Answer::Status),
        Ok(Msg::Raise(r)) if r.name == raise::UNKNOWN_PROMISE => Answer::Lost,
        _ => Answer::Down,
    }
}

fn ok() -> Msg {
    Msg::Return(Value::Null)
}

/// A held promise's provider: awarded, or handed over and running.
fn holder(phase: &Phase) -> Option<&str> {
    match phase {
        Phase::Awarded { provider } | Phase::Started { provider } => Some(provider),
        _ => None,
    }
}

/// The property sets a step types its materials and outputs by.
fn types_of(step: &Step) -> Vec<PropSet> {
    let staged = step.spec["stage"].as_object().into_iter().flat_map(|m| m.values());
    let typed = step.spec["typed"].as_array().into_iter().flatten();
    staged.chain(typed).filter_map(|item| serde_json::from_value(item["type"].clone()).ok()).collect()
}

fn promises_dir(dir: &Path) -> PathBuf {
    dir.join("promises")
}

/// Points each step at the container file among its materials, known by the end of its name or of
/// its path at a holder: `.sif`, or `.oci` for an archive from `docker save`. A step's payload is
/// part of its slots' ids, so the steps that take its outputs follow.
fn contain(set: &mut OfferSet) -> Result<(), String> {
    let OfferSet { steps, start, .. } = set;
    for n in 0..steps.len() {
        let step = &mut steps[n];
        let archive = |name: &str, item: &Value| {
            let paths = start.iter().filter(|f| f.as_at().is_some_and(|(id, _)| item["id"] == id)).filter_map(Fact::path);
            std::iter::once(name).chain(paths).find_map(|p| if p.ends_with(".oci") { Some(true) } else { p.ends_with(".sif").then_some(false) })
        };
        let files: Vec<(String, bool)> =
            step.spec["stage"].as_object().into_iter().flatten().filter_map(|(name, item)| Some((name.clone(), archive(name, item)?))).collect();
        let env = &step.spec["env"];
        let named = env["container"].as_str().or(env["image"].as_str()).filter(|n| files.iter().all(|f| f.0 != *n));
        let all: Vec<&str> = files.iter().map(|f| f.0.as_str()).chain(named).collect();
        if all.len() > 1 {
            return Err(outsource_proto::two_containers(&all));
        }
        let Some((name, archive)) = files.first() else { continue };
        let before = step.slot_ids();
        step.spec["env"]["image"] = name.as_str().into();
        if *archive {
            step.spec["env"]["archive"] = true.into();
        }
        let after = step.slot_ids();
        for input in steps[n + 1..].iter_mut().flat_map(|s| &mut s.inputs) {
            if let Some(i) = before.iter().position(|(_, id)| id == input) {
                *input = after[i].1.clone();
            }
        }
    }
    Ok(())
}

fn holders_file(dir: &Path) -> PathBuf {
    dir.join("holders.json")
}

impl Market {
    pub fn new(name: &str) -> Market {
        let inner = Arc::new(Mutex::new(Inner {
            name: name.into(),
            me: Weak::new(),
            next_link: 0,
            links: HashMap::new(),
            providers: HashMap::new(),
            promises: HashMap::new(),
            holders: HashMap::new(),
            dir: None,
            closed: false,
            ledger: Ledger::default(),
            vocab: Vocab::seeded(),
            line: VecDeque::new(),
            current: None,
            waiting: Vec::new(),
            watchers: Vec::new(),
            pending: HashMap::new(),
            batches: HashMap::new(),
        }));
        inner.lock().unwrap().me = Arc::downgrade(&inner);
        Market { inner }
    }

    /// Keeps promises, holders and the track record in `dir` across restarts, and loads what is
    /// there. No round opens until `open`.
    pub fn keep(&self, dir: &Path) {
        let g = &mut *self.lock();
        g.ledger = Ledger::kept(dir.join("market.json"));
        g.holders = store::read(&holders_file(dir));
        g.promises = std::fs::read_dir(promises_dir(dir))
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|f| f.extension().is_some_and(|x| x == "json"))
            .filter_map(|f| match store::load(&f) {
                Ok(p) => Some((f.file_stem()?.to_str()?.to_string(), p)),
                // The file stays for a build that can read it.
                Err(e) => {
                    tracing::error!("{}: {e}; this promise is unknown here", f.display());
                    None
                }
            })
            .collect();
        let mut open: Vec<(u64, PromiseId)> = g.promises.iter().filter(|(_, p)| matches!(p.phase, Phase::Open)).map(|(id, p)| (p.seq, id.clone())).collect();
        open.sort();
        g.line = open.into_iter().map(|(_, id)| id).collect();
        g.dir = Some(dir.into());
        g.closed = true;
        g.prune();
    }

    /// Opens the rounds that `keep` held back, once the providers had time to register.
    pub fn open(&self) {
        let mut g = self.lock();
        g.closed = false;
        g.pump();
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap()
    }

    pub fn attach(&self, tx: UnboundedSender<Envelope>) -> LinkId {
        let mut g = self.lock();
        g.next_link += 1;
        let link = g.next_link;
        g.links.insert(link, tx);
        link
    }

    pub fn detach(&self, link: LinkId) {
        let g = &mut *self.lock();
        g.links.remove(&link);
        let gone: Vec<ProviderId> = g.providers.iter().filter(|(_, p)| p.link == Some(link)).map(|(id, _)| id.clone()).collect();
        for p in g.promises.values_mut().filter(|p| p.moving.as_ref().is_some_and(|m| gone.contains(m))) {
            p.moving = None;
        }
        for p in g.providers.values_mut().filter(|p| p.link == Some(link)) {
            p.link = None;
        }
        g.watchers.retain(|w| w.link != link);
        g.pending.retain(|_, (l, _)| *l != link);
        let open: Vec<PromiseId> = g.promises.iter().filter(|(_, p)| matches!(p.phase, Phase::Open)).map(|(id, _)| id.clone()).collect();
        for id in open {
            let down: Vec<ProviderId> = g.promises[&id].eligible.iter().filter(|e| g.providers.get(*e).is_none_or(|p| p.link.is_none())).cloned().collect();
            let p = g.promises.get_mut(&id).unwrap();
            let asked = p.eligible.len();
            p.eligible.retain(|e| p.bids.contains_key(e) || !down.contains(e));
            // A promise still in line asked nobody, so it has no round to close.
            if p.eligible.len() < asked {
                g.check_complete(&id);
            }
        }
        g.pump();
    }

    /// Serves a link to a node's providers: introduces this entry with its vocabulary first.
    pub async fn join(&self, tx: UnboundedSender<Envelope>, rx: UnboundedReceiver<Envelope>) {
        let hello = self.lock().vocab_envelope();
        let _ = tx.send(hello);
        self.serve(tx, rx).await
    }

    /// Attach, feed inbound envelopes until `rx` closes, then detach.
    pub async fn serve(&self, tx: UnboundedSender<Envelope>, mut rx: UnboundedReceiver<Envelope>) {
        let link = self.attach(tx);
        while let Some(env) = rx.recv().await {
            if env.reply_to.is_none() && matches!(env.selector.as_str(), "status" | "dispose" | "import" | "transfer") {
                let m = self.clone();
                tokio::spawn(async move { m.inbound(link, env).await });
            } else {
                self.inbound(link, env).await;
            }
        }
        self.detach(link);
    }

    pub async fn inbound(&self, link: LinkId, env: Envelope) {
        if let Some(rid) = &env.reply_to {
            if let Some((_, tx)) = self.lock().pending.remove(rid) {
                let _ = tx.send(env);
            }
            return;
        }
        let msg = match env.msg() {
            Ok(m) => m,
            Err(r) => {
                let mut g = self.lock();
                let r = if g.register_foreign(link, &env) { outsource_proto::Refusal::UnsupportedVersion } else { r };
                return g.send(link, env.refusal_reply(&r));
            }
        };
        let reply = match &msg {
            Msg::Status(r) => Some(self.status(r).await),
            Msg::Dispose(a) => Some(self.dispose(a).await),
            Msg::Import(a) => Some(self.import(a).await),
            Msg::Transfer(a) => Some(self.transfer(&env.from, a).await),
            _ => self.lock().handle(link, &env, msg.clone()),
        };
        if let Some(r) = reply {
            self.lock().send(link, env.reply(&r));
        }
        if let Msg::Register(a) = msg {
            let open = {
                let g = self.lock();
                g.resend_cancels(&a.provider);
                g.open_awards(&a.provider)
            };
            for id in open {
                let m = self.clone();
                tokio::spawn(async move { m.probe(&id).await });
            }
        }
    }

    /// Ask the awarded provider about a promise and apply its answer. Returns the provider's `life`.
    async fn probe(&self, id: &str) -> Option<Value> {
        let (provider, rx) = self.lock().ask_status(id)?;
        let ans = match rx {
            Some(rx) => rx.await.map_or(Answer::Down, |e| answer(&e)),
            None => Answer::Down,
        };
        let mut g = self.lock();
        match ans {
            Answer::Status(ps) => {
                g.apply_status(id, &provider, &ps.phase);
                g.pump();
                ps.life
            }
            Answer::Lost => {
                g.take_back(id, &provider);
                g.pump();
                None
            }
            Answer::Down => Some(json!(UNAVAILABLE)),
        }
    }

    async fn status(&self, r: &PromiseRef) -> Msg {
        if !self.lock().promises.contains_key(&r.promise) {
            return unknown(&r.promise);
        }
        let life = self.probe(&r.promise).await;
        let g = self.lock();
        let p = &g.promises[&r.promise];
        Msg::Return(serde_json::to_value(PromiseStatus { promise: r.promise.clone(), phase: p.phase.clone(), life, caller: p.caller.clone() }).unwrap())
    }

    async fn dispose(&self, a: &DisposeArgs) -> Msg {
        let asks = {
            let mut g = self.lock();
            let mut groups: BTreeMap<ProviderId, Vec<Id>> = BTreeMap::new();
            for id in &a.ids {
                if let Some(h) = a.holder.clone().or_else(|| g.holders.get(id).and_then(|f| Some(f.as_at()?.1.to_string()))) {
                    groups.entry(h).or_default().push(id.clone());
                }
            }
            groups
                .into_iter()
                .map(|(h, ids)| {
                    let rx = g.ask_provider(&h, &Msg::Dispose(DisposeArgs { ids: ids.clone(), holder: None }), None);
                    (ids, rx)
                })
                .collect::<Vec<_>>()
        };
        let mut failure = None;
        for (ids, rx) in asks {
            let reply = match rx {
                Some(rx) => rx.await.ok().and_then(|e| e.msg().ok()),
                None => None,
            };
            match reply {
                Some(Msg::Return(_)) => {
                    let mut g = self.lock();
                    for id in ids {
                        g.holders.remove(&id);
                    }
                    g.save_holders();
                }
                Some(Msg::Raise(r)) => failure = Some(r.name),
                _ => failure = Some(UNAVAILABLE.to_string()),
            }
        }
        match failure {
            None => ok(),
            Some(name) => raise_msg(&name, "a holder did not dispose"),
        }
    }
}

impl Market {
    /// Sends the paths to the named provider and records the holder facts it returns.
    async fn import(&self, a: &ImportArgs) -> Msg {
        let mut a = a.clone();
        let rx = {
            let mut g = self.lock();
            for item in &mut a.materials {
                if let Some(ty) = item.ty.as_mut() {
                    *ty = fold_type(ty);
                    if let Err(e) = g.vocab.check(ty) {
                        return raise_msg(raise::BAD_ARGS, e);
                    }
                }
            }
            g.ask_provider(&a.to, &Msg::Import(a.clone()), None)
        };
        match rx {
            Some(rx) => match rx.await.ok().and_then(|e| e.msg().ok()) {
                Some(Msg::Return(v)) => {
                    let facts: Vec<Fact> = serde_json::from_value(v["facts"].clone()).unwrap_or_default();
                    let mut g = self.lock();
                    for f in facts {
                        if let Some((id, _)) = f.as_at() {
                            g.holders.insert(id.to_string(), f.clone());
                        }
                    }
                    g.save_holders();
                    Msg::Return(v)
                }
                Some(Msg::Raise(r)) => Msg::Raise(r),
                _ => raise_msg(UNAVAILABLE, format!("{} did not answer", a.to)),
            },
            None => raise_msg(UNAVAILABLE, format!("no link to {}", a.to)),
        }
    }
}

impl Market {
    /// Asks the end of a transfer that did not ask to run it, over its own route to the asker.
    async fn transfer(&self, asker: &str, a: &TransferArgs) -> Msg {
        let other = match asker {
            x if x == a.from => &a.to,
            x if x == a.to => &a.from,
            _ => return raise_msg(raise::BAD_ARGS, format!("{asker} is neither end of the transfer")),
        };
        let rx = self.lock().ask_provider(other, &Msg::Transfer(a.clone()), None);
        match rx {
            Some(rx) => match rx.await.ok().and_then(|e| e.msg().ok()) {
                Some(reply @ (Msg::Return(_) | Msg::Raise(_))) => reply,
                _ => raise_msg(UNAVAILABLE, format!("{other} did not answer")),
            },
            None => raise_msg(UNAVAILABLE, format!("no link to {other}")),
        }
    }
}

fn unknown(id: &str) -> Msg {
    raise_msg(raise::UNKNOWN_PROMISE, id)
}

impl Inner {
    fn send(&self, link: LinkId, env: Envelope) {
        if let Some(tx) = self.links.get(&link) {
            let _ = tx.send(env);
        }
    }

    fn vocab_envelope(&self) -> Envelope {
        let mut env = Envelope::new(&self.name, "providers", &Msg::Vocab(self.vocab.args()));
        env.v = outsource_proto::HELLO_V;
        env
    }

    fn share_vocab(&self) {
        let links: BTreeSet<LinkId> = self.providers.values().filter_map(|p| p.link).collect();
        for link in links {
            self.send(link, self.vocab_envelope());
        }
    }

    fn provider_link(&self, pid: &str) -> Option<LinkId> {
        self.providers.get(pid)?.link
    }

    fn to_provider(&self, pid: &str, v: Option<u32>, msg: &Msg) -> bool {
        let Some(link) = self.provider_link(pid) else { return false };
        let mut env = Envelope::new(&self.name, pid, msg);
        if let Some(v) = v {
            env.v = v;
        }
        self.send(link, env);
        true
    }

    fn ask_provider(&mut self, pid: &str, msg: &Msg, v: Option<u32>) -> Option<oneshot::Receiver<Envelope>> {
        let link = self.provider_link(pid)?;
        let mut env = Envelope::new(&self.name, pid, msg);
        if let Some(v) = v {
            env.v = v;
        }
        let (tx, rx) = oneshot::channel();
        self.pending.insert(env.id.clone(), (link, tx));
        self.send(link, env);
        Some(rx)
    }

    fn ask_status(&mut self, id: &str) -> Option<(ProviderId, Option<oneshot::Receiver<Envelope>>)> {
        let p = self.promises.get(id)?;
        let (Phase::Awarded { provider } | Phase::Started { provider }) = &p.phase else { return None };
        let (provider, v) = (provider.clone(), p.v);
        let rx = self.ask_provider(&provider, &Msg::Status(PromiseRef { promise: id.into() }), Some(v));
        Some((provider, rx))
    }

    fn resend_cancels(&self, pid: &str) {
        for (id, p) in self.promises.iter().filter(|(_, p)| p.cancelled_at.as_deref() == Some(pid)) {
            self.to_provider(pid, Some(p.v), &Msg::Cancel(PromiseRef { promise: id.clone() }));
        }
    }

    fn open_awards(&self, pid: &str) -> Vec<PromiseId> {
        let held = |p: &Promise| matches!(&p.phase, Phase::Awarded { provider } | Phase::Started { provider } if provider == pid);
        self.promises.iter().filter(|(_, p)| held(p)).map(|(id, _)| id.clone()).collect()
    }

    fn handle(&mut self, link: LinkId, env: &Envelope, msg: Msg) -> Option<Msg> {
        let reply = self.handle_msg(link, env, msg);
        self.pump();
        reply
    }

    fn handle_msg(&mut self, link: LinkId, env: &Envelope, msg: Msg) -> Option<Msg> {
        Some(match msg {
            Msg::Register(a) => {
                let prov = Prov { link: Some(link), versions: a.versions, props: a.props, routes: a.routes, facts: a.facts, ingress: a.ingress };
                self.providers.insert(a.provider, prov);
                ok()
            }
            Msg::Offer(a) => self.offer(env.v, a),
            Msg::PropertyAdd(PropertyAddArgs { name, description, values, consumable }) => match self.vocab.add(&name, &description, values.as_deref(), consumable) {
                Ok(()) => {
                    self.share_vocab();
                    ok()
                }
                Err(e) => raise_msg(raise::BAD_ARGS, e),
            },
            Msg::PresetAdd(PresetAddArgs { name, description, weights }) => match self.vocab.add_preset(&name, &description, weights) {
                Ok(()) => {
                    self.share_vocab();
                    ok()
                }
                Err(e) => raise_msg(raise::BAD_ARGS, e),
            },
            Msg::Vocab(a) => {
                if self.vocab.merge(&a).unwrap_or(true) {
                    self.share_vocab();
                }
                return None;
            }
            Msg::Properties(_) => Msg::Return(self.vocab.list()),
            Msg::Cancel(r) => self.cancel(&r.promise),
            Msg::Review(a) => self.review(a),
            Msg::Watch(a) => {
                // A promise that already ended has its last event now.
                let (ended, open): (Vec<_>, Vec<_>) = a.promises.iter().cloned().partition(|id| self.promises.get(id).is_some_and(|p| p.phase.is_final()));
                for id in &ended {
                    self.send(link, Envelope::new(&self.name, &env.from, &Msg::Event(self.event(id))));
                }
                if ended.is_empty() || !open.is_empty() {
                    self.watchers.push(Watch { link, to: env.from.clone(), promises: open });
                }
                ok()
            }
            Msg::Bid(a) => self.bid(a),
            Msg::Room(a) => {
                self.room(a);
                return None;
            }
            Msg::Started(StartedArgs { promise, provider }) => self.started(&promise, &provider),
            Msg::Settle(SettleArgs { promise, provider, outcome }) => {
                if self.promises.contains_key(&promise) {
                    self.settle(&promise, &provider, outcome);
                    ok()
                } else {
                    unknown(&promise)
                }
            }
            Msg::Return(_) | Msg::Raise(_) | Msg::DoesNotUnderstand(_) => return None,
            Msg::Status(_) | Msg::Dispose(_) | Msg::Import(_) | Msg::Transfer(_) | Msg::Award(_) | Msg::Event(_) | Msg::Release(_) => {
                Msg::DoesNotUnderstand(DnuArgs { selector: env.selector.clone() })
            }
        })
    }

    /// A register this build cannot read, from a party on another contract, still records its
    /// id and versions, so rounds name it as left out instead of never seeing it.
    fn register_foreign(&mut self, link: LinkId, env: &Envelope) -> bool {
        #[derive(serde::Deserialize)]
        struct Minimal {
            provider: ProviderId,
            versions: [u32; 2],
        }
        if env.selector != "register" || env.supported() {
            return false;
        }
        let Ok(Minimal { provider, versions }) = serde_json::from_value(env.args.clone()) else { return false };
        let prov = Prov { link: Some(link), versions, props: PropSet::new(), routes: vec![], facts: Facts::default(), ingress: None };
        self.providers.insert(provider, prov);
        true
    }

    fn event(&self, id: &str) -> PromiseStatus {
        let p = &self.promises[id];
        PromiseStatus { promise: id.into(), phase: p.phase.clone(), life: None, caller: p.caller.clone() }
    }

    /// Keeps a promise's new phase, then tells the watchers.
    fn publish(&self, id: &str) {
        let p = &self.promises[id];
        if let Some(dir) = &self.dir {
            store::write(&promises_dir(dir).join(format!("{id}.json")), p);
        }
        let status = self.event(id);
        for w in self.watchers.iter().filter(|w| w.promises.is_empty() || w.promises.iter().any(|p| p == id)) {
            self.send(w.link, Envelope::new(&self.name, &w.to, &Msg::Event(status.clone())));
        }
    }

    fn save_holders(&self) {
        if let Some(dir) = &self.dir {
            store::write(&holders_file(dir), &self.holders);
        }
    }

    /// Forgets each promise that ended long ago, and the results in its work dirs: its provider
    /// deleted those, unless the job had a typed output.
    fn prune(&mut self) {
        let Some(dir) = &self.dir else { return };
        let cutoff = now_ms().saturating_sub(PRUNE_AFTER_MS);
        let old: Vec<PromiseId> = self.promises.iter().filter(|(_, p)| p.ended_ms.is_some_and(|e| e < cutoff)).map(|(id, _)| id.clone()).collect();
        for id in &old {
            if let Err(e) = std::fs::remove_file(promises_dir(dir).join(format!("{id}.json"))) {
                tracing::warn!("forgetting {id}: {e}");
            }
            let p = self.promises.remove(id).expect("listed");
            let typed = p.set.steps.iter().any(|s| s.spec["typed"].as_array().is_some_and(|t| !t.is_empty()));
            if let (Phase::Settled { facts, .. }, false) = (&p.phase, typed) {
                let in_work_dir = |f: &Fact| f.o.get("path").is_some_and(|at| at.contains(id.as_str()));
                self.holders.retain(|_, f| !(in_work_dir(f) && facts.contains(f)));
            }
        }
        if !old.is_empty() {
            self.save_holders();
        }
    }

    /// The one place a promise changes phase. An award that ends frees its consumables, so the
    /// promises waiting on them go back in line; a round that ends frees the line.
    fn set_phase(&mut self, id: &str, phase: Phase) {
        let p = self.promises.get_mut(id).unwrap();
        let old = std::mem::replace(&mut p.phase, phase);
        p.ended_ms = p.phase.is_final().then(now_ms);
        match p.phase {
            Phase::Started { .. } => p.started_ms = Some(now_ms()),
            Phase::Open | Phase::Awarded { .. } => p.started_ms = None,
            _ => {}
        }
        if holder(&old).is_some() && holder(&p.phase).is_none() {
            self.line.extend(self.waiting.drain(..));
        }
        if !matches!(self.promises[id].phase, Phase::Open) && self.current.as_deref() == Some(id) {
            self.current = None;
        }
        self.publish(id);
        if self.promises[id].phase.is_final() {
            self.watchers.retain_mut(|w| {
                let all = w.promises.is_empty();
                w.promises.retain(|p| p != id);
                all || !w.promises.is_empty()
            });
            if let Some(b) = self.promises[id].batch.clone() {
                self.learn_batch(&b);
            }
            self.prune();
        }
    }

    /// Once every promise of batch `b` is final, learns relative speed from the ones that ran
    /// cleanly, per bottleneck, and forgets the batch. A job at the default estimate says nothing
    /// about speed, nor does one that kept less than half a core busy: it waited on something else.
    fn learn_batch(&mut self, b: &str) {
        let members: Vec<&Promise> = self.promises.values().filter(|p| p.batch.as_deref() == Some(b)).collect();
        if members.iter().any(|p| !p.phase.is_final()) {
            return;
        }
        let mut by_axes: BTreeMap<Vec<outsource_proto::Axis>, Vec<score::Ran>> = BTreeMap::new();
        for p in &members {
            let Phase::Settled { provider, stats: Some(RunStats { cpu_s: Some(cpu_s), wall_s: Some(wall_s), .. }), error: None, .. } = &p.phase else { continue };
            if p.set.est_s == DEFAULT_EST_S || *cpu_s < wall_s / 2.0 {
                continue;
            }
            let Some(speed) = p.award.as_ref().and_then(|a| a.bid.get(SPEED)) else { continue };
            by_axes.entry(p.set.axes()).or_default().push(score::Ran { provider, est: p.set.est_s, cpu_s: *cpu_s, speed: *speed });
        }
        let mut learned = false;
        for (axes, ran) in &by_axes {
            learned |= self.ledger.learn_batch(axes, ran);
        }
        if learned {
            self.ledger.save();
        }
        for p in self.promises.values_mut().filter(|p| p.batch.as_deref() == Some(b)) {
            p.batch = None;
        }
    }

    fn fail(&mut self, id: &str, name: &str, message: &str) {
        self.set_phase(id, Phase::Failed { name: name.into(), message: message.into() });
    }

    /// Fails with `StagingFailed` when an award broke before its job started, else `NoBids`,
    /// naming first the changes that would each let a provider take the job, then each provider the
    /// round left out and each award that broke.
    fn no_bids(&mut self, id: &str, why: &str) {
        let p = &self.promises[id];
        let earlier: Vec<String> = p.excluded.iter().map(|(p, m)| format!("{p} could not stage: {m}")).collect();
        let mut message = why.to_string();
        let fixes = self.fixes(p);
        if !fixes.is_empty() {
            message += &format!(". To fix: {}", fixes.join("; or "));
        }
        if !p.left_out.is_empty() {
            message += &format!(" ({})", p.left_out.join("; "));
        }
        if !earlier.is_empty() {
            message += &format!("; earlier: {}", earlier.join("; "));
        }
        let name = if earlier.is_empty() { raise::NO_BIDS } else { raise::STAGING_FAILED };
        self.fail(id, name, &message);
    }

    /// Each single change that would let some provider take `p`, with who could then.
    fn fixes(&self, p: &Promise) -> Vec<String> {
        let mut by_change: BTreeMap<(u32, String), Vec<&str>> = BTreeMap::new();
        for (pid, pr) in self.asked(p) {
            let speaks = (pr.versions[0]..=pr.versions[1]).contains(&p.v);
            if let (true, Some(Err(_)), Some(change)) = (speaks, self.may_bid(pid, pr, p), pr.facts.fix(&p.set)) {
                by_change.entry(change).or_default().push(pid);
            }
        }
        by_change.into_iter().map(|((_, change), who)| format!("{change}, and {} can take it", who.join(" or "))).collect()
    }

    /// The providers here now that `p` is addressed to.
    fn asked<'a>(&'a self, p: &'a Promise) -> impl Iterator<Item = (&'a ProviderId, &'a Prov)> {
        self.providers.iter().filter(|(pid, pr)| pr.link.is_some() && p.set.to.as_ref().is_none_or(|to| to == *pid))
    }

    /// The weights an offer's scoring names.
    fn weights(&self, scoring: &Scoring) -> Result<Values, String> {
        match scoring {
            Scoring::Weights(w) => vocab::check_weights(w).map(|()| w.clone()),
            Scoring::Preset(name) => self.vocab.preset(name).ok_or_else(|| {
                let known = self.vocab.list()["presets"].as_object().map(|m| m.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
                format!("unknown scoring preset {name:?}; known: {known}; add one with `preset_add`")
            }),
        }
    }

    fn offer(&mut self, v: u32, a: OfferArgs) -> Msg {
        let weights = match self.weights(&a.set.scoring) {
            Ok(w) => w,
            Err(e) => return raise_msg(raise::BAD_ARGS, e),
        };
        if !(a.set.est_s.is_finite() && a.set.est_s > 0.0) {
            return raise_msg(raise::BAD_ARGS, "est must be a positive duration");
        }
        if let Some((name, c)) = a.set.resources.0.iter().find(|(_, c)| c.min() > c.max() || (c.min() == 0 && c.max() > 0)) {
            return raise_msg(raise::BAD_ARGS, format!("resources {name}: {{min: {}, max: {}}} needs 1 <= min <= max", c.min(), c.max()));
        }
        if a.set.steps.is_empty() {
            return raise_msg(raise::BAD_ARGS, "offer has no steps");
        }
        if let Some(e) = a.set.steps.iter().flat_map(types_of).find_map(|ty| self.vocab.check(&ty).err()) {
            return raise_msg(raise::BAD_ARGS, e);
        }
        if let Err(e) = self.vocab.check_resources(&a.set.resources) {
            return raise_msg(raise::BAD_ARGS, e);
        }
        let id = outsource_proto::new_id();
        let mut set = a.set;
        // A material named by id alone is found at its holder: copy the holder's fact into `start`.
        for input in set.steps.iter().filter(|s| !s.is_placement()).flat_map(|s| &s.inputs) {
            if let Some(f) = self.holders.get(input).filter(|f| !set.start.contains(f)) {
                set.start.push(f.clone());
            }
        }
        if let Err(e) = contain(&mut set) {
            return raise_msg(raise::BAD_ARGS, e);
        }
        let batch = a.caller.as_ref().and_then(|c| c.session.clone()).map(|session| {
            let now = Instant::now();
            self.batches.retain(|_, (_, last)| now.duration_since(*last) <= BATCH_GAP);
            let (batch, last) = self.batches.entry(session).or_insert_with(|| (id.clone(), now));
            *last = now;
            batch.clone()
        });
        let seq = self.promises.values().map(|p| p.seq).max().map_or(0, |s| s + 1);
        self.promises.insert(
            id.clone(),
            Promise {
                seq,
                asked_ms: Some(now_ms()),
                started_ms: None,
                ended_ms: None,
                set,
                v,
                caller: a.caller,
                weights,
                phase: Phase::Open,
                round: 0,
                eligible: BTreeSet::new(),
                bids: BTreeMap::new(),
                excluded: vec![],
                left_out: vec![],
                award: None,
                batch,
                cancelled_at: None,
                moving: None,
            },
        );
        self.publish(&id);
        self.enqueue(&id);
        Msg::Return(json!({ "promise": id }))
    }

    /// A directed round asks one provider, which no other round's bids depend on, so it opens at
    /// once if any round may; every other round waits its turn in line.
    fn enqueue(&mut self, id: &str) {
        if self.promises[id].set.to.is_some() && !self.closed {
            self.start_round(id);
        } else {
            self.line.push_back(id.into());
        }
    }

    /// Opens the next rounds in line until one is waiting on bids.
    fn pump(&mut self) {
        while !self.closed && self.current.is_none() {
            let Some(id) = self.line.pop_front() else { return };
            if !self.promises.get(&id).is_some_and(|p| matches!(p.phase, Phase::Open)) {
                continue;
            }
            if self.start_round(&id) && self.promises[&id].set.to.is_none() {
                self.current = Some(id);
            }
        }
    }

    /// How many of each scarce consumable the awards held at `pid`, or moving there, use now.
    fn in_use(&self, pid: &str, name: &str) -> u64 {
        self.promises.values().filter(|p| holder(&p.phase) == Some(pid) || p.moving.as_deref() == Some(pid)).map(|p| p.set.resources.get(name)).sum()
    }

    /// Why `pid` cannot take `set` until an award there ends: a declared consumable it has fully
    /// in use. The base consumables are a per-job cap, never counted across jobs.
    fn busy(&self, pid: &str, facts: &Facts, set: &OfferSet) -> Option<String> {
        set.resources.asked().filter(|(n, _)| ![CPUS, MEM_MB].contains(n)).find_map(|(name, want)| {
            let (have, used) = (*facts.consumables.get(name)?, self.in_use(pid, name));
            (used + want > have).then(|| format!("busy: {used} of {have} {name} in use"))
        })
    }

    /// Whether `pid` may bid on `p`: `None` when the caller's filters or an earlier failure leave it
    /// out, else why its version, facts or busy consumables stop it.
    fn may_bid(&self, pid: &str, pr: &Prov, p: &Promise) -> Option<Result<(), String>> {
        let wanted = !p.excluded.iter().any(|(b, _)| b == pid)
            && p.set.place.as_ref().is_none_or(|pl| holds(&pr.props, pl))
            && !p.set.omit.iter().any(|o| holds(&pr.props, o));
        let ([lo, hi], v) = (pr.versions, p.v);
        wanted.then(|| {
            if !(lo..=hi).contains(&v) {
                return Err(format!("speaks v{lo}..v{hi}, the offer is v{v}"));
            }
            pr.facts.admits(&p.set)?;
            self.busy(pid, &pr.facts, &p.set).map_or(Ok(()), Err)
        })
    }

    /// Sends the offer to every provider that may bid. Returns whether the round waits on bids;
    /// a round with none fails, unless a provider is only busy, when it waits for an award to end.
    fn start_round(&mut self, id: &str) -> bool {
        let p = self.promises.get_mut(id).unwrap();
        p.round += 1;
        p.bids.clear();
        let (v, round) = (p.v, p.round);
        let window = window_ms(&p.set);
        let p = &self.promises[id];
        let (mut eligible, mut left_out) = (BTreeSet::new(), vec![]);
        for (pid, pr) in self.asked(p) {
            match self.may_bid(pid, pr, p) {
                None => {}
                Some(Ok(())) => {
                    eligible.insert(pid.clone());
                }
                Some(Err(why)) => left_out.push(format!("{pid}: {why}")),
            }
        }
        let busy = left_out.iter().any(|w| w.contains(": busy: "));
        let p = self.promises.get_mut(id).unwrap();
        (p.left_out, p.eligible) = (left_out, eligible.clone());
        if eligible.is_empty() {
            if busy {
                self.waiting.push(id.into());
            } else {
                self.no_bids(id, "no eligible provider");
            }
            return false;
        }
        let set = self.promises[id].set.clone();
        for pid in &eligible {
            let inbound = self.inbound(pid);
            self.to_provider(pid, Some(v), &Msg::Offer(OfferArgs { set: set.clone(), promise: Some(id.into()), inbound, caller: None }));
        }
        let (me, id) = (self.me.clone(), id.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(window)).await;
            if let Some(m) = me.upgrade() {
                let mut g = m.lock().unwrap();
                g.close_round(&id, round);
                g.pump();
            }
        });
        true
    }

    /// The providers that can push to `pid`.
    fn inbound(&self, pid: &str) -> Vec<ProviderId> {
        self.providers.iter().filter(|(q, pr)| *q != pid && self.providers[pid].reached_by(pid, &pr.routes)).map(|(q, _)| q.clone()).collect()
    }

    fn check_complete(&mut self, id: &str) {
        let p = &self.promises[id];
        if matches!(p.phase, Phase::Open) && p.eligible.iter().all(|e| p.bids.contains_key(e)) {
            let round = p.round;
            self.close_round(id, round);
        }
    }

    /// A bid's seconds and their spread in doublings: the staging and return legs corrected by
    /// the provider's bias, the run part of the exec leg by its learned slowdown.
    fn time(&self, pid: &str, set: &OfferSet, bid: &Values) -> (f64, f64) {
        let (mut time, mut spread_sum) = (0.0, 0.0);
        for leg in LEGS {
            let raw = bid.get(leg).copied().unwrap_or(0.0);
            let (t, spread) = if leg == EXEC {
                let wait = bid.get(WAIT).copied().unwrap_or(0.0).min(raw);
                ((raw - wait) * self.ledger.slowdown(pid, &set.axes()) + wait, 0.0)
            } else {
                self.ledger.correct(&err_key(pid, leg), raw)
            };
            time += t;
            spread_sum += t * spread;
        }
        (time, if time > 0.0 { spread_sum / time } else { 0.0 })
    }

    /// What a bid costs under `weights`: its corrected time and spread, and the bid's
    /// utilization.
    fn cost(&self, pid: &str, set: &OfferSet, weights: &Values, bid: &Values) -> f64 {
        let (time, spread) = self.time(pid, set, bid);
        let view = score::View {
            time,
            spread,
            utilization: bid.get(UTILIZATION).copied().unwrap_or(1.0),
        };
        score::cost(weights, &view)
    }

    fn close_round(&mut self, id: &str, round: u32) {
        let Some(p) = self.promises.get(id) else { return };
        if p.round != round || !matches!(p.phase, Phase::Open) {
            return;
        }
        let live: Vec<(ProviderId, Values, f64)> = p
            .bids
            .iter()
            .filter_map(|(pid, b)| Some((pid, b.as_ref()?)))
            .filter(|(pid, _)| self.provider_link(pid).is_some())
            .map(|(pid, raw)| (pid.clone(), raw.clone(), self.cost(pid, &p.set, &p.weights, raw)))
            .collect();
        if live.is_empty() {
            let silent: Vec<&str> = p.eligible.iter().filter(|e| !p.bids.contains_key(*e)).map(String::as_str).collect();
            let why = match (&p.set.to, silent.is_empty()) {
                (Some(to), false) => format!("{to} did not bid within {} s", window_ms(&p.set) / 1000),
                _ => "no bids".to_string(),
            };
            return self.no_bids(id, &why);
        }
        let costs: Vec<f64> = live.iter().map(|l| l.2).collect();
        let (winner, raw, cost) = live[score::pick(&costs)].clone();
        tracing::info!("{id} for {} awarded to {winner} at cost {cost:.2} out of {} bids", p.who(), live.len());
        let (set, v) = (p.set.clone(), p.v);
        let p = self.promises.get_mut(id).unwrap();
        p.award = Some(Award { bid: raw, at_ms: now_ms() });
        let phase = Phase::Awarded { provider: winner.clone() };
        for (pid, _, _) in live.iter().filter(|l| l.0 != winner) {
            let ev = PromiseStatus { promise: id.into(), phase: phase.clone(), life: None, caller: None };
            self.to_provider(pid, Some(v), &Msg::Event(ev));
        }
        self.set_phase(id, phase);
        self.to_provider(&winner, Some(v), &Msg::Award(AwardArgs { promise: id.into(), set }));
    }

    fn bid(&mut self, a: BidArgs) -> Msg {
        let Some(p) = self.promises.get_mut(&a.promise) else { return unknown(&a.promise) };
        if p.moving.as_deref() == Some(&a.provider) {
            self.consider_move(&a.promise, &a.provider, a.values);
            return ok();
        }
        let open = matches!(p.phase, Phase::Open);
        if !open {
            tracing::info!("late bid from {} on {}, round closed", a.provider, a.promise);
        } else {
            match (&a.values, &a.reason) {
                (Some(v), _) => tracing::info!("{} bids {:?} on {}", a.provider, v, a.promise),
                (None, r) => tracing::info!("{} declines {}: {}", a.provider, a.promise, r.as_deref().unwrap_or("-")),
            }
        }
        if open && p.eligible.contains(&a.provider) && !p.bids.contains_key(&a.provider) {
            if a.values.is_none() {
                p.left_out.push(format!("{}: {}", a.provider, a.reason.as_deref().unwrap_or("declined")));
            }
            p.bids.insert(a.provider, a.values);
            self.check_complete(&a.promise);
        }
        ok()
    }

    fn started(&mut self, id: &str, provider: &str) -> Msg {
        match self.promises.get(id).map(|p| &p.phase) {
            None => return unknown(id),
            Some(Phase::Awarded { provider: q }) if q == provider => {
                self.set_phase(id, Phase::Started { provider: provider.into() })
            }
            _ => {}
        }
        ok()
    }

    fn apply_status(&mut self, id: &str, provider: &str, phase: &Phase) {
        match phase {
            Phase::Settled { facts, sizes, listing, stats, error, .. } => {
                let outcome = Outcome::Kept { facts: facts.clone(), sizes: sizes.clone(), listing: listing.clone(), stats: stats.clone(), error: error.clone() };
                self.settle(id, provider, outcome)
            }
            // The reply to a `release` was lost: the award is free, and the provider did not fail it.
            Phase::Failed { name, .. } if name == raise::RELEASED => {
                self.take_back(id, provider)
            }
            Phase::Failed { message, .. } => self.settle(id, provider, Outcome::Broken { message: message.clone() }),
            Phase::Started { .. } => {
                self.started(id, provider);
            }
            _ => {}
        }
    }

    /// Applies a settle from the provider holding the live award; anything else is stale and
    /// ignored. A job handed over (`Started`) and reported back is the result, whatever its exit.
    /// One that broke after handover goes to a fresh round that may ask the same provider again. One that broke before handover never ran: that provider is left out of
    /// the later rounds of this promise only.
    fn settle(&mut self, id: &str, provider: &str, outcome: Outcome) {
        let p = &self.promises[id];
        let (Some(_), Some(bid)) = (holder(&p.phase).filter(|q| *q == provider), p.award.as_ref().map(|a| a.bid.clone())) else { return };
        let handed = matches!(p.phase, Phase::Started { .. });
        let who = p.who();
        match outcome {
            Outcome::Kept { facts, sizes, listing, stats, error } => {
                if let Some(run) = &stats {
                    self.learn(provider, &bid, run);
                    self.ledger.save();
                }
                for f in &facts {
                    if let Some((fid, _)) = f.as_at() {
                        self.holders.insert(fid.to_string(), f.clone());
                    }
                }
                self.save_holders();
                match &error {
                    Some(e) => tracing::info!("{id} for {who} settled at {provider} with error: {e}"),
                    None => tracing::info!("{id} for {who} settled at {provider}"),
                }
                self.set_phase(id, Phase::Settled { provider: provider.into(), facts, sizes, listing, stats, error });
            }
            Outcome::Broken { message } => {
                let p = self.promises.get_mut(id).unwrap();
                if handed {
                    tracing::info!("{provider} dropped {id} for {who} after handover, re-posting: {message}");
                } else {
                    tracing::info!("{provider} could not stage {id} for {who}, re-posting without it: {message}");
                    p.excluded.push((provider.into(), message));
                }
                self.repost(id);
            }
        }
    }

    /// Posts again an award that `provider` does not have, through no failure of its own.
    fn take_back(&mut self, id: &str, provider: &str) {
        if holder(&self.promises[id].phase) == Some(provider) {
            tracing::info!("{provider} does not have {id}, re-posting");
            self.repost(id);
        }
    }

    /// Takes an award back from its provider and gives the promise a fresh round.
    fn repost(&mut self, id: &str) {
        let p = self.promises.get_mut(id).unwrap();
        (p.award, p.moving) = (None, None);
        // Ends the last round, whose window may still be running.
        p.round += 1;
        p.eligible.clear();
        p.bids.clear();
        self.set_phase(id, Phase::Open);
        self.enqueue(id);
    }

    /// Learns the staging and return legs against the bid. The exec leg is learned per batch.
    fn learn(&mut self, provider: &str, bid: &Values, run: &RunStats) {
        for leg in [STAGE, RETURN] {
            if let (Some(measured), Some(b)) = (run.leg(leg), bid.get(leg)) {
                self.ledger.learn(err_key(provider, leg), measured, *b);
            }
        }
    }

    /// Offers the awards held at other providers to `a.provider`, which has room: longest held
    /// first, as many as fit the room together. A directed offer stays where it was sent.
    fn room(&mut self, a: RoomArgs) {
        let mut held: Vec<(u64, PromiseId)> = self
            .promises
            .iter()
            .filter(|(_, p)| matches!(&p.phase, Phase::Awarded { provider } if *provider != a.provider) && p.moving.is_none() && p.set.to.is_none())
            .filter_map(|(id, p)| Some((p.award.as_ref()?.at_ms, id.clone())))
            .collect();
        held.sort();
        let (mut cpus, mut mem) = (a.cpus, a.mem_mb);
        if !self.providers.contains_key(&a.provider) {
            return;
        }
        let inbound = self.inbound(&a.provider);
        for (_, id) in held {
            let (pr, p) = (&self.providers[&a.provider], &self.promises[&id]);
            // The provider grants all it has free within the range.
            let range = p.set.resources.count(CPUS);
            let (c, m) = (range.max().min(cpus).max(range.min()).max(1), p.set.resources.mem_mb());
            if c > cpus || m > mem || self.may_bid(&a.provider, pr, p) != Some(Ok(())) {
                continue;
            }
            (cpus, mem) = (cpus - c, mem - m);
            tracing::info!("{} has room; asking it to take over {id}", a.provider);
            let (set, v) = (p.set.clone(), p.v);
            self.promises.get_mut(&id).unwrap().moving = Some(a.provider.clone());
            self.to_provider(&a.provider, Some(v), &Msg::Offer(OfferArgs { set, promise: Some(id), inbound: inbound.clone(), caller: None }));
        }
    }

    /// A bid to take over a held award moves it when the bidder can start now and finishes
    /// sooner than the holder would. The holder gives it up only if it has not started it.
    fn consider_move(&mut self, id: &str, to: &str, bid: Option<Values>) {
        let p = &self.promises[id];
        let better = |holder: &str, bid: &Values, award: &Award| {
            let left = self.time(holder, &p.set, &award.bid).0 - now_ms().saturating_sub(award.at_ms) as f64 / 1000.0;
            bid.get(WAIT).copied().unwrap_or(0.0) < 1.0 && self.time(to, &p.set, bid).0 < left
        };
        let ask = match (&p.phase, bid, &p.award) {
            (Phase::Awarded { provider }, Some(bid), Some(award)) if better(provider, &bid, award) => Some((provider.clone(), bid, p.v)),
            _ => None,
        };
        let release = Msg::Release(PromiseRef { promise: id.into() });
        let Some((holder, bid, rx)) = ask.and_then(|(h, bid, v)| self.ask_provider(&h, &release, Some(v)).map(|rx| (h, bid, rx))) else {
            return self.not_moved(id, to);
        };
        let (me, id, to) = (self.me.clone(), id.to_string(), to.to_string());
        tokio::spawn(async move {
            let released = matches!(rx.await.ok().and_then(|e| e.msg().ok()), Some(Msg::Return(Value::Bool(true))));
            let Some(m) = me.upgrade() else { return };
            let mut g = m.lock().unwrap();
            match g.promises.get(&id).map(|p| &p.phase) {
                Some(Phase::Awarded { provider }) if released && *provider == holder => g.moved(&id, &to, bid),
                _ => g.not_moved(&id, &to),
            }
            g.pump();
        });
    }

    fn moved(&mut self, id: &str, to: &str, bid: Values) {
        tracing::info!("{id} moved to {to}, which has room");
        let p = self.promises.get_mut(id).unwrap();
        (p.moving, p.award) = (None, Some(Award { bid, at_ms: now_ms() }));
        let (set, v) = (p.set.clone(), p.v);
        self.set_phase(id, Phase::Awarded { provider: to.into() });
        self.to_provider(to, Some(v), &Msg::Award(AwardArgs { promise: id.into(), set }));
        // The old holder's consumables are free.
        self.line.extend(self.waiting.drain(..));
    }

    /// Tells the bidder its bid did not win, so it stops counting it.
    fn not_moved(&mut self, id: &str, to: &str) {
        let p = self.promises.get_mut(id).unwrap();
        p.moving = None;
        let (phase, v) = (p.phase.clone(), p.v);
        self.to_provider(to, Some(v), &Msg::Event(PromiseStatus { promise: id.into(), phase, life: None, caller: None }));
    }

    fn cancel(&mut self, id: &str) -> Msg {
        let Some(p) = self.promises.get_mut(id) else { return unknown(id) };
        if p.phase.is_final() {
            return ok();
        }
        let v = p.v;
        p.cancelled_at = holder(&p.phase).map(Into::into);
        let provider = p.cancelled_at.clone();
        self.fail(id, raise::CANCELLED, "cancelled by caller");
        if let Some(provider) = provider {
            self.to_provider(&provider, Some(v), &Msg::Cancel(PromiseRef { promise: id.into() }));
        }
        ok()
    }

    /// Records a caller's scores; an axis the bid stated also learns its bias.
    fn review(&mut self, a: ReviewArgs) -> Msg {
        let Some(p) = self.promises.get(&a.promise) else { return unknown(&a.promise) };
        let (Phase::Settled { provider, .. }, Some(award)) = (&p.phase, &p.award) else {
            return raise_msg("NotSettled", "review needs a settled promise");
        };
        let (provider, v) = (provider.clone(), p.v);
        let learned: Vec<(String, f64, f64)> = a.scores.iter().filter_map(|(axis, score)| Some((err_key(&provider, axis), *score, *award.bid.get(axis)?))).collect();
        for (key, score, bid) in learned {
            self.ledger.learn(key, score, bid);
        }
        self.ledger.save();
        self.to_provider(&provider, Some(v), &Msg::Review(a));
        ok()
    }
}
