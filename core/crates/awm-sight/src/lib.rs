//! What the private marks hide from one caller.
//!
//! A mark hides a project, or one scope of it, from every caller that does not work inside it. A
//! session works inside the folder it runs in, never inside what it claims. A caller on another
//! node works inside nothing here, and neither does a call that no known session made. awm's own
//! services see everything, since they filter their answers for whoever asked them.
//!
//! Marks that cannot be read hide everything.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use awm_plugin_sdk::privacy::{self, Mark};
use awm_plugin_sdk::{Call, Lane};
use awm_pycompat::pystr::norm;
use serde_json::Value;

/// The marks one caller may not see past. The default sees everything.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sight {
    peer: bool,
    blind: bool,
    hidden: Vec<Mark>,
    /// The marks the calling session works inside.
    own: Vec<Mark>,
    /// The marked projects' names, as a tag spells them.
    tags: BTreeSet<String>,
}

fn covers(m: &Mark, project: &str, scope: Option<&str>) -> bool {
    m.project == project
        && match (&m.scope, scope) {
            (None, _) => true,
            (Some(ms), Some(s)) => s == ms || s.starts_with(&format!("{ms}/")),
            (Some(_), None) => false,
        }
}

/// The paths a mark names: as written, and where it leads.
fn roots(m: &Mark) -> Vec<PathBuf> {
    let path = PathBuf::from(&m.path);
    let real = path.canonicalize().ok().filter(|r| *r != path);
    std::iter::once(path).chain(real).collect()
}

impl Sight {
    /// A caller on this node whose session runs in `scope`, a `<project>/<scope>`; none for a
    /// caller that is no known session.
    pub fn local(scope: Option<&str>) -> Sight {
        Self::past(privacy::marks(), false, scope)
    }

    /// A caller on another node.
    pub fn peer() -> Sight {
        Self::past(privacy::marks(), true, None)
    }

    /// One of awm's own services on this node.
    pub fn service() -> Sight {
        Sight::default()
    }

    pub fn of(call: &Call) -> Sight {
        Self::for_caller(call.remote(), call.caller.lane, call.caller.scope.as_deref().or(call.caller_scope()))
    }

    pub fn for_caller(remote: bool, lane: Lane, scope: Option<&str>) -> Sight {
        match (remote, lane) {
            (true, _) => Self::peer(),
            (false, Lane::Service) => Self::service(),
            (false, _) => Self::local(scope),
        }
    }

    fn past(marks: Result<Vec<Mark>, privacy::MarksUnreadable>, peer: bool, scope: Option<&str>) -> Sight {
        let marks = match marks {
            Ok(m) => m,
            Err(e) => {
                tracing::error!("everything is hidden: {e}");
                return Sight { peer, blind: true, ..Sight::default() };
            }
        };
        let home = scope.and_then(|s| s.split_once('/'));
        let (own, rest): (Vec<Mark>, Vec<Mark>) = marks.into_iter().partition(|m| home.is_some_and(|(p, s)| covers(m, p, Some(s))));
        let hidden: Vec<Mark> = rest.into_iter().filter(|m| !own.iter().any(|o| covers(o, &m.project, m.scope.as_deref()))).collect();
        let tags = hidden.iter().filter(|m| home.is_none_or(|(p, _)| p != m.project)).map(|m| norm(&m.project)).collect();
        Sight { peer, blind: false, hidden, own, tags }
    }

    /// Whether the caller is on another node.
    pub fn is_peer(&self) -> bool {
        self.peer
    }

    /// What the caller may act on by naming it. A session on this node may name a private project
    /// that no list shows it, so two projects can answer each other.
    pub fn reach(&self) -> Sight {
        if self.peer { self.clone() } else { Sight::service() }
    }

    /// Whether nothing on this node is hidden from the caller.
    pub fn is_open(&self) -> bool {
        !self.peer && !self.blind && self.hidden.is_empty()
    }

    /// The marks that hide something from the caller, or `None` when everything is hidden.
    pub fn marks(&self) -> Option<&[Mark]> {
        (!self.blind).then_some(&self.hidden)
    }

    /// Whether the caller may not know of this project, or of this scope of it. An empty project
    /// with the scope `project:<p>` names project `<p>`, as the journal spells it.
    pub fn hides(&self, project: &str, scope: Option<&str>) -> bool {
        if self.blind {
            return true;
        }
        let (Some(project), scope) = privacy::canonical(Some(project), scope.filter(|s| !s.is_empty())) else { return false };
        self.hidden.iter().any(|m| covers(m, project, scope))
    }

    /// Whether a tag of this name would tell the caller of a private project.
    pub fn hides_tag(&self, name: &str) -> bool {
        self.blind || (!self.tags.is_empty() && self.tags.contains(&norm(name)))
    }

    /// Whether the path lies under a private folder the caller does not work inside.
    pub fn hides_path(&self, path: &str) -> bool {
        self.blind || (!self.hidden.is_empty() && privacy::hidden_path(path) && !self.own.iter().flat_map(roots).any(|r| Path::new(path).starts_with(r)))
    }

    /// Whether a Claude Code transcript folder belongs to a private project the caller does not
    /// work inside.
    pub fn hides_slug(&self, name: &str) -> bool {
        let own = || self.own.iter().flat_map(roots).any(|r| privacy::slug_covers(&privacy::slug(&r.to_string_lossy()), name));
        self.blind || (!self.hidden.is_empty() && privacy::hidden_slug(name) && !own())
    }

    /// The rows the caller may see, by the project, scope and path each names.
    pub fn visible_rows(&self, rows: Vec<Value>) -> Vec<Value> {
        if self.is_open() {
            return rows;
        }
        let text = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        rows.into_iter()
            .filter(|r| !self.hides(&text(r, "project"), Some(&text(r, "scope"))) && !privacy::PATH_KEYS.iter().any(|k| self.hides_path(&text(r, k))))
            .collect()
    }

    /// `answer` with only the visible rows left in its list `key`.
    pub fn trim(&self, mut answer: Value, key: &str) -> Value {
        if let Some(Value::Array(rows)) = answer.get_mut(key) {
            *rows = self.visible_rows(std::mem::take(rows));
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(project: &str, scope: Option<&str>) -> Mark {
        let path = std::iter::once(project).chain(scope).fold("/p".to_string(), |a, b| format!("{a}/{b}"));
        Mark { project: project.into(), scope: scope.map(str::to_string), path }
    }

    fn sight(peer: bool, scope: Option<&str>) -> Sight {
        let marks = vec![mark("avatar", None), mark("avatar", Some("Body")), mark("awm", Some("secret")), mark("awm", Some("other"))];
        Sight::past(Ok(marks), peer, scope)
    }

    /// Which of (avatar, avatar/Body, avatar/Face, awm/dev, awm/secret/x, awm/other) are hidden.
    fn seen(s: &Sight) -> [bool; 6] {
        [("avatar", None), ("avatar", Some("Body")), ("avatar", Some("Face")), ("awm", Some("dev")), ("awm", Some("secret/x")), ("awm", Some("other"))]
            .map(|(p, sc)| s.hides(p, sc))
    }

    #[test]
    fn a_session_sees_only_the_private_work_it_runs_inside() {
        for (who, s, want) in [
            ("another node", sight(true, None), [true, true, true, false, true, true]),
            ("no known session", sight(false, None), [true, true, true, false, true, true]),
            ("a session elsewhere", sight(false, Some("cedar/dev")), [true, true, true, false, true, true]),
            ("inside a private project", sight(false, Some("avatar/Face")), [false, false, false, false, true, true]),
            ("inside a private scope", sight(false, Some("awm/secret/x")), [true, true, true, false, false, true]),
            ("beside a private scope", sight(false, Some("awm/dev")), [true, true, true, false, true, true]),
            ("one of awm's services", Sight::service(), [false; 6]),
        ] {
            assert_eq!(seen(&s), want, "{who}");
        }
        assert!(sight(false, None).hides("", Some("project:avatar")), "the journal's spelling of a project");
        let blind = Sight::past(Err(privacy::MarksUnreadable("x".into())), false, Some("avatar/Face"));
        assert!(blind.hides("cedar", None) && blind.hides_tag("ui") && blind.hides_path("/x") && blind.marks().is_none());
        assert!(!blind.is_open() && !sight(false, None).is_open() && Sight::service().is_open());
    }

    #[test]
    fn a_tag_named_for_a_private_project_is_hidden_outside_that_project() {
        let tags = |s: Sight| ["avatar", "AWM", "ui"].map(|t| s.hides_tag(t));
        assert_eq!(tags(sight(true, None)), [true, true, false]);
        assert_eq!(tags(sight(false, Some("cedar/dev"))), [true, true, false]);
        assert_eq!(tags(sight(false, Some("awm/dev"))), [true, false, false]);
        assert_eq!(tags(sight(false, Some("avatar/Face"))), [false, true, false]);
    }

    /// The only test here that reads the process-wide `AWM_DIR`.
    #[test]
    fn paths_follow_the_same_rule() {
        let t = tempfile::tempdir().unwrap();
        std::env::set_var("AWM_DIR", t.path().join("state"));
        let root = t.path().join("avatar");
        let at = |rel: &str| root.join(rel).to_string_lossy().to_string();
        privacy::write_marks(&[serde_json::json!({"project": "avatar", "path": at("")})]).unwrap();
        let (inside, outside) = (Sight::local(Some("avatar/Face")), Sight::local(Some("awm/dev")));
        let slug = privacy::slug(&at("Face"));
        assert!(outside.hides_path(&at("Face")) && outside.hides_slug(&slug));
        assert!(!inside.hides_path(&at("Face")) && !inside.hides_slug(&slug));
        assert!(!outside.hides_path("/elsewhere"));
        let rows = || vec![serde_json::json!({"project": "avatar", "scope": "Face"}), serde_json::json!({"cwd": at("Face")}), serde_json::json!({"scope": "dev", "project": "awm"})];
        assert_eq!((outside.visible_rows(rows()).len(), inside.visible_rows(rows()).len()), (1, 3));
        assert_eq!(outside.trim(serde_json::json!({"rows": rows(), "n": 1}), "rows"), serde_json::json!({"rows": [{"scope": "dev", "project": "awm"}], "n": 1}));
        assert_eq!(outside.trim(serde_json::json!({"ok": false}), "rows"), serde_json::json!({"ok": false}));
    }
}
