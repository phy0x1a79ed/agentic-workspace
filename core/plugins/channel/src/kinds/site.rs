//! The site: a bucket served at a link (DECISIONS § zero-calls/sites, § tool-review/channels).
//!
//! A site lives in the registry of the node that serves its front: the public host for `public`,
//! the caller's own node for `portal`. This kind only routes each action to that node's `sites`
//! service with the caller's token, which decides who may bind what. A folder is copied in one
//! file per call, from the caller's node.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use awm_plugin_sdk::{Call, Level, VerbError};
use futures_util::future::join_all;
use serde_json::{json, Map, Value};

use super::{backend, pick};
use crate::channel::Channels;
use crate::frame::{param, refuse, Action, Ask, Kind, Param};
use crate::site::{mask::Mask, store, PORTAL, PUBLIC};

const FRONT: Param = param("front", "string", "Site: `public` (the public host, the default) or `portal` (this node's, behind its login).");
const FILE: Param = param("file", "string", "Site: a page or file on your node, by absolute path.");
const FILES: Param = param("files", "array", "Files on your node, by absolute path.");
const ACCESS: Param = param("access", "string", "Site: who opens it: tony, members (any portal login), link (anyone with the link; a page's key rides after #), password, visitor, room or open.");
const PASSWORD: Param = param("password", "string", "Site: the password a password page opens with; give it again on every replace. Nothing keeps a copy.");
const SHAPE: [Param; 6] = [
    param("display", "string", "Site: its label in lists; never its address."),
    param("address", "string", "Site: a named address on its front, or `hash` for a random one (the default)."),
    param("room", "string", "Site: the room whose link key opens a room site."),
    param("visitors", "array", "Site: the portal names a visitor site admits."),
    param("expires_in_hours", "number", "Site: close it this many hours from now; 0 clears an expiry."),
    param("owner", "string", "Site: another owner's site, for a trusted session."),
];

const ACTIONS: &[Action] = &[
    Action {
        verb: "open",
        name: "bind",
        about: "bind site `name` on a `front` to a `source`: static (one self-contained `file`), folder (a folder at `path`, copied), file (a file or folder at `path` on the front's node, served in place, secrets masked) or service (a loopback port or a /p/<plugin>/<page>/ in `target`), with an `access`",
        params: &[
            FRONT,
            param("source", "string", "Site: static, folder, file or service; read from `file`, `path` or `target` when absent."),
            param("path", "string", "Site: the folder to copy, or the file or folder to serve in place."),
            param("target", "string", "Site: a service's loopback port or URL, or a plugin page's /p/<plugin>/<page>/."),
            FILE,
            ACCESS,
            PASSWORD,
            SHAPE[0],
            SHAPE[1],
            SHAPE[2],
            SHAPE[3],
            SHAPE[4],
        ],
        default: true,
        level: Level::Cooperative,
    },
    Action { verb: "close", name: "unbind", about: "take the site down: its files go at once and its link answers 404", params: &[FRONT, SHAPE[5]], default: true, level: Level::Cooperative },
    Action {
        verb: "post",
        name: "upload",
        about: "put `files` into a folder site (under `into`), or a folder's tree from `path`; on a static site, replace its page with `file`, keeping the link",
        params: &[FILES, FILE, param("path", "string", "Site: a folder on your node whose files go in."), param("into", "string", "Site: the folder inside the site they go to."), PASSWORD, FRONT, SHAPE[5]],
        default: true,
        level: Level::Cooperative,
    },
    Action {
        verb: "get",
        name: "show",
        about: "the site's link, access and state",
        params: &[FRONT, SHAPE[5]],
        default: true,
        level: Level::Cooperative,
    },
    Action {
        verb: "patch",
        name: "change",
        about: "change the site's content (`file`), `access`, `password`, expiry, `display` or `address`; a replace keeps the link and never unlocks a password page",
        params: &[FILE, ACCESS, PASSWORD, SHAPE[0], SHAPE[1], SHAPE[2], SHAPE[3], SHAPE[4], FRONT, SHAPE[5]],
        default: true,
        level: Level::Cooperative,
    },
];

/// The calls a site makes, so a test can stand in for the mesh.
#[async_trait]
pub trait Backends: Send + Sync {
    /// One `sites` verb on `node`, with the caller's token handed on.
    async fn sites(&self, call: &Call, node: &str, verb: &str, args: Value) -> Result<Value, VerbError>;
    /// The nodes whose `sites` this node may call.
    fn nodes(&self, call: &Call) -> Vec<String>;
    /// trilium's live slices, in `slice_list`'s shape.
    async fn slices(&self, call: &Call) -> Value;
    /// trilium's live check on `node`: its vault, sync and source.
    async fn trilium_state(&self, call: &Call, node: &str) -> Value;
}

struct Mesh;

#[async_trait]
impl Backends for Mesh {
    async fn sites(&self, call: &Call, node: &str, verb: &str, args: Value) -> Result<Value, VerbError> {
        backend(call, "sites", verb, args, Some(node), 120).await
    }

    fn nodes(&self, call: &Call) -> Vec<String> {
        call.hub().nodes_with("sites")
    }

    async fn slices(&self, call: &Call) -> Value {
        backend(call, "trilium", "slice_list", json!({}), None, 20).await.unwrap_or_else(|_| json!({}))
    }

    async fn trilium_state(&self, call: &Call, node: &str) -> Value {
        backend(call, "trilium", "status", json!({}), Some(node), 20).await.unwrap_or_else(|e| json!({"error": e.message}))
    }
}

pub struct Site {
    ch: Arc<Channels>,
    mesh: Arc<dyn Backends>,
    /// The node that serves the public front.
    public: String,
}

impl Site {
    pub fn new(ch: Arc<Channels>) -> Site {
        let public = std::env::var("AWM_SITES_PUBLIC_NODE").ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "deneb".into());
        Site { ch, mesh: Arc::new(Mesh), public }
    }

    #[cfg(test)]
    pub fn with(ch: Arc<Channels>, mesh: Arc<dyn Backends>, public: &str) -> Site {
        Site { ch, mesh, public: public.into() }
    }

    fn node_of(&self, front: &str) -> Result<String, VerbError> {
        match front {
            PUBLIC => Ok(self.public.clone()),
            PORTAL => Ok(self.ch.here.clone()),
            other => Err(refuse(format!("a site's front is public or portal, not {other:?}"))),
        }
    }

    /// The node holding site `name` for this caller: its `front`'s, else this node's portal,
    /// else the public front.
    async fn locate(&self, call: &Call, name: &str) -> Result<String, VerbError> {
        let owner = pick(call, &["owner"]);
        let ask = |node: String| {
            let mut args = owner.clone();
            args.insert("name".into(), json!(name));
            async move {
                let found = self.mesh.sites(call, &node, "show", Value::Object(args)).await;
                found.ok().filter(|v| v["state"] != "revoked").map(|_| node)
            }
        };
        if let Some(front) = Some(crate::channel::text(&call.args, "front")).filter(|f| !f.is_empty()) {
            return Ok(self.node_of(&front)?);
        }
        let mut nodes = vec![self.ch.here.clone()];
        if self.public != self.ch.here {
            nodes.push(self.public.clone());
        }
        for node in nodes {
            if let Some(n) = ask(node).await {
                return Ok(n);
            }
        }
        Err(refuse(format!("you have no open site named {name:?} on this node's portal or the public front")))
    }

    /// Check that a room site names a room the caller holds.
    fn room_held(&self, ask: &Ask) -> Result<(), VerbError> {
        let Some(room) = ask.opt("room") else { return Ok(()) };
        let who = super::holder(&ask.call)?;
        let held = self.ch.store.of_holder(&who.node, &who.session, true).iter().any(|r| r.kind == "room" && r.name == room);
        if held { Ok(()) } else { Err(refuse(format!("a room site names a room you hold, and you hold no room {room:?}"))) }
    }

    async fn bind(&self, ask: &Ask, name: &str) -> Result<Value, VerbError> {
        let front = ask.opt("front").unwrap_or_else(|| PUBLIC.into());
        let node = self.node_of(&front)?;
        let source = match (ask.opt("source"), ask.opt("file"), ask.opt("path"), ask.opt("target")) {
            (Some(s), ..) => s,
            (None, Some(_), _, _) => "static".into(),
            (None, None, Some(p), _) if Path::new(&p).is_dir() => "folder".into(),
            (None, None, Some(_), _) => "file".into(),
            (None, None, None, Some(_)) => "service".into(),
            _ => return Err(refuse("bind names its content: a `file`, a folder or file at `path`, or a service `target`")),
        };
        self.room_held(ask)?;
        let mut args = pick(&ask.call, &["display", "address", "access", "password", "room", "visitors", "expires_in_hours", "file"]);
        args.insert("name".into(), json!(name));
        args.insert("front".into(), json!(front));
        args.insert("source".into(), json!(source));
        let folder = match source.as_str() {
            "file" => {
                args.insert("target".into(), json!(ask.opt("path").or_else(|| ask.opt("target")).unwrap_or_default()));
                None
            }
            "service" => {
                args.insert("target".into(), json!(ask.opt("target").unwrap_or_default()));
                None
            }
            "folder" => Some(ask.opt("path").ok_or_else(|| refuse("a folder site copies the folder at `path`"))?),
            _ => None,
        };
        let bound = self.mesh.sites(&ask.call, &node, "bind", Value::Object(args)).await?;
        match folder {
            Some(dir) => self.copy_tree(&ask.call, &node, name, &[], Path::new(&dir), "").await,
            None => Ok(bound),
        }
    }

    /// Upload every file under `dir` into folder site `name`, under `into`; then show it.
    async fn copy_tree(&self, call: &Call, node: &str, name: &str, owner: &[(String, Value)], dir: &Path, into: &str) -> Result<Value, VerbError> {
        let files = walk(dir).map_err(|e| refuse(e.to_string()))?;
        for (rel, path) in files {
            let mut args: Map<String, Value> = owner.iter().cloned().collect();
            args.insert("name".into(), json!(name));
            args.insert("file".into(), json!(path));
            args.insert("path".into(), json!(join(into, &rel)));
            self.mesh.sites(call, node, "upload", Value::Object(args)).await?;
        }
        let mut args: Map<String, Value> = owner.iter().cloned().collect();
        args.insert("name".into(), json!(name));
        self.mesh.sites(call, node, "show", Value::Object(args)).await
    }

    async fn post(&self, ask: &Ask, node: &str, name: &str) -> Result<Value, VerbError> {
        let owner: Vec<(String, Value)> = pick(&ask.call, &["owner"]).into_iter().collect();
        let into = ask.opt("into").unwrap_or_default();
        if let Some(dir) = ask.opt("path") {
            return self.copy_tree(&ask.call, node, name, &owner, Path::new(&dir), &into).await;
        }
        let paths = super::room::paths(ask);
        if paths.is_empty() {
            return Err(refuse("post on a site uploads `files`, a `file`, or the folder at `path`"));
        }
        let mut last = Value::Null;
        for path in paths {
            let mut args: Map<String, Value> = owner.iter().cloned().collect();
            let base = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            args.insert("name".into(), json!(name));
            args.insert("path".into(), json!(join(&into, &base)));
            args.insert("file".into(), json!(path));
            if let Some(p) = ask.opt("password") {
                args.insert("password".into(), json!(p));
            }
            last = self.mesh.sites(&ask.call, node, "upload", Value::Object(args)).await?;
        }
        Ok(last)
    }

    fn slice_rows(slices: &Value) -> Vec<Value> {
        let now = crate::db::now();
        slices["slices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["revoked_at"].is_null() && s["expires_at"].as_f64().is_none_or(|e| e > now))
            .map(|s| {
                json!({
                    "owner": "trilium", "name": format!("slice-{}", s["note_id"].as_str().unwrap_or("")), "source": "trilium slice",
                    "note_id": s["note_id"], "link": s["url"], "access": if s["user"].is_null() { "link" } else { "visitor" },
                    "visitors": s["user"], "write": s["write"], "expires": s["expires_at"], "state": "live",
                })
            })
            .collect()
    }
}

fn join(into: &str, rel: &str) -> String {
    match into.trim_matches('/') {
        "" => rel.to_string(),
        dir => format!("{dir}/{rel}"),
    }
}

/// Every regular file under `dir`, by its path inside it, none the mask hides. Symlinks are not
/// followed, and the whole tree fits one site.
fn walk(dir: &Path) -> anyhow::Result<Vec<(String, PathBuf)>> {
    if !dir.is_absolute() || !dir.is_dir() {
        anyhow::bail!("a folder site copies a folder on your node, by absolute path, not {}", dir.display());
    }
    let mask = Mask::load(None, Path::new("/"));
    let (mut out, mut total, mut todo) = (vec![], 0u64, vec![(String::new(), dir.to_path_buf())]);
    while let Some((rel, path)) = todo.pop() {
        for e in std::fs::read_dir(&path)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let inner = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let kind = e.file_type()?;
            if mask.hides(&inner) || kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                todo.push((inner, e.path()));
            } else if kind.is_file() {
                total += e.metadata()?.len();
                if total > store::SITE_MAX {
                    anyhow::bail!("{} holds more than a site's {} MiB", dir.display(), store::SITE_MAX >> 20);
                }
                out.push((inner, e.path()));
            }
        }
    }
    out.sort();
    Ok(out)
}

#[async_trait]
impl Kind for Site {
    fn name(&self) -> &'static str {
        "site"
    }

    fn about(&self) -> &'static str {
        "a bucket served at a link: a page, a folder, a file on disk or a live service, bound on the public front or this node's portal with an access, until closed. Named without a slash; `list` also shows the plugin pages and Trilium's slices."
    }

    fn actions(&self) -> &'static [Action] {
        ACTIONS
    }

    async fn owns(&self, call: &Call, name: &str) -> bool {
        !name.contains(['/', '@']) && call.level() >= Level::Cooperative && self.locate(call, name).await.is_ok()
    }

    async fn list(&self, call: &Call) -> Vec<Value> {
        if call.level() < Level::Cooperative {
            return vec![];
        }
        let fronts = join_all(self.mesh.nodes(call).into_iter().map(|node| async move { self.mesh.sites(call, &node, "list", json!({})).await })).await;
        let mut rows: Vec<Value> = fronts.into_iter().filter_map(Result::ok).flat_map(|f| f["sites"].as_array().cloned().unwrap_or_default()).collect();
        rows = awm_sight::Sight::of(call).visible_rows(rows);
        for vault in rows.iter_mut().filter(|r| r["owner"] == "trilium" && r["plugin_page"] == true) {
            let node = vault["node"].as_str().unwrap_or_default().to_string();
            vault["live"] = self.mesh.trilium_state(call, &node).await;
        }
        rows.extend(Self::slice_rows(&self.mesh.slices(call).await));
        rows
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        let name = ask.named()?.to_string();
        if ask.verb == "open" {
            return self.bind(&ask, &name).await;
        }
        let node = self.locate(&ask.call, &name).await?;
        let mut args = pick(&ask.call, &["owner"]);
        args.insert("name".into(), json!(name));
        match ask.verb.as_str() {
            "close" => self.mesh.sites(&ask.call, &node, "unbind", Value::Object(args)).await,
            "get" => self.mesh.sites(&ask.call, &node, "show", Value::Object(args)).await,
            "post" => self.post(&ask, &node, &name).await,
            "patch" => {
                self.room_held(&ask)?;
                args.extend(pick(&ask.call, &["display", "address", "access", "password", "room", "visitors", "expires_in_hours", "file"]));
                self.mesh.sites(&ask.call, &node, "update", Value::Object(args)).await
            }
            verb => Err(refuse(format!("a site takes no {verb}"))),
        }
    }
}
