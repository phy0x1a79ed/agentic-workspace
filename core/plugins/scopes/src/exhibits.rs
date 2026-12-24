//! What Houston needs of a project to show its exhibits (docs/harness-chat/API.md § Exhibits): where each scope's
//! checkout is, and the scope's mask, which is the exhibits that its agents exposed. A mask ends with its scope.

use std::collections::BTreeMap;
use std::path::Path;

use awm_plugin_sdk::privacy;
use awm_sight::Sight;
use awm_store::rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::names::{validate_project, validate_scope};
use crate::{path_str, App, Fail, Op};

/// The scope of a project that gathers the others, where it has one. Else the default branch gathers them.
const HUB: &str = "dev";

pub fn forget(c: &Connection, project: &str, scope: &str) -> Result<(), Fail> {
    c.execute("DELETE FROM exhibit_mask WHERE project=? AND scope=?", [project, scope])?;
    Ok(())
}

fn exposed(c: &Connection, project: &str, scope: &str) -> Result<Vec<String>, Fail> {
    let mut stmt = c.prepare("SELECT exhibit FROM exhibit_mask WHERE project=? AND scope=? ORDER BY exhibit")?;
    let rows = stmt.query_map([project, scope], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

impl App {
    fn mask(&self, project: &str, scope: &str, expose: &[String], hide: &[String]) -> Result<Vec<String>, Fail> {
        if expose.is_empty() && hide.is_empty() {
            return self.read(|c| exposed(c, project, scope));
        }
        self.write(|c| {
            for id in expose {
                c.execute("INSERT OR IGNORE INTO exhibit_mask (project, scope, exhibit, added_at) VALUES (?, ?, ?, ?)", params![project, scope, id, crate::db::now_ms()])?;
            }
            for id in hide {
                c.execute("DELETE FROM exhibit_mask WHERE project=? AND scope=? AND exhibit=?", [project, scope, id])?;
            }
            exposed(c, project, scope)
        })
    }
}

impl Op {
    /// Every checkout of the project that is on disk, by scope.
    fn checkouts(&self, project: &str) -> Result<BTreeMap<String, String>, Fail> {
        let rows: Vec<(String, String)> = self.read(|c| {
            let mut stmt = c.prepare("SELECT a.scope, a.worktree FROM agents a JOIN projects p ON p.id = a.project_id WHERE p.name=? ORDER BY a.created_at")?;
            let it = stmt.query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(it.collect::<Result<_, _>>()?)
        })?;
        let mut found: BTreeMap<String, String> = rows
            .into_iter()
            .map(|(scope, worktree)| { let at = self.resolve_worktree(project, &scope, Some(&worktree)); (scope, path_str(&at)) })
            .filter(|(_, at)| Path::new(at).is_dir())
            .collect();
        if let Some(main) = self.main_checkouts(Some(project))?.remove(project) {
            found.insert(main.scope, main.worktree);
        }
        Ok(found)
    }

    pub fn exhibits(&self, project: &str, scope: Option<&str>, expose: &[String], hide: &[String], sight: &Sight) -> Result<Value, Fail> {
        validate_project(project)?;
        if sight.reach().hides(project, scope) || !self.paths.projects.bare(project).is_dir() {
            return Err(Fail::not_found(format!("Project '{project}' not found")));
        }
        let mut roots = self.checkouts(project)?;
        roots.retain(|s, _| !sight.reach().hides(project, Some(s)));
        let exposed = match scope {
            None => vec![],
            Some(s) => {
                validate_scope(s)?;
                if !(expose.is_empty() || roots.contains_key(s)) {
                    return Err(Fail::not_found(format!("Scope '{project}/{s}' has no checkout")));
                }
                self.mask(project, s, expose, hide)?
            }
        };
        let default = crate::git::head_branch(&self.paths.projects.bare(project));
        let hub = [Some(HUB.to_string()), default].into_iter().flatten().find(|b| roots.contains_key(b));
        Ok(json!({"ok": true, "exposed": exposed, "roots": roots, "hub": hub, "private": privacy::hidden(project, scope)}))
    }
}
