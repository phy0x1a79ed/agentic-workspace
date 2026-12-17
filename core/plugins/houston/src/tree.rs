//! The session tree: the sessions that wrote journal posts lately and the live ones, with the lines between them.
//!
//! The journals give the sessions and who cited whom, `journal lineage` gives who started whom, and
//! successive sessions of one scope continue each other. The journal part is built in the background
//! and kept; the live sessions are laid over it at answer time.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};

use crate::fleet::Fleet;
use crate::sessions::{platform_of, RunState, Snapshot};

const TTL: Duration = Duration::from_secs(300);
const PAGE: usize = 200;
const PAGES_MAX: usize = 60;
const LINEAGE_PARALLEL: usize = 8;
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
const TITLE_MAX: usize = 60;
const DAY_MS: i64 = 86_400_000;

/// Strongest first, so the least of two kinds between a pair is the one that stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Started,
    Cites,
    Continues,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TreeNode {
    pub id: String,
    pub title: String,
    pub node: String,
    pub platform: &'static str,
    pub project: Option<String>,
    pub scope: Option<String>,
    pub first: i64,
    pub last: i64,
    pub live: bool,
    pub state: RunState,
    pub private: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Tree {
    pub nodes: Vec<TreeNode>,
    pub edges: Vec<TreeEdge>,
    pub at: i64,
}

/// One journal post, reduced to what the tree reads.
#[derive(Debug, Clone)]
pub struct Post {
    pub id: String,
    pub session: String,
    pub project: String,
    pub scope: String,
    pub at: i64,
    pub title: Option<String>,
    pub first_line: String,
    pub reply_to: Vec<String>,
    pub node: Option<String>,
}

/// A session `child` that `parent` started (`clear` false) or that took up `parent`'s work after a clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parent {
    pub child: String,
    pub parent: String,
    pub clear: bool,
}

fn str_of(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

pub fn parse_post(v: &Value) -> Option<Post> {
    let meta = v.get("meta").unwrap_or(&Value::Null);
    let session = str_of(meta, "session").filter(|s| platform_of(s).is_some())?;
    let at = chrono::DateTime::parse_from_rfc3339(v.get("ts")?.as_str()?).ok()?.timestamp_millis();
    let first_line = v.get("body").and_then(Value::as_str).unwrap_or_default().lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or_default();
    Some(Post {
        id: str_of(v, "id")?,
        project: str_of(v, "project").unwrap_or_default(),
        scope: str_of(v, "scope").unwrap_or_default(),
        title: str_of(meta, "title"),
        first_line: first_line.to_string(),
        reply_to: v.get("reply_to").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
        node: str_of(meta, "node"),
        session,
        at,
    })
}

fn cut(text: &str) -> String {
    text.chars().take(TITLE_MAX).collect()
}

fn oriented(a: &TreeNode, b: &TreeNode) -> (String, String) {
    if (a.first, &a.id) <= (b.first, &b.id) { (a.id.clone(), b.id.clone()) } else { (b.id.clone(), a.id.clone()) }
}

/// One edge per pair of sessions, of its strongest kind, pointing from the older to the newer.
fn merged(nodes: &[TreeNode], found: impl IntoIterator<Item = (String, String, EdgeKind)>) -> Vec<TreeEdge> {
    let by_id: HashMap<&str, &TreeNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut strongest: BTreeMap<(String, String), EdgeKind> = BTreeMap::new();
    for (a, b, kind) in found {
        let (Some(a), Some(b)) = (by_id.get(a.as_str()), by_id.get(b.as_str())) else { continue };
        if a.id == b.id {
            continue;
        }
        let slot = strongest.entry(oriented(a, b)).or_insert(kind);
        *slot = (*slot).min(kind);
    }
    strongest.into_iter().map(|((from, to), kind)| TreeEdge { from, to, kind }).collect()
}

/// The sessions of `posts` and the edges between them.
pub fn assemble(posts: &[Post], parents: &[Parent], private: &dyn Fn(&str, &str) -> bool) -> (Vec<TreeNode>, Vec<TreeEdge>) {
    let mut by_session: BTreeMap<&str, Vec<&Post>> = BTreeMap::new();
    for p in posts {
        by_session.entry(&p.session).or_default().push(p);
    }
    let nodes: Vec<TreeNode> = by_session
        .iter_mut()
        .map(|(id, written)| {
            written.sort_by_key(|p| p.at);
            let (first, last) = (written[0], written[written.len() - 1]);
            let title = written.iter().rev().find_map(|p| p.title.clone()).unwrap_or_else(|| last.first_line.clone());
            TreeNode {
                id: id.to_string(),
                title: cut(&title),
                node: written.iter().find_map(|p| p.node.clone()).unwrap_or_default(),
                platform: platform_of(id).unwrap_or("cc"),
                project: Some(last.project.clone()).filter(|p| !p.is_empty()),
                scope: Some(last.scope.clone()).filter(|s| !s.is_empty()),
                first: first.at,
                last: last.at,
                live: false,
                state: RunState::Stopped,
                private: private(&last.project, &last.scope),
            }
        })
        .collect();
    let session_of: HashMap<&str, &str> = posts.iter().map(|p| (p.id.as_str(), p.session.as_str())).collect();
    let cites = posts.iter().flat_map(|p| p.reply_to.iter().filter_map(|r| session_of.get(r.as_str())).map(|s| (p.session.clone(), s.to_string(), EdgeKind::Cites)));
    let lineage = parents.iter().map(|l| (l.child.clone(), l.parent.clone(), if l.clear { EdgeKind::Continues } else { EdgeKind::Started }));
    let mut scopes: BTreeMap<(&Option<String>, &Option<String>), Vec<&TreeNode>> = BTreeMap::new();
    for n in &nodes {
        scopes.entry((&n.project, &n.scope)).or_default().push(n);
    }
    let successive: Vec<_> = scopes
        .into_values()
        .flat_map(|mut run| {
            run.sort_by(|a, b| (a.first, &a.id).cmp(&(b.first, &b.id)));
            run.windows(2).map(|w| (w[0].id.clone(), w[1].id.clone(), EdgeKind::Continues)).collect::<Vec<_>>()
        })
        .collect();
    let edges = merged(&nodes, cites.chain(lineage).chain(successive));
    (nodes, edges)
}

/// `tree` with the live sessions laid over it: their names, states and parents.
pub fn overlay(tree: &Tree, live: &Snapshot, now: i64) -> Tree {
    let mut nodes = tree.nodes.clone();
    for s in &live.sessions {
        let live_state = |n: &mut TreeNode| {
            (n.title, n.node, n.live, n.state) = (s.name.clone(), s.node.clone(), true, s.state);
            n.private |= s.private;
            n.last = n.last.max(s.active_at.unwrap_or(n.last));
        };
        match nodes.iter_mut().find(|n| n.id == s.id) {
            Some(n) => live_state(n),
            None => {
                let first = s.started_at.or(s.active_at).unwrap_or(now);
                let mut n = TreeNode {
                    id: s.id.clone(),
                    title: String::new(),
                    node: String::new(),
                    platform: s.platform,
                    project: s.project.clone(),
                    scope: s.scope.clone(),
                    first,
                    last: s.active_at.unwrap_or(first),
                    live: true,
                    state: s.state,
                    private: s.private,
                };
                live_state(&mut n);
                nodes.push(n);
            }
        }
    }
    let started = live.sessions.iter().filter_map(|s| Some((s.parent.clone()?, s.id.clone(), EdgeKind::Started)));
    let old = tree.edges.iter().map(|e| (e.from.clone(), e.to.clone(), e.kind));
    let edges = merged(&nodes, old.chain(started).collect::<Vec<_>>());
    Tree { nodes, edges, at: now }
}

struct Base {
    nodes: Vec<TreeNode>,
    edges: Vec<TreeEdge>,
    built: tokio::time::Instant,
    refreshing: bool,
}

/// Whether a project and scope carry a private mark.
pub type PrivateCheck = Box<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// The journal part of the tree, per window of days.
pub struct TreeCache {
    fleet: Arc<dyn Fleet>,
    /// This node, whose `journal` tool is read.
    node: String,
    private: PrivateCheck,
    bases: Mutex<HashMap<u32, Base>>,
    /// One build at a time, so a second browser waits for the first build instead of making another.
    building: tokio::sync::Mutex<()>,
    /// What `lineage` said of each session. A session's parent is fixed when it starts.
    lineage: Mutex<HashMap<String, Vec<Parent>>>,
}

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl TreeCache {
    pub fn new(fleet: Arc<dyn Fleet>, node: &str, private: PrivateCheck) -> Arc<TreeCache> {
        Arc::new(TreeCache { fleet, node: node.into(), private, bases: Mutex::default(), building: Default::default(), lineage: Mutex::default() })
    }

    /// The tree of the last `days` days. The first ask builds it. A later ask gets the kept one, and one past five minutes old starts a rebuild.
    pub async fn get(self: &Arc<Self>, days: u32, live: &Snapshot) -> Result<Tree, String> {
        let kept = {
            let mut bases = held(&self.bases);
            bases.get_mut(&days).map(|b| {
                let stale = b.built.elapsed() > TTL && !b.refreshing;
                b.refreshing |= stale;
                (b.nodes.clone(), b.edges.clone(), stale)
            })
        };
        let (nodes, edges) = match kept {
            Some((nodes, edges, stale)) => {
                if stale {
                    let me = self.clone();
                    tokio::spawn(async move {
                        if let Err(e) = me.build(days, true).await {
                            tracing::warn!("houston: the tree could not be rebuilt: {e}");
                            if let Some(b) = held(&me.bases).get_mut(&days) {
                                b.refreshing = false;
                            }
                        }
                    });
                }
                (nodes, edges)
            }
            None => self.build(days, false).await?,
        };
        Ok(overlay(&Tree { nodes, edges, at: 0 }, live, now_ms()))
    }

    async fn build(&self, days: u32, again: bool) -> Result<(Vec<TreeNode>, Vec<TreeEdge>), String> {
        let _one = self.building.lock().await;
        if !again {
            if let Some(b) = held(&self.bases).get(&days) {
                return Ok((b.nodes.clone(), b.edges.clone()));
            }
        }
        let posts = self.posts(now_ms() - i64::from(days) * DAY_MS).await?;
        let sessions: HashSet<&str> = posts.iter().map(|p| p.session.as_str()).collect();
        let parents = self.parents(&sessions).await;
        let (nodes, edges) = assemble(&posts, &parents, self.private.as_ref());
        held(&self.bases).insert(days, Base { nodes: nodes.clone(), edges: edges.clone(), built: tokio::time::Instant::now(), refreshing: false });
        Ok((nodes, edges))
    }

    /// The journal posts since `cutoff`, newest first, paged back through `before_ts`.
    async fn posts(&self, cutoff: i64) -> Result<Vec<Post>, String> {
        let (mut out, mut before) = (vec![], None::<String>);
        for _ in 0..PAGES_MAX {
            let mut args = json!({"tags": "journal", "limit": PAGE, "order": "desc"});
            if let Some(ts) = &before {
                args["before_ts"] = json!(ts);
            }
            let page = self.fleet.call("journal", "fetch", args, &self.node, CALL_TIMEOUT).await.map_err(|e| e.to_string())?;
            let rows = page.get("posts").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            out.extend(rows.iter().filter_map(parse_post).filter(|p| p.at >= cutoff));
            let oldest = rows.last().and_then(|r| r.get("ts")).and_then(Value::as_str).map(str::to_string);
            let reached = oldest.as_deref().and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok()).is_none_or(|t| t.timestamp_millis() < cutoff);
            if rows.len() < PAGE || reached || oldest == before {
                break;
            }
            before = oldest;
        }
        Ok(out)
    }

    /// The parents of `sessions`, asking `lineage` only of those it has not answered for.
    async fn parents(&self, sessions: &HashSet<&str>) -> Vec<Parent> {
        let unknown: Vec<String> = {
            let known = held(&self.lineage);
            sessions.iter().filter(|s| !known.contains_key(**s)).map(|s| s.to_string()).collect()
        };
        let asked = stream::iter(unknown).map(|session| async move {
            let args = json!({"session": session});
            let answer = self.fleet.call("journal", "lineage", args, &self.node, CALL_TIMEOUT).await.ok()?;
            Some((session, parents_of(&answer)))
        });
        for (session, parents) in asked.buffer_unordered(LINEAGE_PARALLEL).collect::<Vec<_>>().await.into_iter().flatten() {
            held(&self.lineage).insert(session, parents);
        }
        let known = held(&self.lineage);
        sessions.iter().filter_map(|s| known.get(*s)).flatten().cloned().collect()
    }
}

/// The `parent` edges of a `lineage` answer.
fn parents_of(answer: &Value) -> Vec<Parent> {
    let edges = answer.get("edges").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    edges
        .iter()
        .filter(|e| e.get("kind").and_then(Value::as_str) == Some("parent"))
        .filter_map(|e| Some(Parent { child: str_of(e, "from")?, parent: str_of(e, "to")?, clear: str_of(e, "how").as_deref() == Some("clear") }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::tests::Fake;
    use crate::sessions::session_of;

    fn id(n: u8) -> String {
        format!("cc{n:032x}")
    }

    fn post(pid: &str, n: u8, at: i64, scope: &str, title: Option<&str>, body: &str) -> Post {
        Post { id: pid.into(), session: id(n), project: "p".into(), scope: scope.into(), at, title: title.map(str::to_string), first_line: body.into(), reply_to: vec![], node: None }
    }

    fn edge(a: u8, b: u8, kind: EdgeKind) -> TreeEdge {
        TreeEdge { from: id(a), to: id(b), kind }
    }

    #[test]
    fn edges_point_old_to_new_with_one_strongest_kind_per_pair() {
        let mut cites = post("p3", 3, 300, "other", None, "third");
        cites.reply_to = vec!["p1".into()];
        let posts = [post("p1", 1, 100, "s", Some("First"), "x"), post("p2", 2, 200, "s", None, &"y".repeat(80)), cites];
        let parents = [Parent { child: id(2), parent: id(1), clear: false }, Parent { child: id(3), parent: id(9), clear: false }];
        let (nodes, edges) = assemble(&posts, &parents, &|_, scope| scope == "other");
        assert_eq!(edges, [edge(1, 2, EdgeKind::Started), edge(1, 3, EdgeKind::Cites)], "the lineage beats the continuation, the unknown parent is dropped");
        assert_eq!(nodes.iter().map(|n| n.title.chars().count()).collect::<Vec<_>>(), [5, 60, 5]);
        assert_eq!(nodes.iter().map(|n| n.private).collect::<Vec<_>>(), [false, false, true]);
    }

    #[test]
    fn live_sessions_name_the_nodes_and_add_the_ones_without_posts() {
        let (nodes, edges) = assemble(&[post("p1", 1, 100, "s", Some("Old title"), "x")], &[], &|_, _| false);
        let row = |n: u8, extra: Value| {
            let mut row = json!({"session_id": id(n), "name": format!("live {n}"), "state": "working", "active_at": "2026-12-12T10:33:48Z"});
            row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            session_of("mizar", &row).unwrap()
        };
        let snapshot = Snapshot { sessions: vec![row(1, json!({})), row(2, json!({"parent": id(1)}))], nodes: vec![] };
        let tree = overlay(&Tree { nodes, edges, at: 0 }, &snapshot, 1_800_000_000_000);
        assert_eq!(tree.nodes.iter().map(|n| (n.title.as_str(), n.live, n.node.as_str())).collect::<Vec<_>>(), [("live 1", true, "mizar"), ("live 2", true, "mizar")]);
        assert_eq!(tree.edges, [edge(1, 2, EdgeKind::Started)]);
    }

    #[tokio::test]
    async fn the_tree_is_built_once_from_the_journal_and_kept() {
        let fake = Fake::new(&[("mizar", true)]);
        let ts = chrono::Utc::now().to_rfc3339();
        let row = |pid: &str, n: u8| json!({"id": pid, "project": "p", "scope": "s", "ts": ts, "body": "# Done\nmore", "meta": {"session": id(n)}});
        fake.say("mizar", "fetch", json!({"posts": [row("a", 1), row("b", 2)]}));
        fake.say("mizar", "lineage", json!({"edges": [{"from": id(2), "to": id(1), "kind": "parent", "how": "clear"}, {"from": id(2), "to": "50aa", "kind": "cite"}]}));
        let cache = TreeCache::new(fake.clone(), "mizar", Box::new(|_, _| false));
        let empty = Snapshot { sessions: vec![], nodes: vec![] };
        let tree = cache.get(30, &empty).await.unwrap();
        assert_eq!((tree.nodes.len(), tree.nodes[0].title.as_str()), (2, "Done"));
        assert_eq!(tree.edges, [edge(1, 2, EdgeKind::Continues)]);
        cache.get(30, &empty).await.unwrap();
        assert_eq!(fake.calls.lock().unwrap().len(), 3, "one fetch and one lineage per session, then nothing");
    }
}
