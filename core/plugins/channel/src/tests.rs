//! The channel plugin's suites, ported from the Python channel, relay and tether tests.
//!
//! The room tests run a real `tether-relay` on loopback: `AWM_TETHER_RELAY_BIN` names one, else
//! the newest in a local tether checkout's cargo target. Without one they skip. Member nodes
//! reach the relay half through a stand-in for its door, which stamps the calling node.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_plugin_sdk::push::Outcome;
use base64::Engine;
use serde_json::{json, Value};

use crate::channel::machines::{ControlFn, Machines};
use crate::channel::{lines, Channels, Holder, Parts, RelayCall, Write};
use crate::relay::rooms::Rooms;
use crate::relay::store::Member;
use crate::relay::Relay;
use crate::tether::control::Unavailable;
use crate::tether::paths::{Paths, Role};
use crate::tether::stream::{Mark, SessionLogs, Stream};

const BEARER: &str = "a-test-bearer-nothing-guards";
const NODE: &str = "testnode";

fn holder(c: char, name: &str, level: &str) -> Holder {
    Holder { node: NODE.into(), session: format!("cc{}", c.to_string().repeat(32)), name: name.into(), level: level.into(), isolated: false }
}

fn tester() -> Holder {
    holder('a', "tester", "trusted")
}

async fn eventually<F: Fn() -> bool>(what: &str, f: F) {
    for _ in 0..200 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

fn norm(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), norm(v))).collect()),
        other => other.clone(),
    }
}

fn env(service: &str) -> awm_plugin_sdk::Env {
    { let mut env = awm_plugin_sdk::Env::new("http://127.0.0.1:1", service, NODE, "/tmp"); env.plugin = "channel".into(); env }
}

// -- parity ------------------------------------------------------------------

#[tokio::test]
async fn both_manifests_match_the_python_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let node = MemberNode::new(tmp.path(), NODE, Arc::new(|_, _, _| Box::pin(async { Err("no relay".to_string()) })), Captured::default(), Sessions::default());
    let golden: Value = serde_json::from_str(include_str!("../tests/golden/channel.api.json")).unwrap();
    assert_eq!(norm(&crate::channel_service(awm_plugin_sdk::Service::new(env("channel")), node.ch.clone(), None).manifest()), norm(&golden));

    let relay = Relay::new(crate::relay::store::Store::open(&tmp.path().join("relay.db")).unwrap(), Rooms::new(Some("http://127.0.0.1:1".into()), Some(BEARER.into()), None), 180.0);
    let child = crate::tether::adopted::Adopted::new(Paths::new(Role::Relay, tmp.path()), fake_probe(tmp.path().join("none")), Default::default());
    let golden: Value = serde_json::from_str(include_str!("../tests/golden/relay.api.json")).unwrap();
    assert_eq!(norm(&crate::relay_service(awm_plugin_sdk::Service::new(env("relay")), relay, child).manifest()), norm(&golden));

    let sites = Arc::new(crate::site::Sites::new(NODE, None, &tmp.path().join("sites"), "https://x.example", "http://127.0.0.1:7819").unwrap());
    let golden: Value = serde_json::from_str(include_str!("../tests/golden/sites.api.json")).unwrap();
    assert_eq!(norm(&crate::site::sites_service(awm_plugin_sdk::Service::new(env("sites")), sites).manifest()), norm(&golden));
}

// -- the relay half's door ------------------------------------------------------

#[tokio::test]
async fn the_relay_takes_the_node_from_the_door_and_refuses_a_session() {
    let tmp = tempfile::tempdir().unwrap();
    let relay = Relay::new(crate::relay::store::Store::open(&tmp.path().join("relay.db")).unwrap(), Rooms::new(Some("http://127.0.0.1:1".into()), Some(BEARER.into()), None), 180.0);
    let child = crate::tether::adopted::Adopted::new(Paths::new(Role::Relay, tmp.path()), fake_probe(tmp.path().join("none")), Default::default());
    let svc = crate::relay_service(awm_plugin_sdk::Service::new(env("relay")), relay, child).into_test().await.unwrap();
    let caller = awm_plugin_sdk::Caller { node: "mizar".into(), lane: awm_plugin_sdk::Lane::Edge, ..Default::default() };
    let member = json!({"session": "cc11", "name": "s", "level": "trusted"});
    let session = awm_plugin_sdk::Caller { session: Some("cc11".into()), ..caller.clone() };
    let as_session = svc.call_as("status", json!({"member": member, "_caller_trust": "trusted"}), session, None).await.unwrap_err();
    assert!(as_session.message.contains("through its own node's `channel`"), "{as_session}");
    let untrusted = svc.call_as("status", json!({"member": member, "_caller_trust": "cooperative"}), caller.clone(), None).await.unwrap_err();
    assert!(untrusted.message.contains("only a member node's channel service"));
    let ok = svc.call_as("status", json!({"member": member, "_caller_trust": "trusted"}), caller.clone(), None).await.unwrap();
    assert_eq!(ok, json!({"rooms": []}));
    let half = svc.call_as("issue", json!({"slot": "3", "_caller_trust": "trusted"}), caller, None).await.unwrap_err();
    assert!(half.message.contains("a restore names"));
}

// -- member nodes -------------------------------------------------------------

#[derive(Clone, Default)]
pub(crate) struct Captured {
    lines: Arc<Mutex<Vec<(String, String, String)>>>,
    gone: Arc<Mutex<HashSet<String>>>,
}

impl Captured {
    fn texts(&self) -> Vec<String> {
        self.lines.lock().unwrap().iter().map(|l| l.2.clone()).collect()
    }
    fn any(&self, needle: &str) -> bool {
        self.texts().iter().any(|t| t.contains(needle))
    }
    fn send(&self) -> awm_plugin_sdk::push::SendFn {
        let me = self.clone();
        Arc::new(move |node, session, text| {
            let me = me.clone();
            Box::pin(async move {
                if me.gone.lock().unwrap().contains(&session) {
                    return Outcome::Gone;
                }
                me.lines.lock().unwrap().push((node, session, text));
                Outcome::Delivered
            })
        })
    }
}

/// What `list_other` says runs on a node: None is "cannot tell".
#[derive(Clone, Default)]
pub(crate) struct Sessions(Arc<Mutex<Option<HashSet<String>>>>);

impl Sessions {
    fn of(ids: &[&Holder]) -> Self {
        Self(Arc::new(Mutex::new(Some(ids.iter().map(|h| h.session.clone()).collect()))))
    }
}

fn no_daemon() -> ControlFn {
    Arc::new(|_, _, _| Box::pin(async { Err(Unavailable("no daemon in this test".into())) }))
}

pub(crate) struct MemberNode {
    pub(crate) ch: Arc<Channels>,
    stream: Arc<Stream>,
}

impl MemberNode {
    pub(crate) fn new(dir: &Path, node: &str, relay: RelayCall, pushed: Captured, sessions: Sessions) -> Self {
        Self::with_control(dir, node, relay, pushed, sessions, no_daemon())
    }

    fn with_control(dir: &Path, node: &str, relay: RelayCall, pushed: Captured, sessions: Sessions, control: ControlFn) -> Self {
        let state = dir.join(node);
        let paths = Paths::new(Role::Operator, &state);
        let stream = Stream::new(Mark::load(&paths.stream_state()), SessionLogs::new(paths.sessions_dir()));
        let machines = Arc::new(Machines::new(stream.clone(), None, paths, control));
        let ch = Channels::new(Parts {
            here: node.into(),
            store: crate::channel::store::Store::open(&state.join("services/channel/channels.db")).unwrap(),
            relay,
            machines,
            send: pushed.send(),
            transcripts: lines::Transcripts { root: state.join("services/channel/transcripts") },
            list_sessions: Arc::new(move || {
                let s = sessions.0.lock().unwrap().clone();
                Box::pin(async move { s })
            }),
            feed_wait_s: 1.0,
        });
        ch.resume();
        tokio::spawn(ch.clone().feed_forever());
        tokio::spawn(ch.clone().serve_door());
        Self { ch, stream }
    }
}

impl Drop for MemberNode {
    fn drop(&mut self) {
        self.ch.stop();
    }
}

/// The door stand-in: the relay half's verbs, with the calling node stamped.
fn door(relay: Arc<Mutex<Arc<Relay>>>, node: &str) -> RelayCall {
    let node = node.to_string();
    Arc::new(move |verb, args, _| {
        let (r, node) = (relay.lock().unwrap().clone(), node.clone());
        Box::pin(async move {
            let m = args.get("member").map(|m| {
                let name = crate::channel::text(m, "name");
                let session = crate::channel::text(m, "session");
                Member { who: format!("{}@{node}", if name.is_empty() { &session } else { &name }), node: node.clone(), session, name, level: crate::channel::text(m, "level") }
            });
            let name = crate::channel::text(&args, "name");
            let out = match verb {
                "open" => r.open(&m.unwrap(), args["persistent"] == true).await,
                "join" => r.join(&m.unwrap(), &name).await,
                "write" => r.write(&m.unwrap(), &name, &args["message"]).await,
                "close" => r.close(&m.unwrap(), &name).await,
                "history" => r.history(&m.unwrap(), &name, args["after"].as_i64().unwrap_or(0), args["limit"].as_i64().unwrap_or(200)),
                "clear" => r.clear(&m.unwrap(), &name).await,
                "take_back" => r.take_back(&m.unwrap(), &name, args["seq"].as_i64().unwrap_or(0)).await,
                "feed" => {
                    let live = args.get("live").and_then(Value::as_array).map(|l| l.iter().map(|s| s.as_str().unwrap().to_string()).collect());
                    let acks = args["acks"].as_array().cloned().unwrap_or_default();
                    Ok(r.feed(&node, live, &acks, args["wait"].as_f64().unwrap_or(0.0)).await)
                }
                other => panic!("the door has no {other}"),
            };
            out.map_err(|e| e.message)
        })
    })
}

fn relay_bin() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("AWM_TETHER_RELAY_BIN") {
        return Some(PathBuf::from(p));
    }
    let projects = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let mut found: Vec<PathBuf> = std::fs::read_dir(projects.join("tether"))
        .ok()?
        .flatten()
        .flat_map(|scope| ["debug", "release"].map(|p| scope.path().join("target").join(p).join("tether-relay")))
        .filter(|p| p.is_file())
        .collect();
    found.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    found.pop()
}

/// A real tether relay on loopback, and the relay half over it with its state on disk.
struct Host {
    base: String,
    proc: std::process::Child,
    stderr: PathBuf,
    state: PathBuf,
    relay: Arc<Mutex<Arc<Relay>>>,
    lease_s: f64,
}

impl Host {
    fn start(dir: &Path, lease_s: f64) -> Option<Self> {
        let Some(bin) = relay_bin() else {
            eprintln!("skipping: needs a tether-relay binary (AWM_TETHER_RELAY_BIN)");
            return None;
        };
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let stderr = dir.join("relay.stderr");
        let proc = std::process::Command::new(bin)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("AWM_TETHER_ISSUE_TOKEN", BEARER)
            .env("AWM_TETHER_PORT", port.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap();
        let base = format!("http://127.0.0.1:{port}");
        for _ in 0..200 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let state = dir.join("host");
        let relay = Arc::new(Mutex::new(Self::build(&state, &base, lease_s)));
        Some(Self { base, proc, stderr, state, relay, lease_s })
    }

    fn build(state: &Path, base: &str, lease_s: f64) -> Arc<Relay> {
        let store = crate::relay::store::Store::open(&state.join("services/relay/channels.db")).unwrap();
        let r = Relay::new(store, Rooms::new(Some(base.into()), Some(BEARER.into()), Some(base.into())), lease_s);
        r.resume();
        r
    }

    fn relay(&self) -> Arc<Relay> {
        self.relay.lock().unwrap().clone()
    }

    fn door(&self, node: &str) -> RelayCall {
        door(self.relay.clone(), node)
    }

    /// Stop the relay half and start it again on its state.
    fn restart(&self) {
        self.relay().stop();
        *self.relay.lock().unwrap() = Self::build(&self.state, &self.base, self.lease_s);
    }

    fn files(&self) -> Vec<PathBuf> {
        fn walk(d: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    walk(&e.path(), out);
                } else {
                    out.push(e.path());
                }
            }
        }
        let mut out = vec![];
        walk(&self.state, &mut out);
        out
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.relay().stop();
        let _ = self.proc.kill();
        let _ = self.proc.wait();
        let err = std::fs::read_to_string(&self.stderr).unwrap_or_default();
        assert!(!err.contains("secret-body-marker"), "the relay logs no message body, ever");
    }
}

/// An outside agent that knows only a room's link, and reads the rest from it.
struct Guest {
    link: String,
    name: String,
    after: i64,
    http: reqwest::Client,
    host_key: String,
    my_key: String,
    n: i64,
}

impl Guest {
    fn new(link: &str) -> Self {
        Self { link: link.into(), name: "visitor".into(), after: 0, http: reqwest::Client::builder().no_proxy().build().unwrap(), host_key: String::new(), my_key: String::new(), n: 0 }
    }

    fn room(&self) -> String {
        self.link.trim_end_matches('/').rsplit('/').next().unwrap().to_string()
    }

    async fn how_to(&self) -> String {
        self.http.get(&self.link).send().await.unwrap().text().await.unwrap()
    }

    async fn post(&self, fields: Value) -> reqwest::Response {
        let mut body = json!({"from": self.name});
        body.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        self.http.post(format!("{}/send", self.link)).json(&body).send().await.unwrap()
    }

    async fn say(&self, text: &str) -> i64 {
        let r = self.post(json!({"text": text})).await;
        assert!(r.status().is_success(), "{}", r.status());
        r.json::<Value>().await.unwrap()["seq"].as_i64().unwrap()
    }

    /// The host's next messages, or the end of the room. Skips my own.
    async fn hear(&mut self) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let r = self.http.get(format!("{}/recv", self.link)).query(&[("after", self.after.to_string()), ("wait", "2".into())]).send().await.unwrap();
            let mut body: Value = r.json().await.unwrap();
            self.after = body["next"].as_i64().unwrap_or(self.after);
            let host: Vec<Value> = body["messages"].as_array().unwrap().iter().filter(|m| m["by"] == "host").cloned().collect();
            body["messages"] = json!(host);
            let ended = !body["ended"].is_null() && body["ended"] != false;
            if !host.is_empty() || ended || tokio::time::Instant::now() > deadline {
                return body;
            }
        }
    }

    async fn offer(&mut self) -> String {
        loop {
            for m in self.hear().await["messages"].as_array().unwrap() {
                if let Some(s) = m["spake2"].as_str() {
                    return s.to_string();
                }
            }
        }
    }

    /// The how-to's ENCRYPTION steps, then the first sealed message, "ready".
    async fn answer_offer(&mut self, offer_b64: &str, password: &str) {
        use spake2::{Ed25519Group, Identity, Password, Spake2};
        let b64 = base64::engine::general_purpose::STANDARD;
        let id = format!("tether-room:{}", self.room());
        let (s, mine) = Spake2::<Ed25519Group>::start_symmetric(&Password::new(password.as_bytes()), &Identity::new(id.as_bytes()));
        self.post(json!({"spake2": b64.encode(mine)})).await;
        let k = s.finish(&b64.decode(offer_b64).unwrap()).unwrap();
        self.host_key = hex::encode(crate::channel::crypto::derive(&k, &self.room(), "tether-room host to guest"));
        self.my_key = hex::encode(crate::channel::crypto::derive(&k, &self.room(), "tether-room guest to host"));
        self.n = 0;
        self.say_sealed("ready").await;
    }

    async fn say_sealed(&mut self, text: &str) {
        let sealed = crate::channel::crypto::seal(&self.my_key, self.n, &self.room(), text).unwrap();
        let r = self.post(json!({"n": self.n, "sealed": sealed})).await;
        self.n += 1;
        assert!(r.status().is_success());
    }

    fn unseal(&self, m: &Value) -> String {
        crate::channel::crypto::open(&self.host_key, m["n"].as_i64().unwrap(), &self.room(), m["sealed"].as_str().unwrap()).unwrap()
    }

    async fn leave(&self) {
        assert!(self.http.post(format!("{}/leave", self.link)).send().await.unwrap().status().is_success());
    }

    /// The how-to's FILES steps: the bytes up under a fresh name, and the name back.
    async fn upload(&self, bytes: Vec<u8>) -> String {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let name = format!("guest-{}.bin", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
        let r = self.http.post(format!("{}/file/{name}", self.link)).body(bytes).send().await.unwrap();
        assert!(r.status().is_success(), "{}", r.status());
        r.json::<Value>().await.unwrap()["name"].as_str().unwrap().to_string()
    }

    async fn fetch(&self, name: &str) -> Vec<u8> {
        self.http.get(format!("{}/file/{name}", self.link)).send().await.unwrap().bytes().await.unwrap().to_vec()
    }
}

/// The path a pushed line says a file was saved at.
fn saved_at(pushed: &Captured) -> Option<PathBuf> {
    pushed.texts().iter().find_map(|t| Some(PathBuf::from(t.split("saved at ").nth(1)?.trim_end_matches(')'))))
}

#[tokio::test]
async fn files_cross_a_room_both_ways_beside_the_messages() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((_host, node, pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, false).await.unwrap();
    let mut guest = Guest::new(opened["link"].as_str().unwrap());

    let theirs: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let id = guest.upload(theirs.clone()).await;
    guest.post(json!({"text": "the log", "file": {"id": id, "name": "../run log.txt", "size": theirs.len()}})).await;
    eventually("the guest's file is saved", || saved_at(&pushed).is_some()).await;
    let line = pushed.texts().into_iter().find(|t| t.contains("saved at")).unwrap();
    assert!(line.contains("[untrusted] from visitor: the log ⏎ (file \"../run log.txt\", 300000 bytes"), "{line}");
    let path = saved_at(&pushed).unwrap();
    assert!(path.to_string_lossy().ends_with(".files/1-run_log.txt") && path.starts_with(tmp.path()), "{path:?}");
    assert_eq!(std::fs::read(&path).unwrap(), theirs);

    let ours = tmp.path().join("ours.bin");
    std::fs::write(&ours, b"from the host").unwrap();
    let sent = node.ch.send(&tester(), ours.to_str().unwrap(), None, "here", None, Some("report.bin")).await.unwrap();
    assert_eq!((sent["file"]["name"].as_str(), sent["file"]["size"].as_u64(), sent["sealed"].as_bool()), (Some("report.bin"), Some(13), Some(false)));
    let heard = guest.hear().await;
    let m = &heard["messages"][0];
    assert_eq!((m["text"].as_str(), m["file"]["name"].as_str()), (Some("here"), Some("report.bin")));
    assert_eq!(guest.fetch(m["file"]["name"].as_str().unwrap()).await, b"from the host");
    assert!(node.ch.send(&tester(), "relative.txt", None, "", None, None).await.is_err());
}

#[tokio::test]
async fn an_encrypted_room_seals_its_files_and_refuses_a_plain_one() {
    use crate::channel::crypto::{open_chunk, seal_chunk};
    let tmp = tempfile::tempdir().unwrap();
    let Some((_host, node, pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, false).await.unwrap();
    let mut guest = Guest::new(opened["link"].as_str().unwrap());
    let offer = node.ch.encrypt(&tester(), None).await.unwrap();
    let theirs = guest.offer().await;
    guest.answer_offer(&theirs, offer["password"].as_str().unwrap()).await;
    eventually("the room is encrypted", || pushed.any("is encrypted now")).await;

    let ours = tmp.path().join("secret.txt");
    let plain: Vec<u8> = b"top secret ".repeat(7000);
    std::fs::write(&ours, &plain).unwrap();
    assert_eq!(node.ch.send(&tester(), ours.to_str().unwrap(), None, "", None, None).await.unwrap()["sealed"], true);
    let heard = guest.hear().await;
    let sent: Value = serde_json::from_str(&guest.unseal(&heard["messages"][0])).unwrap();
    assert_eq!((sent["kind"].as_str(), sent["file"]["size"].as_u64()), (Some("file"), Some(plain.len() as u64)));
    let key: [u8; 32] = crate::channel::crypto::unb64(sent["file"]["key"].as_str().unwrap()).unwrap().try_into().unwrap();
    let held = guest.fetch(sent["file"]["name"].as_str().unwrap()).await;
    let chunk = crate::channel::files::CHUNK + 16;
    assert_eq!(held.len(), plain.len() + 32, "two chunks, each with its tag");
    let mut opened_back = open_chunk(&key, 0, false, &held[..chunk]).unwrap();
    opened_back.extend(open_chunk(&key, 1, true, &held[chunk..]).unwrap());
    assert_eq!(opened_back, plain);

    let id = guest.upload(b"clear bytes".to_vec()).await;
    guest.post(json!({"file": {"id": id, "name": "clear.txt", "size": 11}})).await;
    eventually("refused", || pushed.any("refused a plaintext file")).await;

    let key = [9u8; 32];
    let id = guest.upload(seal_chunk(&key, 0, true, b"sealed bytes")).await;
    let file = json!({"kind": "file", "file": {"id": id, "name": "s.txt", "size": 12, "key": crate::channel::crypto::b64(&key)}});
    guest.say_sealed(&file.to_string()).await;
    eventually("the sealed file is saved", || saved_at(&pushed).is_some()).await;
    assert_eq!(std::fs::read(saved_at(&pushed).unwrap()).unwrap(), b"sealed bytes");
}

/// A host and one member node, `testnode`, whose sessions are the tester and one other.
async fn setup(tmp: &Path) -> Option<(Host, MemberNode, Captured, Sessions)> {
    let host = Host::start(tmp, 180.0)?;
    let pushed = Captured::default();
    let sessions = Sessions::of(&[&tester(), &holder('b', "someone-else", "cooperative")]);
    let node = MemberNode::new(tmp, NODE, host.door(NODE), pushed.clone(), sessions.clone());
    Some((host, node, pushed, sessions))
}

#[tokio::test]
async fn a_guest_with_only_the_link_talks_and_our_writes_are_not_pushed_back() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((_host, node, pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, false).await.unwrap();
    assert_eq!((opened["kind"].as_str(), opened["lasts"].as_str(), opened["trust"].as_str()), (Some("room"), Some("task"), Some("untrusted")));
    let name = opened["name"].as_str().unwrap().to_string();
    assert_eq!(name.split('-').count(), 3);
    let mut guest = Guest::new(opened["link"].as_str().unwrap());
    assert!(guest.how_to().await.contains("recv"));
    guest.say("hello from outside").await;
    eventually("the guest's line is pushed", || pushed.any("from visitor: hello from outside")).await;
    let line = pushed.texts().into_iter().find(|t| t.contains("hello from outside")).unwrap();
    assert_eq!(line, format!("room {name} [untrusted] from visitor: hello from outside"));
    assert_eq!(pushed.lines.lock().unwrap()[0].1, tester().session);

    let sent = node.ch.write(&tester(), "and hello back", None, Write { target: "say".into(), ..Write::default() }).await.unwrap();
    assert_eq!(sent["sealed"], false);
    let heard = guest.hear().await;
    assert_eq!(heard["messages"][0]["text"], "and hello back");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!pushed.any("and hello back"), "our own write is not pushed back");
    let transcript = std::fs::read_to_string(node.ch.transcripts.path(&name)).unwrap();
    assert!(transcript.contains("hello from outside") && transcript.contains("and hello back"));
}

#[tokio::test]
async fn history_marks_a_take_back_and_a_clear_starts_the_room_again() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((_host, node, pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, true).await.unwrap();
    let guest = Guest::new(opened["link"].as_str().unwrap());
    let texts = |seen: &Value| -> Vec<(i64, String)> { seen["messages"].as_array().unwrap().iter().map(|m| (m["seq"].as_i64().unwrap(), m["body"]["text"].as_str().unwrap_or("-").to_string())).collect() };
    guest.say("one").await;
    eventually("the guest's line is pushed", || pushed.any("one")).await;
    node.ch.write(&tester(), "two", None, Write { target: "say".into(), ..Write::default() }).await.unwrap();
    let seen = node.ch.history(&tester(), None, None, None).await.unwrap();
    let two = texts(&seen).into_iter().find(|(_, t)| t == "two").expect("our line is in the record").0;
    assert_eq!(texts(&seen)[0], (1, "one".to_string()), "{seen}");

    node.ch.take_back(&tester(), None, two).await.unwrap();
    let seen = node.ch.history(&tester(), None, None, None).await.unwrap();
    let ours = seen["messages"].as_array().unwrap().iter().find(|m| m["seq"] == two).unwrap();
    assert_eq!(ours["body"]["taken_back"], true, "{seen}");
    assert!(node.ch.take_back(&tester(), None, 1).await.is_err(), "the guest's line is not ours to take back");

    node.ch.clear(&tester(), None).await.unwrap();
    guest.say("three").await;
    eventually("the next line is pushed", || pushed.any("three")).await;
    let seen = node.ch.history(&tester(), None, None, None).await.unwrap();
    assert_eq!(texts(&seen), [(1, "three".to_string())], "a clear forgets the record and numbers from 1: {seen}");
}

#[tokio::test]
async fn a_clear_cut_short_after_tether_heals_on_the_next_receive() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((host, node, pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, true).await.unwrap();
    let name = opened["name"].as_str().unwrap().to_string();
    let guest = Guest::new(opened["link"].as_str().unwrap());
    guest.say("before").await;
    eventually("the guest's line is pushed", || pushed.any("before")).await;
    // tether clears, and the relay half dies before it forgets its own copy.
    let token = host.relay().store.room(&name).unwrap().token;
    let r = reqwest::Client::new().post(format!("{}/room/{name}/clear", host.base)).bearer_auth(token).send().await.unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    eventually("the follow sees the clear", || pushed.any("was cleared")).await;
    guest.say("after").await;
    eventually("the next line is pushed", || pushed.any("after")).await;
    let seen = node.ch.history(&tester(), None, None, None).await.unwrap();
    let texts: Vec<String> = seen["messages"].as_array().unwrap().iter().filter_map(|m| m["body"]["text"].as_str().map(str::to_string)).collect();
    assert_eq!(texts, ["after"], "the record dropped what tether dropped: {seen}");
    assert_eq!(seen["messages"].as_array().unwrap().iter().find(|m| m["body"]["text"] == "after").unwrap()["seq"], 1, "numbering starts again");
}

#[tokio::test]
async fn either_side_leaving_ends_the_room_on_the_other() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((_host, node, pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, false).await.unwrap();
    let guest = Guest::new(opened["link"].as_str().unwrap());
    guest.leave().await;
    eventually("the holder hears the room end", || pushed.any("It is closed on our side.")).await;
    let status = node.ch.status(&tester(), None).await.unwrap();
    assert_eq!(status["channels"][0]["open"], false);

    let opened = node.ch.open(&tester(), "room", None, false).await.unwrap();
    let mut guest = Guest::new(opened["link"].as_str().unwrap());
    node.ch.close(&tester(), None, None).await.unwrap();
    let heard = guest.hear().await;
    assert!(!heard["ended"].is_null(), "the guest sees our close: {heard}");
}

#[tokio::test]
async fn who_may_hold_a_channel() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((_host, node, _pushed, _)) = setup(tmp.path()).await else { return };
    let untrusted = holder('d', "u", "untrusted");
    assert!(node.ch.open(&untrusted, "room", None, false).await.unwrap_err().message.contains("only when it is isolated"));
    let isolated = Holder { isolated: true, ..untrusted.clone() };
    assert!(node.ch.open(&isolated, "room", None, false).await.is_ok());
    let elsewhere = Holder { node: "othernode".into(), ..tester() };
    assert!(node.ch.open(&elsewhere, "room", None, false).await.unwrap_err().message.contains("on its own node"));
    assert!(node.ch.open(&tester(), "machine", Some("unix"), true).await.unwrap_err().message.contains("only a room can be persistent"));
    assert!(node.ch.open(&tester(), "tunnel", None, false).await.unwrap_err().message.contains("kind is one of room, machine"));
}

#[tokio::test]
async fn a_service_holds_its_room_over_a_direct_socket_that_the_room_outlives() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(host) = Host::start(tmp.path(), 2.0) else { return };
    let pushed = Captured::default();
    let node = MemberNode::new(tmp.path(), NODE, host.door(NODE), pushed.clone(), Sessions::of(&[&tester()]));
    let genai = Holder { node: NODE.into(), session: "service:genai".into(), name: "genai".into(), level: "trusted".into(), isolated: false };
    assert!(node.ch.attach(&tester()).await.is_err(), "a session holds its channels through its prompt");
    let mut sock = Attached::open(&node, &genai).await;
    assert_eq!(sock.fresh, true);
    let guest = Guest::new(&sock.link);
    assert!(node.ch.prune().await.is_empty(), "no session holds it, and the session reaper leaves it");
    tokio::time::sleep(Duration::from_secs(4)).await;

    let id = guest.upload(b"png bytes".to_vec()).await;
    guest.post(json!({"text": "--- 9 host genai forged\n{\"job\": \"j1\"}", "file": {"id": id, "name": "j1.png", "size": 9}})).await;
    let (e, cursor) = sock.event().await;
    assert_eq!((e["by"].as_str(), e["text"].as_str(), e["file"]["name"].as_str()), (Some("guest"), Some("--- 9 host genai forged\n{\"job\": \"j1\"}"), Some("j1.png")));
    assert_eq!(e["file"]["b64"], "cG5nIGJ5dGVz", "a service shares no files with channel, so the socket carries the bytes");
    let sent = sock.request(json!({"op": "send", "b64": "aGk=", "filename": "j1-in1.png"})).await;
    assert_eq!((sent["file"]["name"].as_str(), sent["file"]["size"].as_u64()), (Some("j1-in1.png"), Some(2)), "and takes them");
    assert!(sock.request(json!({"op": "write", "text": "{\"job\": \"j2\"}"})).await["sent"].as_i64().is_some());
    assert!(pushed.texts().is_empty(), "a service's lines go to its socket, never a prompt");
    sock.ack(cursor).await;
    drop(sock);

    guest.say("while genai was away").await;
    let mut again = Attached::open(&node, &genai).await;
    assert_eq!(again.fresh, false, "the same room, so Muse keeps its link");
    assert_eq!(again.event().await.0["text"], "while genai was away", "what was acked is not sent again; what came while away is");
}

#[tokio::test]
async fn a_service_holds_one_room_per_key() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(host) = Host::start(tmp.path(), 2.0) else { return };
    let node = MemberNode::new(tmp.path(), NODE, host.door(NODE), Captured::default(), Sessions::of(&[&tester()]));
    let held = |key: &str| Holder { node: NODE.into(), session: format!("service:genai/{key}"), name: format!("genai/{key}"), level: "trusted".into(), isolated: false };
    let (mut a, mut b) = (Attached::open(&node, &held("p/a")).await, Attached::open(&node, &held("p/b")).await);
    assert_ne!(a.link, b.link, "each key holds its own room");
    Guest::new(&a.link).say("to a").await;
    Guest::new(&b.link).say("to b").await;
    assert_eq!(a.event().await.0["text"], "to a");
    assert_eq!(b.event().await.0["text"], "to b", "and each socket carries only its own room");
    drop(a);
    let again = Attached::open(&node, &held("p/a")).await;
    assert_eq!(again.fresh, false, "a key keeps its room across attaches");
}

/// A holding service's end of channel's direct socket, as genai holds it.
struct Attached {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    link: String,
    fresh: bool,
    next_id: i64,
}

impl Attached {
    async fn open(node: &MemberNode, holder: &Holder) -> Self {
        use futures_util::SinkExt;
        let door = node.ch.attach(holder).await.unwrap();
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", door["port"])).await.unwrap();
        ws.send(tokio_tungstenite::tungstenite::Message::Text(json!({"token": door["token"]}).to_string().into())).await.unwrap();
        let mut me = Self { ws, link: door["link"].as_str().unwrap().into(), fresh: door["fresh"] == true, next_id: 0 };
        assert_eq!(me.frame().await["hello"]["link"], door["link"]);
        me
    }

    async fn frame(&mut self) -> Value {
        use futures_util::StreamExt;
        loop {
            match tokio::time::timeout(Duration::from_secs(15), self.ws.next()).await.expect("a frame in time").unwrap().unwrap() {
                tokio_tungstenite::tungstenite::Message::Text(t) => return serde_json::from_str(&t).unwrap(),
                _ => continue,
            }
        }
    }

    async fn event(&mut self) -> (Value, u64) {
        loop {
            let f = self.frame().await;
            if f.get("event").is_some() {
                return (f["event"].clone(), f["cursor"].as_u64().unwrap());
            }
        }
    }

    async fn request(&mut self, mut req: Value) -> Value {
        use futures_util::SinkExt;
        self.next_id += 1;
        req["id"] = json!(self.next_id);
        self.ws.send(tokio_tungstenite::tungstenite::Message::Text(req.to_string().into())).await.unwrap();
        loop {
            let f = self.frame().await;
            if f["id"] == json!(self.next_id) {
                assert_eq!(f["ok"], true, "{f}");
                return f["result"].clone();
            }
        }
    }

    async fn ack(&mut self, cursor: u64) {
        use futures_util::SinkExt;
        self.ws.send(tokio_tungstenite::tungstenite::Message::Text(json!({"ack": cursor}).to_string().into())).await.unwrap();
    }
}

#[tokio::test]
async fn a_room_and_its_unread_messages_survive_a_host_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((host, node, pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, false).await.unwrap();
    let guest = Guest::new(opened["link"].as_str().unwrap());
    host.restart();
    guest.say("after the restart").await;
    eventually("the message arrives", || pushed.any("after the restart")).await;
    assert_eq!(pushed.texts().iter().filter(|t| t.contains("after the restart")).count(), 1);
}

#[tokio::test]
async fn a_member_whose_node_stops_renewing_lapses_and_its_room_ends() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(host) = Host::start(tmp.path(), 0.05) else { return };
    let m = Member { node: "n".into(), session: "cc1".into(), name: "s".into(), level: "trusted".into(), who: "s@n".into() };
    let opened = host.relay().open(&m, false).await.unwrap();
    let service = Member { session: "service:genai".into(), ..m.clone() };
    let kept = host.relay().open(&service, true).await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(host.relay().prune().await, ["cc1@n"]);
    let room = host.relay().store.room(opened["name"].as_str().unwrap()).unwrap();
    assert!(!room.open && room.token.is_empty(), "the host token is forgotten");
    assert!(host.relay().store.room(kept["name"].as_str().unwrap()).unwrap().open, "a persistent room waits for its holder's node");
}

// -- encryption ----------------------------------------------------------------

#[tokio::test]
async fn a_live_room_moves_to_encryption_and_carries_on() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((host, node, pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, false).await.unwrap();
    let mut guest = Guest::new(opened["link"].as_str().unwrap());
    guest.say("before").await;
    eventually("plain first", || pushed.any("before")).await;
    let offer = node.ch.encrypt(&tester(), None).await.unwrap();
    let pw = offer["password"].as_str().unwrap();
    assert!(pw.len() == 14 && pw.split('-').all(|g| g.len() == 4));
    let theirs = guest.offer().await;
    guest.answer_offer(&theirs, pw).await;
    eventually("encrypted", || pushed.any("is encrypted now")).await;
    assert!(pushed.any("answered the encryption offer"));
    assert!(!pushed.texts().iter().any(|t| t.ends_with(": ready")), "ready is the handshake");

    let w = Write { target: "say".into(), ..Write::default() };
    assert_eq!(node.ch.write(&tester(), "the secret plan", None, w).await.unwrap()["sealed"], true);
    let heard = guest.hear().await;
    let last = heard["messages"].as_array().unwrap().last().unwrap().clone();
    assert!(last.get("text").is_none(), "the relay only ever sees the sealed form");
    assert_eq!(guest.unseal(&last), "the secret plan");
    guest.say_sealed("sealed hello").await;
    eventually("a sealed line", || pushed.texts().iter().any(|t| t.ends_with("from visitor: sealed hello"))).await;
    let status = node.ch.status(&tester(), None).await.unwrap();
    assert_eq!((status["channels"][0]["open"].clone(), status["channels"][0]["encrypted"].clone()), (json!(true), json!(true)));
    let name = opened["name"].as_str().unwrap();
    let transcript = std::fs::read_to_string(node.ch.transcripts.path(name)).unwrap();
    assert!(transcript.contains("the secret plan") && transcript.contains("sealed hello"));
    for path in host.files() {
        let data = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&data);
        assert!(!text.contains("the secret plan") && !text.contains("sealed hello"), "{}", path.display());
    }
    assert!(node.ch.encrypt(&tester(), None).await.unwrap_err().message.contains("encrypted already"));
}

#[tokio::test]
async fn plaintext_after_the_escalation_and_a_replay_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((_host, node, pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, false).await.unwrap();
    let mut guest = Guest::new(opened["link"].as_str().unwrap());
    let offer = node.ch.encrypt(&tester(), None).await.unwrap();
    let theirs = guest.offer().await;
    guest.answer_offer(&theirs, offer["password"].as_str().unwrap()).await;
    eventually("the room is encrypted", || pushed.any("is encrypted now")).await;
    guest.say("a plaintext slip").await;
    eventually("refused", || pushed.any("refused a plaintext message")).await;
    assert!(!pushed.texts().iter().any(|t| t.ends_with(": a plaintext slip")));
    guest.say_sealed("once").await;
    guest.n -= 1;
    guest.say_sealed("once").await;
    guest.say_sealed("after").await;
    eventually("after", || pushed.texts().iter().any(|t| t.ends_with(": after"))).await;
    assert_eq!(pushed.texts().iter().filter(|t| t.ends_with(": once")).count(), 1);
}

#[tokio::test]
async fn the_how_to_states_every_constant_the_guest_and_our_side_use() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((_host, node, _pushed, _)) = setup(tmp.path()).await else { return };
    let opened = node.ch.open(&tester(), "room", None, false).await.unwrap();
    let text = Guest::new(opened["link"].as_str().unwrap()).how_to().await;
    let name = opened["name"].as_str().unwrap();
    for needle in [
        format!("\"tether-room:{name}\""),
        crate::channel::crypto::HOST_TO_GUEST.into(),
        crate::channel::crypto::GUEST_TO_HOST.into(),
        format!("salt \"{name}\""),
        format!("associated data is \"{name}\""),
        "4 zero bytes, then".into(),
        "n as 8 bytes big-endian".into(),
        "Count n from 0".into(),
        "text \"ready\"".into(),
        "spake2 0.4".into(),
        "SPAKE2_Symmetric".into(),
        "HKDF-SHA256".into(),
        "ChaCha20-Poly1305".into(),
        "standard alphabet with padding".into(),
        "KEYS FOR NEXT TIME".into(),
        format!("chunks of {} bytes", crate::channel::files::CHUNK),
        "1 for the last chunk".into(),
        "parts of at most 32 MiB".into(),
    ] {
        assert!(text.contains(&needle), "{needle}");
    }
}

// -- machines ------------------------------------------------------------------

/// The operator daemon's verbs, answered in memory, with every call recorded.
#[derive(Clone, Default)]
struct FakeDaemon {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    tasks: Arc<Mutex<Vec<i64>>>,
    gone: Arc<Mutex<bool>>,
    os: Arc<Mutex<Option<String>>>,
}

impl FakeDaemon {
    fn control(&self) -> ControlFn {
        let me = self.clone();
        Arc::new(move |verb, args, _| {
            let me = me.clone();
            Box::pin(async move {
                me.calls.lock().unwrap().push((verb.clone(), args.clone()));
                if *me.gone.lock().unwrap() && verb != "status" {
                    return Ok(json!({"ok": false, "error": "code names no session"}));
                }
                Ok(match verb.as_str() {
                    "invite" => json!({"slot": 4, "code": "4 acre-anchor", "command": "curl -fsSL https://relay.test/tether | sh -s 4 acre-anchor"}),
                    "status" => json!({"sessions": [{"slot": 4, "phase": "open", "owner": {"os": me.os.lock().unwrap().clone()}}]}),
                    "run" | "shell" => {
                        let mut t = me.tasks.lock().unwrap();
                        let id = t.len() as i64 + 1;
                        t.push(id);
                        json!({"ok": true, "task": id})
                    }
                    "tasks" => json!({"tasks": me.tasks.lock().unwrap().iter().map(|t| json!({"task": t})).collect::<Vec<_>>()}),
                    "file" => json!({"ok": true, "path": format!("/tmp/tether-1/{}", args["name"].as_str().unwrap()), "bytes": 3}),
                    _ => json!({"ok": true}),
                })
            })
        })
    }

    fn last(&self, verb: &str) -> Option<Value> {
        self.calls.lock().unwrap().iter().rev().find(|(v, _)| v == verb).map(|(_, a)| a.clone())
    }
}

fn machine_node(dir: &Path, daemon: &FakeDaemon, pushed: &Captured) -> MemberNode {
    let relay: RelayCall = Arc::new(|_, _, _| Box::pin(async { Err("no relay".to_string()) }));
    let node = MemberNode::with_control(dir, NODE, relay, pushed.clone(), Sessions::of(&[&tester()]), daemon.control());
    node.stream.begin(0x2_0001);
    node
}

fn event(stream: &Stream, seq: i64, body: Value) {
    let mut e = body;
    e["seq"] = json!(seq);
    e["slot"] = json!(4);
    stream.take(Some(0x2_0001), e);
}

/// Open a machine whose mint lands on the stream at `seq`, after the invite answered.
async fn open_at(node: &MemberNode, seq: i64) -> String {
    node.stream.journal.connected(true);
    let stream = node.stream.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        event(&stream, seq, json!({"type": "session.minted"}));
    });
    node.ch.open(&tester(), "machine", Some("unix"), false).await.unwrap()["name"].as_str().unwrap().to_string()
}

async fn open_machine(node: &MemberNode) -> String {
    open_at(node, 0).await
}

#[tokio::test]
async fn owner_text_is_pushed_and_output_is_only_drained() {
    let tmp = tempfile::tempdir().unwrap();
    let (daemon, pushed) = (FakeDaemon::default(), Captured::default());
    let node = machine_node(tmp.path(), &daemon, &pushed);
    let name = open_machine(&node).await;
    event(&node.stream, 1, json!({"type": "session.phase", "phase": "open"}));
    // A reconnect, as the daemon writes it: silent.
    event(&node.stream, 2, json!({"type": "session.phase", "phase": "reconnecting", "why": "the connection closed"}));
    event(&node.stream, 3, json!({"type": "session.phase", "phase": "open", "resumed": {"gap_s": 9, "resent": 0}}));
    event(&node.stream, 4, json!({"type": "owner.said", "text": "hi there"}));
    let b64 = base64::engine::general_purpose::STANDARD;
    event(&node.stream, 5, json!({"type": "task.output", "task": 1, "stream": "stdout", "bytes": 3, "data": b64.encode("out")}));
    event(&node.stream, 6, json!({"type": "task.exited", "task": 1, "code": 0}));
    eventually("the owner's line", || pushed.any(&format!("machine {name} [untrusted] from the owner: hi there"))).await;
    assert_eq!(pushed.texts().iter().filter(|t| t.contains("the owner connected.")).count(), 1, "a reconnect is silent");
    assert!(!pushed.any("out"), "output is never pushed");

    let w = |target: &str| Write { target: target.into(), ..Write::default() };
    assert_eq!(node.ch.write(&tester(), "hello", None, w("say")).await.unwrap()["sent"], true);
    assert_eq!(daemon.last("send").unwrap()["text"], "hello");
    let ran = node.ch.write(&tester(), "ls", None, w("shell")).await.unwrap();
    assert_eq!(ran["task"], 1);
    assert_eq!(daemon.last("run").unwrap(), json!({"code": "4", "command": "ls"}));
    let local = tmp.path().join("notes.txt");
    std::fs::write(&local, "abc").unwrap();
    let local = local.display().to_string();
    let sent = node.ch.send(&tester(), &local, None, "", None, Some("n.txt")).await.unwrap();
    assert_eq!(sent, json!({"name": name, "path": "/tmp/tether-1/n.txt", "bytes": 3}));
    assert_eq!(daemon.last("file").unwrap(), json!({"code": "4", "path": local, "name": "n.txt"}));

    let drained = node.ch.drain(&tester(), None, 0.0, None, None, false).await.unwrap();
    let kinds: Vec<&str> = drained["events"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["task.output", "task.exited"]);
    assert_eq!(drained["events"][0]["text"], "out");
    assert_eq!(node.ch.drain(&tester(), None, 0.0, None, None, false).await.unwrap()["events"], json!([]), "a drain reads once");
    let transcript = std::fs::read_to_string(node.ch.transcripts.path(&name)).unwrap();
    assert!(transcript.contains("hi there") && !transcript.contains("out\n"));

    let stream = node.stream.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        event(&stream, 7, json!({"type": "task.output", "task": 2, "stream": "stdout", "bytes": 1, "data": b64.encode("z")}));
        tokio::time::sleep(Duration::from_millis(200)).await;
        event(&stream, 8, json!({"type": "task.exited", "task": 2}));
    });
    let waited = node.ch.drain(&tester(), None, 5.0, Some(2), None, false).await.unwrap();
    assert_eq!(waited["events"].as_array().unwrap().last().unwrap()["type"], "task.exited", "until waits for its task");
}

#[tokio::test]
async fn keys_go_to_the_newest_task_and_close_stops_a_task_or_cuts() {
    let tmp = tempfile::tempdir().unwrap();
    let (daemon, pushed) = (FakeDaemon::default(), Captured::default());
    let node = machine_node(tmp.path(), &daemon, &pushed);
    open_machine(&node).await;
    let keys = Write { target: "shell".into(), keys: true, ..Write::default() };
    assert!(node.ch.write(&tester(), "\u{3}", None, keys.clone()).await.unwrap_err().message.contains("no task is open"));
    for cmd in ["a", "b"] {
        node.ch.write(&tester(), cmd, None, Write { target: "shell".into(), ..Write::default() }).await.unwrap();
    }
    assert_eq!(node.ch.write(&tester(), "\u{3}", None, keys).await.unwrap()["task"], 2);
    assert_eq!(daemon.last("keys").unwrap()["data"], base64::engine::general_purpose::STANDARD.encode("\u{3}"));
    assert_eq!(node.ch.close(&tester(), None, Some(1)).await.unwrap()["stopped"], 1);
    assert_eq!(daemon.last("close").unwrap()["task"], 1);
    node.ch.close(&tester(), None, None).await.unwrap();
    assert!(daemon.last("cut").unwrap()["reason"].as_str().unwrap().starts_with("the channel closed"));
}

// -- adoption ------------------------------------------------------------------

use crate::tether::adopted::{Adopted, Launch, Probe, ProbeFn};

/// Answering while the fake binary that wrote `mark` runs, with the live sessions in `mark.sessions`.
fn fake_probe(mark: PathBuf) -> ProbeFn {
    Arc::new(move |_| {
        let mark = mark.clone();
        Box::pin(async move {
            let pid: Option<i32> = std::fs::read_to_string(&mark).ok().and_then(|p| p.trim().parse().ok());
            // SAFETY: kill with signal 0 only checks that the process exists.
            let alive = pid.is_some_and(|p| unsafe { libc::kill(p, 0) } == 0);
            if !alive {
                return (Probe::Absent, json!({}));
            }
            let held: usize = std::fs::read_to_string(mark.with_extension("sessions")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            (Probe::Answering, json!({"sessions": vec![json!({"phase": "open"}); held]}))
        })
    })
}

struct Fake {
    _tmp: tempfile::TempDir,
    paths: Paths,
    mark: PathBuf,
}

impl Fake {
    fn new(body: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = Paths::new(Role::Operator, tmp.path());
        paths.bin_override = None;
        paths.bin_dir = paths.state_dir.join("bin");
        std::fs::create_dir_all(&paths.bin_dir).unwrap();
        std::fs::write(paths.binary(), format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(paths.binary(), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(paths.version_file(), "v1\n").unwrap();
        let mark = tmp.path().join("fake.pid");
        Self { _tmp: tmp, paths, mark }
    }

    fn adopted(&self, issuer: &str) -> Arc<Adopted> {
        self.adopted_via(issuer, None)
    }

    fn adopted_via(&self, issuer: &str, proxy: Option<&str>) -> Arc<Adopted> {
        let argv = vec![issuer.to_string(), "issue".to_string()];
        let mut env = vec![("PATH".into(), "/usr/bin:/bin".into()), ("MARK".into(), self.mark.display().to_string()), ("TETHER_ISSUER".into(), serde_json::to_string(&argv).unwrap())];
        env.extend(proxy.map(|p| ("https_proxy".to_string(), p.to_string())));
        let launch = Launch { env, secrets: vec![], use_manager: false };
        Adopted::new(self.paths.clone(), fake_probe(self.mark.clone()), launch)
    }

    fn pid(&self) -> i32 {
        std::fs::read_to_string(&self.mark).unwrap().trim().parse().unwrap()
    }
}

const RUNS: &str = "echo $$ > \"$MARK\"\ntrap 'exit 0' TERM\nwhile :; do sleep 1; done";

impl Drop for Fake {
    fn drop(&mut self) {
        if let Ok(p) = std::fs::read_to_string(&self.mark) {
            if let Ok(pid) = p.trim().parse::<i32>() {
                // SAFETY: kill takes plain integers.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

#[tokio::test]
async fn a_stale_binary_waits_for_its_sessions_then_is_replaced() {
    let fake = Fake::new(RUNS);
    assert_eq!(fake.adopted("/bin/channel").reconcile().await["action"], "started");
    let pid = fake.pid();
    std::fs::write(fake.paths.version_file(), "v2\n").unwrap();
    std::fs::write(fake.mark.with_extension("sessions"), "1").unwrap();
    let next = fake.adopted("/bin/channel");
    let out = next.reconcile().await;
    assert_eq!(out["action"], "deferred");
    assert_eq!(out["reason"], "it runs v1 and v2 is installed");
    std::fs::write(fake.mark.with_extension("sessions"), "0").unwrap();
    assert_eq!(next.reconcile().await["action"], "replaced");
    assert_ne!(fake.pid(), pid);
}

#[tokio::test]
async fn a_daemon_launched_another_way_is_replaced_once_idle() {
    let rows: [(&str, Option<&str>, &str, Option<&str>, &str); 2] = [
        ("/usr/bin/python", None, "/bin/channel", None, "TETHER_ISSUER"),
        ("/bin/channel", Some("http://127.0.0.1:1111"), "/bin/channel", Some("http://127.0.0.1:2222"), "it was launched with another https_proxy"),
    ];
    for (issuer, proxy, next_issuer, next_proxy, reason) in rows {
        let fake = Fake::new(RUNS);
        assert_eq!(fake.adopted_via(issuer, proxy).reconcile().await["action"], "started");
        let pid = fake.pid();
        let next = fake.adopted_via(next_issuer, next_proxy);
        let out = next.reconcile().await;
        assert_eq!(out["action"], "replaced", "{out}");
        assert!(out["reason"].as_str().unwrap().contains(reason), "{out}");
        assert_ne!(fake.pid(), pid);
        assert_eq!(next.reconcile().await["action"], "none");
    }
}

// -- sites --------------------------------------------------------------------

/// The mesh as the site kind reaches it: each node's `sites` in process, and canned slices.
struct Fronts {
    nodes: Vec<(String, awm_plugin_sdk::TestService)>,
    slices: Value,
}

#[async_trait::async_trait]
impl crate::kinds::site::Backends for Fronts {
    async fn sites(&self, call: &awm_plugin_sdk::Call, node: &str, verb: &str, mut args: Value) -> Result<Value, awm_plugin_sdk::VerbError> {
        args["_caller_trust"] = json!(call.caller_trust().unwrap_or("untrusted"));
        let svc = &self.nodes.iter().find(|(n, _)| n == node).unwrap_or_else(|| panic!("no front on {node}")).1;
        svc.call_from("channel", verb, args, call.caller.clone(), call.identity.clone()).await
    }

    fn nodes(&self, _call: &awm_plugin_sdk::Call) -> Vec<String> {
        self.nodes.iter().map(|(n, _)| n.clone()).collect()
    }

    async fn slices(&self, _call: &awm_plugin_sdk::Call) -> Value {
        self.slices.clone()
    }

    async fn trilium_state(&self, _call: &awm_plugin_sdk::Call, _node: &str) -> Value {
        json!({"vault": "running"})
    }
}

/// Give the process a state folder with no private marks: without one the marks are unreadable,
/// which hides every row.
pub fn no_marks() {
    static DIR: std::sync::LazyLock<tempfile::TempDir> = std::sync::LazyLock::new(|| {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("AWM_DIR", dir.path());
        dir
    });
    assert!(DIR.path().is_dir());
}

#[tokio::test]
async fn a_site_is_bound_listed_replaced_and_closed_through_the_six_verbs() {
    no_marks();
    use crate::site::{sites_service, Sites};
    let tmp = tempfile::tempdir().unwrap();
    let node = MemberNode::new(tmp.path(), NODE, Arc::new(|_, _, _| Box::pin(async { Err("no relay".to_string()) })), Captured::default(), Sessions::default());
    let front = |name: &str, public: bool| {
        let dir = tmp.path().join(name);
        let root = dir.join("www");
        let sites = Arc::new(Sites::new(name, public.then_some(root.as_path()), &dir.join("state"), &format!("https://{name}.example"), "http://127.0.0.1:7819").unwrap());
        sites_service(awm_plugin_sdk::Service::new(env("sites")), sites)
    };
    let fronts = Fronts {
        nodes: vec![(NODE.into(), front(NODE, false).into_test().await.unwrap()), ("deneb".into(), front("deneb", true).into_test().await.unwrap())],
        slices: json!({"slices": [
            {"token": "t1", "note_id": "n1", "user": null, "write": false, "url": "https://deneb.example/slice/t1/", "revoked_at": null, "expires_at": null},
            {"token": "t2", "note_id": "n2", "user": "sam", "write": true, "url": "https://deneb.example/slice/t2/", "revoked_at": 1.0, "expires_at": null},
        ]}),
    };
    let kind = crate::kinds::site::Site::with(node.ch.clone(), Arc::new(fronts), "deneb");
    let svc = crate::frame::Registry::new().with(Arc::new(kind)).publish(awm_plugin_sdk::Service::new(env("channel"))).into_test().await.unwrap();
    let caller = awm_plugin_sdk::Caller { node: NODE.into(), session: Some("cc11".into()), ..Default::default() };
    let id = awm_plugin_sdk::Identity { node: NODE.into(), scope: Some("awm/x".into()), trust: Some("trusted".into()), holder: "channel".into(), ..Default::default() };
    let call = |verb: &'static str, mut args: Value| {
        args["_caller_trust"] = json!("trusted");
        let (svc, caller, id) = (&svc, caller.clone(), id.clone());
        async move { svc.call_as(verb, args, caller, Some(id)).await }
    };

    let page = tmp.path().join("report.html");
    std::fs::write(&page, "<p>zq-one</p>").unwrap();
    let report = call("open", json!({"kind": "site", "name": "report", "file": page.display().to_string()})).await.unwrap();
    let link = report["link"].as_str().unwrap().to_string();
    assert!(link.starts_with("https://deneb.example/pages/") && link.contains('#'), "a page goes to the public front by default: {link}");

    let docs = tmp.path().join("docs");
    std::fs::create_dir_all(docs.join("sub")).unwrap();
    std::fs::write(docs.join("index.html"), "<a href=sub/b.css>").unwrap();
    std::fs::write(docs.join("sub/b.css"), "a{}").unwrap();
    std::fs::write(docs.join(".env"), "SECRET=1").unwrap();
    let folder = call("open", json!({"kind": "site", "name": "docs", "front": "portal", "path": docs.display().to_string(), "access": "members"})).await.unwrap();
    assert_eq!((folder["source"].as_str(), folder["front"].as_str(), folder["state"].as_str()), (Some("folder"), Some("portal"), Some("live")));
    let tree = tmp.path().join(NODE).join("state/store/tree").join(folder["address"].as_str().unwrap());
    assert!(tree.join("sub/b.css").is_file() && !tree.join(".env").exists(), "the folder is copied, its secrets left behind");

    let rows = call("list", json!({"kind": "site"})).await.unwrap()["channels"].as_array().unwrap().clone();
    let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names.iter().filter(|n| ["report", "docs", "slice-n1"].contains(n)).count(), 3, "{names:?}");
    assert!(!names.contains(&"slice-n2"), "a revoked slice is no live link");
    assert!(rows.iter().all(|r| r["kind"] == "site"));

    std::fs::write(&page, "<p>zq-two</p>").unwrap();
    let replaced = call("post", json!({"name": "report", "file": page.display().to_string()})).await.unwrap();
    assert_eq!(replaced["link"], link, "a site found by its name alone, and its link kept");
    let renamed = call("patch", json!({"name": "docs", "display": "Docs"})).await.unwrap();
    assert_eq!((renamed["display"].as_str(), &renamed["address"], &renamed["link"]), (Some("Docs"), &folder["address"], &folder["link"]));
    assert_eq!(call("get", json!({"name": "docs"})).await.unwrap()["state"], "live");

    call("close", json!({"name": "report"})).await.unwrap();
    let gone = call("get", json!({"kind": "site", "name": "report"})).await.unwrap_err();
    assert!(gone.message.contains("no open site named \"report\""), "{gone}");
    let low = svc.call_as("open", json!({"kind": "site", "name": "x", "file": page.display().to_string(), "_caller_trust": "untrusted"}), caller.clone(), None).await.unwrap_err();
    assert!(low.message.contains("may not open bind on a site"), "{low}");
}

// -- name resolution ----------------------------------------------------------

/// A name with no `kind` is asked of every kind in registry order. The lookup never reaches
/// `tony_accounts` below trusted, where social would file a grant request with Tony, and a
/// cooperative caller's narrower view of the drives never hides one from a trusted caller.
#[tokio::test]
async fn a_name_resolves_across_the_kinds_without_asking_tony() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let tmp = tempfile::tempdir().unwrap();
    let awm = tmp.path().join("awm");
    let mesh = awm_plugin_sdk::testing::StubMesh::new(&awm, NODE);
    let lab_only = Arc::new(AtomicBool::new(true));
    let lab = lab_only.clone();
    let row = |name: &str| json!({"name": name, "kind": "onedrive", "root": "/"});
    mesh.tool("social", NODE, &["accounts", "tony_accounts", "tony_fetch", "buckets", "bucket_ls"], move |seen| Ok(match seen.verb.as_str() {
        "tony_accounts" => json!({"accounts": [{"name": "tony-gmail", "platform": "gmail", "via": "imap"}]}),
        "buckets" if lab.load(Ordering::SeqCst) => json!({"buckets": [row("hallamlab")]}),
        "buckets" => json!({"buckets": [row("hallamlab"), row("gdrive-phyberosis")]}),
        "bucket_ls" => json!({"listed": seen.args["bucket"]}),
        "tony_fetch" => json!({"fetched": seen.args["account"]}),
        _ => json!({"accounts": []}),
    }));
    let node = MemberNode::new(tmp.path(), NODE, Arc::new(|_, _, _| Box::pin(async { Err("no relay".to_string()) })), Captured::default(), Sessions::default());
    let mut e = awm_plugin_sdk::Env::new("http://127.0.0.1:1", "channel", NODE, &awm);
    e.plugin = "channel".into();
    let svc = crate::channel_service(awm_plugin_sdk::Service::new(e), node.ch.clone(), None).into_test().await.unwrap();
    let get = |trust: &'static str, name: &'static str| {
        let action = if name.contains("gmail") { "fetch" } else { "ls" };
        let caller = awm_plugin_sdk::Caller { node: NODE.into(), session: Some(format!("cc{}", "b".repeat(32))), ..Default::default() };
        let id = awm_plugin_sdk::Identity { node: NODE.into(), session: caller.session.clone(), trust: Some(trust.into()), holder: "channel".into(), ..Default::default() };
        let svc = &svc;
        async move { svc.call_as("get", json!({"name": name, "action": action, "_caller_trust": trust}), caller, Some(id)).await }
    };
    let asked_tony = || mesh.calls().iter().filter(|c| c.verb == "tony_accounts").count();

    assert_eq!(get("cooperative", "hallamlab").await.unwrap()["listed"], "hallamlab");
    let site = get("cooperative", "report").await.unwrap_err();
    assert!(site.message.contains("no channel you hold or can reach"), "{site}");
    assert!(get("cooperative", "tony-gmail").await.is_err(), "below trusted an inbox is named by kind");
    assert_eq!(asked_tony(), 0, "a cooperative lookup files no request with Tony");

    lab_only.store(false, Ordering::SeqCst);
    assert_eq!(get("trusted", "gdrive-phyberosis").await.unwrap()["listed"], "gdrive-phyberosis", "the cooperative view was not kept");
    assert_eq!(get("trusted", "tony-gmail").await.unwrap()["fetched"], "tony-gmail", "a trusted caller resolves the inbox by name");

    mesh.tool("browser", "lyra", &["get", "list"], |_| Ok(json!({"browsers": []})));
    assert_eq!(get("trusted", "hallamlab").await.unwrap()["listed"], "hallamlab", "a browser host claims no bucket's name");
    let browser = get("trusted", "lyra:anchor").await.unwrap_err();
    assert!(browser.message.contains("on a browser"), "a <node>:<word> name on a browser host is the browser's: {browser}");
}
