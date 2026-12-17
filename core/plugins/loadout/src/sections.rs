//! The harness and model sections of a session's context, and the memory index that the harnesses
//! without Claude's memory get at a start.
//!
//! Both kinds are tracked files in the plugin's folder, so they ship with a release:
//!
//! - `harness/<code>.md` is the harness section: how Claude's tool names map to the harness's own.
//!   It is plain text, and a harness with no file gets none.
//! - `corrections/<name>.md` is one model correction: a YAML front matter between `---` lines,
//!   then the text the model reads. The front matter names `model` (an id of the harness's
//!   catalogue, or a list of ids, each with `*` as a wildcard), `version` (the model version the
//!   behaviour was seen on), `behaviour` (what went wrong), `parity` (the parity check that shows
//!   the correction helps), and optionally `harness` (a list of platform codes, default all) and
//!   `hook` (the row of the hook table that pairs with it). A body may be empty when a hook does
//!   the whole job.

use std::path::{Path, PathBuf};

use awm_harness::contract::context::{Context, ContextAsk, Section};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::paths::Paths;
use crate::shared::{self, sha256};

/// What a model change answers when the new model has no corrections and others exist.
const NO_CORRECTIONS: &str = "Ignore the model-specific corrections given earlier.";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Front {
    model: OneOrMany,
    version: String,
    behaviour: String,
    parity: String,
    #[serde(default)]
    harness: Vec<String>,
    #[serde(default)]
    hook: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug)]
pub struct Correction {
    pub name: String,
    models: Vec<String>,
    harnesses: Vec<String>,
    pub version: String,
    pub parity: String,
    pub hook: Option<String>,
    pub text: String,
    pub sha256: String,
}

impl Correction {
    fn applies(&self, harness: &str, model: &str) -> bool {
        (self.harnesses.is_empty() || self.harnesses.iter().any(|h| h == harness)) && self.models.iter().any(|p| glob(p, model))
    }
}

fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (first, rest) = (parts[0], &parts[1..]);
    let Some(mut at) = text.strip_prefix(first).map(|t| text.len() - t.len()) else { return false };
    if rest.is_empty() {
        return text == first;
    }
    for (i, part) in rest.iter().enumerate() {
        if i == rest.len() - 1 {
            return text.len() - at >= part.len() && text.ends_with(part);
        }
        match text[at..].find(part) {
            Some(found) => at += found + part.len(),
            None => return false,
        }
    }
    true
}

fn parse(name: &str, raw: &str) -> Result<Correction, String> {
    let rest = raw.strip_prefix("---\n").ok_or("no front matter")?;
    let (front, body) = rest.split_once("\n---").ok_or("front matter does not end")?;
    let front: Front = serde_yaml::from_str(front).map_err(|e| e.to_string())?;
    let models = match front.model {
        OneOrMany::One(m) => vec![m],
        OneOrMany::Many(m) => m,
    };
    if models.is_empty() || [&front.version, &front.behaviour, &front.parity].iter().any(|f| f.trim().is_empty()) {
        return Err("model, version, behaviour and parity must all say something".into());
    }
    Ok(Correction {
        name: name.into(),
        models,
        harnesses: front.harness,
        version: front.version,
        parity: front.parity,
        hook: front.hook,
        text: body.trim().to_string(),
        sha256: sha256(raw.as_bytes()),
    })
}

/// Every correction of the plugin's folder, and the files that did not parse as `(name, why)`.
pub fn corrections(plugin: &Path) -> (Vec<Correction>, Vec<(String, String)>) {
    let Ok(dir) = std::fs::read_dir(plugin.join("corrections")) else { return (vec![], vec![]) };
    let mut files: Vec<PathBuf> = dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "md")).collect();
    files.sort();
    let (mut ok, mut bad) = (vec![], vec![]);
    for f in files {
        let name = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        match std::fs::read_to_string(&f).map_err(|e| e.to_string()).and_then(|raw| parse(&name, &raw)) {
            Ok(c) => ok.push(c),
            Err(why) => bad.push((name, why)),
        }
    }
    (ok, bad)
}

/// The harness section: its text and its section row, or None.
fn harness_section(plugin: &Path, harness: &str) -> Option<(Section, String)> {
    let raw = std::fs::read_to_string(plugin.join("harness").join(format!("{harness}.md"))).ok()?;
    let text = raw.trim().to_string();
    (!text.is_empty()).then(|| (Section { layer: "harness".into(), name: harness.into(), sha256: sha256(raw.as_bytes()) }, text))
}

/// The first lines of the memory index of the session's folder, with the folder that holds the
/// notes it names.
fn memory_section(paths: &Paths, cwd: &str) -> Option<(Section, String)> {
    let index = shared::memory_index(&paths.claude, Path::new(cwd))?;
    let raw = std::fs::read_to_string(&index).ok()?;
    let lines: Vec<&str> = raw.lines().take(200).collect();
    let text = format!("Notes from earlier sessions in this folder. The index is below; each note is a file in {}.\n\n{}", index.parent()?.display(), lines.join("\n"));
    Some((Section { layer: "memory".into(), name: index.display().to_string(), sha256: sha256(raw.as_bytes()) }, text))
}

/// The sections a session of `ask` reads. A `model` event needs the model's corrections alone.
/// Claude loads its own memory, so `cc` gets none.
pub fn context(paths: &Paths, ask: &ContextAsk) -> Context {
    let model_event = ask.event == "model";
    let mut found: Vec<(Section, String)> = vec![];
    if !model_event {
        found.extend(harness_section(&paths.plugin, &ask.harness));
        if ask.harness != "cc" {
            found.extend(memory_section(paths, &ask.cwd));
        }
    }
    if let Some(model) = ask.model.as_deref() {
        let (all, _) = corrections(&paths.plugin);
        let for_harness = |c: &Correction| c.harnesses.is_empty() || c.harnesses.contains(&ask.harness);
        let others = all.iter().any(|c| for_harness(c) && !c.applies(&ask.harness, model));
        let mine: Vec<_> = all.into_iter().filter(|c| c.applies(&ask.harness, model) && !c.text.is_empty()).collect();
        // The session may still hold the text of its previous model, and loadout cannot tell.
        if model_event && mine.is_empty() && others {
            found.push((Section { layer: "model".into(), name: "none".into(), sha256: sha256(NO_CORRECTIONS.as_bytes()) }, NO_CORRECTIONS.into()));
        }
        found.extend(mine.into_iter().map(|c| (Section { layer: "model".into(), name: c.name, sha256: c.sha256 }, c.text)));
    }
    Context { text: found.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n\n"), sections: found.into_iter().map(|(s, _)| s).collect() }
}

/// What `check` shows of the correction files.
pub fn describe(plugin: &Path) -> Value {
    let (all, bad) = corrections(plugin);
    json!({
        "corrections": all.iter().map(|c| json!({"name": c.name, "models": c.models, "harnesses": c.harnesses, "version": c.version, "parity": c.parity, "hook": c.hook, "sha256": c.sha256})).collect::<Vec<_>>(),
        "unreadable": bad.iter().map(|(n, why)| json!({"name": n, "why": why})).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::write_file;

    const EXAMPLE: &str = include_str!("../tests/example-correction.md");

    fn ask(harness: &str, model: &str, event: &str) -> ContextAsk {
        ContextAsk { harness: harness.into(), model: Some(model.into()), event: event.into(), ..ContextAsk::default() }
    }

    #[test]
    fn wildcards_match_whole_ids() {
        assert!(glob("gpt-5*", "gpt-5.6-luna") && glob("*-luna", "gpt-5.6-luna") && glob("gpt-*-luna", "gpt-5.6-luna"));
        assert!(glob("a", "a") && !glob("a", "ab") && !glob("gpt-*", "x-gpt-1") && !glob("a*b", "a"));
    }

    #[test]
    fn a_correction_follows_its_model_and_a_model_change_needs_it_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::under(tmp.path());
        write_file(&p.plugin.join("harness/cx.md"), "Codex tools.\n");
        write_file(&p.plugin.join("corrections/example-model.md"), EXAMPLE);
        write_file(&p.plugin.join("corrections/broken.md"), "no front matter");

        let start = context(&p, &ask("cx", "gpt-5.6-luna", "start"));
        assert_eq!(start.sections.iter().map(|s| (s.layer.as_str(), s.name.as_str())).collect::<Vec<_>>(), [("harness", "cx"), ("model", "example-model")]);
        assert!(start.text.starts_with("Codex tools.\n\nWhen "), "{}", start.text);

        let model = context(&p, &ask("cx", "gpt-5.6-luna", "model"));
        assert_eq!(model.sections.len(), 1);
        assert!(!model.text.contains("Codex tools"));

        // A model with none, after corrections exist, cancels what the last one left in context.
        let none = context(&p, &ask("cx", "o3", "model"));
        assert_eq!((none.text.as_str(), none.sections[0].name.as_str()), ("Ignore the model-specific corrections given earlier.", "none"));
        assert!(context(&p, &ask("cx", "o3", "start")).text.starts_with("Codex tools."));
        assert!(!context(&p, &ask("cx", "o3", "start")).text.contains("Ignore"));
        assert!(context(&p, &ask("cc", "o3", "model")).sections.is_empty(), "the file is not for cc");

        // The same file, another model, a harness the file leaves out.
        assert_eq!(context(&p, &ask("cx", "claude-opus-4-8", "start")).sections.len(), 2);
        assert_eq!(context(&p, &ask("cx", "o3", "start")).sections.len(), 1);
        assert_eq!(context(&p, &ask("cc", "gpt-5.6-luna", "start")).sections.len(), 0);
        assert_eq!(describe(&p.plugin)["unreadable"][0]["name"], "broken");
    }

    #[test]
    fn memory_reaches_the_harnesses_that_have_none_of_their_own() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::under(tmp.path());
        let cwd = tmp.path().join("work");
        std::fs::create_dir_all(&cwd).unwrap();
        let slug: String = cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        write_file(&p.claude.join("projects").join(&slug).join("memory/MEMORY.md"), "- [a](a.md) — a note\n");
        let mut a = ask("cx", "m", "start");
        a.cwd = cwd.display().to_string();
        let got = context(&p, &a);
        assert_eq!(got.sections[0].layer, "memory");
        assert!(got.text.contains("- [a](a.md) — a note"));
        a.harness = "cc".into();
        assert!(context(&p, &a).sections.is_empty());
        a.harness = "cx".into();
        a.event = "model".into();
        assert!(context(&p, &a).sections.is_empty());
    }
}
