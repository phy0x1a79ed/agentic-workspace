//! A project's exhibits (docs/harness-chat/API.md § Exhibits). The files of the checkout's `exhibits/` folder say what
//! there is and how it is arranged. The scope's mask, which `scopes` keeps, says which of it the scope shows.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::files;
use crate::fleet;
use crate::gate::Browser;
use crate::http::{json_body, ApiError, App};
use crate::page_state::{Page, PageStates};
use crate::sites::{address, Site};
use crate::util::{kept, lock, new_id, now_ms, save};

const CALL: Duration = Duration::from_secs(20);
/// An exhibit of another project may itself be one of a third. This many steps are followed.
const STEPS: usize = 3;
const TITLE_MAX: usize = 120;
/// The step between two neighbours' positions, which leaves room to put others between them.
const STEP: f64 = 1000.0;

/// Where an exhibit's content is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Source {
    /// An exhibit of another project on the same node, by its id.
    Exhibit { project: String, exhibit: String },
    /// A file of a node, outside the project.
    Node { node: String, path: String },
    /// A plugin's page on Houston's own node, with its backend.
    Site { plugin: String, page: String },
    /// A file of a scope's checkout. When that scope is gone the path is taken in the reader's own, then in the hub's.
    Scope { scope: String, path: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Exhibit {
    #[serde(skip)]
    pub id: String,
    pub title: String,
    pub group: String,
    /// The highest comes first, so a new one is on top.
    pub pos: f64,
    /// When it was last presented.
    pub at: i64,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    #[serde(skip)]
    pub id: String,
    pub title: String,
    pub icon: String,
    /// The lowest comes first.
    pub pos: f64,
}

/// What the files of one `exhibits/` folder hold. Two branches can each add a group of one name, or present one file:
/// after the merge the older group and the newer exhibit stand for both, and `stands` leads from each other id to them.
#[derive(Debug, Default, Clone)]
pub struct Tree {
    pub groups: Vec<Group>,
    pub exhibits: Vec<Exhibit>,
    stands: HashMap<String, String>,
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

impl Tree {
    pub fn of(files: &Value) -> Tree {
        let mut tree = Tree::default();
        let (mut groups, mut exhibits) = (vec![], vec![]);
        for (name, text) in files.as_object().into_iter().flatten() {
            let (id, text) = (name.trim_end_matches(".json").to_string(), text.as_str().unwrap_or_default());
            let read = match id.starts_with('g') {
                true => serde_json::from_str(text).map(|g| groups.push(Group { id, ..g })),
                false => serde_json::from_str(text).map(|x| exhibits.push(Exhibit { id, ..x })),
            };
            if let Err(e) = read {
                tracing::warn!("houston: {name} is no exhibit's file: {e}");
            }
        }
        groups.sort_by(|a: &Group, b| a.pos.total_cmp(&b.pos).then_with(|| a.id.cmp(&b.id)));
        for g in groups {
            match tree.groups.iter().find(|kept| same(&kept.title, &g.title)) {
                Some(kept) => drop(tree.stands.insert(g.id, kept.id.clone())),
                None => tree.groups.push(g),
            }
        }
        exhibits.sort_by(|a: &Exhibit, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
        for mut x in exhibits {
            if let Some(kept) = tree.exhibits.iter().find(|kept| kept.source == x.source) {
                tree.stands.insert(x.id, kept.id.clone());
                continue;
            }
            x.group = tree.stands.get(&x.group).cloned().unwrap_or(x.group);
            if !tree.groups.iter().any(|g| g.id == x.group) {
                // Another branch took the group away while this one used it.
                tree.groups.push(Group { id: x.group.clone(), title: format!("Group {}", &x.group), icon: "folder".into(), pos: f64::MAX });
            }
            tree.exhibits.push(x);
        }
        tree.exhibits.sort_by(|a, b| b.pos.total_cmp(&a.pos).then_with(|| a.id.cmp(&b.id)));
        tree
    }

    /// The exhibit `id`, or the one that stands for it.
    pub fn get(&self, id: &str) -> Option<&Exhibit> {
        let id = self.stands.get(id).map_or(id, String::as_str);
        self.exhibits.iter().find(|x| x.id == id)
    }

    /// `id` and every id it stands for.
    pub fn ids<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a str> {
        std::iter::once(id).chain(self.stands.iter().filter(move |(_, kept)| *kept == id).map(|(other, _)| other.as_str()))
    }

    pub fn group(&self, title: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == title || same(&g.title, title))
    }

    pub fn of_group<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Exhibit> {
        self.exhibits.iter().filter(move |x| x.group == id)
    }

    pub fn place(&self, x: &Exhibit) -> String {
        format!("{}/{}", self.groups.iter().find(|g| g.id == x.group).map_or("", |g| &g.title), x.title)
    }

    /// The exhibit at a place, `group/title`, or with that id.
    pub fn at(&self, place: &str) -> Result<&Exhibit, String> {
        let found = self.get(place).or_else(|| {
            let (group, title) = place.split_once('/')?;
            let group = self.group(group)?;
            self.of_group(&group.id).find(|x| same(&x.title, title))
        });
        found.ok_or_else(|| format!("no exhibit at {place:?}. A place is group/title, and ls with all lists every one"))
    }

    /// Every exhibit that `place` names: those of a group, or one.
    pub fn under(&self, place: &str) -> Result<Vec<&Exhibit>, String> {
        match self.group(place.trim_end_matches('/')) {
            Some(g) => Ok(self.of_group(&g.id).collect()),
            None => Ok(vec![self.at(place)?]),
        }
    }
}

pub fn checked_title(title: &str, group: bool) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > TITLE_MAX || title.contains(['\n', '\0']) {
        return Err(format!("a title is one line of 1 to {TITLE_MAX} characters"));
    }
    if group && title.contains(['/', ':']) {
        return Err("a group's title holds no / and no :".into());
    }
    Ok(title.into())
}

fn icon(name: &str) -> Result<String, String> {
    awm_icons::get(name).map(|i| i.name.to_string()).ok_or_else(|| format!("{name:?} is no Tabler icon. Find one with icons"))
}

/// The position beside the one of `row` at `before` or `after`. `step` is the way from one to the next.
fn beside(row: &[(&str, f64)], before: Option<&str>, after: Option<&str>, step: f64) -> Result<Option<f64>, String> {
    let at = |id: &str| row.iter().position(|(o, _)| *o == id).ok_or("before and after name a neighbour in the same row");
    let mid = |i: usize, other: Option<usize>, step: f64| other.and_then(|o| row.get(o)).map_or(row[i].1 + step, |o| (row[i].1 + o.1) / 2.0);
    Ok(match (before, after) {
        (Some(_), Some(_)) => return Err("before and after exclude each other".into()),
        (Some(b), None) => { let i = at(b)?; Some(mid(i, i.checked_sub(1), -step)) }
        (None, Some(a)) => { let i = at(a)?; Some(mid(i, Some(i + 1), step)) }
        (None, None) => None,
    })
}

/// What one change writes.
#[derive(Default)]
pub struct Change {
    pub exhibits: Vec<Exhibit>,
    pub groups: Vec<Group>,
    pub remove: Vec<String>,
    pub expose: Vec<String>,
    pub hide: Vec<String>,
}

/// A neighbour to stand beside.
#[derive(Default, Clone)]
pub struct Beside {
    pub before: Option<String>,
    pub after: Option<String>,
}

impl Change {
    /// The group of this title, made when it is new, which needs an icon.
    pub fn group(&mut self, tree: &Tree, title: &str, icon_name: Option<&str>) -> Result<Group, String> {
        if let Some(found) = tree.group(title) {
            return Ok(found.clone());
        }
        let title = checked_title(title, true)?;
        let named = icon_name.ok_or_else(|| format!("the group {title:?} is new, so choose an icon for it. Find one with icons"))?;
        let last = tree.groups.iter().map(|g| g.pos).filter(|p| *p < f64::MAX).fold(0.0, f64::max);
        let group = Group { id: new_id('g'), title, icon: icon(named)?, pos: (now_ms() as f64).max(last + STEP) };
        self.groups.push(group.clone());
        Ok(group)
    }

    /// Give an exhibit its group, title and place in the row.
    pub fn arrange(&mut self, tree: &Tree, mut x: Exhibit, near: &Beside) -> Result<Exhibit, String> {
        if tree.of_group(&x.group).any(|o| o.id != x.id && same(&o.title, &x.title)) {
            return Err(format!("another exhibit is at {:?}", tree.place(&x)));
        }
        let was = tree.get(&x.id).map(|w| w.group.clone());
        let row: Vec<(&str, f64)> = tree.of_group(&x.group).filter(|o| o.id != x.id).map(|o| (o.id.as_str(), o.pos)).collect();
        let place = |p: &Option<String>| p.as_deref().map(|p| tree.at(p).map(|o| o.id.clone())).transpose();
        let (before, after) = (place(&near.before)?, place(&near.after)?);
        if let Some(pos) = beside(&row, before.as_deref(), after.as_deref(), -STEP)? {
            x.pos = pos;
        } else if was.as_ref() != Some(&x.group) {
            x.pos = (now_ms() as f64).max(row.first().map_or(0.0, |o| o.1 + STEP));
        }
        self.exhibits.push(x.clone());
        Ok(x)
    }

    /// Change a group's title, icon or place. The groups it stands for join it for good.
    pub fn regroup(&mut self, tree: &Tree, title: &str, renamed: Option<&str>, icon_name: Option<&str>, near: &Beside) -> Result<Group, String> {
        let mut group = self.group(tree, title, icon_name)?;
        self.groups.clear();
        if let Some(new) = renamed {
            if tree.group(new).is_some_and(|g| g.id != group.id) {
                return Err(format!("another group is called {new:?}"));
            }
            group.title = checked_title(new, true)?;
        }
        if let Some(name) = icon_name {
            group.icon = icon(name)?;
        }
        let row: Vec<(&str, f64)> = tree.groups.iter().filter(|g| g.id != group.id).map(|g| (g.id.as_str(), g.pos)).collect();
        let named = |p: &Option<String>| p.as_deref().map(|p| tree.group(p).map(|g| g.id.clone()).ok_or_else(|| format!("no group {p:?}"))).transpose();
        let (before, after) = (named(&near.before)?, named(&near.after)?);
        if let Some(pos) = beside(&row, before.as_deref(), after.as_deref(), STEP)? {
            group.pos = pos;
        }
        let joined: Vec<String> = tree.ids(&group.id).skip(1).map(str::to_string).collect();
        if !joined.is_empty() {
            self.exhibits.extend(tree.of_group(&group.id).cloned());
            self.remove.extend(joined);
        }
        self.groups.push(group.clone());
        Ok(group)
    }
}

/// One project as one of its scopes sees it.
pub struct Held {
    pub node: String,
    pub project: String,
    pub scope: Option<String>,
    /// The checkouts on disk, by scope.
    pub roots: BTreeMap<String, String>,
    hub: Option<String>,
    pub private: bool,
    exposed: BTreeSet<String>,
    pub tree: Tree,
}

impl Held {
    pub fn shows(&self, x: &Exhibit) -> bool {
        self.tree.ids(&x.id).any(|id| self.exposed.contains(id))
    }

    fn own_root(&self) -> Option<&String> {
        self.scope.as_ref().and_then(|s| self.roots.get(s))
    }

    fn hub_root(&self) -> Option<&String> {
        self.hub.as_ref().and_then(|h| self.roots.get(h))
    }

    /// The scope whose checkout holds `path`, and the path in it.
    pub fn scoped(&self, path: &str) -> Option<Source> {
        let inside = |(scope, root): (&String, &String)| FsPath::new(path).strip_prefix(root).ok().map(|rest| (root.len(), scope.clone(), rest.to_string_lossy().into_owned()));
        self.roots.iter().filter_map(inside).max().map(|(_, scope, path)| Source::Scope { scope, path })
    }

    /// The paths where a file of a scope can be, best first.
    fn candidates(&self, scope: &str, path: &str) -> Vec<String> {
        let mut roots: Vec<&String> = [self.roots.get(scope), self.own_root(), self.hub_root()].into_iter().flatten().collect();
        let mut seen = BTreeSet::new();
        roots.retain(|r| seen.insert(*r));
        roots.into_iter().map(|r| format!("{r}/{path}")).collect()
    }
}

/// The file an exhibit shows now.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub node: String,
    pub path: String,
    pub version: i64,
    pub size: u64,
    pub private: bool,
    /// Set when the file is the document of a live site.
    pub site: Option<Site>,
}

/// Which version of each exhibit the person last opened, by `<project>/<id>`, the pictures of the spots they commented on,
/// and the turns that the changes of one checkout take.
pub struct Exhibits {
    seen_file: PathBuf,
    seen: Mutex<BTreeMap<String, i64>>,
    pub patches: PathBuf,
    pub pages: PageStates,
    turns: Mutex<HashMap<[String; 3], Arc<tokio::sync::Mutex<()>>>>,
}

impl Exhibits {
    pub fn open(state: &FsPath) -> Exhibits {
        let seen_file = state.join("exhibits-seen.json");
        Exhibits { seen: Mutex::new(kept(&seen_file)), seen_file, patches: state.join("patches"), pages: PageStates::new(state), turns: Default::default() }
    }

    fn saw(&self, project: &str, id: &str, version: i64) -> std::io::Result<()> {
        let mut seen = lock(&self.seen);
        seen.insert(format!("{project}/{id}"), version);
        save(&self.seen_file, &*seen)
    }

    fn fresh(&self, held: &Held, x: &Exhibit, version: i64) -> bool {
        let seen = lock(&self.seen);
        held.tree.ids(&x.id).filter_map(|id| seen.get(&format!("{}/{id}", held.project))).max().is_none_or(|last| *last < version)
    }
}

/// The project and the scope a session works in.
pub async fn place_of(app: &App, node: &str, session: &str) -> Result<(String, String), String> {
    let known = || app.sessions.get(node, session).and_then(|s| s.project.zip(s.scope));
    if let Some(place) = known() {
        return Ok(place);
    }
    app.sessions.refresh().await;
    known().ok_or_else(|| "exhibits belong to a project, and this session works in none. Go to a scope first".into())
}

pub async fn on_node(app: &App, node: &str, verb: &str, args: Value) -> Result<Value, String> {
    files::ask(app, node, verb, args).await.map_err(|e| format!("{node}: {}", e.detail()))
}

async fn read_folder(app: &App, node: &str, root: &str) -> Result<Tree, String> {
    Ok(Tree::of(&on_node(app, node, "folder", json!({"root": root})).await?["files"]))
}

/// Reads a project as `scope` sees it. A scope with no checkout, which has ended, reads the hub's.
pub async fn open(app: &App, node: &str, project: &str, scope: Option<&str>) -> Result<Held, String> {
    let info = fleet::ask(app.fleet.as_ref(), "scope", "exhibits", json!({"project": project, "scope": scope}), node, CALL).await?;
    let field = |key: &str| serde_json::from_value(info[key].clone());
    let mut held = Held {
        node: node.into(),
        project: project.into(),
        scope: scope.map(str::to_string),
        roots: field("roots").unwrap_or_default(),
        hub: info["hub"].as_str().map(str::to_string),
        private: info["private"] == json!(true),
        exposed: serde_json::from_value(info["exposed"].clone()).unwrap_or_default(),
        tree: Tree::default(),
    };
    if let Some(root) = held.own_root().or(held.hub_root()).cloned() {
        held.tree = read_folder(app, node, &root).await?;
    }
    Ok(held)
}

/// The first checkout of a project whose exhibits hold what `pick` wants: the hub's, then each scope's.
pub async fn anywhere(app: &App, node: &str, project: &str, pick: impl Fn(&Tree) -> Option<Exhibit>) -> Option<(Held, Exhibit)> {
    let mut held = open(app, node, project, None).await.ok()?;
    if let Some(x) = pick(&held.tree) {
        return Some((held, x));
    }
    let hub = held.hub.clone();
    let others: Vec<(String, String)> = held.roots.clone().into_iter().filter(|(s, _)| Some(s) != hub.as_ref()).collect();
    let trees = join_all(others.iter().map(|(_, root)| read_folder(app, node, root))).await;
    let (scope, tree, x) = others.into_iter().zip(trees).find_map(|((scope, _), tree)| { let tree = tree.ok()?; let x = pick(&tree)?; Some((scope, tree, x)) })?;
    (held.scope, held.tree) = (Some(scope), tree);
    Some((held, x))
}

/// The node and the paths where the content of `source` can be, and its live site when it is one.
async fn paths(app: &App, held: &Held, source: &Source) -> Option<(String, Vec<String>, Option<Site>)> {
    let mut source = source.clone();
    let mut other: Option<Held> = None;
    for _ in 0..STEPS {
        let at = other.as_ref().unwrap_or(held);
        match source {
            Source::Node { node, path } => return Some((node, vec![path], None)),
            Source::Site { plugin, page } => {
                let site = app.sites.get(&plugin, &page)?;
                return Some((app.node.clone(), vec![site.document().to_string_lossy().into_owned()], Some(site)));
            }
            Source::Scope { scope, path } => return Some((at.node.clone(), at.candidates(&scope, &path), None)),
            Source::Exhibit { project, exhibit } => {
                let (next, x) = anywhere(app, &at.node, &project, |t| t.get(&exhibit).cloned()).await?;
                (source, other) = (x.source, Some(next));
            }
        }
    }
    None
}

/// What each source shows now. None: its file is gone, or its node does not answer.
pub async fn locate<'a>(app: &App, held: &Held, sources: impl IntoIterator<Item = &'a Source>) -> Vec<Option<Found>> {
    let wanted = join_all(sources.into_iter().map(|s| paths(app, held, s))).await;
    let nodes: BTreeSet<&String> = wanted.iter().flatten().map(|(node, ..)| node).collect();
    let asks = nodes.into_iter().map(|node| {
        let of_node: Vec<usize> = (0..wanted.len()).filter(|i| wanted[*i].as_ref().is_some_and(|(n, ..)| n == node)).collect();
        let sets: Vec<&Vec<String>> = of_node.iter().filter_map(|i| wanted[*i].as_ref().map(|(_, p, _)| p)).collect();
        let args = json!({"paths": sets});
        async move { (node.clone(), of_node, on_node(app, node, "stat", args).await) }
    });
    let mut found = vec![None; wanted.len()];
    for (node, of_node, answer) in join_all(asks).await {
        let Ok(answer) = answer else { continue };
        for (i, f) in of_node.into_iter().zip(answer["files"].as_array().into_iter().flatten()) {
            let site = wanted[i].as_ref().and_then(|(.., site)| site.clone());
            found[i] = f["path"].as_str().map(|path| Found {
                node: node.clone(),
                path: path.into(),
                version: f["mtime"].as_i64().unwrap_or(0),
                size: f["size"].as_u64().unwrap_or(0),
                private: f["private"] == json!(true) || site.as_ref().is_some_and(|s| s.private),
                site,
            });
        }
    }
    found
}

fn text_of(value: &impl Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default() + "\n"
}

/// Runs one change of a scope's exhibits: `plan` reads what there is and says what to write. The open pages hear of it.
pub async fn change<T>(app: &App, node: &str, project: &str, scope: &str, plan: impl FnOnce(&Held) -> Result<(Change, T), String>) -> Result<T, String> {
    let turn = lock(&app.exhibits.turns).entry([node, project, scope].map(str::to_string)).or_default().clone();
    let _turn = turn.lock().await;
    let held = open(app, node, project, Some(scope)).await?;
    let root = held.own_root().ok_or("this scope has no checkout on its machine")?;
    let (change, out) = plan(&held)?;
    let mut put: BTreeMap<String, String> = change.exhibits.iter().map(|x| (format!("{}.json", x.id), text_of(x))).collect();
    put.extend(change.groups.iter().map(|g| (format!("{}.json", g.id), text_of(g))));
    if !put.is_empty() || !change.remove.is_empty() {
        let remove: Vec<String> = change.remove.iter().map(|id| format!("{id}.json")).collect();
        on_node(app, node, "folder", json!({"root": root, "put": put, "remove": remove})).await?;
    }
    if !change.expose.is_empty() || !change.hide.is_empty() {
        let args = json!({"project": project, "scope": scope, "expose": change.expose, "hide": change.hide});
        fleet::ask(app.fleet.as_ref(), "scope", "exhibits", args, node, CALL).await?;
    }
    app.live.tell(json!({"t": "exhibits", "node": node, "project": project, "scope": scope}));
    Ok(out)
}

fn row(app: &App, browser: &Browser, held: &Held, x: &Exhibit, found: Option<&Found>) -> Value {
    let site = found.and_then(|f| f.site.as_ref());
    json!({
        "id": x.id, "title": x.title, "group": x.group, "place": held.tree.place(x), "at": x.at,
        "node": found.map(|f| &f.node), "path": site.map(|s| address(&s.plugin, &s.page)).or_else(|| found.map(|f| f.path.clone())), "site": site.map(|s| s.url(app, browser)), "version": found.map(|f| f.version), "size": found.map(|f| f.size),
        "fresh": found.is_some_and(|f| app.exhibits.fresh(held, x, f.version)),
    })
}

type Reply = Result<Json<Value>, ApiError>;

/// What the scope of a session shows. A session of no project has no gallery.
async fn gallery(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>) -> Reply {
    let browser = app.reader(&headers)?;
    let target = app.target(&node, &id)?;
    let Some((project, scope)) = app.sessions.get(&target.node, &target.id).and_then(|s| s.project.zip(s.scope)) else {
        return Ok(Json(json!({"project": null, "scope": null, "groups": [], "exhibits": []})));
    };
    let held = open(&app, &target.node, &project, Some(&scope)).await.map_err(|e| ApiError::new(502, "node", &e))?;
    let shown: Vec<&Exhibit> = held.tree.exhibits.iter().filter(|x| held.shows(x)).collect();
    let found = locate(&app, &held, shown.iter().map(|x| &x.source)).await;
    let groups = held.tree.groups.iter().filter(|g| shown.iter().any(|x| x.group == g.id));
    let groups: Vec<Value> = groups.map(|g| json!({"id": g.id, "title": g.title, "icon": awm_icons::get(&g.icon).map(|i| i.drawing)})).collect();
    let exhibits: Vec<Value> = shown.iter().zip(&found).map(|(x, f)| row(&app, &browser, &held, x, f.as_ref())).collect();
    Ok(Json(json!({"project": project, "scope": scope, "groups": groups, "exhibits": exhibits})))
}

/// One exhibit by its id or its place, for a link: from the session's scope, else from wherever the project holds it now.
async fn one(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id, xid)): Path<(String, String, String)>) -> Reply {
    let browser = app.reader(&headers)?;
    let target = app.target(&node, &id)?;
    let gone = || ApiError::new(404, "gone", "this exhibit is gone");
    let (project, scope) = place_of(&app, &target.node, &target.id).await.map_err(|_| gone())?;
    let held = open(&app, &target.node, &project, Some(&scope)).await.map_err(|e| ApiError::new(502, "node", &e))?;
    let (held, x) = match held.tree.at(&xid).ok().cloned() {
        Some(x) => (held, x),
        None => anywhere(&app, &target.node, &project, |t| t.at(&xid).ok().cloned()).await.ok_or_else(gone)?,
    };
    let found = locate(&app, &held, [&x.source]).await.remove(0);
    Ok(Json(row(&app, &browser, &held, &x, found.as_ref())))
}

#[derive(Deserialize)]
struct Seen {
    id: String,
    version: i64,
}

async fn seen(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    let Seen { id: xid, version } = json_body(&headers, &body)?;
    if !crate::util::safe(&xid, "", 16) {
        return Err(ApiError::new(400, "bad_id", "not an exhibit's id"));
    }
    let target = app.target(&node, &id)?;
    let (project, _) = place_of(&app, &target.node, &target.id).await.map_err(|e| ApiError::new(404, "gone", &e))?;
    app.exhibits.saw(&project, &xid, version).map_err(|_| ApiError::new(500, "store", "Houston could not keep that"))?;
    Ok(Json(json!({})))
}

/// Sets values of an exhibit's page, and tells every open page. `from` is the page that set them, which has them already.
pub fn set_state(app: &App, of: [&str; 3], by: &str, from: &str, set: &Map<String, Value>) -> Result<Page, String> {
    let page = app.exhibits.pages.set(of, by, set)?;
    app.live.tell(json!({"t": "state", "node": of[0], "project": of[1], "id": of[2], "from": from, "set": set}));
    Ok(page)
}

#[derive(Deserialize)]
struct Setting {
    from: String,
    set: Map<String, Value>,
}

/// The project of a session, for the state of one of its exhibits.
async fn page_of(app: &App, node: &str, id: &str, xid: &str) -> Result<(String, String), ApiError> {
    if !crate::util::safe(xid, "", 16) {
        return Err(ApiError::new(400, "bad_id", "not an exhibit's id"));
    }
    let target = app.target(node, id)?;
    let (project, _) = place_of(app, &target.node, &target.id).await.map_err(|e| ApiError::new(404, "gone", &e))?;
    Ok((target.node, project))
}

async fn state_read(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id, xid)): Path<(String, String, String)>) -> Reply {
    app.reader(&headers)?;
    let (node, project) = page_of(&app, &node, &id, &xid).await?;
    Ok(Json(json!({"project": project, "values": app.exhibits.pages.read([&node, &project, &xid]).values})))
}

async fn state_set(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id, xid)): Path<(String, String, String)>, body: Bytes) -> Reply {
    app.own_page(&headers)?;
    let Setting { from, set } = json_body(&headers, &body)?;
    let (node, project) = page_of(&app, &node, &id, &xid).await?;
    set_state(&app, [&node, &project, &xid], "tony", &from, &set).map_err(|e| ApiError::new(400, "refused", &e))?;
    Ok(Json(json!({})))
}

const LINK: &str = "](x:";

pub fn has_links(text: &str) -> bool {
    text.contains(LINK)
}

/// `text` with the target of every `[…](x:target)` changed. Code stays as written.
fn relinked(text: &str, change: impl Fn(&str) -> Result<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let opens = ["```", "~~~"].into_iter().find(|f| line.trim_start().starts_with(f));
        if opens.is_some() && (fence.is_none() || fence == opens) {
            fence = if fence.is_none() { opens } else { None };
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while !rest.is_empty() && fence.is_none() {
            let ticks = rest.len() - rest.trim_start_matches('`').len();
            if ticks > 0 {
                // A code span runs to the next run of as many ticks.
                let run = &rest[..ticks];
                let end = rest[ticks..].find(run).map_or(ticks, |n| ticks + n + ticks);
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            } else if let Some(target) = rest.strip_prefix(LINK) {
                let mut depth = 0;
                let close = target.char_indices().find(|(_, c)| { depth += match c { '(' => 1, ')' => -1, _ => 0 }; depth < 0 }).map(|(i, _)| i);
                let close = close.ok_or("a link to an exhibit has no closing )")?;
                out.push_str(&format!("{LINK}{})", change(target[..close].trim())?));
                rest = &target[close + 1..];
            } else {
                let next = 1 + rest[1..].find(['`', ']']).unwrap_or(rest.len() - 1);
                out.push_str(&rest[..next]);
                rest = &rest[next..];
            }
        }
        out.push_str(rest);
    }
    Ok(out)
}

/// `text` with every link to an exhibit by its place made one by its id, which a rename leaves alone.
pub async fn pinned(app: &App, node: &str, session: &str, text: &str) -> Result<String, String> {
    let (project, scope) = place_of(app, node, session).await?;
    let held = open(app, node, &project, Some(&scope)).await?;
    relinked(text, |place| held.tree.at(&place.replace("%20", " ")).map(|x| x.id.clone()))
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/session/{node}/{id}/exhibits", get(gallery))
        .route("/api/session/{node}/{id}/exhibits/seen", post(seen))
        .route("/api/session/{node}/{id}/exhibits/one/{xid}", get(one))
        .route("/api/session/{node}/{id}/exhibits/state/{xid}", get(state_read).post(state_set))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_change_outside_code_only() {
        let up = |t: &str| relinked(t, |p| if p == "no" { Err("gone".into()) } else { Ok(p.to_uppercase()) });
        for (text, want) in [
            ("See [the é plot](x:fig/a (2)) and [b](x:b), [c](https://c).", "See [the é plot](x:FIG/A (2)) and [b](x:B), [c](https://c)."),
            ("`[a](x:a)` [a](x:a) ``[`](x:a)``", "`[a](x:a)` [a](x:A) ``[`](x:a)``"),
            ("```\n[a](x:a)\n~~~\n```\n[a](x:a)", "```\n[a](x:a)\n~~~\n```\n[a](x:A)"),
            ("a ` lone tick [a](x:a)\n", "a ` lone tick [a](x:A)\n"),
        ] {
            assert_eq!(up(text).unwrap(), want);
        }
        assert!(up("[a](x:no)").is_err() && up("[a](x:open").is_err());
    }
}
