//! The two tools dsh serves: `dsh` (the harness's lifecycle and model route) and `harness-ds`
//! (harness@1 over the fork's sessions), as one table of specs and one dispatcher.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use awm_harness::contract::{self, args::bool_lenient, args::int_lenient, args::text, find_params, target_params};
use awm_plugin_sdk::{CallOpts, VerbError};
use serde_json::{json, Value};

use crate::fork::ForkError;
use crate::records::Phase;
use crate::sessions::{pid_arg, Sessions, Who, NAME, PLATFORM};
use crate::settings::{Settings, SettingsError};
use crate::supervisor::{listening, Supervisor};

pub const HARNESS_TOOL: &str = "harness-ds";
const FRONT_TIMEOUT: Duration = Duration::from_secs(5);
const REVIVE_TRIES: usize = 5;
/// The wait between two tries of the boot revive.
pub const REVIVE_WAIT: Duration = Duration::from_secs(30);

pub struct App {
    pub sup: Supervisor,
    pub sessions: Arc<Sessions>,
    pub settings: Settings,
    pub awm_dir: PathBuf,
    pub pin: Arc<crate::pin::Pin>,
}

/// One published verb.
pub struct Spec {
    pub tool: &'static str,
    pub verb: &'static str,
    pub description: String,
    pub params: Value,
    pub timeout: Option<u64>,
}

fn p(name: &str, ty: &str) -> Value {
    json!({"name": name, "type": ty, "required": false})
}

fn pd(name: &str, ty: &str, description: &str) -> Value {
    json!({"name": name, "type": ty, "required": false, "description": description})
}

fn target_plus(extra: &[(&str, &str)]) -> Value {
    let mut out = target_params();
    out.extend(extra.iter().map(|(n, t)| p(n, t)));
    Value::Array(out)
}

const DSH: [(&str, &str, Option<u64>); 8] = [
    ("status", "Report the DeepSeek Harness: whether the fork worktree is built and at what version, which revision it is on and whether that revision is what was built, whether the web server is running and at what pid/port, whether it is actually listening, the mesh front's listener and TLS state with the URL to open, and the model route's two halves \u{2014} provider declared, key available \u{2014} named separately.", None),
    ("start", "Start the harness web server on loopback, waiting until it binds. Idempotent.", Some(120)),
    ("stop", "Stop the harness web server, ending live GUI connections. Sessions are persisted, so this loses no conversation. Idempotent. The supervision loop will not respawn it until start is called again.", Some(60)),
    ("restart", "Stop the harness and start it again \u{2014} e.g. to pick up an edited settings.yaml, which is read at startup.", Some(180)),
    ("url", "The mesh URL that opens the harness GUI. Behind awm's edge session, so it is usable only by someone who could log into awm.", None),
    ("model", "The default model of a session made in the harness's own page, which each session's model change also moves. harness-ds default_model sets what a start gets. With no arguments, report the current selection and the route's catalog. Given a model id, select it \u{2014} the harness watches its settings document, so this takes effect without a restart. This exists because the harness's own Settings UI is loopback-only: a browser on the mesh gets an in-memory settings mirror and the Models page reports that settings are unavailable.", Some(60)),
    ("logs", "Tail the harness's stdout/stderr log.", None),
    ("respond", "Answer what a session waits on: allow or reject an approval, or pick the answer to a question. The harness's own page answers the same asks.", Some(30)),
];

pub const CONTRACT_VERBS: [&str; 29] = [
    "platform", "resolve", "find", "status", "list", "send", "interrupt", "start", "stop", "resume", "set", "compact", "models",
    "allowance", "pending", "revive_pinned", "revive_report", "live_session_ids", "mcp", "read", "plan", "plan_answer", "plan_mode", "work",
    "work_output", "work_stop", "take_back", "account", "default_model",
];

/// The optional parts of harness@1 dsh serves.
/// `work_output` is left out: the fork shows a client no output of a background command.
pub const CAPABILITIES: [&str; 17] =
    ["models", "allowance", "shared_process", "pending", "revive_pinned", "revive_report", "live_session_ids", "mcp", "read", "plan", "plan_answer", "plan_mode", "work", "work_stop", "take_back", "account", "default_model"];

/// Every argument `start` honours. reflection refuses any other by name.
pub const START_OPTIONS: [&str; 15] = [
    "project", "scope", "prompt", "system_prompt", "name", "model", "effort", "preset", "permission", "pin", "brief", "started_by", "suggest",
    "replaces", "tags",
];

fn dsh_params(verb: &str) -> Value {
    match verb {
        "model" => json!([
            pd("model", "string", "Model id to select. Omit to report only."),
            pd("declare", "boolean", "Also add the id to the route's catalog. Needed for a model the route does not yet advertise."),
            pd("reasoning", "string", "Reasoning effort to set alongside the model. Omit to keep whatever is already selected."),
        ]),
        "logs" => json!([pd("tail", "number", "Lines to return (default 200).")]),
        "respond" => json!([
            pd("session_id", "string", "The waiting session. Omit for your own."),
            pd("decision", "string", "allow or reject, for an approval."),
            pd("answer", "string", "The label to select, for a question."),
            pd("custom", "string", "Free text for a question that takes one."),
        ]),
        _ => json!([]),
    }
}

fn contract_params(verb: &str) -> Value {
    match verb {
        "platform" => json!([]),
        "resolve" => json!([p("pid", "integer"), p("key", "string")]),
        "find" => Value::Array(find_params()),
        "status" | "interrupt" => target_plus(&[]),
        "stop" => target_plus(&[("keep", "boolean"), ("confirm", "boolean")]),
        "list" => json!([p("project", "string"), p("scope", "string"), p("include_stopped", "boolean")]),
        "send" => target_plus(&[("text", "string"), ("submit", "boolean"), ("confirm", "boolean"), ("followup", "string"), ("delay_ms", "integer")]),
        "start" => Value::Array(
            START_OPTIONS
                .iter()
                .map(|n| p(n, if ["pin", "brief", "suggest"].contains(n) { "boolean" } else if *n == "tags" { "array" } else { "string" }))
                .collect(),
        ),
        "resume" => target_plus(&[("prompt", "string")]),
        "set" => target_plus(&[("model", "string"), ("effort", "string"), ("name", "string"), ("cwd", "string"), ("brief", "string")]),
        "default_model" => json!([
            {"name": "model", "type": "string", "required": true, "description": "An id from `models`."},
            pd("effort", "string", "A level the model takes. Left out, the saved one stays when the model takes it."),
        ]),
        "models" | "allowance" | "account" | "pending" | "revive_pinned" | "revive_report" | "live_session_ids" => json!([]),
        "mcp" => target_plus(&[("action", "string"), ("server", "string")]),
        "read" => json!([
            {"name": "session_id", "type": "string", "required": true, "description": "The session to read, live or stopped."},
            pd("limit", "integer", "Items to return. Default 60, at most 200."),
            pd("before", "string", "A cursor: the items that end there. Excludes `after`."),
            pd("after", "string", "A cursor: the items past it, oldest first. Excludes `before`."),
            pd("wait_s", "integer", "With `after`, wait up to this many seconds (at most 25) for an item, the live text, the state or the queue to change."),
            pd("agent", "string", "The id of a subagent from `work`: read its conversation instead."),
        ]),
        "plan" | "work" => json!([{"name": "session_id", "type": "string", "required": true, "description": "The session."}]),
        "plan_answer" => json!([
            {"name": "session_id", "type": "string", "required": true, "description": "The session."},
            pd("version", "string", "The version of the doc the person read, from `plan`. Required to approve."),
            {"name": "approve", "type": "boolean", "required": true, "description": "Approve the plan, or reject it."},
            pd("reason", "string", "What the agent reads when the plan is rejected. Required then."),
        ]),
        "plan_mode" => json!([
            pd("session_id", "string", "The session. Left out, the caller's own."),
            {"name": "on", "type": "boolean", "required": true, "description": "Enter plan mode, or leave it with nothing approved."},
        ]),
        "work_output" => json!([
            {"name": "session_id", "type": "string", "required": true, "description": "The session."},
            {"name": "id", "type": "string", "required": true, "description": "The id of a background command, from `work`."},
            pd("after", "string", "The `end` of the last answer."),
            pd("wait_s", "integer", "Wait up to this many seconds (at most 25) for new output."),
        ]),
        "work_stop" => json!([
            {"name": "session_id", "type": "string", "required": true, "description": "The session."},
            {"name": "id", "type": "string", "required": true, "description": "The id of the work to stop, from `work`."},
        ]),
        "take_back" => json!([{"name": "session_id", "type": "string", "required": true, "description": "The session."}]),
        "compact" => target_plus(&[("followup", "string"), ("delay_ms", "integer")]),
        _ => unreachable!("{verb} is no contract verb"),
    }
}

/// Seconds a contract verb may run, at least what reflection waits for it. A start can launch the
/// fork and wait out its bind, a stop makes three fork calls, and a revive launches the fork and
/// looks at every pinned session.
pub fn contract_timeout(verb: &str) -> u64 {
    match verb {
        "start" => 1800,
        "revive_pinned" => 600,
        "set" | "stop" => 120,
        "resume" => 90,
        _ => 60,
    }
}

/// Every verb dsh publishes, `dsh` first.
pub fn specs() -> Vec<Spec> {
    let mut out: Vec<Spec> = DSH
        .iter()
        .map(|(verb, description, timeout)| Spec { tool: "dsh", verb, description: description.to_string(), params: dsh_params(verb), timeout: *timeout })
        .collect();
    out.extend(CONTRACT_VERBS.iter().map(|verb| Spec {
        tool: HARNESS_TOOL,
        verb,
        description: match *verb {
            "read" => "Pages a session's conversation from its end, and follows it. Never writes. The cursors are opaque; a cursor that no longer fits answers code stale_cursor.".into(),
            "plan" => "The session's plan doc with its state, and whether plan mode is on.".into(),
            "plan_answer" => "Approve a plan, or reject it with a reason the agent reads. Only the plugin houston may call it.".into(),
            "plan_mode" => "Put a session in plan mode, or take it out with nothing approved. Only the plugin houston may turn it off or name another session.".into(),
            "work" => "The session's todos, its subagents and its background commands. Never writes.".into(),
            "work_output" => "A background command's output. The fork shows a client none, so it answers unsupported.".into(),
            "work_stop" => "Interrupt a continuable subagent. Only the plugin houston may call it. A background command cannot be stopped.".into(),
            "take_back" => "Take a person's waiting messages out of the session's queue, and give their `texts`. An agent's stay. Only the plugin houston may call it.".into(),
            "account" => "Whether OpenRouter takes this node's key, the credit left, the default model, and what the local model's engine does. For a plugin.".into(),
            "default_model" => "Set the model and effort a start gets when it names none. Only the plugin houston may call it.".into(),
            _ => format!("Harness contract verb `{verb}` for DeepSeek harness sessions."),
        },
        params: contract_params(verb),
        timeout: Some(contract_timeout(verb)),
    }));
    out
}

fn verb_error(e: &str) -> VerbError {
    match e.split_once(": ") {
        Some((class, msg)) if !class.contains(' ') => VerbError::new(class, msg),
        _ => VerbError::runtime(e),
    }
}

fn settings_error(e: SettingsError) -> VerbError {
    match e {
        SettingsError::Value(m) => VerbError::value(m),
        SettingsError::Unavailable(m) => VerbError::new("SettingsUnavailable", m),
    }
}

impl App {
    /// The `front` block of `status`, from `auth`. A failure reads as a front not serving.
    pub async fn front(&self) -> Value {
        let opts = CallOpts { timeout: FRONT_TIMEOUT, ..CallOpts::default() };
        let why = match self.sessions.hub.call_with("auth", "front", json!({"service": "dsh"}), &opts).await {
            Ok(v @ Value::Object(_)) if v.get("ok") != Some(&Value::Bool(false)) => return v,
            Ok(v) => v.get("error").and_then(Value::as_str).unwrap_or("no front block").to_string(),
            Err(e) => e.to_string(),
        };
        json!({"listener_port": null, "upstream": null, "tls": false, "san": null, "serving": false,
               "error": format!("auth did not answer: {why}"), "url": null})
    }

    async fn model(&self, args: &Value) -> Result<Value, VerbError> {
        let model = text(args.get("model"));
        let declare = bool_lenient(args.get("declare"), false);
        let reasoning = text(args.get("reasoning"));
        let file = self.settings.file.clone();
        let lock_timeout = self.settings.lock_timeout;
        let provider = model.as_deref().and_then(|m| self.sessions.catalogue.provider_of(m)).unwrap_or(crate::settings::PROVIDER_ID);
        tokio::task::spawn_blocking(move || {
            let s = Settings { file, lock_timeout };
            match model {
                None => {
                    let doc = s.read()?;
                    Ok(json!({"selection": crate::settings::selection(&doc), "models": crate::settings::declared_models(&doc),
                              "settings": s.file}))
                }
                Some(m) => s.set_default_model(&m, provider, declare, reasoning.as_deref()),
            }
        })
        .await
        .map_err(|e| VerbError::runtime(e.to_string()))?
        .map_err(settings_error)
    }

    /// A `start` or `restart` answer; a harness that started gets its session stream opened.
    fn started(&self, res: Result<Value, String>) -> Result<Value, VerbError> {
        if res.is_ok() {
            self.sessions.lifecycle.kick();
        }
        res.map_err(|e| verb_error(&e))
    }

    /// Run one verb.
    pub async fn handle(self: &Arc<Self>, tool: &str, verb: &str, args: &Value, who: &Who) -> Result<Value, VerbError> {
        if tool == HARNESS_TOOL {
            return Ok(match self.contract(verb, args, who).await {
                Ok(v) => v,
                Err(e) => contract::refusal(e.0),
            });
        }
        match verb {
            "status" => Ok(json!({"harness": self.sup.snapshot().await, "front": self.front().await,
                                  "pin": {"port": crate::pin::PORT, "answered": self.pin.answered()}})),
            "start" => self.started(self.sup.start().await),
            "stop" => Ok(self.sup.stop().await),
            "restart" => self.started(self.sup.restart().await),
            "url" => Ok(json!({"url": self.front().await["url"], "note": "requires an awm session"})),
            "model" => self.model(args).await,
            "logs" => {
                let tail = match int_lenient(args.get("tail"), 200) {
                    0 => 200,
                    t => t.max(0) as usize,
                };
                Ok(json!({"tail": tail, "log": self.sup.logs(tail)}))
            }
            "respond" => {
                let row = self.sessions.target(args, who).await.map_err(|e| VerbError::value(e.0))?;
                self.sessions.respond(&row, args).await.map_err(|e| VerbError::runtime(e.0))
            }
            other => Err(VerbError::value(format!("dsh has no verb {other}"))),
        }
    }

    /// The harness up for a start, launched when it is not. A session start is the one thing
    /// that launches it, so a local model holds no GPU while nobody asked for one.
    async fn ensure_fork(&self) -> Result<(), ForkError> {
        if listening(self.sessions.fork.port).await {
            return Ok(());
        }
        self.sup.start().await.map_err(ForkError)?;
        self.sessions.lifecycle.kick();
        match listening(self.sessions.fork.port).await {
            true => Ok(()),
            false => Err(ForkError(format!("the DeepSeek harness did not come up: {}", self.sup.snapshot().await["error"]))),
        }
    }

    /// `rows` with how a person opens each one.
    async fn with_open(&self, mut rows: Vec<Value>) -> Vec<Value> {
        if let Some(url) = self.front().await["url"].as_str().map(str::to_string) {
            for row in &mut rows {
                row["open"] = json!({"kind": "url", "value": url});
            }
        }
        rows
    }

    async fn contract(self: &Arc<Self>, verb: &str, args: &Value, who: &Who) -> Result<Value, ForkError> {
        let s = &self.sessions;
        let fork_pid = self.sup.pid().await;
        match verb {
            "platform" => Ok(contract::platform(PLATFORM, NAME, &CAPABILITIES, &START_OPTIONS)),
            "resolve" => Ok(s.resolve(pid_arg(args.get("pid")), text(args.get("key")).as_deref(), fork_pid).await),
            "find" => Ok(json!({"ok": true, "sessions": s.named(&text(args.get("name")).unwrap_or_default()).await?})),
            "status" => match s.target(args, who).await {
                Ok(row) => Ok(with_ok(self.with_open(vec![row]).await.remove(0))),
                Err(_) if !listening(s.fork.port).await => {
                    let asked = text(args.get("session_id")).or_else(|| who.session.clone());
                    let held = s.held_rows().into_iter().find(|r| asked.as_deref() == r["session_id"].as_str());
                    Ok(match held {
                        Some(row) => with_ok(row),
                        None => json!({"ok": false, "error": "no DeepSeek harness session matches that id", "unknown_ref": asked}),
                    })
                }
                Err(e) => Ok(json!({"ok": false, "error": e.0, "unknown_ref": text(args.get("session_id"))})),
            },
            "list" => {
                let rows = match s.rows().await {
                    Ok(rows) => rows,
                    Err(_) if !listening(s.fork.port).await => s.held_rows(),
                    Err(e) => return Err(e),
                };
                let stopped = bool_lenient(args.get("include_stopped"), false);
                let wanted = |row: &Value, k: &str| text(args.get(k)).is_none_or(|v| row.get(k).and_then(Value::as_str) == Some(v.as_str()));
                let rows = rows.into_iter().filter(|r| (stopped || r["live"] == true) && wanted(r, "project") && wanted(r, "scope")).collect();
                Ok(json!({"ok": true, "sessions": self.with_open(rows).await}))
            }
            "send" => {
                let Some(body) = args.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string) else {
                    return Ok(contract::refusal("send needs text"));
                };
                s.send(&s.target(args, who).await?, &body, text(args.get("followup")).as_deref()).await
            }
            "interrupt" => s.interrupt(&s.target(args, who).await?).await,
            "start" => {
                self.ensure_fork().await?;
                let mut out = s.start(args, who).await?;
                if out["ok"] == true {
                    if let Some(url) = self.front().await["url"].as_str() {
                        out["open"] = json!({"kind": "url", "value": url});
                    }
                }
                Ok(out)
            }
            "stop" => {
                let row = s.target(args, who).await?;
                s.stop(&row, bool_lenient(args.get("keep"), false), bool_lenient(args.get("confirm"), false), who).await
            }
            "resume" => {
                self.ensure_fork().await?;
                s.resume(&s.target(args, who).await?, args.get("prompt").and_then(Value::as_str)).await
            }
            "set" => s.set(&s.target(args, who).await?, args).await,
            "compact" => {
                let row = s.target(args, who).await?;
                s.compact(&row, args.get("followup").and_then(Value::as_str), who).await
            }
            "models" => Ok(json!({"ok": true, "models": s.catalogue.models(s.paths.openrouter_key()).await})),
            "allowance" => Ok(json!({"ok": true, "allowance": s.catalogue.allowance(s.paths.openrouter_key()).await})),
            "account" => Ok(s.catalogue.account(s.paths.openrouter_key()).await),
            "default_model" => {
                let Some(model) = text(args.get("model")) else { return Ok(contract::refusal("default_model needs a model")) };
                Ok(match s.catalogue.set_default_model(&model, text(args.get("effort")).as_deref()) {
                    Ok(now) => json!({"ok": true, "default_model": now.model, "default_effort": now.effort}),
                    Err(why) => contract::refusal(why),
                })
            }
            "pending" => Ok(s.pending()),
            "live_session_ids" => s.live_session_ids().await,
            "mcp" => Ok(s.mcp(args, fork_pid)),
            "read" => s.read(args, who).await,
            "plan" => s.plan(args, who).await,
            "plan_answer" => s.plan_answer(args, who).await,
            "plan_mode" => s.plan_mode(args, who).await,
            "work" => s.work(args, who).await,
            "work_output" => Ok(Sessions::work_output()),
            "work_stop" => s.work_stop(args, who).await,
            "take_back" => s.take_back(args, who).await,
            "revive_pinned" => Ok(self.revive().await),
            "revive_report" => Ok(self.revive_report()),
            other => Ok(contract::refusal(format!("harness-ds has no verb {other}"))),
        }
    }

    fn pinned(&self) -> Vec<String> {
        self.sessions.records.all().into_iter().filter(|r| r.pinned && !r.phase.is_some_and(Phase::stopped)).map(|r| r.session_id).collect()
    }

    /// Check that the fork holds each pinned session. With none pinned the fork is not started.
    /// The fork keeps its sessions on disk, so there is no process to resume.
    pub async fn revive(self: &Arc<Self>) -> Value {
        let pinned = self.pinned();
        if pinned.is_empty() {
            return json!({"ok": true, "revived": [], "failed": []});
        }
        if let Err(e) = self.ensure_fork().await {
            return json!({"ok": false, "error": e.0, "revived": [], "failed": pinned});
        }
        let rows = self.sessions.rows().await.unwrap_or_default();
        let (found, failed): (Vec<_>, Vec<_>) = pinned.into_iter().partition(|id| rows.iter().any(|r| r["session_id"] == id.as_str() && r["live"] == true));
        json!({"ok": failed.is_empty(), "revived": found, "failed": failed})
    }

    /// Whenever the plugin starts, revive the pinned sessions: the fork dies with the plugin as
    /// well as with the machine. It tries up to `REVIVE_TRIES` times `wait` apart. With nothing
    /// pinned it runs only to give this boot its first report. The report goes on record after the
    /// last try, with its failures, so the gateway's boot standby reads an answer and does not
    /// wait out its limit.
    pub async fn revive_at_start(self: &Arc<Self>, wait: Duration) {
        let Some(boot) = awm_plugin_sdk::procfs::boot_id() else { return };
        if self.revive_report()["this_boot"] == true && self.pinned().is_empty() {
            return;
        }
        let mut report = Value::Null;
        for try_no in 0..REVIVE_TRIES {
            report = self.revive().await;
            if report["ok"] == true {
                break;
            }
            if try_no + 1 < REVIVE_TRIES {
                tokio::time::sleep(wait).await;
            }
        }
        tracing::info!("dsh: at start, revived {}, failed {}", report["revived"], report["failed"]);
        if let Err(e) = std::fs::write(self.sup.paths.revive_file(), json!({"boot": boot, "report": report}).to_string()) {
            tracing::warn!("dsh: could not record the boot revive: {e}");
        }
    }

    pub fn revive_report(&self) -> Value {
        let boot = awm_plugin_sdk::procfs::boot_id().unwrap_or_default();
        match std::fs::read_to_string(self.sup.paths.revive_file()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            Some(rec) => json!({"ok": true, "report": rec["report"], "boot": rec["boot"], "this_boot": rec["boot"] == boot.as_str()}),
            None => json!({"ok": true, "report": null, "boot": null, "this_boot": false}),
        }
    }
}

fn with_ok(row: Value) -> Value {
    let mut out = serde_json::Map::from_iter([("ok".to_string(), json!(true))]);
    if let Value::Object(m) = row {
        out.extend(m);
    }
    Value::Object(out)
}

