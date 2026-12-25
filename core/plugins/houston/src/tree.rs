//! The session tree: the sessions that wrote journal posts lately and the live ones, with the lines between them.
//!
//! A session hangs under its main parent, and its other links show when it is selected
//! (docs/harness-chat/API.md § The tree). The journals of every node are read in the background and
//! kept, and so is the order. What this node's sessions opened, their parents and the live sessions
//! are read at answer time.

mod likeness;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_plugin_sdk::privacy;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use self::likeness::{pair, Item, Known, Links, Order, Vectors};
use crate::fleet::Fleet;
use crate::sessions::{platform_of, RunState, Session, Snapshot};
use crate::util::{self, cut, kept, lock, now_ms, text};

const TTL: Duration = Duration::from_secs(300);
const PAGE: usize = 200;
const PAGES_MAX: usize = 60;
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
/// How long another node may take before the tree goes on with what it last gave.
const PEER_TIMEOUT: Duration = Duration::from_secs(4);
const VECTORS_TIMEOUT: Duration = Duration::from_secs(60);
/// How soon a new family may start another sort.
const SORT_AGAIN: Duration = Duration::from_secs(20);
const FULL_SORT_MS: i64 = 7 * DAY_MS;
/// A window shorter than this sorts nothing anew, since it would forget the places of what it leaves out.
const FULL_SORT_DAYS: u32 = 30;
const JOIN_MAX: usize = 4000;
const TITLE_MAX: usize = 60;
const DAY_MS: i64 = 86_400_000;
/// The longest window a page may ask for, so a place outlives every tree it can show in.
const PLACE_KEEP_MS: i64 = crate::http::DAYS_MAX as i64 * DAY_MS;

/// What links two sessions (docs/harness-chat/API.md § The tree).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Follows,
    Continued,
    Seeded,
    Cleared,
    Started,
    Scope,
    Cites,
    Opened,
    Alike,
}

impl EdgeKind {
    /// The place among the kinds that a journal records as a parent, strongest first.
    fn rank(self) -> u8 {
        match self {
            EdgeKind::Follows => 0,
            EdgeKind::Continued | EdgeKind::Seeded => 1,
            EdgeKind::Cleared => 2,
            _ => 3,
        }
    }

    /// Whether the earlier session handed its work over, with a text.
    fn handed(self) -> bool {
        matches!(self, EdgeKind::Continued | EdgeKind::Seeded)
    }

    /// The kind of a parent link, as the journal names it.
    fn of(how: &str) -> Option<EdgeKind> {
        match how {
            "follows" => Some(EdgeKind::Follows),
            "continued" => Some(EdgeKind::Continued),
            "seeded" => Some(EdgeKind::Seeded),
            "clear" => Some(EdgeKind::Cleared),
            "start" => Some(EdgeKind::Started),
            _ => None,
        }
    }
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

/// A line from the older session `from` to the newer session `to`. A session has one `main` edge to it at most.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TreeEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    pub main: bool,
    /// When what the edge holds was written.
    pub at: i64,
    /// None when it has none, or when the title names something private.
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
    #[serde(skip)]
    holds: Holds,
}

/// Where the text of an edge is.
#[derive(Debug, Clone, Default, PartialEq)]
enum Holds {
    #[default]
    Nothing,
    /// The text that was handed over, kept with the link.
    Handover,
    Journal { id: String, on: String },
}

/// What one edge holds.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Join {
    pub title: Option<String>,
    pub text: String,
    pub at: i64,
}

/// How the page places the projects round the circle, and the families inside them by their roots.
/// The sessions with no project are the project "".
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Placing {
    pub projects: Vec<String>,
    pub families: Vec<String>,
    /// The colour of each project, in degrees. A project keeps the one it got first.
    pub hues: BTreeMap<String, u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Tree {
    pub nodes: Vec<TreeNode>,
    pub edges: Vec<TreeEdge>,
    pub order: Placing,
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
    /// The machine of the session.
    pub node: Option<String>,
    /// The node whose journal holds the post.
    pub on: String,
}

impl Post {
    fn name(&self) -> String {
        cut(self.title.as_deref().unwrap_or(&self.first_line), TITLE_MAX)
    }
}

/// A session `child` that began from `parent`, or took up its work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parent {
    pub child: String,
    pub parent: String,
    pub kind: EdgeKind,
    /// Where the child began.
    pub node: Option<String>,
    pub at: i64,
}

/// A post of the journal on the node `on`. A session writes to its own node's journal, and a post that
/// came over an edge says so in its author.
pub fn parse_post(v: &Value, on: &str) -> Option<Post> {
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
        node: text(meta, "node").or_else(|| text(v, "author").is_none_or(|a| !a.starts_with("peer:")).then(|| on.to_string())),
        on: on.into(),
        session,
        at,
    })
}

/// One journal that a session opened: who wrote it, and when it was first opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub journal: String,
    pub by: String,
    pub at: i64,
}

type Opens = HashMap<String, Vec<Open>>;

/// Where a session was seen while it ran. The journal holds only where it posted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    node: Option<String>,
    project: Option<String>,
    scope: Option<String>,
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
        let kept = kept(&file);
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
    if let Err(e) = util::save(file, kept) {
        tracing::warn!("houston: {} is not kept: {e}", file.display());
    }
}

/// What the tree is made of, beside the live sessions.
struct Sources<'a> {
    posts: &'a [&'a Post],
    parents: &'a [&'a Parent],
    opens: &'a [&'a Opens],
    places: &'a HashMap<String, Place>,
    private: &'a dyn Fn(&str, &str) -> bool,
    names_private: &'a dyn Fn(&str) -> bool,
}

impl Sources<'_> {
    /// The title of a post, unless the post or its title is about something private.
    fn title(&self, p: &Post) -> Option<String> {
        Some(p.name()).filter(|t| !t.is_empty() && !(self.private)(&p.project, &p.scope) && !(self.names_private)(t))
    }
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
    let mut links: HashMap<&str, Vec<&Parent>> = HashMap::new();
    for l in from.parents {
        links.entry(&l.child).or_default().push(l);
    }
    links.values_mut().for_each(|l| l.sort_by_key(|l| (l.kind.rank(), l.at)));
    let nodes: Vec<TreeNode> = ids.iter().map(|id| node_of(id, written.get(id).map(Vec::as_slice).unwrap_or_default(), running.get(id).copied(), links.get(id).map(Vec::as_slice).unwrap_or_default(), from, now)).collect();
    let edges = edges_of(&nodes, &written, live, &links, from);
    Tree { nodes, edges, at: now, ..Tree::default() }
}

fn node_of(id: &str, posts: &[&Post], row: Option<&Session>, links: &[&Parent], from: &Sources, now: i64) -> TreeNode {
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
        .or_else(|| last_post.map(|p| p.name()))
        .filter(|t| !(from.names_private)(t))
        .unwrap_or_default();
    // A cleared session's own record holds the start of the first session of its job.
    let cleared = links.iter().find(|l| l.kind == EdgeKind::Cleared).map(|l| l.at);
    let opened = from.opens.iter().filter_map(|o| o.get(id)).flatten().map(|o| o.at).min();
    let started = cleared.or_else(|| [row.and_then(|s| s.started_at), place.and_then(|p| p.started)].into_iter().flatten().min());
    let signs = [posts.first().map(|p| p.at), started, opened];
    let first = signs.into_iter().flatten().min().or(row.and_then(|s| s.active_at)).unwrap_or(now);
    let last = last_post.map(|p| p.at).into_iter().chain(row.and_then(|s| s.active_at)).max().unwrap_or(first).max(first);
    let hidden = |project: &str, scope: &str| (from.private)(project, scope);
    TreeNode {
        id: id.into(),
        title,
        node: row.map(|s| s.node.clone()).or_else(|| place?.node.clone()).or_else(|| posts.iter().find_map(|p| p.node.clone())).or_else(|| links.iter().find_map(|l| l.node.clone())).unwrap_or_default(),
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

/// The last journal that `posts` held by `when`.
fn last_by<'a>(posts: &[&'a Post], when: i64) -> Option<&'a Post> {
    posts.iter().rev().find(|p| p.at <= when).copied()
}

/// An edge that holds the journal `post`, or nothing since `at` when there is none.
fn journal_edge(from: &str, to: &str, kind: EdgeKind, post: Option<&Post>, at: i64, sources: &Sources) -> TreeEdge {
    let title = post.and_then(|p| sources.title(p));
    let holds = post.filter(|_| title.is_some()).map_or(Holds::Nothing, |p| Holds::Journal { id: p.id.clone(), on: p.on.clone() });
    TreeEdge { from: from.into(), to: to.into(), kind, main: false, at: post.map_or(at, |p| p.at), title, score: None, holds }
}

fn edges_of(nodes: &[TreeNode], written: &BTreeMap<&str, Vec<&Post>>, live: &[Session], links: &HashMap<&str, Vec<&Parent>>, from: &Sources) -> Vec<TreeEdge> {
    let by_id: HashMap<&str, &TreeNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let posts: HashMap<&str, &Post> = from.posts.iter().map(|p| (p.id.as_str(), *p)).collect();
    let starter: HashMap<&str, &str> = live.iter().filter_map(|s| Some((s.id.as_str(), s.parent.as_deref()?))).collect();
    let up = |id: &str| links.get(id).map(|l| l[0].parent.as_str()).or_else(|| starter.get(id).copied());
    // A session that ended with no journal is not in the tree, so its child follows the one before it.
    let shown = |id: &'_ str| -> Option<&TreeNode> {
        let mut seen = HashSet::new();
        let mut at = id.to_string();
        while seen.insert(at.clone()) {
            if let Some(n) = by_id.get(at.as_str()) {
                return Some(n);
            }
            at = up(&at)?.to_string();
        }
        None
    };
    let mut scopes: BTreeMap<(&str, &Option<String>), Vec<&TreeNode>> = BTreeMap::new();
    for n in nodes {
        if let Some(project) = &n.project {
            scopes.entry((project, &n.scope)).or_default().push(n);
        }
    }
    let mut previous: HashMap<&str, &TreeNode> = HashMap::new();
    for run in scopes.values_mut() {
        run.sort_by_key(|n| (n.first, &n.id));
        previous.extend(run.windows(2).map(|w| (w[1].id.as_str(), w[0])));
    }

    let mut edges = vec![];
    for child in nodes {
        let to = child.id.as_str();
        let own = written.get(to).map(Vec::as_slice).unwrap_or_default();
        let older = |p: &TreeNode| (p.first, &p.id) < (child.first, &child.id);
        let left_by = |p: &TreeNode, kind| journal_edge(&p.id, to, kind, written.get(p.id.as_str()).and_then(|w| last_by(w, child.first)), child.first, from);

        let mut mine: Vec<TreeEdge> = vec![];
        for l in links.get(to).into_iter().flatten() {
            let Some(parent) = shown(&l.parent).filter(|p| older(p) && !mine.iter().any(|e| e.kind == l.kind && e.from == p.id)) else { continue };
            mine.push(if l.kind.handed() {
                let title = Some(parent.title.clone()).filter(|t| !t.is_empty() && !parent.private);
                let holds = if title.is_some() { Holds::Handover } else { Holds::Nothing };
                TreeEdge { from: parent.id.clone(), to: to.into(), kind: l.kind, main: false, at: l.at, title, score: None, holds }
            } else {
                left_by(parent, l.kind)
            });
        }
        if links.get(to).is_none_or(|l| !l.iter().any(|l| matches!(l.kind, EdgeKind::Cleared | EdgeKind::Started))) {
            mine.extend(starter.get(to).and_then(|by| shown(by)).filter(|p| older(p)).map(|p| left_by(p, EdgeKind::Started)));
        }
        // A session sits in the project it works in. A link from another one only shows.
        let main = mine.iter_mut().find(|e| by_id[e.from.as_str()].project == child.project);
        match (main, previous.get(to)) {
            (Some(e), _) => e.main = true,
            (None, Some(p)) => mine.push(TreeEdge { main: true, ..left_by(p, EdgeKind::Scope) }),
            _ => {}
        }

        // Of several journals of one session, the newest stands for them.
        let mut cited: BTreeMap<&str, &Post> = BTreeMap::new();
        for p in own.iter().flat_map(|p| &p.reply_to).filter_map(|r| posts.get(r.as_str())) {
            cited.entry(&p.session).and_modify(|q| *q = if p.at > q.at { p } else { q }).or_insert(p);
        }
        let mut opened: BTreeMap<&str, (Option<&Post>, i64)> = BTreeMap::new();
        for o in from.opens.iter().filter_map(|opens| opens.get(to)).flatten().filter(|o| !cited.contains_key(o.by.as_str())) {
            let found = (posts.get(o.journal.as_str()).copied(), o.at);
            let at = |(p, at): &(Option<&Post>, i64)| p.map_or(*at, |p| p.at);
            opened.entry(&o.by).and_modify(|q| *q = if at(&found) > at(q) { found } else { *q }).or_insert(found);
        }
        let read = cited.into_iter().map(|(by, p)| (by, EdgeKind::Cites, Some(p), p.at)).chain(opened.into_iter().map(|(by, (p, at))| (by, EdgeKind::Opened, p, at)));
        mine.extend(read.filter(|(by, ..)| by_id.get(by).is_some_and(|p| older(p))).map(|(by, kind, p, at)| journal_edge(by, to, kind, p, at, from)));
        edges.extend(mine);
    }
    edges
}

/// The sessions as the sort sees them, and how often each two are linked.
fn items_of(tree: &Tree) -> (Vec<Item>, Links) {
    let parent: HashMap<&str, &str> = tree.edges.iter().filter(|e| e.main).map(|e| (e.to.as_str(), e.from.as_str())).collect();
    // A parent is older than its child, so the way up ends.
    let root = |id: &str| std::iter::successors(Some(id), |at| parent.get(at).copied()).last().unwrap_or(id).to_string();
    let item = |n: &TreeNode| Item { id: n.id.clone(), project: n.project.clone().unwrap_or_default(), root: root(&n.id), parent: parent.get(n.id.as_str()).map(|p| p.to_string()) };
    let mut links = Links::new();
    for e in &tree.edges {
        *links.entry(pair(&e.from, &e.to)).or_default() += 1;
    }
    (tree.nodes.iter().map(item).collect(), links)
}

/// The edges between alike sessions of two families that nothing else links.
fn alike_edges(pairs: &[(String, String, f32)], tree: &Tree, items: &[Item], links: &Links, from: &Sources) -> Vec<TreeEdge> {
    let nodes: HashMap<&str, (&TreeNode, &Item)> = tree.nodes.iter().zip(items).map(|(n, i)| (n.id.as_str(), (n, i))).collect();
    let mut last: HashMap<&str, &Post> = HashMap::new();
    for p in from.posts {
        last.entry(&p.session).and_modify(|q| *q = if p.at > q.at { p } else { q }).or_insert(p);
    }
    let edge = |(a, b, score): &(String, String, f32)| {
        let ((a, x), (b, y)) = (nodes.get(a.as_str())?, nodes.get(b.as_str())?);
        if x.root == y.root || links.contains_key(&pair(&a.id, &b.id)) {
            return None;
        }
        let (old, new) = if (a.first, &a.id) < (b.first, &b.id) { (a, b) } else { (b, a) };
        Some(TreeEdge { score: Some(*score), ..journal_edge(&old.id, &new.id, EdgeKind::Alike, last.get(old.id.as_str()).copied(), old.last, from) })
    };
    pairs.iter().filter_map(edge).collect()
}

/// What one node's journal says of the sessions of a window.
#[derive(Debug, Clone, Default)]
struct History {
    posts: Vec<Post>,
    parents: Vec<Parent>,
    opens: Opens,
}

/// The histories of one window, by node.
#[derive(Clone)]
struct Base {
    nodes: Arc<BTreeMap<String, History>>,
    built: tokio::time::Instant,
    refreshing: bool,
}

/// What the last sort found.
#[derive(Default)]
struct Sorted {
    order: Order,
    alike: Vec<(String, String, f32)>,
    vectors: Vectors,
    tried: Option<tokio::time::Instant>,
}

/// Whether a project and scope carry a private mark.
pub type PrivateCheck = Box<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// `text` as words in lower case, with one space round each.
fn words(text: &str) -> String {
    let split = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    split.fold(" ".to_string(), |out, w| out + &w.to_lowercase() + " ")
}

/// Whether `title` names a project or a scope of `marks`. Marks that cannot be read hide every title.
fn names_private(title: &str, marks: Option<&[privacy::Mark]>) -> bool {
    let title = words(title);
    marks.is_none_or(|marks| marks.iter().any(|m| title.contains(&words(m.scope.as_deref().unwrap_or(&m.project)))))
}

pub struct TreeCache {
    fleet: Arc<dyn Fleet>,
    /// This node, whose journal must answer. The others may.
    node: String,
    private: PrivateCheck,
    marks: fn() -> Option<Vec<privacy::Mark>>,
    places: Places,
    /// Per window of days.
    bases: Mutex<HashMap<u32, Base>>,
    /// One build at a time, so a second browser waits for the first build instead of making another.
    building: tokio::sync::Mutex<()>,
    /// The last good answers of this node, which stand in when its journal does not answer.
    parents: Mutex<Arc<Vec<Parent>>>,
    opens: Mutex<Arc<Opens>>,
    /// The order is kept across a restart.
    sorted: Mutex<Sorted>,
    order_file: PathBuf,
    hues: Mutex<BTreeMap<String, u16>>,
    hues_file: PathBuf,
    sorting: AtomicBool,
    /// Per window, the edges last given to a page, for [`TreeCache::join`].
    edges: Mutex<HashMap<u32, Arc<Vec<TreeEdge>>>>,
}

fn apart(a: u16, b: u16) -> u16 {
    let d = a.abs_diff(b) % 360;
    d.min(360 - d)
}

/// Give each of `row` that has no hue one far from its neighbours', and then far from all others'. Whether any was given.
fn give_hues(hues: &mut BTreeMap<String, u16>, row: &[&String]) -> bool {
    let mut given = false;
    for (i, project) in row.iter().enumerate().filter(|(_, p)| !p.is_empty()) {
        if hues.contains_key(*project) {
            continue;
        }
        let beside = [row[..i].iter().rev().find_map(|p| hues.get(*p)), row[i + 1..].iter().find_map(|p| hues.get(*p))];
        let score = |h: u16| {
            let near = beside.iter().flatten().map(|b| apart(h, **b)).min().unwrap_or(180).min(60);
            (near, hues.values().map(|other| apart(h, *other)).min().unwrap_or(180))
        };
        let best = (0..360).step_by(5).rev().max_by_key(|h| score(*h)).unwrap_or(0);
        hues.insert((*project).clone(), best);
        given = true;
    }
    given
}

impl TreeCache {
    pub fn new(fleet: Arc<dyn Fleet>, node: &str, state_dir: &Path, private: PrivateCheck) -> Arc<TreeCache> {
        let (order_file, hues_file) = (state_dir.join("order.json"), state_dir.join("hues.json"));
        Arc::new(TreeCache {
            fleet,
            node: node.into(),
            private,
            marks: || privacy::marks().ok(),
            places: Places::open(state_dir.join("places.json")),
            bases: Mutex::default(),
            building: Default::default(),
            parents: Mutex::default(),
            opens: Mutex::default(),
            sorted: Mutex::new(Sorted { order: kept(&order_file), ..Sorted::default() }),
            order_file,
            hues: Mutex::new(kept(&hues_file)),
            hues_file,
            sorting: AtomicBool::new(false),
            edges: Mutex::default(),
        })
    }

    /// Note where each live session works now.
    pub fn note(&self, live: &Snapshot) {
        self.places.note(&live.sessions, now_ms());
    }

    /// The machine where a session was last seen.
    pub fn seen_on(&self, id: &str) -> Option<String> {
        lock(&self.places.kept).get(id)?.node.clone()
    }

    /// Whether a private mark covers a project and scope.
    pub fn hides(&self, project: &str, scope: &str) -> bool {
        (self.private)(project, scope)
    }

    /// Whether a private mark covers the place where a session was last seen. A session never seen counts as private.
    pub fn hides_session(&self, id: &str) -> bool {
        lock(&self.places.kept).get(id).is_none_or(|p| p.project.as_deref().is_some_and(|project| self.hides(project, p.scope.as_deref().unwrap_or_default())))
    }

    /// The tree of the last `days` days. The first ask reads the journals. A later ask gets the kept ones, and one past five minutes old starts a new read.
    pub async fn get(self: &Arc<Self>, days: u32, live: &Snapshot) -> Result<Tree, String> {
        let kept = {
            let mut bases = lock(&self.bases);
            bases.get_mut(&days).map(|b| {
                let stale = b.built.elapsed() > TTL && !b.refreshing;
                b.refreshing |= stale;
                (b.clone(), stale)
            })
        };
        let running: Vec<String> = live.sessions.iter().map(|s| s.id.clone()).collect();
        let base = match kept {
            Some((base, stale)) => {
                if stale {
                    let me = self.clone();
                    tokio::spawn(async move {
                        if let Err(e) = me.build(days, running, true).await {
                            tracing::warn!("houston: the tree could not be rebuilt: {e}");
                            if let Some(b) = lock(&me.bases).get_mut(&days) {
                                b.refreshing = false;
                            }
                        }
                    });
                }
                base
            }
            None => self.build(days, running, false).await?,
        };
        self.note(live);
        let posts: Vec<&Post> = base.nodes.values().flat_map(|h| &h.posts).collect();
        let shown: BTreeSet<&str> = posts.iter().map(|p| p.session.as_str()).chain(live.sessions.iter().map(|s| s.id.as_str())).collect();
        let (opens, parents) = tokio::join!(self.opens(&shown), self.parents(&shown));
        let away = || base.nodes.iter().filter(|(node, _)| **node != self.node).map(|(_, h)| h);
        let parents: Vec<&Parent> = parents.iter().chain(away().flat_map(|h| &h.parents)).collect();
        let opens: Vec<&Opens> = std::iter::once(opens.as_ref()).chain(away().map(|h| &h.opens)).collect();
        let marks = (self.marks)();
        let (mut tree, items, links) = {
            let places = lock(&self.places.kept);
            let names = |title: &str| names_private(title, marks.as_deref());
            let from = Sources { posts: &posts, parents: &parents, opens: &opens, places: &places, private: self.private.as_ref(), names_private: &names };
            let mut tree = assemble(&from, &live.sessions, now_ms());
            let (items, links) = items_of(&tree);
            let alike = alike_edges(&lock(&self.sorted).alike, &tree, &items, &links, &from);
            tree.edges.extend(alike);
            (tree, items, links)
        };
        let (projects, families) = lock(&self.sorted).order.of(&items);
        let hues = self.hues(&projects, live);
        tree.order = Placing { projects, families, hues };
        self.sort_behind(days, items, links);
        lock(&self.edges).insert(days, Arc::new(tree.edges.clone()));
        Ok(tree)
    }

    /// The colour of each of `projects`, which are in their order round the wheel.
    fn hues(&self, projects: &[String], live: &Snapshot) -> BTreeMap<String, u16> {
        let working: HashSet<&str> = live.sessions.iter().map(|s| s.project.as_deref().unwrap_or_default()).collect();
        let shown: Vec<&String> = projects.iter().filter(|p| working.contains(p.as_str())).collect();
        let mut hues = lock(&self.hues);
        // The wheel folds away what has nothing live, so those that show get theirs first.
        if give_hues(&mut hues, &shown) | give_hues(&mut hues, &projects.iter().collect::<Vec<_>>()) {
            save(&self.hues_file, &*hues);
        }
        projects.iter().filter_map(|p| Some((p.clone(), *hues.get(p)?))).collect()
    }

    /// What an edge of the last tree holds: a journal, or what was handed over. None when no tree had the edge.
    pub async fn join(&self, from: &str, to: &str, kind: &str) -> Result<Option<Join>, String> {
        let shown: Vec<Arc<Vec<TreeEdge>>> = lock(&self.edges).values().cloned().collect();
        let Some(edge) = shown.iter().flat_map(|e| e.iter()).find(|e| e.from == from && e.to == to && json!(e.kind) == kind) else { return Ok(None) };
        let text = match &edge.holds {
            Holds::Nothing => String::new(),
            Holds::Handover => {
                let answer = self.fleet.call("journal", "lineage", json!({"sessions": [to], "text": true}), &self.node, CALL_TIMEOUT).await.map_err(|e| e.to_string())?;
                let edges = answer.get("edges").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
                // The edge starts at an older session when the one that handed over is not in the tree.
                let mut given: Vec<&Value> = edges.iter().filter(|e| text(e, "from").as_deref() == Some(to) && e.get("how") == Some(&json!(kind))).collect();
                given.sort_by_key(|e| text(e, "to").as_deref() != Some(from));
                given.first().and_then(|e| text(e, "text")).unwrap_or_default()
            }
            Holds::Journal { id, on } => {
                let answer = self.fleet.call("journal", "fetch", json!({"post_id": id}), on, CALL_TIMEOUT).await.map_err(|e| e.to_string())?;
                text(&answer["posts"][0], "body").unwrap_or_default()
            }
        };
        Ok(Some(Join { title: edge.title.clone(), text: cut(&text, JOIN_MAX - 1), at: edge.at }))
    }

    async fn build(&self, days: u32, running: Vec<String>, again: bool) -> Result<Base, String> {
        let _one = self.building.lock().await;
        let before = lock(&self.bases).get(&days).cloned();
        if let Some(b) = before.clone().filter(|_| !again) {
            return Ok(b);
        }
        let cutoff = now_ms() - i64::from(days) * DAY_MS;
        let mut nodes = self.fleet.serving("journal");
        nodes.retain(|n| *n != self.node);
        nodes.push(self.node.clone());
        let read = join_all(nodes.iter().map(|node| async {
            if *node == self.node {
                return self.posts(node, cutoff).await;
            }
            tokio::time::timeout(PEER_TIMEOUT, self.posts(node, cutoff)).await.unwrap_or_else(|_| Err("it took too long".into()))
        }))
        .await;
        let mut histories: BTreeMap<String, History> = before.map(|b| b.nodes.as_ref().clone()).unwrap_or_default();
        for (node, posts) in nodes.iter().zip(read) {
            match posts {
                Ok(posts) => histories.entry(node.clone()).or_default().posts = posts,
                Err(e) if *node == self.node => return Err(e),
                Err(e) => tracing::info!("houston: the tree goes on without the journal of {node}: {e}"),
            }
        }
        let shown: BTreeSet<String> = histories.values().flat_map(|h| &h.posts).map(|p| p.session.clone()).chain(running).collect();
        let away: Vec<&String> = nodes.iter().filter(|n| **n != self.node).collect();
        let ask = |verb, node| self.fleet.call("journal", verb, json!({"sessions": shown}), node, PEER_TIMEOUT);
        let links = join_all(away.iter().map(|node| async { tokio::join!(ask("reads", node), ask("lineage", node)) })).await;
        for (node, (opens, parents)) in away.into_iter().zip(links) {
            let history = histories.entry(node.clone()).or_default();
            if let Ok(answer) = opens {
                history.opens = opens_of(&answer);
            }
            if let Ok(answer) = parents {
                history.parents = parents_of(&answer);
            }
        }
        let base = Base { nodes: Arc::new(histories), built: tokio::time::Instant::now(), refreshing: false };
        lock(&self.bases).insert(days, base.clone());
        Ok(base)
    }

    /// Read the vectors and place what has no place, when the last sort is old or something new came.
    fn sort_behind(self: &Arc<Self>, days: u32, items: Vec<Item>, links: Links) {
        let due = {
            let sorted = lock(&self.sorted);
            let wait = if sorted.order.holds(&items) { TTL } else { SORT_AGAIN };
            sorted.tried.is_none_or(|t| t.elapsed() > wait)
        };
        if !due || self.sorting.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            me.sort(days, items, links).await;
            lock(&me.sorted).tried = Some(tokio::time::Instant::now());
            me.sorting.store(false, Ordering::SeqCst);
        });
    }

    async fn sort(self: &Arc<Self>, days: u32, items: Vec<Item>, links: Links) {
        let fresh = self.vectors(&items).await;
        let (vectors, order) = {
            let mut sorted = lock(&self.sorted);
            sorted.vectors.extend(fresh);
            let shown: HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
            sorted.vectors.retain(|id, _| shown.contains(id.as_str()));
            (sorted.vectors.clone(), sorted.order.clone())
        };
        if vectors.is_empty() {
            return;
        }
        let now = now_ms();
        let full = order.sessions.is_empty() || (days >= FULL_SORT_DAYS && now - order.sorted_at > FULL_SORT_MS);
        let sort = move || {
            let (mut next, alike) = Known { items: &items, links: &links, vectors: &vectors }.sort(&order, full);
            next.sorted_at = if full { now } else { order.sorted_at };
            (next != order, next, alike)
        };
        let Ok((moved, order, alike)) = tokio::task::spawn_blocking(sort).await else { return };
        if moved {
            save(&self.order_file, &order);
        }
        let mut sorted = lock(&self.sorted);
        (sorted.order, sorted.alike) = (order, alike);
    }

    /// The vectors of `items` from every node that gives them. This node's word stands where two know a session.
    async fn vectors(&self, items: &[Item]) -> Vectors {
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        let nodes = self.fleet.serving("journal");
        let answers = join_all(nodes.iter().map(|node| self.fleet.call("journal", "vectors", json!({"sessions": ids}), node, VECTORS_TIMEOUT))).await;
        let mut out = Vectors::new();
        for (node, answer) in nodes.iter().zip(answers) {
            match answer {
                Ok(answer) if *node == self.node => out.extend(vectors_of(&answer)),
                Ok(answer) => vectors_of(&answer).for_each(|(id, v)| {
                    out.entry(id).or_insert(v);
                }),
                Err(e) => tracing::info!("houston: no session vectors from {node}: {e}"),
            }
        }
        // A sum over vectors of two lengths would be nonsense.
        let dim = out.values().map(Vec::len).max().unwrap_or(0);
        out.retain(|_, v| v.len() == dim);
        out
    }

    /// What each session of the tree opened here, asked anew so that a link shows as soon as it exists.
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

    /// The journal posts of `node` since `cutoff`, newest first, paged back through `before_ts`.
    async fn posts(&self, node: &str, cutoff: i64) -> Result<Vec<Post>, String> {
        let (mut out, mut before) = (vec![], None::<String>);
        for _ in 0..PAGES_MAX {
            let mut args = json!({"tags": "journal", "limit": PAGE, "order": "desc"});
            if let Some(ts) = &before {
                args["before_ts"] = json!(ts);
            }
            let page = self.fleet.call("journal", "fetch", args, node, CALL_TIMEOUT).await.map_err(|e| e.to_string())?;
            let rows = page.get("posts").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            out.extend(rows.iter().filter_map(|r| parse_post(r, node)).filter(|p| p.at >= cutoff));
            let oldest = rows.last().and_then(|r| r.get("ts")).and_then(Value::as_str).map(str::to_string);
            let reached = oldest.as_deref().and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok()).is_none_or(|t| t.timestamp_millis() < cutoff);
            if rows.len() < PAGE || reached || oldest == before {
                break;
            }
            before = oldest;
        }
        Ok(out)
    }

    /// The parents of `sessions` that this node knows, of their parents and so on.
    async fn parents(&self, sessions: &BTreeSet<&str>) -> Arc<Vec<Parent>> {
        match self.fleet.call("journal", "lineage", json!({"sessions": sessions}), &self.node, CALL_TIMEOUT).await {
            Ok(answer) => {
                let parents = Arc::new(parents_of(&answer));
                *lock(&self.parents) = parents.clone();
                parents
            }
            Err(e) => {
                tracing::warn!("houston: the parents did not come: {e}");
                lock(&self.parents).clone()
            }
        }
    }
}

/// The vectors of a `vectors` answer.
fn vectors_of(answer: &Value) -> impl Iterator<Item = (String, Vec<f32>)> + '_ {
    let rows = answer.get("vectors").and_then(Value::as_object).into_iter().flatten();
    rows.filter_map(|(id, packed)| {
        let bytes = STANDARD.decode(packed.as_str()?).ok()?;
        Some((id.clone(), bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()))
    })
}

/// The sessions of a `reads` answer, each with what it opened. A journal that names no session links to none.
fn opens_of(answer: &Value) -> Opens {
    let rows = answer.get("opened").and_then(Value::as_object).into_iter().flatten();
    rows.map(|(reader, opened)| {
        let opened = opened.as_array().into_iter().flatten();
        (reader.clone(), opened.filter_map(|o| Some(Open { journal: text(o, "journal")?, by: text(o, "session")?, at: o.get("opened")?.as_i64()? })).collect())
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
            let kind = EdgeKind::of(e.get("how")?.as_str()?)?;
            let at = (e.get("at").and_then(Value::as_f64).unwrap_or(0.0) * 1000.0) as i64;
            Some(Parent { child: text(e, "from")?, parent: text(e, "to")?, kind, node: text(e, "node"), at })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::tests::Fake;
    use crate::fleet::CallError;
    use crate::sessions::session_of;

    fn id(n: u8) -> String {
        format!("cc{n:032x}")
    }

    /// A journal `pid` of session `n` in `project`, and the journals it cites.
    fn post(pid: &str, n: u8, at: i64, project: &str, cites: &[&str]) -> Post {
        let reply_to = cites.iter().map(|c| c.to_string()).collect();
        Post { id: pid.into(), session: id(n), project: project.into(), scope: pid.into(), at, title: Some(format!("title {pid}")), first_line: "x".into(), reply_to, node: None, on: "mizar".into() }
    }

    fn open(journal: &str, by: u8, at: i64) -> Open {
        Open { journal: journal.into(), by: id(by), at }
    }

    fn row(n: u8, extra: Value) -> Session {
        let mut row = json!({"session_id": id(n), "name": format!("live {n}"), "state": "working", "active_at": "2026-12-12T10:33:48Z"});
        row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        session_of("mizar", &row).unwrap()
    }

    fn link(parent: u8, child: u8, kind: EdgeKind, at: i64) -> Parent {
        Parent { child: id(child), parent: id(parent), kind, node: Some("altair".into()), at }
    }

    /// The tree of these records, where the project `secret` is private and no title may name it.
    fn grown(posts: &[Post], parents: &[Parent], opens: &[(u8, Vec<Open>)], places: &[(u8, &str)], live: &[Session]) -> Tree {
        let opens: Opens = opens.iter().map(|(n, o)| (id(*n), o.clone())).collect();
        let place = |now: &str| Place { project: Some(now.to_string()).filter(|p| !p.is_empty()), ..Place::default() };
        let places = places.iter().map(|(n, now)| (id(*n), place(now))).collect();
        let (posts, parents): (Vec<&Post>, Vec<&Parent>) = (posts.iter().collect(), parents.iter().collect());
        let from = Sources { posts: &posts, parents: &parents, opens: &[&opens], places: &places, private: &|project, _| project == "secret", names_private: &|t| t.contains("secret") };
        assemble(&from, live, 1000)
    }

    /// The lines of a tree as `(parent, child, kind, main)`.
    fn lines(tree: &Tree) -> Vec<(u8, u8, EdgeKind, bool)> {
        let short = |id: &str| u8::from_str_radix(&id[2..], 16).unwrap();
        tree.edges.iter().map(|e| (short(&e.from), short(&e.to), e.kind, e.main)).collect()
    }

    #[test]
    fn the_main_parent_is_the_one_continued_then_cleared_then_started_then_the_last_of_the_scope() {
        use EdgeKind::*;
        let mut posts = [post("a", 1, 10, "p", &[]), post("b", 2, 20, "p", &[]), post("c", 3, 30, "p", &[]), post("d", 4, 100, "p", &["b"])];
        posts[2].scope = "d".into();
        let all = [link(1, 4, Started, 40), link(2, 4, Cleared, 41), link(1, 4, Seeded, 90), link(3, 4, Continued, 60)];
        let of = |links: &[Parent]| lines(&grown(&posts, links, &[], &[], &[]));
        assert_eq!(of(&all), [(3, 4, Continued, true), (1, 4, Seeded, false), (2, 4, Cleared, false), (1, 4, Started, false), (2, 4, Cites, false)]);
        let named = [&all[..], &[link(2, 4, Follows, 95)]].concat();
        assert_eq!(of(&named)[..2], [(2, 4, Follows, true), (3, 4, Continued, false)], "the one named comes first");
        assert_eq!(of(&all[..2])[0], (2, 4, Cleared, true));
        assert_eq!(of(&all[..1])[0], (1, 4, Started, true));
        assert_eq!(of(&[]), [(3, 4, Scope, true), (2, 4, Cites, false)], "a citation is a link only");
        assert_eq!(of(&[link(4, 3, Continued, 200)]), of(&[]), "a parent is the older of the two");
    }

    #[test]
    fn a_link_from_another_project_shows_and_places_nothing() {
        use EdgeKind::*;
        let posts = [post("a", 1, 10, "awm", &[]), post("b", 2, 100, "avatar", &[])];
        let links = [link(1, 2, Started, 50)];
        let opened = [(2, vec![open("a", 1, 60)])];
        assert_eq!(lines(&grown(&posts, &links, &opened, &[], &[])), [(1, 2, Started, false), (1, 2, Opened, false)]);
        assert_eq!(lines(&grown(&posts, &links, &[], &[(1, "avatar")], &[])), [(1, 2, Started, true)], "it works there now");
        assert_eq!(lines(&grown(&posts, &links, &[], &[(1, ""), (2, "")], &[])), [(1, 2, Started, true)], "both in the lobby");
        assert_eq!(lines(&grown(&posts, &[], &[], &[(1, ""), (2, "")], &[])), [], "the lobby is no scope");
    }

    #[test]
    fn an_edge_names_the_journal_it_holds_and_never_something_private() {
        let mut posts = [post("a", 1, 10, "p", &[]), post("b", 1, 20, "p", &[]), post("c", 1, 300, "p", &[]), post("s", 2, 30, "secret", &[]), post("d", 3, 100, "p", &["a", "b", "s"])];
        let links = [link(1, 3, EdgeKind::Started, 40)];
        let held = |posts: &[Post]| -> Vec<_> {
            let tree = grown(posts, &links, &[(3, vec![open("c", 1, 400)])], &[], &[]);
            tree.edges.iter().map(|e| (e.kind, e.at, e.title.clone(), e.holds != Holds::Nothing)).collect()
        };
        let named = |t: &str| Some(format!("title {t}"));
        assert_eq!(held(&posts), [(EdgeKind::Started, 20, named("b"), true), (EdgeKind::Cites, 20, named("b"), true), (EdgeKind::Cites, 30, None, false)]);
        posts[1].title = Some("the secret plan".into());
        assert_eq!(held(&posts)[0], (EdgeKind::Started, 20, None, false));
        posts[4].title = Some("more secret plans".into());
        assert_eq!(grown(&posts, &[], &[], &[], &[]).nodes[2].title, "", "nor does a node");
    }

    #[test]
    fn a_title_is_private_by_the_words_of_a_mark_and_when_no_mark_can_be_read() {
        let mark = |project: &str, scope: Option<&str>| privacy::Mark { project: project.into(), scope: scope.map(str::to_string), path: "/x".into() };
        let marks = [mark("blue-heron", None), mark("open", Some("night-shift"))];
        for (title, want) in [("Blue Heron: done", true), ("fix blue_heron", true), ("blueheron", false), ("open work", false), ("the night shift", true)] {
            assert_eq!(names_private(title, Some(&marks)), want, "{title}");
        }
        assert!(names_private("anything", None));
    }

    #[test]
    fn live_sessions_name_the_nodes_and_add_the_ones_without_posts() {
        let live = [row(1, json!({"project": "q"})), row(2, json!({"project": "q", "parent": id(1)}))];
        let tree = grown(&[post("a", 1, 100, "secret", &[])], &[], &[], &[], &live);
        let got: Vec<_> = tree.nodes.iter().map(|n| (n.title.as_str(), n.project.as_deref(), n.live, n.node.as_str(), n.private)).collect();
        assert_eq!(got, [("live 1", Some("q"), true, "mizar", true), ("live 2", Some("q"), true, "mizar", false)]);
        assert_eq!(lines(&tree), [(1, 2, EdgeKind::Started, true)]);
        let live = [row(1, json!({"project": "p"})), row(2, json!({"project": "p"})), row(3, json!({"project": "p", "parent": id(1)}))];
        let tree = grown(&[], &[link(2, 3, EdgeKind::Follows, 900)], &[], &[], &live);
        assert_eq!(lines(&tree)[1..], [(2, 3, EdgeKind::Follows, true), (1, 3, EdgeKind::Started, false)], "its starter still shows");
    }

    #[test]
    fn a_cleared_session_follows_the_one_before_it_past_one_with_no_journal() {
        // Session 3 took up 2 at 500, and its row still holds the start of the job.
        let links = [link(1, 2, EdgeKind::Started, 200), link(2, 3, EdgeKind::Cleared, 500)];
        let tree = grown(&[post("a", 1, 100, "p", &[])], &links, &[], &[], &[row(3, json!({"project": "p", "started_at": 0.05}))]);
        assert_eq!(tree.nodes.iter().map(|n| (n.first, n.node.as_str())).collect::<Vec<_>>(), [(100, ""), (500, "mizar")]);
        assert_eq!(lines(&tree), [(1, 3, EdgeKind::Cleared, true)]);
    }

    #[test]
    fn a_session_is_remembered_where_it_was_last() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("places.json");
        let places = Places::open(file.clone());
        places.note(&[row(1, json!({"project": "test", "started_at": 5}))], 10);
        places.note(&[row(1, json!({"project": "awm", "started_at": 9}))], 20);
        places.note(&[row(1, json!({}))], 30);
        let kept = lock(&Places::open(file).kept)[&id(1)].clone();
        assert_eq!((kept.node.as_deref(), kept.project, kept.started), (Some("mizar"), None, Some(5000)));
    }

    /// A journal row of session `n`, written `ago` minutes ago.
    fn journal(pid: &str, n: u8, ago: i64) -> Value {
        let ts = (chrono::Utc::now() - chrono::Duration::minutes(ago)).to_rfc3339();
        json!({"id": pid, "project": "p", "scope": pid, "ts": ts, "author": "agent:p/s", "body": "# Done\nmore", "meta": {"session": id(n)}})
    }

    fn cache(fake: &Arc<Fake>, dir: &Path) -> Arc<TreeCache> {
        let mut cache = TreeCache::new(fake.clone(), "mizar", dir, Box::new(|_, _| false));
        Arc::get_mut(&mut cache).unwrap().marks = || Some(vec![]);
        cache
    }

    const EMPTY: Snapshot = Snapshot { sessions: vec![], nodes: vec![] };

    #[tokio::test]
    async fn the_posts_are_read_once_and_a_link_shows_at_the_next_ask() {
        let fake = Fake::new(&[("mizar", true)]);
        let dir = tempfile::tempdir().unwrap();
        fake.say("mizar", "fetch", json!({"posts": [journal("a", 1, 9), journal("b", 2, 1)]}));
        let edge = |how: &str| json!({"from": id(2), "to": id(1), "kind": "parent", "how": how, "at": 5.0, "text": "the work"});
        let started = json!({"edges": [edge("start"), {"from": id(2), "to": "50aa", "kind": "cite"}]});
        let continued = json!({"edges": [edge("continued"), edge("start")]});
        fake.script("mizar", "lineage", vec![Ok(started), Ok(continued.clone()), Err(CallError::Unsupported), Ok(continued)]);
        fake.say("mizar", "reads", json!({"opened": {}}));
        let cache = cache(&fake, dir.path());
        for (want, why) in [(EdgeKind::Started, "from the lineage"), (EdgeKind::Continued, "it continued one since"), (EdgeKind::Continued, "the last answer stands in")] {
            let tree = cache.get(30, &EMPTY).await.unwrap();
            assert_eq!((tree.nodes.len(), tree.nodes[0].title.as_str(), tree.nodes[0].node.as_str()), (2, "Done", "mizar"));
            assert_eq!(lines(&tree)[0], (1, 2, want, true), "{why}");
        }
        assert_eq!(fake.calls.lock().unwrap().iter().filter(|c| c.2 == "fetch").count(), 1);

        let join = |kind: &'static str| cache.join(&id(1), &id(2), kind).await_now();
        assert_eq!(join("continued").unwrap().map(|j| (j.title, j.text, j.at)), Some((Some("Done".into()), "the work".into(), 5000)));
        assert_eq!(join("started").unwrap().unwrap().text, "# Done\nmore");
        assert_eq!(join("cites").unwrap(), None);
    }

    /// Runs a future of the fake mesh, which never waits.
    trait Now: std::future::Future + Sized {
        fn await_now(self) -> Self::Output {
            futures_util::FutureExt::now_or_never(self).expect("the fake answers at once")
        }
    }
    impl<F: std::future::Future> Now for F {}

    #[tokio::test(start_paused = true)]
    async fn a_node_that_does_not_answer_leaves_the_tree_with_what_it_last_gave() {
        let fake = Fake::new(&[("mizar", true), ("altair", true), ("alcor", true)]);
        let dir = tempfile::tempdir().unwrap();
        fake.say("mizar", "fetch", json!({"posts": [journal("a", 1, 9)]}));
        fake.say("altair", "fetch", json!({"posts": [journal("b", 2, 1)]}));
        fake.say("altair", "lineage", json!({"edges": [{"from": id(2), "to": id(1), "kind": "parent", "how": "clear", "at": 1e9}]}));
        fake.stall("alcor", Duration::from_secs(600));
        let cache = cache(&fake, dir.path());
        let first = cache.get(30, &EMPTY).await.unwrap();
        assert_eq!(first.nodes.iter().map(|n| n.node.as_str()).collect::<Vec<_>>(), ["mizar", "altair"]);

        fake.script("altair", "fetch", vec![Err(CallError::Failed("down".into()))]);
        fake.script("altair", "lineage", vec![Err(CallError::Failed("down".into()))]);
        cache.build(30, vec![], true).await.unwrap();
        assert_eq!(cache.get(30, &EMPTY).await.unwrap().edges, first.edges);
        fake.script("mizar", "fetch", vec![Err(CallError::Failed("down".into()))]);
        assert!(cache.build(30, vec![], true).await.is_err(), "this node's journal is the tree's base");
    }

    #[tokio::test]
    async fn the_sort_runs_behind_the_answer_and_survives_a_restart() {
        let fake = Fake::new(&[("mizar", true)]);
        let dir = tempfile::tempdir().unwrap();
        fake.say("mizar", "fetch", json!({"posts": [journal("a", 1, 9), journal("b", 2, 8), journal("c", 3, 7)]}));
        let packed = |v: [f32; 2]| STANDARD.encode(v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>());
        fake.say("mizar", "vectors", json!({"dim": 2, "vectors": {id(1): packed([1.0, 0.0]), id(2): packed([-1.0, 0.0]), id(3): packed([1.0, 0.1])}}));
        let tree = cache(&fake, dir.path());
        let families = |t: &Tree| t.order.families.clone();
        assert_eq!(families(&tree.get(30, &EMPTY).await.unwrap()).len(), 3);
        while lock(&tree.sorted).tried.is_none() {
            tokio::task::yield_now().await;
        }
        let sorted = tree.get(30, &EMPTY).await.unwrap();
        assert_ne!(families(&sorted)[1], id(2), "the odd one out is at an end");
        let alike: Vec<_> = sorted.edges.iter().filter(|e| e.kind == EdgeKind::Alike).map(|e| (&e.from, &e.to, e.main, e.title.as_deref())).collect();
        assert_eq!(alike, [(&id(1), &id(3), false, Some("Done"))]);

        let again = cache(&fake, dir.path()).get(30, &EMPTY).await.unwrap();
        assert_eq!((families(&again), &again.order.hues), (families(&sorted), &tree.get(30, &EMPTY).await.unwrap().order.hues));
    }

    #[test]
    fn a_project_keeps_its_hue_and_neighbours_differ() {
        let names: Vec<String> = (0..24).map(|i| format!("p{i}")).collect();
        let row: Vec<&String> = names.iter().collect();
        let mut hues = BTreeMap::new();
        assert!(give_hues(&mut hues, &row[..20]));
        for pair in row[..20].windows(2) {
            assert!(apart(hues[pair[0]], hues[pair[1]]) >= 45, "{pair:?} {hues:?}");
        }
        let before = hues.clone();
        let turned: Vec<&String> = row.iter().rev().copied().collect();
        assert!(give_hues(&mut hues, &turned));
        assert!(before.iter().all(|(p, h)| hues[p] == *h), "new projects and another order change no colour");
        assert!(!give_hues(&mut hues, &row));
    }
}
