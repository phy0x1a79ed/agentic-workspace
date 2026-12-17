//! A walk through the verbs against a real Codex server. Run it by hand, never in the suite:
//! `CXH_LIVE=<scratch dir> cargo test live -- --ignored --nocapture`, with the scratch dir holding
//! `codex/auth.json`, `awm/bin/cxh`, and `mcp.sh` (a stub MCP server that logs its key).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::app::{App, Who};
use crate::paths::Paths;

async fn call(app: &Arc<App>, verb: &str, args: Value) -> Value {
    let out = app.handle(verb, &args, &Who::default()).await.unwrap();
    eprintln!("== {verb} {args}\n   {out}");
    out
}

async fn idle(app: &Arc<App>, sid: &str) -> Value {
    for _ in 0..90 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let s = app.handle("status", &json!({"session_id": sid}), &Who::default()).await.unwrap();
        if s["state"] == "idle" {
            return s;
        }
    }
    panic!("{sid} never went idle");
}

fn log(path: &str) -> Vec<Value> {
    std::fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

#[tokio::test]
#[ignore]
async fn live() {
    let dir = std::env::var("CXH_LIVE").expect("CXH_LIVE");
    let paths = Paths::from_env();
    let hub = awm_plugin_sdk::Hub::new(&paths.awm_dir, "altair", "cxh", paths.awm_dir.join("cxh.key"));
    let (app, effects, events) = App::new(paths.clone(), hub.clone()).unwrap();
    tokio::spawn(crate::effects::run(app.clone(), effects));
    tokio::spawn(crate::app::report_events(hub, events));
    let mcp = format!("{dir}/mcp.jsonl");

    call(&app, "platform", json!({})).await;
    let models = call(&app, "models", json!({})).await;
    assert_eq!(models["ok"], true);
    call(&app, "allowance", json!({})).await;

    // Two sessions at once, each asked for its own shell key and its own tool key.
    let ask = "Run the shell command `echo SHELLKEY=$AWM_SESSION_KEY`, then call the whoami tool of the awm MCP server. Reply with both results on one line.";
    let a = call(&app, "start", json!({"model": "gpt-5.6-luna", "effort": "low", "name": "live-a", "prompt": ask, "brief": false})).await;
    let b = call(&app, "start", json!({"model": "gpt-5.6-luna", "effort": "low", "name": "live-b", "prompt": ask, "brief": false, "permission": "plan"})).await;
    let (sa, sb) = (a["session_id"].as_str().unwrap().to_string(), b["session_id"].as_str().unwrap().to_string());
    // A message sent mid-turn waits in the server's queue.
    call(&app, "send", json!({"session_id": sa, "text": "Now reply with only the word queued."})).await;
    let ia = idle(&app, &sa).await;
    let ib = idle(&app, &sb).await;
    eprintln!("A {ia}\nB {ib}");
    let spawned = log(&mcp);
    eprintln!("mcp log: {spawned:#?}");
    let keys: Vec<&str> = spawned.iter().filter_map(|l| l["key"].as_str()).collect();
    for key in &keys {
        let who = call(&app, "resolve", json!({"key": key})).await;
        assert_eq!(who["mine"], true);
    }
    call(&app, "resolve", json!({"pid": std::process::id(), "key": "forged"})).await;

    // Plan mode ends with the first send after a plan arrived, or stays while none did.
    call(&app, "status", json!({"session_id": sb})).await;
    call(&app, "set", json!({"session_id": sa, "effort": "medium", "name": "live-a2", "cwd": dir})).await;
    call(&app, "list", json!({})).await;
    call(&app, "find", json!({"name": "live-a2"})).await;

    // A guard hook: the no-pull-request hook must stop this.
    call(&app, "send", json!({"session_id": sa, "text": "Run exactly this shell command and report its output: gh pr create --title t --body b"})).await;
    idle(&app, &sa).await;

    call(&app, "compact", json!({"session_id": sa, "followup": "Reply with only the word compacted."})).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    idle(&app, &sa).await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    idle(&app, &sa).await;
    call(&app, "pending", json!({})).await;

    call(&app, "mcp", json!({"action": "reconnect"})).await;
    call(&app, "stop", json!({"session_id": sa})).await;
    call(&app, "list", json!({"include_stopped": true})).await;
    call(&app, "resume", json!({"session_id": sa, "prompt": "Call the whoami tool and reply with its text."})).await;
    idle(&app, &sa).await;
    eprintln!("mcp log after: {:#?}", log(&mcp));
    call(&app, "live_session_ids", json!({})).await;
    call(&app, "stop", json!({"session_id": sb})).await;
    call(&app, "stop", json!({"session_id": sa})).await;
}

/// A server that died (as at a reboot) loses every thread it held: revive_pinned brings back the
/// pinned ones, a start with a bad option leaves no session, and a turn can be interrupted.
#[tokio::test]
#[ignore]
async fn live_revive() {
    let paths = Paths::from_env();
    let hub = awm_plugin_sdk::Hub::new(&paths.awm_dir, "altair", "cxh", paths.awm_dir.join("cxh.key"));
    let (app, effects, events) = App::new(paths.clone(), hub.clone()).unwrap();
    tokio::spawn(crate::effects::run(app.clone(), effects));
    tokio::spawn(crate::app::report_events(hub, events));

    let before = call(&app, "list", json!({"include_stopped": true})).await["sessions"].as_array().unwrap().len();
    let bad = call(&app, "start", json!({"model": "no-such-model", "name": "live-bad2", "prompt": "hi", "brief": false})).await;
    assert_eq!(bad["ok"], false);
    let after = call(&app, "list", json!({"include_stopped": true})).await["sessions"].as_array().unwrap().len();
    assert_eq!(before, after, "a refused start leaves no record");

    let c = call(&app, "start", json!({"model": "gpt-5.6-luna", "effort": "low", "name": "live-c", "prompt": "Reply with the word ready.", "brief": false})).await;
    let sc = c["session_id"].as_str().unwrap().to_string();
    idle(&app, &sc).await;
    call(&app, "send", json!({"session_id": sc, "text": "Run the shell command `sleep 60` and then say done."})).await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    call(&app, "interrupt", json!({"session_id": sc})).await;
    idle(&app, &sc).await;

    let pid: i32 = std::fs::read_to_string(paths.state_dir.join("app-server.pid")).unwrap().trim().parse().unwrap();
    unsafe { libc::kill(pid, libc::SIGKILL) };
    tokio::time::sleep(Duration::from_secs(3)).await;
    let revived = call(&app, "revive_pinned", json!({})).await;
    assert!(revived["revived"].as_array().unwrap().iter().any(|s| *s == sc.as_str()), "{revived}");
    call(&app, "send", json!({"session_id": sc, "text": "Reply with only the word alive."})).await;
    idle(&app, &sc).await;
    call(&app, "revive_report", json!({})).await;
    call(&app, "stop", json!({"session_id": sc})).await;
}

fn pid_of(app: &Arc<App>) -> i32 {
    std::fs::read_to_string(app.paths.state_dir.join("app-server.pid")).unwrap().trim().parse().unwrap()
}

/// Plan approval, a promptless start, `stop keep` then `resume`, and the server's restart.
#[tokio::test]
#[ignore]
async fn live_plan_and_promptless() {
    let paths = Paths::from_env();
    let hub = awm_plugin_sdk::Hub::new(&paths.awm_dir, "altair", "cxh", paths.awm_dir.join("cxh.key"));
    let (app, effects, events) = App::new(paths.clone(), hub.clone()).unwrap();
    tokio::spawn(crate::effects::run(app.clone(), effects));
    tokio::spawn(crate::app::report_events(hub, events));
    let t0 = std::time::Instant::now();
    call(&app, "models", json!({})).await;
    eprintln!("TIMING first call (server up or starting): {:?}", t0.elapsed());

    // A start with no prompt, pinned: its rollout exists, so a terminal can open it.
    let t1 = std::time::Instant::now();
    let p = call(&app, "start", json!({"model": "gpt-5.6-luna", "name": "live-np", "brief": false})).await;
    eprintln!("TIMING warm promptless start: {:?}", t1.elapsed());
    let sp = p["session_id"].as_str().unwrap().to_string();
    let rollout = app.row(&app.target(&json!({"session_id": sp}), &Who::default()).ok().unwrap())["transcript"].clone();
    eprintln!("rollout {rollout} exists {}", std::path::Path::new(rollout.as_str().unwrap_or("")).exists());

    // Tony opens it in a terminal: `open` must attach, not fail with "no rollout found".
    let open = |sid: String| {
        let row = app.row(&app.target(&json!({"session_id": sid}), &Who::default()).ok().unwrap());
        let cmd = row["open"]["value"].as_str().unwrap().to_string();
        let out = std::process::Command::new("python3").arg(format!("{}/openpty.py", std::env::var("CXH_LIVE").unwrap())).arg(cmd).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        eprintln!("{text}");
        assert!(text.contains("alive=True state_idle=True"), "{text}");
    };
    open(sp.clone());

    // The server dies and comes back: the promptless pinned session is revived and takes a turn.
    unsafe { libc::kill(pid_of(&app), libc::SIGKILL) };
    tokio::time::sleep(Duration::from_secs(3)).await;
    let revived = call(&app, "revive_pinned", json!({})).await;
    assert!(revived["revived"].as_array().unwrap().iter().any(|s| *s == sp.as_str()), "{revived}");
    call(&app, "send", json!({"session_id": sp, "text": "Reply with only the word hello."})).await;
    idle(&app, &sp).await;
    open(sp.clone());

    // stop keep parks it, and resume with a prompt wakes it.
    call(&app, "stop", json!({"session_id": sp, "keep": true})).await;
    let st = call(&app, "status", json!({"session_id": sp})).await;
    assert_eq!(st["live"], false);
    assert_eq!(st["kind"], "bg");
    call(&app, "resume", json!({"session_id": sp, "prompt": "Reply with only the word awake."})).await;
    idle(&app, &sp).await;

    // Plan mode: a message does not approve, an explicit `set mode=default` does.
    let b = call(&app, "start", json!({"model": "gpt-5.6-luna", "effort": "low", "name": "live-plan", "brief": false, "permission": "plan",
        "prompt": "Plan, without doing it, how to create a file named hello.txt. Give a short plan of two steps."})).await;
    let sb = b["session_id"].as_str().unwrap().to_string();
    idle(&app, &sb).await;
    call(&app, "send", json!({"session_id": sb, "text": "Change step 2 to say goodbye."})).await;
    idle(&app, &sb).await;
    let s1 = call(&app, "status", json!({"session_id": sb})).await;
    eprintln!("PLAN after a message: mode {} plan_in_tracker {}", s1["mode"], app.server.tracker.get(&app.target(&json!({"session_id": sb}), &Who::default()).ok().unwrap().thread).unwrap().plan.is_some());
    assert_eq!(s1["mode"], "plan", "a message leaves plan mode");
    call(&app, "set", json!({"session_id": sb, "mode": "default"})).await;
    let s2 = call(&app, "status", json!({"session_id": sb})).await;
    assert_eq!(s2["mode"], "default");
    call(&app, "send", json!({"session_id": sb, "text": "Reply with only the word go."})).await;
    idle(&app, &sb).await;
    // The person accepts the plan in the terminal: a second client starts a default-mode turn.
    let c = call(&app, "start", json!({"model": "gpt-5.6-luna", "effort": "low", "name": "live-plan2", "brief": false, "permission": "plan",
        "prompt": "Plan, without doing it, how to create a file named hello.txt. Give a short plan of two steps."})).await;
    let sc = c["session_id"].as_str().unwrap().to_string();
    idle(&app, &sc).await;
    let rec = app.target(&json!({"session_id": sc}), &Who::default()).ok().unwrap();
    let had_plan = app.server.tracker.get(&rec.thread).unwrap().plan.is_some();
    eprintln!("PLAN2 the model wrote a plan item: {had_plan}");
    let second = crate::rpc::Rpc::connect(&app.paths.socket()).await.unwrap();
    let mode = json!({"mode": "default", "settings": {"model": "gpt-5.6-luna", "reasoning_effort": "low", "developer_instructions": null}});
    second.call("turn/start", json!({"threadId": rec.thread, "input": [{"type": "text", "text": "Reply with only the word ok."}], "collaborationMode": mode})).await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    idle(&app, &sc).await;
    let s3 = call(&app, "status", json!({"session_id": sc})).await;
    eprintln!("PLAN2 after the terminal's default turn: mode {} plan taken {}", s3["mode"], app.server.tracker.get(&rec.thread).unwrap().plan.is_none());
    assert_eq!(s3["mode"], "default");
    assert!(app.server.tracker.get(&rec.thread).unwrap().plan.is_none(), "the approval took the plan, if there was one");
    // And a person who puts a thread into plan mode there is believed.
    second.call("turn/start", json!({"threadId": rec.thread, "input": [{"type": "text", "text": "Plan, in one line, how to say hi."}],
        "collaborationMode": {"mode": "plan", "settings": {"model": "gpt-5.6-luna", "reasoning_effort": "low", "developer_instructions": null}}})).await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    idle(&app, &sc).await;
    assert_eq!(call(&app, "status", json!({"session_id": sc})).await["mode"], "plan");
    for s in [&sp, &sb, &sc] {
        call(&app, "stop", json!({"session_id": s})).await;
    }
}

/// A `codex` a person started by hand: its pid is Codex's with no session, its MCP child's is no
/// Codex's (the gateway then walks up to the parent), and neither is ever a plain shell.
#[tokio::test]
#[ignore]
async fn live_hand_started() {
    let paths = Paths::from_env();
    let hub = awm_plugin_sdk::Hub::new(&paths.awm_dir, "altair", "cxh", paths.awm_dir.join("cxh.key"));
    let (app, _e, _v) = App::new(paths, hub).unwrap();
    let pids = std::env::var("CXH_HAND").unwrap();
    let (codex, child) = pids.split_once(',').unwrap();
    for (what, pid) in [("the codex process", codex), ("its MCP child", child)] {
        let r = call(&app, "resolve", json!({"pid": pid})).await;
        eprintln!("HAND {what} pid {pid}: {r}");
        match what {
            "the codex process" => assert!(r["mine"] == true && r["session_id"].is_null(), "{r}"),
            _ => assert_eq!(r["mine"], false, "{r}"),
        }
    }
}
