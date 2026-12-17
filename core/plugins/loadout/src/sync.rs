//! Keeps Claude's shared files on every node in line with the source node's: the global
//! instructions and the skills, except the skills awm's own deploy writes, which have one writer.
//!
//! The source pushes its files to each follower. A follower overwrites a file only when the file
//! is as the last sync left it. A file someone edited here, or one that differed before any
//! sync, stays and is reported until the source's next push adopts it. Each overwrite keeps the
//! replaced copy and logs the difference.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context as _};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::paths::Paths;
use crate::shared::{self, sha256};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Relative to Claude's home: `CLAUDE.md` or `skills/<name>/...`.
    pub path: String,
    pub sha256: String,
    #[serde(default)]
    pub executable: bool,
}

/// One file as a push carries it: its entry and its bytes, base64 encoded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pushed {
    #[serde(flatten)]
    pub entry: Entry,
    #[serde(default)]
    pub b64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Step {
    pub path: String,
    /// `create`, `update`, `remove`, `edited` (changed here since the last sync), `differs`
    /// (differs, and no sync has seen it) or `linked` (a link, which sync leaves alone).
    pub action: &'static str,
}

impl Step {
    /// Whether the step leaves the local file as it is.
    pub fn kept(&self) -> bool {
        matches!(self.action, "edited" | "differs" | "linked")
    }
}

/// The files this node serves as the source.
pub fn manifest(paths: &Paths) -> Vec<Entry> {
    let mut out = vec![];
    entry(&paths.claude, "CLAUDE.md", &mut out);
    let deployed = shared::deployed_skills(&paths.workspace);
    for name in shared::skill_names(paths).into_iter().filter(|n| !deployed.contains(n)) {
        walk(&paths.claude, &format!("skills/{name}"), &mut out);
    }
    out
}

fn entry(root: &Path, rel: &str, out: &mut Vec<Entry>) {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join(rel);
    let Ok(meta) = std::fs::symlink_metadata(&path) else { return };
    if !meta.is_file() {
        return;
    }
    if let Ok(bytes) = std::fs::read(&path) {
        out.push(Entry { path: rel.into(), sha256: sha256(&bytes), executable: meta.permissions().mode() & 0o111 != 0 });
    }
}

fn walk(root: &Path, rel: &str, out: &mut Vec<Entry>) {
    let Ok(dir) = std::fs::read_dir(root.join(rel)) else { return };
    let mut names: Vec<String> = dir.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    names.sort();
    for name in names {
        let child = format!("{rel}/{name}");
        match std::fs::symlink_metadata(root.join(&child)) {
            Ok(m) if m.is_dir() => walk(root, &child, out),
            Ok(m) if m.is_file() => entry(root, &child, out),
            _ => {}
        }
    }
}

/// The checksum of what a manifest lists, which changes when any served file does.
pub fn digest(entries: &[Entry]) -> String {
    sha256(serde_json::to_string(entries).unwrap_or_default().as_bytes())
}

/// The files this node serves, with their bytes: what a push carries. A file that vanishes
/// between listing and reading is left out.
pub fn payload(paths: &Paths) -> Vec<Pushed> {
    let engine = base64::engine::general_purpose::STANDARD;
    manifest(paths)
        .into_iter()
        .filter_map(|entry| std::fs::read(paths.claude.join(&entry.path)).ok().map(|b| Pushed { b64: Some(engine.encode(b)), entry }))
        .collect()
}

/// Which files an adoption covers.
#[derive(Debug, Clone, Default)]
pub struct Adopt(Vec<String>);

impl Adopt {
    /// `["all"]` covers every file, and any other list covers the paths it names.
    pub fn new(paths: Vec<String>) -> Self {
        Self(paths)
    }

    pub fn any(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn paths(&self) -> &[String] {
        &self.0
    }

    fn covers(&self, path: &str) -> bool {
        self.0.iter().any(|p| p == "all" || p == path)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    /// The checksum of each file as the last sync left it.
    base: BTreeMap<String, String>,
}

fn state_file(paths: &Paths) -> PathBuf {
    paths.state.join("sync.json")
}

fn load(paths: &Paths) -> State {
    std::fs::read(state_file(paths)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Whether `rel` is a path this sync may write: `CLAUDE.md`, or a file in a skill folder.
fn allowed(rel: &str) -> bool {
    let p = Path::new(rel);
    p.components().all(|c| matches!(c, Component::Normal(_)))
        && (rel == "CLAUDE.md" || (rel.starts_with("skills/") && p.components().count() >= 3))
}

/// The state of `rel` here: its checksum, or None when absent, or `Err` when a link stands in the way.
fn local(paths: &Paths, rel: &str) -> Result<Option<String>, ()> {
    let mut at = paths.claude.clone();
    let parts: Vec<&str> = rel.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.is_symlink() => return Err(()),
            Ok(m) if i + 1 == parts.len() => return if m.is_file() { Ok(std::fs::read(&at).ok().map(|b| sha256(&b))) } else { Err(()) },
            Ok(_) => {}
            Err(_) => return Ok(None),
        }
    }
    Ok(None)
}

fn plan(paths: &Paths, remote: &[Entry], base: &BTreeMap<String, String>, adopt: &Adopt) -> Vec<Step> {
    let mut steps = vec![];
    let mut step = |path: &str, action| steps.push(Step { path: path.into(), action });
    for r in remote {
        match local(paths, &r.path) {
            Err(()) => step(&r.path, "linked"),
            Ok(None) => step(&r.path, "create"),
            Ok(Some(l)) if l == r.sha256 => {}
            Ok(Some(l)) if base.get(&r.path) == Some(&l) || adopt.covers(&r.path) => step(&r.path, "update"),
            Ok(Some(_)) => step(&r.path, if base.contains_key(&r.path) { "edited" } else { "differs" }),
        }
    }
    for (path, was) in base.iter().filter(|(p, _)| !remote.iter().any(|r| &r.path == *p)) {
        match local(paths, path) {
            Ok(Some(l)) if l == *was || adopt.covers(path) => step(path, "remove"),
            Ok(Some(_)) => step(path, "edited"),
            _ => {}
        }
    }
    steps
}

/// The lines added and removed going from `old` to `new`, counted as a multiset: a moved line counts as neither.
fn changed_lines(old: &str, new: &str) -> (usize, usize) {
    fn missing_from(a: &str, b: &str) -> usize {
        let mut have: BTreeMap<&str, usize> = BTreeMap::new();
        b.lines().for_each(|l| *have.entry(l).or_default() += 1);
        a.lines()
            .filter(|l| match have.get_mut(l) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    false
                }
                _ => true,
            })
            .count()
    }
    (missing_from(new, old), missing_from(old, new))
}

/// Take the files a push carries. With `write` false it only plans. Returns every step that is not a no-op.
pub fn receive(paths: &Paths, pushed: Vec<Pushed>, write: bool, adopt: &Adopt) -> anyhow::Result<Vec<Step>> {
    if let Some(bad) = pushed.iter().find(|p| !allowed(&p.entry.path)) {
        bail!("the push lists a path sync does not write: {}", bad.entry.path);
    }
    let deployed = shared::deployed_skills(&paths.workspace);
    let is_deployed = |path: &str| path.split('/').nth(1).is_some_and(|n| deployed.contains(n));
    let (entries, sent): (Vec<Entry>, Vec<Option<String>>) = pushed.into_iter().filter(|p| !is_deployed(&p.entry.path)).map(|p| (p.entry, p.b64)).unzip();
    let mut state = load(paths);
    // A skill that awm's deploy took over has one writer now, and sync forgets it.
    state.base.retain(|p, _| !is_deployed(p));
    let steps = plan(paths, &entries, &state.base, adopt);
    if !write {
        return Ok(steps);
    }
    let engine = base64::engine::general_purpose::STANDARD;
    let mut bytes: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for step in steps.iter().filter(|s| matches!(s.action, "create" | "update")) {
        let at = entries.iter().position(|e| e.path == step.path);
        let b64 = at.and_then(|i| sent[i].as_deref()).with_context(|| format!("the push has no bytes for {}", step.path))?;
        bytes.insert(step.path.clone(), engine.decode(b64).context("a pushed file")?);
    }
    // Nothing is written until every file the push carries is the one it listed.
    for (path, b) in &bytes {
        if entries.iter().find(|e| &e.path == path).map(|e| e.sha256.as_str()) != Some(sha256(b).as_str()) {
            bail!("the push sent {path} with the wrong checksum");
        }
    }
    let mut log = vec![];
    let applied = apply(paths, &steps, &entries, &bytes, &mut state, &mut log);
    // The state follows what is on disk, so a failed write leaves the files that landed in line with it.
    for e in &entries {
        if local(paths, &e.path) == Ok(Some(e.sha256.clone())) {
            state.base.insert(e.path.clone(), e.sha256.clone());
        }
    }
    std::fs::create_dir_all(&paths.state)?;
    shared::write_atomic(&state_file(paths), &serde_json::to_vec_pretty(&state)?, false)?;
    append_log(paths, &log)?;
    applied?;
    Ok(steps)
}

/// Carry out the steps that change a file, keeping each replaced copy and noting each change in `log`.
fn apply(paths: &Paths, steps: &[Step], entries: &[Entry], bytes: &BTreeMap<String, Vec<u8>>, state: &mut State, log: &mut Vec<Value>) -> anyhow::Result<()> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    for s in steps.iter().filter(|s| !s.kept()) {
        let file = paths.claude.join(&s.path);
        let old = std::fs::read(&file).ok();
        if let Some(old) = &old {
            let keep = paths.state.join("previous").join(&stamp).join(&s.path);
            shared::write_atomic(&keep, old, false).with_context(|| format!("keeping the previous {}", s.path))?;
        }
        let entry = entries.iter().find(|e| e.path == s.path);
        match (s.action, entry, bytes.get(&s.path)) {
            ("remove", _, _) => {
                std::fs::remove_file(&file)?;
                state.base.remove(&s.path);
            }
            (_, Some(e), Some(new)) => {
                shared::write_atomic(&file, new, e.executable).with_context(|| format!("writing {}", s.path))?;
                state.base.insert(s.path.clone(), e.sha256.clone());
            }
            _ => continue,
        }
        let new = bytes.get(&s.path).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
        let (added, removed) = changed_lines(&old.as_ref().map(|o| String::from_utf8_lossy(o).into_owned()).unwrap_or_default(), &new);
        log.push(json!({"at": chrono::Local::now().to_rfc3339(), "path": s.path, "action": s.action, "from": old.as_deref().map(sha256), "to": entry.map(|e| &e.sha256), "lines_added": added, "lines_removed": removed, "previous": old.is_some().then(|| format!("previous/{stamp}/{}", s.path))}));
    }
    Ok(())
}

fn append_log(paths: &Paths, lines: &[Value]) -> std::io::Result<()> {
    use std::io::Write;
    if lines.is_empty() {
        return Ok(());
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(paths.state.join("sync.log"))?;
    lines.iter().try_for_each(|l| writeln!(f, "{l}"))
}

/// Note what the latest push brought, or why it failed, for `check`.
pub fn record(paths: &Paths, source: &str, outcome: Result<&[Step], &str>, wrote: bool) {
    let mut note = json!({"at": chrono::Local::now().to_rfc3339(), "source": source, "wrote": wrote});
    match outcome {
        Ok(steps) => note["steps"] = json!(steps),
        Err(e) => note["error"] = json!(e),
    }
    let _ = std::fs::create_dir_all(&paths.state).and_then(|_| shared::write_atomic(&paths.state.join("last-sync.json"), note.to_string().as_bytes(), false));
}

/// What the latest sync found, or null.
pub fn last(paths: &Paths) -> Value {
    std::fs::read(paths.state.join("last-sync.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::write_file;

    fn nodes() -> (tempfile::TempDir, Paths, Paths) {
        let tmp = tempfile::tempdir().unwrap();
        let (mizar, altair) = (Paths::under(&tmp.path().join("mizar")), Paths::under(&tmp.path().join("altair")));
        write_file(&mizar.global_instructions(), "global v1\n");
        write_file(&mizar.skills().join("debrief/SKILL.md"), "debrief v1\n");
        write_file(&mizar.skills().join("debrief/stack.py"), "print(1)\n");
        write_file(&mizar.skills().join("release-train/SKILL.md"), "mizar's copy\n");
        write_file(&mizar.workspace.join("core/skills/release-train/SKILL.md"), "released\n");
        write_file(&altair.workspace.join("core/skills/release-train/SKILL.md"), "released\n");
        (tmp, mizar, altair)
    }

    #[test]
    fn an_edit_on_the_second_node_survives_a_sync_and_is_reported() {
        let (_tmp, mizar, altair) = nodes();
                let none = Adopt::default();

        // Before any sync a node that differs keeps its file. A node without the file takes the source's.
        write_file(&altair.global_instructions(), "altair's older copy\n");
        let steps = receive(&altair, payload(&mizar), true, &none).unwrap();
        assert_eq!(steps.iter().map(|s| (s.path.as_str(), s.action)).collect::<Vec<_>>(), [("CLAUDE.md", "differs"), ("skills/debrief/SKILL.md", "create"), ("skills/debrief/stack.py", "create")]);
        assert_eq!(std::fs::read_to_string(altair.global_instructions()).unwrap(), "altair's older copy\n");
        assert!(!altair.skills().join("release-train").exists(), "the deploy owns that skill");

        // Adopting takes the source's file, and the replaced copy is kept and logged.
        receive(&altair, payload(&mizar), true, &Adopt::new(vec!["CLAUDE.md".into()])).unwrap();
        assert_eq!(std::fs::read_to_string(altair.global_instructions()).unwrap(), "global v1\n");
        let log = std::fs::read_to_string(altair.state.join("sync.log")).unwrap();
        assert!(log.contains("\"path\":\"CLAUDE.md\"") && log.contains("\"lines_added\":1") && log.contains("previous/"), "{log}");
        let kept = std::fs::read_dir(altair.state.join("previous")).unwrap().next().unwrap().unwrap().path();
        assert_eq!(std::fs::read_to_string(kept.join("CLAUDE.md")).unwrap(), "altair's older copy\n");

        // The source moves on: an untouched file follows, an edited one stays and is reported.
        write_file(&mizar.global_instructions(), "global v2\n");
        write_file(&mizar.skills().join("debrief/SKILL.md"), "debrief v2\n");
        assert!(receive(&altair, payload(&mizar), true, &none).unwrap().iter().all(|s| s.action == "update"));
        assert_eq!(std::fs::read_to_string(altair.global_instructions()).unwrap(), "global v2\n");
        write_file(&altair.skills().join("debrief/SKILL.md"), "debrief, edited on altair\n");
        write_file(&mizar.skills().join("debrief/SKILL.md"), "debrief v3\n");
        write_file(&mizar.global_instructions(), "global v3\n");
        let steps = receive(&altair, payload(&mizar), true, &none).unwrap();
        assert_eq!(steps.iter().map(|s| (s.path.as_str(), s.action)).collect::<Vec<_>>(), [("CLAUDE.md", "update"), ("skills/debrief/SKILL.md", "edited")]);
        assert_eq!(std::fs::read_to_string(altair.skills().join("debrief/SKILL.md")).unwrap(), "debrief, edited on altair\n");

        // A file the source drops goes only while it is as the last sync left it.
        std::fs::remove_file(mizar.skills().join("debrief/stack.py")).unwrap();
        let steps = receive(&altair, payload(&mizar), true, &none).unwrap();
        assert!(steps.iter().any(|s| s.path.ends_with("stack.py") && s.action == "remove"));
        assert!(!altair.skills().join("debrief/stack.py").exists());

        // A skill that awm's deploy takes over is forgotten, and the file the deploy wrote stays.
        receive(&altair, payload(&mizar), true, &Adopt::new(vec!["skills/debrief/SKILL.md".into()])).unwrap();
        assert!(load(&altair).base.contains_key("skills/debrief/SKILL.md"));
        for node in [&mizar, &altair] {
            write_file(&node.workspace.join("core/skills/debrief/SKILL.md"), "released\n");
        }
        write_file(&altair.skills().join("debrief/SKILL.md"), "released\n");
        let steps = receive(&altair, payload(&mizar), true, &none).unwrap();
        assert!(steps.iter().all(|s| !s.path.starts_with("skills/debrief")), "{steps:?}");
        assert_eq!(std::fs::read_to_string(altair.skills().join("debrief/SKILL.md")).unwrap(), "released\n");
        assert!(load(&altair).base.keys().all(|p| !p.starts_with("skills/debrief")));
    }

    #[test]
    fn a_report_only_run_writes_nothing() {
        let (_tmp, mizar, altair) = nodes();
        let steps = receive(&altair, payload(&mizar), false, &Adopt::default()).unwrap();
        assert_eq!(steps.len(), 3);
        assert!(!altair.claude.exists() && !altair.state.exists());
    }

    /// The push with one file's bytes spoiled.
    fn spoiled(source: &Paths) -> Vec<Pushed> {
        let mut got = payload(source);
        got.iter_mut().filter(|f| f.entry.path.ends_with("stack.py")).for_each(|f| f.b64 = Some(base64::engine::general_purpose::STANDARD.encode("spoiled")));
        got
    }

    #[test]
    fn a_link_a_bad_path_or_a_bad_file_never_leaves_a_half_sync() {
        let (tmp, mizar, altair) = nodes();
        std::fs::create_dir_all(altair.skills()).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, altair.skills().join("debrief")).unwrap();
        let steps = receive(&altair, payload(&mizar), true, &Adopt::default()).unwrap();
        assert!(steps.iter().any(|s| s.path == "skills/debrief/SKILL.md" && s.action == "linked"));
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
        std::fs::remove_file(altair.skills().join("debrief")).unwrap();

        // One bad file in the batch stops the push before it writes any.
        let err = receive(&altair, spoiled(&mizar), true, &Adopt::default()).unwrap_err();
        assert!(err.to_string().contains("stack.py"), "{err}");
        assert!(!altair.skills().join("debrief").exists());

        // A write that fails half way keeps the files that landed in line with the saved state.
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt;
            let folder = altair.skills().join("debrief");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
            assert!(receive(&altair, payload(&mizar), true, &Adopt::default()).is_err());
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(load(&altair).base.get("CLAUDE.md"), manifest(&mizar).iter().find(|e| e.path == "CLAUDE.md").map(|e| &e.sha256));
            let steps = receive(&altair, payload(&mizar), true, &Adopt::default()).unwrap();
            assert_eq!(steps.iter().map(|s| s.action).collect::<Vec<_>>(), ["create", "create"], "{steps:?}");
        }

        let evil = Pushed { entry: Entry { path: "skills/../../x".into(), sha256: "0".into(), executable: false }, b64: Some(String::new()) };
        assert!(receive(&altair, vec![evil], true, &Adopt::default()).is_err());
    }
}
