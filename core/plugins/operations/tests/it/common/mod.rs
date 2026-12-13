//! Shared fakes for the operations tests: a settable clock, alcor's store and approver in a
//! temp dir, a link to them that can drop, and recording fakes of the front's and Arbutus's
//! ways out. Every id here is synthetic.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use awm_plugin_operations::approver::{Approver, Config, Tools};
use awm_plugin_operations::arbutus::ArbutusIo;
use awm_plugin_operations::front::Outside;
use awm_plugin_operations::home::Home;
use awm_plugin_operations::keys::Keys;
use awm_plugin_operations::relay::async_trait_free::BoxFut;
use awm_plugin_operations::relay::{ClientError, StoreClient};
use awm_plugin_operations::store::{Clock, Store};
use serde_json::{json, Value};

pub const ORIGIN: &str = "https://auth.example.test";
pub const A: &str = "ccaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const B: &str = "ccbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub const ME: &str = "cc11111111111111111111111111111111";
pub const DAY: f64 = 24.0 * 3600.0;

/// A clock a test moves by hand.
#[derive(Clone)]
pub struct TestClock(pub Arc<Mutex<f64>>);

impl TestClock {
    pub fn at(t: f64) -> TestClock {
        TestClock(Arc::new(Mutex::new(t)))
    }

    pub fn now() -> TestClock {
        TestClock::at(awm_plugin_operations::now().floor())
    }

    pub fn clock(&self) -> Clock {
        let c = self.0.clone();
        Arc::new(move || *c.lock().unwrap())
    }

    pub fn set(&self, t: f64) {
        *self.0.lock().unwrap() = t;
    }

    pub fn advance(&self, d: f64) {
        *self.0.lock().unwrap() += d;
    }

    pub fn get(&self) -> f64 {
        *self.0.lock().unwrap()
    }
}

/// The approver's 2fa calls, answered from fixed data, and every line it pushed.
#[derive(Default)]
pub struct FakeTools {
    pub calls: Mutex<Vec<(String, Value)>>,
    pub lines: Mutex<Vec<(Option<String>, String, String)>>,
}

impl FakeTools {
    /// The pushed lines `(node, session, line)`, once `n` of them have arrived: each push runs on its own task.
    pub async fn lines(&self, n: usize) -> Vec<(Option<String>, String, String)> {
        for _ in 0..1000 {
            if self.lines.lock().unwrap().len() >= n {
                break;
            }
            tokio::task::yield_now().await;
        }
        self.lines.lock().unwrap().clone()
    }
}

impl Tools for FakeTools {
    fn twofa<'a>(&'a self, verb: &'a str, args: Value) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push((verb.to_string(), args));
            Ok(match verb {
                "devices" => json!([{"name": "phone"}]),
                "pending" => json!({"phone": [{"urgid": "u1", "app": "Example"}]}),
                _ => json!({"ok": true}),
            })
        })
    }

    fn tell<'a>(&'a self, node: Option<&'a str>, session: &'a str, line: &'a str) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            self.lines.lock().unwrap().push((node.map(str::to_string), session.into(), line.into()));
            Ok(())
        })
    }
}

/// alcor's store, approver and home verbs in one temp dir.
pub struct Env {
    pub dir: tempfile::TempDir,
    pub store: Arc<Store>,
    pub ap: Arc<Approver>,
    pub home: Arc<Home>,
    pub tools: Arc<FakeTools>,
}

impl Env {
    pub fn new() -> Env {
        Env::with_clock(Arc::new(awm_plugin_operations::now))
    }

    pub fn with_clock(clock: Clock) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_with_clock(dir.path().join("queue.db"), true, clock.clone()).unwrap());
        let tools = Arc::new(FakeTools::default());
        let ap = Arc::new(approver(dir.path(), store.clone(), clock, tools.clone()));
        let home = Arc::new(Home { store: store.clone(), approver: ap.clone() });
        Env { dir, store, ap, home, tools }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

pub fn approver(dir: &Path, store: Arc<Store>, clock: Clock, tools: Arc<FakeTools>) -> Approver {
    let keys = Keys::generate(&dir.join("keys")).unwrap();
    let cfg = Config {
        origin: ORIGIN.into(),
        allowed_orders: HashMap::from([("agent".to_string(), vec!["*".to_string()]), ("service".to_string(), vec!["*".to_string()])]),
        rate_max: 30,
        portals: HashMap::new(),
    };
    Approver::open(&dir.join("approver.db"), keys, cfg, store, tools, true, clock).unwrap()
}

/// alcor's home verbs behind a link that can drop, and that can lose a reply after applying.
pub struct Flaky {
    pub home: Arc<Home>,
    pub node: String,
    pub up: AtomicBool,
    pub lose_reply: AtomicBool,
    pub calls: Mutex<Vec<(String, Option<String>)>>,
}

impl Flaky {
    pub fn new(home: Arc<Home>, node: &str) -> Arc<Flaky> {
        Arc::new(Flaky { home, node: node.into(), up: AtomicBool::new(true), lose_reply: AtomicBool::new(false), calls: Mutex::new(vec![]) })
    }

    pub fn set_up(&self, up: bool) {
        self.up.store(up, Ordering::SeqCst);
    }

    pub fn verbs(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(|c| c.0.clone()).collect()
    }

    pub fn ops(&self) -> Vec<Option<String>> {
        self.calls.lock().unwrap().iter().map(|c| c.1.clone()).collect()
    }
}

impl StoreClient for Flaky {
    fn call<'a>(&'a self, verb: &'a str, args: Value) -> BoxFut<'a, Result<Value, ClientError>> {
        Box::pin(async move {
            if !self.up.load(Ordering::SeqCst) {
                return Err(ClientError::Unreachable("down".into()));
            }
            let op = args.get("op_id").and_then(Value::as_str).map(str::to_string);
            self.calls.lock().unwrap().push((verb.to_string(), op));
            let res = self.home.call(verb, args, Some(&self.node)).await.map_err(ClientError::Refused)?;
            if self.lose_reply.swap(false, Ordering::SeqCst) {
                return Err(ClientError::Unreachable("reply lost".into()));
            }
            Ok(res)
        })
    }
}

/// Tony's DM chat in the fakes.
pub const DM_ACCOUNT: &str = "discord-bot";
pub const DM_CHANNEL: &str = "D1";

/// The front's ways out: every DM sent, the `n`th answered as message `m<n>` of Tony's DM
/// chat, and every line pushed into a session.
pub struct FakeOutside {
    pub dms: Mutex<Vec<String>>,
    pub dm_fails: Mutex<bool>,
    pub lines: Mutex<Vec<(String, String, String)>>,
}

impl FakeOutside {
    pub fn new() -> Arc<FakeOutside> {
        Arc::new(FakeOutside { dms: Mutex::new(vec![]), dm_fails: Mutex::new(false), lines: Mutex::new(vec![]) })
    }

    pub fn dms(&self) -> Vec<String> {
        self.dms.lock().unwrap().clone()
    }

    pub fn lines(&self) -> Vec<(String, String, String)> {
        self.lines.lock().unwrap().clone()
    }
}

impl Outside for FakeOutside {
    fn dm<'a>(&'a self, text: &'a str) -> BoxFut<'a, Option<Value>> {
        Box::pin(async move {
            let mut dms = self.dms.lock().unwrap();
            dms.push(text.to_string());
            let id = format!("m{}", dms.len());
            (!*self.dm_fails.lock().unwrap()).then(|| json!({"account": DM_ACCOUNT, "channel_id": DM_CHANNEL, "message_id": id}))
        })
    }

    fn tell<'a>(&'a self, node: &'a str, session: &'a str, line: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async move {
            self.lines.lock().unwrap().push((node.into(), session.into(), line.into()));
            true
        })
    }
}

/// Arbutus's ways out: each Slack post recorded, and decisions made on a real approver, which
/// holds the check that matters.
pub struct FakeArbutus {
    pub ap: Arc<Approver>,
    pub posts: Mutex<Vec<(String, String, String, String)>>,
    pub quiet: Mutex<Vec<bool>>,
}

impl FakeArbutus {
    pub fn new(ap: Arc<Approver>) -> Arc<FakeArbutus> {
        Arc::new(FakeArbutus { ap, posts: Mutex::new(vec![]), quiet: Mutex::new(vec![]) })
    }

    pub fn posts(&self) -> Vec<(String, String, String, String)> {
        self.posts.lock().unwrap().clone()
    }
}

impl ArbutusIo for FakeArbutus {
    fn post<'a>(&'a self, account: &'a str, channel: &'a str, text: &'a str, thread: Option<&'a str>, quiet: bool) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move {
            self.posts.lock().unwrap().push((account.into(), channel.into(), text.into(), thread.unwrap_or_default().into()));
            self.quiet.lock().unwrap().push(quiet);
            Ok(json!({"ts": "100.1", "channel_id": channel}))
        })
    }

    fn request<'a>(&'a self, request_id: &'a str) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move { self.ap.approval_get(request_id).map_err(|e| e.message) })
    }

    fn decide<'a>(&'a self, request_id: &'a str, admin: &'a str, approve: bool) -> BoxFut<'a, Result<Value, String>> {
        Box::pin(async move { self.ap.decide_by_admin(request_id, admin, approve).await.map_err(|e| e.message) })
    }
}

/// One OpenSSH public key line, as a session's admin key.
pub fn ssh_pubkey() -> String {
    let k = ssh_key::PrivateKey::random(&mut rand::rngs::OsRng, ssh_key::Algorithm::Ed25519).unwrap();
    format!("{} user@laptop", k.public_key().to_openssh().unwrap())
}

pub fn s(v: &Value) -> String {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}")).to_string()
}
