//! Move a project between `projects/` and the private folder, with everything that records its
//! path: git's worktree links, the scope rows, the private marks and the data cache settings.

use std::path::{Path, PathBuf};

use awm_plugin_sdk::privacy;
use awm_store::rusqlite::params;
use serde_json::{json, Value};

use crate::{db, path_str, Fail, Op};

fn moved(path: &Path, from: &Path, to: &Path) -> PathBuf {
    path.strip_prefix(from).map_or_else(|_| path.to_path_buf(), |rel| to.join(rel))
}

impl Op {
    /// Put the project's folder in the private folder, or back in `projects/`. With `link`, the
    /// old path stays as a link to the new one; a later call without it removes the link.
    pub fn relocate(&self, project: &str, private: bool, link: bool) -> Result<Value, Fail> {
        let (from, to) = (self.paths.projects.place(project, !private), self.paths.projects.place(project, private));
        if !self.paths.bare(project).is_dir() {
            return Err(Fail::not_found(format!("Project '{project}' not found")));
        }
        self.locked(project, || {
            if private {
                self.mark_place(project, &from, &to)?;
            }
            let here = self.paths.projects.dir(project) == to;
            if !here {
                self.move_project(project, &from, &to)?;
            }
            let os = |e: std::io::Error| crate::os_fail(&e, &from);
            match (from.is_symlink(), link) {
                (false, true) => std::os::unix::fs::symlink(&to, &from).map_err(os)?,
                (true, false) => std::fs::remove_file(&from).map_err(os)?,
                _ => {}
            }
            Ok(json!({"project": project, "path": path_str(&to), "moved": !here, "link": link.then(|| path_str(&from))}))
        })
    }

    /// Cover the new place by the project's marks as well as the old one, whose transcripts keep
    /// the old path in their names.
    fn mark_place(&self, project: &str, from: &Path, to: &Path) -> Result<(), Fail> {
        let clashes = self.slug_collisions(project, to)?;
        if !clashes.is_empty() {
            return Err(Fail::value(format!("cannot move to {}: transcripts of {} share its slug prefix", to.display(), clashes.join(", "))));
        }
        self.edit_marks(|marks| {
            if !marks.iter().any(|m| m.project == project && m.scope.is_none()) {
                return Err(Fail::value(format!("project '{project}' is not marked private: mark it first")));
            }
            let both: Vec<privacy::Mark> = marks
                .iter()
                .filter(|m| m.project == project)
                .map(|m| privacy::Mark { path: path_str(&moved(Path::new(&m.path), from, to)), ..m.clone() })
                .filter(|m| !marks.contains(m))
                .collect();
            marks.extend(both);
            Ok(())
        })
    }

    fn move_project(&self, project: &str, from: &Path, to: &Path) -> Result<(), Fail> {
        let worktrees: Vec<PathBuf> = self.worktree_paths(&from.join(".bare"))?.unwrap_or_default().iter().map(|p| moved(p, from, to)).collect();
        if to.is_symlink() {
            std::fs::remove_file(to).map_err(|e| crate::os_fail(&e, to))?;
        }
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| crate::os_fail(&e, dir))?;
        }
        std::fs::rename(from, to).map_err(|e| crate::os_fail(&e, from))?;
        let done = self.repoint(project, from, to, &worktrees).and_then(|()| self.fault("relocate"));
        if done.is_err() {
            let back: Vec<PathBuf> = worktrees.iter().map(|p| moved(p, to, from)).collect();
            let undone = std::fs::rename(to, from).map_err(|e| crate::os_fail(&e, to)).and_then(|()| self.repoint(project, to, from, &back));
            if let Err(e) = undone {
                tracing::error!("{} could not go back to {}: {}", to.display(), from.display(), e.message);
            }
        }
        done
    }

    /// Point everything that names a path under `from` at `to`.
    fn repoint(&self, project: &str, from: &Path, to: &Path, worktrees: &[PathBuf]) -> Result<(), Fail> {
        let present: Vec<&PathBuf> = worktrees.iter().filter(|w| w.is_dir() && w.join(".git").exists()).collect();
        let paths: Vec<String> = present.iter().map(|p| path_str(p)).collect();
        let args: Vec<&str> = ["worktree", "repair"].into_iter().chain(paths.iter().map(String::as_str)).collect();
        let r = self.git_in(&to.join(".bare"), &args)?;
        for wt in &present {
            if !self.git_in(wt, &["rev-parse", "--git-dir"])?.ok() {
                return Err(Fail::runtime(format!("git lost the worktree {}: {}", wt.display(), r.stderr.trim())));
            }
            if awm_dvcdata::provision::is_dvc_project(wt) {
                awm_dvcdata::wiring::ensure_cache_config(wt, &self.layout()).map_err(|e| crate::os_fail(&e, wt))?;
            }
        }
        let (old, new) = (path_str(from), path_str(to));
        self.write(|c| {
            for (table, column, key) in [("agents", "worktree", "project_id"), ("projects", "repo_path", "id")] {
                c.execute(
                    &format!("UPDATE {table} SET {column} = ?1 || substr({column}, length(?2) + 1) WHERE {key} = ?3 AND ({column} = ?2 OR substr({column}, 1, length(?2) + 1) = ?2 || '/')"),
                    params![new, old, db::project_id(c, project)?],
                )?;
            }
            Ok(())
        })
    }
}
