//! The gateway end to end: `awm gateway serve` in a temp dir loads a fake plugin, a third-party
//! plugin that calls it. Calls go in through `awm mcp` and the `awm <tool> <verb>` CLI.

use std::sync::Arc;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};


fn awm_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_awm"))
}

fn fake_bin() -> PathBuf {
    let bin = awm_bin().with_file_name("awm-fake-plugin");
    assert!(bin.exists(), "{} missing: run `cargo test --workspace`", bin.display());
    bin
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn chrono_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Every verb the fake plugin publishes.
const FAKE_VERBS: &str = r#"["echo", "add", "whoami", "run_job", "call_needed", "caller_of_token", "scoped", "env", "session_of", "approval_request", "approval_get", "emit", "heard", "list", "start", "stop", "nodes", "metrics", "jobs", "runs", "run", "schedule", "gc", "coverage", "sync", "task", "start_other", "message", "revive_report", "approval_wait", "deliver"]"#;

/// The manifest of a one-service plugin that runs the fake under `tool`, with `extra` after it.
fn fake_manifest(plugin: &str, service: &str, tool: &str, extra: &str) -> String {
    format!("[plugin]\nname = \"{plugin}\"\n\n[[service]]\nname = \"{service}\"\n\n[[tool]]\nname = \"{tool}\"\nverbs = {FAKE_VERBS}\n{extra}")
}

struct Node {
    _tmp: tempfile::TempDir,
    state: PathBuf,
    third: PathBuf,
}

fn lay_out() -> Node {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let (core, third, state, ws) = (base.join("core"), base.join("third"), base.join("state"), base.join("ws"));
    std::fs::create_dir_all(&ws).unwrap();
    let fake = fake_bin();

    write(
        &core.join("fake/awm-plugin.toml"),
        &fake_manifest("fake", "fake", "fake", r#"
[[page]]
name = "ui"
dir = "ui"

[needs]
secrets = ["FAKE_SECRET"]
network = ["egress-ok.invalid"]
"#),
    );
    write(&core.join("fake/run.sh"), &format!("export FAKE_MOUNT=1\nexec '{}'\n", fake.display()));
    // reflection is the fake too: it answers session_of from sessions.json, and its `node` routes.
    write(&core.join("reflection/awm-plugin.toml"), &fake_manifest("reflection", "reflection", "reflection", "node = true\n"));
    write(
        &core.join("reflection/run.sh"),
        &format!("export FAKE_TOOL=reflection FAKE_SESSIONS_FILE='{}'\nexec '{}'\n", state.join("sessions.json").display(), fake.display()),
    );
    // operations is the fake too: it records approval requests in approval.json.
    write(&core.join("operations/awm-plugin.toml"), &fake_manifest("operations", "operations", "operations", ""));
    write(
        &core.join("operations/run.sh"),
        &format!("export FAKE_TOOL=operations FAKE_APPROVAL_FILE='{}'\nexec '{}'\n", state.join("approval.json").display(), fake.display()),
    );
    // channel is the fake too: it records each line it delivers in delivered.jsonl.
    write(&core.join("channel/awm-plugin.toml"), &fake_manifest("channel", "channel", "channel", ""));
    write(
        &core.join("channel/run.sh"),
        &format!("export FAKE_TOOL=channel FAKE_DELIVERED_FILE='{}'\nexec '{}'\n", state.join("delivered.jsonl").display(), fake.display()),
    );
    write(&core.join("fake/ui/index.html"), "<html><body>fake-ui-marker</body></html>\n");

    write(
        &third.join("caller/awm-plugin.toml"),
        &fake_manifest("caller", "caller", "caller", "\n[[calls]]\ntool = \"fake\"\nverbs = [\"echo\", \"whoami\"]\n"),
    );
    write(&third.join("caller/run.sh"), &format!("exec '{}'\n", fake.display()));

    // A plugin another user's systemd unit runs: the gateway serves it but does not spawn it.
    write(&core.join("ext/awm-plugin.toml"), &fake_manifest("ext", "ext", "ext", ""));
    write(&core.join("ext/run.sh"), "exit 1\n");
    write(&state.join("ext.token"), "ext-secret\n");
    write(&state.join("secrets.env"), "# node secrets\nFAKE_SECRET=s3cret\nOTHER_SECRET=not-yours\n");

    write(
        &state.join("config.toml"),
        &format!(
            "node = \"e2e\"\nlisten = \"127.0.0.1:0\"\nworkspace = \"{}\"\ncore_roots = [\"{}\"]\nplugin_roots = [\"{}\"]\ntool_wait_s = 90\nsession_cache_s = 0\n[[external]]\nservice = \"ext\"\ntoken_file = \"{}\"\n[fleet]\nhome = \"e2e\"\nnodes = [\"e2e\"]\n",
            ws.display(),
            core.display(),
            third.display(),
            state.join("ext.token").display()
        ),
    );
    Node { _tmp: tmp, state, third }
}

struct Gateway {
    child: Child,
    url: String,
}

impl Gateway {
    fn start(state: &Path) -> Self {
        Self::start_with(state, &[])
    }

    fn start_with(state: &Path, env: &[(&str, &str)]) -> Self {
        let child = Command::new(awm_bin())
            .args(["gateway", "serve", "--state"])
            .arg(state)
            .envs(env.iter().copied())
            .env_remove("AWM_EDGES_FILE")
            .env("AWM_LOG", "info")
            // A test's services stand down soon after its gateway is killed.
            .env("AWM_RECONNECT_DEADLINE_S", "10")
            .env("GATEWAY_ONLY_SECRET", "leaked")
            .stderr(std::fs::File::create(state.join("gateway.stderr")).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let url = loop {
            if let Ok(text) = std::fs::read_to_string(state.join("gateway.json")) {
                if let Some(url) = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["url"].as_str().map(str::to_string)) {
                    break url;
                }
            }
            assert!(Instant::now() < deadline, "gateway did not start: {}", log(state));
            std::thread::sleep(Duration::from_millis(50));
        };
        Gateway { child, url }
    }

    /// SIGTERM, then wait: the gateway stands its services down before it exits.
    fn stop(mut self) -> std::process::ExitStatus {
        // SAFETY: kill has no memory preconditions; the pid is our own child.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "gateway did not stop within 20 s");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn log(state: &Path) -> String {
    std::fs::read_to_string(state.join("gateway.stderr")).unwrap_or_default()
}

/// Run `awm <words>` against the gateway: (exit code, stdout, stderr).
fn cli(url: &str, words: &[&str]) -> (i32, String, String) {
    let out = Command::new(awm_bin()).args(words).env("AWM_GATEWAY_URL", url).env_remove("AWM_DIR").output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into())
}

/// One `awm mcp` process, driven line by line over stdio.
struct Mcp {
    child: Child,
    lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
    next: i64,
    /// The notifications that arrived before the last reply, in order.
    notes: Vec<Value>,
}

impl Mcp {
    fn start(url: &str) -> Self {
        let mut child = Command::new(awm_bin())
            .arg("mcp")
            .env("AWM_GATEWAY_URL", url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Mcp { child, lines, next: 1, notes: vec![] }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap();
        stdin.flush().unwrap();
        self.notes.clear();
        loop {
            let line = self.lines.next().expect("awm mcp closed stdout").unwrap();
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg.get("id").is_none() {
                self.notes.push(msg);
                continue;
            }
            assert_eq!(msg["id"], id);
            return msg;
        }
    }

    /// `tools/call` one domain tool: (text, isError).
    fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let r = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        let result = &r["result"];
        (result["content"][0]["text"].as_str().unwrap_or_default().to_string(), result["isError"] == true)
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// Open a stream WebSocket and talk to it from this sync test.
struct Stream {
    rt: tokio::runtime::Runtime,
    pipe: awm_gateway::peer::WsPipe,
}

impl Stream {
    fn open(url: &str) -> Result<Self, String> {
        Self::open_as(url, &[])
    }

    fn open_as(url: &str, headers: &[(&str, String)]) -> Result<Self, String> {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ws = url.replacen("http", "ws", 1);
        let pipe = rt.block_on(awm_gateway::peer::connect_ws(&ws, headers))?;
        Ok(Stream { rt, pipe })
    }

    fn send(&self, m: awm_proto::WsMsg) {
        self.pipe.tx.send(m).unwrap();
    }

    fn next(&mut self) -> Option<awm_proto::WsMsg> {
        let rx = &mut self.pipe.rx;
        self.rt.block_on(async { tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.ok().flatten() })
    }
}

/// Emit on `emit_url`'s `<tool> emit` until the stream yields a payload, which it returns.
fn first_emitted(stream: &mut Stream, emit_url: &str, tool: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let resp = http().post(format!("{emit_url}/invoke"))
            .json(&json!({"name": tool, "args": {"verb": "emit", "args": {"topic": "news", "payload": {"n": 1, "project": "open"}}}}))
            .send().unwrap();
        assert!(resp.status().is_success(), "emit: {}", resp.text().unwrap_or_default());
        let rx = &mut stream.pipe.rx;
        let got = stream.rt.block_on(async { tokio::time::timeout(Duration::from_millis(300), rx.recv()).await.ok().flatten() });
        if let Some(awm_proto::WsMsg::Text(t)) = got {
            return serde_json::from_str(&t).unwrap();
        }
        assert!(Instant::now() < deadline, "no emitted payload arrived: {got:?}");
    }
}

fn http() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder().timeout(Duration::from_secs(120)).build().unwrap()
}

#[test]
fn gateway_end_to_end() {
    let node = lay_out();
    let gw = Gateway::start(&node.state);
    let url = gw.url.clone();
    let state = node.state.clone();
    let fail = |what: &str| -> String { format!("{what}\n--- gateway log ---\n{}", log(&state)) };

    // A call carrying an inline file is bigger than axum's default 2 MiB body.
    let big = http().post(format!("{url}/invoke")).json(&json!({"name": "fake", "args": {"verb": "echo", "args": {"text": "x".repeat(3 << 20)}}})).send().unwrap().status();
    assert_eq!(big.as_u16(), 200, "a 3 MiB call is refused: {}", fail("big invoke"));

    // MCP: the catalog collapses each tool to {verb, args, peer}, and calls route to the plugin.
    let mut mcp = Mcp::start(&url);
    let init = mcp.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}}));
    assert_eq!(init["result"]["serverInfo"]["name"], "awm");
    let (text, err) = mcp.call("fake", json!({"verb": "echo", "args": {"text": "over mcp"}}));
    assert_eq!((text.as_str(), err), ("over mcp", false), "{}", fail("mcp echo"));

    // A node with no usage picks nothing: a session lists gateway and tools, and loads the rest.
    let listed = |mcp: &mut Mcp| -> Vec<Value> { mcp.request("tools/list", json!({}))["result"]["tools"].as_array().cloned().unwrap_or_default() };
    let names = |tools: &[Value]| -> Vec<String> { tools.iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect() };
    assert_eq!(names(&listed(&mut mcp)), ["gateway", "tools"]);
    let (code, out, errout) = cli(&url, &["tools", "load", "--name", "fake"]);
    assert!(code != 0 && format!("{out}{errout}").contains("only an MCP session"), "a load from the CLI: {out}{errout}");
    let (text, err) = mcp.call("tools", json!({"verb": "load", "args": {"name": "nosuch"}}));
    assert!(err && text.contains("nosuch"), "an unknown load names the tool: {text}");
    let (text, err) = mcp.call("tools", json!({"verb": "load", "args": {"name": "fake"}}));
    assert!(!err, "{}", fail(&format!("tools load: {text}")));
    assert_eq!(mcp.notes, [json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"})], "the list changes before the load answers");
    let (text, err) = mcp.call("tools", json!({"verb": "load", "args": {"name": "caller"}}));
    assert!(!err, "{text}");
    let tools = listed(&mut mcp);
    assert_eq!(names(&tools), ["caller", "fake", "gateway", "tools"]);
    // A second proxy of the same session, as after a resume, starts from the pick: only a proxy holds its loads.
    let mut other = Mcp::start(&url);
    other.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}}));
    assert_eq!(names(&listed(&mut other)), ["gateway", "tools"], "a load reaches no other proxy");
    drop(other);
    let (text, err) = mcp.call("tools", json!({"verb": "unload", "args": {"name": "caller"}}));
    assert!(!err && mcp.notes.len() == 1, "{text}");
    assert_eq!(names(&listed(&mut mcp)), ["fake", "gateway", "tools"]);
    let (text, err) = mcp.call("tools", json!({"verb": "describe", "args": {"name": "caller"}}));
    assert!(!err && text.contains("\"tool\": \"caller\"") && text.contains("echo"), "an unloaded tool's describe: {text}");
    let (text, err) = mcp.call("tools", json!({"verb": "describe"}));
    let overview: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert!(!err && overview["tools"].as_array().unwrap().iter().any(|t| t["tool"] == "caller" && t["picked"] == false), "{text}");
    let (text, err) = mcp.call("awm", json!({"verb": "status"}));
    assert!(err && text.contains("404"), "the old native name is gone: {text}");
    let (text, err) = mcp.call("gateway", json!({"verb": "status"}));
    assert!(!err && text.contains("\"node\": \"e2e\""), "{text}");
    let gateway = tools.iter().find(|t| t["name"] == "gateway").unwrap();
    let gateway_verbs = gateway["inputSchema"]["properties"]["verb"]["enum"].as_array().unwrap();
    assert!(gateway_verbs.contains(&json!("service_restart")) && !gateway_verbs.contains(&json!("drain")) && !gateway_verbs.contains(&json!("machines")), "{gateway_verbs:?}");
    write(&node.state.join("sessions.json"), "{}");
    let fake = tools.iter().find(|t| t["name"] == "fake").unwrap();
    let verbs = &fake["inputSchema"]["properties"]["verb"]["enum"];
    for want in ["echo", "add", "whoami", "describe"] {
        assert!(verbs.as_array().unwrap().iter().any(|v| v == want), "fake verbs lack {want}: {verbs}");
    }
    assert!(!verbs.as_array().unwrap().iter().any(|v| v == "run_job"), "a hook-only verb lists on MCP: {verbs}");
    assert!(tools.iter().all(|t| t["inputSchema"]["properties"].get("peer").is_none()), "a tool schema lists peer: {tools:?}");
    assert!(tools.iter().all(|t| t["inputSchema"]["properties"]["stable"]["type"] == "boolean"), "every tool takes stable: {tools:?}");

    let (text, err) = mcp.call("fake", json!({"verb": "describe"}));
    assert!(!err && text.contains("echo") && text.contains("text"), "fake describe: {text}");
    assert!(!text.contains("run_job"), "MCP describe shows a hook-only verb: {text}");
    let (text, err) = mcp.call("fake", json!({"verb": "echo", "args": {"text": "x", "bogus": 1}}));
    assert!(err && text.contains("bogus"), "an unknown argument must be refused with the schema: {text}");
    let (text, err) = mcp.call("nosuch", json!({"verb": "describe"}));
    assert!(err && text.contains("404"), "unknown tool: {text}");

    // CLI: one command per verb, flags parsed as JSON where they parse.
    let (code, out, errout) = cli(&url, &["fake", "add", "--a", "2", "--b", "3"]);
    assert_eq!(code, 0, "{errout}");
    assert_eq!(out.trim().parse::<f64>().unwrap(), 5.0);
    let (code, out, _) = cli(&url, &["fake", "whoami"]);
    assert_eq!(code, 0);
    let who: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(who["caller"]["node"], "e2e");
    assert_eq!(who["caller"]["lane"], "local");
    let (code, _, errout) = cli(&url, &["fake", "echo", "--text", "x", "--bogus", "1"]);
    assert!(code == 1 && errout.contains("bogus"), "{errout}");
    let (code, out, errout) = cli(&url, &["gateway", "status"]);
    assert!(code == 0 && out.contains("\"node\": \"e2e\""), "awm gateway status: {out} {errout}");
    let (code, out, errout) = cli(&url, &["gateway", "catalogue"]);
    let cat: Value = serde_json::from_str(&out).unwrap_or_default();
    let served = |tool: &str| cat["nodes"]["e2e"]["entries"].as_array().is_some_and(|es| es.iter().any(|e| e["tool"] == tool));
    assert!(code == 0 && cat["node"] == "e2e" && served("fake") && served("caller"), "awm gateway catalogue: {out} {errout}");
    let (code, _, errout) = cli(&url, &["awm", "status"]);
    assert!(code == 1 && errout.contains("awm not installed"), "awm awm status: {errout}");
    let flat: Value = http().post(format!("{url}/invoke")).json(&json!({"name": "gateway_status", "args": {}})).send().unwrap().json().unwrap();
    assert!(flat["result"].as_str().unwrap_or_default().contains("e2e"), "HTTP gateway_status: {flat}");

    // A caller frame on HTTP is never read: another node calls over the socket protocol.
    let forged = json!({"node": "elsewhere", "lane": "edge", "session": "s1", "trust": "high"}).to_string();
    let body = json!({"name": "fake", "args": {"verb": "whoami"}});
    let token = std::fs::read_to_string(node.state.join("edge.token")).unwrap();
    let forged_reply: Value = http()
        .post(format!("{url}/invoke"))
        .header("X-Awm-Caller", &forged)
        .header("X-Awm-Edge-Token", token.trim())
        .json(&body)
        .send()
        .unwrap()
        .json()
        .unwrap();
    let who: Value = serde_json::from_str(forged_reply["result"].as_str().unwrap()).unwrap();
    assert_eq!((who["caller"]["node"].as_str(), who["caller"]["lane"].as_str()), (Some("e2e"), Some("local")), "a caller frame must be ignored");

    // A local session gets its id, its level and its scope (from its cwd) from reflection's
    // session_of. The model's own `_caller_trust` is refused as an unknown argument.
    let worktree = node.state.parent().unwrap().join("ws/projects/awm/redux-x");
    std::fs::create_dir_all(worktree.join("core")).unwrap();
    write(&worktree.join(".git"), "gitdir: ../.bare/worktrees/redux-x\n");
    let uuid = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    let r9 = format!("cc{}", uuid.replace('-', ""));
    let session = |trust: &str| json!({"4242": {"ok": true, "known": true, "session_id": r9, "trust": trust, "mode": null, "cwd": worktree.join("core")}}).to_string();
    write(&node.state.join("sessions.json"), &session("cooperative"));
    let as_session = |args: Value| -> Value {
        http().post(format!("{url}/invoke")).header("X-Awm-Session-Pid", "4242").json(&json!({"name": "fake", "args": args})).send().unwrap().json().unwrap()
    };
    let reply = as_session(json!({"verb": "whoami"}));
    let who: Value = serde_json::from_str(reply["result"].as_str().unwrap()).unwrap();
    assert_eq!(who["caller"]["session"], json!(r9), "{who}");
    assert_eq!((who["caller"]["trust"].as_str(), who["caller"]["scope"].as_str()), (Some("cooperative"), Some("awm/redux-x")), "{who}");
    assert_eq!((who["trust"].as_str(), who["scope"].as_str()), (Some("cooperative"), Some("awm/redux-x")), "{who}");
    // The stamped level gates the call before the tool is looked up (channels.md R125).
    let gated: Value = http().post(format!("{url}/invoke")).header("X-Awm-Session-Pid", "4242")
        .json(&json!({"name": "trilium", "args": {"verb": "note_get"}})).send().unwrap().json().unwrap();
    assert!(gated.to_string().contains("a cooperative session may not use the \\\"trilium\\\" tool"), "{gated}");
    let reply = as_session(json!({"verb": "whoami", "args": {"_caller_trust": "trusted"}}));
    assert!(reply["result"].is_null() && reply.to_string().contains("_caller_trust"), "{reply}");
    write(&node.state.join("sessions.json"), &session("trusted"));
    let reply = as_session(json!({"verb": "whoami"}));
    let who: Value = serde_json::from_str(reply["result"].as_str().unwrap()).unwrap();
    assert_eq!(who["trust"], "trusted", "{who}");
    let ungated: Value = http().post(format!("{url}/invoke")).header("X-Awm-Session-Pid", "4242")
        .json(&json!({"name": "trilium", "args": {"verb": "note_get"}})).send().unwrap().json().unwrap();
    assert!(ungated.to_string().contains("trilium not installed"), "a trusted session passes the level gate: {ungated}");
    write(&node.state.join("sessions.json"), "{}");
    let reply = as_session(json!({"verb": "whoami"}));
    let who: Value = serde_json::from_str(reply["result"].as_str().unwrap()).unwrap();
    assert_eq!((who["caller"]["session"].clone(), who["trust"].as_str()), (Value::Null, Some("trusted")), "a pid no harness claims: {who}");

    // The CLI names its own pid, and the gateway walks up to the session that runs it. A child
    // of a cooperative session is cooperative. A shell no harness claims is a user's, trusted.
    // This test is the session, and a child process of it stands in for the CLI.
    let mut cli_proc = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    let (me, parent) = (cli_proc.id(), std::process::id());
    let as_cli = |args: Value| -> Value {
        http().post(format!("{url}/invoke")).header("X-Awm-Caller-Pid", me.to_string()).json(&json!({"name": "fake", "args": args})).send().unwrap().json().unwrap()
    };
    let at = |pid: u32, rec: Value| json!({pid.to_string(): rec}).to_string();
    write(&node.state.join("sessions.json"), &at(parent, json!({"ok": true, "known": true, "session_id": r9, "trust": "cooperative", "mode": null, "cwd": worktree.join("core")})));
    let who: Value = serde_json::from_str(as_cli(json!({"verb": "whoami"}))["result"].as_str().unwrap()).unwrap();
    assert_eq!((who["trust"].as_str(), who["caller"]["session"].as_str()), (Some("cooperative"), Some(r9.as_str())), "a CLI under a cooperative session: {who}");
    write(&node.state.join("sessions.json"), "{}");
    let who: Value = serde_json::from_str(as_cli(json!({"verb": "whoami"}))["result"].as_str().unwrap()).unwrap();
    assert_eq!(who["trust"], "trusted", "a shell with no harness ancestor: {who}");
    let _ = cli_proc.kill();
    let _ = cli_proc.wait();

    // A lookup that fails runs untrusted with mode `unknown`, which may only compact and ask
    // reflection who it is (fleet.md R103 item 2).
    write(&node.state.join("sessions.json"), &at(4242, json!("not an answer")));
    let reply = as_session(json!({"verb": "whoami"}));
    assert!(reply["result"].is_null() && reply.to_string().contains("may not call fake.whoami"), "a failed lookup must be gated: {reply}");
    let reply: Value = http().post(format!("{url}/invoke")).header("X-Awm-Session-Pid", "4242")
        .json(&json!({"name": "gateway", "args": {"verb": "reload"}})).send().unwrap().json().unwrap();
    assert!(reply["result"].is_null(), "an untrusted caller reloaded the gateway: {reply}");
    write(&node.state.join("sessions.json"), &at(4242, json!({"ok": true, "known": true, "session_id": r9, "trust": "trusted", "cwd": "/"})));
    let reply = as_session(json!({"verb": "whoami"}));
    assert!(reply.to_string().contains("may not call fake.whoami"), "a session whose mode is unread is gated: {reply}");
    let reflect = |args: Value| -> Value {
        http().post(format!("{url}/invoke")).header("X-Awm-Session-Pid", "4242")
            .json(&json!({"name": "reflection", "args": {"verb": "whoami", "args": args}})).send().unwrap().json().unwrap()
    };
    assert!(reflect(json!({})).get("result").is_some(), "the mode may ask who it is here");
    let far = reflect(json!({"node": "alcor"}));
    assert!(far.to_string().contains("may not run a verb on another node (alcor)"), "a `node` argument is gated too: {far}");
    write(&node.state.join("sessions.json"), "{}");

    // A harness that runs many sessions in one process owns the pid, and a key says which one
    // calls. No key, or another session's id in its place, is untrusted and never the shell.
    let other = format!("cx{}", "01a28369f5f77a33a3faa3ab390c8acb");
    write(&node.state.join("sessions.json"), &json!({
        "4242": {"ok": true, "known": false, "owned": true, "mode": null, "reason": "no key"},
        "4242:key-a": {"ok": true, "known": true, "session_id": other, "trust": "trusted", "mode": null, "cwd": "/"},
        "key-a": {"ok": true, "known": true, "session_id": other, "trust": "trusted", "mode": null, "cwd": "/"},
    }).to_string());
    let keyed = |pid: &str, key: &str| -> Value {
        http().post(format!("{url}/invoke")).header("X-Awm-Session-Pid", pid).header("X-Awm-Session-Key", key)
            .json(&json!({"name": "fake", "args": {"verb": "whoami"}})).send().unwrap().json().unwrap()
    };
    for (pid, why) in [("4242", "the pid's harness knows the key"), ("999999", "a detached shell keeps its key")] {
        let who: Value = serde_json::from_str(keyed(pid, "key-a")["result"].as_str().unwrap()).unwrap();
        assert_eq!(who["caller"]["session"], json!(other), "{why}: {who}");
    }
    for refused in [as_session(json!({"verb": "whoami"})), keyed("4242", &other), keyed("999999", "forged")] {
        assert!(refused["result"].is_null() && refused.to_string().contains("may not call fake.whoami"), "{refused}");
    }
    write(&node.state.join("sessions.json"), "{}");

    // A plugin gets the secrets its manifest lists, and nothing else of the node's (R116 item 1).
    let env_of = |tool: &str, name: &str| -> String {
        let (code, out, errout) = cli(&url, &[tool, "env", "--name", name]);
        assert_eq!(code, 0, "{errout}");
        out.trim().to_string()
    };
    assert_eq!(env_of("fake", "FAKE_SECRET"), "s3cret");
    assert_eq!(env_of("fake", "OTHER_SECRET"), "null");
    assert_eq!(env_of("caller", "FAKE_SECRET"), "null", "a plugin got a secret it does not declare");
    assert_eq!(env_of("fake", "GATEWAY_ONLY_SECRET"), "null", "the gateway's own environment leaked into a service");

    // A plugin reaches only the hosts its needs.network lists, through its own egress proxy.
    let proxy = env_of("fake", "HTTPS_PROXY");
    assert!(proxy.starts_with("http://127.0.0.1:"), "a guarded plugin has no proxy: {proxy}");
    assert!(env_of("fake", "NO_PROXY").contains("127.0.0.1"));
    let connect = |target: &str| -> String {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(proxy.trim_start_matches("http://")).unwrap();
        write!(s, "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    let refused = connect("example.org:443");
    assert!(refused.starts_with("HTTP/1.1 403") && refused.contains("add \"example.org\" to network"), "{refused}");
    let listed = connect("egress-ok.invalid:443");
    assert!(listed.starts_with("HTTP/1.1 502"), "a listed host must pass the guard and fail only on DNS: {listed}");
    assert!(connect("egress-ok.invalid:8443").starts_with("HTTP/1.1 403"), "a listed host allows only 80 and 443");

    // A plugin calls the tool it needs by its name, looked up at call time.
    let owner: Value = http().get(format!("{url}/hub/tool/fake")).send().unwrap().json().unwrap();
    assert_eq!((owner["plugin"].as_str(), owner["peer"].as_str()), (Some("fake"), None), "{owner}");
    assert_eq!(http().get(format!("{url}/hub/tool/nobody")).send().unwrap().status().as_u16(), 404);
    let (code, out, errout) = cli(&url, &["caller", "call_needed", "--verb", "echo", "--args", r#"{"text":"via caller"}"#]);
    assert!(code == 0 && out.contains("via caller"), "{out} {errout}");
    // It names itself by its service token: a trusted call on the service lane.
    let (code, out, errout) = cli(&url, &["caller", "call_needed", "--verb", "whoami"]);
    assert!(code == 0, "{errout}");
    let who: Value = serde_json::from_str(&out).unwrap();
    let who = &who["result"];
    assert_eq!((who["caller"]["lane"].as_str(), who["trust"].as_str()), (Some("service"), Some("trusted")), "a service call: {out}");
    assert_eq!(who["plugin"], "caller", "the hello names the calling plugin: {out}");
    // The caller's SDK counts the calls it made, and the gateway logs them under the callee with the caller named.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let tally: Value = http().get(format!("{url}/usage?days=1")).send().unwrap().json().unwrap();
        let calls = &tally["calls"]["caller"];
        if calls["fake echo"].as_u64() >= Some(1) && calls["fake whoami"].as_u64() >= Some(1) {
            assert!(tally["detail"]["fake"]["plugin fake echo"].as_u64() >= Some(1), "{tally}");
            break;
        }
        assert!(Instant::now() < deadline, "the caller's calls never reached the usage log: {tally}");
        std::thread::sleep(Duration::from_millis(100));
    }
    let forged = http()
        .post(format!("{url}/invoke"))
        .header("X-Awm-Service-Token", "not-a-token")
        .json(&json!({"name": "fake", "args": {"verb": "whoami"}}))
        .send()
        .unwrap();
    assert_eq!(forged.status().as_u16(), 401, "a wrong service token passed");
    // The callee's caller list holds only the verbs the caller's `[[calls]]` names.
    let (_, out, errout) = cli(&url, &["caller", "call_needed", "--verb", "add", "--args", r#"{"a":1,"b":2}"#]);
    assert!(out.contains(r#""status": 403"#), "a plugin's call to an unlisted verb: {out} {errout}");
    // A page is known by the path it was served from, and calls any tool too.
    let from_page = |tool: &str| {
        http()
            .post(format!("{url}/invoke"))
            .header("Referer", format!("{url}/p/fake/ui/"))
            .json(&json!({"name": tool, "args": {"verb": "echo", "args": {"text": "from the page"}}}))
            .send()
            .unwrap()
            .status()
            .as_u16()
    };
    assert_eq!(from_page("fake"), 200, "a page may call its own tool");
    assert_eq!(from_page("caller"), 200, "a page may call a tool its plugin does not need");
    assert_eq!(from_page("nobody"), 404, "a tool no plugin serves is not installed");
    let page_who: Value = http()
        .post(format!("{url}/invoke"))
        .header("Referer", format!("{url}/p/fake/ui/"))
        .json(&json!({"name": "fake", "args": {"verb": "whoami"}}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let page_who: Value = serde_json::from_str(page_who["result"].as_str().unwrap()).unwrap();
    assert_eq!(page_who["caller_plugin"], "fake", "a page's call names its plugin: {page_who}");
    let gone = http().post(format!("{url}/svc/fake/fn/echo")).json(&json!({"text": "x"})).send().unwrap();
    assert_eq!(gone.status().as_u16(), 404, "the /svc door still answers");

    // Background runs and code use report themselves; pages count visits.
    let (code, out, _) = cli(&url, &["fake", "run_job", "--job", "nightly"]);
    assert_eq!((code, out.trim()), (0, "ran"));
    let page = http().get(format!("{url}/p/fake/ui/")).header("Accept", "text/html").send().unwrap();
    assert!(page.status().is_success());
    assert!(page.text().unwrap().contains("fake-ui-marker"));

    // A service's own HTTP server, behind the gateway at /s/<service>/.
    let mounted = http().get(format!("{url}/s/fake/hello?q=1")).send().unwrap();
    assert_eq!(mounted.text().unwrap(), "mount GET /hello?q=1");
    assert_eq!(http().get(format!("{url}/s/caller/x")).send().unwrap().status().as_u16(), 404, "a service with no mount");

    // Emit topics: each payload reaches each subscriber as one JSON frame.
    let mut sub = Stream::open(&format!("{url}/hub/emit/fake/news")).unwrap();
    assert_eq!(first_emitted(&mut sub, &url, "fake")["n"], 1);
    let mut listen = Command::new(awm_bin()).args(["listen", "fake", "news", "--match", "n=1"]).env("AWM_GATEWAY_URL", &url)
        .stdout(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(listen.stdout.take().unwrap()).lines();
    let poke = url.clone();
    let heard = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let poker = {
        let heard = heard.clone();
        std::thread::spawn(move || {
            while !heard.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = http().post(format!("{poke}/invoke"))
                    .json(&json!({"name": "fake", "args": {"verb": "emit", "args": {"topic": "news", "payload": {"n": 1}}}})).send();
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    };
    let line = lines.next().expect("awm listen printed nothing").unwrap();
    assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["n"], 1);
    heard.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = listen.kill();
    let _ = listen.wait();
    poker.join().unwrap();
    assert!(Stream::open(&format!("{url}/hub/emit/nobody/news")).is_err(), "an unknown service has no topics");

    // A direct session: the init goes first, then bytes relay both ways through the bridge.
    let mut session = Stream::open(&format!("{url}/hub/session/fake/echo")).unwrap();
    session.send(awm_proto::WsMsg::Text(json!({"hello": "init"}).to_string()));
    match session.next() {
        Some(awm_proto::WsMsg::Text(t)) => assert_eq!(serde_json::from_str::<Value>(&t).unwrap()["init"]["hello"], "init"),
        other => panic!("session greeting: {other:?} {}", log(&node.state)),
    }
    session.send(awm_proto::WsMsg::Binary(vec![7, 0, 255]));
    assert_eq!(session.next(), Some(awm_proto::WsMsg::Binary(vec![7, 0, 255])));
    // The service refuses a kind it does not serve, as the stream's close reason.
    let mut nope = Stream::open(&format!("{url}/hub/session/fake/nope")).unwrap();
    nope.send(awm_proto::WsMsg::Text("{}".into()));
    assert!(matches!(nope.next(), Some(awm_proto::WsMsg::Close(Some(_))) | None), "an undeclared session kind is refused");

    // The service verbs of the `gateway` tool, and their CLI.
    let (code, out, _) = cli(&url, &["gateway", "services"]);
    assert_eq!(code, 0);
    let rows: Value = serde_json::from_str(&out).unwrap();
    let fake_row = rows.as_array().unwrap().iter().find(|r| r["name"] == "fake").cloned().unwrap();
    assert_eq!((fake_row["status"].clone(), fake_row["enabled"].clone()), (json!("ready"), json!(true)), "{fake_row}");
    assert!(fake_row["mount"].as_str().unwrap().starts_with("http://127.0.0.1:"));
    let (code, out, err) = cli(&url, &["gateway", "service-restart", "--name", "caller"]);
    assert_eq!(code, 0, "{out}{err}");
    let (code, out, _) = cli(&url, &["caller", "echo", "--text", "back after restart"]);
    assert_eq!((code, out.trim()), (0, "back after restart"));
    let (code, out, _) = cli(&url, &["fake", "echo", "--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("\"verb\": \"echo\"") && !out.contains("\"verb\": \"add\""), "--help describes the one verb: {out}");
    let posted = http().post(format!("{url}/usage")).json(&json!({"plugin": "fake", "surface": "code", "name": "lib"})).send().unwrap();
    assert!(posted.status().is_success());


    // An external service registers with its token. The supervisor never ran its run.sh.
    assert!(!node.state.join("logs/ext.log").exists(), "the supervisor spawned an external service");
    let refused = http().post(format!("{url}/hub/service/register")).json(&json!({"name": "ext"})).send().unwrap();
    assert_eq!(refused.status().as_u16(), 403, "an external service must not register without its token");
    let hijack = http().post(format!("{url}/hub/service/register")).json(&json!({"name": "fake"})).send().unwrap();
    assert_eq!(hijack.status().as_u16(), 403, "a spawned service's name must need the token the supervisor gave it");
    let mut ext = Command::new(fake_bin())
        .env("AWM_HUB_URL", &url)
        .env("AWM_SERVICE_NAME", "ext")
        .env("AWM_HUB_TOKEN_FILE", node.state.join("ext.token"))
        // It reads the gateway's catalogue and caller lists, and listens at its own socket.
        .env("AWM_DIR", &node.state)
        .env("AWM_SOCKET", node.state.join("ext.sock"))
        .env("AWM_PLUGIN_DIR", node.state.parent().unwrap().join("core/ext"))
        .spawn()
        .unwrap();
    // The external process registers on its own clock, so the first calls may land before it.
    let deadline = Instant::now() + Duration::from_secs(20);
    let (code, out, errout) = loop {
        let got = cli(&url, &["ext", "echo", "--text", "from outside"]);
        if got.0 == 0 || Instant::now() >= deadline || !got.2.contains("ext not installed") {
            break got;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = ext.kill();
    let _ = ext.wait();
    assert!(code == 0 && out.contains("from outside"), "{}", fail(&format!("external echo: {out} {errout}")));

    // A plugin change runs hot (R144): install, rename, remove, with no gateway restart.
    // The plugins the change does not touch keep their processes.
    let fake_pid = |url: &str| -> i64 {
        let (_, out, _) = cli(url, &["gateway", "services"]);
        let list: Value = serde_json::from_str(&out).unwrap();
        list.as_array().unwrap().iter().find(|s| s["name"] == "fake").and_then(|s| s["pid"].as_i64()).unwrap()
    };
    let before = fake_pid(&url);
    let reload = || -> Value {
        let (code, out, errout) = cli(&url, &["reload"]);
        assert_eq!(code, 0, "awm reload: {out} {errout}");
        serde_json::from_str(&out).unwrap()
    };
    let hot = node.third.join("hot");
    write(&hot.join("awm-plugin.toml"), &fake_manifest("hot", "hot", "hot", ""));
    write(&hot.join("run.sh"), &format!("export FAKE_TOOL=hot\nexec '{}'\n", fake_bin().display()));
    let r = reload();
    assert_eq!(r["added"], json!(["hot"]), "{r}");
    let (code, out, errout) = cli(&url, &["hot", "echo", "--text", "installed hot"]);
    assert!(code == 0 && out.contains("installed hot"), "{}", fail(&format!("hot echo: {out} {errout}")));
    write(&hot.join("awm-plugin.toml"), &fake_manifest("hot", "hot", "hot-two", ""));
    write(&hot.join("run.sh"), &format!("export FAKE_TOOL=hot-two\nexec '{}'\n", fake_bin().display()));
    let hot_pid = |url: &str| -> i64 {
        let (_, out, _) = cli(url, &["gateway", "services"]);
        let list: Value = serde_json::from_str(&out).unwrap();
        list.as_array().unwrap().iter().find(|s| s["name"] == "hot").and_then(|s| s["pid"].as_i64()).unwrap()
    };
    let hot_before = hot_pid(&url);
    let r = reload();
    assert_eq!((r["restarted"].as_array().map(Vec::len), r["added"].as_array().map(Vec::len)), (Some(0), Some(0)), "a changed folder alone restarts nothing: {r}");
    assert_eq!(hot_pid(&url), hot_before, "a reload restarted a plugin nobody named");
    let (code, out, errout) = cli(&url, &["reload", "--restart", "hot,nobody"]);
    assert_eq!(code, 0, "{out} {errout}");
    let r: Value = serde_json::from_str(&out).unwrap();
    assert_eq!((r["restarted"].clone(), r["unknown"].clone()), (json!(["hot"]), json!(["nobody"])), "{r}");
    let (code, out, _) = cli(&url, &["hot-two", "echo", "--text", "renamed hot"]);
    assert!(code == 0 && out.contains("renamed hot"), "{out}");
    let (code, _, _) = cli(&url, &["hot", "echo", "--text", "x"]);
    assert_ne!(code, 0, "the old name must go with the rename");
    std::fs::remove_dir_all(&hot).unwrap();
    let r = reload();
    assert_eq!(r["removed"], json!(["hot"]), "{r}");
    assert_eq!(http().get(format!("{url}/hub/tool/hot-two")).send().unwrap().status().as_u16(), 404);
    let r = reload();
    assert_eq!((r["added"].as_array().map(Vec::len), r["restarted"].as_array().map(Vec::len)), (Some(0), Some(0)), "{r}");
    assert_eq!(fake_pid(&url), before, "a reload restarted a plugin it did not change");

    // An install copies a folder into the state's installed root, pins it and loads it hot.
    // A refused plugin rolls the whole change back.
    let src = node.state.parent().unwrap().join("src");
    let plugin_at = |dir: &Path, name: &str, tool: &str, needs: &str| {
        write(&dir.join("awm-plugin.toml"), &fake_manifest(name, name, tool, needs));
        write(&dir.join("run.sh"), &format!("export FAKE_TOOL={tool}\nexec '{}'\n", fake_bin().display()));
    };
    plugin_at(&src.join("inst"), "inst", "inst", "");
    let (code, out, errout) = cli(&url, &["install", src.join("inst").to_str().unwrap()]);
    assert_eq!(code, 0, "{out} {errout}");
    let (code, out, errout) = cli(&url, &["inst", "echo", "--text", "installed"]);
    assert!(code == 0 && out.contains("installed"), "{}", fail(&format!("inst echo: {out} {errout}")));
    let pins = std::fs::read_to_string(node.state.join("installed.toml")).unwrap();
    assert!(pins.contains("name = \"inst\"") && pins.contains("folder:"), "{pins}");
    plugin_at(&src.join("inst"), "inst", "inst-two", "");
    let (code, _, _) = cli(&url, &["inst-two", "echo", "--text", "x"]);
    assert_ne!(code, 0, "an edit of the source must change nothing before the next install");
    let (code, out, errout) = cli(&url, &["install", src.join("inst").to_str().unwrap()]);
    assert_eq!(code, 0, "{out} {errout}");
    let (code, out, _) = cli(&url, &["inst-two", "echo", "--text", "updated"]);
    assert!(code == 0 && out.contains("updated"), "{out}");
    // An update that keeps the tools runs beside the build it replaced, each on its own socket.
    write(&src.join("inst/note.txt"), "a third version\n");
    let (code, out, errout) = cli(&url, &["install", src.join("inst").to_str().unwrap()]);
    assert_eq!(code, 0, "{out} {errout}");
    let both_up = |out: &str| {
        let rows: Value = serde_json::from_str(out).unwrap_or_default();
        let up = |name: &str| rows.as_array().into_iter().flatten().any(|r| r["name"] == name && r["status"] == "ready");
        up("inst") && up("inst.experimental")
    };
    let (_, out, _) = cli_until(&url, &["gateway", "services"], |_, out, _| both_up(out));
    assert!(both_up(&out), "both builds run: {out}");
    let builds: Value = serde_json::from_str(&std::fs::read_to_string(node.state.join("builds.json")).unwrap()).unwrap();
    assert!(builds["inst"]["experimental"]["version"].is_string() && builds["inst"]["stable"]["ref"].is_string(), "{builds}");
    let (code, out, err) = cli(&url, &["inst-two", "echo", "--text", "two builds"]);
    assert!(code == 0 && out.contains("two builds") && err.contains("ran on latest experimental"), "the CLI prints the notice: {out} {err}");
    // The experimental build answers by default, with the notice. The kept build is still the
    // first install, from before the rename, so a `stable` call to the new tool refuses, naming it.
    let call = |stable: bool| -> Value {
        http().post(format!("{url}/invoke")).json(&json!({"name": "inst-two", "args": {"verb": "echo", "args": {"text": "hi"}}, "stable": stable})).send().unwrap().json().unwrap()
    };
    let fresh = call(false);
    assert!(fresh["experimental"] == true && fresh["notice"].as_str().is_some_and(|n| n.contains("call again using the stable flag")), "{fresh}");
    let kept = call(true);
    assert!(kept.get("result").is_none() && kept.to_string().contains("inst-two is only in inst's experimental build"), "{kept}");
    // With the stable build down, a stable call is refused: it never runs an experimental build.
    let (code, out, err) = cli(&url, &["gateway", "service-stop", "--name", "inst"]);
    assert_eq!(code, 0, "{out} {err}");
    let alone = call(true);
    assert!(alone.get("result").is_none() && alone.to_string().contains("no stable build up"), "{alone}");
    assert!(Stream::open(&format!("{url}/hub/session/inst/echo?stable=true")).is_err(), "a stable stream never opens on the experimental build");
    assert_eq!(call(false)["result"], "hi", "a call without stable still answers");
    plugin_at(&src.join("fake"), "fake", "fake-again", "");
    let (code, out, _) = cli(&url, &["install", src.join("fake").to_str().unwrap()]);
    assert!(code != 0 && out.contains("already loaded"), "a core plugin's name must not install: {out}");
    plugin_at(&src.join("inst"), "inst", "inst-three", "\n[[calls]]\ntool = \"nobody\"\nverbs = [\"get\"]\n");
    let (code, out, _) = cli(&url, &["install", src.join("inst").to_str().unwrap()]);
    assert!(code != 0 && out.contains("nobody"), "{out}");
    let (code, out, errout) = cli(&url, &["inst-two", "echo", "--text", "still here"]);
    assert!(code == 0 && out.contains("still here"), "{}", fail(&format!("a refused install must leave the old plugin: {out} {errout}")));
    let (code, out, errout) = cli(&url, &["uninstall", "inst"]);
    assert_eq!(code, 0, "{out} {errout}");
    assert_eq!(http().get(format!("{url}/hub/tool/inst-two")).send().unwrap().status().as_u16(), 404);
    assert!(!node.state.join("installed/inst").exists());

    // A git source installs a pinned commit, and only on an approval that names that commit.
    let repo = src.join("gitted");
    plugin_at(&repo, "gitted", "gitted", "");
    let git = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "one"]);
    let sha = git(&["rev-parse", "HEAD"]);
    let source = format!("git:{}@{sha}", repo.display());
    let (code, out, _) = cli(&url, &["install", &source]);
    assert!(code != 0 && out.contains("AWM_APPROVER_GRANT_PUBKEY"), "with no grant key no approval can pass: {out}");
    // The gateway checks the approver's signature itself, with the key the passkey enrolment gives.
    let signer = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    let pk = signer.verifying_key().to_bytes();
    let b64 = |b: &[u8]| base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, b);
    let secrets = std::fs::read_to_string(node.state.join("secrets.env")).unwrap();
    write(&node.state.join("secrets.env"), &format!("{secrets}AWM_APPROVER_GRANT_PUBKEY={}\n", b64(&pk)));
    let (code, out, errout) = cli(&url, &["install", &source]);
    assert_eq!(code, 0, "{out} {errout}");
    assert!(out.contains("qfake") && out.contains(&format!("gitted@{sha}")), "{out}");
    let asked: Value = serde_json::from_str(&std::fs::read_to_string(node.state.join("approval.json")).unwrap()).unwrap();
    assert_eq!((asked["type"].as_str(), asked["payload"]["gate"].as_str()), (Some("window"), Some("plugin_commits")));
    assert_eq!(asked["payload"]["plugins"][0]["commit"], json!(sha));
    assert_eq!(http().get(format!("{url}/hub/tool/gitted")).send().unwrap().status().as_u16(), 404, "nothing loads before approval");
    let (code, out, _) = cli(&url, &["install", &source, "--approval", "qfake"]);
    assert!(code != 0 && out.contains("pending"), "a pending request must not install: {out}");
    let now = chrono_now();
    let grant = |commit: &str, key: &ed25519_dalek::SigningKey| {
        let mut payload = asked["payload"].clone();
        payload["plugins"][0]["commit"] = json!(commit);
        let body = json!({"grant_id": "gfake", "request_id": "qfake", "kind": "window", "node": asked["node"],
            "subject": "tony", "payload_sha256": awm_trust::grant::payload_digest(&payload),
            "not_before": now - 5, "not_after": now + 600, "approved_by_device": "dfake"});
        let sig = ed25519_dalek::Signer::sign(key, &awm_trust::grant::canonical(&body)).to_bytes();
        json!({"status": "approved", "type": "window",
               "grant": {"grant": body, "sig": b64(&sig), "key_id": awm_trust::grant::key_id(&pk)}})
    };
    write(&node.state.join("approval.json"), &grant(&"0".repeat(40), &signer).to_string());
    let (code, out, _) = cli(&url, &["install", &source, "--approval", "qfake"]);
    assert!(code != 0 && out.contains("does not cover"), "a grant for another commit must not install: {out}");
    // A well-formed grant the approver's key did not sign approves nothing, whatever operations says.
    let forger = ed25519_dalek::SigningKey::from_bytes(&[10; 32]);
    write(&node.state.join("approval.json"), &grant(sha.as_str(), &forger).to_string());
    let (code, out, _) = cli(&url, &["install", &source, "--approval", "qfake"]);
    assert!(code != 0 && out.contains("does not verify"), "a grant with a bad signature must not install: {out}");
    assert_eq!(http().get(format!("{url}/hub/tool/gitted")).send().unwrap().status().as_u16(), 404);
    write(&node.state.join("approval.json"), &grant(sha.as_str(), &signer).to_string());
    let (code, out, errout) = cli(&url, &["install", &source, "--approval", "qfake"]);
    assert_eq!(code, 0, "{out} {errout}");
    let (code, out, _) = cli(&url, &["gitted", "echo", "--text", "from git"]);
    assert!(code == 0 && out.contains("from git"), "{out}");
    let pins = std::fs::read_to_string(node.state.join("installed.toml")).unwrap();
    assert!(pins.contains(&format!("commit = \"{sha}\"")) && pins.contains("source = \"git:"), "{pins}");
    assert!(!node.state.join("installed/gitted/.git").exists());
    let (code, out, errout) = cli(&url, &["uninstall", "gitted"]);
    assert_eq!(code, 0, "{out} {errout}");
    // From a session, the install finishes on Tony's approval with no second call, and tells it.
    write(&node.state.join("sessions.json"), &json!({"4242": {"ok": true, "known": true, "session_id": r9, "trust": "trusted", "mode": null, "cwd": "/"}}).to_string());
    let asked: Value = http().post(format!("{url}/invoke")).header("X-Awm-Session-Pid", "4242")
        .json(&json!({"name": "gateway", "args": {"verb": "install", "args": {"source": source}}})).send().unwrap().json().unwrap();
    assert!(asked.to_string().contains("qfake") && asked.to_string().contains("finishes this install"), "{asked}");
    write(&node.state.join("approval.json"), &grant(sha.as_str(), &signer).to_string());
    let (code, out, _) = cli_until(&url, &["gitted", "echo", "--text", "approved"], |code, _, _| code == 0);
    assert!(code == 0 && out.contains("approved"), "{out}");
    let delivered = || std::fs::read_to_string(node.state.join("delivered.jsonl")).unwrap_or_default();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !delivered().contains("installed") && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    let line: Value = serde_json::from_str(delivered().lines().last().unwrap_or("{}")).unwrap();
    assert_eq!(line["to"], json!(r9), "{line}");
    assert!(line["text"].as_str().unwrap_or_default().contains("Tony approved request qfake"), "{line}");
    let (code, out, errout) = cli(&url, &["uninstall", "gitted"]);
    assert_eq!(code, 0, "{out} {errout}");

    // Usage per plugin and surface, not MCP calls alone (R132). A plugin's call to a plugin
    // goes socket to socket, past the gateway, so it logs no usage here.
    let (code, out, _) = cli(&url, &["usage", "--days", "1"]);
    assert_eq!(code, 0);
    let tally: Value = serde_json::from_str(&out).unwrap();
    for surface in ["mcp", "cli", "http", "page", "code", "background"] {
        assert!(tally["plugins"]["fake"][surface].as_u64().unwrap_or(0) >= 1, "fake lacks {surface} usage: {tally}");
    }
    assert!(tally["plugins"]["caller"]["cli"].as_u64().unwrap_or(0) >= 1, "{tally}");
    assert!(tally["detail"]["fake"]["background nightly"].as_u64().unwrap_or(0) >= 1, "{tally}");

    drop(mcp);
    let status = gw.stop();
    assert!(status.success(), "{}", fail("gateway exit"));
    assert!(!node.state.join("gateway.json").exists(), "gateway.json outlived the gateway");
}

/// A node's state dir under `base`, whose core root holds a fake plugin per tool.
fn edge_node(base: &Path, name: &str, tools: &[&str], edges: &str, extra: &str) -> PathBuf {
    let (core, state) = (base.join(name).join("core"), base.join(name).join("state"));
    std::fs::create_dir_all(&core).unwrap();
    for tool in tools {
        write(&core.join(tool).join("awm-plugin.toml"), &fake_manifest(tool, tool, tool, extra));
        write(&core.join(tool).join("run.sh"), &format!("export FAKE_TOOL={tool}\nexec '{}'\n", fake_bin().display()));
    }
    write(&state.join("edges.yml"), edges);
    write(&state.join("config.toml"), &format!(
        "node = \"{name}\"\nlisten = \"127.0.0.1:0\"\nworkspace = \"{}\"\ncore_roots = [\"{}\"]\ntool_wait_s = 30\nsession_cache_s = 0\n",
        base.join(name).display(), core.display()));
    state
}

/// An ssh stand-in that runs `far`'s edge-serve as a login from `from` would.
fn ssh_to(base: &Path, far_state: &Path, far: &str, from: &str) -> PathBuf {
    let ssh = base.join(format!("ssh-{far}.sh"));
    write(&ssh, &format!(
        "#!/bin/sh\nexec env -u AWM_GATEWAY_URL AWM_DIR='{}' AWM_NODE_NAME={far} AWM_EDGE_FROM={from} '{}' edge-serve\n",
        far_state.display(), awm_bin().display()));
    std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    ssh
}

/// Poll `awm <words>` on `url` until `done` holds, for up to 20 s.
fn cli_until(url: &str, words: &[&str], done: impl Fn(i32, &str, &str) -> bool) -> (i32, String, String) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (code, out, err) = cli(url, words);
        if done(code, &out, &err) || Instant::now() > deadline {
            return (code, out, err);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A release that changes a pinned core plugin keeps the build it replaces as the stable twin,
/// run from its snapshot with its own binary, beside the new build.
#[test]
fn a_release_keeps_a_changed_core_plugins_previous_build_as_stable() {
    let tmp = tempfile::tempdir().unwrap();
    let (ws, state) = (tmp.path().join("ws"), tmp.path().join("state"));
    let core = ws.join("core");
    write(&core.join("rel/awm-plugin.toml"), &fake_manifest("rel", "rel", "rel", ""));
    let bin = state.join("bin/rel");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::copy(fake_bin(), &bin).unwrap();
    let sha = awm_trust::mesh::sha256_hex(&std::fs::read(&bin).unwrap());
    let release = |n: &str| {
        write(&core.join("rel/run.sh"), &format!("export FAKE_TOOL=rel REL={n}\nexec \"$AWM_BIN_DIR/rel\"\n"));
        write(&ws.join("scripts/plugins/rel.pin"), &format!("version=rel-{n}\nfile=rel\nsha256={sha}\n"));
    };
    release("first");
    write(&state.join("config.toml"), &format!(
        "node = \"rel\"\nlisten = \"127.0.0.1:0\"\nworkspace = \"{}\"\ncore_roots = [\"{}\"]\ntool_wait_s = 30\n", ws.display(), core.display()));
    let gw = Gateway::start(&state);
    let (code, out, err) = cli_until(&gw.url, &["rel", "env", "--name", "REL"], |code, out, _| code == 0 && out.contains("first"));
    assert!(code == 0 && out.contains("first"), "{out} {err}\n{}", log(&state));
    assert!(state.join("builds/rel/rel-first/.bin/rel").is_file(), "the live build is kept with its binary");

    release("second");
    let (code, out, err) = cli(&gw.url, &["reload", "--restart", "rel"]);
    assert_eq!(code, 0, "{out} {err}");
    let both_up = |out: &str| {
        let rows: Value = serde_json::from_str(out).unwrap_or_default();
        let up = |name: &str| rows.as_array().into_iter().flatten().any(|r| r["name"] == name && r["status"] == "ready");
        up("rel") && up("rel.experimental")
    };
    let (_, services, _) = cli_until(&gw.url, &["gateway", "services"], |_, out, _| both_up(out));
    assert!(both_up(&services), "both builds run: {services}\n{}", log(&state));
    let (code, out, _) = cli(&gw.url, &["rel", "env", "--name", "REL"]);
    assert!(code == 0 && out.contains("second"), "the default call answers from the new build: {out}");
    let rows: Value = serde_json::from_str(&services).unwrap();
    let pid = rows.as_array().unwrap().iter().find(|r| r["name"] == "rel").and_then(|r| r["pid"].as_i64()).unwrap();
    let env = String::from_utf8_lossy(&std::fs::read(format!("/proc/{pid}/environ")).unwrap()).into_owned();
    assert!(env.contains("REL=first") && env.contains("builds/rel/rel-first/.bin"), "the stable build runs the first release: {env}");
    let builds: Value = serde_json::from_str(&std::fs::read_to_string(state.join("builds.json")).unwrap()).unwrap();
    assert_eq!((builds["rel"]["stable"]["version"].as_str(), builds["rel"]["experimental"]["version"].as_str()), (Some("rel-first"), Some("rel-second")), "{builds}");

    // Each build reports its answers: 20 from the new build, covering what the old one answered, promote it.
    for _ in 0..20 {
        assert_eq!(cli(&gw.url, &["rel", "env", "--name", "REL"]).0, 0);
    }
    let promoted = |out: &str| {
        let rows: Value = serde_json::from_str(out).unwrap_or_default();
        let names: Vec<_> = rows.as_array().into_iter().flatten().filter(|r| r["status"] == "ready").filter_map(|r| r["name"].as_str()).collect();
        names.contains(&"rel") && !names.contains(&"rel.experimental")
    };
    let (_, services, _) = cli_until(&gw.url, &["gateway", "services"], |_, out, _| promoted(out));
    assert!(promoted(&services), "the new build is promoted: {services}\n{}\n{}", std::fs::read_to_string(state.join("builds.json")).unwrap_or_default(), log(&state));
    let (code, out, _) = cli(&gw.url, &["rel", "env", "--name", "REL"]);
    assert!(code == 0 && out.contains("second"), "{out}");
    assert!(!state.join("builds/rel/rel-first").exists(), "the superseded snapshot is pruned");
    assert!(gw.stop().success());
}

/// A release that changes an unpinned Python plugin keeps its previous folder, by git tree, as the
/// stable twin beside the new build.
#[test]
fn a_release_keeps_a_changed_python_plugins_previous_folder_as_stable() {
    let tmp = tempfile::tempdir().unwrap();
    let (ws, state) = (tmp.path().join("ws"), tmp.path().join("state"));
    let root = ws.join("awm/services");
    let git = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(&ws).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    std::fs::create_dir_all(&ws).unwrap();
    git(&["init", "-q"]);
    let release_as = |n: &str, tool: &str| {
        write(&root.join("py/awm-plugin.toml"), &fake_manifest("py", "py", tool, ""));
        write(&root.join("py/run.sh"), &format!("export FAKE_TOOL={tool} REL={n}\nexec '{}'\n", fake_bin().display()));
        git(&["add", "-A"]);
        git(&["commit", "-qm", n]);
        git(&["rev-parse", "HEAD:awm/services/py"])
    };
    let release = |n: &str| release_as(n, "py");
    let first = release("first");
    write(&state.join("config.toml"), &format!(
        "node = \"py\"\nlisten = \"127.0.0.1:0\"\nworkspace = \"{}\"\ncore_roots = [\"{}\"]\ntool_wait_s = 30\n", ws.display(), root.display()));
    let gw = Gateway::start(&state);
    let (code, out, err) = cli_until(&gw.url, &["py", "env", "--name", "REL"], |code, out, _| code == 0 && out.contains("first"));
    assert!(code == 0 && out.contains("first"), "{out} {err}\n{}", log(&state));
    assert!(state.join(format!("builds/py/{first}/run.sh")).is_file(), "the live folder is kept by its git tree");

    let second = release("second");
    let (code, out, err) = cli(&gw.url, &["reload", "--restart", "py"]);
    assert_eq!(code, 0, "{out} {err}");
    let both_up = |out: &str| {
        let rows: Value = serde_json::from_str(out).unwrap_or_default();
        let up = |name: &str| rows.as_array().into_iter().flatten().any(|r| r["name"] == name && r["status"] == "ready");
        up("py") && up("py.experimental")
    };
    let (_, services, _) = cli_until(&gw.url, &["gateway", "services"], |_, out, _| both_up(out));
    assert!(both_up(&services), "both builds run: {services}\n{}", log(&state));
    let (code, out, _) = cli(&gw.url, &["py", "env", "--name", "REL"]);
    assert!(code == 0 && out.contains("second"), "the default call answers from the new build: {out}");
    let kept = http().post(format!("{}/invoke", gw.url)).json(&json!({"name": "py", "args": {"verb": "env", "args": {"name": "REL"}}, "stable": true})).send().unwrap().text().unwrap();
    assert!(kept.contains("first"), "a stable call answers from the previous folder: {kept}");
    let builds: Value = serde_json::from_str(&std::fs::read_to_string(state.join("builds.json")).unwrap()).unwrap();
    assert_eq!((builds["py"]["stable"]["version"].as_str(), builds["py"]["experimental"]["version"].as_str()), (Some(first.as_str()), Some(second.as_str())), "{builds}");

    // A release that changes the tool set keeps the previous build too. A stable call to the
    // tool only the new build serves refuses, naming it.
    let third = release_as("third", "py-sites");
    let (code, out, err) = cli(&gw.url, &["reload", "--restart", "py"]);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = cli_until(&gw.url, &["py-sites", "env", "--name", "REL"], |code, out, _| code == 0 && out.contains("third"));
    assert!(code == 0 && out.contains("third"), "{out} {err}\n{}", log(&state));
    let (_, services, _) = cli_until(&gw.url, &["gateway", "services"], |_, out, _| both_up(out));
    assert!(both_up(&services), "the kept build still runs: {services}");
    let refused = http().post(format!("{}/invoke", gw.url)).json(&json!({"name": "py-sites", "args": {"verb": "env", "args": {"name": "REL"}}, "stable": true})).send().unwrap().text().unwrap();
    assert!(refused.contains("py-sites is only in py's experimental build"), "{refused}");
    let builds: Value = serde_json::from_str(&std::fs::read_to_string(state.join("builds.json")).unwrap()).unwrap();
    assert_eq!((builds["py"]["stable"]["version"].as_str(), builds["py"]["experimental"]["version"].as_str()), (Some(first.as_str()), Some(third.as_str())), "{builds}");
    assert!(gw.stop().success());
}

/// A tool only deneb serves is a face on mizar. An agent call crosses the edge as mizar's
/// gateway, and a private verb stays out of mizar's face until deneb grants it.
#[test]
fn a_face_call_crosses_the_edge_and_a_private_verb_waits_for_a_grant() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    // Each node's key, in the edge list that lets a face call's token chain check.
    let key = |name: &str| awm_trust::mesh::Key::load_or_create(&awm_proto::mesh::Paths::new(base.join(name).join("state")).node_key()).unwrap().public();
    let edges = &format!("nodes:\n  deneb: {{role: station, key: {}}}\n  mizar: {{role: homebase, key: {}}}\nedges:\n  mizar: {{deneb: internet}}\n", key("deneb"), key("mizar"));
    let levels = "\n[tool.verb.whoami]\nlevel = \"public\"\n\n[tool.verb.echo]\nlevel = \"private\"\n";
    let deneb_state = edge_node(base, "deneb", &["relay", "dvc"], edges, levels);
    let mizar_state = edge_node(base, "mizar", &[], edges, "");
    let deneb = Gateway::start(&deneb_state);
    let mizar = Gateway::start_with(&mizar_state, &[("AWM_EDGE_SSH", ssh_to(base, &deneb_state, "deneb", "mizar").to_str().unwrap())]);

    let (code, out, err) = cli_until(&mizar.url, &["relay", "whoami"], |code, _, _| code == 0);
    assert_eq!(code, 0, "{out} {err}\nmizar: {}\ndeneb: {}", log(&mizar_state), log(&deneb_state));
    let who: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(who["caller"]["node"], "mizar", "{who}");
    assert_eq!(who["plugin"], "gateway", "a face calls as the near gateway: {who}");
    // Each far service registers on its own, and the catalogue follows.
    let (code, out, err) = cli_until(&mizar.url, &["gateway", "status"], |code, out, _| code == 0 && !out.contains("\"up\": false"));
    let status: Value = serde_json::from_str(&out).unwrap_or_default();
    assert_eq!((code, status["links"]["deneb"].clone(), status["singletons"].clone()), (0, json!(true), json!([{"tool": "dvc", "host": "deneb", "up": true}, {"tool": "relay", "host": "deneb", "up": true}])), "{out} {err}");
    let (code, _, err) = cli(&mizar.url, &["gateway", "backups"]);
    assert!(code != 0 && err.contains("mizar runs no dvc"), "a backup verb runs on the node's own dvc only: {err}");
    let (code, _, err) = cli(&mizar.url, &["relay", "echo", "--text", "hi"]);
    assert!(code != 0 && err.contains("echo"), "a private verb is not on the face: {err}");

    let (code, out, err) = cli(&deneb.url, &["gateway", "grant", "--tool", "relay", "--node", "mizar", "--verbs", r#"["echo"]"#]);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = cli_until(&mizar.url, &["relay", "echo", "--text", "hi"], |code, _, _| code == 0);
    assert_eq!((code, out.trim()), (0, "hi"), "{err}");
    // A tool's direct session opens across the edge once the grant names it.
    let mut session = Stream::open(&format!("{}/hub/session/relay/echo?node=deneb", mizar.url)).unwrap();
    session.send(awm_proto::WsMsg::Text(json!({"hello": "far"}).to_string()));
    match session.next() {
        Some(awm_proto::WsMsg::Text(t)) => {
            let greeting: Value = serde_json::from_str(&t).unwrap();
            assert_eq!(greeting["init"]["hello"], "far");
            // The far side reads the opener only from the token's chain.
            assert_eq!((greeting["identity"]["node"].as_str(), greeting["identity"]["surface"].as_str()), (Some("mizar"), Some("http")), "{greeting}");
        }
        other => panic!("a session across the edge: {other:?}\nmizar: {}", log(&mizar_state)),
    }
    drop(mizar);
    drop(deneb);
}

/// A machines backend and the roster on another node, with no user verbs and so no face,
/// still answer the gateway's own verbs: it calls their service verbs across the edge. Each
/// node runs a backend of the same name, and a machine verb goes to the node that lists it.
#[test]
fn the_gateway_reaches_a_backend_on_its_peer() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let key = |name: &str| awm_trust::mesh::Key::load_or_create(&awm_proto::mesh::Paths::new(base.join(name).join("state")).node_key()).unwrap().public();
    let edges = &format!("nodes:\n  deneb: {{role: station, key: {}}}\n  mizar: {{role: homebase, key: {}}}\nedges:\n  mizar: {{deneb: internet}}\n", key("deneb"), key("mizar"));
    let deneb_state = edge_node(base, "deneb", &["rack", "telemetry"], edges, "");
    let mizar_state = edge_node(base, "mizar", &["rack"], edges, "");
    let hidden = |verbs: &[&str]| verbs.iter().map(|v| format!("[tool.verb.{v}]\nuser = false\n")).collect::<String>();
    for (node, machine) in [("deneb", json!({"name": "capella", "state": "down", "guard": true})), ("mizar", json!({"name": "vm-here", "state": "down", "guard": false}))] {
        let core = base.join(node).join("core");
        write(&core.join("rack/awm-plugin.toml"), &fake_manifest("rack", "rack", "rack", &format!("implements = [\"machines@1\"]\nlevel = \"public\"\n{}", hidden(&["list", "start", "stop"]))));
        write(&core.join("rack/run.sh"), &format!("export FAKE_TOOL=rack FAKE_MACHINES='{}'\nexec '{}'\n", json!([machine]), fake_bin().display()));
    }
    write(&base.join("deneb/core/telemetry/awm-plugin.toml"), &fake_manifest("telemetry", "telemetry", "telemetry", &format!("level = \"public\"\n{}", hidden(&["nodes"]))));
    let deneb = Gateway::start(&deneb_state);
    let mizar = Gateway::start_with(&mizar_state, &[("AWM_EDGE_SSH", ssh_to(base, &deneb_state, "deneb", "mizar").to_str().unwrap())]);

    let (code, out, err) = cli_until(&mizar.url, &["gateway", "machines"], |code, out, _| code == 0 && out.contains("capella") && out.contains("vm-here"));
    let listed: Value = serde_json::from_str(&out).unwrap_or_default();
    let mut rows: Vec<(Value, Value, Value)> = listed["machines"].as_array().into_iter().flatten().map(|m| (m["name"].clone(), m["backend"].clone(), m["node"].clone())).collect();
    rows.sort_by_key(|r| r.0.to_string());
    assert_eq!((code, rows), (0, vec![(json!("capella"), json!("rack"), json!("deneb")), (json!("vm-here"), json!("rack"), json!("mizar"))]),
               "{out} {err}\nmizar: {}\ndeneb: {}", log(&mizar_state), log(&deneb_state));
    let (code, _, err) = cli(&mizar.url, &["gateway", "start", "--name", "capella"]);
    assert!(code == 1 && err.contains("ask Tony"), "the far backend's guard refuses: {err}");
    let (code, out, err) = cli(&mizar.url, &["gateway", "start", "--name", "capella", "--confirm", "true"]);
    assert!(code == 0 && out.contains("\"state\": \"up\""), "confirm crosses the edge: {out} {err}");
    let (code, out, err) = cli(&mizar.url, &["gateway", "start", "--name", "vm-here"]);
    assert!(code == 0 && out.contains("\"state\": \"up\""), "this node's own backend of the same name: {out} {err}");
    let (code, out, err) = cli(&mizar.url, &["gateway", "nodes", "--node", "alcor"]);
    let roster: Value = serde_json::from_str(&out).unwrap_or_default();
    assert_eq!((code, roster["verb"].clone(), roster["args"]["node"].clone()), (0, json!("nodes"), json!("alcor")), "{out} {err}");
    let (code, _, err) = cli(&mizar.url, &["rack", "list"]);
    assert!(code != 0 && err.contains("list"), "a service verb stays off the user surface: {err}");
    // The service face needs a service token: a local caller's `plugin` surface header alone
    // gets the user surface.
    let forged: Value = http().post(format!("{}/invoke", mizar.url)).header("X-Awm-Surface", "plugin")
        .json(&json!({"name": "rack", "args": {"verb": "list"}})).send().unwrap().json().unwrap();
    assert!(forged.get("result").is_none_or(Value::is_null) && forged.to_string().contains("list"), "a plugin header reached a service verb: {forged}");
    drop(mizar);
    drop(deneb);
}

/// mizar's handover has alcor hold the standby across the edge, and mizar's boot routine
/// releases it with this boot's revive report.
#[test]
fn a_handover_has_the_partner_hold_the_standby_and_the_boot_routine_releases_it() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let key = |name: &str| awm_trust::mesh::Key::load_or_create(&awm_proto::mesh::Paths::new(base.join(name).join("state")).node_key()).unwrap().public();
    let edges = &format!("nodes:\n  alcor: {{role: standby, key: {}}}\n  mizar: {{role: homebase, key: {}}}\nedges:\n  mizar: {{alcor: internet}}\n", key("alcor"), key("mizar"));
    let alcor_state = edge_node(base, "alcor", &["reflection"], edges, "");
    let mizar_state = edge_node(base, "mizar", &["harness"], edges, "implements = [\"harness@1\"]\n");
    let boot_id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    for (state, node, partner) in [(&alcor_state, "alcor", "mizar"), (&mizar_state, "mizar", "alcor")] {
        write(&state.join("wake.toml"), &format!(
            "node = \"{node}\"\n[standby]\npartner = \"{partner}\"\nreboot_command = [\"true\"]\n[targets.{partner}]\nmac = \"00:23:24:d8:15:c9\"\nbroadcast = \"127.255.255.255\"\nprobe_host = \"127.0.0.1\"\nprobe_port = 1\nwakers = [\"{node}\"]\n"));
        // This boot's release has gone through, so the gateway runs no boot routine of its own here.
        write(&state.join("wake/boot_id"), &boot_id);
    }
    let alcor = Gateway::start(&alcor_state);
    let mizar = Gateway::start_with(&mizar_state, &[("AWM_EDGE_SSH", ssh_to(base, &alcor_state, "alcor", "mizar").to_str().unwrap())]);

    let (code, out, err) = cli_until(&mizar.url, &["gateway", "handover", "--reason", "kernel update"], |code, _, _| code == 0);
    let handed: Value = serde_json::from_str(&out).unwrap_or_default();
    assert_eq!((code, handed["partner"].clone(), handed["standby_session"].clone(), handed["rebooting"].clone()), (0, json!("alcor"), json!("cc-standby"), json!(false)),
               "{out} {err}\nmizar: {}\nalcor: {}", log(&mizar_state), log(&alcor_state));
    assert!(handed["tell_tony"].as_str().unwrap_or_default().contains("https://rc/standby"), "{handed}");
    let status = |url: &str| -> Value { serde_json::from_str(&cli(url, &["gateway", "standby-status"]).1).unwrap_or_default() };
    let held = status(&alcor.url);
    assert_eq!((held["holds"][0]["down"].clone(), held["holds"][0]["state"].clone()), (json!("mizar"), json!("holding")), "{held}");

    let (code, out, err) = cli(&mizar.url, &["gateway", "boot"]);
    let booted: Value = serde_json::from_str(&out).unwrap_or_default();
    assert_eq!((code, booted["revive"]["revived"][0].clone(), booted["release"]["held"].clone()), (0, json!("c20d4fcd"), json!(true)), "{out} {err}");
    assert_eq!(status(&alcor.url)["holds"][0]["state"], json!("released"));
    let (code, _, err) = cli(&alcor.url, &["gateway", "handover", "--reason", "x"]);
    assert!(code != 0 && err.contains("stays up"), "with no way to its partner, a node is never handed over: {err}");
    let listed: Value = http().get(format!("{}/tools?view=session", mizar.url)).send().unwrap().json().unwrap();
    let gw_tool = listed["tools"].as_array().unwrap().iter().find(|t| t["name"] == "gateway").cloned().unwrap();
    let verbs = gw_tool["inputSchema"]["properties"]["verb"]["enum"].as_array().unwrap();
    assert!(["handover", "standby_take", "standby_release", "standby_status", "boot"].iter().all(|v| !verbs.contains(&json!(v))), "the standby verbs stay off the MCP list: {gw_tool}");
    drop(mizar);
    drop(alcor);
}

#[test]
fn bootstrap_writes_a_config_the_gateway_accepts() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let run = |extra: &[&str]| {
        let out = Command::new(awm_bin()).args(["bootstrap", "--state"]).arg(&state).args(extra).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string())
    };
    let repo = repo();
    let (ok, out) = run(&["--awm-root", repo.to_str().unwrap()]);
    assert!(ok && out.contains("wrote"), "{out}");
    for sub in ["usage", "logs", "plugins"] {
        assert!(state.join(sub).is_dir());
    }
    let cfg: Value = toml::from_str::<toml::Value>(&std::fs::read_to_string(state.join("config.toml")).unwrap())
        .map(|v| serde_json::to_value(v).unwrap())
        .unwrap();
    assert_eq!(cfg["workspace"], repo.display().to_string());
    assert!(cfg.get("core_roots").is_none(), "the core roots default to the tree's own: {cfg}");

    let (ok, out) = run(&["--awm-root", repo.to_str().unwrap()]);
    assert!(ok && out.contains("kept"), "a second bootstrap must keep the config: {out}");

    let bad = tmp.path().join("bad.toml");
    std::fs::write(&bad, "no_such_key = 1\n").unwrap();
    let (ok, _) = run(&["--config", bad.to_str().unwrap(), "--force"]);
    assert!(!ok, "bootstrap must refuse a config the gateway would refuse");
}

const SESSION: &str = "cc0123456789abcdef0123456789abcdef";

/// A node whose `harness-cc` is the fake, holding one caller token, with the isolated door on.
fn lay_out_isolated() -> Node {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let (core, state, ws) = (base.join("core"), base.join("state"), base.join("ws"));
    std::fs::create_dir_all(&ws).unwrap();
    let fake = fake_bin();
    for (name, tool) in [("fake", "fake"), ("cch", "harness-cc")] {
        write(
            &core.join(format!("{name}/awm-plugin.toml")),
            &fake_manifest(name, name, tool, if name == "cch" { "implements = [\"harness@1\"]\n" } else { "" }),
        );
    }
    write(&core.join("fake/run.sh"), &format!("exec '{}'\n", fake.display()));
    let tokens = json!({"good": {"session_id": SESSION, "claude_session_id": "x", "name": "iso", "project": "awm", "scope": "iso",
        "trust": "untrusted", "tools": {"fake": ["echo", "whoami", "scoped"], "harness-cc": ["caller_of_token"]}}});
    write(&core.join("cch/run.sh"), &format!("export FAKE_TOOL=harness-cc FAKE_TOKENS='{tokens}'\nexec '{}'\n", fake.display()));
    write(
        &state.join("config.toml"),
        &format!(
            "node = \"e2e\"\nlisten = \"127.0.0.1:0\"\nisolated_listen = \"127.0.0.1:0\"\nworkspace = \"{}\"\ncore_roots = [\"{}\"]\ntool_wait_s = 30\n",
            ws.display(),
            core.display()
        ),
    );
    Node { _tmp: tmp, third: base.join("third"), state }
}

/// One JSON-RPC message to `<base>/mcp`: (status, body).
fn rpc(base: &str, token: Option<&str>, method: &str, params: Value) -> (u16, Value) {
    let mut req = http().post(format!("{base}/mcp")).header("Accept", "application/json, text/event-stream");
    if let Some(t) = token {
        req = req.header("X-Awm-Caller-Token", t);
    }
    let body = if method.starts_with("notifications/") {
        json!({"jsonrpc": "2.0", "method": method})
    } else {
        json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})
    };
    let resp = req.json(&body).send().unwrap();
    let status = resp.status().as_u16();
    (status, resp.json().unwrap_or(Value::Null))
}

/// Every event in a gateway's usage log, oldest day first.
fn usage_log(state: &Path) -> Vec<Value> {
    let mut days: Vec<_> = std::fs::read_dir(state.join("usage")).unwrap().flatten().map(|e| e.path()).collect();
    days.sort();
    days.iter().flat_map(|p| std::fs::read_to_string(p).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect::<Vec<Value>>()).collect()
}

fn door_call(base: &str, tool: &str, arguments: Value) -> (String, bool) {
    let (status, r) = rpc(base, Some("good"), "tools/call", json!({"name": tool, "arguments": arguments}));
    assert_eq!(status, 200, "{r}");
    (r["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string(), r["result"]["isError"] == true)
}

#[test]
fn isolated_door_end_to_end() {
    let node = lay_out_isolated();
    let gw = Gateway::start(&node.state);
    let info: Value = serde_json::from_str(&std::fs::read_to_string(node.state.join("gateway.json")).unwrap()).unwrap();
    let door = info["isolated_url"].as_str().expect("no isolated_url in gateway.json").to_string();
    let state = node.state.clone();
    let fail = |what: &str| -> String { format!("{what}\n--- gateway log ---\n{}", log(&state)) };

    // No token, or one the harness plugin does not know: 401 before any MCP.
    assert_eq!(rpc(&door, None, "initialize", json!({})).0, 401);
    assert_eq!(rpc(&door, Some("guess"), "initialize", json!({})).0, 401, "{}", fail("unknown token"));

    let (status, init) = rpc(&door, Some("good"), "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}}));
    assert_eq!((status, &init["result"]["serverInfo"]["name"]), (200, &json!("awm")), "{}", fail("initialize"));
    assert_eq!(rpc(&door, Some("good"), "notifications/initialized", json!({})).0, 202);

    // tools/list shows only the whitelist under the ceiling: no harness-cc, no awm, no peers.
    // The fake plugin registers its verbs after the gateway is up, so wait for them.
    let deadline = Instant::now() + Duration::from_secs(10);
    let (list, tools) = loop {
        let (_, list) = rpc(&door, Some("good"), "tools/list", json!({}));
        let tools = list["result"]["tools"].as_array().cloned().unwrap_or_default();
        let registered = tools.first().and_then(|t| t["inputSchema"]["properties"]["verb"]["enum"].as_array()).is_some_and(|v| v.len() > 1);
        if registered || Instant::now() > deadline {
            break (list, tools);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, vec!["fake"], "{list}");
    let verbs = &tools[0]["inputSchema"]["properties"]["verb"]["enum"];
    assert_eq!(verbs, &json!(["echo", "scoped", "whoami", "describe"]));
    assert!(tools[0]["inputSchema"]["properties"].get("peer").is_none());

    let (text, err) = door_call(&door, "fake", json!({"verb": "echo", "args": {"text": "from the box"}}));
    assert_eq!((text.as_str(), err), ("from the box", false), "{}", fail("door echo"));
    let (text, err) = door_call(&door, "fake", json!({"verb": "describe"}));
    assert!(!err && text.contains("echo") && !text.contains("\"add\""), "describe leaks verbs: {text}");

    // The caller is the session the token names, untrusted, in its own scope.
    let (text, _) = door_call(&door, "fake", json!({"verb": "whoami"}));
    let who: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(who["caller"]["session"], SESSION, "{who}");
    assert_eq!((&who["trust"], &who["scope"]), (&json!("untrusted"), &json!("awm/iso")));

    // Scope pinning: filled when absent, refused when it names another scope.
    let (text, err) = door_call(&door, "fake", json!({"verb": "scoped", "args": {"_caller_trust": "trusted"}}));
    let got: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert!(!err && got["project"] == "awm" && got["scope"] == "iso" && got["_caller_trust"] == "untrusted", "{text}");
    for bad in [json!({"scope": "other"}), json!({"project": "cloud"})] {
        let (text, err) = door_call(&door, "fake", json!({"verb": "scoped", "args": bad}));
        assert!(err && text.contains("own scope awm/iso"), "{bad}: {text}");
    }

    // Off the whitelist or under the ceiling: refused.
    for (tool, args, why) in [
        ("fake", json!({"verb": "add", "args": {"a": 1, "b": 2}}), "whitelist"),
        ("harness-cc", json!({"verb": "caller_of_token", "args": {"token": "good"}}), "whitelist"),
        ("gateway", json!({"verb": "status"}), "whitelist"),
        ("fake", json!({"verb": "echo", "args": {"text": "x", "node": "alcor"}}), "may not choose the node"),
    ] {
        let (text, err) = door_call(&door, tool, args.clone());
        assert!(err && text.contains("403") && text.contains(why), "{tool} {args}: {text}");
    }

    // The door listener serves /mcp only. The loopback /invoke refuses a token.
    let invoke = http().post(format!("{door}/invoke")).json(&json!({"name": "fake", "args": {"verb": "echo", "args": {"text": "x"}}})).send().unwrap();
    assert_eq!(invoke.status().as_u16(), 404);
    let invoke = http()
        .post(format!("{}/invoke", gw.url))
        .header("X-Awm-Caller-Token", "good")
        .json(&json!({"name": "fake", "args": {"verb": "echo", "args": {"text": "x"}}}))
        .send()
        .unwrap();
    assert_eq!(invoke.status().as_u16(), 403);
    assert_eq!(http().get(format!("{door}/mcp")).header("X-Awm-Caller-Token", "good").send().unwrap().status().as_u16(), 405);

    // The loopback listener answers the same door.
    let (text, err) = door_call(&gw.url, "fake", json!({"verb": "echo", "args": {"text": "loopback"}}));
    assert_eq!((text.as_str(), err), ("loopback", false));
    assert!(gw.stop().success());
}

/// Any plugin may call any tool, so auth names the plugins that may read its secrets. The
/// gateway names the calling plugin in the frame, and the Python adapter hands it to auth as
/// A plugin subscribed to the gateway's own `awm/plugins` topic hears each change a reload
/// makes: one event per plugin, with its install stamp and the root it loaded from.
#[test]
fn a_machine_verb_routes_to_its_backend_and_passes_confirm() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let (core, third, state) = (base.join("core"), base.join("third"), base.join("state"));
    let machines = json!([{"name": "capella", "state": "down", "guard": true}, {"name": "vm1", "state": "up", "guard": false}]);
    write(&core.join("rack/awm-plugin.toml"), &fake_manifest("rack", "rack", "rack", "implements = [\"machines@1\"]\n"));
    write(&core.join("rack/run.sh"), &format!("export FAKE_MACHINES='{machines}'\nexec '{}'\n", fake_bin().display()));
    write(&core.join("telemetry/awm-plugin.toml"), &fake_manifest("telemetry", "telemetry", "telemetry", ""));
    write(&core.join("telemetry/run.sh"), &format!("export FAKE_TOOL=telemetry\nexec '{}'\n", fake_bin().display()));
    write(&core.join("dvc/awm-plugin.toml"), &fake_manifest("dvc", "dvc", "dvc", ""));
    write(&core.join("dvc/run.sh"), &format!("export FAKE_TOOL=dvc\nexec '{}'\n", fake_bin().display()));
    std::fs::create_dir_all(&third).unwrap();
    write(&state.join("config.toml"), &format!(
        "node = \"e2e\"\nlisten = \"127.0.0.1:0\"\nworkspace = \"{}\"\ncore_roots = [\"{}\"]\nplugin_roots = [\"{}\"]\ntool_wait_s = 30\nsession_cache_s = 0\n",
        base.display(), core.display(), third.display()));
    let gw = Gateway::start(&state);
    let url = gw.url.clone();
    let gateway = |words: &[&str]| -> (i32, String, String) { cli(&url, &[&["gateway"], words].concat()) };

    let (code, out, errout) = gateway(&["machines"]);
    assert_eq!(code, 0, "{out} {errout}\n{}", log(&state));
    let listed: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(listed["machines"].as_array().unwrap().iter().map(|m| (m["name"].clone(), m["backend"].clone())).collect::<Vec<_>>(),
               [(json!("capella"), json!("rack")), (json!("vm1"), json!("rack"))]);
    let (code, _, errout) = gateway(&["start", "--name", "capella"]);
    assert!(code == 1 && errout.contains("ask Tony"), "the backend's guard refuses: {errout}");
    let (code, out, errout) = gateway(&["start", "--name", "capella", "--confirm", "true"]);
    assert!(code == 0 && out.contains("\"state\": \"up\""), "confirm passes through: {out} {errout}");
    let (code, out, _) = gateway(&["stop", "--name", "vm1"]);
    assert!(code == 0 && out.contains("down"), "{out}");
    let (code, _, errout) = gateway(&["start", "--name", "lyra"]);
    assert!(code == 1 && errout.contains("no machines backend lists \"lyra\""), "{errout}");
    // The roster and the samples route to telemetry.
    let routed = |words: &[&str]| -> (i32, Value, Value, Value) {
        let (code, out, _) = gateway(words);
        let v: Value = serde_json::from_str(&out).unwrap_or_default();
        (code, v["verb"].clone(), v["args"]["node"].clone(), v["args"]["after"].clone())
    };
    assert_eq!(routed(&["nodes", "--node", "alcor"]), (0, json!("nodes"), json!("alcor"), Value::Null));
    assert_eq!(routed(&["samples", "--node", "alcor", "--after", "5"]), (0, json!("metrics"), json!("alcor"), json!(5)));
    // The backup and cache verbs route to this node's dvc, each argument as sent.
    let dvc = |words: &[&str]| -> (i32, Value, Value) {
        let (code, out, err) = gateway(words);
        let v: Value = serde_json::from_str(&out).unwrap_or_else(|_| json!(err));
        (code, v["verb"].clone(), v["args"].clone())
    };
    for (words, verb) in [
        (&["backup-run", "--job", "cache_sync", "--dry-run", "true"][..], "run"),
        (&["backup-schedule", "--job", "cache_sync", "--enabled", "false"], "schedule"),
        (&["coverage"], "coverage"),
        (&["sync", "--dry-run", "true"], "sync"),
        (&["task", "--task-id", "t1"], "task"),
    ] {
        assert_eq!(dvc(words).1, json!(verb), "{words:?}");
    }
    let (code, verb, args) = dvc(&["gc", "--projects", r#"["awm"]"#]);
    assert_eq!((code, verb, args["projects"].clone(), args.get("dry_run")), (0, json!("gc"), json!(["awm"]), None), "gc keeps dvc's dry-run default");
    let (code, out, err) = gateway(&["backups", "--job", "cache_sync", "--limit", "2"]);
    let backups: Value = serde_json::from_str(&out).unwrap_or_default();
    let jobs = backups["jobs"].as_array().cloned().unwrap_or_default();
    assert_eq!((code, jobs.len(), jobs.first().map(|j| (j["runs"][0]["job"].clone(), j["runs"][0]["limit"].clone()))),
               (0, 1, Some((json!("cache_sync"), json!(2)))), "backups is the jobs, each with its latest runs: {out} {err}");
    let domains: Value = http().get(format!("{url}/tools?view=session")).send().unwrap().json().unwrap();
    let gw_tool = domains["tools"].as_array().unwrap().iter().find(|t| t["name"] == "gateway").cloned().unwrap();
    let listed = gw_tool["inputSchema"]["properties"]["verb"]["enum"].as_array().unwrap();
    assert!(["machines", "backups", "gc"].iter().all(|v| listed.contains(&json!(v))), "{gw_tool}");
    assert!(!listed.contains(&json!("sync")) && !listed.contains(&json!("task")), "sync and task stay off the MCP list: {gw_tool}");
}

#[test]
fn a_plugin_hears_the_plugin_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let (core, third, state) = (base.join("core"), base.join("third"), base.join("state"));
    let fake = fake_bin();
    write(&core.join("listener/awm-plugin.toml"), &fake_manifest("listener", "listener", "listener", ""));
    write(&core.join("listener/run.sh"), &format!("export FAKE_TOOL=listener FAKE_SUBSCRIBE=gateway/awm/plugins\nexec '{}'\n", fake.display()));
    std::fs::create_dir_all(&third).unwrap();
    write(&state.join("config.toml"), &format!(
        "node = \"e2e\"\nlisten = \"127.0.0.1:0\"\nworkspace = \"{}\"\ncore_roots = [\"{}\"]\nplugin_roots = [\"{}\"]\ntool_wait_s = 30\nsession_cache_s = 0\n",
        base.display(), core.display(), third.display()));
    let gw = Gateway::start(&state);
    let url = gw.url.clone();
    let heard = || -> Value {
        let (code, out, errout) = cli(&url, &["listener", "heard"]);
        assert_eq!(code, 0, "listener heard: {out} {errout}\n{}", log(&state));
        serde_json::from_str(&out).unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while heard()["subscribed"] != true {
        assert!(Instant::now() < deadline, "the listener never subscribed: {}", log(&state));
        std::thread::sleep(Duration::from_millis(100));
    }
    let reload = || {
        let (code, out, errout) = cli(&url, &["reload"]);
        assert_eq!(code, 0, "awm reload: {out} {errout}");
    };
    // The `n`th payload the listener heard, once it arrives.
    let nth = |n: usize| -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let got = heard();
            if let Some(p) = got["payloads"].get(n) {
                return p.clone();
            }
            assert!(Instant::now() < deadline, "event {n} never arrived: {got}\n{}", log(&state));
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    assert_eq!(heard()["payloads"], json!([]), "a first boot reports nothing");

    let hot = third.join("hot");
    write(&hot.join("awm-plugin.toml"), &fake_manifest("hot", "hot", "hot", ""));
    write(&hot.join("run.sh"), &format!("export FAKE_TOOL=hot\nexec '{}'\n", fake.display()));
    reload();
    let installed = nth(0);
    assert_eq!((&installed["plugin"], &installed["event"]), (&json!("hot"), &json!("installed")), "{installed}");
    assert_eq!(installed["root"], json!(third.display().to_string()), "{installed}");
    assert!(installed["version"].as_str().is_some_and(|v| !v.is_empty()), "{installed}");

    write(&hot.join("notes.txt"), "a change to the folder moves its stamp\n");
    reload();
    let updated = nth(1);
    assert_eq!((&updated["plugin"], &updated["event"]), (&json!("hot"), &json!("updated")), "{updated}");
    assert_ne!(updated["version"], installed["version"], "{updated}");

    std::fs::remove_dir_all(&hot).unwrap();
    reload();
    let removed = nth(2);
    assert_eq!((&removed["plugin"], &removed["event"], &removed["version"]), (&json!("hot"), &json!("removed"), &updated["version"]), "{removed}");
    reload();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(heard()["payloads"].as_array().map(Vec::len), Some(3), "a reload that changes nothing reports nothing");
    assert!(gw.stop().success());
}

/// A plugin subscribed to `awm/services` hears a service come up and go down, and one subscribed
/// to `awm/usage` hears each usage event the gateway appends, the same object it writes.
#[test]
fn a_plugin_hears_service_and_usage_events() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let (core, third, state) = (base.join("core"), base.join("third"), base.join("state"));
    let fake = fake_bin();
    for (name, topic) in [("svclisten", "gateway/awm/services"), ("uselisten", "gateway/awm/usage")] {
        write(&core.join(format!("{name}/awm-plugin.toml")), &fake_manifest(name, name, name, ""));
        write(&core.join(format!("{name}/run.sh")), &format!("export FAKE_TOOL={name} FAKE_SUBSCRIBE={topic}\nexec '{}'\n", fake.display()));
    }
    std::fs::create_dir_all(&third).unwrap();
    write(&state.join("config.toml"), &format!(
        "node = \"e2e\"\nlisten = \"127.0.0.1:0\"\nworkspace = \"{}\"\ncore_roots = [\"{}\"]\nplugin_roots = [\"{}\"]\ntool_wait_s = 30\nsession_cache_s = 0\n",
        base.display(), core.display(), third.display()));
    let gw = Gateway::start(&state);
    let url = gw.url.clone();
    let heard = |tool: &str| -> Value {
        let (code, out, errout) = cli(&url, &[tool, "heard"]);
        assert_eq!(code, 0, "{tool} heard: {out} {errout}\n{}", log(&state));
        serde_json::from_str(&out).unwrap()
    };
    let until = |what: &str, tool: &str, found: &dyn Fn(&[Value]) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let got = heard(tool);
            let payloads = got["payloads"].as_array().cloned().unwrap_or_default();
            if got["subscribed"] == true && found(&payloads) {
                return payloads;
            }
            assert!(Instant::now() < deadline, "{what} never arrived: {got}\n{}", log(&state));
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    until("the subscription", "svclisten", &|_| true);
    until("the subscription", "uselisten", &|_| true);

    let hot = third.join("hot");
    write(&hot.join("awm-plugin.toml"), &fake_manifest("hotp", "hot", "hot", ""));
    write(&hot.join("run.sh"), &format!("export FAKE_TOOL=hot\nexec '{}'\n", fake.display()));
    let (code, out, errout) = cli(&url, &["reload"]);
    assert_eq!(code, 0, "awm reload: {out} {errout}");
    let of_hot = |event: &'static str| move |ps: &[Value]| ps.iter().any(|p| p["service"] == "hot" && p["event"] == event);
    let events = until("the up event", "svclisten", &of_hot("up"));
    let up = events.iter().find(|p| p["service"] == "hot" && p["event"] == "up").unwrap();
    assert_eq!(up["plugin"], json!("hotp"), "{up}");
    assert!(up["pid"].as_i64().is_some_and(|p| p > 0), "{up}");
    assert!(up["ts"].as_str().is_some_and(|t| t.ends_with('Z') && t.contains('T')), "{up}");
    assert!(events.iter().all(|p| p["service"] != "svclisten"), "boot emits nothing: {events:?}");

    std::fs::remove_dir_all(&hot).unwrap();
    let (code, out, errout) = cli(&url, &["reload"]);
    assert_eq!(code, 0, "awm reload: {out} {errout}");
    let events = until("the down event", "svclisten", &of_hot("down"));
    let down = events.iter().find(|p| p["service"] == "hot" && p["event"] == "down").unwrap();
    assert_eq!(down["plugin"], json!("hotp"), "{down}");

    // The listener's own `heard` calls are usage events; the next read hears the first.
    let _ = heard("uselisten");
    let payloads = until("the usage event", "uselisten", &|ps| ps.iter().any(|p| p["tool"] == "uselisten" && p["verb"] == "heard"));
    let ev = payloads.iter().find(|p| p["tool"] == "uselisten" && p["verb"] == "heard").unwrap();
    assert_eq!((&ev["plugin"], &ev["surface"], &ev["ok"]), (&json!("uselisten"), &json!("cli"), &json!(true)), "{ev}");
    let same_kind = |l: &Value| ["plugin", "surface", "tool", "verb"].iter().all(|k| l[k] == ev[k]);
    assert!(usage_log(&state).iter().any(same_kind), "no line written for the event's kind: {ev}");
    assert!(gw.stop().success());
}

/// A page posts to its own address and its plugin's service answers, with no tool to show for it.
/// A plugin installed from a private project is listed only to the sessions inside that project.
#[test]
fn a_page_reaches_its_service_with_no_gateway_and_a_private_plugin_is_listed_only_in_its_project() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let (core, state) = (base.join("core"), base.join("state"));
    let fake = fake_bin();
    let exec = |extra: &str| format!("export {extra}\nexec '{}'\n", fake.display());
    write(&core.join("reflection/awm-plugin.toml"), &fake_manifest("reflection", "reflection", "reflection", ""));
    write(&core.join("reflection/run.sh"), &exec(&format!("FAKE_TOOL=reflection FAKE_SESSIONS_FILE='{}'", state.join("sessions.json").display())));
    let page = "\n[[page]]\nname = \"ui\"\ndir = \"ui\"\n";
    write(&core.join("tooled/awm-plugin.toml"), &fake_manifest("tooled", "tooled", "tooled", page));
    write(&core.join("tooled/run.sh"), &exec("FAKE_TOOL=tooled"));
    write(&core.join("tooled/ui/index.html"), "tooled");
    // The portal: only its name and key matter here, for the caller list of a service with no tool.
    write(&core.join("auth/awm-plugin.toml"), "[plugin]\nname = \"auth\"\n");
    write(&state.join("config.toml"), &format!(
        "node = \"e2e\"\nlisten = \"127.0.0.1:0\"\nworkspace = {base:?}\ncore_roots = [{core:?}]\ntool_wait_s = 30\nsession_cache_s = 0\n"));

    // The private project `hush`, whose scope `dev` ships a page and a service with no tool.
    let hush = base.join("private/projects/hush");
    for scope in ["dev", "side"] {
        write(&hush.join(scope).join(".git"), "gitdir: ../.bare/worktrees/x\n");
    }
    let quiet = hush.join("dev/plugin");
    // Its install hook builds its page, as the real page plugins do.
    write(&quiet.join("awm-plugin.toml"), &format!("[plugin]\nname = \"quiet\"\n\n[[service]]\nname = \"quiet\"\ninstall = \"build.sh\"\n{page}"));
    write(&quiet.join("run.sh"), &exec("FAKE_TOOL=quiet"));
    write(&quiet.join("build.sh"), "cd \"$(dirname \"$0\")\" && mkdir -p ui && echo 'quiet page' > ui/index.html\n");
    write(&state.join("private.json"), &json!({"version": 1, "marks": [{"project": "hush", "path": hush}]}).to_string());
    let (here, there) = (json!({"ok": true, "known": true, "session_id": format!("cc{:032x}", 1), "trust": "trusted", "mode": null, "cwd": hush.join("side")}), base.join("elsewhere"));
    let mut outside = here.clone();
    outside["cwd"] = json!(there);
    let mut low = here.clone();
    low["trust"] = json!("cooperative");
    write(&state.join("sessions.json"), &json!({"41": here, "42": outside, "43": low}).to_string());

    let outlive = [("AWM_DIR", state.to_str().unwrap()), ("AWM_RECONNECT_DEADLINE_S", "60")];
    let gw = Gateway::start_with(&state, &outlive);
    let url = gw.url.clone();
    let (code, out, errout) = cli(&url, &["install", quiet.to_str().unwrap()]);
    assert_eq!(code, 0, "{out} {errout}\n{}", log(&state));
    let pins = std::fs::read_to_string(state.join("installed.toml")).unwrap();
    assert!(pins.contains("project = \"hush\"") && pins.contains("scope = \"dev\""), "the install records where the plugin belongs: {pins}");

    let read_pages = || -> Value { std::fs::read_to_string(state.join("run/pages.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default() };
    let quiet_row = |pages: &Value| pages["plugins"].as_array().into_iter().flatten().find(|p| p["name"] == "quiet").cloned().unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(20);
    while quiet_row(&read_pages())["pages"][0].is_null() {
        assert!(Instant::now() < deadline, "the install hook's page never loaded: {}", log(&state));
        std::thread::sleep(Duration::from_millis(100));
    }
    let pages = read_pages();
    let row = |name: &str| pages["plugins"].as_array().unwrap().iter().find(|p| p["name"] == name).cloned().unwrap_or_default();
    assert_eq!((row("quiet")["service"].as_str(), row("quiet")["pages"][0]["name"].as_str()), (Some("quiet"), Some("ui")), "{pages}");
    assert_eq!(row("tooled")["service"], Value::Null, "a service with a tool answers no page: {pages}");
    assert_eq!(pages["homes"]["quiet"]["project"], "hush", "{pages}");
    let paths = awm_proto::mesh::Paths::new(&state);
    let sockets = [awm_proto::mesh::Build::Experimental, awm_proto::mesh::Build::Stable].map(|b| paths.socket("quiet", b));
    let key = awm_trust::mesh::Key::load_or_create(&state.join("keys/plugins/auth.key")).unwrap();
    // What the portal sends: the function as a verb of the service's own name, signed as auth.
    let portal = |op: awm_proto::mesh::Op, body: Value| -> (Value, std::io::BufReader<std::os::unix::net::UnixStream>) {
        let deadline = Instant::now() + Duration::from_secs(20);
        let stream = loop {
            if let Some(s) = sockets.iter().find_map(|s| std::os::unix::net::UnixStream::connect(s).ok()) {
                break s;
            }
            assert!(Instant::now() < deadline, "no socket of quiet answers: {}", log(&state));
            std::thread::sleep(Duration::from_millis(100));
        };
        let line = body.to_string();
        let hello = awm_trust::mesh::hello(&key, "e2e", "auth", "quiet", op, &line);
        let mut w = stream.try_clone().unwrap();
        writeln!(w, "{}\n{line}", serde_json::to_string(&hello).unwrap()).unwrap();
        let mut r = BufReader::new(stream);
        let mut answer = String::new();
        r.read_line(&mut answer).unwrap();
        (serde_json::from_str(&answer).unwrap(), r)
    };
    let call = |verb: &str, args: Value| portal(awm_proto::mesh::Op::Call, json!({"tool": "quiet", "verb": verb, "args": args})).0;
    let page_works = |when: &str| {
        assert_eq!(call("echo", json!({"text": "saved"}))["result"], "saved", "{when}: {}", log(&state));
        let (opened, mut r) = portal(awm_proto::mesh::Op::Session, json!({"kind": "echo", "init": {"page": "ui"}}));
        assert_eq!(opened["ok"], true, "{when}: {opened}");
        let mut first = String::new();
        r.read_line(&mut first).unwrap();
        assert!(first.contains("\\\"page\\\":\\\"ui\\\""), "{when}: the session opens with its init: {first}");
    };
    page_works("with the gateway up");
    let who = call("whoami", json!({}))["result"].clone();
    assert_eq!((who["caller_plugin"].as_str(), who["trust"].as_str()), (Some("auth"), Some("trusted")), "{who}");
    assert_eq!(call("nothing", json!({}))["status"], 404, "a function the service lacks");
    let count = |plugin: &str| http().post(format!("{url}/usage")).json(&json!({"plugin": plugin, "surface": "page", "name": "ui"})).send().unwrap();
    assert!(count("quiet").status().is_success(), "the portal counts a page's use");

    let tools = http().get(format!("{url}/hub/table")).send().unwrap().text().unwrap();
    assert!(tools.contains("tooled") && !tools.contains("quiet"), "a plugin with no tool is in no tool list: {tools}");
    let listed = |pid: &str| ["plugins", "services", "usage"].map(|verb| {
        let text = http().post(format!("{url}/invoke")).header("X-Awm-Session-Pid", pid)
            .json(&json!({"name": "gateway", "args": {"verb": verb}})).send().unwrap().text().unwrap();
        assert!(text.contains("tooled") || verb == "usage", "{verb} answers: {text}");
        text.contains("quiet")
    });
    assert_eq!(listed("41"), [true; 3], "a session in the plugin's project");
    assert_eq!(listed("42"), [false; 3], "a session outside it");
    let (code, rows, _) = cli(&url, &["gateway", "services"]);
    let rows: Value = serde_json::from_str(&rows).unwrap();
    let unnamed = rows.as_array().unwrap().iter().find(|r| r["name"] == "private-1").expect("a health check still sees the service");
    assert_eq!((code, unnamed["status"].as_str(), &unnamed["pid"]), (0, Some("ready"), &Value::Null), "{unnamed}");
    let mut out = Stream::open_as(&format!("{url}/hub/emit/awm/usage"), &[("X-Awm-Session-Pid", "42".into())]).unwrap();
    for plugin in ["quiet", "tooled"] {
        assert!(count(plugin).status().is_success(), "{plugin}");
    }
    let Some(awm_proto::WsMsg::Text(first)) = out.next() else { panic!("no usage event") };
    assert!(first.contains("tooled") && !first.contains("quiet"), "an outside stream skips the private plugin's event: {first}");
    let bare = http().get(format!("{url}/hub/plugins")).send().unwrap().text().unwrap();
    assert!(bare.contains("tooled") && !bare.contains("quiet") && !bare.contains("hush"), "a caller that is no session: {bare}");
    assert!(gw.stop().success());

    // Past the Rust SDK's own 10 s give-up: the supervisor passes the service its deadline.
    std::thread::sleep(Duration::from_secs(12));
    page_works("with the gateway down");
    let gw = Gateway::start_with(&state, &outlive);
    page_works("after a new gateway came up");
    let drained = http().post(format!("{}/invoke", gw.url)).json(&json!({"name": "gateway", "args": {"verb": "drain"}})).send().unwrap();
    assert!(drained.status().is_success(), "{}", drained.text().unwrap());
}
