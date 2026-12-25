use super::*;
use serde_json::json;

fn build_set() -> OfferSet {
    let build = Step {
        op: "cargo".into(),
        props: props([("contract", "cargo-build"), ("rev", "abc123"), ("target", "x86_64-unknown-linux-musl")]),
        inputs: vec![],
        slots: vec!["bin".into()],
        spec: json!({"git": "https://example.org/x.git", "rev": "abc123"}),
        to: None,
    };
    let bin = build.slot_ids()[0].1.clone();
    let place = Step {
        op: "place".into(),
        props: PropSet::new(),
        inputs: vec![bin],
        slots: vec![],
        spec: json!({"path": "/tmp/x"}),
        to: Some("mizar".into()),
    };
    serde_json::from_value(json!({"steps": [build, place]})).unwrap()
}

#[test]
fn every_msg_round_trips() {
    let set = build_set();
    let msgs = vec![
        Msg::Offer(OfferArgs { set: set.clone(), promise: None, inbound: vec![], caller: None }),
        Msg::Offer(OfferArgs { set: set.clone(), promise: Some("p1".into()), inbound: vec!["mizar".into()], caller: None }),
        Msg::Offer(OfferArgs {
            set: set.clone(),
            promise: None,
            inbound: vec![],
            caller: Some(Caller { node: "mizar".into(), session: Some("s1".into()), project: Some("awm".into()), scope: Some("outsource".into()) }),
        }),
        Msg::Status(PromiseRef { promise: "p1".into() }),
        Msg::Cancel(PromiseRef { promise: "p1".into() }),
        Msg::Dispose(DisposeArgs { ids: vec!["i1".into()], holder: Some("capella".into()) }),
        Msg::Import(ImportArgs {
            to: "capella".into(),
            materials: vec![ImportItem { path: "/db/u.dmnd".into(), ty: Some(props([("db", "uniref50")])) }, ImportItem { path: "/x".into(), ty: None }],
        }),
        Msg::Review(ReviewArgs { promise: "p1".into(), scores: [("completeness".into(), 0.9)].into() }),
        Msg::Watch(WatchArgs { promises: vec![] }),
        Msg::Register(RegisterArgs {
            provider: "sockeye".into(),
            versions: [1, 1],
            props: props([("cargo", "1")]),
            routes: vec!["altair".into()],
            facts: Facts { clearance: 1, consumables: [("cpus".into(), 32), ("gpu".into(), 4)].into(), apptainer: true, internet: false },
            ingress: Some(Ingress { node: "altair".into(), ssh: "sockeye".into() }),
        }),
        Msg::Transfer(TransferArgs {
            from: "mizar".into(),
            to: "sockeye".into(),
            src: "/w/in".into(),
            dest: "/h/held/i1".into(),
            files: vec!["a.txt".into()],
            via: Some(Ingress { node: "altair".into(), ssh: "sockeye".into() }),
        }),
        Msg::Bid(BidArgs {
            promise: "p1".into(),
            provider: "capella".into(),
            values: Some([("stage".into(), 1.0), ("exec".into(), 3.0), ("return".into(), 0.5), ("utilization".into(), 1.0)].into()),
            hit: Some(Hit::InFlight),
            reason: None,
        }),
        Msg::Bid(BidArgs { promise: "p1".into(), provider: "mizar".into(), values: None, hit: None, reason: Some("no cargo".into()) }),
        Msg::Started(StartedArgs { promise: "p1".into(), provider: "capella".into() }),
        Msg::Settle(SettleArgs {
            promise: "p1".into(),
            provider: "capella".into(),
            outcome: Outcome::Kept {
                facts: vec![Fact::at("i1", "capella")],
                sizes: [("i1".into(), 42)].into(),
                listing: [("i1".into(), vec!["a.faa".into()])].into(),
                stats: Some(RunStats { max_rss_kb: Some(2048), cpu_s: Some(1.5), wall_s: None, stage_s: Some(0.2), exec_s: Some(9.0), return_s: Some(0.1), exit: Some(0), log: Some("done\n".into()) }),
                error: Some("task exited 1: no scipy".into()),
            },
        }),
        Msg::PropertyAdd(PropertyAddArgs { name: "db".into(), description: "database".into(), values: Some(vec!["nr".into()]), consumable: false }),
        Msg::Properties(PropertiesArgs {}),
        Msg::Vocab(VocabArgs {
            properties: [("db".into(), vocab::Property { description: "database".into(), values: Some(vec!["nr".into()]), updated: 7 })].into(),
            consumables: ["fpga".to_string()].into(),
            presets: [("overnight".to_string(), vocab::Preset { description: "long".into(), weights: [("time".into(), 0.5)].into(), updated: 3 })].into(),
            images: [("py".to_string(), vocab::Image { description: "python".into(), container: "docker://python:3.12".into(), updated: 4 })].into(),
        }),
        Msg::Settle(SettleArgs { promise: "p1".into(), provider: "capella".into(), outcome: Outcome::Broken { message: "exit 1".into() } }),
        Msg::Award(AwardArgs { promise: "p1".into(), set }),
        Msg::Event(PromiseStatus { promise: "p1".into(), phase: Phase::Awarded { provider: "capella".into() }, life: None, caller: None }),
        Msg::PresetAdd(PresetAddArgs { name: "overnight".into(), description: "long jobs".into(), weights: [("time.spread".into(), 4.0)].into() }),
        Msg::Return(json!({"promise": "p1"})),
        raise_msg(raise::NO_BIDS, "nobody bid"),
        Msg::DoesNotUnderstand(DnuArgs { selector: "frob".into() }),
    ];
    for m in msgs {
        let line = Envelope::new("a", "b", &m).encode();
        let back = Envelope::decode(&line).unwrap();
        assert_eq!(back.msg().unwrap(), m, "{line}");
    }
}

#[test]
fn refusal_table() {
    let ok = Envelope::new("caller", "market", &Msg::Status(PromiseRef { promise: "p".into() }));
    let base = serde_json::to_value(&ok).unwrap();
    let with = |f: &dyn Fn(&mut Value)| {
        let mut v = base.clone();
        f(&mut v);
        v.to_string()
    };

    // An unknown envelope key is refused at decode.
    assert!(Envelope::decode(&with(&|v| v["extra"] = json!(1))).is_err());
    // An unknown args key is refused as BadArgs.
    let env = Envelope::decode(&with(&|v| v["args"]["extra"] = json!(1))).unwrap();
    assert!(matches!(env.msg(), Err(Refusal::BadArgs(_))));
    // An unknown key deep in an offer set is refused.
    let mut offer = serde_json::to_value(Envelope::new("c", "m", &Msg::Offer(OfferArgs { set: build_set(), promise: None, inbound: vec![], caller: None }))).unwrap();
    offer["args"]["set"]["steps"][0]["bogus"] = json!(true);
    assert!(matches!(Envelope::decode(&offer.to_string()).unwrap().msg(), Err(Refusal::BadArgs(_))));
    // An unknown selector is doesNotUnderstand.
    let env = Envelope::decode(&with(&|v| v["selector"] = json!("frob"))).unwrap();
    let r = env.msg().unwrap_err();
    assert_eq!(r, Refusal::DoesNotUnderstand("frob".into()));
    let reply = env.refusal_reply(&r);
    assert_eq!(reply.msg().unwrap(), Msg::DoesNotUnderstand(DnuArgs { selector: "frob".into() }));
    // A version outside the range raises UnsupportedVersion with the supported range.
    let env = Envelope::decode(&with(&|v| v["v"] = json!(99))).unwrap();
    let r = env.msg().unwrap_err();
    assert_eq!(r, Refusal::UnsupportedVersion);
    match env.refusal_reply(&r).msg().unwrap() {
        Msg::Raise(a) => {
            assert_eq!(a.name, raise::UNSUPPORTED_VERSION);
            assert_eq!(a.supported, Some(SUPPORTED));
        }
        m => panic!("{m:?}"),
    }
}

#[test]
fn reply_answers_its_ask() {
    let ask = Envelope::new("caller", "market", &Msg::Status(PromiseRef { promise: "p".into() }));
    let reply = ask.reply(&Msg::Return(json!(null)));
    assert_eq!(reply.reply_to.as_deref(), Some(ask.id.as_str()));
    assert_eq!((reply.v, reply.from.as_str(), reply.to.as_str()), (ask.v, "market", "caller"));
}

#[test]
fn offer_set_defaults() {
    let set: OfferSet = serde_json::from_value(json!({"steps": [{"op": "task"}]})).unwrap();
    assert_eq!((set.scoring, set.est_s), (Scoring::Preset("balanced".into()), DEFAULT_EST_S));
    assert!(set.window_ms < 1000);
    let ranged: Resources = serde_json::from_value(json!({"cpus": {"min": 2, "max": 8}})).unwrap();
    assert_eq!((ranged.cpus(), ranged.count("cpus").max(), ranged.granted(6).count("cpus")), (2, 8, Count::Exact(6)));
    let weighted: OfferSet = serde_json::from_value(json!({"steps": [], "scoring": {"time": 1, "utilization": 2}})).unwrap();
    assert_eq!(weighted.scoring, Scoring::Weights([("time".into(), 1.0), ("utilization".into(), 2.0)].into()));
    assert!(serde_json::from_value::<OfferSet>(json!({"steps": [], "axes": []})).is_err(), "v2 axes are gone from the wire");
    assert_eq!((set.resources.cpus(), set.resources.mem_mb(), set.clearance, set.internet), (1, 2048, 0, false));
    let part: Resources = serde_json::from_value(json!({"cpus": 2, "gpu": 1})).unwrap();
    assert_eq!((part.cpus(), part.mem_mb(), part.get("gpu"), part.get("tpu")), (2, 2048, 1, 0));
    assert_eq!(part.asked().collect::<Vec<_>>(), [("cpus", 2), ("gpu", 1), ("mem_mb", 2048)]);
}

/// What a provider's registered facts make it decline: a compute job short of a consumable,
/// below its clearance or needing internet it lacks, and any step in an environment without
/// apptainer. An undeclared base consumable has no limit; any other undeclared one is none.
#[test]
fn facts_admit_table() {
    let facts = Facts { clearance: 1, consumables: [("cpus".into(), 8), ("mem_mb".into(), 4096)].into(), apptainer: false, internet: false };
    let task = |extra: Value, spec: Value| -> OfferSet {
        let mut set = json!({"steps": [{"op": "task", "spec": spec}]});
        set.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(set).unwrap()
    };
    let prep = |clearance: u32, spec: Value| -> OfferSet {
        serde_json::from_value(json!({"steps": [{"op": "prep", "spec": spec}], "clearance": clearance})).unwrap()
    };
    let env = json!({"env": {"stage": "e"}});
    let cases: &[(OfferSet, Result<(), &str>)] = &[
        (task(json!({"clearance": 1}), json!({})), Ok(())),
        (task(json!({"clearance": 2, "resources": {"cpus": 8, "mem_mb": 4096, "gpu": 0}}), json!({})), Ok(())),
        (task(json!({}), json!({})), Err("needs clearance 1")),
        (task(json!({"clearance": 1, "resources": {"cpus": 9}}), json!({})), Err("needs 9 cpus, has 8")),
        (task(json!({"clearance": 1, "resources": {"mem_mb": 5000}}), json!({})), Err("needs 5000 mem_mb, has 4096")),
        (task(json!({"clearance": 1, "resources": {"gpu": 1}}), json!({})), Err("has no gpu")),
        (task(json!({"clearance": 1, "internet": true}), json!({})), Err("no internet")),
        (task(json!({"clearance": 1}), env.clone()), Err("no apptainer")),
        // Staging data passes the same clearance gate, and its environment still needs apptainer.
        (prep(0, json!({})), Err("needs clearance 1")),
        (prep(1, json!({})), Ok(())),
        (prep(1, env), Err("no apptainer")),
    ];
    for (set, want) in cases {
        assert_eq!(facts.admits(set), want.map_err(String::from), "{:?}", set.resources);
    }
    let gpu_box = Facts { apptainer: true, internet: true, consumables: [("gpu".into(), 1)].into(), ..Facts::default() };
    assert_eq!(gpu_box.admits(&task(json!({"internet": true, "resources": {"gpu": 1, "cpus": 64}}), json!({"env": {}}))), Ok(()));
}

#[test]
fn identity_hashes_declared_props_only() {
    // Two providers parse the same declaration in different key order and agree.
    let a: PropSet = serde_json::from_str(r#"{"db":"uniref50","version":"2024_01"}"#).unwrap();
    let b: PropSet = serde_json::from_str(r#"{"version":"2024_01","db":"uniref50"}"#).unwrap();
    assert_eq!(instance_id(&a), instance_id(&b));
    assert_ne!(instance_id(&a), instance_id(&props([("db", "uniref50")])));

    // Slot ids differ per slot and are stable for the same request.
    let set = build_set();
    let step = &set.steps[0];
    assert_eq!(step.key(), step.clone().key());
    let mut two = step.clone();
    two.slots.push("log".into());
    let ids = two.slot_ids();
    assert_ne!(ids[0].1, ids[1].1);
    assert_eq!(slot_id(&two.key(), "bin"), ids[0].1);
    // Changing a declared param changes the key.
    let mut other = step.clone();
    other.props.insert("rev".into(), "def456".into());
    assert_ne!(other.key(), step.key());
}

#[test]
fn at_fact() {
    let f = Fact::at("i1", "capella");
    assert_eq!(f.as_at(), Some(("i1", "capella")));
}

#[test]
fn catalog_keeps_watch_off_mcp_and_http() {
    let names: Vec<_> = CALLER_VERBS.iter().map(|v| v.name).collect();
    assert_eq!(names, ["run", "offer", "prep", "import", "property_add", "preset_add", "image_add", "properties", "status", "cancel", "dispose", "review", "watch"]);
    assert!(CALLER_VERBS.iter().all(|v| v.cli_only == (v.name == "watch")));
    for v in CALLER_VERBS {
        serde_json::from_str::<Value>(v.schema).unwrap();
    }
}

#[test]
fn vocab_merges_by_union_closing_open_keys_and_keeping_the_newer_description() {
    let prop = |d: &str, values: Option<&[&str]>, updated| vocab::Property {
        description: d.into(),
        values: values.map(|v| v.iter().map(|s| s.to_string()).collect()),
        updated,
    };
    let mut v = vocab::Vocab::seeded();
    v.add("organism", "old", None, false).unwrap();
    v.add("site", "mine", None, false).unwrap();
    let theirs: vocab::Properties = [
        ("organism".to_string(), prop("new", Some(&["mouse"]), u64::MAX)),
        ("site".to_string(), prop("stale", None, 1)),
        ("db".to_string(), prop(&v.keys()["db"].description, Some(&["nr"]), 0)),
        ("lab".to_string(), prop("the lab", None, 1)),
    ]
    .into();
    let theirs = VocabArgs { properties: theirs, consumables: ["lab".to_string()].into(), presets: Default::default(), images: Default::default() };
    assert!(v.merge(&theirs).unwrap());
    assert!(!v.merge(&theirs).unwrap(), "a merge is idempotent");
    assert!(v.is_consumable("lab") && v.is_consumable("gpu") && !v.is_consumable("db"));
    let k = v.keys();
    assert_eq!((k["organism"].description.as_str(), k["organism"].values.as_deref()), ("new", Some(&["mouse".to_string()][..])));
    assert_eq!(k["site"].description, "mine");
    assert_eq!(k["db"].values.as_deref(), Some(&["nr".to_string()][..]), "a list closes an open key");
    assert_eq!(k["lab"].description, "the lab");
}

/// The vocabulary file keeps the one shape every build reads: consumable marks go to a file of
/// their own, the seeded ones are never stored, and a stored key cannot unmark a seeded one.
#[test]
fn stored_vocabulary_stays_readable_by_every_build() {
    let dir = std::env::temp_dir().join(format!("vocab-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("vocab.json");
    std::fs::write(&file, r#"{"cpus":{"description":"stored before cpus was consumable"}}"#).unwrap();
    let mut v = vocab::Vocab::seeded();
    v.keep(file.clone()).unwrap();
    assert!(v.is_consumable("cpus"));
    v.add("fpga", "FPGA boards", None, true).unwrap();
    // The stored file parses as plain properties; the marks file holds only the added mark.
    let stored: vocab::Properties = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(stored.contains_key("fpga") && stored.contains_key("gpu"));
    let marks: Vec<String> = serde_json::from_slice(&std::fs::read(dir.join("consumables.json")).unwrap()).unwrap();
    assert_eq!(marks, ["fpga"]);
    let mut again = vocab::Vocab::seeded();
    again.keep(file).unwrap();
    assert!(again.is_consumable("fpga") && again.is_consumable("cpus"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// Presets: the seeds are always there and cannot be replaced; an added one persists in its own
/// file, travels in the vocabulary, and the newer copy wins a merge, and so does a ready image.
/// Weights name only axes.
#[test]
fn presets_seed_persist_and_merge() {
    let dir = std::env::temp_dir().join(format!("presets-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("vocab.json");
    let mut v = vocab::Vocab::seeded();
    v.keep(file.clone()).unwrap();
    assert_eq!(v.preset("balanced").unwrap(), [("time".into(), 1.0), ("utilization".into(), 0.5)].into());
    assert!(v.preset("frugal").is_some() && v.preset("nope").is_none());
    assert!(v.add_preset("fast", "mine", [("time".into(), 2.0)].into()).unwrap_err().contains("seeded"));
    assert!(v.add_preset("odd", "x", [("cost".into(), 1.0)].into()).unwrap_err().contains("unknown scoring axis"));
    v.add_preset("overnight", "long jobs", [("time.spread".into(), 4.0)].into()).unwrap();
    assert!(v.add_image("a:1", "x", "docker://a:1").is_err() && v.add_image("py", "x", "python:3.12").is_err());
    v.add_image("py", "python", "docker://python:3.12").unwrap();
    let mut again = vocab::Vocab::seeded();
    again.keep(file).unwrap();
    assert_eq!(again.preset("overnight").unwrap()["time.spread"], 4.0);
    let mut other = vocab::Vocab::seeded();
    assert!(other.merge(&again.args()).unwrap());
    assert!(other.list()["presets"]["overnight"].is_object() && other.list()["presets"]["fast"].is_object());
    assert_eq!(other.list()["images"]["py"]["container"], "docker://python:3.12");
    let mut stale = again.args();
    *stale.images.get_mut("py").unwrap() = vocab::Image { description: "old".into(), container: "docker://python:2".into(), updated: 1 };
    stale.presets.get_mut("overnight").unwrap().updated = 1;
    stale.presets.get_mut("overnight").unwrap().weights = [("time".into(), 9.0)].into();
    assert!(!other.merge(&stale).unwrap(), "an older copy loses");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn durations_parse() {
    for (s, secs) in [("90", 90.0), ("90s", 90.0), ("40m", 2400.0), ("2h", 7200.0), ("1.5d", 129600.0)] {
        assert_eq!(parse_duration(s).unwrap(), secs, "{s}");
    }
    assert!(parse_duration("3w").is_err() && parse_duration("-1m").is_err() && parse_duration("m").is_err());
}

/// The handshake reads at any version, so a party on another contract registers and is left out
/// by its range instead of refused; every other selector outside the range is refused.
#[test]
fn handshake_reads_at_any_version() {
    let old_register = json!({"v": 1, "id": "x", "from": "capella", "to": "market", "selector": "register",
        "args": {"provider": "capella", "versions": [1, 1], "props": {"name": "capella"}}});
    let env = Envelope::decode(&old_register.to_string()).unwrap();
    assert!(!env.supported());
    assert!(matches!(env.msg(), Ok(Msg::Register(RegisterArgs { versions: [1, 1], .. }))));
    let mut old_offer = Envelope::new("c", "m", &Msg::Offer(OfferArgs { set: build_set(), promise: None, inbound: vec![], caller: None }));
    old_offer.v = 1;
    assert_eq!(old_offer.msg().unwrap_err(), Refusal::UnsupportedVersion);
}

/// A refusal names one change only when it is enough by itself: a second blocker gets no advice.
#[test]
fn a_fix_is_one_change_that_admits_the_job() {
    let facts = |clearance, gpu: u64| Facts { clearance, consumables: [("cpus".to_string(), 8), ("gpu".to_string(), gpu)].into(), apptainer: true, internet: false };
    let set = |v: Value| -> OfferSet {
        let mut set = build_set();
        (set.clearance, set.internet) = (0, v["internet"] == true);
        set.resources = serde_json::from_value(v["resources"].clone()).unwrap();
        set
    };
    let gpu = set(json!({"resources": {"gpu": 1}}));
    assert_eq!(facts(1, 2).fix(&gpu).unwrap().1, "set clearance 1 if this is research");
    assert_eq!(facts(0, 2).fix(&gpu), None, "admitted already");
    assert_eq!(Facts { clearance: 1, ..Facts::default() }.fix(&gpu), None, "no GPU there at any clearance");
    let big = set(json!({"resources": {"cpus": 16}}));
    assert_eq!(facts(0, 0).fix(&big).unwrap().1, "ask for at most 8 cpus");
    assert_eq!(facts(1, 0).fix(&big), None, "two changes are no single fix");
    assert!(facts(0, 0).fix(&set(json!({"resources": {}, "internet": true}))).unwrap().1.starts_with("drop internet"));
}
