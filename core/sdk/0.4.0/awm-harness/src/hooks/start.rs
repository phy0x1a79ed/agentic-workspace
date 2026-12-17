//! What a session reads when it starts and after a compact: its scope's brief, and the text
//! `loadout` holds for its harness and model.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;

use super::hub::Hub;
use crate::contract::context::{Context, ContextAsk};

/// The brief and the context share a hook budget of 6 seconds.
const BRIEF_TIMEOUT: Duration = Duration::from_millis(3000);
const CONTEXT_TIMEOUT: Duration = Duration::from_millis(1500);

/// `(project, scope)` of the git worktree under a `projects/` folder that holds `cwd`, or None.
pub fn scope_of(cwd: &str) -> Option<(String, String)> {
    let path = fs::canonicalize(cwd).unwrap_or_else(|_| PathBuf::from(cwd));
    let text = path.to_string_lossy().into_owned();
    let parts: Vec<&str> = text.split('/').collect();
    let root = parts.iter().rposition(|p| *p == "projects")? + 1;
    let mut here = path;
    loop {
        let here_text = here.to_string_lossy().into_owned();
        let rel: Vec<&str> = here_text.split('/').skip(root).collect();
        if rel.len() < 2 || rel[0].starts_with('.') {
            return None;
        }
        if here.join(".git").exists() {
            return Some((rel[0].to_string(), rel[1..].join("/")));
        }
        here = here.parent()?.to_path_buf();
    }
}

fn brief_line(hub: &dyn Hub, cwd: &str) -> Option<String> {
    let (project, scope) = scope_of(cwd)?;
    let got = hub.call_as_plugin("journal", "brief_read", &json!({"project": project, "scope": scope}), BRIEF_TIMEOUT).ok()?;
    got["brief"]["line"].as_str().filter(|l| !l.is_empty()).map(str::to_string)
}

/// The harness and model sections for `ask`, or None when `loadout` has none or does not answer:
/// the session then runs on its shared files alone.
pub fn sections(hub: &dyn Hub, ask: &ContextAsk) -> Option<String> {
    let got = hub.call_as_plugin("loadout", "context", &json!(ask), CONTEXT_TIMEOUT).ok()?;
    let context: Context = serde_json::from_value(got).ok()?;
    Some(context.text).filter(|t| !t.is_empty())
}

/// All of it, for the session `ask` describes.
pub fn context(hub: &dyn Hub, ask: &ContextAsk) -> Option<String> {
    let parts: Vec<String> = [brief_line(hub, &ask.cwd), sections(hub, ask)].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// `text` as the answer of a hook on `event`, such as `SessionStart`.
pub fn answer(event: &str, text: &str) -> String {
    json!({"hookSpecificOutput": {"hookEventName": event, "additionalContext": text}}).to_string()
}

#[cfg(test)]
mod tests {
    use super::super::hub::tests::FakeHub;
    use super::super::hub::PostError;
    use super::*;

    fn ask(cwd: &std::path::Path) -> ContextAsk {
        ContextAsk { harness: "cx".into(), model: Some("gpt".into()), cwd: cwd.display().to_string(), ..ContextAsk::default() }
    }

    #[test]
    fn a_session_in_a_scope_gets_its_brief_then_its_sections() {
        let tmp = tempfile::tempdir().unwrap();
        let wt = tmp.path().join("ws/projects/awm/redux/harness");
        fs::create_dir_all(wt.join("src")).unwrap();
        fs::write(wt.join(".git"), "gitdir: x").unwrap();
        let hub = FakeHub::new(|name, _| match name {
            "journal.brief_read" => Ok(json!({"brief": {"line": "The brief."}})),
            _ => Ok(json!({"ok": true, "text": "The sections.", "sections": []})),
        });
        assert_eq!(context(&hub, &ask(&wt.join("src"))).unwrap(), "The brief.\n\nThe sections.");
        let calls = hub.calls.borrow();
        assert_eq!(calls[0].1, json!({"project": "awm", "scope": "redux/harness"}));
        assert_eq!((&calls[1].1["harness"], &calls[1].1["model"]), (&json!("cx"), &json!("gpt")));
        assert!(calls.iter().map(|c| c.3).sum::<Duration>() < Duration::from_secs(5), "the hook has 6 s");
        drop(calls);
        assert_eq!(context(&hub, &ask(tmp.path())).unwrap(), "The sections.", "outside a scope");
        let down = FakeHub::new(|_, _| Err(PostError::Timeout));
        assert_eq!(context(&down, &ask(&wt)), None, "a session starts without either");
    }
}
