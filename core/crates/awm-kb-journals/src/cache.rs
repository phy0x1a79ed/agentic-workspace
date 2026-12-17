//! Copies of other nodes' journals, for when their owner is off. Only the standby node keeps
//! them, under `<AWM_DIR>/services/kb/cache/`.
//!
//! Each owner has two search indexes, `open` and `private`, and its tag names are kept apart the
//! same way. Both exist from the first page, so neither says whether the owner has private
//! posts. Nothing here belongs to a search source: an ordinary search never reads a copy.
//!
//! A private copy answers only with Tony's signed approval for the session that asks.
//!
//! The owner's position moves only after its page is stored, so a crash repeats a page.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use awm_embed::Embedder;
use awm_index::grammar::{parse_source, parse_text};
use awm_index::sql::id_list;
use awm_index::{Index, Store as Lance};
use awm_kb_source::approval::{Approval, Checker};
use awm_pycompat::time::{ms_to_iso, now_ms};
use awm_sight::Sight;
use awm_store::rusqlite::{params, OptionalExtension};
use awm_store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::Mutex;

use crate::changes::{Copied, Page, Position};
use crate::posts::{spec, Names};
use crate::source::{Scope, Shelf};
use crate::{Fail, Result};

const SQL: &str = "\
CREATE TABLE IF NOT EXISTS owners (
    owner    TEXT PRIMARY KEY,
    run      TEXT NOT NULL,
    seq      INTEGER NOT NULL,
    at       INTEGER NOT NULL,
    partial  INTEGER NOT NULL,
    readers  TEXT NOT NULL
);
-- An owner whose open index still has to be rid of a withdrawn post's files.
CREATE TABLE IF NOT EXISTS scrubs (owner TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS tags (
    owner    TEXT NOT NULL,
    private  INTEGER NOT NULL,
    id       TEXT NOT NULL,
    name     TEXT NOT NULL,
    PRIMARY KEY (owner, private, id)
);
CREATE TABLE IF NOT EXISTS links (
    owner    TEXT NOT NULL,
    session  TEXT NOT NULL,
    parent   TEXT NOT NULL,
    how      TEXT NOT NULL,
    node     TEXT NOT NULL,
    at       REAL NOT NULL,
    PRIMARY KEY (owner, session)
);
";
const BATCH: usize = 500;

/// The answer to a page: whether it was stored, and the position the copy now stands at.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Taken {
    pub taken: bool,
    pub held: Option<Position>,
}

/// What the cache knows of one owner's copy.
#[derive(Debug, Clone, PartialEq)]
pub struct Copy {
    pub held: Position,
    /// When the owner last confirmed the copy, in milliseconds.
    pub at: i64,
    /// Whether the owner still had more to send then.
    pub partial: bool,
    readers: Vec<String>,
}

pub struct Cache {
    root: PathBuf,
    db: Store,
    embedder: Option<Arc<dyn Embedder>>,
    /// The open indexes, by owner and whether it is the private one.
    indexes: Mutex<HashMap<(String, bool), Arc<Index>>>,
    write: Mutex<()>,
    checker: Checker,
}

impl Cache {
    pub fn path(awm_dir: &Path) -> PathBuf {
        awm_dir.join("services").join("kb").join("cache")
    }

    pub fn open(awm_dir: &Path, embedder: Option<Arc<dyn Embedder>>, checker: Checker) -> Result<Cache> {
        let root = Self::path(awm_dir);
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&root)?;
        let db = Store::open(root.join("cache.db"))?;
        db.blocking_write(|tx| tx.execute_batch(SQL).map_err(Fail::from))?;
        Ok(Cache { root, db, embedder, indexes: Mutex::default(), write: Mutex::default(), checker })
    }

    pub fn copy(&self, owner: &str) -> Result<Option<Copy>> {
        self.db.blocking_read(|c| {
            let row = c.query_row("SELECT run, seq, at, partial, readers FROM owners WHERE owner = ?", [owner], |r| {
                let readers: String = r.get(4)?;
                Ok(Copy {
                    held: Position { run: r.get(0)?, seq: r.get(1)? },
                    at: r.get(2)?,
                    partial: r.get(3)?,
                    readers: serde_json::from_str(&readers).unwrap_or_default(),
                })
            });
            Ok(row.optional()?)
        })
    }

    /// Store one page of `owner`'s journal. Without a page, only answer where the copy stands.
    pub async fn take(&self, owner: &str, page: Option<Page>) -> Result<Taken> {
        let _w = self.write.lock().await;
        let held = self.copy(owner)?.map(|c| c.held);
        let Some(page) = page else { return Ok(Taken { taken: false, held }) };
        if page.after.is_none() {
            self.start_over(owner).await?;
        } else if page.after != held {
            return Ok(Taken { taken: false, held });
        }
        let (open, private) = (self.index(owner, false).await?, self.index(owner, true).await?);
        self.withdraw(owner, &open, &page).await?;
        let (hidden, shown): (Vec<Copied>, Vec<Copied>) = page.posts.into_iter().partition(|p| p.private);
        let rows = |posts: Vec<Copied>| posts.into_iter().map(|p| p.row).collect::<Vec<_>>();
        let (hidden, shown) = (rows(hidden), rows(shown));
        private.upsert(&hidden, self.embedder.as_deref()).await?;
        open.upsert(&shown, self.embedder.as_deref()).await?;
        private.delete(&shown.iter().map(id).collect::<Vec<_>>()).await?;
        self.db.blocking_write(|tx| {
            for (rows, private) in [(&hidden, true), (&shown, false)] {
                let carried: HashSet<&str> = rows.iter().flat_map(|r| r["tag"].as_array().into_iter().flatten().filter_map(Value::as_str)).collect();
                for (tag, name) in page.tags.iter().filter(|(t, _)| carried.contains(t.as_str())) {
                    tx.execute("INSERT OR REPLACE INTO tags (owner, private, id, name) VALUES (?,?,?,?)", params![owner, private, tag, name])?;
                }
            }
            for l in &page.links {
                let text = |k: &str| l[k].as_str().unwrap_or("");
                tx.execute(
                    "INSERT OR REPLACE INTO links (owner, session, parent, how, node, at) VALUES (?,?,?,?,?,?)",
                    params![owner, text("session"), text("parent"), text("how"), text("node"), l["at"].as_f64().unwrap_or(0.0)],
                )?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO owners (owner, run, seq, at, partial, readers) VALUES (?,?,?,?,?,?)",
                params![owner, page.to.run, page.to.seq, now_ms(), page.more, json!(page.readers).to_string()],
            )?;
            Ok::<_, Fail>(())
        })?;
        Ok(Taken { taken: true, held: Some(page.to) })
    }

    /// Take every post that is private now out of the open index and out of its files, and the
    /// names of tags that are private now out of the open names.
    async fn withdraw(&self, owner: &str, open: &Index, page: &Page) -> Result<()> {
        let gone: Vec<String> = page.withdraw.iter().cloned().chain(page.posts.iter().filter(|p| p.private).map(|p| id(&p.row))).collect();
        let mut here = 0;
        for part in gone.chunks(BATCH) {
            here += open.count(Some(&id_list(part))).await?;
        }
        self.db.blocking_write(|tx| {
            for t in &page.hidden_tags {
                tx.execute("DELETE FROM tags WHERE owner = ? AND NOT private AND id = ?", [owner, t])?;
            }
            if here > 0 {
                tx.execute("INSERT OR IGNORE INTO scrubs (owner) VALUES (?)", [owner])?;
            }
            Ok::<_, Fail>(())
        })?;
        let due: Option<i64> = self.db.blocking_read(|c| Ok::<_, Fail>(c.query_row("SELECT 1 FROM scrubs WHERE owner = ?", [owner], |r| r.get(0)).optional()?))?;
        if due.is_some() {
            open.purge(&gone).await?;
            self.db.blocking_write(|tx| tx.execute("DELETE FROM scrubs WHERE owner = ?", [owner]).map_err(Fail::from))?;
        }
        Ok(())
    }

    async fn start_over(&self, owner: &str) -> Result<()> {
        let mut indexes = self.indexes.lock().await;
        indexes.retain(|(o, _), _| o != owner);
        self.db.blocking_write(|tx| {
            for table in ["owners", "scrubs", "tags", "links"] {
                tx.execute(&format!("DELETE FROM {table} WHERE owner = ?"), [owner])?;
            }
            Ok::<_, Fail>(())
        })?;
        match std::fs::remove_dir_all(self.root.join(owner)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    async fn index(&self, owner: &str, private: bool) -> Result<Arc<Index>> {
        let mut indexes = self.indexes.lock().await;
        let key = (owner.to_string(), private);
        if let Some(i) = indexes.get(&key) {
            return Ok(i.clone());
        }
        let dir = self.root.join(owner).join(if private { "private" } else { "open" });
        let index = Arc::new(Lance::open(&dir).await?.index(spec()).await?);
        indexes.insert(key, index.clone());
        Ok(index)
    }

    fn names(&self, owner: &str, private: bool) -> Result<Names> {
        self.db.blocking_read(|c| {
            let mut stmt = c.prepare("SELECT id, name FROM tags WHERE owner = ? AND private = ?")?;
            let rows = stmt.query_map(params![owner, private], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })
    }

    /// The copy of `owner`'s journal, for a reader on `node` that the owner lets read it.
    fn readable(&self, owner: &str, node: &str) -> Result<Copy> {
        let copy = self.copy(owner)?.filter(|c| node == owner || c.readers.iter().any(|r| r == node));
        copy.ok_or_else(|| Fail::refused(format!("no copy of journals@{owner} that {node} may read")))
    }

    /// Refuse a session of `node` that does not hold Tony's live approval.
    async fn approved(&self, node: &str, approval: &Approval) -> Result<()> {
        match self.checker.holds(node, approval).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(Fail::permission("no live approval from Tony for this session")),
            Err(e) => Err(Fail::runtime(format!("could not check Tony's approval: {e:#}"))),
        }
    }

    /// `search query` over the open posts of one copy: its sections, and when the owner last
    /// confirmed it.
    pub async fn query(&self, owner: &str, node: &str, args: &Value) -> Result<Value> {
        let copy = self.readable(owner, node)?;
        self.section(owner, copy, false, args).await
    }

    /// `search query` over the private posts of every copy `node` may read, by owner.
    pub async fn private_query(&self, node: &str, approval: &Approval, args: &Value) -> Result<Value> {
        self.approved(node, approval).await?;
        let owners: Vec<String> = self.db.blocking_read(|c| {
            let mut stmt = c.prepare("SELECT owner FROM owners ORDER BY owner")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok::<_, Fail>(rows.collect::<std::result::Result<_, _>>()?)
        })?;
        let mut out = Map::new();
        for owner in owners {
            let Ok(copy) = self.readable(&owner, node) else { continue };
            let section = self.section(&owner, copy, true, args).await?;
            out.insert(owner, section);
        }
        Ok(Value::Object(out))
    }

    async fn section(&self, owner: &str, copy: Copy, private: bool, args: &Value) -> Result<Value> {
        let (index, names) = (self.index(owner, private).await?, self.names(owner, private)?);
        let bad = |e: awm_index::QueryError| Fail::value(e.0);
        let text = args.get("text").filter(|v| !v.is_null()).map(parse_text).transpose().map_err(bad)?;
        let source = parse_source(args.get("filter").unwrap_or(&json!({})), &index.spec.fields, "journals", "query.journals").map_err(bad)?;
        let max = args.get("max").filter(|v| !v.is_null()).map(awm_index::grammar::parse_max).transpose().map_err(bad)?;
        let shelf = Shelf { index: &index, names: &names, embedder: self.embedder.as_deref() };
        let answer = shelf.answer(text.as_ref(), &source, &Sight::service(), max.unwrap_or(awm_index::grammar::DEFAULT_MAX), None, Scope::Threads).await?;
        let mut out = answer.to_json();
        out["cached"] = json!(ms_to_iso(copy.at));
        if copy.partial {
            out["partial"] = json!(true);
        }
        out["veiled"] = json!(true);
        Ok(out)
    }

    /// `search get` over one copy: an open post, or a private one with an approval.
    pub async fn get(&self, owner: &str, node: &str, approval: Option<&Approval>, id: &str) -> Result<Value> {
        let copy = self.readable(owner, node)?;
        if let Some(a) = approval {
            self.approved(node, a).await?;
        }
        let private = approval.is_some();
        let (index, names) = (self.index(owner, private).await?, self.names(owner, private)?);
        let shelf = Shelf { index: &index, names: &names, embedder: None };
        let mut out: Map<String, Value> = shelf.document(id, &Sight::service()).await?.ok_or_else(|| Fail::value(format!("no post {id}")))?;
        out.insert("cached".into(), json!(ms_to_iso(copy.at)));
        Ok(Value::Object(out))
    }
}

fn id(row: &Map<String, Value>) -> String {
    row.get("id").and_then(Value::as_str).unwrap_or("").to_string()
}
