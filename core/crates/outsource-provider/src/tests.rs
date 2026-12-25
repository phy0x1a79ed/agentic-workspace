//! Provider behaviour over a real host loop with scripted jobs: no network, no real builds.

use crate::{Hosted, Provider, ProviderConfig};
use outsource_carrier::Link;
use outsource_proto::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

struct Mkt {
    tx: UnboundedSender<Envelope>,
    rx: UnboundedReceiver<Envelope>,
    serving: JoinHandle<()>,
}

impl Mkt {
    fn start(providers: Vec<Provider>) -> Mkt {
        let (tx, p_rx) = unbounded_channel();
        let (p_tx, rx) = unbounded_channel();
        let serving = tokio::spawn(Hosted::new(providers, vocab::Vocab::seeded()).serve(Link { tx: p_tx, rx: p_rx }));
        let m = Mkt { tx, rx, serving };
        m.send("providers", Msg::Vocab(VocabArgs { properties: Default::default(), consumables: Default::default(), presets: Default::default() }));
        m
    }

    fn send(&self, to: &str, msg: Msg) -> String {
        let env = Envelope::new("market", to, &msg);
        let id = env.id.clone();
        self.tx.send(env).unwrap();
        id
    }

    async fn wait<T>(&mut self, mut f: impl FnMut(&Envelope, Msg) -> Option<T>) -> T {
        loop {
            let env = tokio::time::timeout(Duration::from_secs(20), self.rx.recv())
                .await
                .expect("timed out waiting for the provider")
                .expect("link closed");
            if let Ok(m) = env.msg() {
                if let Some(t) = f(&env, m) {
                    return t;
                }
            }
        }
    }

    async fn bid(&mut self, to: &str, promise: &str, set: &OfferSet) -> BidArgs {
        self.send(to, Msg::Offer(OfferArgs { set: set.clone(), promise: Some(promise.into()), inbound: vec![], caller: None }));
        let (to, promise) = (to.to_string(), promise.to_string());
        self.wait(move |_, m| match m {
            Msg::Bid(b) if b.provider == to && b.promise == promise => Some(b),
            _ => None,
        })
        .await
    }

    fn award(&self, to: &str, promise: &str, set: &OfferSet) {
        self.send(to, Msg::Award(AwardArgs { promise: promise.into(), set: set.clone() }));
    }

    async fn settle(&mut self, promise: &str) -> Outcome {
        let promise = promise.to_string();
        self.wait(move |_, m| match m {
            Msg::Settle(s) if s.promise == promise => Some(s.outcome),
            _ => None,
        })
        .await
    }

    async fn run_to_start(&mut self, to: &str, promise: &str, set: &OfferSet) {
        self.bid(to, promise, set).await;
        self.award(to, promise, set);
        let promise = promise.to_string();
        self.wait(move |_, m| matches!(m, Msg::Started(a) if a.promise == promise).then_some(())).await
    }

    async fn run(&mut self, to: &str, promise: &str, set: &OfferSet) -> Outcome {
        self.bid(to, promise, set).await;
        self.award(to, promise, set);
        self.settle(promise).await
    }

    async fn ask(&mut self, to: &str, msg: Msg) -> Msg {
        let id = self.send(to, msg);
        self.wait(move |e, m| (e.reply_to.as_deref() == Some(&id)).then_some(m)).await
    }

    async fn status(&mut self, to: &str, promise: &str) -> Result<PromiseStatus, String> {
        match self.ask(to, Msg::Status(PromiseRef { promise: promise.into() })).await {
            Msg::Return(v) => Ok(serde_json::from_value(v).unwrap()),
            Msg::Raise(r) => Err(r.name),
            m => panic!("unexpected {m:?}"),
        }
    }
}

/// One core at 240 times mizar's speed: the default 40-minute `est` runs 10 s.
fn cfg(dir: &Path, id: &str) -> ProviderConfig {
    let fast = crate::speed::Profile { core: 240.0, parallel: 240.0, cores: 4, memory: 240.0, disk: 240.0 };
    crate::backend::write_json(&dir.join(id).join("speed.json"), &fast).unwrap();
    ProviderConfig { slots: 1, cpus: Some(4), state_dir: dir.join(id), ..ProviderConfig::new(id) }
}

/// A bid's time: the sum of its legs.
fn time(b: &BidArgs) -> f64 {
    let v = b.values.as_ref().expect("a bid");
    LEGS.iter().map(|l| v[*l]).sum()
}

fn error_of(o: &Outcome) -> Option<&str> {
    match o {
        Outcome::Kept { error, .. } => error.as_deref(),
        Outcome::Broken { message } => panic!("broken: {message}"),
    }
}

fn task(props: &[(&str, &str)], script: &str, inputs: Vec<Id>) -> Step {
    Step {
        op: "task".into(),
        props: props.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        inputs,
        slots: vec!["out".into()],
        spec: json!({"script": script, "outputs": ["*.txt"]}),
        to: None,
    }
}

fn set_of(steps: Vec<Step>) -> OfferSet {
    serde_json::from_value(json!({"steps": steps})).unwrap()
}

fn out_id(step: &Step) -> Id {
    step.slot_ids().remove(0).1
}

fn runs(count: &Path) -> usize {
    std::fs::read_to_string(count).map(|s| s.lines().count()).unwrap_or(0)
}

fn kept(o: &Outcome) -> (&Vec<Fact>, &std::collections::BTreeMap<Id, u64>, &std::collections::BTreeMap<Id, Vec<String>>) {
    match o {
        Outcome::Kept { facts, sizes, listing, .. } => (facts, sizes, listing),
        Outcome::Broken { message } => panic!("broken: {message}"),
    }
}

fn stats_of(o: &Outcome) -> Option<&RunStats> {
    match o {
        Outcome::Kept { stats, .. } => stats.as_ref(),
        Outcome::Broken { message } => panic!("broken: {message}"),
    }
}

fn kept_ids(o: &Outcome) -> Vec<Id> {
    kept(o).0.iter().filter_map(Fact::as_at).map(|(i, _)| i.to_string()).collect()
}

async fn until(path: &Path) {
    for _ in 0..400 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{} never appeared", path.display());
}

fn gate_script(dir: &Path, begun: &str, gate: &str, count: &str) -> String {
    format!(
        "echo x >> {c}; touch {b}; while [ ! -e {g} ]; do sleep 0.05; done; echo done > out.txt",
        c = dir.join(count).display(),
        b = dir.join(begun).display(),
        g = dir.join(gate).display()
    )
}

fn write_library(root: &Path, files: &[(&str, &str, &str)]) -> PathBuf {
    std::fs::create_dir_all(root.join("_metadata")).unwrap();
    let mut yml = String::from("manifest:\n");
    for (path, ver, bytes) in files {
        std::fs::write(root.join(path), bytes).unwrap();
        yml += &format!(
            "  {path}:\n    type: ref::db\n    props: {{op: task, contract: diamond-db, version: '{ver}'}}\n"
        );
    }
    let index = root.join("_metadata").join("index.yml");
    std::fs::write(&index, yml).unwrap();
    index
}

/// An apptainer that logs its arguments and `APPTAINER_TMPDIR`, makes `pull` wait while `<dir>/hold` exists then write the image, and runs `exec` plainly, except in an image of a `nobash` container.
fn fake_apptainer(dir: &Path) -> (PathBuf, PathBuf) {
    let (log, fake) = (dir.join("apptainer.log"), dir.join("apptainer"));
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\necho \"$@\" tmp=$APPTAINER_TMPDIR >> {log}\ncase \"$1\" in pull) while [ -e {hold} ]; do sleep 0.05; done; shift; [ \"$1\" = --force ] && shift; echo \"$2\" > \"$1\";; exec) shift; while :; do case \"$1\" in --bind) shift 2;; --*) shift;; *) break;; esac; done; if grep -q nobash \"$1\"; then echo no bash >&2; exit 255; fi; shift; exec \"$@\";; esac\n",
            log = log.display(),
            hold = dir.join("hold").display()
        ),
    )
    .unwrap();
    std::process::Command::new("chmod").arg("755").arg(&fake).status().unwrap();
    (log, fake)
}

fn ty(kv: &[(&str, &str)]) -> PropSet {
    props(kv.iter().copied())
}

/// A `prep` set staging one material by type, with `start` facts and an optional env stage.
fn prep_of(kv: &[(&str, &str)], start: Vec<Fact>) -> (OfferSet, Id) {
    let (t, id) = (ty(kv), instance_id(&ty(kv)));
    let step = Step {
        op: "prep".into(),
        props: ty(&[("contract", "outsource-prep")]),
        inputs: vec![id.clone()],
        slots: vec![],
        spec: json!({"stage": {"m": {"id": id, "type": t}}}),
        to: None,
    };
    let mut set = set_of(vec![step]);
    set.start = start;
    (set, id)
}

#[tokio::test]
async fn the_summary_shows_a_providers_capacity_and_its_running_jobs() {
    let d = tempfile::tempdir().unwrap();
    let mut c = cfg(d.path(), "p1");
    (c.cpus, c.mem_mb, c.ssh) = (Some(8), Some(16_000), Some("user@far".into()));
    let hosted = Hosted::new(vec![Provider::local(c)], Default::default());
    assert_eq!(hosted.summary(), vec![json!({"id": "p1", "ssh": "user@far", "slots": 1, "cpus": 8, "mem_mb": 16_000, "running": 0, "load": null})]);
}

#[tokio::test]
async fn a3_inputs_priced_from_the_nearest_place() {
    let d = tempfile::tempdir().unwrap();
    let p1 = Provider::local(cfg(d.path(), "p1"));
    let mut c2 = cfg(d.path(), "p2");
    c2.routes = [("p1".into(), "local".into()), ("far".into(), "user@far".into())].into();
    c2.bandwidth = 1e6;
    let mut c3 = cfg(d.path(), "p3");
    c3.routes = [("far".into(), "user@far".into())].into();
    c3.bandwidth = 1e6;
    let (p2, p3) = (Provider::local(c2), Provider::local(c3));
    let ids = p1.import(&write_library(&d.path().join("lib"), &[("data.txt", "1", "hello")])).await.unwrap();

    let mut set = set_of(vec![task(&[("contract", "use")], "true", ids.clone())]);
    set.start = vec![Fact::at(&ids[0], "p1"), Fact::at(&ids[0], "far")];
    set.size = Some(4_000_000);
    let mut m = Mkt::start(vec![p1, p2, p3]);
    let t = |b: BidArgs| time(&b);
    let (t1, t2, t3) = (t(m.bid("p1", "a", &set).await), t(m.bid("p2", "a", &set).await), t(m.bid("p3", "a", &set).await));
    assert_eq!(t1, 10.0, "holder pays nothing to fetch");
    assert!(t2 > t1 && t2 < 10.5, "p2 fetches from the local route, not from far: {t2}");
    assert!(t3 > 14.0, "p3 only reaches far: {t3}");
}

#[tokio::test]
async fn a4_build_then_place_end_to_end() {
    let d = tempfile::tempdir().unwrap();
    let mut c = cfg(d.path(), "alpha");
    c.routes = [("beta".into(), "local".into())].into();
    let dest = d.path().join("beta-ws");
    let build = task(&[("contract", "mk")], "echo hi > out.txt; echo noise > skip.dat", vec![]);
    let out = out_id(&build);
    let place = Step {
        op: "place".into(),
        props: Default::default(),
        inputs: vec![out.clone()],
        slots: vec![],
        spec: json!({"path": dest}),
        to: Some("beta".into()),
    };
    let set = set_of(vec![build, place.clone()]);
    let mut g = cfg(d.path(), "gamma");
    g.routes = [("alpha".into(), "local".into())].into();
    let mut m = Mkt::start(vec![Provider::local(c), Provider::local(g)]);
    let o = m.run("alpha", "p", &set).await;
    let (facts, sizes, listing) = kept(&o);
    let held_at = |at: &str| facts.iter().find(|f| f.as_at() == Some((out.as_str(), at))).and_then(Fact::path).map(PathBuf::from);
    assert!(held_at("alpha").unwrap().join("out.txt").exists());
    assert!(sizes[&out] > 0);
    assert_eq!(listing[&out], vec!["out.txt".to_string()]);
    // Every leg is timed; the run itself is measured where GNU time exists.
    let s = stats_of(&o).unwrap();
    assert!(s.stage_s.is_some() && s.exec_s.is_some() && s.return_s.is_some(), "{s:?}");
    assert_eq!(s.max_rss_kb.is_some_and(|k| k > 0) && s.cpu_s.is_some() && s.wall_s.is_some(), Path::new("/usr/bin/time").exists(), "{s:?}");
    let placed: Vec<_> = std::fs::read_dir(&dest).unwrap().flatten().collect();
    assert!(placed.len() == 1 && placed[0].path() == held_at("beta").unwrap() && placed[0].path().join("out.txt").exists());

    // A provider that never held `out` fetches it from the path in the settled facts, with no `src`.
    let elsewhere = d.path().join("gamma-ws");
    let mut again = set_of(vec![Step { spec: json!({"path": elsewhere}), to: Some("gamma".into()), ..place }]);
    again.start = facts.clone();
    m.run("gamma", "q", &again).await;
    assert!(held_at("alpha").map(|p| elsewhere.join(p.file_name().unwrap()).join("out.txt")).unwrap().exists());

    // `files` places only the listed outputs, at their relative paths, with no wrapper directory.
    let flat_dest = d.path().join("beta-files");
    let mut flat = set.clone();
    flat.steps[1].spec = json!({"path": flat_dest, "files": true});
    let reused = m.run("alpha", "r", &flat).await;
    assert!(stats_of(&reused).is_none_or(|s| s.exec_s.is_none()), "a reused result did not run");
    assert!(flat_dest.join("out.txt").exists() && !flat_dest.join("skip.dat").exists());
}

#[tokio::test]
async fn a5_imports_agree_across_providers_and_rebuilds_hit() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (Provider::local(cfg(d.path(), "a")), Provider::local(cfg(d.path(), "b")));
    let (la, lb) = (d.path().join("la"), d.path().join("lb"));
    let ia = write_library(&la, &[("db.dmnd", "2.1", "AAAA")]);
    let ib = write_library(&lb, &[("db.dmnd", "2.1", "BBBBBBBB")]);
    std::fs::File::options().write(true).open(la.join("db.dmnd")).unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1000)).unwrap();
    let (ida, idb) = (a.import(&ia).await.unwrap(), b.import(&ib).await.unwrap());
    assert_eq!(ida, idb, "same declared set, same id; mtime and bytes never enter identity");

    let count = d.path().join("count");
    let rebuild = |ver: &str| {
        set_of(vec![task(&[("contract", "diamond-db"), ("version", ver)], &format!("echo x >> {}", count.display()), vec![])])
    };
    let mut m = Mkt::start(vec![a, b]);
    for who in ["a", "b"] {
        let bid = m.bid(who, "p", &rebuild("2.1")).await;
        assert_eq!(bid.hit, Some(Hit::Done));
        assert_eq!((time(&bid), bid.values.unwrap()[UTILIZATION]), (0.0, 1.0));
    }
    m.award("b", "p", &rebuild("2.1"));
    let o = m.settle("p").await;
    assert_eq!(kept_ids(&o), ida);
    assert_eq!(kept(&o).1[&ida[0]], 8, "true size comes from the filesystem");
    assert_eq!(runs(&count), 0);
    assert_eq!(m.bid("a", "q", &rebuild("2.2")).await.hit, None, "another declared version is another thing");
}

#[tokio::test]
async fn a6_subset_hits_downstream_ids_chain_and_looser_never_answers_stricter() {
    let d = tempfile::tempdir().unwrap();
    let (ca, cb, cc) = (d.path().join("ca"), d.path().join("cb"), d.path().join("cc"));
    let echo = |c: &Path| format!("echo x >> {}; echo r > out.txt", c.display());
    let a1 = task(&[("contract", "checkm2"), ("version", "1.0.2")], &echo(&ca), vec![]);
    let b1 = task(&[("contract", "report")], &echo(&cb), vec![out_id(&a1)]);
    let (a1id, b1id) = (out_id(&a1), out_id(&b1));
    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "p"))]);
    let first = m.run("p", "one", &set_of(vec![a1, b1])).await;
    assert_eq!(kept_ids(&first), vec![a1id.clone(), b1id.clone()]);

    let a2 = task(&[("contract", "checkm2")], &echo(&ca), vec![]);
    let b2 = task(&[("contract", "report")], &echo(&cb), vec![out_id(&a2)]);
    assert_ne!(out_id(&a2), a1id);
    let second = set_of(vec![a2, b2]);
    assert_eq!(m.bid("p", "two", &second).await.hit, Some(Hit::Done));
    m.award("p", "two", &second);
    assert_eq!(kept_ids(&m.settle("two").await), vec![a1id, b1id], "downstream steps share ids");
    assert_eq!((runs(&ca), runs(&cb)), (1, 1));

    let loose = set_of(vec![task(&[("contract", "lint")], &echo(&cc), vec![])]);
    m.run("p", "loose", &loose).await;
    let strict = set_of(vec![task(&[("contract", "lint"), ("version", "2")], &echo(&cc), vec![])]);
    assert_eq!(m.bid("p", "strict", &strict).await.hit, None);
    m.award("p", "strict", &strict);
    m.settle("strict").await;
    assert_eq!(runs(&cc), 2);
}

#[tokio::test]
async fn a7_relaxed_offer_during_a_run_waits_for_it_instead_of_running_again() {
    let d = tempfile::tempdir().unwrap();
    let script = gate_script(d.path(), "begun", "gate", "count");
    let exact = task(&[("contract", "tool"), ("version", "1")], &script, vec![]);
    let eid = out_id(&exact);
    let mut exact = set_of(vec![exact]);
    exact.est_s = 4800.0;
    let relaxed = set_of(vec![task(&[("contract", "tool")], &script, vec![])]);
    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "p"))]);
    m.bid("p", "e", &exact).await;
    m.award("p", "e", &exact);
    until(&d.path().join("begun")).await;

    let b = m.bid("p", "r", &relaxed).await;
    assert_eq!(b.hit, Some(Hit::InFlight));
    let t = time(&b);
    assert!(t > 0.0 && t <= 20.0, "the run's remaining time: {t}");
    m.award("p", "r", &relaxed);
    std::fs::write(d.path().join("gate"), "").unwrap();
    let (oe, or) = (m.settle("e").await, m.settle("r").await);
    assert_eq!(kept_ids(&or), vec![eid.clone()]);
    assert_eq!(kept_ids(&oe), vec![eid]);
    assert_eq!(runs(&d.path().join("count")), 1);
}

/// Open bids never stack: only a won job loads the next quote, by the core-seconds it has left
/// once its cores are taken. A cpu range is granted from the free cores and runs that much faster.
#[tokio::test]
async fn a11_price_follows_won_jobs_and_cpu_grants() {
    let d = tempfile::tempdir().unwrap();
    let mut m = Mkt::start(vec![Provider::local(ProviderConfig { cpus: Some(1), ..cfg(d.path(), "p") })]);
    let one = |n: &str| set_of(vec![task(&[("contract", n)], "true", vec![])]);
    let t = |b: BidArgs| time(&b);
    let gated = set_of(vec![task(&[("contract", "g")], &gate_script(d.path(), "begun", "gate", "count"), vec![])]);
    assert_eq!(t(m.bid("p", "1", &gated).await), 10.0);
    assert_eq!(t(m.bid("p", "2", &one("b")).await), 10.0, "an open bid adds nothing");
    m.send("p", Msg::Event(PromiseStatus { promise: "2".into(), phase: Phase::Awarded { provider: "other".into() }, life: None, caller: None }));
    m.award("p", "1", &gated);
    until(&d.path().join("begun")).await;
    let queued = t(m.bid("p", "3", &one("c")).await);
    assert!(queued > 10.0 && queued <= 20.0, "waits out the won job: {queued}");
    std::fs::write(d.path().join("gate"), "").unwrap();
    m.settle("1").await;

    let sized = |n: u32| Provider::local(ProviderConfig { cpus: Some(n), ..cfg(d.path(), &format!("c{n}")) });
    let mut m = Mkt::start(vec![sized(8), sized(16)]);
    let mut ranged = one("r");
    ranged.resources = serde_json::from_value(json!({"cpus": {"min": 2, "max": 16}})).unwrap();
    let (on8, on16) = (t(m.bid("c8", "5", &ranged).await), t(m.bid("c16", "5", &ranged).await));
    assert_eq!((on8, on16), (10.0 / 8.0, 10.0 / 16.0));
    let mut exact = one("e");
    exact.resources = Resources::of([("cpus", 8)]);
    assert_eq!((t(m.bid("c8", "6", &exact).await), t(m.bid("c16", "6", &exact).await)), (1.25, 1.25));
}

/// A bid runs at the profile's speed for the axes the job is bottlenecked by, and its cpu speed
/// falls from one core alone toward all cores busy as the grant fills the machine.
#[tokio::test]
async fn a_bid_prices_the_profile_of_its_bottleneck_and_cores_in_use() {
    let d = tempfile::tempdir().unwrap();
    let c = cfg(d.path(), "q");
    let profile = crate::speed::Profile { core: 480.0, parallel: 240.0, cores: 4, memory: 60.0, disk: 240.0 };
    crate::backend::write_json(&d.path().join("q").join("speed.json"), &profile).unwrap();
    let mut m = Mkt::start(vec![Provider::local(c)]);
    let mut job = set_of(vec![task(&[("contract", "s")], "true", vec![])]);
    assert_eq!(time(&m.bid("q", "1", &job).await), 5.0, "one core alone");
    job.bottleneck = vec![Axis::Memory];
    assert_eq!(time(&m.bid("q", "2", &job).await), 40.0);
    job.bottleneck = vec![];
    job.resources = Resources::of([("cpus", 4)]);
    assert_eq!(time(&m.bid("q", "3", &job).await), 2.5, "four cores, all busy");
}

/// A shared host counts memory as well as cores: an award that does not fit is held, priced
/// with the wait, and starts when the job before it ends; a held award can be released, and a
/// host left with free cores says so. A set that runs nothing takes no room and waits for none.
#[tokio::test]
async fn an_award_that_does_not_fit_is_held_until_room_frees() {
    let d = tempfile::tempdir().unwrap();
    let mut m = Mkt::start(vec![Provider::local(ProviderConfig { mem_mb: Some(4096), ..cfg(d.path(), "p") })]);
    let big = |tag: &str, script: String| {
        let mut s = set_of(vec![task(&[("contract", tag)], &script, vec![])]);
        s.resources = Resources::of([("mem_mb", 3000)]);
        s
    };
    let first = big("a", gate_script(d.path(), "begun", "gate", "count"));
    m.run_to_start("p", "1", &first).await;
    until(&d.path().join("begun")).await;
    let second = big("b", "echo b > out.txt".into());
    let bid = m.bid("p", "2", &second).await;
    assert!(bid.values.as_ref().unwrap()[WAIT] > 9.0, "the bid waits out the first job: {bid:?}");
    m.award("p", "2", &second);
    let third = big("c", "echo c > out.txt".into());
    m.bid("p", "3", &third).await;
    m.award("p", "3", &third);
    let life = m.status("p", "2").await.unwrap().life.unwrap();
    assert_eq!((life["backend"].as_str(), life["ahead"].as_u64()), (Some("held"), Some(0)));
    assert_eq!(m.ask("p", Msg::Release(PromiseRef { promise: "3".into() })).await, Msg::Return(json!(true)));
    assert_eq!(m.ask("p", Msg::Release(PromiseRef { promise: "1".into() })).await, Msg::Return(json!(false)), "a started job stays");
    let db = d.path().join("db");
    std::fs::write(&db, "DB").unwrap();
    let (prep, _) = prep_of(&[("db", "here")], vec![Fact::at_path(&instance_id(&ty(&[("db", "here")])), "p", &db.to_string_lossy())]);
    assert_eq!(error_of(&m.run("p", "4", &prep).await), None, "a prep passes the held job");
    std::fs::write(d.path().join("gate"), "").unwrap();
    m.settle("1").await;
    let room = m.wait(|_, msg| if let Msg::Room(r) = msg { Some(r) } else { None }).await;
    assert_eq!((room.cpus, room.mem_mb), (3, 1096), "the held job took its room first");
    m.settle("2").await;
    let room = m.wait(|_, msg| if let Msg::Room(r) = msg { Some(r) } else { None }).await;
    assert_eq!((room.cpus, room.mem_mb), (4, 4096));
    assert!(m.status("p", "3").await.unwrap().phase.is_final(), "the released award never runs here");
}

/// The job gets its granted cores in the thread variables and runs under the provider's prelude
/// and the wraps of the resources it counts; it is handed over (`started`) before it settles, with each leg timed.
#[tokio::test]
async fn a_job_runs_with_its_grant_prelude_and_wrap_and_times_its_legs() {
    let d = tempfile::tempdir().unwrap();
    let mut c = cfg(d.path(), "p");
    c.prelude = vec!["export FROM_PRELUDE=yes".into()];
    c.wrap = [("cpus", "env WRAPPED={cpus} {cmd}"), ("gpu", "false {cmd}")].map(|(k, v)| (k.into(), v.into())).into();
    let mut set = set_of(vec![task(&[("contract", "threads")], "echo $OUTSOURCE_CPUS $OMP_NUM_THREADS $FROM_PRELUDE $WRAPPED | tee out.txt", vec![])]);
    set.resources = serde_json::from_value(json!({"cpus": {"min": 2, "max": 3}})).unwrap();
    let mut m = Mkt::start(vec![Provider::local(c)]);
    m.bid("p", "j", &set).await;
    m.award("p", "j", &set);
    let started = m.wait(|_, msg| match msg {
        Msg::Started(s) => Some(s.promise),
        Msg::Settle(_) => panic!("settled before handover"),
        _ => None,
    });
    assert_eq!(started.await, "j");
    let o = m.settle("j").await;
    let dir = kept(&o).0.iter().find_map(Fact::path).map(PathBuf::from).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("out.txt")).unwrap().trim(), "3 3 yes 3");
    let stats = stats_of(&o).unwrap();
    assert!(stats.stage_s.is_some() && stats.exec_s.is_some(), "{stats:?}");
    // The settle carries what the job printed, and so does a result reused from it.
    assert_eq!((stats.exit, stats.log.as_deref()), (Some(0), Some("3 3 yes 3\n")));
    let again = m.run("p", "again", &set).await;
    let stats = stats_of(&again).unwrap();
    assert_eq!((stats.exec_s, stats.exit, stats.log.as_deref()), (None, Some(0), Some("3 3 yes 3\n")));
}

#[tokio::test]
async fn a11_a19_declines() {
    let d = tempfile::tempdir().unwrap();
    let mut nocargo = cfg(d.path(), "nocargo");
    nocargo.cargo = Some(d.path().join("missing-cargo"));
    let mut noapp = cfg(d.path(), "noapp");
    noapp.apptainer = Some(d.path().join("missing-apptainer"));
    let small = ProviderConfig {
        cpus: Some(2),
        mem_mb: Some(1000),
        consumables: [("gpu".into(), 0)].into(),
        clearance: 1,
        ssh: Some("cluster".into()),
        ..cfg(d.path(), "small")
    };
    let mut po = cfg(d.path(), "po");
    po.placement_only = true;
    po.routes = [("src".into(), "local".into()), ("dest".into(), "local".into())].into();
    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "p")), Provider::local(nocargo), Provider::local(noapp), Provider::local(po), Provider::local(small)]);

    let mut weird = task(&[], "true", vec![]);
    weird.op = "frobnicate".into();
    let b = m.bid("p", "1", &set_of(vec![weird])).await;
    assert!(b.values.is_none() && b.reason.unwrap().contains("unknown op"));

    let cargo = Step {
        op: "cargo".into(),
        props: Default::default(),
        inputs: vec![],
        slots: vec!["bin".into()],
        spec: json!({"git": "g", "rev": "r", "bin": "b"}),
        to: None,
    };
    let b = m.bid("nocargo", "2", &set_of(vec![cargo])).await;
    assert_eq!(b.reason.as_deref(), Some("no cargo"));

    let mut in_env = task(&[], "true", vec![]);
    in_env.spec = json!({"script": "true", "stage": {"e.env": {"id": "e"}}, "env": {"stage": "e.env", "container": "docker://x/y:1"}});
    let b = m.bid("noapp", "5", &set_of(vec![in_env])).await;
    assert_eq!(b.reason.as_deref(), Some("no apptainer"));

    let mut big = set_of(vec![task(&[], "true", vec![])]);
    big.clearance = 1;
    big.resources = Resources::of([("cpus", 8), ("mem_mb", 500)]);
    assert_eq!(m.bid("small", "6", &big).await.reason.as_deref(), Some("needs 8 cpus, has 2"));
    big.resources = Resources::of([("cpus", 2), ("mem_mb", 4096)]);
    assert_eq!(m.bid("small", "7", &big).await.reason.as_deref(), Some("needs 4096 mem_mb, has 1000"));
    big.resources = Resources::of([("gpu", 1)]);
    assert_eq!(m.bid("small", "8", &big).await.reason.as_deref(), Some("needs 1 gpu, has 0"));
    assert_eq!(m.bid("p", "9", &big).await.reason.as_deref(), Some("has no gpu"));
    // `small` is a cluster: clearance 1, and no internet over its ssh unless its config says so.
    (big.clearance, big.resources) = (0, Resources::of([("mem_mb", 500)]));
    assert_eq!(m.bid("small", "10", &big).await.reason.as_deref(), Some("needs clearance 1"));
    (big.clearance, big.internet) = (1, true);
    assert_eq!(m.bid("small", "11", &big).await.reason.as_deref(), Some("no internet"));
    assert!(m.bid("p", "12", &big).await.values.is_some(), "a local provider has internet");

    let b = m.bid("po", "3", &set_of(vec![task(&[], "true", vec![])])).await;
    assert!(b.values.is_none(), "placement-only declines compute");
    let place = Step {
        op: "place".into(),
        props: Default::default(),
        inputs: vec!["x".into()],
        slots: vec![],
        spec: json!({"path": "/tmp/x"}),
        to: Some("dest".into()),
    };
    let mut set = set_of(vec![place]);
    set.start = vec![Fact::at("x", "src")];
    assert!(m.bid("po", "4", &set).await.values.is_some());
}

#[tokio::test]
async fn a12_a20_a_job_outlives_its_provider_and_the_new_one_settles_it() {
    let d = tempfile::tempdir().unwrap();
    let step = task(&[("contract", "slow")], &gate_script(d.path(), "begun", "gate", "count"), vec![]);
    let (id, set) = (out_id(&step), set_of(vec![step]));
    let p1 = Provider::local(cfg(d.path(), "p"));
    let mut m = Mkt::start(vec![p1.clone()]);
    m.bid("p", "j", &set).await;
    m.award("p", "j", &set);
    until(&d.path().join("begun")).await;
    let st = m.status("p", "j").await.unwrap();
    assert!(matches!(st.phase, Phase::Started { .. }) && st.life.is_some());
    assert_eq!(m.status("p", "nope").await.unwrap_err(), raise::UNKNOWN_PROMISE);

    p1.shutdown();
    m.serving.abort();
    let p2 = Provider::local(cfg(d.path(), "p"));
    let mut m = Mkt::start(vec![p2]);
    assert!(matches!(m.status("p", "j").await.unwrap().phase, Phase::Started { .. }));
    std::fs::write(d.path().join("gate"), "").unwrap();
    let o = m.settle("j").await;
    assert_eq!(kept_ids(&o), vec![id]);
    assert!(matches!(m.status("p", "j").await.unwrap().phase, Phase::Settled { .. }));
    assert_eq!(runs(&d.path().join("count")), 1);
    assert_eq!(m.bid("p", "again", &set).await.hit, Some(Hit::Done), "instances survive a restart");
}

#[tokio::test]
async fn a20_a_job_that_finished_while_the_provider_was_down_is_recovered_from_its_exit_file() {
    let d = tempfile::tempdir().unwrap();
    let set = set_of(vec![task(&[("contract", "quick")], &gate_script(d.path(), "begun", "gate", "count"), vec![])]);
    let p1 = Provider::local(cfg(d.path(), "p"));
    let mut m = Mkt::start(vec![p1.clone()]);
    m.bid("p", "j", &set).await;
    m.award("p", "j", &set);
    until(&d.path().join("begun")).await;
    p1.shutdown();
    m.serving.abort();
    std::fs::write(d.path().join("gate"), "").unwrap();
    let exit = std::fs::read_dir(d.path().join("p/work")).unwrap().flatten().next().unwrap().path().join("exit");
    until(&exit).await;
    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "p"))]);
    let phase = loop {
        let phase = m.status("p", "j").await.unwrap().phase;
        if phase.is_final() {
            break phase;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert!(matches!(phase, Phase::Settled { .. }), "reported at the next status");
    assert_eq!(runs(&d.path().join("count")), 1);
}

#[tokio::test]
async fn a14_broken_leaves_the_index_alone_and_reviews_never_touch_instances() {
    let d = tempfile::tempdir().unwrap();
    let bad = set_of(vec![task(&[("contract", "bad")], "exit 3", vec![])]);
    let unstaged = {
        let mut s = task(&[("contract", "stage")], "true", vec![]);
        s.spec["stage"] = json!({"in": {"id": "nothing-holds-this"}});
        set_of(vec![s])
    };
    let good = set_of(vec![task(&[("contract", "good")], "echo ok > out.txt", vec![])]);
    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "p"))]);
    // A job that ran and failed is reported back as its result; one that could not stage never ran.
    let o = m.run("p", "bad", &bad).await;
    assert!(error_of(&o).is_some_and(|e| e.contains("exited 3")), "{o:?}");
    assert!(matches!(m.status("p", "bad").await.unwrap().phase, Phase::Settled { error: Some(_), .. }));
    let o = m.run("p", "unstaged", &unstaged).await;
    assert!(matches!(o, Outcome::Broken { .. }), "{o:?}");
    assert!(matches!(m.status("p", "unstaged").await.unwrap().phase, Phase::Failed { .. }));
    for (name, set) in [("bad", &bad), ("unstaged", &unstaged)] {
        assert_eq!(m.bid("p", &format!("{name}2"), set).await.hit, None, "{name} left no result");
    }
    m.run("p", "good", &good).await;
    for score in [0.5, 0.9] {
        let r = m.ask("p", Msg::Review(ReviewArgs { promise: "good".into(), scores: [("time".to_string(), score)].into() })).await;
        assert!(matches!(r, Msg::Return(Value::Null)));
    }
    assert_eq!(m.bid("p", "again", &good).await.hit, Some(Hit::Done), "a review never fails a result");
    let saved: Value = serde_json::from_slice(&std::fs::read(d.path().join("p/state.json")).unwrap()).unwrap();
    assert_eq!(saved["reviews"]["good"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a16_dispose_deletes_files_and_forgets_the_result() {
    let d = tempfile::tempdir().unwrap();
    let step = task(&[("contract", "tmp")], "echo hi > out.txt", vec![]);
    let (id, set) = (out_id(&step), set_of(vec![step]));
    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "p"))]);
    m.run("p", "j", &set).await;
    let work = std::fs::read_dir(d.path().join("p/work")).unwrap().flatten().next().unwrap().path();
    assert!(work.exists());
    let r = m.ask("p", Msg::Dispose(DisposeArgs { ids: vec![id, "unknown".into()], holder: None })).await;
    assert!(matches!(r, Msg::Return(Value::Null)));
    assert!(!work.exists());
    assert_eq!(m.bid("p", "again", &set).await.hit, None);
}

#[tokio::test]
async fn a17_one_link_hosts_two_providers() {
    let d = tempfile::tempdir().unwrap();
    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "a")), Provider::local(cfg(d.path(), "b"))]);
    let mut seen = vec![];
    for _ in 0..2 {
        seen.push(m.wait(|_, msg| if let Msg::Register(r) = msg { Some(r.provider) } else { None }).await);
    }
    seen.sort();
    assert_eq!(seen, ["a", "b"]);
    let set = set_of(vec![task(&[("contract", "x")], "true", vec![])]);
    m.send("b", Msg::Offer(OfferArgs { set, promise: Some("p".into()), inbound: vec![], caller: None }));
    let who = m.wait(|_, msg| if let Msg::Bid(b) = msg { Some(b.provider) } else { None }).await;
    assert_eq!(who, "b");
}

#[tokio::test]
async fn cargo_kind_builds_through_git_and_records_the_cargo_version() {
    let d = tempfile::tempdir().unwrap();
    let sh = |dir: &Path, cmd: &str| {
        let ok = std::process::Command::new("sh").arg("-c").arg(cmd).current_dir(dir).status().unwrap().success();
        assert!(ok, "{cmd}");
    };
    let repo = d.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    sh(&repo, "git init -q && echo x > f && git add f && git -c user.name=t -c user.email=t@t commit -qm c");
    let rev = String::from_utf8(std::process::Command::new("git").args(["rev-parse", "HEAD"]).current_dir(&repo).output().unwrap().stdout).unwrap();
    let fake = d.path().join("cargo");
    std::fs::write(&fake, "#!/bin/sh\ncase \"$1\" in --version) echo 'cargo 9.9.9-fake';; build) mkdir -p target/release; echo 1234 > target/release/hello;; esac\n").unwrap();
    sh(d.path(), "chmod 755 cargo");
    let mut c = cfg(d.path(), "p");
    c.cargo = Some(fake);
    let step = |extra: &[(&str, &str)]| {
        let mut props = vec![("contract", "hello-build")];
        props.extend_from_slice(extra);
        let mut s = task(&props, "", vec![]);
        s.op = "cargo".into();
        s.slots = vec!["bin".into()];
        s.spec = json!({"git": repo, "rev": rev.trim(), "bin": "hello"});
        set_of(vec![s])
    };
    let mut m = Mkt::start(vec![Provider::local(c)]);
    let o = m.run("p", "b", &step(&[])).await;
    let id = kept_ids(&o).remove(0);
    assert_eq!(kept(&o).1[&id], 5);
    assert_eq!(m.bid("p", "same", &step(&[("cargo", "cargo 9.9.9-fake")])).await.hit, Some(Hit::Done));
    assert_eq!(m.bid("p", "other", &step(&[("cargo", "cargo 1.0.0")])).await.hit, None);
}

#[tokio::test]
async fn env_tasks_share_one_image_by_container_price_its_pull_and_run_inside() {
    let d = tempfile::tempdir().unwrap();
    let (log, fake) = fake_apptainer(d.path());
    let mut c = cfg(d.path(), "p");
    c.apptainer = Some(fake);
    c.apptainer_tmp = Some(d.path().join("local-tmp"));
    c.apptainer_flags = [("gpu".into(), "--nv".into())].into();
    c.consumables = [("gpu".into(), 1)].into();
    let p = Provider::local(c);
    let ids = p.import(&write_library(&d.path().join("lib"), &[("e.env", "1", "container: docker://x/y:1\n"), ("f.env", "1", "container: docker://x/y:1\n")])).await.unwrap();
    // A material the caller's own provider holds is named by a `start` fact alone.
    let data = d.path().join("data.txt");
    std::fs::write(&data, "mine").unwrap();
    let job = |tag: &str, env: usize, script: &str| {
        let mut s = task(&[("job", tag)], "", vec![ids[env].clone(), "data".into()]);
        s.spec = json!({"script": script, "stage": {"e.env": {"id": ids[env]}, "data.txt": {"id": "data"}}, "outputs": ["out.txt"],
                        "env": {"stage": "e.env", "container": "docker://x/y:1", "bytes": 1_000_000_000}});
        let mut set = set_of(vec![s]);
        set.start = vec![Fact::at_path("data", "p", &data.to_string_lossy())];
        set
    };
    let mut m = Mkt::start(vec![p]);
    let cold = time(&m.bid("p", "cold", &job("a", 0, "cat data.txt > out.txt")).await);
    assert_eq!(cold, 110.0, "the estimate plus the image's size at the default rate");
    let lost = Phase::Failed { name: raise::CANCELLED.into(), message: String::new() };
    m.send("p", Msg::Event(PromiseStatus { promise: "cold".into(), phase: lost, life: None, caller: None }));
    let o = m.run("p", "a", &job("a", 0, "cat data.txt > out.txt")).await;
    let dir = kept(&o).0.iter().find_map(Fact::path).map(PathBuf::from).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("out.txt")).unwrap().trim(), "mine");
    let mut gpu = job("b", 1, "echo b > out.txt");
    gpu.resources = Resources::of([("gpu", 1)]);
    let warm = time(&m.bid("p", "warm", &gpu).await);
    assert_eq!(warm, 10.0, "another folder's `.env` with the same container finds the image held");
    m.run("p", "b", &gpu).await;

    let log = std::fs::read_to_string(&log).unwrap();
    let pulls: Vec<_> = log.lines().filter(|l| l.starts_with("pull")).collect();
    assert!(pulls.len() == 1 && pulls[0].ends_with(&format!("docker://x/y:1 tmp={}", d.path().join("local-tmp").display())), "{log}");
    let execs: Vec<_> = log.lines().filter(|l| l.starts_with("exec")).collect();
    assert!(execs.len() == 3 && execs[0].contains("--containall") && execs[0].contains("bash -c true") && !execs[1].contains("--nv"), "{log}");
    let sif = instance_id(&ty(&[("container", "docker://x/y:1")]));
    assert!(execs[2].starts_with("exec --nv ") && execs[2].contains(&format!("{sif}.sif bash -c echo b > out.txt")), "{log}");
}

#[tokio::test]
async fn concurrent_env_jobs_pull_one_image_once_with_apptainer_dirs_under_the_provider_root() {
    let d = tempfile::tempdir().unwrap();
    let (log, fake) = fake_apptainer(d.path());
    let mut c = cfg(d.path(), "p");
    c.apptainer = Some(fake);
    let p = Provider::local(c);
    let ids = p.import(&write_library(&d.path().join("lib"), &[("e.env", "1", "container: docker://x/y:1\n")])).await.unwrap();
    let job = |tag: &str| {
        let mut s = task(&[("job", tag)], "", ids.clone());
        s.spec = json!({"script": "echo $APPTAINER_DISABLE_CACHE $APPTAINER_TMPDIR > out.txt", "stage": {"e.env": {"id": ids[0]}}, "outputs": ["out.txt"],
                        "env": {"stage": "e.env", "container": "docker://x/y:1"}});
        set_of(vec![s])
    };
    let mut m = Mkt::start(vec![p]);
    std::fs::write(d.path().join("hold"), "").unwrap();
    let (a, b) = (job("a"), job("b"));
    for (n, set) in [("a", &a), ("b", &b)] {
        m.bid("p", n, set).await;
        m.award("p", n, set);
    }
    until(&log).await;
    std::fs::remove_file(d.path().join("hold")).unwrap();
    let mut settled = std::collections::BTreeMap::new();
    while settled.len() < 2 {
        let (p, o) = m.wait(|_, msg| match msg { Msg::Settle(s) => Some((s.promise, s.outcome)), _ => None }).await;
        settled.insert(p, o);
    }
    for o in settled.values() {
        let dir = kept(o).0.iter().find_map(Fact::path).map(PathBuf::from).unwrap();
        let env = d.path().join("p/env");
        assert_eq!(std::fs::read_to_string(dir.join("out.txt")).unwrap().trim(), format!("1 {}/tmp", env.display()));
    }
    let log = std::fs::read_to_string(&log).unwrap();
    assert_eq!(log.lines().filter(|l| l.starts_with("pull")).count(), 1, "{log}");
}

/// A job waiting for room pulls its image early: an image that cannot start `bash` is its result
/// while the host is still full, and no copy of that image stays.
#[tokio::test]
async fn a_held_job_with_a_broken_image_ends_before_its_turn() {
    let d = tempfile::tempdir().unwrap();
    let (log, fake) = fake_apptainer(d.path());
    let c = ProviderConfig { apptainer: Some(fake), cpus: Some(1), ..cfg(d.path(), "p") };
    let mut m = Mkt::start(vec![Provider::local(c)]);
    let busy = set_of(vec![task(&[("job", "busy")], &gate_script(d.path(), "begun", "gate", "count"), vec![])]);
    m.bid("p", "busy", &busy).await;
    m.award("p", "busy", &busy);
    until(&d.path().join("begun")).await;

    std::fs::write(d.path().join("hold"), "").unwrap();
    let mut s = task(&[("job", "bad")], "", vec![]);
    s.spec = json!({"script": "true", "outputs": [], "env": {"container": "docker://x/nobash:1"}});
    let bad = set_of(vec![s]);
    m.bid("p", "bad", &bad).await;
    m.award("p", "bad", &bad);
    until(&log).await;
    let life = m.status("p", "bad").await.unwrap().life.unwrap();
    assert_eq!((&life["doing"], &life["ahead"]), (&json!("pulling image"), &json!(0)));
    std::fs::remove_file(d.path().join("hold")).unwrap();
    assert!(error_of(&m.settle("bad").await).is_some_and(|e| e.contains("docker://x/nobash:1") && e.contains("no bash")));
    assert!(!m.status("p", "busy").await.unwrap().phase.is_final());
    let images = std::fs::read_dir(d.path().join("p/env")).unwrap().filter(|f| f.as_ref().unwrap().path().extension().is_some_and(|x| x == "sif")).count();
    assert_eq!(images, 0);
    std::fs::write(d.path().join("gate"), "").unwrap();
    m.settle("busy").await;
}

#[tokio::test]
async fn typed_outputs_are_held_by_type_and_a_prep_sees_them_in_flight_then_done() {
    let d = tempfile::tempdir().unwrap();
    let t = [("db", "uniref50"), ("release", "1")];
    let mut dl = task(&[("contract", "dl")], &format!("{}; echo db > db.dmnd", gate_script(d.path(), "begun", "gate", "count")), vec![]);
    dl.spec["typed"] = json!([{"path": "db.dmnd", "type": ty(&t)}]);
    let dl = set_of(vec![dl]);
    let (want, _) = prep_of(&[("db", "uniref50")], vec![]);
    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "p"))]);

    // While the download runs, a prep for its type waits on it: done at the remaining time.
    m.bid("p", "dl", &dl).await;
    m.award("p", "dl", &dl);
    until(&d.path().join("begun")).await;
    let flying = m.bid("p", "w", &want).await;
    assert_eq!(flying.hit, Some(Hit::InFlight));
    assert!(time(&flying) <= 10.0);
    std::fs::write(d.path().join("gate"), "").unwrap();
    let o = m.settle("dl").await;

    // Settled: the output is held under the type's id and a looser request hits it by subset.
    let held = instance_id(&ty(&t));
    let at = kept(&o).0.iter().find(|f| f.as_at() == Some((held.as_str(), "p"))).and_then(Fact::path).map(PathBuf::from).unwrap();
    assert_eq!(std::fs::read_to_string(at).unwrap().trim(), "db");
    let done = m.bid("p", "x", &want).await;
    assert_eq!((done.hit, time(&done)), (Some(Hit::Done), 0.0));
    let (other, _) = prep_of(&[("db", "nr")], vec![]);
    assert!(m.bid("p", "y", &other).await.values.is_none(), "an unheld type with no source is declined");
    assert_eq!(runs(&d.path().join("count")), 1);

    // A producer that makes no file at the typed path fails with that error, and leaves no type behind.
    let mut bad = task(&[("contract", "bad")], "echo x > out.txt", vec![]);
    bad.spec["typed"] = json!([{"path": "nope", "type": ty(&[("db", "never")])}]);
    assert!(error_of(&m.run("p", "bad", &set_of(vec![bad])).await).is_some_and(|e| e.contains("typed output")));
    assert!(m.bid("p", "z", &prep_of(&[("db", "never")], vec![]).0).await.values.is_none());
}

#[tokio::test]
async fn prep_stages_and_pulls_the_image_without_running_anything() {
    let d = tempfile::tempdir().unwrap();
    let (log, fake) = fake_apptainer(d.path());
    let mut c2 = cfg(d.path(), "p2");
    c2.routes = [("p1".into(), "local".into())].into();
    c2.apptainer = Some(fake);
    let (p1, p2) = (Provider::local(cfg(d.path(), "p1")), Provider::local(c2));
    let mut m = Mkt::start(vec![p1, p2]);

    // `import` registers what p1 already holds: by type, or by identity; a missing path is an error.
    let db = d.path().join("u.dmnd");
    std::fs::write(&db, "DB").unwrap();
    let folder = d.path().join("held");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("f"), "F").unwrap();
    let import = |items: Value| Msg::Import(serde_json::from_value(json!({"to": "p1", "materials": items})).unwrap());
    let Msg::Return(r) = m.ask("p1", import(json!([{"path": db, "type": {"db": "uniref50", "release": "1"}}, {"path": folder}]))).await else { panic!("imports") };
    let plain = crate::identify(&crate::Host::default(), &folder.to_string_lossy(), "p1", false).await.unwrap().id;
    assert_eq!(r["ids"], json!([instance_id(&ty(&[("db", "uniref50"), ("release", "1")])), plain]));
    let facts: Vec<Fact> = serde_json::from_value(r["facts"].clone()).unwrap();
    assert_eq!(facts[0].path(), Some(db.to_str().unwrap()));
    for bad in [json!([{"path": d.path().join("absent")}, {"path": db}]), json!([{"path": "rel"}])] {
        assert!(matches!(m.ask("p1", import(bad)).await, Msg::Raise(r) if r.name == raise::BAD_ARGS));
    }

    // The holder answers a looser type by subset with nothing to do.
    let (want, id) = prep_of(&[("db", "uniref50")], vec![]);
    assert_eq!(m.bid("p1", "h", &want).await.hit, Some(Hit::Done));

    // p2 stages it from p1 and pulls the env image, running no protocol.
    let (mut set, id2) = prep_of(&[("db", "uniref50"), ("release", "1")], vec![Fact::at_path(&instance_id(&ty(&[("db", "uniref50"), ("release", "1")])), "p1", &db.to_string_lossy())]);
    assert_ne!(id, id2);
    let env = d.path().join("e.env");
    std::fs::write(&env, "container: docker://x/y:1\n").unwrap();
    set.steps[0].spec["stage"]["e.env"] = json!({"id": "env1"});
    set.steps[0].spec["env"] = json!({"stage": "e.env", "container": "docker://x/y:1"});
    set.steps[0].inputs.push("env1".into());
    set.start.push(Fact::at_path("env1", "p1", &env.to_string_lossy()));
    assert_eq!(m.bid("p2", "cold", &set).await.hit, None);
    let o = m.run("p2", "stage", &set).await;
    let staged = kept(&o).0.iter().find_map(|f| f.path().filter(|p| p.ends_with("u.dmnd"))).map(PathBuf::from).unwrap();
    assert!(staged.starts_with(d.path().join("p2/held")) && std::fs::read_to_string(&staged).unwrap() == "DB");
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(log.lines().count() == 2 && log.starts_with("pull") && log.contains("bash -c true"), "one pull, checked, no protocol: {log}");
    assert_eq!(m.bid("p2", "warm", &set).await.hit, Some(Hit::Done));
}

/// A copy in flight is shared: a prep and two jobs that name the same material wait on the one
/// transfer, typed or not, and when the copier is cancelled one of the waiters takes over.
#[tokio::test]
async fn a_second_prep_of_a_typed_material_waits_on_the_transfer_in_flight() {
    let d = tempfile::tempdir().unwrap();
    // `p2` has no route to the holder, so each copy is a transfer asked of this test.
    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "p2"))]);
    let db = d.path().join("u.dmnd");
    std::fs::write(&db, "DB").unwrap();
    let t = [("db", "uniref50"), ("release", "1")];
    let typed = instance_id(&ty(&t));
    for (round, id, item) in [("typed", typed.as_str(), json!({"id": typed, "type": ty(&t)})), ("plain", "plain-id", json!({"id": "plain-id"}))] {
        let start = vec![Fact::at_path(id, "far", &db.to_string_lossy())];
        let (mut prep, _) = prep_of(&t, start.clone());
        prep.steps[0].inputs = vec![id.into()];
        prep.steps[0].spec["stage"]["m"] = item.clone();
        let job = |tag: &str| {
            let mut s = task(&[("job", tag), ("round", round)], "cat m > out.txt", vec![id.into()]);
            s.spec["stage"] = json!({"m": item.clone()});
            OfferSet { start: start.clone(), ..set_of(vec![s]) }
        };
        let name = |n: &str| format!("{round}-{n}");
        m.bid("p2", &name("prep"), &prep).await;
        m.award("p2", &name("prep"), &prep);
        let is_transfer = |e: &Envelope, msg: Msg| if let Msg::Transfer(a) = msg { Some((e.clone(), a)) } else { None };
        m.wait(is_transfer).await;
        for n in ["a", "b"] {
            let set = job(n);
            assert!(m.bid("p2", &name(n), &set).await.values.is_some());
            m.award("p2", &name(n), &set);
        }
        // Both jobs reached the provider and neither asked for a transfer of its own.
        assert!(m.status("p2", &name("b")).await.is_ok());
        m.ask("p2", Msg::Cancel(PromiseRef { promise: name("prep") })).await;
        let (ask, copy) = m.wait(is_transfer).await;
        std::fs::create_dir_all(&copy.dest).unwrap();
        std::fs::copy(&db, Path::new(&copy.dest).join("u.dmnd")).unwrap();
        m.tx.send(ask.reply(&Msg::Return(Value::Null))).unwrap();
        let mut left = vec![name("a"), name("b")];
        while !left.is_empty() {
            let (p, o) = m
                .wait(|_, msg| match msg {
                    Msg::Settle(s) => Some((s.promise, s.outcome)),
                    Msg::Transfer(a) => panic!("a second copy: {a:?}"),
                    _ => None,
                })
                .await;
            assert_eq!(error_of(&o), None);
            left.retain(|n| *n != p);
        }
    }
}

/// Every `Host` of one destination shares one cap on sessions, and transfers over one route
/// share a lower one, counted by a fake `ssh` that notes how many of it run at once.
#[tokio::test]
async fn ssh_sessions_and_transfers_are_capped_per_destination() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let (bin, live) = (d.path().join("bin"), d.path().join("live"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&live).unwrap();
    let ssh = format!(
        "#!/bin/sh\nwhile [ \"${{1#-}}\" != \"$1\" ]; do [ \"$1\" = -o ] && shift; shift; done\nh=$1; shift\ntouch {l}/$h.$$; ls {l} | grep -c \"^$h\\.\" >> {d}/$h.log; sleep 0.3\nsh -c \"$*\"; r=$?; rm {l}/$h.$$; exit $r\n",
        l = live.display(),
        d = d.path().display()
    );
    std::fs::write(bin.join("ssh"), ssh).unwrap();
    std::fs::set_permissions(bin.join("ssh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));
    let most = |h: &str| std::fs::read_to_string(d.path().join(format!("{h}.log"))).unwrap().lines().map(|l| l.trim().parse::<usize>().unwrap()).max().unwrap();

    let runs: Vec<_> = (0..10).map(|_| tokio::spawn(async { crate::Host::new(Some("capped".into())).sh("echo hi").await.unwrap() })).collect();
    for r in runs {
        assert_eq!(r.await.unwrap(), "hi\n");
    }
    assert_eq!(most("capped"), 4);

    let c = ProviderConfig { routes: [("far".into(), "farhost".into())].into(), ..cfg(d.path(), "p") };
    let mut m = Mkt::start(vec![Provider::local(c)]);
    let src = d.path().join("f");
    std::fs::write(&src, "x").unwrap();
    for i in 0..5 {
        let dest = d.path().join(format!("to{i}"));
        m.send("p", Msg::Transfer(TransferArgs { from: "p".into(), to: "far".into(), src: src.to_string_lossy().into(), dest: dest.to_string_lossy().into(), files: vec![], via: None }));
    }
    for _ in 0..5 {
        let reply = m.wait(|e, msg| e.reply_to.is_some().then_some(msg)).await;
        assert_eq!(reply, Msg::Return(Value::Null));
    }
    assert_eq!(most("farhost"), 2);
}

/// An image staged as one of the job's materials runs as it is: no pull, the staged file is the image.
#[tokio::test]
async fn a_staged_image_runs_without_a_pull() {
    let d = tempfile::tempdir().unwrap();
    let (log, fake) = fake_apptainer(d.path());
    let mut c = cfg(d.path(), "p");
    c.apptainer = Some(fake);
    let (env, sif) = (d.path().join("rust.env"), d.path().join("rust.sif"));
    std::fs::write(&env, "container: rust.sif\n").unwrap();
    std::fs::write(&sif, "image").unwrap();
    let mut s = task(&[("job", "staged")], "", vec!["env".into(), "sif".into()]);
    s.spec = json!({"script": "echo built > out.txt", "stage": {"rust.env": {"id": "env"}, "rust.sif": {"id": "sif"}}, "outputs": ["out.txt"],
                    "env": {"stage": "rust.env", "image": "rust.sif"}});
    let mut set = set_of(vec![s]);
    set.start = vec![Fact::at_path("env", "p", &env.to_string_lossy()), Fact::at_path("sif", "p", &sif.to_string_lossy())];
    let mut m = Mkt::start(vec![Provider::local(c)]);
    assert_eq!(time(&m.bid("p", "q", &set).await), 10.0, "no pull is priced");
    let o = m.run("p", "j", &set).await;
    assert_eq!(error_of(&o), None);
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(!log.contains("pull") && log.contains(&format!("{} bash -c echo built", sif.display())), "{log}");
}

/// An archive from `docker save` crosses this provider's own route once and is converted once, by a
/// prep as by a job, so the jobs after it run with the source gone.
#[tokio::test]
async fn an_archive_is_fetched_and_converted_once() {
    let d = tempfile::tempdir().unwrap();
    let (log, fake) = fake_apptainer(d.path());
    let c = ProviderConfig { apptainer: Some(fake), routes: [("src".into(), "local".into())].into(), ..cfg(d.path(), "p") };
    let mut m = Mkt::start(vec![Provider::local(c)]);
    let archive = d.path().join("py.oci");
    std::fs::write(&archive, "layers").unwrap();
    for tag in ["prep", "a", "b"] {
        let mut s = task(&[("job", tag)], "", vec!["py".into()]);
        if tag == "prep" {
            (s.op, s.slots) = ("prep".into(), vec![]);
        }
        s.spec = json!({"script": format!("echo {tag} > out.txt"), "stage": {"py.oci": {"id": "py"}}, "outputs": ["out.txt"], "env": {"image": "py.oci", "archive": true}});
        let set = OfferSet { start: vec![Fact::at_path("py", "src", &archive.to_string_lossy())], ..set_of(vec![s]) };
        assert_eq!(error_of(&m.run("p", tag, &set).await), None);
        let _ = std::fs::remove_file(&archive);
    }
    let log = std::fs::read_to_string(&log).unwrap();
    let pulls: Vec<_> = log.lines().filter(|l| l.starts_with("pull")).collect();
    let held = d.path().join("p/held/py/py.oci");
    assert!(pulls.len() == 1 && pulls[0].contains(&format!("docker-archive:{}", held.display())), "{log}");
    assert!(log.contains(&format!("{} bash -c echo b", d.path().join("p/env").join(instance_id(&ty(&[("container", "py")]))).display().to_string() + ".sif")), "{log}");
}

/// A container file that a job brought goes 14 days after its last job, and the next job brings it
/// again. One that a prep staged stays.
#[tokio::test]
async fn an_unused_container_file_is_swept_unless_a_prep_staged_it() {
    let d = tempfile::tempdir().unwrap();
    let (_, fake) = fake_apptainer(d.path());
    let c = ProviderConfig { apptainer: Some(fake), routes: [("src".into(), "local".into())].into(), ..cfg(d.path(), "p") };
    let set = |id: &str, op: &str, tag: &str| {
        let sif = d.path().join(format!("{id}.sif"));
        std::fs::write(&sif, "image").unwrap();
        let mut s = task(&[("job", tag)], "", vec![id.into()]);
        s.spec = json!({"script": "echo x > out.txt", "stage": {"c.sif": {"id": id}}, "outputs": ["out.txt"], "env": {"image": "c.sif"}});
        if op == "prep" {
            (s.op, s.slots) = ("prep".into(), vec![]);
        }
        OfferSet { start: vec![Fact::at_path(id, "src", &sif.to_string_lossy())], ..set_of(vec![s]) }
    };
    let p1 = Provider::local(c.clone());
    let mut m = Mkt::start(vec![p1.clone()]);
    for (id, op, tag) in [("old", "task", "a"), ("new", "task", "b"), ("ahead", "prep", "c"), ("ahead", "task", "d")] {
        assert_eq!(error_of(&m.run("p", tag, &set(id, op, tag)).await), None);
    }
    p1.shutdown();
    m.serving.abort();
    let file = d.path().join("p/state.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["used"].as_object().unwrap().keys().collect::<Vec<_>>(), ["new", "old"]);
    saved["used"]["old"] = json!(1);
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();

    let mut m = Mkt::start(vec![Provider::local(c)]);
    let held = |id: &str| d.path().join("p/held").join(id).exists();
    for _ in 0..200 {
        if !held("old") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!held("old") && held("new") && held("ahead"));
    assert_eq!(error_of(&m.run("p", "again", &set("old", "task", "again")).await), None);
    assert!(held("old"));
}

/// A promise that ended more than 7 days ago leaves state with its work dir; a newer one stays,
/// and so does a record stored before scoring replaced `axes` and `picker`
/// or before awards were held.
#[tokio::test]
async fn finished_promises_are_pruned_after_seven_days_and_old_records_still_load() {
    let d = tempfile::tempdir().unwrap();
    let set = set_of(vec![task(&[("contract", "old")], "echo x > out.txt", vec![])]);
    let p1 = Provider::local(cfg(d.path(), "p"));
    let mut m = Mkt::start(vec![p1.clone()]);
    m.run("p", "old", &set).await;
    m.run("p", "new", &set_of(vec![task(&[("contract", "new")], "echo y > out.txt", vec![])])).await;
    p1.shutdown();
    m.serving.abort();
    let file = d.path().join("p/state.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved["promises"]["old"]["ended"] = json!(1);
    let mut legacy = saved["promises"]["new"].clone();
    for new in ["ended", "load"] {
        legacy.as_object_mut().unwrap().remove(new);
    }
    legacy["set"]["axes"] = json!([{"name": "time", "weight": 1.0}]);
    legacy["set"]["picker"] = json!("robust-z");
    saved["promises"]["legacy"] = legacy;
    saved.as_object_mut().unwrap().remove("held");
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    let old_dir = d.path().join("p/work/old-0");
    assert!(old_dir.exists());

    let mut m = Mkt::start(vec![Provider::local(cfg(d.path(), "p"))]);
    for _ in 0..200 {
        if !old_dir.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!old_dir.exists() && d.path().join("p/work/new-0").exists());
    assert_eq!(m.status("p", "old").await.unwrap_err(), raise::UNKNOWN_PROMISE);
    assert!(matches!(m.status("p", "legacy").await.unwrap().phase, Phase::Settled { .. }));
    assert_eq!(m.bid("p", "again", &set).await.hit, None, "the pruned result is gone from the index");
}
