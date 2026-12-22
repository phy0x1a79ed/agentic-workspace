//! A test service that serves the mesh through `awm-plugin-sdk`, as a Rust core plugin does.
//!
//! It publishes, under the tool `FAKE_TOOL` (default: the service name):
//! `echo(text)`, `add(a, b)`, `whoami()` (returns the caller, the calling plugin, the caller
//! arguments and the token's identity), `run_job(job)` (reports a background run), and
//! `call_needed(verb, args)` (calls the first `[[calls]]` tool of its own `awm-plugin.toml`, in
//! `AWM_PLUGIN_DIR` else the working directory, over the mesh). As a fake harness plugin it also answers
//! `caller_of_token(token)` from the JSON map in `FAKE_TOKENS`, and `scoped(project?, scope?)`
//! returns the args it got. `env(name)` returns one variable of its environment.
//! As a fake reflection it answers `session_of(pid?, key?)` from the JSON map in the file at
//! `FAKE_SESSIONS_FILE`, read on each call: the row `pid:key`, else `pid`, else `key`. As a fake approver, `approval_request` writes its
//! request to the file at `FAKE_APPROVAL_FILE`, and `approval_get` and `approval_wait` answer
//! that file. As a fake channel, `deliver` appends its arguments to `FAKE_DELIVERED_FILE`.
//! `emit(topic, payload)` publishes one payload. It serves the direct session kind `echo`:
//! its bridge sends `{"init": <init>, "identity": <its token's identity>}` first, then echoes
//! each message. With `FAKE_MOUNT` set
//! it registers an HTTP mount that answers `mount <method> <path>`. With `FAKE_SUBSCRIBE` set to
//! `<service>/<topic>` it subscribes once ready, and `heard()` answers
//! `{"subscribed": bool, "payloads": [...]}`. As a fake machines backend it answers `list` with
//! the machines in the JSON list `FAKE_MACHINES`, and `start` and `stop` as the machines contract
//! says: a guarded machine refuses without `confirm`. As a fake reflection it starts a session
//! with `start_other`, and as a fake harness `revive_report` reports this boot. As a fake
//! telemetry, dvc or reflection, each verb of [`ECHOED`] answers its verb and arguments, `jobs`
//! lists two jobs, and `runs` answers one run holding its arguments.

use std::sync::{Arc, Mutex};

use awm_plugin_sdk::axum::{http::Method, http::Uri, Router};
use awm_plugin_sdk::{Call, Service, Session, VerbError, WsMsg};
use serde_json::{json, Value};

type Reply = Result<Value, VerbError>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let svc = Service::from_env()?;
    let tool = std::env::var("FAKE_TOOL").unwrap_or_else(|_| svc.context().env().service.clone());
    let tokens: Value = std::env::var("FAKE_TOKENS").ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let t = tool.as_str();
    // `None` until the subscription opens.
    let heard: Arc<Mutex<Option<Vec<Value>>>> = Arc::default();
    let subscribe = std::env::var("FAKE_SUBSCRIBE").ok().and_then(|s| s.split_once('/').map(|(a, b)| (a.to_string(), b.to_string())));
    let hub = svc.context().hub().clone();
    let heard_verb = heard.clone();
    let mut svc = svc
        .verb(t, "echo", "Return the text.", json!([{"name": "text", "type": "string", "required": true}]), |c: Call| async move {
            Reply::Ok(c.args["text"].clone())
        })
        .verb(t, "add", "Add two numbers.", json!([{"name": "a", "type": "number", "required": true}, {"name": "b", "type": "number", "required": true}]),
            |c: Call| async move {
                match (c.args["a"].as_f64(), c.args["b"].as_f64()) {
                    (Some(a), Some(b)) => Ok(json!(a + b)),
                    _ => Err(VerbError::value("add needs numbers a and b")),
                }
            })
        .verb(t, "whoami", "The caller as the mesh stamped it.", json!([]), |c: Call| async move {
            let a = &c.args;
            Reply::Ok(json!({"caller": c.caller, "plugin": c.plugin, "trust": a["_caller_trust"], "scope": a["_caller_scope"],
                "caller_plugin": a["_caller_plugin"], "identity": c.identity}))
        })
        // A hook-only verb: off the MCP surface, on the CLI and HTTP.
        .verb(t, "run_job", "Report one background run.", json!([{"name": "job", "type": "string", "required": true}]), |c: Call| async move {
            c.ctx.usage(c.str_arg("job").unwrap_or_default(), true, 5);
            Reply::Ok(json!("ran"))
        })
        .hidden()
        .verb(t, "call_needed", "Call the first needed tool.", json!([{"name": "verb", "required": true}, {"name": "args", "type": "object"}]), call_needed)
        .verb(t, "caller_of_token", "The isolated session that holds a caller token.", json!([{"name": "token", "required": true}]), move |c: Call| {
            let rec = c.str_arg("token").and_then(|t| tokens.get(t)).and_then(Value::as_object).cloned();
            async move {
                Reply::Ok(match rec {
                    Some(mut answer) => {
                        answer.insert("ok".into(), json!(true));
                        answer.insert("known".into(), json!(true));
                        Value::Object(answer)
                    }
                    None => json!({"ok": true, "known": false}),
                })
            }
        })
        .verb(t, "scoped", "Return the args as received.", json!([{"name": "project"}, {"name": "scope"}]), |c: Call| async move { Reply::Ok(c.args) })
        .verb(t, "env", "One variable of the service's environment, or null.", json!([{"name": "name", "required": true}]), |c: Call| async move {
            Reply::Ok(c.str_arg("name").and_then(|n| std::env::var(n).ok()).map(Value::from).unwrap_or(Value::Null))
        })
        .verb(t, "session_of", "The session that owns a pid.", json!([{"name": "pid", "type": "integer"}, {"name": "key"}]), |c: Call| async move {
            let pid = c.args.get("pid").map(Value::to_string);
            let key = c.str_arg("key").map(str::to_string);
            let rows = [pid.as_ref().zip(key.as_ref()).map(|(p, k)| format!("{p}:{k}")), pid, key];
            Reply::Ok(
                std::env::var("FAKE_SESSIONS_FILE")
                    .ok()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                    .and_then(|m| rows.into_iter().flatten().find_map(|r| m.get(r).cloned()))
                    .unwrap_or_else(|| json!({"ok": true, "known": false, "mode": null})),
            )
        })
        .verb(t, "approval_request", "Record an approval request.",
            json!([{"name": "type", "required": true}, {"name": "node"}, {"name": "reason"}, {"name": "payload", "type": "object"}]),
            |c: Call| async move {
                let a = &c.args;
                let asked = json!({"request_id": "qfake", "status": "pending", "type": a["type"], "node": a["node"], "payload": a["payload"]});
                let file = std::env::var("FAKE_APPROVAL_FILE").map_err(|e| VerbError::value(e.to_string()))?;
                std::fs::write(file, asked.to_string()).map_err(|e| VerbError::value(e.to_string()))?;
                Reply::Ok(json!({"request_id": "qfake", "task_id": "t1"}))
            })
        .verb(t, "approval_get", "The recorded approval.", json!([{"name": "request_id", "required": true}]), |_c: Call| async move {
            let file = std::env::var("FAKE_APPROVAL_FILE").map_err(|e| VerbError::value(e.to_string()))?;
            let text = std::fs::read_to_string(file).map_err(|e| VerbError::value(e.to_string()))?;
            serde_json::from_str::<Value>(&text).map_err(|e| VerbError::value(e.to_string()))
        })
        .verb(t, "approval_wait", "The recorded approval, a second later while it is pending.", json!([{"name": "request_id", "required": true}, {"name": "wait_s", "type": "number"}]), |_c: Call| async move {
            let file = std::env::var("FAKE_APPROVAL_FILE").map_err(|e| VerbError::value(e.to_string()))?;
            let read = || std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or_default();
            if read()["status"] == "pending" {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            Reply::Ok(read())
        })
        .verb(t, "deliver", "Append the line to FAKE_DELIVERED_FILE.", json!([{"name": "to", "required": true}, {"name": "node"}, {"name": "text", "required": true}, {"name": "from", "type": "object"}]), |c: Call| async move {
            let file = std::env::var("FAKE_DELIVERED_FILE").map_err(|e| VerbError::value(e.to_string()))?;
            let mut lines = std::fs::read_to_string(&file).unwrap_or_default();
            lines.push_str(&format!("{}\n", c.args));
            std::fs::write(&file, lines).map_err(|e| VerbError::value(e.to_string()))?;
            Reply::Ok(json!({"delivered": true}))
        })
        .verb(t, "emit", "Emit one payload on a topic.", json!([{"name": "topic", "required": true}, {"name": "payload"}]), |c: Call| async move {
            c.ctx.emit(c.str_arg("topic").unwrap_or_default(), &c.args["payload"]);
            Reply::Ok(json!("emitted"))
        })
        .verb(t, "heard", "What the FAKE_SUBSCRIBE subscription received.", json!([]), move |_c: Call| {
            let got = heard_verb.lock().unwrap().clone();
            async move { Reply::Ok(json!({"subscribed": got.is_some(), "payloads": got.unwrap_or_default()})) }
        })
        .verb(t, "list", "The FAKE_MACHINES machines.", json!([]), |_c: Call| async move { Reply::Ok(json!({"machines": fake_machines()})) })
        .verb(t, "start", "Start a fake machine.", json!([{"name": "name", "required": true}, {"name": "confirm", "type": "boolean"}]), |c: Call| async move { machine("start", &c.args) })
        .verb(t, "stop", "Stop a fake machine.", json!([{"name": "name", "required": true}, {"name": "confirm", "type": "boolean"}]), |c: Call| async move { machine("stop", &c.args) })
        .verb(t, "jobs", "Two fake backup jobs.", json!([]), |_c: Call| async move {
            Reply::Ok(json!({"jobs": [{"name": "cache_sync"}, {"name": "workspace_backup"}]}))
        })
        .verb(t, "runs", "One fake run that holds the arguments.", json!([{"name": "job"}, {"name": "limit", "type": "integer"}]), |c: Call| async move {
            Reply::Ok(json!({"runs": [c.args]}))
        })
        .verb(t, "start_other", "Start a fake standby session.", json!(["project", "scope", "name", "remote_control", "brief", "started_by", "model", "effort", "prompt"].map(|n| json!({"name": n}))),
            |c: Call| async move { Reply::Ok(json!({"session_id": "cc-standby", "link": "https://rc/standby", "args": c.args})) })
        .verb(t, "revive_report", "This boot's fake revive report.", json!([]), |_c: Call| async move {
            Reply::Ok(json!({"this_boot": true, "report": {"revived": ["c20d4fcd"]}}))
        })
        .session("echo", echo_session);
    for &(verb, params) in ECHOED {
        let params: Value = serde_json::from_str(params).expect("ECHOED params");
        svc = svc.verb(t, verb, "Answer the verb and its arguments.", params, move |c: Call| async move { Reply::Ok(json!({"verb": verb, "args": c.args})) });
    }
    if let Some((service, topic)) = subscribe {
        svc = svc.on_ready(async move {
            loop {
                match hub.subscribe(&service, &topic, None).await {
                    Ok(mut sub) => {
                        heard.lock().unwrap().get_or_insert_with(Vec::new);
                        while let Some(payload) = sub.next().await {
                            heard.lock().unwrap().get_or_insert_with(Vec::new).push(payload);
                        }
                    }
                    Err(e) => eprintln!("subscribe {service}/{topic}: {e}"),
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        });
    }
    if std::env::var_os("FAKE_MOUNT").is_some() {
        svc = svc.mount(Router::new().fallback(|method: Method, uri: Uri| async move {
            format!("mount {method} {}", uri.path_and_query().map(|p| p.as_str()).unwrap_or("?"))
        }));
    }
    svc.run().await
}

async fn echo_session(session: Session) -> anyhow::Result<()> {
    let mut bridge = session.open_bridge().await?;
    bridge.send_json(&json!({"init": session.init, "identity": session.identity})).await?;
    while let Some(msg) = bridge.recv().await {
        if matches!(msg, WsMsg::Close(_)) || bridge.send(msg).await.is_err() {
            break;
        }
    }
    Ok(())
}

/// Calls the tool of the first `[[calls]]` and answers the callee's reply as it came, error or not.
async fn call_needed(c: Call) -> Reply {
    let dir = c.ctx.env().plugin_dir.clone().unwrap_or_default();
    let text = std::fs::read_to_string(dir.join("awm-plugin.toml")).map_err(|e| VerbError::value(format!("awm-plugin.toml: {e}")))?;
    let manifest: toml::Value = toml::from_str(&text).map_err(|e| VerbError::value(e.to_string()))?;
    let tool = manifest
        .get("calls")
        .and_then(|t| t.get(0))
        .and_then(|t| t.get("tool"))
        .and_then(|n| n.as_str())
        .ok_or_else(|| VerbError::value("the manifest calls no tool"))?
        .to_string();
    let verb = c.str_arg("verb").unwrap_or_default();
    Ok(match c.hub().call(&tool, verb, c.args.get("args").cloned().unwrap_or(json!({})), None).await {
        Ok(result) => json!({"ok": true, "result": result}),
        Err(e) => e.body().cloned().unwrap_or_else(|| json!({"ok": false, "error": e.to_string()})),
    })
}

/// The verbs that answer their name and arguments, each with its params: telemetry's and dvc's.
const ECHOED: &[(&str, &str)] = &[
    ("nodes", r#"[{"name": "node"}]"#),
    ("metrics", r#"[{"name": "node"}, {"name": "after", "type": "number"}, {"name": "wait_s", "type": "number"}]"#),
    ("run", r#"[{"name": "job", "required": true}, {"name": "force", "type": "boolean"}, {"name": "dry_run", "type": "boolean"}]"#),
    ("schedule", r#"[{"name": "job", "required": true}, {"name": "cron"}, {"name": "enabled", "type": "boolean"}]"#),
    ("gc", r#"[{"name": "projects", "type": "array", "required": true}, {"name": "exclude", "type": "array"}, {"name": "accept_missing", "type": "array"}, {"name": "dry_run", "type": "boolean"}, {"name": "keep"}]"#),
    ("coverage", r#"[{"name": "all", "type": "boolean"}]"#),
    ("sync", r#"[{"name": "dry_run", "type": "boolean"}, {"name": "force", "type": "boolean"}]"#),
    ("task", r#"[{"name": "task_id", "required": true}, {"name": "wait", "type": "integer"}]"#),
    ("message", r#"[{"name": "to", "type": "object"}, {"name": "text"}]"#),
];

fn fake_machines() -> Vec<Value> {
    std::env::var("FAKE_MACHINES").ok().and_then(|m| serde_json::from_str(&m).ok()).unwrap_or_default()
}

fn machine(verb: &str, args: &Value) -> Reply {
    let name = args["name"].as_str().unwrap_or_default();
    let Some(m) = fake_machines().into_iter().find(|m| m["name"] == name) else { return Err(VerbError::value(format!("no machine {name:?}"))) };
    if m["guard"] == true && args["confirm"] != true {
        return Err(VerbError::value(format!("{name} is guarded: ask Tony, then {verb} it again with confirm=true")));
    }
    Ok(json!({"name": name, "state": if verb == "start" { "up" } else { "down" }}))
}
