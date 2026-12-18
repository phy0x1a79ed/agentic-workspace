//! The hooks dsh gives the fork's Claude Code bridge, run as `dsh hook <name>`: blocking work with
//! no tokio runtime and an exit 0 on every path, so a hook never costs a session a turn.
//!
//! The bridge reads `$DSH_HOME/hooks.json` once, when the fork starts. dsh writes that file from
//! its own three hooks and the tracked table (`core/hooks/table.json`), replacing an entry in
//! place and never adding one beside it.

use std::path::Path;
use std::time::Duration;

use awm_harness::contract::context::ContextAsk;
use awm_harness::contract::keys::Keys;
use awm_harness::hooks::cap::subagent_cap;
use awm_harness::hooks::hub::{level, HttpHub, Hub};
use awm_harness::hooks::install::{install, unknown, Entry, Hook};
use awm_harness::hooks::{card, epoch_now, payload as object, start};
use serde_json::{json, Map, Value};

use crate::paths::Paths;
use crate::records::{Phase, Records};
use crate::sessions::{card_todos, r9, PLATFORM};

/// The hooks dsh writes itself: `(name, entries as (event, matcher, timeout))`.
const OWN: [(&str, &[(&str, Option<&str>, u64)]); 3] = [
    ("context", &[("UserPromptSubmit", None, 8)]),
    ("report", &[("PostToolUse", Some("todo_write|exit_plan_mode"), 20)]),
    ("cap", &[("PreToolUse", Some("subagent"), 10), ("SubagentStart", None, 10), ("SubagentStop", None, 10)]),
];

/// The command of hook `name`: `"<AWM_DIR>/bin/dsh" hook <name>`.
pub fn command(awm_dir: &Path, name: &str) -> String {
    format!("\"{}/bin/dsh\" hook {name}", awm_dir.display())
}

fn own(awm_dir: &Path) -> Vec<Hook> {
    OWN.iter()
        .map(|&(name, entries)| Hook {
            name: format!("dsh-{name}"),
            command: command(awm_dir, name),
            was: vec![format!("dsh hook {name}")],
            entries: [(
                PLATFORM.to_string(),
                entries
                    .iter()
                    .map(|&(event, matcher, timeout)| Entry {
                        event: event.into(),
                        matcher: matcher.map(str::to_string),
                        timeout: Some(timeout),
                        args: "2>/dev/null || true".into(),
                    })
                    .collect(),
            )]
            .into(),
            ..Hook::default()
        })
        .collect()
}

/// The tracked hooks of this release. None on a checkout without them.
fn tracked(folder: &Path) -> Result<Vec<Hook>, String> {
    let table = folder.join("table.json");
    match std::fs::read(&table) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", table.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("{}: {e}", table.display())),
    }
}

/// Write the fork's hook file from dsh's hooks and the table. The file holds a bare event map,
/// which the bridge reads as it reads a settings file's `hooks`. It never fails: an error stops
/// the write and lands in `error`.
pub fn reconcile(paths: &Paths, awm_dir: &Path) -> Value {
    let file = paths.hooks_file();
    let folder = paths.hooks_dir();
    let out = (|| -> Result<Value, String> {
        let mut hooks = own(awm_dir);
        hooks.extend(tracked(&folder)?);
        let mut doc: Map<String, Value> = match std::fs::read(&file) {
            Ok(b) => match serde_json::from_slice::<Value>(&b).map_err(|e| format!("{}: {e}", file.display()))? {
                Value::Object(mut m) => match m.remove("hooks") {
                    Some(Value::Object(inner)) => inner,
                    _ => m,
                },
                _ => return Err(format!("{} is not an object", file.display())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let changes = install(&mut doc, &hooks, PLATFORM, &folder.display().to_string())?;
        let foreign = unknown(&doc, &hooks);
        if !changes.is_empty() || !file.exists() {
            std::fs::create_dir_all(file.parent().unwrap_or(Path::new("/"))).map_err(|e| e.to_string())?;
            let mut tmp = tempfile::NamedTempFile::new_in(file.parent().unwrap_or(Path::new("/"))).map_err(|e| e.to_string())?;
            std::io::Write::write_all(&mut tmp, &serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            tmp.persist(&file).map_err(|e| e.to_string())?;
        }
        Ok(json!({"changes": changes, "unknown": foreign}))
    })();
    match out {
        Ok(mut v) => {
            v["file"] = json!(file);
            v
        }
        Err(error) => {
            tracing::warn!("dsh: hooks not written: {error}");
            json!({"file": file, "error": error})
        }
    }
}

/// `dsh hook context` on a UserPromptSubmit payload: the scope brief and the loadout sections
/// when a prompt is the first of a start, the first after a compact, or the first after a model
/// change, and nothing on every other prompt. The record says which; dsh's `start`, `set` and
/// the compaction's end make it.
pub fn context(input: &[u8], hub: &dyn Hub, records: &Records) -> Option<String> {
    let payload = object(input)?;
    let fork_id = payload.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    let cwd = payload.get("cwd").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    let sid = r9(fork_id)?;
    // Read first: most prompts have nothing due and cost no write.
    let rec = match records.get(&sid) {
        Some(rec) => rec,
        None => records.update(&sid, fork_id, |rec| rec.clone()),
    };
    if rec.phase == Some(Phase::Parked) {
        // A prompt from the fork's own page wakes a parked session.
        records.update(&sid, fork_id, |rec| rec.phase = Some(Phase::Live));
    }
    let (due, model, extra) = (rec.due.clone()?, rec.model, rec.extra_context);
    let ask = ContextAsk { harness: PLATFORM.into(), model: model.clone(), cwd: cwd.into(), session_id: Some(sid.clone()), event: due.clone() };
    let loaded = if due == "model" { start::sections(hub, &ask) } else { start::context(hub, &ask) }?;
    // The due mark goes only once the fetch returned text, and only to the prompt that clears it:
    // a failed fetch leaves it for the next prompt, and two prompts that fetched together do not
    // both inject.
    let taken = records.update(&sid, fork_id, |rec| {
        let taken = rec.due.as_deref() == Some(due.as_str());
        if taken {
            rec.due = None;
            rec.sent_model = model.clone();
        }
        taken
    });
    if !taken {
        return None;
    }
    let extra = extra.filter(|_| due != "model");
    let parts: Vec<String> = [Some(loaded), extra].into_iter().flatten().collect();
    Some(start::answer("UserPromptSubmit", &parts.join("\n\n")))
}

/// `dsh hook report` on a PostToolUse payload of `todo_write` or `exit_plan_mode`: the card's
/// todos, and an approved plan.
pub fn report(input: &[u8], hub: &dyn Hub) -> Option<String> {
    let payload = object(input)?;
    let sid = r9(payload.get("session_id").and_then(Value::as_str)?)?;
    let input = payload.get("tool_input").cloned().unwrap_or(Value::Null);
    match payload.get("tool_name").and_then(Value::as_str)? {
        "todo_write" => card::todos(hub, &sid, &card_todos(input.get("todos")?)),
        "exit_plan_mode" => {
            let answer = payload.get("tool_response").map(|r| r.as_str().map_or_else(|| r.to_string(), str::to_string)).unwrap_or_default();
            if answer.contains("Plan approved") {
                card::plan_approved(hub, &sid, input.get("plan").and_then(Value::as_str).unwrap_or_default());
            }
        }
        _ => {}
    }
    None
}

/// The session that started the subagent session `child`, from the fork's list.
fn parent_of(port: u16, token: &str, child: &str) -> Option<String> {
    let client = reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().ok()?;
    let body = json!({"type": "client-request", "rpcId": "dsh-hook", "method": "session.list", "payload": {}});
    let url = format!("http://127.0.0.1:{port}/api/session.list");
    let got: Value = client.post(url).header(crate::fork::TOKEN_HEADER, token).json(&body).send().ok()?.json().ok()?;
    got.pointer("/result/value/items")?.as_array()?.iter().find(|i| i["sessionId"] == child)?["parentSessionId"].as_str().map(str::to_string)
}

/// `dsh hook cap`: the subagent cap. A SubagentStart or SubagentStop payload names the child
/// session, so the hook counts it against its parent.
pub fn cap(input: &[u8], hub: &dyn Hub, dir: &Path, port: u16, token: &str) -> Option<String> {
    let mut payload = object(input)?;
    let own = payload.get("session_id").and_then(Value::as_str)?.to_string();
    let counted = match payload.get("hook_event_name").and_then(Value::as_str) {
        Some("SubagentStart" | "SubagentStop") => parent_of(port, token, &own).unwrap_or(own),
        _ => own,
    };
    payload.insert("session_id".into(), json!(r9(&counted)?));
    subagent_cap(&payload, &["subagent"], dir, epoch_now, || level(hub))
}

/// Put the payload session's own key in the environment, where `HttpHub` reads it, so the
/// gateway answers for that session and its trust level counts. The fork's hooks run without
/// the variable. Only a session dsh has a record of gets a key: no record, no claim.
pub fn sign_in(paths: &Paths, input: &[u8]) {
    let Some(sid) = object(input).and_then(|p| r9(p.get("session_id")?.as_str()?)) else { return };
    if Records::new(paths.records_dir()).get(&sid).is_none() || !paths.secret_file().is_file() {
        return;
    }
    if let Ok(keys) = Keys::open(&paths.secret_file()) {
        std::env::set_var(awm_proto::native::SESSION_KEY_ENV, keys.sign(&sid));
    }
}

pub fn dispatch(name: &str, input: &[u8]) -> Option<String> {
    let paths = Paths::from_env();
    sign_in(&paths, input);
    let hub = HttpHub::here("dsh");
    match name {
        "context" => context(input, &hub, &Records::new(paths.records_dir())),
        "report" => report(input, &hub),
        "cap" => cap(input, &hub, &paths.subagents_dir(), paths.port, &crate::fork::token(&paths.api_token_file()).unwrap_or_default()),
        _ => None,
    }
}

/// `dsh hook <name>`: read stdin, print what the hook answers, and exit 0.
pub fn main(name: &str) -> i32 {
    let name = name.to_string();
    awm_harness::hooks::main(move |input| dispatch(&name, input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use awm_harness::hooks::hub::PostError;
    use std::cell::RefCell;
    use std::time::Duration;

    struct FakeHub(RefCell<Vec<(String, Value)>>);

    impl Hub for FakeHub {
        fn invoke(&self, _: &str, _: &Value, _: u32, _: Duration) -> Result<Value, PostError> {
            Err(PostError::Failed("no gateway".into()))
        }
        fn call_as_plugin(&self, tool: &str, verb: &str, args: &Value, _: Duration) -> Result<Value, PostError> {
            self.0.borrow_mut().push((format!("{tool}.{verb}"), args.clone()));
            match (tool, verb) {
                ("loadout", "context") => Ok(json!({"text": format!("sections for {} on {}", args["event"], args["model"]), "sections": []})),
                ("journal", _) => Ok(json!({"brief": {"line": "the scope brief"}})),
                _ => Ok(json!({})),
            }
        }
    }

    fn prompt(cwd: &Path) -> Vec<u8> {
        json!({"session_id": crate::fixtures::FORK, "cwd": cwd, "hook_event_name": "UserPromptSubmit", "prompt": "hi"}).to_string().into_bytes()
    }

    #[test]
    fn the_first_prompt_carries_the_context_once_and_a_model_change_only_its_sections() {
        let dir = tempfile::tempdir().unwrap();
        let records = Records::new(dir.path().join("records"));
        let hub = FakeHub(RefCell::default());
        let cwd = dir.path().join("projects/awm/cxh-dsh");
        std::fs::create_dir_all(cwd.join(".git")).unwrap();
        records.update(crate::fixtures::R9, crate::fixtures::FORK, |r| {
            r.model = Some("m1".into());
            r.extra_context = Some("worker brief".into());
        });
        let text = |out: Option<String>| serde_json::from_str::<Value>(&out.unwrap()).unwrap()["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string();
        let first = text(context(&prompt(&cwd), &hub, &records));
        assert_eq!(first, "the scope brief\n\nsections for \"start\" on \"m1\"\n\nworker brief");
        assert!(context(&prompt(&cwd), &hub, &records).is_none(), "a second prompt carries nothing");
        let file = dir.path().join("records").join(format!("{}.json", crate::fixtures::R9));
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        context(&prompt(&cwd), &hub, &records);
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), written, "a prompt with nothing due writes nothing");
        records.update(crate::fixtures::R9, crate::fixtures::FORK, |r| r.phase = Some(Phase::Parked));
        context(&prompt(&cwd), &hub, &records);
        assert_eq!(records.get(crate::fixtures::R9).unwrap().phase, Some(Phase::Live), "a prompt from the fork's page wakes a parked session");
        records.update(crate::fixtures::R9, crate::fixtures::FORK, |r| {
            r.model = Some("m2".into());
            r.due = Some("model".into());
        });
        assert_eq!(text(context(&prompt(&cwd), &hub, &records)), "sections for \"model\" on \"m2\"");
        records.update(crate::fixtures::R9, crate::fixtures::FORK, |r| r.due = Some("compact".into()));
        assert!(text(context(&prompt(&cwd), &hub, &records)).ends_with("worker brief"), "a compact brings the worker brief back");
    }

    /// A hub that can be down, and that lets a second prompt run in the middle of the first one's fetch.
    struct Flaky<'a> {
        inner: FakeHub,
        down: std::cell::Cell<bool>,
        meanwhile: RefCell<Option<Box<dyn FnOnce() + 'a>>>,
    }

    impl Hub for Flaky<'_> {
        fn invoke(&self, name: &str, args: &Value, pid: u32, t: Duration) -> Result<Value, PostError> {
            self.inner.invoke(name, args, pid, t)
        }
        fn call_as_plugin(&self, tool: &str, verb: &str, args: &Value, t: Duration) -> Result<Value, PostError> {
            if self.down.get() {
                return Err(PostError::Failed("no gateway".into()));
            }
            if let Some(other) = self.meanwhile.borrow_mut().take() {
                other();
            }
            self.inner.call_as_plugin(tool, verb, args, t)
        }
    }

    #[test]
    fn a_failed_fetch_keeps_the_context_due_and_two_prompts_together_deliver_it_once() {
        let dir = tempfile::tempdir().unwrap();
        let records = Records::new(dir.path().join("records"));
        let cwd = dir.path().join("projects/awm/cxh-dsh");
        std::fs::create_dir_all(cwd.join(".git")).unwrap();
        let (sid, fork) = (crate::fixtures::R9, crate::fixtures::FORK);
        records.update(sid, fork, |r| r.due = Some("start".into()));
        let hub = Flaky { inner: FakeHub(RefCell::default()), down: true.into(), meanwhile: RefCell::default() };
        assert!(context(&prompt(&cwd), &hub, &records).is_none());
        assert_eq!(records.get(sid).unwrap().due.as_deref(), Some("start"), "the failed fetch left it for the next prompt");
        hub.down.set(false);
        assert!(context(&prompt(&cwd), &hub, &records).is_some());
        assert_eq!(records.get(sid).unwrap().due, None);
        records.update(sid, fork, |r| r.due = Some("compact".into()));
        let second = std::cell::Cell::new(None);
        let racing = Flaky { inner: FakeHub(RefCell::default()), down: false.into(), meanwhile: RefCell::default() };
        *racing.meanwhile.borrow_mut() = Some(Box::new(|| second.set(Some(context(&prompt(&cwd), &FakeHub(RefCell::default()), &records).is_some()))));
        let first = context(&prompt(&cwd), &racing, &records).is_some();
        assert_eq!((first, second.get()), (false, Some(true)), "the prompt that cleared it delivered it, and the other did not repeat it");
    }

    #[test]
    fn todos_and_an_approved_plan_reach_the_card() {
        let hub = FakeHub(RefCell::default());
        let sid = crate::fixtures::FORK;
        let todo = json!({"session_id": sid, "tool_name": "todo_write", "tool_input": {"todos": [{"content": "a", "status": "in_progress"}]}});
        report(todo.to_string().as_bytes(), &hub);
        let plan = |answer: &str| json!({"session_id": sid, "tool_name": "exit_plan_mode", "tool_input": {"plan": "# P"}, "tool_response": answer});
        report(plan("The user rejected the plan").to_string().as_bytes(), &hub);
        report(plan("Plan approved. Go.").to_string().as_bytes(), &hub);
        let calls: Vec<_> = hub.0.borrow().iter().map(|(n, a)| (n.clone(), a.clone())).collect();
        assert_eq!(calls[0], ("operations.hook_todos".into(), json!({"session_id": crate::fixtures::R9, "items": [{"id": "1", "subject": "a", "status": "in_progress"}]})));
        assert_eq!(calls.iter().filter(|c| c.0 == "operations.hook_plan_approved").count(), 1);
    }

    #[test]
    fn the_hook_file_replaces_in_place_keeps_foreign_entries_and_a_missing_file_blocks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path(), 1);
        std::fs::create_dir_all(paths.hooks_dir()).unwrap();
        std::fs::write(paths.hooks_dir().join("table.json"),
            r#"[{"name":"est","file":"est.py","with":"python3 -S","entries":{"ds":[{"event":"PreToolUse","matcher":"bash","timeout":5}]}}]"#).unwrap();
        std::fs::create_dir_all(&paths.home).unwrap();
        std::fs::write(paths.hooks_file(), r#"{"hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "theirs"}]}]}}"#).unwrap();
        let first = reconcile(&paths, dir.path());
        assert!(first["error"].is_null(), "{first}");
        assert_eq!(first["unknown"], json!(["PreToolUse: theirs"]));
        let doc: Value = serde_json::from_slice(&std::fs::read(paths.hooks_file()).unwrap()).unwrap();
        let commands = |event: &str| -> Vec<String> {
            doc[event].as_array().unwrap().iter().flat_map(|g| g["hooks"].as_array().unwrap().iter()).map(|h| h["command"].as_str().unwrap().to_string()).collect()
        };
        let pre = commands("PreToolUse");
        assert_eq!(pre.len(), 3, "theirs, the cap and the estimate: {pre:?}");
        assert!(pre.iter().any(|c| c.contains("hook cap") && c.ends_with("2>/dev/null || true")));
        assert_eq!(commands("UserPromptSubmit").len(), 1);
        let missing = pre.iter().find(|c| c.contains("est.py")).unwrap();
        assert!(std::process::Command::new("sh").args(["-c", missing]).status().unwrap().success(), "est.py is absent and the call passes");
        assert!(reconcile(&paths, dir.path())["changes"].as_array().unwrap().is_empty(), "a second run changes nothing");
    }

    #[test]
    fn a_trusted_session_is_not_capped_and_an_untrusted_one_is() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path(), 1);
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        let keys = Keys::open(&paths.secret_file()).unwrap();
        Records::new(paths.records_dir()).update(crate::fixtures::R9, crate::fixtures::FORK, |_| ());
        // reflection's answer: the level of the session the key names, untrusted without one.
        struct Gateway(Keys);
        impl Hub for Gateway {
            fn invoke(&self, name: &str, _: &Value, _: u32, _: Duration) -> Result<Value, PostError> {
                assert_eq!(name, "reflection_whoami");
                let key = std::env::var(awm_proto::native::SESSION_KEY_ENV).unwrap_or_default();
                let trusted = self.0.verify(&key) == Some(crate::fixtures::R9);
                Ok(json!({"result": {"trust": if trusted { "trusted" } else { "untrusted" }}}))
            }
            fn call_as_plugin(&self, _: &str, _: &str, _: &Value, _: Duration) -> Result<Value, PostError> {
                Ok(json!({}))
            }
        }
        let hub = Gateway(keys);
        let counters = dir.path().join("subagents");
        let other = "session-11111111-1111-4111-8111-111111111111";
        let event = |sid: &str, name: &str, agent: &str| {
            json!({"session_id": sid, "hook_event_name": name, "tool_name": "subagent", "agent_id": agent}).to_string().into_bytes()
        };
        for sid in [crate::fixtures::FORK, other] {
            for n in 0..5 {
                assert!(cap(&event(sid, "SubagentStart", &format!("a{n}")), &hub, &counters, 1, "").is_none());
            }
        }
        std::env::remove_var(awm_proto::native::SESSION_KEY_ENV);
        let ask = |sid: &str| {
            let input = event(sid, "PreToolUse", "");
            sign_in(&paths, &input);
            let out = cap(&input, &hub, &counters, 1, "");
            std::env::remove_var(awm_proto::native::SESSION_KEY_ENV);
            out
        };
        assert!(ask(crate::fixtures::FORK).is_none(), "a session dsh knows signs in, and its trust lifts the cap");
        let denied = ask(other).expect("a session dsh has no record of stays untrusted and is capped");
        assert!(denied.contains("deny") && denied.contains("at most 5"), "{denied}");
    }
}
