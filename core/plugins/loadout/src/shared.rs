//! The shared layer: the instructions, skills and memory index that every harness gets, read from
//! Claude's files and the workspace.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::paths::Paths;

pub fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Write `bytes` to `path` through a rename, so a reader sees the old file or the new one and a
/// link at `path` is replaced, never followed.
pub fn write_atomic(path: &Path, bytes: &[u8], executable: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_file_name(format!(".{}.loadout", path.file_name().unwrap_or_default().to_string_lossy()));
    std::fs::write(&tmp, bytes)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }))?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The instruction file of `dir` under either of its two names, `AGENTS.md` first.
pub fn instruction_file(dir: &Path) -> Option<PathBuf> {
    ["AGENTS.md", "CLAUDE.md"].iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

/// One file a session loads, with its checksum.
#[derive(Debug, Clone, Serialize)]
pub struct Source {
    pub kind: &'static str,
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: usize,
}

fn source(kind: &'static str, path: PathBuf) -> Option<Source> {
    let bytes = std::fs::read(&path).ok()?;
    Some(Source { kind, sha256: sha256(&bytes), bytes: bytes.len(), path })
}

/// The shared sources a session in `cwd` loads: global instructions, the workspace file, each
/// project file from `cwd` upward, and the memory index.
pub fn sources(paths: &Paths, cwd: Option<&Path>) -> Vec<Source> {
    let mut out: Vec<Source> = vec![];
    out.extend(source("global", paths.global_instructions()));
    out.extend(instruction_file(&paths.workspace).and_then(|p| source("workspace", p)));
    if let Some(cwd) = cwd {
        let mut dir = Some(cwd);
        while let Some(d) = dir {
            if d != paths.workspace && d != paths.claude {
                out.extend(instruction_file(d).and_then(|p| source("project", p)));
            }
            dir = d.parent();
        }
        out.extend(memory_index(&paths.claude, cwd).and_then(|p| source("memory", p)));
    }
    out
}

/// What Codex and the DeepSeek harness read as global instructions: Claude's global file, then
/// the workspace file, which neither harness finds above a project's own folder. None when the
/// node has neither.
pub fn rendered(paths: &Paths) -> Option<String> {
    let global = std::fs::read_to_string(paths.global_instructions()).ok();
    let workspace = instruction_file(&paths.workspace).and_then(|p| std::fs::read_to_string(p).ok());
    let parts: Vec<String> = [global, workspace].into_iter().flatten().map(|t| t.trim_end().to_string()).collect();
    (!parts.is_empty()).then(|| parts.join("\n\n---\n\n") + "\n")
}

/// The skills awm's own deploy writes: `core/skills/*` and each core plugin's `skills/*`.
pub fn deployed_skills(workspace: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut roots = vec![workspace.join("core/skills")];
    if let Ok(plugins) = std::fs::read_dir(workspace.join("core/plugins")) {
        roots.extend(plugins.flatten().map(|p| p.path().join("skills")));
    }
    for root in roots {
        let Ok(dirs) = std::fs::read_dir(root) else { continue };
        out.extend(dirs.flatten().filter(|d| d.path().join("SKILL.md").is_file()).filter_map(|d| d.file_name().into_string().ok()));
    }
    out
}

/// The names of Claude's skill folders. `synced` is another tool's bucket and dotted names are
/// trash.
pub fn skill_names(paths: &Paths) -> Vec<String> {
    let Ok(dirs) = std::fs::read_dir(paths.skills()) else { return vec![] };
    let mut names: Vec<String> = dirs
        .flatten()
        .filter(|d| d.path().join("SKILL.md").is_file())
        .filter_map(|d| d.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && n != "synced")
        .collect();
    names.sort();
    names
}

/// Claude's memory index for a folder: `projects/<slug>/memory/MEMORY.md`, keyed by the git
/// repository's main folder (a bare repository's own folder) and else by `cwd`.
pub fn memory_index(claude: &Path, cwd: &Path) -> Option<PathBuf> {
    let slug = |p: &Path| p.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>();
    git_main(cwd)
        .into_iter()
        .chain([cwd.to_path_buf()])
        .map(|p| claude.join("projects").join(slug(&p)).join("memory/MEMORY.md"))
        .find(|p| p.is_file())
}

/// The main folder of the repository that holds `cwd`: the checkout of a normal repository, or
/// the bare repository of a worktree.
fn git_main(cwd: &Path) -> Option<PathBuf> {
    let dot = cwd.ancestors().map(|d| d.join(".git")).find(|g| g.exists())?;
    let common = if dot.is_dir() {
        dot
    } else {
        let gitdir = std::fs::read_to_string(&dot).ok()?;
        let gitdir = dot.parent()?.join(gitdir.trim().strip_prefix("gitdir:")?.trim());
        let rel = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
        gitdir.join(rel.trim())
    };
    let common = std::fs::canonicalize(&common).unwrap_or(common);
    if common.file_name().is_some_and(|n| n == ".git") { common.parent().map(Path::to_path_buf) } else { Some(common) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::write_file as write;

    #[test]
    fn rendered_is_the_global_file_then_the_workspace_file_under_either_name() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::under(tmp.path());
        assert_eq!(rendered(&p), None);
        write(&p.global_instructions(), "global\n");
        write(&p.workspace.join("CLAUDE.md"), "workspace\n");
        assert_eq!(rendered(&p).unwrap(), "global\n\n---\n\nworkspace\n");
        write(&p.workspace.join("AGENTS.md"), "agents\n");
        assert_eq!(rendered(&p).unwrap(), "global\n\n---\n\nagents\n");
    }

    #[test]
    fn memory_follows_the_bare_repository_of_a_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::under(tmp.path());
        let bare = tmp.path().join("projects/awm/.bare");
        let wt = tmp.path().join("projects/awm/cxh");
        write(&bare.join("worktrees/cxh/commondir"), "../..\n");
        write(&wt.join(".git"), &format!("gitdir: {}\n", bare.join("worktrees/cxh").display()));
        std::fs::create_dir_all(wt.join("src")).unwrap();
        let slug: String = std::fs::canonicalize(&bare).unwrap().to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        assert_eq!(memory_index(&p.claude, &wt.join("src")), None);
        write(&p.claude.join("projects").join(&slug).join("memory/MEMORY.md"), "- note\n");
        assert!(memory_index(&p.claude, &wt.join("src")).unwrap().ends_with(format!("{slug}/memory/MEMORY.md")));
    }

    #[test]
    fn skills_leave_out_the_trash_and_the_synced_bucket() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::under(tmp.path());
        for n in ["debrief", "synced", ".trash", "empty"] {
            if n != "empty" {
                write(&p.skills().join(n).join("SKILL.md"), "x");
            }
        }
        std::fs::create_dir_all(p.skills().join("empty")).unwrap();
        assert_eq!(skill_names(&p), ["debrief"]);
    }
}
