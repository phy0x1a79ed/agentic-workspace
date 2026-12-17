//! `check`: what each harness really loads, with checksums, so that a session on any harness can
//! be compared with the others by the same list.

use std::path::Path;

use awm_harness::contract::context::ContextAsk;
use serde_json::{json, Value};

use crate::paths::Paths;
use crate::{render, sections, shared, sync};

/// Codex stops reading project instructions at this many bytes unless `config.toml` raises it.
const CODEX_DEFAULT_LIMIT: u64 = 32 * 1024;
/// The DeepSeek harness's instruction loader truncates at this many bytes.
const DS_LIMIT: u64 = 64 * 1024;

pub struct Node<'a> {
    pub name: &'a str,
    pub source: &'a str,
    pub writing: bool,
    /// The source's last push to each follower, or null on a follower.
    pub pushes: Value,
}

pub fn check(paths: &Paths, node: &Node, cwd: Option<&str>, model: Option<&str>) -> Value {
    let found = shared::sources(paths, cwd.map(Path::new));
    let pending = render::reconcile(paths, false);
    let skills: Vec<Value> = shared::skill_names(paths)
        .iter()
        .map(|n| json!({"name": n, "sha256": std::fs::read(paths.skills().join(n).join("SKILL.md")).map(|b| shared::sha256(&b)).ok()}))
        .collect();
    let harnesses: serde_json::Map<String, Value> = ["cc", "cx", "ds"]
        .into_iter()
        .map(|h| (h.to_string(), harness(paths, h, cwd, model, &pending)))
        .collect();
    json!({
        "node": node.name,
        "source": node.source,
        "writing": node.writing,
        "cwd": cwd,
        "sources": found,
        "skills": skills,
        "harnesses": harnesses,
        "pending": pending,
        "sync": sync::last(paths),
        "pushes": node.pushes,
        "corrections": sections::describe(&paths.plugin),
    })
}

fn harness(paths: &Paths, code: &str, cwd: Option<&str>, model: Option<&str>, pending: &[render::Diff]) -> Value {
    let home = paths.harness_home(code).map(|h| h.is_dir()).unwrap_or(false);
    let ask = ContextAsk { harness: code.into(), model: model.map(String::from), cwd: cwd.unwrap_or_default().into(), event: "start".into(), ..ContextAsk::default() };
    let context = sections::context(paths, &ask);
    let mut out = json!({
        "installed": home,
        "sections": context.sections,
        "hooks": hooks(paths, code),
    });
    if code == "cc" {
        let global = std::fs::read(paths.global_instructions()).ok();
        out["instructions"] = json!({
            "path": paths.global_instructions(),
            "sha256": global.as_deref().map(shared::sha256),
            "note": "Claude reads this file, the workspace file, each project file and its memory index itself.",
        });
        out["skills"] = json!({"folder": paths.skills(), "note": "Claude reads this folder itself."});
        return out;
    }
    let file = paths.rendered(code).unwrap_or_default();
    let want = shared::rendered(paths);
    let have = std::fs::read(&file).ok();
    let in_sync = have.is_some() && have.as_deref() == want.as_deref().map(str::as_bytes);
    let limit = if code == "cx" { codex_limit(paths) } else { DS_LIMIT };
    let bytes = have.as_ref().map(|b| b.len() as u64);
    out["instructions"] = json!({
        "path": file,
        "sha256": have.as_deref().map(shared::sha256),
        "expected_sha256": want.as_deref().map(|w| shared::sha256(w.as_bytes())),
        "in_sync": in_sync,
        "bytes": bytes,
        "limit": limit,
        "over_limit": bytes.is_some_and(|b| b > limit),
        "is_link": std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_symlink()),
    });
    let mine = |action: &str| -> Vec<String> {
        pending
            .iter()
            .filter(|d| d.harness == code && d.action == action && d.path.starts_with(paths.harness_home(code).unwrap_or(Path::new("/")).join("skills")))
            .filter_map(|d| d.path.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect()
    };
    let (missing, conflicts) = (mine("link"), mine("conflict"));
    let linked: Vec<String> = shared::skill_names(paths).into_iter().filter(|n| !missing.contains(n) && !conflicts.contains(n)).collect();
    out["skills"] = json!({"linked": linked, "missing": missing, "conflicts": conflicts});
    out
}

/// `project_doc_max_bytes` of Codex's `config.toml`, or Codex's default.
fn codex_limit(paths: &Paths) -> u64 {
    std::fs::read_to_string(paths.codex.join("config.toml"))
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let (key, value) = l.split_once('=')?;
                (key.trim() == "project_doc_max_bytes").then(|| value.trim().replace('_', "").parse().ok()).flatten()
            })
        })
        .unwrap_or(CODEX_DEFAULT_LIMIT)
}

/// The hook entries a harness's settings file holds, with a checksum of the list, the entries
/// that appear twice and the hook files that are missing.
fn hooks(paths: &Paths, code: &str) -> Value {
    let Some(file) = paths.hooks(code) else { return Value::Null };
    let Some(root) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
        return json!({"path": file, "found": false});
    };
    let events = root.get("hooks").unwrap_or(&root);
    let mut entries: Vec<Value> = vec![];
    for (event, list) in events.as_object().into_iter().flatten() {
        for group in list.as_array().into_iter().flatten() {
            for hook in group["hooks"].as_array().into_iter().flatten() {
                if let Some(command) = hook["command"].as_str() {
                    entries.push(json!({"event": event, "matcher": group["matcher"], "command": command}));
                }
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let duplicates: Vec<&Value> = entries.iter().filter(|e| !seen.insert(e.to_string())).collect();
    let mut missing: Vec<String> = entries
        .iter()
        .filter_map(|e| e["command"].as_str())
        .flat_map(|c| c.split(|ch: char| ch.is_whitespace() || "\"'".contains(ch)))
        .filter(|t| t.starts_with('/') && [".py", ".sh", ".mjs", ".js"].iter().any(|x| t.ends_with(x)) && !Path::new(t).exists())
        .map(String::from)
        .collect();
    missing.sort();
    missing.dedup();
    json!({
        "path": file,
        "found": true,
        "count": entries.len(),
        "sha256": shared::sha256(Value::Array(entries.clone()).to_string().as_bytes()),
        "duplicates": duplicates,
        "missing_files": missing,
        "entries": entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::write_file;

    #[test]
    fn every_harness_lists_the_same_sources_and_says_what_it_really_loads() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::under(tmp.path());
        write_file(&p.global_instructions(), "global\n");
        write_file(&p.workspace.join("AGENTS.md"), "ws\n");
        write_file(&p.skills().join("debrief/SKILL.md"), "s");
        write_file(&p.plugin.join("harness/cx.md"), "Codex tools.");
        write_file(&p.codex.join("config.toml"), "model = \"x\"\nproject_doc_max_bytes = 131_072\n");
        write_file(&p.claude.join("settings.json"), r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"python3 /nope/guard.py"},{"type":"command","command":"python3 /nope/guard.py"}]}]}}"#);
        std::fs::create_dir_all(&p.dsh).unwrap();
        let node = Node { name: "mizar", source: "mizar", writing: false, pushes: Value::Null };

        let before = check(&p, &node, Some(p.workspace.to_str().unwrap()), Some("gpt-5.6-luna"));
        assert_eq!(before["sources"].as_array().unwrap().iter().map(|s| s["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["global", "workspace"]);
        assert_eq!(before["harnesses"]["cx"]["instructions"]["in_sync"], false);
        assert_eq!(before["harnesses"]["cx"]["instructions"]["limit"], 131072);
        assert_eq!(before["harnesses"]["cx"]["skills"]["missing"][0], "debrief");
        assert_eq!(before["harnesses"]["cc"]["hooks"]["count"], 2);
        assert_eq!(before["harnesses"]["cc"]["hooks"]["duplicates"].as_array().unwrap().len(), 1);
        assert_eq!(before["harnesses"]["cc"]["hooks"]["missing_files"][0], "/nope/guard.py");
        assert_eq!(before["harnesses"]["cx"]["sections"][0]["name"], "cx");

        render::reconcile(&p, true);
        let after = check(&p, &node, None, None);
        for h in ["cx", "ds"] {
            assert_eq!(after["harnesses"][h]["instructions"]["in_sync"], true, "{h}");
            assert_eq!(after["harnesses"][h]["skills"]["linked"][0], "debrief");
        }
        assert_eq!(after["harnesses"]["cx"]["instructions"]["sha256"], after["harnesses"]["ds"]["instructions"]["sha256"]);
        assert_eq!(after["pending"].as_array().unwrap().len(), 0);
    }
}
