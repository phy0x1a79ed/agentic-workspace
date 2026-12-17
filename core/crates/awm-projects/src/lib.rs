//! Where a project's folder is.
//!
//! A project sits in `<workspace>/projects/`, or in `<workspace>/private/projects/` once it moved
//! out of sight. Only this crate knows that there are two folders. A project
//! that moved may leave a link at its old path.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Projects {
    open: PathBuf,
    private: PathBuf,
}

impl Projects {
    pub fn of(workspace: &Path) -> Self {
        Self { open: workspace.join("projects"), private: workspace.join("private").join("projects") }
    }

    /// Where the project sits in the private folder, or in `projects/`, whether or not it is there.
    pub fn place(&self, project: &str, private: bool) -> PathBuf {
        if private { &self.private } else { &self.open }.join(project)
    }

    /// The project's folder. A project that does not exist belongs in `projects/`.
    pub fn dir(&self, project: &str) -> PathBuf {
        let private = self.place(project, true);
        if private.is_dir() && !private.is_symlink() { private } else { self.place(project, false) }
    }

    pub fn bare(&self, project: &str) -> PathBuf {
        self.dir(project).join(".bare")
    }

    /// Where a scope's worktree goes.
    pub fn scope(&self, project: &str, scope: &str) -> PathBuf {
        self.dir(project).join(scope)
    }

    /// Every project's folder, by name.
    pub fn all(&self) -> BTreeMap<String, PathBuf> {
        [&self.open, &self.private]
            .into_iter()
            .filter_map(|root| std::fs::read_dir(root).ok())
            .flat_map(|entries| entries.flatten())
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .map(|name| (name.clone(), self.dir(&name)))
            .collect()
    }

    /// `<project>, <scope>` of a directory inside a project. The scope is the deepest enclosing
    /// directory that holds a `.git`, else the directory's own path below the project.
    pub fn scope_of(&self, cwd: &Path) -> Option<(String, String)> {
        let cwd = cwd.canonicalize().ok()?;
        [&self.open, &self.private].into_iter().find_map(|root| {
            let root = root.canonicalize().ok()?;
            let parts: Vec<String> = cwd.strip_prefix(&root).ok()?.iter().map(|c| c.to_string_lossy().into_owned()).collect();
            if parts.len() < 2 {
                return None;
            }
            let depth = (2..=parts.len()).rev().find(|&d| root.join(parts[..d].join("/")).join(".git").exists()).unwrap_or(parts.len());
            Some((parts[0].clone(), parts[1..depth].join("/")))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_found_in_either_folder_and_through_the_link_it_left() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().canonicalize().unwrap();
        for d in ["projects/open/dev/src", "projects/open/dev/x/src", "private/projects/hid/group/one/src", "private/projects/hid/loose/a"] {
            std::fs::create_dir_all(ws.join(d)).unwrap();
        }
        for wt in ["projects/open/dev", "projects/open/dev/x", "private/projects/hid/group/one"] {
            std::fs::write(ws.join(wt).join(".git"), "gitdir: x\n").unwrap();
        }
        let at = Projects::of(&ws);
        let scope = |rel: &str| at.scope_of(&ws.join(rel)).map(|(p, s)| format!("{p}/{s}"));
        let check = || {
            assert_eq!(at.dir("open"), ws.join("projects/open"));
            assert_eq!(at.dir("hid"), ws.join("private/projects/hid"));
            assert_eq!(at.dir("new"), ws.join("projects/new"));
            assert_eq!(at.all(), [("hid".to_string(), at.dir("hid")), ("open".to_string(), at.dir("open"))].into());
            assert_eq!(scope("projects/open/dev/src").as_deref(), Some("open/dev"));
            assert_eq!(scope("projects/open/dev/x/src").as_deref(), Some("open/dev/x"), "the nested worktree wins");
            assert_eq!(scope("private/projects/hid/group/one/src").as_deref(), Some("hid/group/one"));
            assert_eq!(scope("private/projects/hid/loose/a").as_deref(), Some("hid/loose/a"), "under no worktree: its own path");
            assert_eq!(scope("private/projects/hid"), None);
            assert_eq!(scope("private"), None);
        };
        check();
        std::os::unix::fs::symlink(ws.join("private/projects/hid"), ws.join("projects/hid")).unwrap();
        check();
        assert_eq!(scope("projects/hid/group/one/src").as_deref(), Some("hid/group/one"));

        std::os::unix::fs::symlink(ws.join("projects/open"), ws.join("private/projects/open")).unwrap();
        check();
    }
}
