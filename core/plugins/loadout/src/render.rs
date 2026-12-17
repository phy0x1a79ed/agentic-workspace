//! Renders the shared layer where Codex and the DeepSeek harness read it: the global
//! instructions as one file, and each skill as a link to Claude's folder. Claude reads its own
//! files, so it needs nothing rendered.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::paths::Paths;
use crate::shared;

/// The harnesses that have rendered files.
pub const RENDERED: [&str; 2] = ["cx", "ds"];

/// One thing that differs from what loadout would render.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Diff {
    pub harness: &'static str,
    pub path: PathBuf,
    /// `create`, `update`, `replace_link`, `link`, `unlink` or `conflict`.
    pub action: &'static str,
    pub detail: String,
}

fn diff(harness: &'static str, path: &Path, action: &'static str, detail: impl Into<String>) -> Diff {
    Diff { harness, path: path.to_path_buf(), action, detail: detail.into() }
}

/// Bring each installed harness's rendered files in line with the sources. With `write` false it
/// only reports what would change. A harness whose home does not exist is not installed here.
pub fn reconcile(paths: &Paths, write: bool) -> Vec<Diff> {
    let mut diffs = vec![];
    let text = shared::rendered(paths);
    let skills = shared::skill_names(paths);
    for harness in RENDERED {
        let Some(home) = paths.harness_home(harness).filter(|h| h.is_dir()) else { continue };
        let mut found = vec![];
        if let (Some(file), Some(text)) = (paths.rendered(harness), &text) {
            found.extend(instructions(harness, &file, text, write));
        }
        found.extend(links(harness, paths, &home.join("skills"), &skills, write));
        diffs.extend(found);
    }
    diffs
}

fn instructions(harness: &'static str, file: &Path, text: &str, write: bool) -> Option<Diff> {
    let (action, detail) = match std::fs::symlink_metadata(file) {
        Err(_) => ("create", String::new()),
        Ok(m) if m.is_symlink() => ("replace_link", std::fs::read_link(file).map(|t| format!("was a link to {}", t.display())).unwrap_or_default()),
        Ok(m) if m.is_file() => {
            if std::fs::read_to_string(file).is_ok_and(|have| have == text) {
                return None;
            }
            ("update", String::new())
        }
        Ok(_) => return Some(diff(harness, file, "conflict", "not a file")),
    };
    if write {
        // A rename replaces a link itself, where a write would go through it into Claude's file.
        if let Err(e) = shared::write_atomic(file, text.as_bytes(), false) {
            return Some(diff(harness, file, "conflict", format!("write failed: {e}")));
        }
    }
    Some(diff(harness, file, action, detail))
}

/// A link in `dir` per skill, each to Claude's folder of the same name. A link that points at
/// Claude's skills but names no skill now goes. Anything else in `dir` stays.
fn links(harness: &'static str, paths: &Paths, dir: &Path, skills: &[String], write: bool) -> Vec<Diff> {
    let mut out = vec![];
    for name in skills {
        let (link, target) = (dir.join(name), paths.skills().join(name));
        match std::fs::symlink_metadata(&link) {
            Err(_) => {
                if write {
                    if let Err(e) = std::fs::create_dir_all(dir).and_then(|_| symlink(&target, &link)) {
                        out.push(diff(harness, &link, "conflict", format!("link failed: {e}")));
                        continue;
                    }
                }
                out.push(diff(harness, &link, "link", target.display().to_string()));
            }
            Ok(m) if m.is_symlink() && std::fs::read_link(&link).is_ok_and(|t| t == target) => {}
            Ok(m) if m.is_symlink() => out.push(diff(harness, &link, "conflict", "a link to somewhere else; left alone")),
            Ok(_) => out.push(diff(harness, &link, "conflict", "a real file or folder; left alone")),
        }
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let stale = e.file_type().is_ok_and(|t| t.is_symlink())
            && !skills.contains(&name)
            && std::fs::read_link(e.path()).is_ok_and(|t| t.parent() == Some(paths.skills().as_path()));
        if stale {
            if write {
                let _ = std::fs::remove_file(e.path());
            }
            out.push(diff(harness, &e.path(), "unlink", "no such skill in Claude's folder"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::write_file;

    fn node() -> (tempfile::TempDir, Paths) {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::under(tmp.path());
        write_file(&p.global_instructions(), "global\n");
        write_file(&p.workspace.join("AGENTS.md"), "workspace\n");
        write_file(&p.skills().join("debrief/SKILL.md"), "skill v1");
        std::fs::create_dir_all(&p.codex).unwrap();
        std::fs::create_dir_all(&p.dsh).unwrap();
        (tmp, p)
    }

    #[test]
    fn a_change_to_the_source_shows_up_where_each_harness_reads_it() {
        let (_tmp, p) = node();
        // The first run reports and writes nothing, and a link the DeepSeek harness has today is not followed.
        symlink(p.global_instructions(), p.dsh.join("global-instructions.md")).unwrap();
        let first = reconcile(&p, false);
        assert_eq!(first.iter().map(|d| (d.harness, d.action)).collect::<Vec<_>>(), [("cx", "create"), ("cx", "link"), ("ds", "replace_link"), ("ds", "link")]);
        assert!(!p.codex.join("AGENTS.md").exists() && !p.codex.join("skills").exists());

        reconcile(&p, true);
        let want = "global\n\n---\n\nworkspace\n";
        for file in [p.codex.join("AGENTS.md"), p.dsh.join("global-instructions.md")] {
            assert_eq!(std::fs::read_to_string(&file).unwrap(), want);
            assert!(!std::fs::symlink_metadata(&file).unwrap().is_symlink());
        }
        assert_eq!(std::fs::read_to_string(p.global_instructions()).unwrap(), "global\n", "the write went through the link into Claude's file");
        assert!(reconcile(&p, true).is_empty());

        write_file(&p.global_instructions(), "global v2\n");
        write_file(&p.skills().join("debrief/SKILL.md"), "skill v2");
        assert_eq!(reconcile(&p, true).len(), 2);
        assert!(std::fs::read_to_string(p.codex.join("AGENTS.md")).unwrap().starts_with("global v2"));
        assert_eq!(std::fs::read_to_string(p.dsh.join("skills/debrief/SKILL.md")).unwrap(), "skill v2", "the link reaches the edit");
    }

    #[test]
    fn what_loadout_does_not_own_stays() {
        let (_tmp, p) = node();
        write_file(&p.codex.join("skills/debrief/SKILL.md"), "codex's own");
        write_file(&p.codex.join("skills/.system/x/SKILL.md"), "codex's own");
        write_file(&p.skills().join("gone/SKILL.md"), "x");
        reconcile(&p, true);
        std::fs::remove_dir_all(p.skills().join("gone")).unwrap();
        let diffs = reconcile(&p, true);
        assert!(diffs.iter().any(|d| d.harness == "cx" && d.action == "conflict" && d.path.ends_with("skills/debrief")));
        assert!(diffs.iter().any(|d| d.action == "unlink" && d.path.ends_with("skills/gone")));
        assert_eq!(std::fs::read_to_string(p.codex.join("skills/debrief/SKILL.md")).unwrap(), "codex's own");
        assert!(p.codex.join("skills/.system/x/SKILL.md").exists());
        assert!(std::fs::symlink_metadata(p.codex.join("skills/gone")).is_err());
    }

    #[test]
    fn a_harness_that_is_not_installed_gets_nothing() {
        let (_tmp, p) = node();
        std::fs::remove_dir_all(&p.dsh).unwrap();
        reconcile(&p, true);
        assert!(!p.dsh.exists());
    }
}
