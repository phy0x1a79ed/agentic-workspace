//! The session tree: the sessions that wrote journal posts lately and the live ones, with the lines between them.
//!
//! A session hangs under its main parent, and its other parents show when it is selected
//! (docs/harness-chat/DECISIONS.md § tree/parents). The journal posts are read in the background and
//! kept. What each session opened and the live sessions are read at answer time.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::fleet::Fleet;
use crate::sessions::{platform_of, RunState, Session, Snapshot};
use crate::util::{cut, lock, now_ms, text};

const TTL: Duration = Duration::from_secs(300);
const PAGE: usize = 200;
const PAGES_MAX: usize = 60;
const LINEAGE_PARALLEL: usize = 8;
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
const TITLE_MAX: usize = 60;
const DAY_MS: i64 = 86_400_000;
/// The longest window a page may ask for, so a place outlives every tree it can show in.
const PLACE_KEEP_MS: i64 = crate::http::DAYS_MAX as i64 * DAY_MS;

/// What makes one session another's parent, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Cites,
    Opened,
    Started,
    /// The next session of the same scope. Only a main parent has this kind.
    Continues,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TreeNode {
    pub id: String,
    pub title: String,
    pub node: String,
    pub platform: &'static str,
    /// Where the session is, or last was. None stands apart from every project.
    pub project: Option<String>,
    pub scope: Option<String>,
    pub first: i64,
    pub last: i64,
    pub live: bool,
    pub state: RunState,
    pub private: bool,
}

/// A line from the parent `from` to the newer session `to`. A session has one `main` parent at most.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    pub main: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Tree {
    pub nodes: Vec<TreeNode>,
    pub edges: Vec<TreeEdge>,
    /// Every project ever shown. A project keeps its index, which gives its colour.
    pub projects: Vec<String>,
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

/// A session `child` that `parent` started, or that took up `parent`'s work after a clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parent {
    pub child: String,
    pub parent: String,
    /// Where the child began.
    pub node: Option<String>,
    /// When a clear began the child. The child's own record then holds the start of the first session of its job.
    pub cleared: Option<i64>,
}

pub fn parse_post(v: &Value) -> Option<Post> {
    let meta = v.get("meta").unwrap_or(&Value::Null);
    let session = text(meta, "session").filter(|s| platform_of(s).is_some())?;
    let at = chrono::DateTime::parse_from_rfc3339(v.get("ts")?.as_str()?).ok()?.timestamp_millis();
    let first_line = v.get("body").and_then(Value::as_str).unwrap_or_default().lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or_default();
    Some(Post {
        id: text(v, "id")?,
        project: text(v, "project").unwrap_or_default(),
        scope: text(v, "scope").unwrap_or_default(),
        title: text(meta, "title"),
        first_line: first_line.to_string(),
        reply_to: v.get("reply_to").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
        node: text(meta, "node"),
        session,
        at,
    })
}

/// One journal that a session opened: who wrote it, in which project, and when it was first opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub by: String,
    pub project: String,
    pub at: i64,
}

type Opens = HashMap<String, Vec<Open>>;

/// Where a session was seen while it ran. The journal holds only where it posted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    node: Option<String>,
    project: Option<String>,
    scope: Option<String>,
    /// Every project it was seen in.
    projects: BTreeSet<String>,
    started: Option<i64>,
    seen: i64,
}

/// The places of the sessions seen lately, kept across a restart.
struct Places {
    file: PathBuf,
    kept: Mutex<HashMap<String, Place>>,
}

impl Places {
    fn open(file: PathBuf) -> Places {
        let kept = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Places { file, kept: Mutex::new(kept) }
    }

    /// Note where each session of `live` is now, and write the file when one is new or moved.
    fn note(&self, live: &[Session], now: i64) {
        let mut kept = lock(&self.kept);
        let mut moved = false;
        for s in live {
            let place = kept.entry(s.id.clone()).or_default();
            moved |= place.node.as_ref() != Some(&s.node) || (&place.project, &place.scope) != (&s.project, &s.scope);
            (place.node, place.project, place.scope, place.seen) = (Some(s.node.clone()), s.project.clone(), s.scope.clone(), now);
            place.projects.extend(s.project.clone());
            place.started = place.started.into_iter().chain(s.started_at).min();
        }
        if !moved {
            return;
        }
        kept.retain(|_, p| p.seen > now - PLACE_KEEP_MS);
        save(&self.file, &*kept);
    }
}

fn save(file: &Path, kept: &impl Serialize) {
    let tmp = file.with_extension("tmp");
    let written = serde_json::to_vec(kept).map_err(std::io::Error::other).and_then(|b| std::fs::write(&tmp, b)).and_then(|_| std::fs::rename(&tmp, file));
    if let Err(e) = written {
        tracing::warn!("houston: {} is not kept: {e}", file.display());
    }
}

/// `known` with the projects of `nodes` it lacks at its end, the oldest first. True when there was one.
fn add_projects(known: &mut Vec<String>, nodes: &[TreeNode]) -> bool {
    let before = known.len();
    let mut by_age: Vec<&TreeNode> = nodes.iter().collect();
    by_age.sort_by_key(|n| (n.first, &n.id));
    for project in by_age.into_iter().filter_map(|n| n.project.as_ref()) {
        if !known.contains(project) {
            known.push(project.clone());
        }
    }
    known.len() > before
}

/// What the tree is made of, beside the live sessions.
struct Sources<'a> {
    posts: &'a [Post],
    parents: &'a [Parent],
    opens: &'a Opens,
    places: &'a HashMap<String, Place>,
    private: &'a dyn Fn(&str, &str) -> bool,
}

fn assemble(from: &Sources, live: &[Session], now: i64) -> Tree {
    let mut written: BTreeMap<&str, Vec<&Post>> = BTreeMap::new();
    for p in from.posts {
        written.entry(&p.session).or_default().push(p);
    }
    for posts in written.values_mut() {
        posts.sort_by_key(|p| p.at);
    }
    let running: HashMap<&str, &Session> = live.iter().map(|s| (s.id.as_str(), s)).collect();
    let ids: BTreeSet<&str> = written.keys().chain(running.keys()).copied().collect();
    let links: HashMap<&str, &Parent> = from.parents.iter().map(|l| (l.child.as_str(), l)).collect();
    let nodes: Vec<TreeNode> = ids.iter().map(|id| node_of(id, written.get(id).map(Vec::as_slice).unwrap_or_default(), running.get(id).copied(), links.get(id).copied(), from, now)).collect();
    let edges = edges_of(&nodes, &written, live, &links, from);
    Tree { nodes, edges, projects: vec![], at: now }
}

fn node_of(id: &str, posts: &[&Post], row: Option<&Session>, link: Option<&Parent>, from: &Sources, now: i64) -> TreeNode {
    let place = from.places.get(id);
    let last_post = posts.last();
    let filled = |t: &String| Some(t.clone()).filter(|t| !t.is_empty());
    let (project, scope) = match (row, place, last_post) {
        (Some(s), ..) => (s.project.clone(), s.scope.clone()),
        (None, Some(p), _) => (p.project.clone(), p.scope.clone()),
        (None, None, Some(p)) => (filled(&p.project), filled(&p.scope)),
        (None, None, None) => (None, None),
    };
    let title = row
        .map(|s| s.name.clone())
        .or_else(|| posts.iter().rev().find_map(|p| p.title.clone()).map(|t| cut(&t, TITLE_MAX)))
        .or_else(|| last_post.map(|p| cut(&p.first_line, TITLE_MAX)))
        .unwrap_or_default();
    let opened = from.opens.get(id).and_then(|o| o.iter().map(|o| o.at).min());
    let started = link.and_then(|l| l.cleared).or_else(|| [row.and_then(|s| s.started_at), place.and_then(|p| p.started)].into_iter().flatten().min());
    let signs = [posts.first().map(|p| p.at), started, opened];
    let first = signs.into_iter().flatten().min().or(row.and_then(|s| s.active_at)).unwrap_or(now);
    let last = last_post.map(|p| p.at).into_iter().chain(row.and_then(|s| s.active_at)).max().unwrap_or(first).max(first);
    let hidden = |project: &str, scope: &str| (from.private)(project, scope);
    TreeNode {
        id: id.into(),
        title,
        node: row.map(|s| s.node.clone()).or_else(|| posts.iter().find_map(|p| p.node.clone())).or_else(|| place?.node.clone()).or_else(|| link?.node.clone()).unwrap_or_default(),
        platform: platform_of(id).unwrap_or("cc"),
        private: row.is_some_and(|s| s.private) || last_post.is_some_and(|p| hidden(&p.project, &p.scope)) || project.as_deref().is_some_and(|p| hidden(p, scope.as_deref().unwrap_or_default())),
        project,
        scope,
        first,
        last,
        live: row.is_some(),
        state: row.map_or(RunState::Stopped, |s| s.state),
    }
}

/// One way that a session follows another. Ordered so that the least of a session's is its main parent.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Claim {
    /// It can never place the session in the tree.
    aside: bool,
    kind: EdgeKind,
    /// When the session first opened the parent's work, so that the first one opened wins a tie.
    at: i64,
    parent: String,
}

fn edges_of(nodes: &[TreeNode], written: &BTreeMap<&str, Vec<&Post>>, live: &[Session], links: &HashMap<&str, &Parent>, from: &Sources) -> Vec<TreeEdge> {
    let by_id: HashMap<&str, &TreeNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let author: HashMap<&str, &str> = from.posts.iter().map(|p| (p.id.as_str(), p.session.as_str())).collect();
    let mut starter: HashMap<&str, &str> = live.iter().filter_map(|s| Some((s.id.as_str(), s.parent.as_deref()?))).collect();
    starter.extend(links.iter().map(|(child, l)| (*child, l.parent.as_str())));
    // A session that ended with no journal is not in the tree, so its child follows the one before it.
    let started_by = |id: &str| {
        let up = std::iter::successors(starter.get(id).copied(), |by| starter.get(by).copied());
        up.take(starter.len()).find(|by| by_id.contains_key(by))
    };
    let mut scopes: BTreeMap<(&str, &Option<String>), Vec<&TreeNode>> = BTreeMap::new();
    for n in nodes {
        if let Some(project) = &n.project {
            scopes.entry((project, &n.scope)).or_default().push(n);
        }
    }
    let mut previous: HashMap<&str, &str> = HashMap::new();
    for run in scopes.values_mut() {
        run.sort_by_key(|n| (n.first, &n.id));
        previous.extend(run.windows(2).map(|w| (w[1].id.as_str(), w[0].id.as_str())));
    }

    let mut edges = vec![];
    for child in nodes {
        let posts = written.get(child.id.as_str()).map(Vec::as_slice).unwrap_or_default();
        let opens = from.opens.get(&child.id).map(Vec::as_slice).unwrap_or_default();
        let place = from.places.get(&child.id);
        let worked = |project: &str| child.project.as_deref() == Some(project) || posts.iter().any(|p| p.project == project) || place.is_some_and(|p| p.projects.contains(project));
        let opened = |by: &str| opens.iter().filter(|o| o.by == by).map(|o| o.at).min();
        let cites = posts.iter().flat_map(|p| p.reply_to.iter()).filter_map(|r| author.get(r.as_str())).map(|by| (*by, EdgeKind::Cites, opened(by).unwrap_or(i64::MAX), false));
        let opens = opens.iter().map(|o| (o.by.as_str(), EdgeKind::Opened, o.at, !worked(&o.project)));
        let started = started_by(&child.id).into_iter().map(|by| (by, EdgeKind::Started, 0, false));

        let mut claims: BTreeMap<&str, Claim> = BTreeMap::new();
        for (by, kind, at, aside) in cites.chain(opens).chain(started) {
            let Some(parent) = by_id.get(by).filter(|p| (p.first, &p.id) < (child.first, &child.id)) else { continue };
            // Only a citation is made on purpose, so a session with no project gives or takes no other main parent.
            let aside = aside || (kind != EdgeKind::Cites && (child.project.is_none() || parent.project.is_none()));
            let claim = Claim { aside, kind, at, parent: by.into() };
            if claims.get(by).is_none_or(|c| claim < *c) {
                claims.insert(by, claim);
            }
        }
        if claims.values().all(|c| c.aside) {
            if let Some(by) = previous.get(child.id.as_str()) {
                claims.insert(by, Claim { aside: false, kind: EdgeKind::Continues, at: 0, parent: by.to_string() });
            }
        }
        let mut claims: Vec<Claim> = claims.into_values().collect();
        claims.sort();
        edges.extend(claims.into_iter().enumerate().map(|(i, c)| TreeEdge { from: c.parent, to: child.id.clone(), kind: c.kind, main: i == 0 && !c.aside }));
    }
    edges
}

/// The journal posts of one window.
#[derive(Clone)]
struct Base {
    posts: Arc<Vec<Post>>,
    built: tokio::time::Instant,
    refreshing: bool,
}

/// Whether a project and scope carry a private mark.
pub type PrivateCheck = Box<dyn Fn(&str, &str) -> bool + Send + Sync>;

pub struct TreeCache {
    fleet: Arc<dyn Fleet>,
    /// This node, whose `journal` tool is read.
    node: String,
    private: PrivateCheck,
    places: Places,
    /// The projects in the order they first showed, kept across a restart.
    projects: Mutex<Vec<String>>,
    projects_file: PathBuf,
    /// Per window of days.
    bases: Mutex<HashMap<u32, Base>>,
    /// One build at a time, so a second browser waits for the first build instead of making another.
    building: tokio::sync::Mutex<()>,
    /// What `lineage` said of each session. A session's parent is fixed soon after it starts.
    lineage: Mutex<HashMap<String, Vec<Parent>>>,
    /// The last good answer, which stands in when the journal does not answer.
    opens: Mutex<Arc<Opens>>,
}

impl TreeCache {
    pub fn new(fleet: Arc<dyn Fleet>, node: &str, state_dir: &Path, private: PrivateCheck) -> Arc<TreeCache> {
        let places = Places::open(state_dir.join("places.json"));
        let projects_file = state_dir.join("projects.json");
        let projects = std::fs::read(&projects_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Arc::new(TreeCache { fleet, node: node.into(), private, places, projects: Mutex::new(projects), projects_file, bases: Mutex::default(), building: Default::default(), lineage: Mutex::default(), opens: Mutex::default() })
    }

    /// Note where each live session works now.
    pub fn note(&self, live: &Snapshot) {
        self.places.note(&live.sessions, now_ms());
    }

    /// The tree of the last `days` days. The first ask reads the posts. A later ask gets the kept ones, and one past five minutes old starts a new read.
    pub async fn get(self: &Arc<Self>, days: u32, live: &Snapshot) -> Result<Tree, String> {
        let kept = {
            let mut bases = lock(&self.bases);
            bases.get_mut(&days).map(|b| {
                let stale = b.built.elapsed() > TTL && !b.refreshing;
                b.refreshing |= stale;
                (b.clone(), stale)
            })
        };
        let base = match kept {
            Some((base, stale)) => {
                if stale {
                    let me = self.clone();
                    tokio::spawn(async move {
                        if let Err(e) = me.build(days, true).await {
                            tracing::warn!("houston: the tree could not be rebuilt: {e}");
                            if let Some(b) = lock(&me.bases).get_mut(&days) {
                                b.refreshing = false;
                            }
                        }
                    });
                }
                base
            }
            None => self.build(days, false).await?,
        };
        self.note(live);
        let running: BTreeSet<&str> = live.sessions.iter().map(|s| s.id.as_str()).collect();
        let shown: BTreeSet<&str> = base.posts.iter().map(|p| p.session.as_str()).chain(running.iter().copied()).collect();
        let (opens, parents) = tokio::join!(self.opens(&shown), self.parents(&shown, &running));
        let places = lock(&self.places.kept);
        let from = Sources { posts: &base.posts, parents: &parents, opens: &opens, places: &places, private: self.private.as_ref() };
        let mut tree = assemble(&from, &live.sessions, now_ms());
        let mut projects = lock(&self.projects);
        if add_projects(&mut projects, &tree.nodes) {
            save(&self.projects_file, &*projects);
        }
        tree.projects = projects.clone();
        Ok(tree)
    }

    async fn build(&self, days: u32, again: bool) -> Result<Base, String> {
        let _one = self.building.lock().await;
        if !again {
            if let Some(b) = lock(&self.bases).get(&days) {
                return Ok(b.clone());
            }
        }
        let posts = self.posts(now_ms() - i64::from(days) * DAY_MS).await?;
        let base = Base { posts: Arc::new(posts), built: tokio::time::Instant::now(), refreshing: false };
        lock(&self.bases).insert(days, base.clone());
        Ok(base)
    }

    /// What each session of the tree opened, asked anew so that a link shows as soon as it exists.
    async fn opens(&self, sessions: &BTreeSet<&str>) -> Arc<Opens> {
        match self.fleet.call("journal", "reads", json!({"sessions": sessions}), &self.node, CALL_TIMEOUT).await {
            Ok(answer) => {
                let opens = Arc::new(opens_of(&answer));
                *lock(&self.opens) = opens.clone();
                opens
            }
            Err(e) => {
                tracing::warn!("houston: the opened journals did not come: {e}");
                lock(&self.opens).clone()
            }
        }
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

    /// The parents of `sessions` and of their parents, asking `lineage` only of those it has not answered for.
    /// A running session with no parent is asked again, because its link can come after its first row.
    async fn parents(&self, sessions: &BTreeSet<&str>, running: &BTreeSet<&str>) -> Vec<Parent> {
        let unknown: Vec<String> = {
            let known = lock(&self.lineage);
            sessions.iter().filter(|s| !known.contains_key(**s)).map(|s| s.to_string()).collect()
        };
        let asked = stream::iter(unknown).map(|session| async move {
            let args = json!({"session": session});
            let answer = self.fleet.call("journal", "lineage", args, &self.node, CALL_TIMEOUT).await.ok()?;
            Some((session, parents_of(&answer)))
        });
        let answers = asked.buffer_unordered(LINEAGE_PARALLEL).collect::<Vec<_>>().await;
        let mut known = lock(&self.lineage);
        known.extend(answers.into_iter().flatten().filter(|(s, parents)| !parents.is_empty() || !running.contains(s.as_str())));
        sessions.iter().filter_map(|s| known.get(*s)).flatten().cloned().collect()
    }
}

/// The sessions of a `reads` answer, each with what it opened. A journal that names no session links to none.
fn opens_of(answer: &Value) -> Opens {
    let rows = answer.get("opened").and_then(Value::as_object).into_iter().flatten();
    rows.map(|(reader, opened)| {
        let opened = opened.as_array().into_iter().flatten();
        (reader.clone(), opened.filter_map(|o| Some(Open { by: text(o, "session")?, project: text(o, "project").unwrap_or_default(), at: o.get("opened")?.as_i64()? })).collect())
    })
    .collect()
}

/// The `parent` edges of a `lineage` answer.
fn parents_of(answer: &Value) -> Vec<Parent> {
    let edges = answer.get("edges").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    edges
        .iter()
        .filter(|e| e.get("kind").and_then(Value::as_str) == Some("parent"))
        .filter_map(|e| {
            let cleared = e.get("at").and_then(Value::as_f64).filter(|_| text(e, "how").as_deref() == Some("clear")).map(|at| (at * 1000.0) as i64);
            Some(Parent { child: text(e, "from")?, parent: text(e, "to")?, node: text(e, "node"), cleared })
        })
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

    /// A journal `pid` of session `n` in `project`, and the journals it cites.
    fn post(pid: &str, n: u8, at: i64, project: &str, cites: &[&str]) -> Post {
        let reply_to = cites.iter().map(|c| c.to_string()).collect();
        Post { id: pid.into(), session: id(n), project: project.into(), scope: pid.into(), at, title: None, first_line: "x".into(), reply_to, node: None }
    }

    fn open(by: u8, project: &str, at: i64) -> Open {
        Open { by: id(by), project: project.into(), at }
    }

    fn row(n: u8, extra: Value) -> Session {
        let mut row = json!({"session_id": id(n), "name": format!("live {n}"), "state": "working", "active_at": "2026-12-12T10:33:48Z"});
        row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        session_of("mizar", &row).unwrap()
    }

    fn started(parent: u8, child: u8) -> Parent {
        Parent { child: id(child), parent: id(parent), node: Some("altair".into()), cleared: None }
    }

    /// The lines of a tree as `(parent, child, kind, main)`.
    fn lines(posts: &[Post], parents: &[(u8, u8)], opens: &[(u8, Vec<Open>)], places: &[(u8, &[&str])]) -> Vec<(u8, u8, EdgeKind, bool)> {
        let parents: Vec<Parent> = parents.iter().map(|(p, c)| started(*p, *c)).collect();
        let opens: Opens = opens.iter().map(|(n, o)| (id(*n), o.clone())).collect();
        // The last project of a place is where the session is.
        let place = |seen: &[&str]| Place { project: seen.last().map(|p| p.to_string()).filter(|p| !p.is_empty()), projects: seen.iter().map(|p| p.to_string()).collect(), ..Place::default() };
        let places = places.iter().map(|(n, seen)| (id(*n), place(seen))).collect();
        let tree = assemble(&Sources { posts, parents: &parents, opens: &opens, places: &places, private: &|_, _| false }, &[], 1000);
        let short = |id: &str| u8::from_str_radix(&id[2..], 16).unwrap();
        tree.edges.iter().map(|e| (short(&e.from), short(&e.to), e.kind, e.main)).collect()
    }

    #[test]
    fn the_main_parent_is_cited_then_opened_then_started_and_the_first_opened_wins() {
        use EdgeKind::*;
        let old = [post("a", 1, 10, "p", &[]), post("b", 2, 20, "p", &[]), post("c", 3, 30, "p", &[])];
        let with = |cites: &[&str]| [old.as_slice(), &[post("d", 4, 100, "p", cites)]].concat();
        let opened = [(4, vec![open(2, "p", 50), open(1, "p", 60)])];
        assert_eq!(lines(&with(&["c"]), &[(3, 4)], &opened, &[]), [(3, 4, Cites, true), (2, 4, Opened, false), (1, 4, Opened, false)]);
        assert_eq!(lines(&with(&["a", "b"]), &[], &opened, &[]), [(2, 4, Cites, true), (1, 4, Cites, false)]);
        assert_eq!(lines(&with(&[]), &[(3, 4)], &opened, &[]), [(2, 4, Opened, true), (1, 4, Opened, false), (3, 4, Started, false)]);
        assert_eq!(lines(&with(&[]), &[(3, 4)], &[], &[]), [(3, 4, Started, true)]);
    }

    #[test]
    fn an_open_places_a_session_only_where_it_worked_and_a_citation_anywhere() {
        use EdgeKind::*;
        let posts = |cites: &[&str]| [post("a", 1, 10, "test", &[]), post("b", 2, 100, "awm", cites)];
        let opened = [(2, vec![open(1, "test", 50)])];
        assert_eq!(lines(&posts(&[]), &[], &opened, &[]), [(1, 2, Opened, false)]);
        assert_eq!(lines(&posts(&[]), &[], &opened, &[(2, &["test", "awm"])]), [(1, 2, Opened, true)], "it moved on afterwards");
        assert_eq!(lines(&posts(&["a"]), &[], &opened, &[]), [(1, 2, Cites, true)]);
        let newer = [post("a", 1, 70, "p", &[]), post("b", 2, 40, "p", &[])];
        assert_eq!(lines(&newer, &[], &[(2, vec![open(1, "p", 80)])], &[]), [], "a parent is the older of the two");
    }

    #[test]
    fn a_session_with_no_project_is_a_main_parent_only_when_cited() {
        use EdgeKind::*;
        let posts = |cites: &[&str]| [post("a", 1, 10, "p", &[]), post("b", 2, 100, "p", cites)];
        let opened = [(2, vec![open(1, "p", 50)])];
        let hub: [(u8, &[&str]); 1] = [(1, &["p", ""])];
        assert_eq!(lines(&posts(&[]), &[(1, 2)], &opened, &hub), [(1, 2, Opened, false)]);
        assert_eq!(lines(&posts(&["a"]), &[], &opened, &hub), [(1, 2, Cites, true)]);
    }

    #[test]
    fn a_scope_links_its_sessions_in_turn_when_nothing_else_does() {
        use EdgeKind::*;
        let mut posts = [post("a", 1, 10, "p", &[]), post("b", 2, 20, "p", &[]), post("c", 3, 30, "p", &["a"])];
        posts.iter_mut().for_each(|p| p.scope = "s".into());
        assert_eq!(lines(&posts, &[], &[], &[]), [(1, 2, Continues, true), (1, 3, Cites, true)]);
    }

    #[test]
    fn live_sessions_name_the_nodes_and_add_the_ones_without_posts() {
        let posts = [post("a", 1, 100, "p", &[])];
        let live = [row(1, json!({"project": "q"})), row(2, json!({"project": "q", "parent": id(1)}))];
        let from = Sources { posts: &posts, parents: &[], opens: &Opens::new(), places: &HashMap::new(), private: &|project, _| project == "p" };
        let tree = assemble(&from, &live, 1_800_000_000_000);
        let got: Vec<_> = tree.nodes.iter().map(|n| (n.title.as_str(), n.project.as_deref(), n.live, n.node.as_str(), n.private)).collect();
        assert_eq!(got, [("live 1", Some("q"), true, "mizar", true), ("live 2", Some("q"), true, "mizar", false)]);
        assert_eq!(tree.edges, [TreeEdge { from: id(1), to: id(2), kind: EdgeKind::Started, main: true }]);
    }

    #[test]
    fn a_cleared_session_follows_the_one_before_it_past_one_with_no_journal() {
        let posts = [post("a", 1, 100, "p", &[])];
        // Session 3 took up 2 at 500, and its row still holds the start of the job.
        let parents = [started(1, 2), Parent { cleared: Some(500), ..started(2, 3) }];
        let live = [row(3, json!({"project": "q", "started_at": 0.05}))];
        let from = Sources { posts: &posts, parents: &parents, opens: &Opens::new(), places: &HashMap::new(), private: &|_, _| false };
        let tree = assemble(&from, &live, 1000);
        assert_eq!(tree.nodes.iter().map(|n| (n.first, n.node.as_str())).collect::<Vec<_>>(), [(100, ""), (500, "mizar")]);
        assert_eq!(tree.edges, [TreeEdge { from: id(1), to: id(3), kind: EdgeKind::Started, main: true }]);
        let mut projects = vec!["q".to_string()];
        assert!(add_projects(&mut projects, &tree.nodes) && !add_projects(&mut projects, &tree.nodes));
        assert_eq!(projects, ["q", "p"], "a project keeps its place");
    }

    #[test]
    fn a_session_is_remembered_in_every_project_it_was_seen_in() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("places.json");
        let places = Places::open(file.clone());
        places.note(&[row(1, json!({"project": "test", "started_at": 5}))], 10);
        places.note(&[row(1, json!({"project": "awm", "started_at": 9}))], 20);
        places.note(&[row(1, json!({}))], 30);
        let kept = lock(&Places::open(file).kept)[&id(1)].clone();
        assert_eq!((kept.node.as_deref(), kept.project, kept.started), (Some("mizar"), None, Some(5000)));
        assert_eq!(kept.projects, BTreeSet::from(["awm".to_string(), "test".to_string()]));
    }

    #[tokio::test]
    async fn the_posts_are_read_once_and_the_opens_at_every_ask() {
        let fake = Fake::new(&[("mizar", true)]);
        let (dir, now) = (tempfile::tempdir().unwrap(), chrono::Utc::now());
        let row = |pid: &str, n: u8, ago: i64| {
            let ts = (now - chrono::Duration::minutes(ago)).to_rfc3339();
            json!({"id": pid, "project": "p", "scope": "s", "ts": ts, "body": "# Done\nmore", "meta": {"session": id(n)}})
        };
        fake.say("mizar", "fetch", json!({"posts": [row("a", 1, 9), row("b", 2, 1)]}));
        fake.say("mizar", "lineage", json!({"edges": [{"from": id(2), "to": id(1), "kind": "parent", "how": "start"}, {"from": id(2), "to": "50aa", "kind": "cite"}]}));
        let opened = json!({"opened": {id(2): [{"journal": "a", "project": "p", "session": id(1), "opened": now.timestamp_millis()}]}});
        fake.script("mizar", "reads", vec![Ok(json!({"opened": {}})), Ok(opened), Err(crate::fleet::CallError::Unsupported)]);
        let cache = TreeCache::new(fake.clone(), "mizar", dir.path(), Box::new(|_, _| false));
        let empty = Snapshot { sessions: vec![], nodes: vec![] };
        for (want, why) in [(EdgeKind::Started, "from the lineage"), (EdgeKind::Opened, "it opened one since"), (EdgeKind::Opened, "the last answer stands in")] {
            let tree = cache.get(30, &empty).await.unwrap();
            assert_eq!((tree.nodes.len(), tree.nodes[0].title.as_str()), (2, "Done"));
            assert_eq!(tree.edges, [TreeEdge { from: id(1), to: id(2), kind: want, main: true }], "{why}");
        }
        let asked: Vec<String> = fake.calls.lock().unwrap().iter().map(|c| c.2.clone()).collect();
        assert_eq!(asked, ["fetch", "reads", "lineage", "lineage", "reads", "reads"]);
    }
}
