//! The verbs that act on a session that exists: load, send, interrupt, stop, resume, set, compact
//! and the tools reload.

use std::sync::Arc;
use std::time::Duration;

use awm_harness::contract::args::bool_lenient;
use awm_harness::contract::{self, HarnessEvent, Kind};
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;

use crate::app::{now_ms, text, App, Done, Fail, Who};
use crate::read::from_person;
use crate::rpc::{Notice, Rpc};
use crate::store::{Phase, Record};
use crate::threads::{Queued, Status};
use crate::work::only_houston;

/// How long a compaction and the turns before it may take before the follow-up is given up.
pub const COMPACT_WAIT: Duration = Duration::from_secs(1800);
pub const OWN_STOP_DELAY: Duration = Duration::from_secs(2);

/// `"..."` as a TOML key.
fn quoted_key(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

impl App {
    /// The per-thread configuration that gives a session its own key in its tools and its shell.
    /// A shell has no tty, so no text reaches a running command past the shell hooks.
    pub fn thread_config(&self, rec: &Record) -> Value {
        let key = self.store.key_of(&rec.launch);
        json!({
            "mcp_servers": {"awm": {
                "command": self.paths.awm_bin, "args": ["mcp"],
                "env": {"AWM_WORKSPACE": self.paths.workspace, "AWM_SESSION_KEY": key},
            }},
            "shell_environment_policy": {"inherit": "all", "set": {"AWM_SESSION_KEY": key}},
            "tools": {"update_plan": {"enabled": true}},
            "features": {"unified_exec_tty": false},
        })
    }

    /// Mark a folder trusted, so a terminal that opens a session in it does not stop to ask.
    pub async fn trust_cwd(&self, rpc: &Rpc, cwd: &str) {
        let edit = json!({"keyPath": format!("projects.{}.trust_level", quoted_key(cwd)), "value": "trusted", "mergeStrategy": "replace"});
        if let Err(e) = rpc.call("config/batchWrite", json!({"edits": [edit]})).await {
            tracing::warn!("cxh: could not trust {cwd}: {e}");
        }
    }

    /// Hold a subscription to the session's thread, resuming it with its key and instructions again.
    /// A thread the server still has loaded is no use here when this connection is not subscribed to
    /// it, because Codex unloads it a minute after its last subscriber leaves.
    pub async fn ensure_loaded(&self, rpc: &Rpc, rec: &Record) -> Done<()> {
        if self.live(rec).subscribed && rec.phase != Phase::Retired {
            return Ok(());
        }
        if rec.phase == Phase::Retired {
            // A session retired while the server was down was never archived, so this may fail; the resume decides.
            if let Err(e) = rpc.call("thread/unarchive", json!({"threadId": rec.thread})).await {
                tracing::debug!("cxh: unarchive of {} said: {e}", rec.thread);
            }
        }
        let mut ask = json!({
            "threadId": rec.thread, "excludeTurns": true, "config": self.thread_config(rec),
            "approvalPolicy": "never", "sandbox": "danger-full-access",
        });
        ask["developerInstructions"] = json!(self.instructions(rec));
        let got = rpc.call("thread/resume", ask).await.map_err(|e| Fail::refused(format!("cannot bring the session back: {e}")))?;
        self.server.tracker.attached(&rec.thread, &got["thread"]["status"]);
        self.recall_queue(rpc, &rec.thread).await;
        self.store.update(&rec.thread, |r| r.phase = Phase::Live);
        Ok(())
    }

    /// Stop the turn a session is running, so a thread that is cut off does not go on working.
    async fn interrupt_turn(&self, rpc: &Rpc, rec: &Record) {
        if let Some(turn) = self.live(rec).turn {
            if let Err(e) = rpc.call("turn/interrupt", json!({"threadId": rec.thread, "turnId": turn})).await {
                tracing::info!("cxh: interrupt of {} said: {e}", rec.thread);
            }
        }
    }

    /// The collaboration mode every turn carries, from the record: a session in plan mode stays there
    /// whatever is sent, and one that left it says so.
    pub fn collaboration(rec: &Record) -> Value {
        let mode = if rec.plan_mode { "plan" } else { "default" };
        json!({"mode": mode, "settings": {"model": rec.model, "reasoning_effort": rec.effort, "developer_instructions": null}})
    }

    /// A settings update from the server, whoever made it, is the record's new truth.
    pub fn settings_changed(&self, thread: &str, model: Option<String>, effort: Option<String>, cwd: Option<String>, mode: Option<String>) {
        let Some(rec) = self.store.get(thread) else { return };
        match (rec.plan_mode, mode.as_deref()) {
            // The person accepted the plan in a terminal.
            (true, Some("default")) => self.end_plan(thread, rec.plan_proposed),
            (false, Some("plan")) => self.begin_plan(thread),
            _ => {}
        }
        self.store.update(thread, |r| r.take(model.as_deref(), effort.as_deref(), cwd.as_deref()));
    }

    /// Type `body` into the session: a turn when it is idle, the server's queue when it is busy.
    pub async fn send_text(&self, rec: &Record, body: &str) -> Done {
        let rec = &self.store.get(&rec.thread).unwrap_or_else(|| rec.clone());
        if rec.phase == Phase::Retired {
            return Err(Fail::refused("that session was retired; resume it first"));
        }
        let rpc = self.rpc().await?;
        self.ensure_loaded(&rpc, rec).await?;
        let live = self.live(rec);
        let input = json!([{"type": "text", "text": body}]);
        if live.status == Status::Active || !live.queued.is_empty() {
            self.enqueue(&rpc, &rec.thread, body, input).await?;
            if live.status != Status::Active {
                self.release_queue(&rpc, &rec.thread).await;
            }
            return Ok(json!({"ok": true, "submitted": true, "confirmed": "enqueued", "text": body}));
        }
        let ask = json!({"threadId": rec.thread, "input": input, "collaborationMode": Self::collaboration(rec)});
        rpc.call("turn/start", ask).await?;
        Ok(json!({"ok": true, "submitted": true, "confirmed": "started", "text": body}))
    }

    /// Put a message into the server's queue, which starts one turn per entry if no step ends first. A person's
    /// message joins the person's message that waits last, so that all of them go in together.
    async fn enqueue(&self, rpc: &Rpc, thread: &str, body: &str, input: Value) -> Done<()> {
        let _one = self.queue_lock.lock().await;
        let queued = self.server.tracker.get(thread).unwrap_or_default().queued;
        let text = body.to_string();
        if let Some(last) = queued.last().filter(|q| !q.steered && from_person(&q.text) && from_person(body)) {
            let parts: Vec<&str> = queued.iter().filter(|q| q.entry == last.entry).map(|q| q.text.as_str()).chain([body]).collect();
            let joined = json!([{"type": "text", "text": parts.join("\n\n")}]);
            match rpc.call("thread/queue/update", json!({"threadId": thread, "queuedSubmissionId": last.entry, "input": joined})).await {
                Ok(_) => {
                    self.server.tracker.enqueued(thread, Queued { text, at: now_ms(), ..last.clone() });
                    return Ok(());
                }
                // Its turn started meanwhile.
                Err(e) => tracing::info!("cxh: a message of {thread} waits on its own: {e}"),
            }
        }
        let client_id = uuid::Uuid::new_v4().to_string();
        let added = rpc.call("thread/queue/add", json!({"threadId": thread, "clientUserMessageId": client_id, "input": input})).await?;
        let entry = added["queuedSubmission"]["id"].as_str().unwrap_or_default().to_string();
        self.server.tracker.enqueued(thread, Queued { entry, client_id, text, at: now_ms(), steered: false });
        Ok(())
    }

    /// Take the server's queue as the truth: this plugin forgets what waits when it restarts.
    async fn recall_queue(&self, rpc: &Rpc, thread: &str) {
        let _one = self.queue_lock.lock().await;
        let listed = match rpc.call("thread/queue/list", json!({"threadId": thread})).await {
            Ok(listed) => listed,
            Err(e) => return tracing::warn!("cxh: what waits for {thread} is unknown: {e}"),
        };
        let field = |e: &Value, k: &str| e[k].as_str().unwrap_or_default().to_string();
        let waiting = listed["data"].as_array().into_iter().flatten().map(|e| {
            let texts: Vec<&str> = e["input"].as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect();
            // The entry's id is a UUIDv7, which holds the time it was made.
            let at = uuid::Uuid::parse_str(&field(e, "id")).ok().and_then(|id| id.get_timestamp()).map_or_else(now_ms, |t| {
                let (secs, nanos) = t.to_unix();
                secs as i64 * 1000 + i64::from(nanos) / 1_000_000
            });
            Queued { entry: field(e, "id"), client_id: field(e, "clientUserMessageId"), text: texts.join("\n\n"), at, steered: false }
        });
        self.server.tracker.recalled(thread, waiting.collect());
    }

    /// Hand the messages that wait to the running turn, which reads them before its next model request.
    pub async fn steer_waiting(&self, thread: &str, turn: &str) {
        let Some(rpc) = self.server.peek().await else { return };
        let _one = self.queue_lock.lock().await;
        let queued = self.server.tracker.get(thread).unwrap_or_default().queued;
        for entry in queued.chunk_by(|a, b| a.entry == b.entry).filter(|e| !e[0].steered) {
            let text = entry.iter().map(|q| q.text.as_str()).collect::<Vec<_>>().join("\n\n");
            let mark = |steered| self.server.tracker.change(thread, |l| l.queued.iter_mut().filter(|q| q.entry == entry[0].entry).for_each(|q| q.steered = steered));
            // The message can show before the answer to the call.
            mark(true);
            let ask = json!({"threadId": thread, "expectedTurnId": turn, "clientUserMessageId": entry[0].client_id, "input": [{"type": "text", "text": text}]});
            if let Err(e) = rpc.call("turn/steer", ask).await {
                tracing::info!("cxh: a message of {thread} waits for the next turn: {e}");
                mark(false);
                return;
            }
        }
    }

    /// Take the queued copy of a message that was steered in out of the server's queue.
    pub async fn drop_copy(&self, thread: &str, entry: &str) {
        let Some(rpc) = self.server.peek().await else { return };
        if let Err(e) = rpc.call("thread/queue/delete", json!({"threadId": thread, "queuedSubmissionId": entry})).await {
            tracing::warn!("cxh: a message of {thread} may go in twice: {e}");
        }
    }

    pub async fn send(self: &Arc<Self>, args: &Value, who: &Who) -> Done {
        let rec = self.target(args, who)?;
        let Some(body) = args.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()) else { return Err(Fail::refused("send needs text")) };
        let followup = text(args, "followup").map(str::to_string);
        if !bool_lenient(args.get("submit"), true) {
            return Err(Fail::Unsupported("leave text in the prompt unsent".into()));
        }
        match body.trim() {
            "/compact" => return self.compact(args, who).await,
            "/clear" if !bool_lenient(args.get("confirm"), false) => {
                return Err(Fail::refused("'/clear' irreversibly discards context; pass confirm=true to proceed."))
            }
            "/clear" => return self.rewind(args, who, Command::Clear).await,
            _ => {}
        }
        if body.starts_with('/') {
            return Err(Fail::Unsupported(format!("run the slash command {}: send plain text, or use the awm verb for it", body.split_whitespace().next().unwrap_or(body))));
        }
        if followup.is_some() {
            return Err(Fail::Unsupported("type a follow-up after anything but /compact and /clear".into()));
        }
        self.send_text(&rec, body).await
    }

    pub async fn interrupt(&self, args: &Value, who: &Who) -> Done {
        let rec = self.target(args, who)?;
        self.attached().await;
        let Some(turn) = self.live(&rec).turn else { return Ok(json!({"ok": true, "interrupted": false})) };
        let rpc = self.rpc().await?;
        rpc.call("turn/interrupt", json!({"threadId": rec.thread, "turnId": turn})).await?;
        if !self.live(&rec).queued.is_empty() {
            self.release_queue(&rpc, &rec.thread).await;
        }
        Ok(json!({"ok": true, "interrupted": true}))
    }

    /// Take a person's waiting messages out of the server's queue.
    pub async fn take_back(&self, args: &Value, who: &Who) -> Done {
        only_houston(who, "take messages back")?;
        let (rec, _) = self.visible(args, who)?;
        let rpc = self.rpc().await?;
        let _one = self.queue_lock.lock().await;
        let mut texts = vec![];
        for entry in self.live(&rec).queued.chunk_by(|a, b| a.entry == b.entry).filter(|e| !e[0].steered && from_person(&e[0].text)) {
            let id = &entry[0].entry;
            // An entry whose turn started meanwhile is not deleted.
            if rpc.call("thread/queue/delete", json!({"threadId": rec.thread, "queuedSubmissionId": id})).await?["deleted"] == true {
                self.server.tracker.dequeued(&rec.thread, id);
                texts.extend(entry.iter().map(|q| q.text.clone()));
            }
        }
        Ok(json!({"ok": true, "texts": texts}))
    }

    /// Start the turn of the next waiting message. After an interrupt the server holds its queue until told to.
    async fn release_queue(&self, rpc: &Rpc, thread: &str) {
        if let Err(e) = rpc.call("thread/queue/start", json!({"threadId": thread})).await {
            tracing::info!("cxh: the queue of {thread} was not started: {e}");
        }
    }

    /// Let a session's thread go: stop its turn, then archive it (`Retired`, which a resume
    /// unarchives) or unsubscribe from it (`Parked`), and record the phase and tell reflection.
    /// A caller's own session is cut after `OWN_STOP_DELAY`, so the verb's answer goes out first.
    pub async fn detach(self: &Arc<Self>, rec: &Record, phase: Phase, own: bool) {
        if own {
            let (app, rec) = (self.clone(), rec.clone());
            tokio::spawn(async move {
                tokio::time::sleep(OWN_STOP_DELAY).await;
                app.cut(&rec, phase).await;
            });
        } else {
            self.cut(rec, phase).await;
        }
    }

    async fn cut(&self, rec: &Record, phase: Phase) {
        if let Some(rpc) = self.attached().await {
            self.interrupt_turn(&rpc, rec).await;
            let verb = if phase == Phase::Retired { "thread/archive" } else { "thread/unsubscribe" };
            // A thread already archived or parked has nothing more to give up.
            if rec.phase != phase {
                if let Err(e) = rpc.call(verb, json!({"threadId": rec.thread})).await {
                    tracing::info!("cxh: {verb} of {} said: {e}", rec.thread);
                }
            }
        }
        self.server.tracker.detached(&rec.thread);
        if let Some(r) = self.store.update(&rec.thread, |r| r.phase = phase) {
            self.announce("stopped", &r);
        }
    }

    pub async fn stop(self: &Arc<Self>, args: &Value, who: &Who) -> Done {
        let rec = self.target(args, who)?;
        let own = who.session.as_deref() == Some(rec.session_id().as_str());
        if own && !bool_lenient(args.get("confirm"), false) {
            return Err(Fail::refused("this stops your own session: pass confirm"));
        }
        let keep = bool_lenient(args.get("keep"), false);
        let phase = if keep { Phase::Parked } else { Phase::Retired };
        self.detach(&rec, phase, own).await;
        Ok(json!({"ok": true, "stopped": true, "kept": keep}))
    }

    pub async fn resume(self: &Arc<Self>, args: &Value, who: &Who) -> Done {
        let rec = self.target(args, who)?;
        let rpc = self.rpc().await?;
        self.ensure_loaded(&rpc, &rec).await?;
        let rec = self.store.get(&rec.thread).unwrap_or(rec);
        self.announce("started", &rec);
        if let Some(prompt) = text(args, "prompt") {
            self.send_text(&rec, prompt).await?;
        }
        Ok(json!({"ok": true, "session_id": rec.session_id(), "job": null, "live": true, "open": self.open_of(&rec)}))
    }

    pub async fn set(self: &Arc<Self>, args: &Value, who: &Who) -> Done {
        let rec = self.target(args, who)?;
        let rpc = self.rpc().await?;
        self.ensure_loaded(&rpc, &rec).await?;
        let mut applied = serde_json::Map::new();
        let mut settings = json!({"threadId": rec.thread});
        let (model, effort) = (text(args, "model"), text(args, "effort"));
        if model.is_some() || effort.is_some() {
            self.check_model(&rpc, model.unwrap_or(&rec.model), effort).await?;
            if let Some(m) = model {
                settings["model"] = json!(m);
                applied.insert("model".into(), json!("applies from the next turn"));
            }
            if let Some(e) = effort {
                settings["effort"] = json!(e);
                applied.insert("effort".into(), json!("applies from the next turn"));
            }
        }
        let cwd = text(args, "cwd").map(str::to_string);
        if let Some(cwd) = &cwd {
            if !std::path::Path::new(cwd).is_dir() {
                return Err(Fail::refused(format!("{cwd} is not a directory")));
            }
            self.trust_cwd(&rpc, cwd).await;
            settings["cwd"] = json!(cwd);
            applied.insert("cwd".into(), json!("applies from the next turn"));
        }
        if settings.as_object().is_some_and(|s| s.len() > 1) {
            rpc.call("thread/settings/update", settings).await?;
        }
        if let Some(name) = text(args, "name") {
            awm_plugin_sdk::ids::Name::new(name).map_err(|e| Fail::refused(e.to_string()))?;
            rpc.call("thread/name/set", json!({"threadId": rec.thread, "name": name})).await?;
            applied.insert("name".into(), json!("applied"));
        }
        let updated = self.store.update(&rec.thread, |r| {
            r.take(model, effort, cwd.as_deref());
            if let Some(n) = text(args, "name") {
                r.name = n.to_string();
            }
        });
        let mut out = json!({"ok": true, "applied": applied});
        if let (Some(line), Some(_), Some(r)) = (text(args, "brief"), &cwd, &updated) {
            out["brief_sent"] = json!(self.send_text(r, line).await.is_ok());
        }
        if applied.contains_key("name") {
            if let Some(r) = &updated {
                self.announce("renamed", r);
            }
        }
        Ok(out)
    }

    /// Every Codex session of the node, because Codex reloads tools for all threads at once.
    pub async fn mcp(&self, args: &Value) -> Done {
        match text(args, "action") {
            Some("reconnect") => {
                self.rpc().await?.call("config/mcpServer/reload", json!({})).await?;
                Ok(json!({"ok": true, "reloaded": "the tools of every Codex session on this node"}))
            }
            Some(other) => Err(Fail::Unsupported(format!("{other} one session's tools: it can only reload them all"))),
            None => Err(Fail::refused("mcp needs an action")),
        }
    }

    pub async fn compact(self: &Arc<Self>, args: &Value, who: &Who) -> Done {
        self.rewind(args, who, Command::Compact).await
    }

    /// Run `command` once the session's turn ends, then type `followup`, and tell reflection how it went.
    async fn rewind(self: &Arc<Self>, args: &Value, who: &Who, command: Command) -> Done {
        let rec = self.target(args, who)?;
        if let Some(caller) = &who.session {
            if *caller != rec.session_id() {
                return Err(Fail::refused(format!("a session runs {} only on itself", command.line())));
            }
        }
        if rec.phase == Phase::Retired {
            return Err(Fail::refused("that session was retired; resume it first"));
        }
        let followup = text(args, "followup").map(str::to_string);
        let delay = Duration::from_millis(args.get("delay_ms").and_then(|d| d.as_u64().or_else(|| d.as_str()?.parse().ok())).unwrap_or(0));
        let mut out = json!({"ok": true, "submitted": true, "text": command.line(), "followup": followup});
        let ticket = followup.as_ref().map(|_| uuid::Uuid::new_v4().simple().to_string());
        if let Some(t) = &ticket {
            out["ticket"] = json!(t);
            out["followup_deferred"] = json!(true);
        }
        self.rpc().await?;
        let app = self.clone();
        tokio::spawn(async move { app.run_rewind(rec, command, followup, ticket, delay).await });
        Ok(out)
    }

    fn promise_file(&self, ticket: &str) -> std::path::PathBuf {
        self.paths.promises_dir().join(format!("{ticket}.json"))
    }

    async fn run_rewind(self: Arc<Self>, rec: Record, command: Command, followup: Option<String>, ticket: Option<String>, delay: Duration) {
        if let (Some(f), Some(t)) = (&followup, &ticket) {
            let promise = json!({"ticket": t, "session_id": rec.session_id(), "name": rec.name, "command": command.line(), "followup": f, "cwd": rec.cwd, "created_ms": now_ms()});
            let _ = std::fs::create_dir_all(self.paths.promises_dir()).and_then(|()| std::fs::write(self.promise_file(t), promise.to_string()));
        }
        let steps = async {
            match command {
                Command::Compact => self.compact_steps(&rec, followup.as_deref(), delay).await,
                Command::Clear => self.clear_steps(&rec, followup.as_deref(), delay).await,
            }
        };
        let outcome = tokio::time::timeout(COMPACT_WAIT, steps).await;
        let failure = match outcome {
            Ok(Ok(())) => None,
            Ok(Err(why)) => Some(why),
            Err(_) => Some(format!("{} did not end within {} minutes", command.line(), COMPACT_WAIT.as_secs() / 60)),
        };
        if let (Some(f), Some(t)) = (&followup, &ticket) {
            let mut e = HarnessEvent::new(rec.session_id(), if failure.is_some() { Kind::Lost } else { Kind::Done });
            e.ticket = Some(t.clone());
            e.command = Some(command.line().into());
            e.followup = Some(f.clone());
            e.cwd = Some(rec.cwd.clone());
            e.name = Some(rec.name.clone());
            if let Some(why) = &failure {
                e.reason = Some(why.clone());
                let notice = contract::lost_notice(command.line(), f, why);
                e.told_session = Some(self.send_text(&rec, &notice).await.is_ok());
            }
            self.reporter.report(&e).await;
            let _ = std::fs::remove_file(self.promise_file(t));
        } else if let Some(why) = failure {
            tracing::warn!("cxh: {} of {} failed: {why}", command.line(), rec.session_id());
        }
    }

    async fn compact_steps(&self, rec: &Record, followup: Option<&str>, delay: Duration) -> Result<(), String> {
        let rpc = self.rpc().await.map_err(|f| format!("{f:?}"))?;
        self.ensure_loaded(&rpc, rec).await.map_err(|f| format!("{f:?}"))?;
        let mut sub = rpc.subscribe();
        // The caller is mid-turn when it asks: the compaction runs once that turn has ended.
        if let Some(turn) = self.live(rec).turn {
            next(&mut sub, |n| n.method == "turn/completed" && n.params["threadId"] == rec.thread.as_str() && n.params["turn"]["id"] == turn.as_str()).await?;
        }
        tokio::time::sleep(delay).await;
        let mut sub = rpc.subscribe();
        rpc.call("thread/compact/start", json!({"threadId": rec.thread})).await.map_err(|e| e.to_string())?;
        let done = compaction_end(&mut sub, &rec.thread).await?;
        let status = done.params["turn"]["status"].as_str().unwrap_or("");
        if status != "completed" {
            return Err(format!("the compaction turn ended as {status}: {}", done.params["turn"]["error"]));
        }
        if let Some(f) = followup {
            self.send_text(rec, f).await.map_err(|e| format!("the follow-up did not go in: {e:?}"))?;
        }
        Ok(())
    }

    /// Codex cannot empty a thread, so a clear is a new thread under the old one's name, which takes
    /// its scope and its board card. The messages that wait on the old one run there first.
    async fn clear_steps(self: &Arc<Self>, rec: &Record, followup: Option<&str>, delay: Duration) -> Result<(), String> {
        let rpc = self.rpc().await.map_err(|f| format!("{f:?}"))?;
        let mut news = self.server.tracker.news();
        loop {
            let live = self.live(rec);
            if live.status != Status::Active && live.queued.is_empty() {
                break;
            }
            news.changed().await.map_err(|e| e.to_string())?;
        }
        tokio::time::sleep(delay).await;
        // The session may have moved or changed its model in its last turn.
        let old = self.store.get(&rec.thread).unwrap_or_else(|| rec.clone());
        let parent = old.session_id();
        let blank = Record { parent: Some(parent.clone()), phase: Phase::Live, asked_ms: 0, plan_proposed: false, plan_approved: false, ..old.clone() };
        let new = self.open_thread(&rpc, blank, None).await.map_err(|f| format!("{f:?}"))?;
        self.cut(&old, Phase::Retired).await;
        self.announce("started", &new);
        let id = new.session_id();
        let mut e = HarnessEvent::new(id.clone(), Kind::Clear);
        e.parent = Some(parent.clone());
        self.reporter.report(&e).await;
        if let (Some(project), Some(scope)) = (&new.project, &new.scope) {
            self.tell("scope", "claim", json!({"project": project, "scope": scope, "session_id": id})).await;
        }
        self.tell("operations", "hook_session_clear", json!({"session_id": id, "parent": parent})).await;
        if let Some(f) = followup {
            self.send_text(&new, f).await.map_err(|e| format!("the follow-up did not go in: {e:?}"))?;
        }
        Ok(())
    }

    /// A call whose failure the clear survives.
    async fn tell(&self, tool: &str, verb: &str, args: Value) {
        match self.hub.call(tool, verb, args, None).await {
            Ok(a) if a.get("ok") != Some(&json!(false)) => {}
            got => tracing::warn!("cxh: {tool} {verb} after a clear: {got:?}"),
        }
    }
}

/// The slash commands that change what a session remembers.
#[derive(Debug, Clone, Copy)]
enum Command {
    Compact,
    Clear,
}

impl Command {
    fn line(self) -> &'static str {
        match self {
            Self::Compact => "/compact",
            Self::Clear => "/clear",
        }
    }
}

/// The end of the compaction's own turn: the turn that holds the `contextCompaction` item, so a
/// turn that ends for another reason is not taken for it. A turn that fails before it began a
/// compaction ends the wait too.
async fn compaction_end(sub: &mut tokio::sync::broadcast::Receiver<Notice>, thread: &str) -> Result<Notice, String> {
    let mut own: Option<String> = None;
    loop {
        let n = next(sub, |n| n.params["threadId"] == thread && matches!(n.method.as_str(), "item/started" | "turn/completed")).await?;
        match n.method.as_str() {
            "item/started" if n.params["item"]["type"] == "contextCompaction" => own = n.params["turnId"].as_str().map(str::to_string),
            "turn/completed" => match (&own, n.params["turn"]["id"].as_str()) {
                (Some(own), Some(id)) if own == id => return Ok(n),
                (None, _) if !n.params["turn"]["error"].is_null() => return Ok(n),
                _ => {}
            },
            _ => {}
        }
    }
}

/// The next notice that satisfies `pred`.
async fn next(sub: &mut tokio::sync::broadcast::Receiver<Notice>, pred: impl Fn(&Notice) -> bool) -> Result<Notice, String> {
    loop {
        match sub.recv().await {
            Ok(n) if pred(&n) => return Ok(n),
            Ok(_) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return Err("the connection to the Codex server closed".into()),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::rpc::fake;
    use crate::threads::tests::notices;
    use crate::store::tests::{record, THREAD};
    use crate::threads::{Effect, Status};

    /// An app wired to a fake Codex server, which answers `thread/unarchive` as it does for a
    /// thread that was never archived.
    async fn fixture() -> (tempfile::TempDir, Arc<App>, fake::Fake) {
        fixture_on(Arc::new(|m, _| match m {
            "initialize" => Ok(json!({"userAgent": "x/0.178.0"})),
            "thread/unarchive" => Err("thread is not archived".into()),
            "thread/resume" => Ok(json!({"thread": {"status": {"type": "idle"}}})),
            _ => Ok(json!({})),
        }))
        .await
    }

    /// An app wired to a server that answers with `answer`.
    pub async fn fixture_on(answer: fake::Answer) -> (tempfile::TempDir, Arc<App>, fake::Fake) {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::paths::Paths::under(dir.path());
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        let srv = fake::serve(paths.socket(), answer);
        let hub = awm_plugin_sdk::Hub::new(dir.path(), "test", "cxh", dir.path().join("cxh.key"));
        let (app, _e, _v) = App::new(paths, hub).unwrap();
        (dir, app, srv)
    }

    /// Codex starts one turn per entry of its queue.
    #[tokio::test]
    async fn a_persons_waiting_messages_go_in_as_one_and_an_agents_apart() {
        let (_dir, app, srv) = fixture_on(Arc::new(|m, p| match m {
            "initialize" => Ok(json!({"userAgent": "x/0.178.0"})),
            "thread/resume" => Ok(json!({"thread": {"status": {"type": "active", "activeFlags": []}}})),
            "thread/queue/add" => Ok(json!({"queuedSubmission": {"id": format!("e:{}", p["input"][0]["text"].as_str().unwrap())}})),
            "thread/queue/update" if p["queuedSubmissionId"] == "e:gone" => Err("no such entry".into()),
            "thread/queue/delete" => Ok(json!({"deleted": p["queuedSubmissionId"] != "e:gone"})),
            _ => Ok(json!({})),
        }))
        .await;
        app.store.save(&record("launch-a", THREAD)).unwrap();
        let rec = app.store.get(THREAD).unwrap();
        for text in ["one", "two", "three", "from sam@mizar [cx0a]: hi", "gone", "four"] {
            app.send_text(&rec, text).await.unwrap();
        }
        let sent: Vec<String> = srv.calls.lock().unwrap().iter().filter(|c| c.0.starts_with("thread/queue/") && c.0 != "thread/queue/list").map(|c| format!("{} {}", &c.0[13..], c.1["input"][0]["text"].as_str().unwrap())).collect();
        assert_eq!(sent, ["add one", "update one\n\ntwo", "update one\n\ntwo\n\nthree", "add from sam@mizar [cx0a]: hi", "add gone", "update gone\n\nfour", "add four"]);
        let waiting = app.live(&rec).queued;
        assert_eq!(waiting.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(), ["one", "two", "three", "from sam@mizar [cx0a]: hi", "gone", "four"]);
        assert!(waiting[0].client_id == waiting[2].client_id && waiting[2].client_id != waiting[4].client_id);
        let args = json!({"session_id": crate::store::tests::R9});
        assert!(app.take_back(&args, &Who::default()).await.is_err(), "an agent takes nothing back");
        let houston = Who { houston: true, ..Who::default() };
        assert_eq!(app.take_back(&args, &houston).await.unwrap()["texts"], json!(["one", "two", "three", "four"]), "gone had started");
        assert_eq!(app.live(&rec).queued.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(), ["from sam@mizar [cx0a]: hi", "gone"]);
    }

    /// The server holds its queue after an interrupt.
    #[tokio::test]
    async fn an_interrupt_lets_the_waiting_messages_in_and_so_does_a_message_to_a_held_queue() {
        let (_dir, app, srv) = fixture().await;
        let rec = record("launch-a", THREAD);
        app.store.save(&rec).unwrap();
        app.rpc().await.unwrap();
        let args = json!({"session_id": crate::store::tests::R9});
        let busy = || app.server.tracker.change(THREAD, |l| (l.status, l.turn, l.subscribed) = (Status::Active, Some("t1".into()), true));
        busy();
        app.interrupt(&args, &Who::default()).await.unwrap();
        assert_eq!(count(&srv, "thread/queue/start"), 0, "nothing waits");
        app.server.tracker.enqueued(THREAD, Queued { entry: "e1".into(), client_id: "q1".into(), text: "one".into(), at: 5, steered: false });
        app.interrupt(&args, &Who::default()).await.unwrap();
        assert_eq!(srv.calls.lock().unwrap().last().unwrap().0, "thread/queue/start");
        app.server.tracker.change(THREAD, |l| (l.status, l.turn) = (Status::Idle, None));
        app.send_text(&rec, "two").await.unwrap();
        assert_eq!((count(&srv, "thread/queue/update"), count(&srv, "thread/queue/start"), count(&srv, "turn/start")), (1, 2, 0));
    }

    #[tokio::test]
    async fn a_restarted_plugin_finds_the_messages_that_wait() {
        let (_dir, app, _srv) = fixture_on(Arc::new(|m, _| match m {
            "initialize" => Ok(json!({"userAgent": "x/0.178.0"})),
            "thread/resume" => Ok(json!({"thread": {"status": {"type": "active", "activeFlags": []}}})),
            "thread/queue/list" => Ok(json!({"data": [{"id": "01a2a4cd-2310-7081-b363-4154bce3d374", "clientUserMessageId": "q1", "input": [{"type": "text", "text": "one"}]}]})),
            _ => Ok(json!({})),
        }))
        .await;
        app.store.save(&record("launch-a", THREAD)).unwrap();
        let (rpc, rec) = (app.rpc().await.unwrap(), app.store.get(THREAD).unwrap());
        app.ensure_loaded(&rpc, &rec).await.unwrap();
        let queued = Queued { entry: "01a2a4cd-2310-7081-b363-4154bce3d374".into(), client_id: "q1".into(), text: "one".into(), at: 1_798_061_237_008, steered: false };
        assert_eq!(app.live(&rec).queued, [queued]);
    }

    /// The queued copy stays until the message shows, because an interrupt drops what a turn was handed.
    #[tokio::test]
    async fn a_waiting_message_goes_in_when_a_step_ends_and_an_interrupt_loses_none() {
        let (_dir, app, srv) = fixture().await;
        app.store.save(&record("launch-a", THREAD)).unwrap();
        app.rpc().await.unwrap();
        let tracker = &app.server.tracker;
        let notice = |method: &str, params: Value| tracker.apply(&crate::rpc::Notice { method: method.into(), params });
        let step = || notice("thread/tokenUsage/updated", json!({"threadId": THREAD, "turnId": "t1", "tokenUsage": {}}));
        assert_eq!(step(), None, "nothing waits");
        let wait = |entry: &str, client: &str, text: &str| tracker.enqueued(THREAD, Queued { entry: entry.into(), client_id: client.into(), text: text.into(), at: 5, steered: false });
        wait("e1", "q1", "one");
        wait("e1", "q1", "two");
        wait("e2", "q2", "from sam@mizar [cx0a]: hi");
        assert_eq!(step(), Some(Effect::Step { thread: THREAD.into(), turn: "t1".into() }));
        app.steer_waiting(THREAD, "t1").await;
        let steered: Vec<Value> = srv.calls.lock().unwrap().iter().filter(|c| c.0 == "turn/steer").map(|c| json!([c.1["expectedTurnId"], c.1["clientUserMessageId"], c.1["input"][0]["text"]])).collect();
        assert_eq!(json!(steered), json!([["t1", "q1", "one\n\ntwo"], ["t1", "q2", "from sam@mizar [cx0a]: hi"]]));
        assert_eq!(step(), None, "each is handed over once");
        let houston = Who { houston: true, ..Who::default() };
        assert_eq!(app.take_back(&json!({"session_id": crate::store::tests::R9}), &houston).await.unwrap()["texts"], json!([]), "it is on its way in");
        let shown = notice("item/completed", json!({"threadId": THREAD, "item": {"type": "userMessage", "id": "u1", "clientId": "q1"}}));
        assert_eq!(shown, Some(Effect::Said { thread: THREAD.into(), copy: Some("e1".into()) }));
        notice("turn/completed", json!({"threadId": THREAD, "turn": {"id": "t1", "status": "interrupted"}}));
        let left = tracker.get(THREAD).unwrap().queued;
        assert_eq!(left.iter().map(|q| (q.entry.as_str(), q.steered)).collect::<Vec<_>>(), [("e2", false)]);
    }

    pub fn count(srv: &fake::Fake, method: &str) -> usize {
        srv.calls.lock().unwrap().iter().filter(|c| c.0 == method).count()
    }

    /// A loaded thread is not a subscribed one, and a thread retired while the server was down was
    /// never archived: both are resumed, once, and a second call finds it held.
    #[tokio::test]
    async fn a_thread_the_server_holds_but_this_connection_does_not_is_resumed_once_and_a_never_archived_one_resumes_too() {
        let (_dir, app, srv) = fixture().await;
        app.store.save(&Record { phase: Phase::Retired, ..record("launch-a", THREAD) }).unwrap();
        app.server.tracker.change(THREAD, |l| l.status = Status::Idle);
        let rpc = app.rpc().await.unwrap();
        let rec = app.store.get(THREAD).unwrap();
        app.ensure_loaded(&rpc, &rec).await.unwrap();
        assert!(app.live(&rec).subscribed && app.store.get(THREAD).unwrap().is_live());
        app.ensure_loaded(&rpc, &app.store.get(THREAD).unwrap()).await.unwrap();
        assert_eq!(count(&srv, "thread/resume"), 1);
        assert_eq!(count(&srv, "thread/unarchive"), 1);
        let resumed = srv.calls.lock().unwrap().iter().find(|c| c.0 == "thread/resume").unwrap().1.clone();
        assert_eq!(resumed["config"]["features"]["unified_exec_tty"], false);
    }

    /// A session parked with `stop keep` while it works is interrupted first, and an idle unpinned
    /// one that the server unloaded still counts as live.
    #[tokio::test]
    async fn stop_keep_interrupts_a_busy_session_and_an_unloaded_idle_one_is_still_live() {
        let (_dir, app, srv) = fixture().await;
        let rec = record("launch-a", THREAD);
        app.store.save(&rec).unwrap();
        app.rpc().await.unwrap();
        let row = app.row(&rec);
        assert_eq!((row["live"].clone(), row["state"].clone(), row["loaded"].clone()), (json!(true), json!("idle"), json!(false)));
        app.server.tracker.change(THREAD, |l| (l.status, l.turn, l.subscribed) = (Status::Active, Some("t1".into()), true));
        app.stop(&json!({"session_id": crate::store::tests::R9, "keep": true}), &Who::default()).await.unwrap();
        let methods: Vec<String> = srv.calls.lock().unwrap().iter().map(|c| c.0.clone()).collect();
        let at = |m: &str| methods.iter().position(|x| x == m).unwrap_or(usize::MAX);
        assert!(at("turn/interrupt") < at("thread/unsubscribe"), "{methods:?}");
        let parked = app.row(&app.store.get(THREAD).unwrap());
        assert_eq!((parked["live"].clone(), parked["state"].clone()), (json!(false), json!("stopped")));
        // A `confirm` from another caller does not defer the stop.
        app.stop(&json!({"session_id": crate::store::tests::R9, "confirm": true}), &Who::default()).await.unwrap();
        assert_eq!(app.store.get(THREAD).unwrap().phase, Phase::Retired);
    }

    /// A terminal's change of model, effort, folder or mode is the record's, which every reader uses,
    /// and the plan a session wrote is answered once however many times the mode says default.
    #[tokio::test]
    async fn a_terminals_settings_become_the_records_and_an_approved_plan_is_answered_once() {
        let (_dir, app, _srv) = fixture().await;
        app.store.save(&record("launch-a", THREAD)).unwrap();
        app.settings_changed(THREAD, Some("m2".into()), Some("high".into()), Some("/elsewhere".into()), Some("plan".into()));
        let rec = app.store.get(THREAD).unwrap();
        assert_eq!((rec.model.as_str(), rec.effort.as_deref(), rec.cwd.as_str(), rec.plan_mode), ("m2", Some("high"), "/elsewhere", true));
        assert_eq!(App::collaboration(&rec)["settings"]["model"], "m2", "the next plan turn sends the new model");
        app.plan_moved(THREAD, Some("the plan".into()));
        app.settings_changed(THREAD, None, None, None, Some("default".into()));
        assert!(!app.store.get(THREAD).unwrap().plan_mode);
    }
    /// A clear waits for the turn that asked for it, then a new thread takes the old one's place.
    #[tokio::test]
    async fn a_clear_gives_the_session_a_new_thread_once_its_turn_ends() {
        const NEXT: &str = "01a29145-263d-74a0-8821-e5ce777658c8";
        let (_dir, app, srv) = fixture_on(Arc::new(|m, _| match m {
            "initialize" => Ok(json!({"userAgent": "x/0.178.0"})),
            "thread/start" => Ok(json!({"thread": {"id": NEXT, "status": {"type": "idle"}}})),
            _ => Ok(json!({})),
        }))
        .await;
        let old = Record { instructions: Some("be brief".into()), ..record("launch-a", THREAD) };
        app.store.save(&old).unwrap();
        app.rpc().await.unwrap();
        app.server.tracker.attached(THREAD, &json!({"type": "active", "activeFlags": []}));
        let me = Who { session: Some(old.session_id()), ..Who::default() };
        let bare = app.send(&json!({"text": "/clear"}), &me).await;
        assert!(matches!(&bare, Err(Fail::Refused(why)) if why.contains("confirm=true")), "{bare:?}");

        let asked = app.send(&json!({"text": "/clear", "confirm": true, "followup": "go on"}), &me).await.unwrap();
        assert_eq!((asked["text"].as_str(), asked["followup_deferred"].as_bool()), (Some("/clear"), Some(true)));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(srv.last("thread/start"), None);

        app.server.tracker.set_status(THREAD, &json!({"type": "idle"}));
        tokio::time::timeout(Duration::from_secs(20), async {
            while srv.last("turn/start").is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let first = srv.last("turn/start").unwrap();
        assert_eq!((first["threadId"].as_str(), first["input"][0]["text"].as_str()), (Some(NEXT), Some("go on")));
        assert_eq!(srv.last("thread/archive").unwrap()["threadId"], THREAD);
        let new = app.store.get(NEXT).unwrap();
        assert_eq!((&new.name, &new.cwd, &new.model, &new.instructions), (&old.name, &old.cwd, &old.model, &old.instructions));
        assert_eq!(new.parent, Some(old.session_id()));
        assert!(new.launch != old.launch && new.is_live());
        assert_eq!(app.store.get(THREAD).unwrap().phase, Phase::Retired);
    }

    /// The end of a compaction is the end of the turn that ran it, not of an earlier turn.
    #[tokio::test]
    async fn a_compaction_ends_with_its_own_turn_and_no_earlier_one() {
        const S1: &str = include_str!("../../../../docs/cxh/probes/codex/s1-main.jsonl");
        let (tx, mut rx) = tokio::sync::broadcast::channel(8192);
        for n in notices(S1).into_iter().filter(|n| n.params["threadId"] == "01a28369-f5f7-7a33-a3fa-a3ab390c8acb") {
            let _ = tx.send(n);
        }
        let done = compaction_end(&mut rx, "01a28369-f5f7-7a33-a3fa-a3ab390c8acb").await.unwrap();
        assert_eq!(done.params["turn"]["id"], "01a2836a-3790-7361-b9a4-14aa13bdd78d");
    }
}
