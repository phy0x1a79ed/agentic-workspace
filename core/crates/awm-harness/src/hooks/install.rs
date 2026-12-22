//! Puts hook entries into a harness's hook settings, a map of event to entries that Claude Code
//! and Codex write alike. The caller reads, backs up and writes the file.
//!
//! Replace, never add beside: a running session may keep the hook set it read at start, and one
//! that sees both entries fires each hook twice.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{json, Map, Value};

/// One hook: how to run it, what marks an entry as this hook, and where it applies.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Hook {
    pub name: String,
    /// The file in the hooks folder. A hook with none carries its `command`.
    #[serde(default)]
    pub file: Option<String>,
    /// What runs the file, such as `python3 -S`.
    #[serde(default)]
    pub with: String,
    #[serde(default)]
    pub command: String,
    /// Texts that mark an earlier entry of this hook, beside its file and command.
    #[serde(default)]
    pub was: Vec<String>,
    /// Platform code to entries. A hook with none on a platform is taken out there, so a retired
    /// hook keeps its row with no entries.
    #[serde(default)]
    pub entries: BTreeMap<String, Vec<Entry>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Entry {
    pub event: String,
    #[serde(default)]
    pub matcher: Option<String>,
    /// Seconds.
    #[serde(default)]
    pub timeout: Option<u64>,
    /// What follows the command, such as a subcommand.
    #[serde(default)]
    pub args: String,
}

impl Hook {
    /// The shell line of `entry`, with the hook files in `folder`. A file that is absent lets the
    /// call pass: Python exits 2 on a missing script, which a harness reads as a block.
    fn line(&self, entry: &Entry, folder: &str) -> String {
        let args = if entry.args.is_empty() { String::new() } else { format!(" {}", entry.args) };
        match &self.file {
            None => format!("{}{args}", self.command),
            Some(file) => {
                let path = quoted(&format!("{folder}/{file}"));
                let with = if self.with.is_empty() { String::new() } else { format!("{} ", self.with) };
                format!("[ ! -f {path} ] || exec {with}{path}{args}")
            }
        }
    }

    fn runs(&self, hook: &Value) -> bool {
        let Some(line) = hook.get("command").and_then(Value::as_str) else { return false };
        let file = self.file.as_deref().map(|f| format!("/{f}"));
        (!self.command.is_empty() && line.contains(&self.command))
            || file.is_some_and(|f| line.contains(&f))
            || self.was.iter().any(|w| line.contains(w.as_str()))
    }
}

/// `text` in double quotes for the shell.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn inner(item: &Value) -> &[Value] {
    item.get("hooks").and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Puts `want` where the first entry of `hook` was, or at the end, and takes the hook out of
/// every other entry. Each other hook in an entry stays.
fn place(list: &mut Vec<Value>, want: Vec<Value>, hook: &Hook) {
    let mut want = Some(want);
    let mut out = Vec::with_capacity(list.len() + 1);
    for mut item in list.drain(..) {
        if !inner(&item).iter().any(|h| hook.runs(h)) {
            out.push(item);
            continue;
        }
        out.extend(want.take().into_iter().flatten());
        let rest: Vec<Value> = inner(&item).iter().filter(|h| !hook.runs(h)).cloned().collect();
        if !rest.is_empty() {
            item["hooks"] = Value::Array(rest);
            out.push(item);
        }
    }
    out.extend(want.take().into_iter().flatten());
    *list = out;
}

/// Brings `settings` (event to entries) to `hooks` as they apply on `platform`. Answers one
/// `<event> <hook>: added|replaced|removed` per change. An error leaves the caller to write nothing.
pub fn install(settings: &mut Map<String, Value>, hooks: &[Hook], platform: &str, folder: &str) -> Result<Vec<String>, String> {
    let mut changes = vec![];
    for hook in hooks {
        let wanted = hook.entries.get(platform).map_or(&[][..], Vec::as_slice);
        for event in wanted.iter().map(|e| &e.event) {
            settings.entry(event).or_insert_with(|| json!([]));
        }
        for (event, list) in settings.iter_mut() {
            let here: Vec<Value> = wanted
                .iter()
                .filter(|e| e.event == *event)
                .map(|e| {
                    let mut run = json!({"type": "command", "command": hook.line(e, folder)});
                    if let Some(t) = e.timeout {
                        run["timeout"] = json!(t);
                    }
                    match &e.matcher {
                        Some(m) => json!({"matcher": m, "hooks": [run]}),
                        None => json!({"hooks": [run]}),
                    }
                })
                .collect();
            let Value::Array(list) = list else {
                if here.is_empty() {
                    continue;
                }
                return Err(format!("`hooks.{event}` is not a list"));
            };
            let before = list.clone();
            let had = before.iter().flat_map(inner).any(|h| hook.runs(h));
            let what = match (had, here.is_empty()) {
                (_, false) if had => "replaced",
                (_, false) => "added",
                _ => "removed",
            };
            place(list, here, hook);
            if *list != before {
                changes.push(format!("{event} {}: {what}", hook.name));
            }
        }
    }
    Ok(changes)
}

/// The entries in `settings` that no hook of `hooks` accounts for, as `<event>: <command>`.
pub fn unknown(settings: &Map<String, Value>, hooks: &[Hook]) -> Vec<String> {
    let rows = settings.iter().flat_map(|(event, list)| list.as_array().into_iter().flatten().flat_map(inner).map(move |h| (event, h)));
    rows.filter(|(_, h)| !hooks.iter().any(|k| k.runs(h)))
        .map(|(event, h)| format!("{event}: {}", h.get("command").and_then(Value::as_str).unwrap_or("not a command")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Vec<Hook> {
        serde_json::from_value(json!([
            {"name": "estimate", "file": "estimate.py", "with": "python3 -S", "entries": {
                "cc": [{"event": "PreToolUse", "matcher": "Bash", "timeout": 5}, {"event": "PostToolUse", "matcher": "Bash"}],
                "cx": [{"event": "PostToolUse", "matcher": "Bash"}]}},
            {"name": "track", "file": "track.sh", "with": "bash", "entries": {"cc": [{"event": "SubagentStart", "args": "start"}]}},
            {"name": "retired", "file": "retired.py"},
            {"name": "brief", "command": "plug hook brief", "was": ["old-brief.py"], "entries": {"cc": [{"event": "SessionStart"}]}},
        ]))
        .unwrap()
    }

    fn run(command: &str) -> Value {
        json!({"type": "command", "command": command})
    }

    #[test]
    fn an_old_entry_is_replaced_in_place_and_a_foreign_one_stays() {
        let mut doc = json!({
            "PreToolUse": [{"matcher": "Bash", "hooks": [run("python3 -S ~/.claude/hooks/estimate.py"), run("theirs")]}, {"hooks": [run("python3 /h/retired.py")]}],
            "SessionStart": [{"hooks": [run("python3 old-brief.py")]}, {"hooks": [run("last")]}],
        });
        let doc = doc.as_object_mut().unwrap();
        let mut changes = install(doc, &table(), "cc", "/h").unwrap();
        changes.sort();
        assert_eq!(changes, ["PostToolUse estimate: added", "PreToolUse estimate: replaced", "PreToolUse retired: removed", "SessionStart brief: replaced", "SubagentStart track: added"]);
        assert_eq!(doc["PreToolUse"], json!([
            {"matcher": "Bash", "hooks": [{"type": "command", "command": "[ ! -f \"/h/estimate.py\" ] || exec python3 -S \"/h/estimate.py\"", "timeout": 5}]},
            {"matcher": "Bash", "hooks": [run("theirs")]},
        ]));
        assert_eq!(doc["SessionStart"], json!([{"hooks": [run("plug hook brief")]}, {"hooks": [run("last")]}]));
        assert_eq!(doc["SubagentStart"][0]["hooks"][0]["command"], "[ ! -f \"/h/track.sh\" ] || exec bash \"/h/track.sh\" start");
        assert_eq!(install(doc, &table(), "cc", "/h").unwrap(), Vec::<String>::new(), "a second run changes nothing");
        assert_eq!(unknown(doc, &table()), ["PreToolUse: theirs", "SessionStart: last"]);
    }

    #[test]
    fn a_missing_hook_file_lets_the_call_pass() {
        let folder = tempfile::tempdir().unwrap();
        let mut doc = Map::new();
        install(&mut doc, &table(), "cx", folder.path().to_str().unwrap()).unwrap();
        let line = doc["PostToolUse"][0]["hooks"][0]["command"].as_str().unwrap();
        assert!(std::process::Command::new("sh").args(["-c", line]).status().unwrap().success());
        assert_eq!(doc.len(), 1, "only the events this platform hooks: {doc:?}");
    }
}
