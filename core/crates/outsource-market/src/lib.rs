//! One node's entry to the outsource market: runs bid rounds over the providers it reaches and keeps its own promises in memory.

mod picker;
#[cfg(test)]
mod tests;

use outsource_proto::{
    fold_type, raise, raise_msg, AwardArgs, BidArgs, DnuArgs, DisposeArgs, Envelope, Fact, Facts, Id, ImportArgs, Ingress, Msg, OfferArgs, OfferSet, Outcome,
    Phase, PromiseId, PromiseRef, PromiseStatus, PropSet, PropertyAddArgs, ProviderId, ReviewArgs, SettleArgs, StartedArgs,
    Step, TransferArgs, TIME_AXIS,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use outsource_proto::vocab::Vocab;
use tokio::time::{Duration, Instant};

pub type LinkId = u64;
type Values = BTreeMap<String, f64>;

const RATIO_CLAMP: (f64, f64) = (0.1, 10.0);
const UNAVAILABLE: &str = "unavailable";
/// A directed offer waits this long for its one provider, which may sit behind a slow link.
const DIRECTED_WINDOW_MS: u64 = 300_000;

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
    stats: HashMap<(ProviderId, String), Stats>,
    vocab: Vocab,
    watchers: Vec<Watch>,
    pending: HashMap<String, (LinkId, oneshot::Sender<Envelope>)>,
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

struct Promise {
    set: OfferSet,
    v: u32,
    contract: String,
    phase: Phase,
    round: u32,
    eligible: BTreeSet<ProviderId>,
    bids: BTreeMap<ProviderId, Option<Values>>,
    /// Each provider that broke this promise, with its reason, in order.
    broken_by: Vec<(ProviderId, String)>,
    /// Each provider the last round left out by its facts or versions, with the reason.
    left_out: Vec<String>,
    award: Option<AwardInfo>,
}

struct AwardInfo {
    at: Instant,
    bid: Values,
}

/// Track record of one provider on one contract.
#[derive(Default)]
struct Stats {
    kept: u32,
    broken: u32,
    err: BTreeMap<String, (f64, u32)>,
}

impl Stats {
    fn success(&self) -> f64 {
        (self.kept as f64 + 1.0) / ((self.kept + self.broken) as f64 + 2.0)
    }

    fn ratio(&self, axis: &str) -> f64 {
        self.err.get(axis).map_or(1.0, |(sum, n)| sum / *n as f64)
    }

    fn add_err(&mut self, axis: &str, measured: f64, bid: f64) {
        if bid > 0.0 {
            let e = self.err.entry(axis.to_string()).or_default();
            e.0 += (measured / bid).clamp(RATIO_CLAMP.0, RATIO_CLAMP.1);
            e.1 += 1;
        }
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

fn contract_of(set: &OfferSet) -> String {
    let step = set.steps.iter().find(|s| !s.is_placement()).or(set.steps.first()).expect("steps checked");
    step.props.get("contract").cloned().unwrap_or_else(|| step.op.clone())
}

/// The property sets a step types its materials and outputs by.
fn types_of(step: &Step) -> Vec<PropSet> {
    let staged = step.spec["stage"].as_object().into_iter().flat_map(|m| m.values());
    let typed = step.spec["typed"].as_array().into_iter().flatten();
    staged.chain(typed).filter_map(|item| serde_json::from_value(item["type"].clone()).ok()).collect()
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
            stats: HashMap::new(),
            vocab: Vocab::seeded(),
            watchers: Vec::new(),
            pending: HashMap::new(),
        }));
        inner.lock().unwrap().me = Arc::downgrade(&inner);
        Market { inner }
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
        for p in g.providers.values_mut().filter(|p| p.link == Some(link)) {
            p.link = None;
        }
        g.watchers.retain(|w| w.link != link);
        g.pending.retain(|_, (l, _)| *l != link);
        let open: Vec<PromiseId> = g.promises.iter().filter(|(_, p)| matches!(p.phase, Phase::Open)).map(|(id, _)| id.clone()).collect();
        for id in open {
            let down: Vec<ProviderId> = g.promises[&id].eligible.iter().filter(|e| g.providers.get(*e).is_none_or(|p| p.link.is_none())).cloned().collect();
            let p = g.promises.get_mut(&id).unwrap();
            for d in down {
                if !p.bids.contains_key(&d) {
                    p.eligible.remove(&d);
                }
            }
            g.check_complete(&id);
        }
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
            let open = self.lock().open_awards(&a.provider);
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
                ps.life
            }
            Answer::Lost => {
                g.settle(id, &provider, Outcome::Broken { message: "provider lost the promise".into() });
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
        let phase = g.promises[&r.promise].phase.clone();
        Msg::Return(serde_json::to_value(PromiseStatus { promise: r.promise.clone(), phase, life }).unwrap())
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

    fn open_awards(&self, pid: &str) -> Vec<PromiseId> {
        let held = |p: &Promise| matches!(&p.phase, Phase::Awarded { provider } | Phase::Started { provider } if provider == pid);
        self.promises.iter().filter(|(_, p)| held(p)).map(|(id, _)| id.clone()).collect()
    }

    fn handle(&mut self, link: LinkId, env: &Envelope, msg: Msg) -> Option<Msg> {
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
                self.watchers.push(Watch { link, to: env.from.clone(), promises: a.promises });
                ok()
            }
            Msg::Bid(a) => self.bid(a),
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
            Msg::Status(_) | Msg::Dispose(_) | Msg::Import(_) | Msg::Transfer(_) | Msg::Award(_) | Msg::Event(_) => {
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

    fn emit(&self, id: &str, life: Option<Value>) {
        let status = PromiseStatus { promise: id.into(), phase: self.promises[id].phase.clone(), life };
        for w in self.watchers.iter().filter(|w| w.promises.is_empty() || w.promises.iter().any(|p| p == id)) {
            self.send(w.link, Envelope::new(&self.name, &w.to, &Msg::Event(status.clone())));
        }
    }

    fn set_phase(&mut self, id: &str, phase: Phase) {
        self.promises.get_mut(id).unwrap().phase = phase;
        self.emit(id, None);
    }

    fn fail(&mut self, id: &str, name: &str, message: &str) {
        self.set_phase(id, Phase::Failed { name: name.into(), message: message.into() });
    }

    /// Fails with `NoBids`, naming each provider the round left out and each award that broke before.
    fn no_bids(&mut self, id: &str, why: &str) {
        let p = &self.promises[id];
        let earlier: Vec<String> = p.broken_by.iter().map(|(p, m)| format!("{p} broke: {m}")).collect();
        let mut message = why.to_string();
        if !p.left_out.is_empty() {
            message += &format!(" ({})", p.left_out.join("; "));
        }
        if !earlier.is_empty() {
            message += &format!("; earlier: {}", earlier.join("; "));
        }
        self.fail(id, raise::NO_BIDS, &message);
    }

    fn offer(&mut self, v: u32, a: OfferArgs) -> Msg {
        if !picker::PICKERS.contains(&a.set.picker.as_str()) {
            return raise_msg(raise::BAD_ARGS, format!("unknown picker {}", a.set.picker));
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
        let contract = contract_of(&set);
        self.promises.insert(
            id.clone(),
            Promise {
                set,
                v,
                contract,
                phase: Phase::Open,
                round: 0,
                eligible: BTreeSet::new(),
                bids: BTreeMap::new(),
                broken_by: vec![],
                left_out: vec![],
                award: None,
            },
        );
        self.emit(&id, None);
        self.start_round(&id);
        Msg::Return(json!({ "promise": id }))
    }

    fn start_round(&mut self, id: &str) {
        let p = self.promises.get_mut(id).unwrap();
        p.round += 1;
        p.bids.clear();
        let (v, round) = (p.v, p.round);
        let window = window_ms(&p.set);
        let p = &self.promises[id];
        // Providers the caller's filters keep, then those that speak the offer's version and whose
        // facts let them bid; the rest are left out with the reason they would have declined.
        let (mut eligible, mut left_out) = (BTreeSet::new(), vec![]);
        for (pid, pr) in &self.providers {
            let wanted = pr.link.is_some()
                && !p.broken_by.iter().any(|(b, _)| b == pid)
                && p.set.to.as_ref().is_none_or(|to| to == pid)
                && p.set.place.as_ref().is_none_or(|pl| holds(&pr.props, pl))
                && !p.set.omit.iter().any(|o| holds(&pr.props, o));
            let [lo, hi] = pr.versions;
            let admits = if (lo..=hi).contains(&v) { pr.facts.admits(&p.set) } else { Err(format!("speaks v{lo}..v{hi}, the offer is v{v}")) };
            match admits {
                _ if !wanted => {}
                Ok(()) => {
                    eligible.insert(pid.clone());
                }
                Err(why) => left_out.push(format!("{pid}: {why}")),
            }
        }
        self.promises.get_mut(id).unwrap().left_out = left_out;
        if eligible.is_empty() {
            return self.no_bids(id, "no eligible provider");
        }
        let set = self.promises[id].set.clone();
        for pid in &eligible {
            let inbound = self.providers.iter().filter(|(q, pr)| *q != pid && self.providers[pid].reached_by(pid, &pr.routes)).map(|(q, _)| q.clone()).collect();
            self.to_provider(pid, Some(v), &Msg::Offer(OfferArgs { set: set.clone(), promise: Some(id.into()), inbound }));
        }
        self.promises.get_mut(id).unwrap().eligible = eligible;
        let (me, id) = (self.me.clone(), id.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(window)).await;
            if let Some(m) = me.upgrade() {
                m.lock().unwrap().close_round(&id, round);
            }
        });
    }

    fn check_complete(&mut self, id: &str) {
        let p = &self.promises[id];
        if matches!(p.phase, Phase::Open) && p.eligible.iter().all(|e| p.bids.contains_key(e)) {
            let round = p.round;
            self.close_round(id, round);
        }
    }

    fn corrected(&self, pid: &str, contract: &str, bid: &Values) -> Values {
        let stats = self.stats.get(&(pid.to_string(), contract.to_string()));
        bid.iter()
            .map(|(axis, v)| {
                let mut v = v * stats.map_or(1.0, |s| s.ratio(axis));
                if axis == TIME_AXIS {
                    v /= stats.map_or(0.5, Stats::success);
                }
                (axis.clone(), v)
            })
            .collect()
    }

    fn close_round(&mut self, id: &str, round: u32) {
        let Some(p) = self.promises.get(id) else { return };
        if p.round != round || !matches!(p.phase, Phase::Open) {
            return;
        }
        let live: Vec<(ProviderId, Values, Values)> = p
            .bids
            .iter()
            .filter_map(|(pid, b)| Some((pid, b.as_ref()?)))
            .filter(|(pid, _)| self.provider_link(pid).is_some())
            .map(|(pid, raw)| (pid.clone(), raw.clone(), self.corrected(pid, &p.contract, raw)))
            .collect();
        if live.is_empty() {
            let silent: Vec<&str> = p.eligible.iter().filter(|e| !p.bids.contains_key(*e)).map(String::as_str).collect();
            let why = match (&p.set.to, silent.is_empty()) {
                (Some(to), false) => format!("{to} did not bid within {} s", window_ms(&p.set) / 1000),
                _ => "no bids".to_string(),
            };
            return self.no_bids(id, &why);
        }
        let scored: Vec<Values> = live.iter().map(|l| l.2.clone()).collect();
        let win = picker::pick(&p.set.picker, &p.set.axes, &scored);
        let (winner, raw, _) = live[win].clone();
        tracing::info!("{id} awarded to {winner} out of {} bids", live.len());
        let (set, v) = (p.set.clone(), p.v);
        self.promises.get_mut(id).unwrap().award = Some(AwardInfo { at: Instant::now(), bid: raw });
        let phase = Phase::Awarded { provider: winner.clone() };
        for (pid, _, _) in live.iter().filter(|l| l.0 != winner) {
            let ev = PromiseStatus { promise: id.into(), phase: phase.clone(), life: None };
            self.to_provider(pid, Some(v), &Msg::Event(ev));
        }
        self.to_provider(&winner, Some(v), &Msg::Award(AwardArgs { promise: id.into(), set }));
        self.set_phase(id, phase);
    }

    fn bid(&mut self, a: BidArgs) -> Msg {
        let Some(p) = self.promises.get_mut(&a.promise) else { return unknown(&a.promise) };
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
            Phase::Settled { facts, sizes, listing, stats, .. } => {
                let outcome = Outcome::Kept { facts: facts.clone(), sizes: sizes.clone(), listing: listing.clone(), stats: stats.clone() };
                self.settle(id, provider, outcome)
            }
            Phase::Failed { message, .. } => self.settle(id, provider, Outcome::Broken { message: message.clone() }),
            _ => {}
        }
    }

    /// Applies a settle from the provider holding the live award; anything else is stale and ignored.
    fn settle(&mut self, id: &str, provider: &str, outcome: Outcome) {
        let p = self.promises.get_mut(id).unwrap();
        let held = matches!(&p.phase, Phase::Awarded { provider: q } | Phase::Started { provider: q } if q == provider);
        let Some(award) = p.award.as_ref().filter(|_| held) else { return };
        let elapsed = award.at.elapsed().as_secs_f64();
        let time_bid = award.bid.get(TIME_AXIS).copied().unwrap_or(0.0);
        let stats = self.stats.entry((provider.to_string(), p.contract.clone())).or_default();
        match outcome {
            Outcome::Kept { facts, sizes, listing, stats: run } => {
                stats.kept += 1;
                stats.add_err(TIME_AXIS, elapsed, time_bid);
                for f in &facts {
                    if let Some((fid, _)) = f.as_at() {
                        self.holders.insert(fid.to_string(), f.clone());
                    }
                }
                self.set_phase(id, Phase::Settled { provider: provider.into(), facts, sizes, listing, stats: run });
            }
            Outcome::Broken { message } => {
                tracing::info!("{provider} broke {id}: {message}");
                stats.broken += 1;
                p.broken_by.push((provider.into(), message));
                p.award = None;
                self.set_phase(id, Phase::Open);
                self.start_round(id);
            }
        }
    }

    fn cancel(&mut self, id: &str) -> Msg {
        let Some(p) = self.promises.get(id) else { return unknown(id) };
        let v = p.v;
        match p.phase.clone() {
            Phase::Open => {}
            Phase::Awarded { provider } | Phase::Started { provider } => {
                self.to_provider(&provider, Some(v), &Msg::Cancel(PromiseRef { promise: id.into() }));
            }
            _ => return ok(),
        }
        self.fail(id, raise::CANCELLED, "cancelled by caller");
        ok()
    }

    fn review(&mut self, a: ReviewArgs) -> Msg {
        let Some(p) = self.promises.get(&a.promise) else { return unknown(&a.promise) };
        let (Phase::Settled { provider, .. }, Some(award)) = (&p.phase, &p.award) else {
            return raise_msg("NotSettled", "review needs a settled promise");
        };
        let (provider, v, key) = (provider.clone(), p.v, (provider.clone(), p.contract.clone()));
        let stats = self.stats.entry(key).or_default();
        for (axis, score) in a.scores.iter().filter(|(axis, _)| *axis != TIME_AXIS) {
            if let Some(bid) = award.bid.get(axis) {
                stats.add_err(axis, *score, *bid);
            }
        }
        self.to_provider(&provider, Some(v), &Msg::Review(a));
        ok()
    }
}
