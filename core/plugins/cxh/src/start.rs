//! `start`: a new thread in a scope's worktree or the lobby.
//!
//! A start that fails leaves no session behind: the record is written only once the thread
//! exists, and a failure after that archives the thread and removes the record.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use awm_harness::contract::args::bool_lenient;
use awm_plugin_sdk::ids::Name;
use awm_plugin_sdk::CallOpts;
use serde_json::{json, Value};

use crate::app::{now_ms, text, App, Done, Fail, Who};
use crate::brief::{self, Start};
use crate::store::{new_launch_id, Record};

pub const SCOPE_CREATE_TIMEOUT: Duration = Duration::from_secs(600);

/// A project or one segment of a scope: no dot-dot, no slash, no leading dash.
fn part_ok(p: &str) -> bool {
    let mut chars = p.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The arguments of a start, checked.
struct Spec {
    project: Option<String>,
    scope: Option<String>,
    lobby: bool,
    name: String,
    model: String,
    effort: Option<String>,
    plan: bool,
    pin: bool,
    brief: bool,
}

fn parse(args: &Value) -> Done<Spec> {
    let permission = text(args, "permission");
    if !matches!(permission, None | Some("plan" | "bypassPermissions" | "bypass")) {
        return Err(Fail::refused(format!(
            "permission {}: a Codex session runs with no approval prompts, or in plan mode",
            permission.unwrap_or_default()
        )));
    }
    let model = text(args, "model").ok_or_else(|| Fail::refused("a Codex start names its model"))?.to_string();
    let (project, scope) = (text(args, "project").map(str::to_string), text(args, "scope").map(str::to_string));
    let lobby = scope.is_none() || bool_lenient(args.get("suggest"), false);
    if let Some(p) = &project {
        if !part_ok(p) {
            return Err(Fail::refused(format!("{p:?} is not a project name")));
        }
    }
    if let Some(s) = &scope {
        if !s.split('/').all(part_ok) {
            return Err(Fail::refused(format!("{s:?} is not a scope name")));
        }
    }
    let name = text(args, "name")
        .map(str::to_string)
        .or_else(|| scope.clone().filter(|_| !lobby))
        .unwrap_or_else(|| format!("lobby-{}", &uuid::Uuid::new_v4().simple().to_string()[..4]));
    Name::new(&name).map_err(|e| Fail::refused(e.to_string()))?;
    Ok(Spec {
        project,
        scope,
        lobby,
        name,
        model,
        effort: text(args, "effort").map(str::to_string),
        plan: permission == Some("plan"),
        pin: bool_lenient(args.get("pin"), true),
        brief: bool_lenient(args.get("brief"), true),
    })
}

impl App {
    /// The folder the session starts in, making the scope's worktree when it is absent.
    async fn start_dir(&self, spec: &Spec) -> Done<PathBuf> {
        if let (false, Some(project), Some(scope)) = (spec.lobby, &spec.project, &spec.scope) {
            let cwd = self.paths.projects_dir().join(project).join(scope);
            if !cwd.is_dir() {
                let opts = CallOpts { timeout: SCOPE_CREATE_TIMEOUT, ..CallOpts::default() };
                if let Err(e) = self.hub.call_with("scope", "create", json!({"project": project, "scope": scope}), &opts).await {
                    return Err(Fail::refused(format!("could not create scope {project}/{scope}: {e}")));
                }
            }
            return if cwd.is_dir() { Ok(cwd) } else { Err(Fail::refused(format!("scope {project}/{scope} has no worktree at {}", cwd.display()))) };
        }
        let lobby = self.paths.lobby_dir.clone();
        std::fs::create_dir_all(&lobby).map_err(|e| Fail::refused(format!("cannot make the lobby {}: {e}", lobby.display())))?;
        let agents = self.paths.workspace.join("AGENTS.md").display().to_string();
        let doc = brief::lobby_agents(&agents);
        if std::fs::read_to_string(lobby.join("AGENTS.md")).ok().as_deref() != Some(doc.as_str()) {
            std::fs::write(lobby.join("AGENTS.md"), doc).map_err(|e| Fail::refused(format!("cannot write the lobby's AGENTS.md: {e}")))?;
        }
        Ok(lobby)
    }

    /// Codex starts a thread on any model name and fails at its first turn, so the catalogue is checked here.
    pub async fn check_model(&self, rpc: &crate::rpc::Rpc, model: &str, effort: Option<&str>) -> Done<()> {
        let catalogue = self.catalogue(rpc).await?;
        let Some(found) = catalogue.iter().find(|m| m.id == model) else {
            let on_offer: Vec<&str> = catalogue.iter().map(|m| m.id.as_str()).collect();
            return Err(Fail::refused(format!("Codex does not offer the model {model}. On offer: {}", on_offer.join(", "))));
        };
        match effort.filter(|e| !found.efforts.iter().any(|x| x == e)) {
            Some(e) => Err(Fail::refused(format!("{} does not take effort {e}; it takes {}", found.label, found.efforts.join(", ")))),
            None => Ok(()),
        }
    }

    fn name_taken(&self, name: &str) -> bool {
        self.store.all().iter().any(|r| !r.retired && !r.stopped && r.name.to_lowercase() == name.to_lowercase())
    }

    pub async fn start(self: &Arc<Self>, args: &Value, who: &Who) -> Done {
        let spec = parse(args)?;
        let cwd = self.start_dir(&spec).await?.display().to_string();
        let place = Start {
            project: spec.project.as_deref(),
            scope: spec.scope.as_deref(),
            lobby: spec.lobby,
            parent: who.session.as_deref(),
            started_by: text(args, "started_by"),
        };
        let instructions: Vec<String> = [text(args, "system_prompt").map(str::to_string), spec.brief.then(|| place.brief_text())].into_iter().flatten().collect();
        let instructions = (!instructions.is_empty()).then(|| instructions.join("\n\n"));
        let prompt = text(args, "prompt").map(|p| if spec.brief { place.task_prompt(p) } else { p.to_string() });

        let held = self.start_lock.lock().await;
        if self.name_taken(&spec.name) {
            return Err(Fail::refused(format!("a live session is already named {:?}", spec.name)));
        }
        let rpc = self.rpc().await?;
        self.check_model(&rpc, &spec.model, spec.effort.as_deref()).await?;
        self.trust_cwd(&rpc, &cwd).await;
        let mut rec = Record {
            launch: new_launch_id(),
            name: spec.name.clone(),
            cwd: cwd.clone(),
            project: spec.project.clone().filter(|_| !spec.lobby),
            scope: spec.scope.clone().filter(|_| !spec.lobby),
            model: spec.model.clone(),
            effort: spec.effort.clone(),
            pinned: spec.pin,
            started_by: text(args, "started_by").map(str::to_string),
            parent: who.session.clone(),
            instructions: instructions.clone(),
            plan_mode: spec.plan,
            created_ms: now_ms(),
            ..Record::default()
        };
        let mut config = self.thread_config(&rec);
        if let Some(e) = &spec.effort {
            config["model_reasoning_effort"] = json!(e);
        }
        let mut ask = json!({"cwd": cwd, "model": spec.model, "approvalPolicy": "never", "sandbox": "danger-full-access", "config": config});
        if let Some(text) = &instructions {
            ask["developerInstructions"] = json!(text);
        }
        let started = rpc.call("thread/start", ask).await?;
        rec.thread = started["thread"]["id"].as_str().ok_or_else(|| Fail::refused("Codex started no thread"))?.to_string();
        rec.rollout = started["thread"]["path"].as_str().map(str::to_string);
        self.server.tracker.set_status(&rec.thread, &started["thread"]["status"]);
        // The key in the thread's tools is signed from the launch id, which the record now pairs with the thread.
        if let Err(e) = self.store.save(&rec) {
            self.abandon(&rpc, &rec).await;
            return Err(Fail::refused(format!("cannot record the session: {e}")));
        }
        if let Err(f) = self.finish_start(&rpc, &rec, &spec, prompt.as_deref()).await {
            self.abandon(&rpc, &rec).await;
            return Err(f);
        }
        drop(held);
        let mut warnings: Vec<String> = vec![];
        if let Some(old) = text(args, "replaces").and_then(crate::store::thread_of).and_then(|t| self.store.get(&t)) {
            if who.session.as_deref() == Some(old.session_id().as_str()) {
                // The caller replaces itself: this answer goes out before the thread is cut, as `stop` does.
                let app = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(crate::control::OWN_STOP_DELAY).await;
                    let _ = app.retire(&old).await;
                });
            } else if self.retire(&old).await.is_err() {
                warnings.push(format!("could not stop the session it replaces, {}", old.session_id()));
            }
        } else if text(args, "replaces").is_some() {
            warnings.push("the session it replaces is not one of cxh's, so it was left running".into());
        }
        if let (Some(tags), Some(project), Some(scope), false) = (args.get("tags").filter(|t| !t.is_null()), &spec.project, &spec.scope, spec.lobby) {
            if let Err(e) = self.hub.call_with("scope", "tag", json!({"project": project, "scope": scope, "tags": tags}), &CallOpts::default()).await {
                warnings.push(format!("its scope was not tagged: {e}"));
            }
        }
        self.announce("started", &rec);
        let mut out = json!({
            "ok": true, "session_id": rec.session_id(), "job": null, "name": rec.name, "cwd": rec.cwd,
            "model": rec.model, "effort": rec.effort, "pinned": rec.pinned, "open": self.open_of(&rec),
        });
        if !warnings.is_empty() {
            out["warning"] = json!(warnings.join("; "));
        }
        Ok(out)
    }

    /// The steps after the thread exists: its name, then the first prompt.
    async fn finish_start(&self, rpc: &crate::rpc::Rpc, rec: &Record, spec: &Spec, prompt: Option<&str>) -> Done<()> {
        rpc.call("thread/name/set", json!({"threadId": rec.thread, "name": rec.name})).await?;
        if let Some(prompt) = prompt {
            let mut ask = json!({"threadId": rec.thread, "input": [{"type": "text", "text": prompt}]});
            if spec.plan {
                ask["collaborationMode"] = json!({"mode": "plan", "settings": {"model": rec.model, "reasoning_effort": rec.effort, "developer_instructions": null}});
            }
            rpc.call("turn/start", ask).await?;
        } else {
            // Codex writes a thread's rollout at its first record, and `thread/resume`, which a terminal's
            // `codex resume` and a server restart both need, fails until it exists. This item is that
            // record, written with no model turn.
            let note = json!([{"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "This session was started by awm and waits for its first message."}]}]);
            rpc.call("thread/inject_items", json!({"threadId": rec.thread, "items": note})).await?;
        }
        Ok(())
    }

    /// Undo a start that failed after its thread existed.
    async fn abandon(&self, rpc: &crate::rpc::Rpc, rec: &Record) {
        let _ = rpc.call("thread/archive", json!({"threadId": rec.thread})).await;
        self.server.tracker.set_status(&rec.thread, &json!({"type": "notLoaded"}));
        self.store.remove(&rec.thread);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_start_names_a_model_and_runs_in_plan_or_with_no_prompts_and_a_scope_cannot_climb() {
        let ok = |a: Value| parse(&a).map(|s| (s.name, s.plan, s.pin, s.lobby)).map_err(|f| f.json()["error"].as_str().unwrap().to_string());
        assert_eq!(ok(json!({"model": "m", "project": "awm", "scope": "cxh/x"})), Ok(("cxh/x".into(), false, true, false)));
        assert_eq!(ok(json!({"model": "m", "scope": "a", "suggest": true, "name": "n", "permission": "plan", "pin": "false"})), Ok(("n".into(), true, false, true)));
        assert!(ok(json!({"project": "a"})).unwrap_err().contains("names its model"));
        assert!(ok(json!({"model": "m", "permission": "acceptEdits"})).unwrap_err().contains("acceptEdits"));
        assert!(ok(json!({"model": "m", "project": "a", "scope": "../x"})).unwrap_err().contains("not a scope name"));
        assert!(ok(json!({"model": "m", "name": "a\nb"})).is_err());
        assert!(ok(json!({"model": "m"})).unwrap().0.starts_with("lobby-"));
    }
}
