//! The SDK on the mesh with no gateway: two plugins in-process under a temporary `AWM_DIR`,
//! with the files the gateway writes, a stand-in register and control socket, a stub
//! `gateway.sock` for tokens, and a stub edge to a second node.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_plugin_sdk::axum::extract::ws::WebSocketUpgrade;
use awm_plugin_sdk::axum::routing::{get, post};
use awm_plugin_sdk::axum::{Json, Router};
use awm_plugin_sdk::{Build, Call, CallOpts, Env, Hub, HubError, Service, Session, VerbError, WsMsg};
use awm_proto::mesh::{parse_socket_name, write_json, Hello, Identity, Link, Op, Paths, Tunnel};
use awm_trust::mesh::{hello, link_hash, now, sign_link, Key};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

const HERE: &str = "here";
const FAR: &str = "far";

static DROPPED: AtomicBool = AtomicBool::new(false);

struct DropFlag;

impl Drop for DropFlag {
    fn drop(&mut self) {
        DROPPED.store(true, Ordering::SeqCst);
    }
}

fn service(env: Env) -> Service {
    let tool = env.plugin.clone();
    let t = tool.as_str();
    Service::new(env)
        .verb(t, "echo", "", json!([{"name": "text", "required": true}]), |c: Call| async move {
            Ok::<_, VerbError>(json!({"text": c.args["text"], "build": c.ctx.env().build}))
        })
        .verb(t, "whoami", "", json!([]), |c: Call| async move {
            let a = &c.args;
            Ok::<_, VerbError>(json!({"caller": c.caller, "remote": c.remote(), "plugin": c.plugin, "identity": c.identity, "trust": a["_caller_trust"], "scope": a["_caller_scope"],
                "caller_plugin": a["_caller_plugin"]}))
        })
        .verb(t, "slow", "", json!([]), |c: Call| async move {
            let _flag = DropFlag;
            c.cancel.cancelled().await;
            Ok::<_, VerbError>(json!("never"))
        })
        .verb(t, "emit", "", json!([]), |c: Call| async move { Ok::<_, VerbError>(c.ctx.emit(c.str_arg("topic").unwrap_or_default(), &c.args["payload"])) })
        .verb(t, "cat", "", json!([{"name": "file", "required": true}]), |c: Call| async move {
            let path = c.str_arg("file").unwrap_or_default().to_string();
            Ok::<_, VerbError>(json!({"path": path, "text": std::fs::read_to_string(&path)?}))
        })
        .verb(t, "where", "", json!([]), |c: Call| async move { Ok::<_, VerbError>(json!({"node": c.ctx.env().node})) })
        .verb(t, "forward", "", json!([]), |c: Call| async move {
            let (tool, verb) = (c.str_arg("tool").unwrap_or_default(), c.str_arg("verb").unwrap_or_default());
            let args = c.args.get("args").cloned().unwrap_or(json!({"text": "fwd"}));
            c.hub().call(tool, verb, args, None).await.map_err(|e| VerbError::runtime(e.to_string()))
        })
        .verb(t, "send", "", json!([]), |c: Call| async move { Ok::<_, VerbError>(c.declared_args()) })
        .session("echo", |s: Session| async move {
            let mut bridge = s.open_bridge().await?;
            bridge.send_json(&json!({"init": s.init})).await?;
            while let Some(msg) = bridge.recv().await {
                if matches!(msg, WsMsg::Close(_)) || bridge.send(msg).await.is_err() {
                    break;
                }
            }
            Ok(())
        })
}

const VERBS: [&str; 8] = ["echo", "whoami", "slow", "emit", "cat", "where", "forward", "send"];

fn manifest(plugin: &str) -> String {
    let verbs: Vec<String> = VERBS.iter().map(|v| format!("{v:?}")).collect();
    format!(
        "[plugin]\nname = {plugin:?}\n[[service]]\nname = {plugin:?}\n[[tool]]\nname = {plugin:?}\nnode = true\nverbs = [{}]\n\
         [tool.verb.cat]\nfiles = [\"file\"]\n\
         [tool.verb.send]\nrename = \"post\"\nhide = [\"raw\"]\nfix = {{ quiet = true }}\ncontext = {{ who = \"session\", from = \"node\" }}\n",
        verbs.join(", ")
    )
}

fn entry(plugin: &str, key: &Key, builds: Value) -> Value {
    let mut verbs: Vec<Value> = VERBS.iter().map(|v| json!({"name": v, "level": "public", "user": *v != "send"})).collect();
    verbs.push(json!({"name": "post", "level": "public", "user": true, "of": "send"}));
    verbs[4]["files"] = json!(["file"]);
    json!({"tool": plugin, "plugin": plugin, "service": plugin, "key": key.public(), "verbs": verbs, "node_arg": true, "builds": builds})
}

fn caller(node: &str, plugin: &str, key: &Key, verbs: &[&str]) -> Value {
    json!({"node": node, "plugin": plugin, "key": key.public(), "verbs": verbs, "user": ["*"], "emits": ["*"], "sessions": ["*"]})
}

/// One node's `AWM_DIR`, its node key and its plugins' keys.
struct Node {
    paths: Paths,
    key: Key,
}

impl Node {
    fn new(root: &Path, name: &str) -> Self {
        let paths = Paths::new(root.join(name));
        let key = Key::load_or_create(&paths.node_key()).unwrap();
        Self { paths, key }
    }

    fn plugin_key(&self, plugin: &str) -> Key {
        Key::load_or_create(&self.paths.plugin_key(plugin)).unwrap()
    }
}

struct Mesh {
    _dir: tempfile::TempDir,
    here: Node,
    far: Node,
    client: Hub,
    client_key: Key,
    registered: Arc<Mutex<Vec<Value>>>,
}

impl Mesh {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (here, far) = (Node::new(dir.path(), HERE), Node::new(dir.path(), FAR));
        let plugin_dir = dir.path().join("plugins");
        for p in ["alpha", "beta"] {
            std::fs::create_dir_all(plugin_dir.join(p)).unwrap();
            std::fs::write(plugin_dir.join(p).join("awm-plugin.toml"), manifest(p)).unwrap();
        }
        let (alpha, beta, client_key) = (here.plugin_key("alpha"), here.plugin_key("beta"), here.plugin_key("client"));
        let sock = |node: &Node, s: &str, b: Build| node.paths.socket(s, b).display().to_string();
        let catalogue = json!({"node": HERE, "nodes": {
            HERE: {"node": HERE, "connected": true, "key": here.key.public(), "entries": [
                entry("alpha", &alpha, json!([{"build": "stable", "version": "1", "up": true, "socket": sock(&here, "alpha", Build::Stable)}])),
                entry("beta", &beta, json!([
                    {"build": "stable", "version": "1", "up": true, "socket": sock(&here, "beta", Build::Stable)},
                    {"build": "experimental", "version": "2", "up": true, "socket": sock(&here, "beta", Build::Experimental)},
                ])),
            ]},
            FAR: {"node": FAR, "connected": true, "key": far.key.public(), "entries": [entry("beta", &far.plugin_key("beta"), json!([{"build": "stable", "version": "1", "up": true}]))]},
        }});
        write_json(&here.paths.catalogue(), &catalogue).unwrap();
        let nodes = json!({HERE: here.key.public(), FAR: far.key.public()});
        write_json(&here.paths.nodes(), &nodes).unwrap();
        write_json(&far.paths.nodes(), &nodes).unwrap();
        let client_verbs: Vec<&str> = VERBS.iter().copied().filter(|v| *v != "send").collect();
        let gateway = caller(HERE, "gateway", &here.key, &["*"]);
        write_json(&here.paths.callers("beta"), &json!({"service": "beta", "callers": [
            caller(HERE, "client", &client_key, &client_verbs), caller(FAR, "client", &client_key, &["*"]), caller(HERE, "alpha", &alpha, &["*"]), gateway,
            caller(FAR, "gateway", &far.key, &["*"]),
        ]}))
        .unwrap();
        write_json(&here.paths.callers("alpha"), &json!({"service": "alpha", "callers": [caller(HERE, "client", &client_key, &["*"]), caller(HERE, "beta", &beta, &["*"])]}))
            .unwrap();
        write_json(&far.paths.callers("beta"), &json!({"service": "beta", "callers": [caller(HERE, "beta", &beta, &["*"]), caller(HERE, "client", &client_key, &["*"])],
            "relayed": [{"node": "*", "verbs": ["echo"]}, {"node": "granted", "verbs": ["where"]}]}))
            .unwrap();

        let registered = Arc::new(Mutex::new(Vec::new()));
        let url = stand_in_gateway(registered.clone()).await;
        stub_gateway_socket(&here);
        stub_edge(here.paths.edge(FAR), far.paths.clone());
        let env = |node: &Node, name: &str, plugin: &str, build: Build| {
            let mut env = Env::new(&url, plugin, name, &node.paths.awm_dir);
            env.build = build;
            env.socket = node.paths.socket(plugin, build);
            env.plugin_dir = Some(plugin_dir.join(plugin));
            env
        };
        for env in [
            env(&here, HERE, "alpha", Build::Stable),
            env(&here, HERE, "beta", Build::Stable),
            env(&here, HERE, "beta", Build::Experimental),
            env(&far, FAR, "beta", Build::Stable),
        ] {
            let socket = env.socket.clone();
            tokio::spawn(service(env).run());
            for _ in 0..200 {
                if UnixStream::connect(&socket).await.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let client = Hub::new(&here.paths.awm_dir, HERE, "client", here.paths.plugin_key("client"));
        Self { _dir: dir, here, far, client, client_key, registered }
    }

    fn socket(&self, service: &str, build: Build) -> PathBuf {
        self.here.paths.socket(service, build)
    }
}

/// `/hub/service/register` and a control socket that holds still.
async fn stand_in_gateway(registered: Arc<Mutex<Vec<Value>>>) -> String {
    let app = Router::new()
        .route("/hub/service/register", post(move |Json(body): Json<Value>| {
            let registered = registered.clone();
            async move {
                let sid = body["name"].clone();
                registered.lock().unwrap().push(body);
                Json(json!({"service_id": sid}))
            }
        }))
        .route("/hub/service/control/{sid}", get(|ws: WebSocketUpgrade| async move {
            ws.on_upgrade(|mut socket| async move { while let Some(Ok(_)) = socket.recv().await {} })
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { awm_plugin_sdk::axum::serve(listener, app).await.unwrap() });
    url
}

fn identity(node: &str, session: &str, holder: &str) -> Identity {
    Identity {
        node: node.into(),
        session: Some(session.into()),
        trust: Some("cooperative".into()),
        scope: Some("awm/x".into()),
        holder: holder.into(),
        expires: now() + 60,
        ..Identity::default()
    }
}

/// `gateway.sock`'s token verbs over an in-memory table, admitting every hello.
fn stub_gateway_socket(node: &Node) {
    let tokens = Arc::new(Mutex::new(std::collections::HashMap::from([("awmid1.here.local".to_string(), identity(HERE, "s1", "beta"))])));
    let (listener, key) = (UnixListener::bind(node.paths.gateway()).unwrap(), node.key.clone());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (tokens, key) = (tokens.clone(), key.clone());
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut lines = BufReader::new(r).lines();
                let hello: Hello = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                let body: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                let a = &body["args"];
                let token = a["token"].as_str().unwrap_or_default().to_string();
                let found = tokens.lock().unwrap().get(&token).cloned();
                let reply = match (body["verb"].as_str().unwrap(), found) {
                    ("token_resolve", Some(id)) => json!({"ok": true, "result": id}),
                    ("token_child", Some(mut id)) => {
                        let child = format!("awmid1.here.child-{}", a["to"].as_str().unwrap());
                        id.via.push(std::mem::replace(&mut id.holder, a["to"].as_str().unwrap().into()));
                        tokens.lock().unwrap().insert(child.clone(), id);
                        json!({"ok": true, "result": {"token": child}})
                    }
                    ("token_link", _) => {
                        let mut chain: Vec<Link> = serde_json::from_value(a.get("chain").cloned().unwrap_or(json!([]))).unwrap();
                        let last = chain.last().cloned().unwrap();
                        let link = Link {
                            token,
                            prev: Some(link_hash(&last)),
                            signer: HERE.into(),
                            holder: format!("{HERE}/{}", hello.plugin),
                            audience: a["to"].as_str().unwrap().into(),
                            audience_node: a["to_node"].as_str().unwrap().into(),
                            identity: last.identity.clone(),
                            iat: now(),
                            exp: last.exp,
                            sig: String::new(),
                        };
                        chain.push(sign_link(&key, link));
                        json!({"ok": true, "result": {"chain": chain}})
                    }
                    _ => json!({"ok": false, "status": 403, "error": "unknown or dead token"}),
                };
                w.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
            });
        }
    });
}

/// `<run>/edge/far.sock`: read the tunnel line and splice the connection onto the far socket.
fn stub_edge(path: PathBuf, far: Paths) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        while let Ok((mut near, _)) = listener.accept().await {
            let far = far.clone();
            tokio::spawn(async move {
                let mut first = Vec::new();
                let mut byte = [0u8; 1];
                while near.read_exact(&mut byte).await.is_ok() && byte[0] != b'\n' {
                    first.push(byte[0]);
                }
                let tunnel: Tunnel = serde_json::from_slice(&first).unwrap();
                let (service, build) = parse_socket_name(&tunnel.tunnel).unwrap();
                let mut there = UnixStream::connect(far.socket(service, build)).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut near, &mut there).await;
            });
        }
    });
}

/// A hello and body line, as a caller signs them.
fn signed(key: &Key, node: &str, plugin: &str, to: &str, op: Op, body: &Value) -> (String, String) {
    let body = body.to_string();
    (serde_json::to_string(&hello(key, node, plugin, to, op, &body)).unwrap(), body)
}

/// Send one exchange by hand and read the answer line.
async fn raw(socket: &Path, (hello, body): &(String, String)) -> Value {
    let mut s = UnixStream::connect(socket).await.unwrap();
    s.write_all(format!("{hello}\n{body}\n").as_bytes()).await.unwrap();
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).await.unwrap();
    serde_json::from_str(&line).unwrap()
}

#[tokio::test]
async fn a_direct_call_names_its_caller() {
    let m = Mesh::start().await;
    let who = m.client.call("beta", "whoami", json!({"_caller_scope": "forged", "_caller_trust": "untrusted"}), None).await.unwrap();
    assert_eq!((who["plugin"].as_str(), who["caller_plugin"].as_str(), who["trust"].as_str()), (Some("client"), Some("client"), Some("trusted")));
    assert_eq!((who["caller"]["node"].as_str(), who["caller"]["lane"].as_str(), who["scope"].as_str()), (Some(HERE), Some("service"), None));
    assert_eq!(m.client.call("beta", "echo", json!({"text": "hi"}), Some(HERE)).await.unwrap()["text"], "hi");
    let e = m.client.call("beta", "nope", json!({}), None).await.unwrap_err();
    assert!(matches!(e, HubError::NotInstalled { .. }), "an unknown verb fails before any dial: {e}");
    let e = m.client.call("beta", "echo", json!({}), None).await.unwrap_err();
    assert!(matches!(&e, HubError::Verb { error_class: Some(c), .. } if c == "ValueError"), "{e}");
    let reg = m.registered.lock().unwrap().clone();
    let exp = reg.iter().find(|b| b["name"] == "beta" && b["build"] == "experimental").expect("the experimental build registered");
    assert_eq!(exp["socket"].as_str(), Some(m.socket("beta", Build::Experimental).display().to_string().as_str()));
    assert_eq!((exp["key"].as_str(), exp["sdk"].as_str()), (Some(m.here.plugin_key("beta").public().as_str()), Some(env!("CARGO_PKG_VERSION"))));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(m.socket("beta", Build::Stable)).unwrap().permissions().mode() & 0o777, 0o666);
}

#[tokio::test]
async fn a_caller_the_list_does_not_name_is_refused() {
    let m = Mesh::start().await;
    let stranger = Hub::new(&m.here.paths.awm_dir, HERE, "stranger", m.here.paths.plugin_key("stranger"));
    let e = stranger.call("beta", "echo", json!({"text": "x"}), None).await.unwrap_err();
    assert_eq!(e.status(), Some(403), "{e}");
    let e = m.client.call("beta", "send", json!({}), None).await.unwrap_err();
    assert_eq!(e.status(), Some(403), "an unlisted verb: {e}");
    let once = signed(&m.client_key, HERE, "client", "beta", Op::Call, &json!({"tool": "beta", "verb": "echo", "args": {"text": "x"}}));
    let socket = m.socket("beta", Build::Stable);
    assert_eq!(raw(&socket, &once).await["ok"], true);
    let again = raw(&socket, &once).await;
    assert_eq!((again["ok"].as_bool(), again["status"].as_u64()), (Some(false), Some(403)), "a replayed hello: {again}");
}

#[tokio::test]
async fn a_user_verb_derives_its_service_verb() {
    let m = Mesh::start().await;
    let socket = m.socket("beta", Build::Stable);
    let call = |args: Value, verb: &str| {
        let body = json!({"tool": "beta", "verb": verb, "face": "user", "args": args, "caller": {"node": HERE, "lane": "local", "session": "s9", "trust": "trusted"}});
        signed(&m.here.key, HERE, "gateway", "beta", Op::Call, &body)
    };
    let got = raw(&socket, &call(json!({"text": 1, "_caller_trust": "trusted"}), "post")).await;
    assert_eq!(got["result"], json!({"text": 1, "quiet": true, "who": "s9", "from": HERE}), "{got}");
    let hidden = raw(&socket, &call(json!({"raw": 1}), "post")).await;
    assert_eq!(hidden["status"], 400, "{hidden}");
    assert_eq!(raw(&socket, &call(json!({}), "send")).await["status"], 404, "a renamed verb has no user verb under its old name");
    let by_name = signed(&m.client_key, HERE, "client", "beta", Op::Call, &json!({"fn": "echo", "args": {"text": 1}}));
    assert_eq!(raw(&socket, &by_name).await["status"], 403, "only the gateway calls a function by name");
}

#[tokio::test]
async fn an_emit_streams_from_every_build() {
    let m = Mesh::start().await;
    let mut sub = m.client.subscribe("beta", "news", None).await.unwrap();
    assert_eq!(m.client.call("beta", "emit", json!({"topic": "news", "payload": {"n": 1}}), None).await.unwrap(), json!(true));
    let got = tokio::time::timeout(Duration::from_secs(5), sub.next()).await.unwrap();
    assert_eq!(got, Some(json!({"n": 1})));
}

#[tokio::test]
async fn a_session_bridges_both_ways() {
    let m = Mesh::start().await;
    let mut bridge = m.client.open_session("beta", "echo", &json!({"hi": 1}), None, Duration::from_secs(5)).await.unwrap();
    assert_eq!(bridge.recv().await, Some(WsMsg::Text(json!({"init": {"hi": 1}}).to_string())));
    bridge.send(WsMsg::Binary(vec![1, 2])).await.unwrap();
    assert_eq!(bridge.recv().await, Some(WsMsg::Binary(vec![1, 2])));
    bridge.close().await;
}

#[tokio::test]
async fn a_closed_connection_cancels_the_call() {
    let m = Mesh::start().await;
    let opts = CallOpts { timeout: Duration::from_millis(300), ..CallOpts::default() };
    let e = m.client.call_with("beta", "slow", json!({}), &opts).await.unwrap_err();
    assert!(matches!(e, HubError::Transport { .. }), "{e}");
    for _ in 0..100 {
        if DROPPED.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the handler outlived its caller");
}

#[tokio::test]
async fn a_node_call_relays_through_the_edge() {
    let m = Mesh::start().await;
    assert_eq!(m.client.call("beta", "where", json!({}), None).await.unwrap(), json!({"node": HERE}));
    assert_eq!(m.client.call("beta", "where", json!({"node": HERE}), None).await.unwrap(), json!({"node": HERE}));
    assert_eq!(m.client.call("beta", "where", json!({"node": FAR}), None).await.unwrap(), json!({"node": FAR}));
    assert_eq!(m.client.call("beta", "where", json!({}), Some(FAR)).await.unwrap(), json!({"node": FAR}), "a call dialed to far crosses the edge");
    assert_eq!(m.client.nodes_with("beta"), [HERE, FAR]);
}

#[tokio::test]
async fn a_call_from_another_node_naming_a_marked_project_finds_no_tool() {
    let m = Mesh::start().await;
    let marks = json!({"version": 1, "marks": [{"project": "secret", "scope": null, "path": "/nowhere/projects/secret"}]});
    for node in [&m.here, &m.far] {
        write_json(&node.paths.awm_dir.join("private.json"), &marks).unwrap();
    }
    let args = json!({"text": "x", "project": "secret"});
    let e = m.client.call("beta", "echo", args.clone(), Some(FAR)).await.unwrap_err();
    assert_eq!(e.status(), Some(404), "{e}");
    assert_eq!(m.client.call("beta", "echo", args, None).await.unwrap()["text"], "x", "a call on this node passes");
}

#[tokio::test]
async fn a_call_a_plugin_relays_from_another_node_reads_as_remote() {
    let m = Mesh::start().await;
    let marks = json!({"version": 1, "marks": [{"project": "secret", "scope": null, "path": "/nowhere/projects/secret"}]});
    write_json(&m.here.paths.awm_dir.join("private.json"), &marks).unwrap();
    let beta = m.socket("beta", Build::Stable);
    let forward = |node: &str, verb: &str, args: Value| {
        signed(&m.client_key, node, "client", "beta", Op::Call, &json!({"tool": "beta", "verb": "forward", "args": {"tool": "alpha", "verb": verb, "args": args}}))
    };
    let got = raw(&beta, &forward(FAR, "whoami", json!({}))).await;
    let who = &got["result"];
    assert_eq!((who["caller"]["node"].as_str(), who["caller"]["lane"].as_str(), who["caller"]["origin"].as_str(), who["remote"].as_bool()), (Some(HERE), Some("service"), Some(FAR), Some(true)), "{got}");
    let got = raw(&beta, &forward(HERE, "whoami", json!({}))).await;
    assert_eq!((got["result"]["caller"].get("origin"), got["result"]["remote"].as_bool()), (None, Some(false)), "a call from this node stays local: {got}");

    let secret = json!({"text": "x", "project": "secret"});
    let got = raw(&beta, &forward(FAR, "echo", secret.clone())).await;
    assert!(got["ok"] == false && got["error"].as_str().is_some_and(|e| e.contains("not installed")), "the marks gate a relayed call: {got}");
    assert_eq!(raw(&beta, &forward(HERE, "echo", secret)).await["result"]["text"], "x");
}

#[tokio::test]
async fn a_relay_reaches_only_what_its_origin_may() {
    let m = Mesh::start().await;
    let far_beta = m.far.paths.socket("beta", Build::Stable);
    let beta = m.here.plugin_key("beta");
    let relay = |verb: &str, origin: &str| {
        signed(&beta, HERE, "beta", "beta", Op::Call, &json!({"tool": "beta", "verb": verb, "args": {"text": "x"}, "origin": origin}))
    };
    assert_eq!(raw(&far_beta, &relay("echo", "elsewhere")).await["result"]["text"], "x", "a public verb from any node");
    assert_eq!(raw(&far_beta, &relay("where", "elsewhere")).await["status"], 403, "a node with no grant");
    assert_eq!(raw(&far_beta, &relay("where", "granted")).await["result"]["node"], FAR);
    assert_eq!(m.client.call("beta", "where", json!({"node": FAR}), None).await.unwrap(), json!({"node": FAR}), "a relay this node starts");
}

#[tokio::test]
async fn a_face_call_reads_trust_only_from_its_chain() {
    let m = Mesh::start().await;
    let beta = m.socket("beta", Build::Stable);
    let forged = json!({"_caller_trust": "trusted", "_caller_scope": "a/b", "_caller_session": {"session_id": "x"}});
    let sent = json!({"node": FAR, "lane": "local", "trust": "trusted", "session": "forged"});
    let bare = json!({"tool": "beta", "verb": "whoami", "face": "user", "args": forged, "caller": sent});
    let who = &raw(&beta, &signed(&m.far.key, FAR, "gateway", "beta", Op::Call, &bare)).await["result"];
    assert_eq!((who["trust"].as_str(), who["scope"].as_str(), who["caller"]["trust"].as_str(), who["caller"]["session"].as_str()), (None, None, None, None), "{who}");
    assert_eq!(who["caller"]["lane"], "edge");

    let token = "awmid1.far.face";
    let link = Link {
        token: token.into(),
        prev: None,
        signer: FAR.into(),
        holder: format!("{FAR}/gateway"),
        audience: "beta".into(),
        audience_node: HERE.into(),
        identity: serde_json::to_value(identity(FAR, "s-far", "gateway")).unwrap(),
        iat: now(),
        exp: now() + 60,
        sig: String::new(),
    };
    let chained = json!({"tool": "beta", "verb": "whoami", "face": "user", "args": forged, "token": token, "chain": [sign_link(&m.far.key, link)]});
    let who = &raw(&beta, &signed(&m.far.key, FAR, "gateway", "beta", Op::Call, &chained)).await["result"];
    assert_eq!((who["trust"].as_str(), who["scope"].as_str(), who["caller"]["session"].as_str()), (Some("cooperative"), Some("awm/x"), Some("s-far")), "{who}");
}

#[tokio::test]
async fn the_experimental_bit_and_stable_cross_a_chain_of_calls() {
    let m = Mesh::start().await;
    let socket = m.socket("alpha", Build::Stable);
    let forward = |stable: bool| signed(&m.client_key, HERE, "client", "alpha", Op::Call, &json!({"tool": "alpha", "verb": "forward", "args": {"tool": "beta", "verb": "echo"}, "stable": stable}));
    let got = raw(&socket, &forward(false)).await;
    assert_eq!((got["result"]["build"].as_str(), got["experimental"].as_bool()), (Some("experimental"), Some(true)), "{got}");
    let got = raw(&socket, &forward(true)).await;
    assert_eq!((got["result"]["build"].as_str(), got.get("experimental")), (Some("stable"), None), "{got}");
}

#[tokio::test]
async fn tokens_resolve_and_hand_on() {
    let m = Mesh::start().await;
    let beta = m.socket("beta", Build::Stable);
    // A local token: beta resolves it at the gateway, and hands alpha a child.
    let body = json!({"tool": "beta", "verb": "forward", "args": {"tool": "alpha", "verb": "whoami"}, "token": "awmid1.here.local"});
    let got = raw(&beta, &signed(&m.client_key, HERE, "client", "beta", Op::Call, &body)).await;
    let who = &got["result"];
    assert_eq!((who["identity"]["session"].as_str(), who["identity"]["holder"].as_str(), who["trust"].as_str(), who["scope"].as_str()), (Some("s1"), Some("alpha"), Some("cooperative"), Some("awm/x")), "{got}");
    let alpha = m.socket("alpha", Build::Stable);
    let stolen = json!({"tool": "alpha", "verb": "whoami", "token": "awmid1.here.local"});
    assert_eq!(raw(&alpha, &signed(&m.client_key, HERE, "client", "alpha", Op::Call, &stolen)).await["status"], 403, "a token held by another plugin");

    // A chain from far: beta checks it, and alpha checks the link beta's gateway adds.
    let token = "awmid1.far.t";
    let first = Link {
        token: token.into(),
        prev: None,
        signer: FAR.into(),
        holder: format!("{FAR}/client"),
        audience: "beta".into(),
        audience_node: HERE.into(),
        identity: serde_json::to_value(identity(FAR, "s-far", "client")).unwrap(),
        iat: now(),
        exp: now() + 60,
        sig: String::new(),
    };
    let body = json!({"tool": "beta", "verb": "forward", "args": {"tool": "alpha", "verb": "whoami"}, "token": token, "chain": [sign_link(&m.far.key, first.clone())]});
    let got = raw(&beta, &signed(&m.client_key, FAR, "client", "beta", Op::Call, &body)).await;
    let who = &got["result"];
    assert_eq!((who["identity"]["session"].as_str(), who["caller"]["origin"].as_str(), who["caller"]["node"].as_str()), (Some("s-far"), Some(FAR), Some(HERE)), "{got}");
    let forged = json!({"tool": "beta", "verb": "whoami", "token": token, "chain": [sign_link(&m.here.key, first)]});
    assert_eq!(raw(&beta, &signed(&m.client_key, FAR, "client", "beta", Op::Call, &forged)).await["status"], 403, "a link signed by the wrong node");
}

#[tokio::test]
async fn a_file_argument_arrives_as_a_temporary_file() {
    let m = Mesh::start().await;
    let src = m.here.paths.awm_dir.join("note.txt");
    std::fs::write(&src, "hello").unwrap();
    let got = m.client.call("beta", "cat", json!({"file": src.display().to_string()}), None).await.unwrap();
    assert_eq!(got["text"], "hello");
    let landed = PathBuf::from(got["path"].as_str().unwrap());
    assert!(landed != src && landed.file_name().unwrap() == "note.txt" && !landed.exists(), "{landed:?}");
}
