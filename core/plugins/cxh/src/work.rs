//! The verbs for plans and background work, which Houston asks and which act only for it.
//!
//! Codex's plan mode ends the turn with a `plan` item and holds no dialog, so a plan "waits" while
//! the session is in plan mode and no message has come since. The agent keeps the plan in its plan
//! doc, as its instructions tell it, and the record says whether it is proposed. Approving leaves
//! plan mode and sends a message into the same thread, as Codex's own terminal does. A subagent is a thread
//! whose `parentThreadId` is the session's. A background task is a command still running when its
//! turn ends.

use std::path::Path;
use std::time::Duration;

use awm_harness::contract::args::{bool_lenient, int_lenient};
use awm_harness::hooks::{card, hub::HttpHub};
use awm_plan::{self as plan, Doc, Mode, DROPPED};
use serde_json::{json, Value};
use tokio::time::Instant;

use crate::app::{now_ms, text, App, Done, Fail, Who};
use crate::store::Record;
use crate::threads::{Cmd, Status};

const OUTPUT_TAIL: usize = 64 * 1024;
const MAX_WAIT_S: i64 = 25;
const ENDED_SHOWN: usize = 20;
const ENTERED: &str = "Plan mode is on, as you asked. Go on with the plan.";

fn implement(doc: &Path) -> String {
    format!("Tony approved the plan in {}. Plan mode is off. Do what your instructions say for an approved plan.", doc.display())
}

/// What every session's instructions say of its plan doc. Codex's own plan mode forbids all edits.
fn doc_rule(doc: &Path) -> String {
    format!(
        "# Your plan doc\n\nIn plan mode, keep your plan in one markdown file: {}. Writing this file is planning, so plan mode allows it and \
         requires it. It is the one exception to the rule against edits. Write the first draft early, and update the file each time the plan \
         changes, because Tony reads it while you work. Before you propose a plan in <proposed_plan>, make the file hold the same whole plan. \
         A later plan of this session replaces the text of the same file.",
        doc.display()
    )
}

pub(crate) fn only_houston(who: &Who, what: &str) -> Done<()> {
    if who.houston {
        Ok(())
    } else {
        Err(Fail::refused(format!("only Houston may {what}")))
    }
}

fn cut_chars(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

fn task_row(c: &Cmd) -> Value {
    let mut detail = c.cwd.clone();
    if c.ended.is_some() && c.state() == "failed" {
        detail = format!("{detail} (failed)").trim().into();
    }
    json!({
        "id": c.item, "kind": "task", "title": cut_chars(c.command.lines().next().unwrap_or_default(), 120), "detail": detail,
        "state": c.state(), "started_at": c.started, "ended_at": c.ended, "can_stop": c.ended.is_none() && c.process.is_some(),
    })
}

impl App {
    /// The subagent threads of `rec`, as the server lists them.
    async fn children(&self, rec: &Record) -> Done<Vec<Value>> {
        let rpc = self.rpc().await?;
        let got = rpc.call("thread/list", json!({"parentThreadId": rec.thread, "limit": 100, "archived": false})).await?;
        Ok(got["data"].as_array().cloned().unwrap_or_default())
    }

    /// How many subagents of `rec` run now, or None when the server does not say.
    pub async fn agents(&self, rec: &Record) -> Option<usize> {
        if !rec.is_live() || self.attached().await.is_none() {
            return Some(0);
        }
        Some(self.children(rec).await.ok()?.iter().filter(|t| t["status"]["type"] == "active").count())
    }

    /// One subagent of `rec`, by its thread id.
    pub async fn child(&self, rec: &Record, id: &str) -> Done<Value> {
        let all = self.children(rec).await?;
        all.into_iter().find(|t| t["id"] == id).ok_or_else(|| Fail::refused(format!("{id} is no subagent of this session")))
    }

    /// The developer instructions of `rec`'s thread. They name its plan doc, whose folder must
    /// exist: an agent in plan mode writes that one file and makes no folder.
    pub fn instructions(&self, rec: &Record) -> String {
        let doc = self.paths.plan_doc(&rec.launch);
        if let Some(Err(e)) = doc.parent().map(std::fs::create_dir_all) {
            tracing::warn!("cxh: could not make the folder of {}: {e}", doc.display());
        }
        let rule = doc_rule(&doc);
        rec.instructions.iter().cloned().chain([rule]).collect::<Vec<_>>().join("\n\n")
    }

    fn plan_of(&self, rec: &Record) -> (Mode, Option<Doc>) {
        let proposed = rec.is_live() && rec.plan_proposed && self.live(rec).status != Status::Active;
        let mode = Mode { on: rec.plan_mode, since: rec.plan_since, proposed, approved: rec.plan_approved };
        (mode, Doc::read(&self.paths.plan_doc(&rec.launch)))
    }

    /// The agent proposed its plan, or a message ended the proposal. A proposal whose agent left the
    /// doc alone since the last message becomes the doc.
    pub fn plan_moved(&self, thread: &str, proposal: Option<String>) {
        let Some(rec) = self.store.get(thread) else { return };
        let Some(text) = proposal else {
            self.store.update(thread, |r| (r.plan_proposed, r.asked_ms) = (false, now_ms()));
            return;
        };
        let path = self.paths.plan_doc(&rec.launch);
        if Doc::read(&path).is_none_or(|d| d.at < rec.asked_ms) {
            if let Err(e) = Doc::write(&path, &text) {
                tracing::warn!("cxh: could not write the plan doc {}: {e}", path.display());
            }
        }
        self.store.update(thread, |r| r.plan_proposed = true);
    }

    pub fn begin_plan(&self, thread: &str) {
        self.store.update(thread, |r| (r.plan_mode, r.plan_since, r.plan_proposed) = (true, now_ms(), false));
    }

    /// Plan mode ended. An approval also goes to the board.
    pub fn end_plan(&self, thread: &str, approved: bool) {
        let Some(rec) = self.store.update(thread, |r| (r.plan_mode, r.plan_proposed, r.plan_approved) = (false, false, approved)) else { return };
        if let (true, Some(doc)) = (approved, self.plan_of(&rec).1) {
            let sid = rec.session_id();
            tokio::task::spawn_blocking(move || card::plan_approved(&HttpHub::here("cxh"), &sid, &doc.text));
        }
    }

    pub async fn plan(&self, args: &Value, who: &Who) -> Done {
        let (rec, _) = self.visible(args, who)?;
        let (mode, doc) = self.plan_of(&rec);
        Ok(plan::answer(mode, doc.as_ref()))
    }

    pub async fn plan_answer(&self, args: &Value, who: &Who) -> Done {
        only_houston(who, "answer a plan")?;
        let (rec, _) = self.visible(args, who)?;
        let (mode, doc) = self.plan_of(&rec);
        let (approve, reason) = (bool_lenient(args.get("approve"), false), text(args, "reason").unwrap_or_default());
        if let Some(no) = plan::refusal(mode, doc.as_ref(), approve, reason, text(args, "version").unwrap_or_default()) {
            return Ok(no);
        }
        if approve {
            self.store.update(&rec.thread, |r| r.plan_mode = false);
            if let Err(e) = self.send_text(&rec, &implement(&self.paths.plan_doc(&rec.launch))).await {
                self.store.update(&rec.thread, |r| r.plan_mode = true);
                return Err(e);
            }
            self.end_plan(&rec.thread, true);
        } else {
            self.send_text(&rec, reason).await?;
            self.plan_moved(&rec.thread, None);
        }
        Ok(json!({"ok": true, "answered": true}))
    }

    /// A mode the server is told during a turn holds from the next one, queued messages included.
    pub async fn plan_mode(&self, args: &Value, who: &Who) -> Done {
        let on = bool_lenient(args.get("on"), false);
        let (rec, _) = self.visible(args, who)?;
        let own = who.session.as_deref() == Some(rec.session_id().as_str());
        if let Some(no) = plan::switch_refusal(who.houston, own, on) {
            return Ok(no);
        }
        if !rec.is_live() {
            return Err(Fail::refused("that session is stopped; resume it first"));
        }
        if rec.plan_mode == on {
            return Ok(json!({"ok": true, "plan_mode": on}));
        }
        let rpc = self.rpc().await?;
        self.ensure_loaded(&rpc, &rec).await?;
        if on {
            self.begin_plan(&rec.thread);
        } else {
            self.end_plan(&rec.thread, false);
        }
        let now = self.store.get(&rec.thread).unwrap_or_else(|| rec.clone());
        let told = rpc.call("thread/settings/update", json!({"threadId": rec.thread, "collaborationMode": Self::collaboration(&now)})).await;
        if let Err(e) = told {
            self.store.update(&rec.thread, |r| *r = rec.clone());
            return Err(e.into());
        }
        let mut out = json!({"ok": true, "plan_mode": on});
        if own {
            self.send_text(&now, ENTERED).await?;
            out["next"] = json!("Plan mode starts with your next turn, which begins by itself. End this turn now.");
        } else if !on {
            if self.live(&now).status == Status::Active {
                self.send_text(&now, DROPPED).await?;
            } else {
                let note = json!([{"type": "message", "role": "developer", "content": [{"type": "input_text", "text": DROPPED}]}]);
                rpc.call("thread/inject_items", json!({"threadId": rec.thread, "items": note})).await?;
            }
        }
        Ok(out)
    }

    pub async fn work(&self, args: &Value, who: &Who) -> Done {
        let (rec, _) = self.visible(args, who)?;
        let live = self.live(&rec);
        let todos: Vec<Value> =
            live.todos.iter().enumerate().map(|(i, (step, state))| json!({"id": (i + 1).to_string(), "text": step, "state": state})).collect();
        let mut rows = vec![];
        if rec.is_live() && self.attached().await.is_some() {
            for t in self.children(&rec).await.unwrap_or_default() {
                rows.push(self.agent_row(&t));
            }
            let listed = self.terminals(&rec).await;
            for t in listed.iter().filter(|t| !live.cmds.iter().any(|c| c.item == t["itemId"])) {
                let c = Cmd {
                    item: text(t, "itemId").unwrap_or_default().into(),
                    process: text(t, "processId").map(str::to_string),
                    command: text(t, "command").unwrap_or_default().into(),
                    cwd: text(t, "cwd").unwrap_or_default().into(),
                    ..Cmd::default()
                };
                rows.push(task_row(&c));
            }
            self.server.tracker.change(&rec.thread, |l| {
                listed.iter().filter_map(|t| t["itemId"].as_str()).for_each(|id| l.cmd(id).iter_mut().for_each(|c| c.background = true))
            });
        }
        let live = self.live(&rec);
        rows.extend(live.cmds.iter().filter(|c| c.background).map(task_row));
        let rank = |r: &Value| (r["state"] != "running", -r["started_at"].as_i64().unwrap_or(0));
        rows.sort_by_key(rank);
        let mut ended = 0;
        rows.retain(|r| r["state"] == "running" || {
            ended += 1;
            ended <= ENDED_SHOWN
        });
        Ok(json!({"ok": true, "todos": todos, "work": rows}))
    }

    fn agent_row(&self, t: &Value) -> Value {
        let id = text(t, "id").unwrap_or_default();
        let ran = self.server.tracker.get(id).and_then(|l| l.last_turn);
        let state = match (t["status"]["type"].as_str(), ran.as_deref()) {
            (Some("active"), _) => "running",
            (Some("systemError"), _) | (_, Some("failed")) => "failed",
            (_, Some("interrupted")) => "stopped",
            _ => "done",
        };
        let name = [text(t, "agentNickname"), text(t, "agentRole")].iter().flatten().copied().collect::<Vec<_>>().join(" ");
        let secs = |k: &str| t[k].as_i64().map(|s| s * 1000);
        json!({
            "id": id, "kind": "agent", "title": if name.is_empty() { "subagent".to_string() } else { name },
            "detail": cut_chars(text(t, "preview").unwrap_or_default(), 300), "state": state,
            "started_at": secs("createdAt"), "ended_at": if state == "running" { Value::Null } else { json!(secs("updatedAt")) },
            "can_stop": state == "running",
        })
    }

    /// The running background commands of `rec`, when the server holds the thread.
    async fn terminals(&self, rec: &Record) -> Vec<Value> {
        if !self.live(rec).loaded() {
            return vec![];
        }
        let Some(rpc) = self.attached().await else { return vec![] };
        match rpc.call("thread/backgroundTerminals/list", json!({"threadId": rec.thread})).await {
            Ok(got) => got["data"].as_array().cloned().unwrap_or_default(),
            Err(_) => vec![],
        }
    }

    pub async fn work_output(&self, args: &Value, who: &Who) -> Done {
        let (rec, _) = self.visible(args, who)?;
        let Some(id) = text(args, "id") else { return Err(Fail::refused("work_output needs the task's id")) };
        let after = text(args, "after").map(|a| a.parse::<usize>().map_err(|_| Fail::refused("after is a number from a previous end"))).transpose()?;
        let mut deadline = Instant::now() + Duration::from_secs(int_lenient(args.get("wait_s"), 0).clamp(0, MAX_WAIT_S) as u64);
        let mut news = self.server.tracker.news();
        loop {
            let Some(cmd) = self.live(&rec).cmds.into_iter().find(|c| c.item == id) else {
                return Err(Fail::refused(format!("{id} is no task of this session")));
            };
            let (from, skipped) = match after {
                Some(a) => (a.max(cmd.cut), a < cmd.cut),
                None => {
                    let from = cmd.end().saturating_sub(OUTPUT_TAIL).max(cmd.cut);
                    (from, from > 0)
                }
            };
            let mut at = from - cmd.cut;
            while !cmd.out.is_char_boundary(at) {
                at += 1;
            }
            let done = cmd.ended.is_some();
            let unchanged = at == cmd.out.len() && !done;
            if !unchanged || Instant::now() >= deadline {
                return Ok(json!({"ok": true, "text": &cmd.out[at..], "end": cmd.end().to_string(), "done": done, "skipped": skipped}));
            }
            if !matches!(tokio::time::timeout_at(deadline, news.changed()).await, Ok(Ok(()))) {
                deadline = Instant::now();
            }
        }
    }

    pub async fn work_stop(&self, args: &Value, who: &Who) -> Done {
        only_houston(who, "stop work")?;
        let (rec, _) = self.visible(args, who)?;
        let Some(id) = text(args, "id") else { return Err(Fail::refused("work_stop needs the work's id")) };
        let rpc = self.rpc().await?;
        let task = self.live(&rec).cmds.into_iter().find(|c| c.item == id);
        let stopped = match task {
            Some(Cmd { process: Some(process), ended: None, .. }) => {
                self.server.tracker.change(&rec.thread, |l| l.cmd(id).iter_mut().for_each(|c| c.stopped = true));
                let got = rpc.call("thread/backgroundTerminals/terminate", json!({"threadId": rec.thread, "processId": process})).await?;
                got["terminated"] == true
            }
            Some(_) => false,
            None => {
                self.child(&rec, id).await?;
                match self.server.tracker.get(id).filter(|l| l.status == Status::Active).and_then(|l| l.turn) {
                    Some(turn) => rpc.call("turn/interrupt", json!({"threadId": id, "turnId": turn})).await.map(|_| true)?,
                    None => false,
                }
            }
        };
        Ok(json!({"ok": true, "stopped": stopped}))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::control::tests::{count, fixture_on};
    use crate::rpc::Notice;
    use crate::store::tests::{record, R9, THREAD};

    fn houston() -> Who {
        Who { houston: true, ..Who::default() }
    }

    fn notice(app: &App, method: &str, params: Value) {
        match app.server.tracker.apply(&Notice { method: method.into(), params }) {
            Some(crate::threads::Effect::Plan { thread, text }) => app.plan_moved(&thread, Some(text)),
            Some(crate::threads::Effect::Said { thread, .. }) => app.plan_moved(&thread, None),
            _ => {}
        }
    }

    async fn planning() -> (tempfile::TempDir, Arc<App>, crate::rpc::fake::Fake) {
        let (dir, app, srv) = fixture_on(Arc::new(|m, _| match m {
            "initialize" => Ok(json!({"userAgent": "x/0.178.0"})),
            "thread/resume" => Ok(json!({"thread": {"status": {"type": "idle"}}})),
            _ => Ok(json!({})),
        }))
        .await;
        app.store.save(&crate::store::Record { plan_mode: true, ..record("launch-a", THREAD) }).unwrap();
        app.rpc().await.unwrap();
        notice(&app, "thread/status/changed", json!({"threadId": THREAD, "status": {"type": "idle"}}));
        notice(&app, "item/completed", json!({"threadId": THREAD, "item": {"type": "plan", "id": "p1", "text": "# Plan\n- one"}, "completedAtMs": 7}));
        (dir, app, srv)
    }

    async fn ask(app: &Arc<App>, verb: &str, who: &Who, mut args: Value) -> Value {
        args["session_id"] = json!(R9);
        app.handle(verb, &args, who).await.unwrap()
    }

    fn propose(app: &App, text: &str) {
        notice(app, "item/completed", json!({"threadId": THREAD, "item": {"type": "plan", "id": "p", "text": text}}));
    }

    #[tokio::test]
    async fn a_proposed_plan_waits_until_a_message_comes_and_the_row_says_waiting() {
        let (_dir, app, _srv) = planning().await;
        let who = Who::default();
        let got = ask(&app, "plan", &who, json!({})).await;
        assert_eq!((&got["plan_mode"], &got["plan"]["state"], &got["plan"]["text"]), (&json!(true), &json!("proposed"), &json!("# Plan\n- one")));
        let doc = app.paths.plan_doc("launch-a");
        assert_eq!(got["plan"]["path"], json!(doc));
        assert_eq!(ask(&app, "status", &who, json!({})).await["state"], "waiting");
        notice(&app, "item/completed", json!({"threadId": THREAD, "item": {"type": "userMessage", "id": "u1", "content": []}}));
        assert_eq!(ask(&app, "plan", &who, json!({})).await["plan"]["state"], "drafting");
        assert_eq!(ask(&app, "status", &who, json!({})).await["plan_mode"], true);
        app.store.update(THREAD, |r| r.asked_ms = 1);
        std::fs::write(&doc, "# The agent's own edit").unwrap();
        propose(&app, "see the doc");
        assert_eq!(ask(&app, "plan", &who, json!({})).await["plan"]["text"], "# The agent's own edit");
        std::fs::remove_dir_all(doc.parent().unwrap()).unwrap();
        assert!(app.instructions(&app.store.get(THREAD).unwrap()).contains(doc.to_str().unwrap()));
        assert!(doc.parent().unwrap().is_dir(), "the agent makes no folder in plan mode");
    }

    /// Approving leaves plan mode and implements in the same thread. Rejecting stays in it. Only Houston may.
    #[tokio::test]
    async fn only_houston_answers_a_plan_and_an_approval_implements_it_in_default_mode() {
        let (_dir, app, srv) = planning().await;
        let version = ask(&app, "plan", &houston(), json!({})).await["plan"]["version"].clone();
        let agent = Who { session: Some(R9.into()), ..Who::default() };
        assert_eq!(ask(&app, "plan_answer", &agent, json!({"version": version, "approve": true})).await["ok"], false);
        assert_eq!(ask(&app, "plan_answer", &houston(), json!({"version": "old", "approve": true})).await["code"], "changed");
        assert_eq!(ask(&app, "plan_answer", &houston(), json!({"approve": false})).await["ok"], false, "a rejection needs a reason");
        assert_eq!(count(&srv, "turn/start"), 0);

        assert_eq!(ask(&app, "plan_answer", &houston(), json!({"approve": false, "reason": "use two steps"})).await["answered"], true);
        let sent = srv.last("turn/start").unwrap();
        assert_eq!((&sent["input"][0]["text"], &sent["collaborationMode"]["mode"]), (&json!("use two steps"), &json!("plan")));
        assert_eq!(ask(&app, "plan", &houston(), json!({})).await["plan"]["state"], "drafting");
        assert_eq!(ask(&app, "plan_answer", &houston(), json!({"version": version, "approve": true})).await["ok"], false, "a draft cannot be approved");

        propose(&app, "# Plan 2");
        let version = ask(&app, "plan", &houston(), json!({})).await["plan"]["version"].clone();
        assert_eq!(ask(&app, "plan_answer", &houston(), json!({"version": version, "approve": true})).await["answered"], true);
        let sent = srv.last("turn/start").unwrap();
        assert!(sent["input"][0]["text"].as_str().unwrap().starts_with("Tony approved the plan in "));
        assert_eq!(sent["collaborationMode"]["mode"], "default");
        let after = ask(&app, "plan", &houston(), json!({})).await;
        assert_eq!((&after["plan_mode"], &after["plan"]["state"]), (&json!(false), &json!("approved")));
        assert_eq!(ask(&app, "plan_answer", &houston(), json!({"version": version, "approve": true})).await["ok"], false, "answered once");
    }

    #[tokio::test]
    async fn an_agent_enters_plan_mode_for_itself_and_only_houston_turns_it_off() {
        let (_dir, app, srv) = planning().await;
        app.end_plan(THREAD, false);
        let agent = Who { session: Some(R9.into()), ..Who::default() };
        let other = Who { session: Some("cx00000000000000000000000000000000".into()), ..Who::default() };
        assert_eq!(ask(&app, "plan_mode", &other, json!({"on": true})).await["ok"], false);
        app.server.tracker.attached(THREAD, &json!({"type": "active", "activeFlags": []}));
        assert_eq!(ask(&app, "plan_mode", &agent, json!({"on": true})).await["plan_mode"], true);
        assert_eq!(srv.last("thread/settings/update").unwrap()["collaborationMode"]["mode"], "plan");
        assert_eq!(count(&srv, "thread/queue/add"), 1, "its next turn starts by itself");
        assert_eq!(ask(&app, "plan_mode", &agent, json!({"on": false})).await["ok"], false);

        notice(&app, "thread/status/changed", json!({"threadId": THREAD, "status": {"type": "idle"}}));
        assert_eq!(ask(&app, "plan_mode", &houston(), json!({"on": false})).await["plan_mode"], false);
        assert_eq!(srv.last("thread/settings/update").unwrap()["collaborationMode"]["mode"], "default");
        assert_eq!((count(&srv, "thread/inject_items"), count(&srv, "turn/start")), (1, 0), "an idle session is told without a turn");
        assert_eq!(ask(&app, "plan", &houston(), json!({})).await["plan"]["state"], "dropped");
    }

    #[tokio::test]
    async fn todos_and_a_task_that_outlives_its_turn_show_in_work_and_its_output_pages_by_offset() {
        let (_dir, app, srv) = fixture_on(Arc::new(|m, _| match m {
            "initialize" => Ok(json!({"userAgent": "x/0.178.0"})),
            "thread/list" => Ok(json!({"data": [{"id": "child", "agentNickname": "Darwin", "preview": "say hi", "status": {"type": "active"}, "createdAt": 5, "updatedAt": 6}]})),
            "thread/backgroundTerminals/list" => Ok(json!({"data": [{"itemId": "c1", "processId": "9", "command": "sleep 9", "cwd": "/w"}]})),
            "thread/backgroundTerminals/terminate" => Ok(json!({"terminated": true})),
            _ => Ok(json!({})),
        }))
        .await;
        app.store.save(&record("launch-a", THREAD)).unwrap();
        app.rpc().await.unwrap();
        notice(&app, "thread/status/changed", json!({"threadId": THREAD, "status": {"type": "active", "activeFlags": []}}));
        notice(&app, "turn/plan/updated", json!({"threadId": THREAD, "plan": [{"step": "a", "status": "inProgress"}, {"step": "b", "status": "pending"}]}));
        notice(&app, "item/started", json!({"threadId": THREAD, "item": {"type": "commandExecution", "id": "c1", "processId": "9", "command": "sleep 9", "cwd": "/w", "startedAtMs": 3}}));
        notice(&app, "item/commandExecution/outputDelta", json!({"threadId": THREAD, "itemId": "c1", "delta": "tick1\n"}));
        notice(&app, "turn/completed", json!({"threadId": THREAD, "turn": {"id": "t", "status": "completed"}}));
        let work = app.handle("work", &json!({"session_id": R9}), &Who::default()).await.unwrap();
        assert_eq!(work["todos"], json!([{"id": "1", "text": "a", "state": "in_progress"}, {"id": "2", "text": "b", "state": "pending"}]));
        let rows: Vec<(String, String, String, bool)> =
            work["work"].as_array().unwrap().iter().map(|w| (w["id"].as_str().unwrap().into(), w["kind"].as_str().unwrap().into(), w["state"].as_str().unwrap().into(), w["can_stop"].as_bool().unwrap())).collect();
        assert_eq!(rows, [("child".into(), "agent".into(), "running".into(), true), ("c1".into(), "task".into(), "running".into(), true)]);

        let out = |a: Value| {
            let app = app.clone();
            async move { app.handle("work_output", &json!({"session_id": R9, "id": "c1", "after": a}), &Who::default()).await.unwrap() }
        };
        let first = app.handle("work_output", &json!({"session_id": R9, "id": "c1"}), &Who::default()).await.unwrap();
        assert_eq!((first["text"].clone(), first["end"].clone(), first["done"].clone(), first["skipped"].clone()), (json!("tick1\n"), json!("6"), json!(false), json!(false)));
        let (args, nobody) = (json!({"session_id": R9, "id": "c1", "after": "6", "wait_s": 10}), Who::default());
        let (more, ()) = tokio::join!(
            app.handle("work_output", &args, &nobody),
            async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                notice(&app, "item/commandExecution/outputDelta", json!({"threadId": THREAD, "itemId": "c1", "delta": "tick2\n"}));
                notice(&app, "item/completed", json!({"threadId": THREAD, "item": {"type": "commandExecution", "id": "c1", "status": "completed", "exitCode": 0}}));
            }
        );
        let more = more.unwrap();
        assert_eq!((more["text"].clone(), more["end"].clone()), (json!("tick2\n"), json!("12")));
        assert_eq!(out(json!("12")).await["done"], true);

        let stop = |who: Who, id: &str| {
            let app = app.clone();
            let id = id.to_string();
            async move { app.handle("work_stop", &json!({"session_id": R9, "id": id}), &who).await.unwrap() }
        };
        assert_eq!(stop(Who::default(), "child").await["ok"], false, "an agent cannot stop work");
        assert_eq!(stop(houston(), "c1").await["stopped"], false, "an ended task has nothing to stop");
        assert_eq!(count(&srv, "thread/backgroundTerminals/terminate"), 0);
    }
}
