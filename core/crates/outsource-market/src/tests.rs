use super::*;
use outsource_proto::{Axis, Hit, ImportItem, PropertiesArgs, RegisterArgs, RunStats, WatchArgs, SUPPORTED};
use std::collections::VecDeque;
use tokio::time::Instant;
use tokio::sync::mpsc::unbounded_channel;

struct Peer {
    m: Market,
    id: String,
    link: LinkId,
    rx: UnboundedReceiver<Envelope>,
    stash: VecDeque<Envelope>,
}

impl Peer {
    fn new(m: &Market, id: &str) -> Peer {
        let (tx, rx) = unbounded_channel();
        Peer { m: m.clone(), id: id.into(), link: m.attach(tx), rx, stash: VecDeque::new() }
    }

    async fn send(&self, msg: &Msg) {
        self.m.inbound(self.link, Envelope::new(&self.id, "market", msg)).await;
    }

    async fn ask_env(&mut self, e: Envelope) -> Msg {
        let id = e.id.clone();
        self.m.inbound(self.link, e).await;
        loop {
            let r = self.rx.try_recv().expect("reply");
            if r.reply_to.as_deref() == Some(&id) {
                return r.msg().unwrap();
            }
            self.stash.push_back(r);
        }
    }

    async fn ask(&mut self, msg: Msg) -> Msg {
        let e = Envelope::new(&self.id, "market", &msg);
        self.ask_env(e).await
    }

    async fn reg(&mut self, versions: [u32; 2], props: &[(&str, &str)]) {
        let args = RegisterArgs {
            provider: self.id.clone(),
            versions,
            props: outsource_proto::props(props.iter().copied()),
            routes: vec![],
            facts: Facts::default(),
            ingress: None,
        };
        assert_eq!(self.ask(Msg::Register(args)).await, ok());
    }

    /// Registers as a provider named by its `name` prop, with these facts, routes and ingress.
    async fn reg_as(&mut self, facts: Facts, routes: &[&str], ingress: Option<&str>) {
        let args = RegisterArgs {
            provider: self.id.clone(),
            versions: SUPPORTED,
            props: outsource_proto::props([("name", self.id.as_str())]),
            routes: routes.iter().map(|r| r.to_string()).collect(),
            facts,
            ingress: ingress.map(|node| Ingress { node: node.into(), ssh: self.id.clone() }),
        };
        assert_eq!(self.ask(Msg::Register(args)).await, ok());
    }

    /// The next offer's promise and its inbound list.
    async fn expect_offer_inbound(&mut self) -> (PromiseId, Vec<ProviderId>) {
        match self.next().await {
            Msg::Offer(a) => (a.promise.unwrap(), a.inbound),
            m => panic!("expected offer, got {m:?}"),
        }
    }

    async fn next(&mut self) -> Msg {
        self.next_env().await.msg().unwrap()
    }

    /// The next envelope that is not a reply to one of this peer's asks.
    async fn next_env(&mut self) -> Envelope {
        loop {
            let e = match self.stash.pop_front() {
                Some(e) => e,
                None => self.rx.recv().await.unwrap(),
            };
            if e.reply_to.is_none() {
                return e;
            }
        }
    }

    fn none_pending(&mut self) -> bool {
        while let Ok(e) = self.rx.try_recv() {
            self.stash.push_back(e);
        }
        self.stash.retain(|e| e.reply_to.is_none());
        self.stash.is_empty()
    }

    async fn reply(&self, to: &Envelope, msg: Msg) {
        self.m.inbound(self.link, to.reply(&msg)).await;
    }

    async fn bid(&self, promise: &str, values: Option<Values>) {
        let (hit, reason) = (None, values.is_none().then(|| "no".to_string()));
        self.send(&Msg::Bid(BidArgs { promise: promise.into(), provider: self.id.clone(), values, hit, reason })).await;
    }

    async fn settle(&self, promise: &str, outcome: Outcome) {
        self.send(&Msg::Settle(SettleArgs { promise: promise.into(), provider: self.id.clone(), outcome })).await;
    }

    async fn started(&self, promise: &str) {
        self.send(&Msg::Started(StartedArgs { promise: promise.into(), provider: self.id.clone() })).await;
    }

    async fn expect_offer(&mut self) -> PromiseId {
        match self.next().await {
            Msg::Offer(a) => a.promise.unwrap(),
            m => panic!("expected offer, got {m:?}"),
        }
    }

    async fn expect_award(&mut self) -> PromiseId {
        match self.next().await {
            Msg::Award(a) => a.promise,
            m => panic!("expected award, got {m:?}"),
        }
    }

    async fn event(&mut self) -> PromiseStatus {
        match self.next().await {
            Msg::Event(ps) => ps,
            m => panic!("expected event, got {m:?}"),
        }
    }

    async fn offer(&mut self, set: OfferSet) -> PromiseId {
        self.offer_as(set, None).await
    }

    async fn offer_as(&mut self, set: OfferSet, caller: Option<Caller>) -> PromiseId {
        match self.ask(Msg::Offer(OfferArgs { set, promise: None, inbound: vec![], caller })).await {
            Msg::Return(v) => v["promise"].as_str().unwrap().into(),
            m => panic!("{m:?}"),
        }
    }

    async fn status(&mut self, id: &str) -> PromiseStatus {
        match self.ask(Msg::Status(PromiseRef { promise: id.into() })).await {
            Msg::Return(v) => serde_json::from_value(v).unwrap(),
            m => panic!("{m:?}"),
        }
    }

    async fn watch_all(&mut self) {
        assert_eq!(self.ask(Msg::Watch(WatchArgs { promises: vec![] })).await, ok());
    }
}

fn set(extra: Value) -> OfferSet {
    let mut base = json!({"steps": [{"op": "task", "props": {"contract": "c"}}]});
    base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    serde_json::from_value(base).unwrap()
}

fn vals(kv: &[(&str, f64)]) -> Values {
    kv.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

/// A bid of `x` seconds, all in the exec leg.
fn t(x: f64) -> Values {
    vals(&[("exec", x)])
}

fn run_stats() -> RunStats {
    RunStats { max_rss_kb: Some(2048), cpu_s: Some(1.5), wall_s: Some(2.0), ..Default::default() }
}

fn kept(id: &str, provider: &str, size: u64) -> Outcome {
    Outcome::Kept { facts: vec![Fact::at(id, provider)], sizes: [(id.to_string(), size)].into(), listing: BTreeMap::new(), stats: Some(run_stats()), error: None }
}

fn failed_name(ps: &PromiseStatus) -> &str {
    match &ps.phase {
        Phase::Failed { name, .. } => name,
        p => panic!("not failed: {p:?}"),
    }
}

async fn award_to(p: &mut Peer, c: &mut Peer, time: f64) -> PromiseId {
    let id = c.offer(set(json!({}))).await;
    assert_eq!(p.expect_offer().await, id);
    p.bid(&id, Some(t(time))).await;
    assert_eq!(p.expect_award().await, id);
    id
}

#[tokio::test(start_paused = true)]
async fn a2_version_ranges_and_place_gate_offers() {
    let m = Market::new("market");
    let (mut c, mut a, mut b, mut far) = (Peer::new(&m, "c"), Peer::new(&m, "a"), Peer::new(&m, "b"), Peer::new(&m, "far"));
    a.reg(SUPPORTED, &[]).await;
    b.reg([SUPPORTED[1] + 1, SUPPORTED[1] + 2], &[]).await;
    far.reg(SUPPORTED, &[("site", "x")]).await;

    let id = c.offer(set(json!({}))).await;
    assert_eq!(a.expect_offer().await, id);
    assert_eq!(far.expect_offer().await, id);
    assert!(b.none_pending());
    a.bid(&id, None).await;
    far.bid(&id, None).await;
    let st = c.status(&id).await;
    let (b_lo, b_hi, v) = (SUPPORTED[1] + 1, SUPPORTED[1] + 2, outsource_proto::V);
    assert_eq!((failed_name(&st), failed_message(&st)), (raise::NO_BIDS, format!("no bids (b: speaks v{b_lo}..v{b_hi}, the offer is v{v}; a: no; far: no)").as_str()));

    // A register from a later contract this build cannot read still names its party as left out.
    let mut later = Envelope::new("next", "market", &Msg::Register(RegisterArgs {
        provider: "next".into(),
        versions: [9, 9],
        props: Default::default(),
        routes: vec![],
        facts: Facts::default(),
        ingress: None,
    }));
    later.v = 9;
    later.args["a_later_field"] = json!(true);
    match c.ask_env(later).await {
        Msg::Raise(r) => assert_eq!(r.name, raise::UNSUPPORTED_VERSION),
        m => panic!("{m:?}"),
    }
    let id = c.offer(set(json!({"to": "next"}))).await;
    assert_eq!(failed_message(&c.status(&id).await), format!("no eligible provider (next: speaks v9..v9, the offer is v{v})"));

    // A directed offer asks only its provider, and an unknown provider means no bids.
    let id = c.offer(set(json!({"to": "far"}))).await;
    assert_eq!(far.expect_offer().await, id);
    assert!(a.none_pending());
    far.bid(&id, Some(t(1.0))).await;
    assert_eq!(far.expect_award().await, id);
    let id = c.offer(set(json!({"to": "nobody"}))).await;
    assert_eq!(failed_name(&c.status(&id).await), raise::NO_BIDS);

    let id = c.offer(set(json!({"place": {"site": "y"}}))).await;
    assert_eq!(failed_name(&c.status(&id).await), raise::NO_BIDS);
    assert!(a.none_pending() && far.none_pending());

    let mut e = Envelope::new("c", "market", &Msg::Watch(WatchArgs { promises: vec![] }));
    e.v = 7;
    match c.ask_env(e).await {
        Msg::Raise(r) => assert_eq!((r.name.as_str(), r.supported), (raise::UNSUPPORTED_VERSION, Some(outsource_proto::SUPPORTED))),
        m => panic!("{m:?}"),
    }
}

/// Costs on log₂ units: one doubling of time is worth one weight; utilization
/// is log₂ odds; an offer's weights or preset decide which counts.
#[test]
fn scoring_on_doublings() {
    let view = |time, utilization| score::View { time, spread: 0.0, utilization };
    let balanced = vals(&[("time", 1.0), ("utilization", 0.5)]);
    let fast = vals(&[("time", 1.0)]);
    let (quick_whole_node, slow_exact) = (view(10.0, 2.0 / 192.0), view(40.0, 1.0));
    let costs = |w: &Values| [score::cost(w, &quick_whole_node), score::cost(w, &slow_exact)];
    assert_eq!(score::pick(&costs(&fast)), 0, "time alone takes the quick bid");
    assert_eq!(score::pick(&costs(&balanced)), 1, "utilization keeps a 2-core job off a whole node");
    assert!((score::cost(&fast, &view(20.0, 1.0)) - score::cost(&fast, &view(10.0, 1.0)) - 1.0).abs() < 1e-9);
    assert_eq!(score::pick(&[3.0, 1.0, 1.0]), 1, "the first lowest wins a tie");

    // Bias corrects bids.
    let mut l = score::Ledger::default();
    for _ in 0..3 {
        l.learn(score::err_key("p", "stage"), 40.0, 10.0);
    }
    let (corrected, spread) = l.correct("p/stage", 10.0);
    assert!((corrected - 10.0 * 1.5f64.exp2()).abs() < 1e-9 && spread > 0.0, "{corrected} {spread}");
    assert_eq!(l.correct("q/stage", 10.0), (10.0, 0.0));
}

/// Dec 20's gen3d batch: both machines bid at mizar's speed, and CPU time over `est` came out
/// near 0.25 on capella and 0.88 on lyra. Learning from it rates lyra slower, by a quarter of the
/// gap per batch; a batch on one provider teaches nothing.
#[test]
fn a_batch_over_two_providers_teaches_their_relative_speed() {
    let ran = |provider, ratios: &[f64]| ratios.iter().map(move |r| score::Ran { provider, est: 600.0, cpu_s: 600.0 * r, speed: 1.0 }).collect::<Vec<_>>();
    let mut batch = ran("capella", &[0.21, 0.24, 0.25, 0.27, 0.22, 0.30, 0.26, 0.23, 0.28, 0.25, 0.24, 0.25]);
    batch.extend(ran("lyra", &[0.80, 0.95, 0.85, 0.90, 0.92, 0.86]));
    let mut l = score::Ledger::default();
    l.learn_batch(&[Axis::Cpu], &batch[..12]);
    assert_eq!(l.slowdown("capella", &[Axis::Cpu]), 1.0);
    l.learn_batch(&[Axis::Cpu], &batch);
    let gap = (0.88f64 / 0.25).log2();
    let (lyra, capella) = (l.slowdown("lyra", &[Axis::Cpu]).log2(), l.slowdown("capella", &[Axis::Cpu]).log2());
    assert!((lyra - capella - gap / 4.0).abs() < 0.05, "{lyra} {capella}");
    assert!((lyra + capella).abs() < 1e-9, "the mean stays 0");
    assert_eq!(l.slowdown("lyra", &[Axis::Disk]), 1.0, "only the batch's bottleneck learns");
    // A bid that already prices lyra slower by the whole gap teaches nothing more.
    let mut priced = score::Ledger::default();
    let mut fair = ran("capella", &[0.25]);
    fair.extend([score::Ran { provider: "lyra", est: 600.0, cpu_s: 600.0 * 0.88, speed: 0.25 / 0.88 }]);
    priced.learn_batch(&[Axis::Cpu], &fair);
    assert!((priced.slowdown("lyra", &[Axis::Cpu]) - 1.0).abs() < 1e-9);
}

#[tokio::test]
async fn scoring_names_a_known_preset_or_valid_weights() {
    let m = Market::new("market");
    let mut c = Peer::new(&m, "c");
    for bad in [json!({"scoring": "vibes"}), json!({"scoring": {"reliability": 1}}), json!({"est_s": 0.0}), json!({"resources": {"cpus": {"min": 4, "max": 2}}})] {
        match c.ask(Msg::Offer(OfferArgs { set: set(bad.clone()), promise: None, inbound: vec![], caller: None })).await {
            Msg::Raise(r) => assert_eq!(r.name, raise::BAD_ARGS, "{bad}"),
            m => panic!("{bad}: {m:?}"),
        }
    }
    let add = |name: &str| Msg::PresetAdd(PresetAddArgs { name: name.into(), description: "d".into(), weights: [("time.spread".into(), 4.0)].into() });
    assert!(matches!(c.ask(add("fast")).await, Msg::Raise(_)), "a seeded preset stays");
    assert_eq!(c.ask(add("overnight")).await, ok());
    assert!(matches!(c.ask(Msg::Offer(OfferArgs { set: set(json!({"scoring": "overnight"})), promise: None, inbound: vec![], caller: None })).await, Msg::Return(_)));
}

#[tokio::test(start_paused = true)]
async fn a7_a8_a10_a12_round_lifecycle() {
    let m = Market::new("market");
    let (mut c, mut p1, mut p2) = (Peer::new(&m, "c"), Peer::new(&m, "p1"), Peer::new(&m, "p2"));
    p1.reg(SUPPORTED, &[]).await;
    p2.reg(SUPPORTED, &[]).await;
    c.watch_all().await;

    let t0 = Instant::now();
    let id = c.offer(set(json!({}))).await;
    assert!(matches!(c.event().await.phase, Phase::Open));
    assert_eq!(p1.expect_offer().await, id);
    assert_eq!(p2.expect_offer().await, id);
    p1.bid(&id, Some(t(5.0))).await;
    p2.bid(&id, Some(t(9.0))).await;
    assert!(t0.elapsed() < Duration::from_millis(500), "closed early");

    assert_eq!(p1.expect_award().await, id);
    assert_eq!(p2.event().await.phase, Phase::Awarded { provider: "p1".into() });
    assert_eq!(c.event().await.phase, Phase::Awarded { provider: "p1".into() });
    p1.started(&id).await;
    assert_eq!(c.event().await.phase, Phase::Started { provider: "p1".into() });

    let life = PromiseStatus { promise: id.clone(), phase: Phase::Started { provider: "p1".into() }, life: Some(json!("running")), caller: None };
    let (st, ()) = tokio::join!(c.status(&id), async {
        let e = p1.next_env().await;
        assert!(matches!(e.msg().unwrap(), Msg::Status(_)));
        p1.reply(&e, Msg::Return(serde_json::to_value(&life).unwrap())).await;
    });
    assert_eq!((st.phase, st.life), (Phase::Started { provider: "p1".into() }, Some(json!("running"))));

    p1.settle(&id, kept("out", "p1", 1234)).await;
    let want = Phase::Settled {
        provider: "p1".into(),
        facts: vec![Fact::at("out", "p1")],
        sizes: [("out".to_string(), 1234)].into(),
        listing: BTreeMap::new(),
        stats: Some(run_stats()),
        error: None,
    };
    assert_eq!(c.event().await.phase, want);
    assert_eq!(c.status(&id).await.phase, want);

    let id2 = c.offer(set(json!({}))).await;
    c.event().await;
    p1.expect_offer().await;
    p2.expect_offer().await;
    let hit = Msg::Bid(BidArgs { promise: id2.clone(), provider: "p1".into(), values: Some(t(0.0)), hit: Some(Hit::Done), reason: None });
    p1.send(&hit).await;
    p2.bid(&id2, Some(t(9.0))).await;
    assert_eq!(p1.expect_award().await, id2);
    p1.started(&id2).await;
    p1.settle(&id2, kept("out2", "p1", 5)).await;
    assert!(matches!(c.status(&id2).await.phase, Phase::Settled { .. }));
}

fn failed_message(ps: &PromiseStatus) -> &str {
    match &ps.phase {
        Phase::Failed { message, .. } => message,
        p => panic!("not failed: {p:?}"),
    }
}

/// The market leaves out, before sending, providers the caller filters away and those whose
/// registered facts can only decline; a directed `to` is no way past the clearance gate. A
/// holder that reaches a cluster's fronting node counts as inbound to the cluster.
#[tokio::test(start_paused = true)]
async fn fanout_prefilters_by_facts_and_property_filters() {
    let m = Market::new("market");
    let mut c = Peer::new(&m, "c");
    let (mut home, mut altair, mut sockeye) = (Peer::new(&m, "home"), Peer::new(&m, "altair"), Peer::new(&m, "sockeye"));
    let online = Facts { internet: true, ..Facts::default() };
    home.reg_as(Facts { clearance: 0, ..online.clone() }, &["altair"], None).await;
    altair.reg_as(Facts { clearance: 1, ..online.clone() }, &["sockeye"], None).await;
    let gpus = [("cpus".to_string(), 32), ("gpu".to_string(), 4)].into();
    sockeye.reg_as(Facts { clearance: 1, consumables: gpus, ..Facts::default() }, &[], Some("altair")).await;

    // Clearance 0 stays home.
    let id = c.offer(set(json!({}))).await;
    assert_eq!(home.expect_offer().await, id);
    assert!(altair.none_pending() && sockeye.none_pending());

    // Clearance 1 reaches the cluster, and the home node that routes to its front pushes to it.
    let id = c.offer(set(json!({"clearance": 1}))).await;
    home.expect_offer().await;
    altair.expect_offer().await;
    let (got, mut inbound) = sockeye.expect_offer_inbound().await;
    inbound.sort();
    assert_eq!((got, inbound), (id, vec!["altair".to_string(), "home".to_string()]));

    // Directed below the gate: refused before sending, with the reason.
    let id = c.offer(set(json!({"to": "sockeye"}))).await;
    let st = c.status(&id).await;
    assert_eq!((failed_name(&st), failed_message(&st)), (raise::NO_BIDS, "no eligible provider. To fix: set clearance 1 if this is research, and sockeye can take it (sockeye: needs clearance 1)"));
    assert!(sockeye.none_pending());

    // A job that needs internet or more cpus than a cluster allows never goes there.
    for extra in [json!({"clearance": 1, "internet": true}), json!({"clearance": 1, "resources": {"cpus": 64}})] {
        let id = c.offer(set(extra)).await;
        assert_eq!(home.expect_offer().await, id);
        assert_eq!(altair.expect_offer().await, id);
        assert!(sockeye.none_pending());
    }

    // A consumable only the cluster declares sends the job only there; an unknown one is refused.
    let id = c.offer(set(json!({"clearance": 1, "resources": {"gpu": 2}}))).await;
    assert_eq!(sockeye.expect_offer().await, id);
    assert!(home.none_pending() && altair.none_pending());
    let refused = c.ask(Msg::Offer(OfferArgs { set: set(json!({"resources": {"gpus": 1}})), promise: None, inbound: vec![], caller: None })).await;
    assert!(matches!(&refused, Msg::Raise(r) if r.name == raise::BAD_ARGS && r.message.contains("\"gpu\"")), "{refused:?}");

    // `place` keeps only providers with its props; `omit` drops any matching one of its sets.
    let id = c.offer(set(json!({"clearance": 1, "omit": [{"name": "home"}, {"name": "altair"}]}))).await;
    assert_eq!(sockeye.expect_offer().await, id);
    let id = c.offer(set(json!({"clearance": 1, "place": {"name": "altair"}}))).await;
    assert_eq!(altair.expect_offer().await, id);
    assert!(home.none_pending() && sockeye.none_pending());
}

#[tokio::test(start_paused = true)]
async fn a10_window_and_no_bids() {
    let m = Market::new("market");
    let (mut c, mut p1, mut p2) = (Peer::new(&m, "c"), Peer::new(&m, "p1"), Peer::new(&m, "p2"));
    p1.reg(SUPPORTED, &[]).await;
    p2.reg(SUPPORTED, &[]).await;

    let t0 = Instant::now();
    let id = c.offer(set(json!({"window_ms": 500}))).await;
    p1.expect_offer().await;
    p2.expect_offer().await;
    p1.bid(&id, Some(t(5.0))).await;
    assert!(p1.none_pending(), "p2 is still out, so the round stays open");
    assert_eq!(p1.expect_award().await, id);
    assert!(t0.elapsed() >= Duration::from_millis(500));

    let t1 = Instant::now();
    let id = c.offer(set(json!({}))).await;
    p1.expect_offer().await;
    p2.expect_offer().await;
    p1.bid(&id, None).await;
    p2.bid(&id, None).await;
    let st = c.status(&id).await;
    assert_eq!(failed_name(&st), raise::NO_BIDS);
    assert!(t1.elapsed() < Duration::from_millis(500));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(p1.none_pending() && p2.none_pending(), "no retry");
}

#[tokio::test(start_paused = true)]
async fn a10b_directed_round_waits_for_its_provider() {
    let m = Market::new("market");
    let (mut c, mut slow, mut other) = (Peer::new(&m, "c"), Peer::new(&m, "slow"), Peer::new(&m, "other"));
    slow.reg(SUPPORTED, &[]).await;
    other.reg(SUPPORTED, &[]).await;

    // A bid after the normal window still wins a directed round.
    let id = c.offer(set(json!({"to": "slow", "window_ms": 500}))).await;
    slow.expect_offer().await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(matches!(c.status(&id).await.phase, Phase::Open));
    slow.bid(&id, Some(t(1.0))).await;
    assert_eq!(slow.expect_award().await, id);

    // A provider that never answers fails the round at the ceiling, by name.
    let id = c.offer(set(json!({"to": "slow", "window_ms": 500}))).await;
    slow.expect_offer().await;
    tokio::time::sleep(Duration::from_millis(DIRECTED_WINDOW_MS - 1000)).await;
    assert!(matches!(c.status(&id).await.phase, Phase::Open));
    tokio::time::sleep(Duration::from_secs(2)).await;
    match c.status(&id).await.phase {
        Phase::Failed { name, message } => assert_eq!((name.as_str(), message.as_str()), (raise::NO_BIDS, "slow did not bid within 300 s")),
        p => panic!("{p:?}"),
    }

    // An undirected round still closes on the normal window; the late bid is dropped.
    let id = c.offer(set(json!({"window_ms": 500}))).await;
    slow.expect_offer().await;
    other.expect_offer().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(failed_name(&c.status(&id).await), raise::NO_BIDS);
    slow.bid(&id, Some(t(1.0))).await;
    assert!(slow.none_pending());
}

#[derive(Default)]
struct Shared {
    live: HashMap<String, u32>,
    max_live: u32,
    awards: Vec<(String, String)>,
}

async fn spawn_mock(m: &Market, id: &'static str, bid: f64, run: u64, breaks: fn(u32) -> bool, sh: Arc<Mutex<Shared>>) {
    let mut p = Peer::new(m, id);
    p.reg(SUPPORTED, &[]).await;
    tokio::spawn(async move {
        let mut n = 0;
        while let Some(e) = p.rx.recv().await {
            match e.msg() {
                Ok(Msg::Offer(a)) => p.bid(&a.promise.unwrap(), Some(t(bid))).await,
                Ok(Msg::Award(a)) => {
                    n += 1;
                    let brk = breaks(n);
                    {
                        let mut s = sh.lock().unwrap();
                        let live = s.live.entry(a.promise.clone()).or_default();
                        *live += 1;
                        let live = *live;
                        s.max_live = s.max_live.max(live);
                        s.awards.push((a.promise.clone(), id.to_string()));
                    }
                    p.started(&a.promise).await;
                    let (m, link, sh) = (p.m.clone(), p.link, sh.clone());
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(run)).await;
                        *sh.lock().unwrap().live.get_mut(&a.promise).unwrap() -= 1;
                        let outcome = if brk { Outcome::Broken { message: "boom".into() } } else { kept(&format!("o-{}", a.promise), id, 1) };
                        let settle = Msg::Settle(SettleArgs { promise: a.promise, provider: id.into(), outcome });
                        m.inbound(link, Envelope::new(id, "market", &settle)).await;
                    });
                }
                _ => {}
            }
        }
    });
}

/// A provider that drops jobs after handover is asked again in the fresh round, never twice at
/// once, and what it dropped does not count against its later bids.
#[tokio::test(start_paused = true)]
async fn a13_dropped_jobs_are_posted_again_without_duplicates() {
    let m = Market::new("market");
    let sh = Arc::new(Mutex::new(Shared::default()));
    spawn_mock(&m, "a-flaky", 8.0, 10, |n| n % 4 != 0, sh.clone()).await;
    spawn_mock(&m, "b-slow", 20.0, 20, |_| false, sh.clone()).await;
    let mut c = Peer::new(&m, "c");
    c.watch_all().await;

    let mut winners = vec![];
    let mut ids = vec![];
    for _ in 0..20 {
        let id = c.offer(set(json!({}))).await;
        loop {
            let ev = c.event().await;
            match ev.phase {
                Phase::Settled { provider, .. } if ev.promise == id => break winners.push(provider),
                Phase::Failed { .. } => panic!("promise failed"),
                _ => {}
            }
        }
        ids.push(id);
    }

    let s = sh.lock().unwrap();
    assert_eq!(s.max_live, 1, "one live award per promise");
    let providers_of = |id: &str| s.awards.iter().filter(|a| a.0 == id).map(|a| a.1.clone()).collect::<Vec<_>>();
    assert_eq!(providers_of(&ids[0])[..2], ["a-flaky", "a-flaky"], "the provider that dropped it may bid again");
    assert!(winners.iter().all(|w| w == "a-flaky"), "{winners:?}");
}

#[tokio::test(start_paused = true)]
async fn a14_a15_a16_caller_verbs() {
    let m = Market::new("market");
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "p"));
    p.reg(SUPPORTED, &[]).await;

    let id = c.offer(set(json!({}))).await;
    p.expect_offer().await;
    assert_eq!(c.ask(Msg::Cancel(PromiseRef { promise: id.clone() })).await, ok());
    assert_eq!(failed_name(&c.status(&id).await), raise::CANCELLED);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(p.none_pending(), "no award after a cancel before award");

    let id = award_to(&mut p, &mut c, 1.0).await;
    assert_eq!(c.ask(Msg::Cancel(PromiseRef { promise: id.clone() })).await, ok());
    assert!(matches!(p.next().await, Msg::Cancel(r) if r.promise == id));
    assert_eq!(failed_name(&c.status(&id).await), raise::CANCELLED);
    p.settle(&id, kept("late", "p", 1)).await;
    assert_eq!(failed_name(&c.status(&id).await), raise::CANCELLED);

    let id = award_to(&mut p, &mut c, 1.0).await;
    p.started(&id).await;
    let review = Msg::Review(ReviewArgs { promise: id.clone(), scores: [("quality".to_string(), 0.9)].into() });
    assert!(matches!(c.ask(review.clone()).await, Msg::Raise(r) if r.name == "NotSettled"));
    p.settle(&id, kept("x", "p", 3)).await;
    assert_eq!(c.ask(review.clone()).await, ok());
    assert_eq!(p.next().await, review);

    let dispose = |ids: &[&str], holder: Option<&str>| Msg::Dispose(DisposeArgs { ids: ids.iter().map(|s| s.to_string()).collect(), holder: holder.map(Into::into) });
    let (r, ()) = tokio::join!(c.ask(dispose(&["x", "nope"], None)), async {
        let e = p.next_env().await;
        assert!(matches!(e.msg().unwrap(), Msg::Dispose(a) if a.ids == ["x"]));
        p.reply(&e, ok()).await;
    });
    assert_eq!(r, ok());
    assert_eq!(c.ask(dispose(&["x"], None)).await, ok());
    assert!(p.none_pending(), "x is no longer held");
    let (r, ()) = tokio::join!(c.ask(dispose(&["y"], Some("p"))), async {
        let e = p.next_env().await;
        assert!(matches!(e.msg().unwrap(), Msg::Dispose(a) if a.ids == ["y"]));
        p.reply(&e, ok()).await;
    });
    assert_eq!(r, ok());

    // Staging failed, so the job never ran: that provider is left out of this promise's rounds.
    let id = award_to(&mut p, &mut c, 1.0).await;
    p.settle(&id, Outcome::Broken { message: "boom".into() }).await;
    let st = c.status(&id).await;
    assert_eq!(st.phase, Phase::Failed { name: raise::STAGING_FAILED.into(), message: "no eligible provider; earlier: p could not stage: boom".into() });

    // A job that ran and failed is the result: it settles with its error, with no second round.
    let id = award_to(&mut p, &mut c, 1.0).await;
    p.started(&id).await;
    let failed = Outcome::Kept { facts: vec![], sizes: BTreeMap::new(), listing: BTreeMap::new(), stats: None, error: Some("task exited 1: no scipy".into()) };
    p.settle(&id, failed).await;
    assert!(matches!(&c.status(&id).await.phase, Phase::Settled { error: Some(e), .. } if e.contains("exited 1")));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(p.none_pending(), "no second round");

    // A job dropped after handover goes to a fresh round that asks the same provider again.
    let id = award_to(&mut p, &mut c, 1.0).await;
    p.started(&id).await;
    p.settle(&id, Outcome::Broken { message: "node lost".into() }).await;
    assert_eq!(p.expect_offer().await, id);
}

#[tokio::test(start_paused = true)]
async fn a20_dropped_link_and_reregister() {
    let m = Market::new("market");
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "p"));
    p.reg(SUPPORTED, &[]).await;
    let (ida, idb) = (award_to(&mut p, &mut c, 1.0).await, award_to(&mut p, &mut c, 1.0).await);
    p.started(&ida).await;
    c.watch_all().await;

    m.detach(p.link);
    let st = c.status(&ida).await;
    assert_eq!((st.phase, st.life), (Phase::Started { provider: "p".into() }, Some(json!("unavailable"))));
    let idn = c.offer(set(json!({}))).await;
    assert_eq!(failed_name(&c.status(&idn).await), raise::NO_BIDS);

    let mut p2 = Peer::new(&m, "p");
    p2.reg(SUPPORTED, &[]).await;
    for _ in 0..2 {
        let e = p2.next_env().await;
        let Msg::Status(r) = e.msg().unwrap() else { panic!("expected status ask") };
        let answer = if r.promise == ida {
            let phase = Phase::Settled { provider: "p".into(), facts: vec![Fact::at("o", "p")], sizes: [("o".to_string(), 7)].into(), listing: BTreeMap::new(), stats: None, error: None };
            Msg::Return(serde_json::to_value(PromiseStatus { promise: ida.clone(), phase, life: None, caller: None }).unwrap())
        } else {
            raise_msg(raise::UNKNOWN_PROMISE, "gone")
        };
        p2.reply(&e, answer).await;
    }
    let mut seen = (false, false);
    while seen != (true, true) {
        let ev = c.event().await;
        seen.0 |= ev.promise == ida && matches!(ev.phase, Phase::Settled { .. });
        seen.1 |= ev.promise == idb && ev.phase == Phase::Open;
    }
    assert_eq!(p2.expect_offer().await, idb);
    assert!(matches!(c.status(&ida).await.phase, Phase::Settled { .. }));
}

/// A container file is known by its name, or by its path when the job names it by type alone.
#[test]
fn a_job_runs_in_the_container_among_its_materials() {
    let start = vec![Fact::at_path("B", "p", "/shared/blender.sif"), Fact::at_path("D", "p", "/data/d.tsv")];
    let env = |stage: Value, env: Value| {
        let step = json!({"op": "task", "props": {}, "inputs": [], "slots": ["out"], "spec": {"stage": stage, "env": env}});
        let mut s = OfferSet { start: start.clone(), ..set(json!({"steps": [step]})) };
        let home = json!({"op": "place", "props": {}, "inputs": [s.steps[0].slot_ids()[0].1], "to": "c"});
        s.steps.push(serde_json::from_value(home).unwrap());
        contain(&mut s).map(|()| {
            assert_eq!(s.steps[1].inputs, [s.steps[0].slot_ids()[0].1.clone()], "the way home still takes the task's output");
            s.steps[0].spec["env"].clone()
        })
    };
    assert_eq!(env(json!({"d.tsv": {"id": "D"}}), Value::Null), Ok(Value::Null));
    assert_eq!(env(json!({"blender-5": {"id": "B"}, "d.tsv": {"id": "D"}}), Value::Null), Ok(json!({"image": "blender-5"})));
    assert_eq!(env(json!({"my.oci": {"id": "M"}}), Value::Null), Ok(json!({"image": "my.oci", "archive": true})));
    let by_env = json!({"stage": "x.env", "image": "my.sif"});
    assert_eq!(env(json!({"my.sif": {"id": "M"}}), by_env.clone()), Ok(by_env));
    for (stage, named) in [(json!({"a.sif": {"id": "A"}, "b": {"id": "B"}}), Value::Null), (json!({"a.sif": {"id": "A"}}), json!({"container": "docker://y:1"}))] {
        assert!(env(stage, named).unwrap_err().contains("one container"));
    }
}

#[tokio::test(start_paused = true)]
async fn holder_records_fill_start_and_import_goes_straight_to_its_provider() {
    let m = Market::new("market");
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "p"));
    p.reg(SUPPORTED, &[]).await;
    let by_input = |id: &str| set(json!({"steps": [{"op": "task", "props": {"contract": "c"}, "inputs": [id]}]}));
    let start_of = |msg: Msg| match msg {
        Msg::Offer(a) => a.set.start,
        m => panic!("{m:?}"),
    };

    // A settle that names an id is its holder record: an offer naming only that id gets the fact.
    let held = Fact::at_path("T", "p", "/db/T");
    let id = award_to(&mut p, &mut c, 1.0).await;
    p.started(&id).await;
    p.settle(&id, Outcome::Kept { facts: vec![held.clone()], sizes: BTreeMap::new(), listing: BTreeMap::new(), stats: None, error: None }).await;
    c.offer(by_input("T")).await;
    assert_eq!(start_of(p.next().await), [held]);

    // `import` is asked of the named provider alone, and its facts become holder records.
    let args = ImportArgs { to: "p".into(), materials: vec![ImportItem { path: "/x".into(), ty: None }] };
    let reply = Msg::Return(json!({"ids": ["X"], "facts": [Fact::at_path("X", "p", "/x")]}));
    let (r, ()) = tokio::join!(c.ask(Msg::Import(args.clone())), async {
        let e = p.next_env().await;
        assert_eq!(e.msg().unwrap(), Msg::Import(args.clone()));
        p.reply(&e, reply.clone()).await;
    });
    assert_eq!(r, reply);
    c.offer(by_input("X")).await;
    assert_eq!(start_of(p.next().await), [Fact::at_path("X", "p", "/x")]);
    let nobody = ImportArgs { to: "nobody".into(), ..args };
    assert!(matches!(c.ask(Msg::Import(nobody)).await, Msg::Raise(r) if r.name == UNAVAILABLE));
}

#[tokio::test]
async fn vocabulary_guards_every_typed_material_and_output() {
    let m = Market::new("market");
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "p"));
    let raised = |msg: Msg| match msg {
        Msg::Raise(r) if r.name == raise::BAD_ARGS => r.message,
        m => panic!("expected BadArgs, got {m:?}"),
    };
    let add = |name: &str, values: Option<&[&str]>| {
        Msg::PropertyAdd(PropertyAddArgs {
            name: name.into(),
            description: format!("the {name}"),
            values: values.map(|v| v.iter().map(|s| s.to_string()).collect()),
            consumable: false,
        })
    };

    // The seed answers `properties`; `property_add` adds a closed key, folds its values and extends it later.
    let Msg::Return(v) = c.ask(Msg::Properties(PropertiesArgs {})).await else { panic!("properties") };
    assert!(v["properties"]["db"]["description"].is_string() && v["properties"]["db"].get("values").is_none());
    assert_eq!(c.ask(add("organism", Some(&["Human", "mouse"]))).await, ok());
    assert_eq!(c.ask(add("organism", Some(&["rat"]))).await, ok());
    let Msg::Return(v) = c.ask(Msg::Properties(PropertiesArgs {})).await else { panic!("properties") };
    assert_eq!((&v["properties"]["organism"]["description"], &v["properties"]["organism"]["values"]), (&json!("the organism"), &json!(["human", "mouse", "rat"])));
    assert!(raised(c.ask(add("two words", None)).await).contains("one word"));

    // An offer is checked in its staged materials and its typed outputs alike.
    p.reg(SUPPORTED, &[]).await;
    let typed = |stage: Value, outs: Value| {
        set(json!({"steps": [{"op": "task", "props": {"contract": "c"}, "spec": {"stage": {"m": {"id": "I", "type": stage}}, "typed": [{"path": "o", "type": outs}]}}]}))
    };
    let try_offer = |s: OfferSet| Msg::Offer(OfferArgs { set: s, promise: None, inbound: vec![], caller: None });
    let ok_set = || typed(json!({"db": "uniref50", "organism": "rat"}), json!({"format": "fasta"}));
    assert!(raised(c.ask(try_offer(typed(json!({"dbb": "nr"}), json!({"db": "nr"})))).await).contains("\"db\""));
    assert!(raised(c.ask(try_offer(typed(json!({"db": "nr"}), json!({"organism": "humn"})))).await).contains("\"human\""));
    assert!(raised(c.ask(try_offer(typed(json!({"db": "NR"}), json!({})))).await).contains("lowercase"));
    let Msg::Return(r) = c.ask(try_offer(ok_set())).await else { panic!("a valid offer") };
    assert_eq!(p.expect_offer().await, r["promise"].as_str().unwrap(), "refused offers reach no provider");

    // A consumable added at run time counts in `resources` and is no type key.
    let fpga = PropertyAddArgs { name: "fpga".into(), description: "FPGA boards".into(), values: None, consumable: true };
    assert_eq!(c.ask(Msg::PropertyAdd(fpga)).await, ok());
    assert!(matches!(p.next().await, Msg::Vocab(_)), "the new key reaches the providers");
    assert!(raised(c.ask(try_offer(typed(json!({"fpga": "x"}), json!({})))).await).contains("unknown property"));
    assert!(raised(c.ask(try_offer(set(json!({"resources": {"db": 1}})))).await).contains("unknown consumable"));
    assert!(matches!(c.ask(try_offer(set(json!({"resources": {"fpga": 1}})))).await, Msg::Return(_)));

    // `import` folds values, then checks them, before it asks the provider.
    let item = |ty: Value| ImportItem { path: "/x".into(), ty: serde_json::from_value(ty).unwrap() };
    let bad = ImportArgs { to: "p".into(), materials: vec![item(json!({"organism": "cat"}))] };
    assert!(raised(c.ask(Msg::Import(bad)).await).contains("\"mouse\""));
    let good = ImportArgs { to: "p".into(), materials: vec![item(json!({"db": "NR"}))] };
    let folded = ImportArgs { to: "p".into(), materials: vec![item(json!({"db": "nr"}))] };
    let (r, ()) = tokio::join!(c.ask(Msg::Import(good)), async {
        let e = p.next_env().await;
        assert_eq!(e.msg().unwrap(), Msg::Import(folded));
        p.reply(&e, Msg::Return(json!({"ids": [], "facts": []}))).await;
    });
    assert!(matches!(r, Msg::Return(_)));
}

/// Undirected rounds open one at a time, so the second offer reaches a provider only after the
/// first is awarded; a directed round does not wait in line.
#[tokio::test(start_paused = true)]
async fn rounds_close_one_at_a_time() {
    let m = Market::new("market");
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "p"));
    p.reg(SUPPORTED, &[]).await;
    let (a, b) = (c.offer(set(json!({}))).await, c.offer(set(json!({}))).await);
    assert_eq!(p.expect_offer().await, a);
    assert!(p.none_pending(), "b waits for a's round");
    let directed = c.offer(set(json!({"to": "p"}))).await;
    assert_eq!(p.expect_offer().await, directed);
    p.bid(&a, Some(t(5.0))).await;
    assert_eq!(p.expect_award().await, a);
    assert_eq!(p.expect_offer().await, b);
}

/// A provider with one GPU takes one GPU job at a time: the next waits, unfailed, and gets its
/// round when the first one settles. The record keeps who posted each promise.
#[tokio::test(start_paused = true)]
async fn a_scarce_consumable_holds_the_next_job_until_an_award_ends() {
    let m = Market::new("market");
    let (mut c, mut g) = (Peer::new(&m, "c"), Peer::new(&m, "g"));
    g.reg_as(Facts { consumables: [("gpu".to_string(), 1)].into(), ..Facts::default() }, &[], None).await;
    let caller = Caller { node: "mizar".into(), session: Some("s1".into()), project: Some("awm".into()), scope: Some("outsource".into()) };
    let gpu_job = || set(json!({"resources": {"gpu": 1}}));
    let first = c.offer_as(gpu_job(), Some(caller.clone())).await;
    assert_eq!(g.expect_offer().await, first);
    g.bid(&first, Some(t(5.0))).await;
    assert_eq!(g.expect_award().await, first);
    let second = c.offer_as(gpu_job(), Some(caller.clone())).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let st = c.status(&second).await;
    assert!(matches!(st.phase, Phase::Open), "{st:?}");
    assert_eq!(st.caller.as_ref(), Some(&caller));
    assert!(g.none_pending());
    g.started(&first).await;
    g.settle(&first, kept("o", "g", 1)).await;
    assert_eq!(g.expect_offer().await, second);
}

fn kept_market(dir: &Path) -> Market {
    let m = Market::new("market");
    m.keep(dir);
    m
}

/// A restarted entry still knows every promise: one in line gets its round once the entry opens,
/// one that ran or settled meanwhile is asked after when its provider registers, and an ended one
/// answers `status`. A file it cannot read costs only that promise.
#[tokio::test(start_paused = true)]
async fn promises_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("promises-{}", outsource_proto::new_id()));
    let m = kept_market(&dir);
    m.open();
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "p"));
    p.reg(SUPPORTED, &[]).await;
    let ended = award_to(&mut p, &mut c, 1.0).await;
    p.started(&ended).await;
    p.settle(&ended, kept("o", "p", 1)).await;
    let disposed = award_to(&mut p, &mut c, 1.0).await;
    p.started(&disposed).await;
    p.settle(&disposed, kept("gone", "p", 1)).await;
    let dispose = |id: &str| Msg::Dispose(DisposeArgs { ids: vec![id.into()], holder: None });
    let (_, ()) = tokio::join!(c.ask(dispose("gone")), async {
        let e = p.next_env().await;
        p.reply(&e, ok()).await;
    });
    let running = award_to(&mut p, &mut c, 1.0).await;
    p.started(&running).await;
    let awarded = award_to(&mut p, &mut c, 1.0).await;
    let cut = c.offer(set(json!({}))).await; // its round is open at the restart
    let queued = c.offer(set(json!({}))).await;
    let dropped = c.offer(set(json!({"to": "p"}))).await;
    while p.expect_offer().await != dropped {}
    p.bid(&dropped, Some(t(1.0))).await;
    assert_eq!(p.expect_award().await, dropped);
    p.started(&dropped).await;
    m.lock().closed = true; // a directed round would open at once
    let directed = c.offer(set(json!({"to": "p"}))).await;

    m.lock().dir = None; // the old entry writes no more
    let m = kept_market(&dir);
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "p"));
    let file = |id: &str| dir.join("promises").join(format!("{id}.json"));
    assert!(matches!(c.status(&ended).await.phase, Phase::Settled { .. }));
    assert_eq!(c.status(&awarded).await.phase, Phase::Awarded { provider: "p".into() });
    // A link that drops before any round opened fails nothing.
    m.detach(Peer::new(&m, "caller").link);
    // Cancelled while its provider is away: the provider hears of it when it registers.
    assert_eq!(c.ask(Msg::Cancel(PromiseRef { promise: dropped.clone() })).await, ok());
    p.reg(SUPPORTED, &[]).await;
    assert_eq!(p.next().await, Msg::Cancel(PromiseRef { promise: dropped }));
    for _ in 0..2 {
        let e = p.next_env().await;
        let Msg::Status(r) = e.msg().unwrap() else { panic!("expected a status ask, no offer yet") };
        let phase = if r.promise == running {
            Phase::Settled { provider: "p".into(), facts: vec![Fact::at("r", "p")], sizes: BTreeMap::new(), listing: BTreeMap::new(), stats: None, error: None }
        } else {
            assert_eq!(r.promise, awarded);
            Phase::Started { provider: "p".into() }
        };
        p.reply(&e, Msg::Return(serde_json::to_value(PromiseStatus { promise: r.promise, phase, life: None, caller: None }).unwrap())).await;
    }
    tokio::task::yield_now().await;
    assert!(matches!(m.lock().promises[&running].phase, Phase::Settled { .. }));
    assert_eq!(m.lock().promises[&awarded].phase, Phase::Started { provider: "p".into() });
    let late = c.offer(set(json!({"to": "p"}))).await;
    assert!(p.none_pending(), "no round opens before `open`");
    m.open();
    assert_eq!(p.expect_offer().await, cut);
    p.bid(&cut, Some(t(1.0))).await;
    assert_eq!(p.expect_award().await, cut);
    assert_eq!(p.expect_offer().await, queued);
    p.bid(&queued, None).await;
    assert_eq!([p.expect_offer().await, p.expect_offer().await], [directed.clone(), late]);

    assert_eq!(c.ask(dispose("gone")).await, ok());
    assert!(p.none_pending(), "a disposed id stays disposed");
    let (_, ()) = tokio::join!(c.ask(dispose("o")), async {
        let e = p.next_env().await;
        assert!(matches!(e.msg().unwrap(), Msg::Dispose(a) if a.ids == ["o"]));
        p.reply(&e, ok()).await;
    });

    // Ended long ago: forgotten, with the results in its work dir only. Unreadable: left alone.
    let mut rec: Value = serde_json::from_slice(&std::fs::read(file(&ended)).unwrap()).unwrap();
    rec["ended_ms"] = json!(1);
    let at = |id: &str, path: String| {
        let mut f = Fact::at(id, "p");
        f.o.insert("path".into(), path);
        f
    };
    let (work, held) = (at("work", format!("/w/{ended}-0/out")), at("held", "/held/x".into()));
    rec["phase"]["settled"]["facts"] = json!([work, held]);
    std::fs::write(dir.join("holders.json"), json!({"work": work, "held": held}).to_string()).unwrap();
    std::fs::write(file(&ended), rec.to_string()).unwrap();
    std::fs::write(file(&directed), "{").unwrap();
    let m = kept_market(&dir);
    let known = |id: &str| m.lock().promises.contains_key(id);
    assert!(!known(&ended) && !file(&ended).exists());
    assert!(!known(&directed) && file(&directed).exists());
    assert_eq!(m.lock().holders.keys().collect::<Vec<_>>(), ["held"]);
    assert!(known(&running));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A promise posted again waits in line with no bids: the window of the round it won is over.
#[tokio::test(start_paused = true)]
async fn a_promise_back_in_line_keeps_nothing_of_its_last_round() {
    let m = Market::new("market");
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "p"));
    p.reg(SUPPORTED, &[]).await;
    let again = c.offer(set(json!({"window_ms": 1000}))).await;
    assert_eq!(p.expect_offer().await, again);
    p.bid(&again, Some(t(1.0))).await;
    assert_eq!(p.expect_award().await, again);
    p.started(&again).await;
    let first = c.offer(set(json!({"window_ms": 60000}))).await;
    assert_eq!(p.expect_offer().await, first);
    p.settle(&again, Outcome::Broken { message: "node lost".into() }).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    m.detach(c.link);
    assert_eq!(m.lock().promises[&again].phase, Phase::Open);
    assert!(p.none_pending(), "no award from old bids");
    p.bid(&first, Some(t(1.0))).await;
    assert_eq!(p.expect_award().await, first);
    assert_eq!(p.expect_offer().await, again);
}

/// Bias survives a restart of the entry.
#[tokio::test(start_paused = true)]
async fn the_track_record_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("ledger-{}", outsource_proto::new_id()));
    let file = dir.join("market.json");
    let m = kept_market(&dir);
    m.open();
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "p"));
    p.reg(SUPPORTED, &[]).await;
    let id = c.offer(set(json!({}))).await;
    assert_eq!(p.expect_offer().await, id);
    p.bid(&id, Some(vals(&[("exec", 10.0), ("stage", 4.0)]))).await;
    assert_eq!(p.expect_award().await, id);
    p.started(&id).await;
    let stats = RunStats { exec_s: Some(40.0), stage_s: Some(1.0), ..Default::default() };
    p.settle(&id, Outcome::Kept { facts: vec![], sizes: BTreeMap::new(), listing: BTreeMap::new(), stats: Some(stats), error: None }).await;
    // The counts and the exec bias of older builds are dropped on load.
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved["reliability"] = json!({"p": {"handed": 1, "reported": 1}});
    saved["errors"]["p/exec/c"] = json!({"n": 3, "sum": 6.0, "sumsq": 12.0});
    std::fs::write(&file, saved.to_string()).unwrap();
    let again = kept_market(&dir);
    let g = again.lock();
    assert_eq!(g.ledger.errors.get("p/stage").map(|e| e.n), Some(1));
    assert!(g.ledger.errors.keys().all(|k| !k.contains("/exec")), "{:?}", g.ledger.errors);
    drop(g);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A provider with room is offered the award held longest elsewhere. It takes it only when it can
/// start now and finish sooner, and only once the holder gives it up.
#[tokio::test(start_paused = true)]
async fn a_held_award_moves_to_a_provider_with_room() {
    let m = Market::new("market");
    let (mut c, mut a, mut b) = (Peer::new(&m, "c"), Peer::new(&m, "a"), Peer::new(&m, "b"));
    let gpu = || Facts { consumables: [("gpu".to_string(), 1)].into(), ..Facts::default() };
    a.reg_as(gpu(), &[], None).await;
    let held = c.offer(set(json!({"resources": {"gpu": 1}}))).await;
    assert_eq!(a.expect_offer().await, held);
    a.bid(&held, Some(vals(&[("exec", 100.0), ("wait", 90.0)]))).await;
    assert_eq!(a.expect_award().await, held);
    let room = Msg::Room(RoomArgs { provider: "b".into(), cpus: 4, mem_mb: 8192 });
    b.send(&room).await; // not registered yet: ignored
    b.reg_as(gpu(), &[], None).await;

    // Free cores are no use while its one GPU is taken.
    let own = c.offer(set(json!({"resources": {"gpu": 1}, "to": "b"}))).await;
    assert_eq!(b.expect_offer().await, own);
    b.bid(&own, Some(t(5.0))).await;
    assert_eq!(b.expect_award().await, own);
    b.send(&room).await;
    b.settle(&own, Outcome::Kept { facts: vec![], sizes: BTreeMap::new(), listing: BTreeMap::new(), stats: None, error: None }).await;
    assert!(m.lock().promises[&held].moving.is_none());

    // A provider that goes away while it is asked is asked no longer.
    b.send(&room).await;
    assert_eq!(b.expect_offer().await, held);
    m.detach(b.link);
    assert!(m.lock().promises[&held].moving.is_none());
    let mut b = Peer::new(&m, "b");
    b.reg_as(gpu(), &[], None).await;

    // Finishing later is no reason to move.
    b.send(&room).await;
    assert_eq!(b.expect_offer().await, held);
    b.bid(&held, Some(vals(&[("exec", 120.0), ("wait", 0.0)]))).await;
    assert_eq!(b.event().await.phase, Phase::Awarded { provider: "a".into() });

    // Sooner and at once: the holder is asked, and its yes moves the award.
    b.send(&room).await;
    assert_eq!(b.expect_offer().await, held);
    b.bid(&held, Some(vals(&[("exec", 20.0), ("wait", 0.0)]))).await;
    let ask = a.next_env().await;
    assert_eq!(ask.msg().unwrap(), Msg::Release(PromiseRef { promise: held.clone() }));
    a.reply(&ask, Msg::Return(json!(true))).await;
    tokio::task::yield_now().await;
    assert_eq!(b.expect_award().await, held);
    assert_eq!(m.lock().promises[&held].phase, Phase::Awarded { provider: "b".into() });
}

/// A caller's offers posted close together are one batch; once all are final, the slower
/// provider of the two learns it runs longer. A job that mostly waited says nothing.
#[tokio::test(start_paused = true)]
async fn a_settled_batch_teaches_speed() {
    let m = Market::new("market");
    let (mut c, mut a, mut b) = (Peer::new(&m, "c"), Peer::new(&m, "a"), Peer::new(&m, "b"));
    a.reg(SUPPORTED, &[]).await;
    b.reg(SUPPORTED, &[]).await;
    let caller = Caller { node: "n".into(), session: Some("s".into()), project: None, scope: None };
    let mut ids = vec![];
    for (winner, cpu_s, wall_s) in [("a", 100.0, 100.0), ("b", 400.0, 400.0), ("b", 4.0, 400.0)] {
        let id = c.offer_as(set(json!({"est_s": 200.0})), Some(caller.clone())).await;
        let (win, lose) = if winner == "a" { (&mut a, &mut b) } else { (&mut b, &mut a) };
        assert_eq!(win.expect_offer().await, id);
        assert_eq!(lose.expect_offer().await, id);
        win.bid(&id, Some(vals(&[("exec", 10.0), ("speed", 1.0)]))).await;
        lose.bid(&id, Some(vals(&[("exec", 50.0), ("speed", 1.0)]))).await;
        assert_eq!(win.expect_award().await, id);
        lose.event().await;
        win.started(&id).await;
        ids.push((id, winner, cpu_s, wall_s));
    }
    for (id, winner, cpu_s, wall_s) in &ids {
        assert_eq!(m.lock().ledger.slowdown("b", &[Axis::Cpu]), 1.0, "nothing learned while the batch is open");
        let stats = RunStats { cpu_s: Some(*cpu_s), wall_s: Some(*wall_s), ..Default::default() };
        let outcome = Outcome::Kept { facts: vec![], sizes: BTreeMap::new(), listing: BTreeMap::new(), stats: Some(stats), error: None };
        let p = if *winner == "a" { &a } else { &b };
        p.settle(id, outcome).await;
    }
    let g = m.lock();
    assert!(g.ledger.slowdown("b", &[Axis::Cpu]) > 1.0 && g.ledger.slowdown("a", &[Axis::Cpu]) < 1.0);
}

#[tokio::test(start_paused = true)]
async fn jobs_list_what_is_open_and_what_just_ended() {
    let m = Market::new("n1");
    let (mut c, mut p) = (Peer::new(&m, "c"), Peer::new(&m, "far"));
    p.reg_as(Facts { apptainer: true, ..Facts::default() }, &[], Some("n2")).await;
    let caller = Caller { node: "n1".into(), session: Some("s".into()), project: Some("proj".into()), scope: None };
    let spec = json!({"script": "TOKEN=hush make", "stage": {"a.tsv": {}, "e.env": {}}, "env": {"stage": "e.env"}, "outputs": ["out/fit.rds", "out/fit.rds/**"]});
    let id = c.offer_as(set(json!({"steps": [{"op": "task", "props": {"contract": "c"}, "spec": spec}]})), Some(caller)).await;
    assert_eq!(p.expect_offer().await, id);
    let open = m.jobs().remove(0);
    assert_eq!((&open["phase"], &open["provider"], &open["estimate_s"], &open["started_at"]), (&json!("open"), &Value::Null, &Value::Null, &Value::Null));
    p.bid(&id, Some(vals(&[("stage", 50.0), ("exec", 90.0), ("return", 10.0)]))).await;
    assert_eq!(p.expect_award().await, id);
    p.started(&id).await;
    let mut run = m.jobs().remove(0);
    assert!(run["asked_at"].is_u64() && run["started_at"].is_u64());
    for at in ["asked_at", "started_at"] {
        run.as_object_mut().unwrap().remove(at);
    }
    assert_eq!(
        run,
        json!({"id": id, "title": "fit.rds from a.tsv", "node": "n1", "caller": {"node": "n1", "session": "s"}, "provider": "far",
               "provider_node": "n2", "phase": "started", "ended_at": null, "estimate_s": 100.0})
    );
    p.settle(&id, kept("o", "far", 1)).await;
    let ended = m.jobs().remove(0);
    assert!(ended["phase"] == "settled" && ended["provider"] == "far" && ended["ended_at"].is_u64() && ended["started_at"].is_u64());
    m.lock().promises.get_mut(&id).unwrap().ended_ms = Some(now_ms() - 3_700_000);
    assert_eq!(m.jobs(), Vec::<Value>::new());
}
