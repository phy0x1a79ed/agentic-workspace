//! The change log: one rising number for each post and each session link, so the cache on another
//! node takes what moved since its position and nothing else.
//!
//! A write numbers its posts before it stores them, and a page is read under the write lock. A
//! crash between the two leaves a number whose post did not change, never a change with no
//! number. The sweep numbers every post whose digest is not the one recorded: what a crash, an
//! older build, a restored file, a renamed tag or a new private mark left behind.
//!
//! A run is one process's stretch of numbers, and a position names its run. A journal restored
//! from a backup numbers again from an earlier point under a new run, so the cache's position no
//! longer fits it and the copy starts over.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::Ordering;

use awm_sight::Sight;
use awm_store::rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::caller::hides_post;
use crate::posts::{Names, Post};
use crate::{Fail, Journals, Result};

/// Beside the v6 schema and not a version of it, so the previous build still opens the database.
pub const SQL: &str = "\
CREATE TABLE IF NOT EXISTS changes (
    key      TEXT PRIMARY KEY,
    seq      INTEGER NOT NULL UNIQUE,
    private  INTEGER NOT NULL,
    digest   TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS change_runs (
    start  INTEGER PRIMARY KEY,
    run    TEXT NOT NULL
);
";

/// The key of a session link, as `link:<session>`. Every other key is a post id.
const LINK: &str = "link:";
const PAGE_KEYS: i64 = 100;
const PAGE_BYTES: usize = 1 << 20;

/// How far a copy of this journal has come.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub run: String,
    pub seq: i64,
}

/// One post as a page carries it: its stored row, and whether only a private copy may hold it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Copied {
    pub private: bool,
    pub row: Map<String, Value>,
}

/// What moved after one position, up to another.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Page {
    /// The position this page extends. `None` starts the copy over.
    pub after: Option<Position>,
    pub to: Position,
    pub more: bool,
    /// Every private post that moved after `after`, whichever page carries it: the copy drops
    /// these from what it shows before it takes anything else.
    pub withdraw: Vec<String>,
    pub posts: Vec<Copied>,
    /// The names of the tags the posts carry, by id.
    pub tags: BTreeMap<String, String>,
    /// The tags named for a private project, by id.
    pub hidden_tags: Vec<String>,
    pub links: Vec<Value>,
    /// The nodes that may read this journal, so may read its copy.
    pub readers: Vec<String>,
}

pub(crate) struct Change {
    key: String,
    private: bool,
    digest: String,
    /// Number it even when its digest is the recorded one.
    written: bool,
}

fn digest(v: &Value) -> String {
    Sha256::digest(v.to_string()).iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The changes of one thread. A thread is private whole when one post of it is, since its first
/// post's search text holds every comment.
pub(crate) fn thread_changes(root: Option<&Post>, comments: &[Post], names: &Names, written: &HashSet<&str>) -> Vec<Change> {
    let sight = Sight::peer();
    let private = root.into_iter().chain(comments).any(|p| hides_post(&sight, p, names));
    let change = |p: &Post, below: &[Post]| Change {
        key: p.id.clone(),
        private,
        digest: digest(&json!([private, p.tag_names(names), Journals::search_row(p, below)])),
        written: written.contains(p.id.as_str()),
    };
    root.map(|p| change(p, comments)).into_iter().chain(comments.iter().map(|p| change(p, &[]))).collect()
}

fn link_key(l: &Value) -> String {
    format!("{LINK}{}", l["session"].as_str().unwrap_or(""))
}

pub(crate) fn link_change(l: &Value) -> Change {
    Change { key: link_key(l), private: false, digest: digest(l), written: false }
}

fn links(c: &Connection) -> Result<Vec<Value>> {
    let mut stmt = c.prepare("SELECT session, parent, how, node, at FROM session_parents")?;
    let rows = stmt.query_map([], |r| {
        Ok(json!({"session": r.get::<_, String>(0)?, "parent": r.get::<_, String>(1)?, "how": r.get::<_, String>(2)?,
                  "node": r.get::<_, String>(3)?, "at": r.get::<_, f64>(4)?}))
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

fn run_of(c: &Connection, seq: i64) -> Result<String> {
    let run = c.query_row("SELECT run FROM change_runs WHERE start <= ? ORDER BY start DESC LIMIT 1", [seq], |r| r.get(0)).optional()?;
    Ok(run.unwrap_or_default())
}

fn last(c: &Connection) -> Result<i64> {
    Ok(c.query_row("SELECT COALESCE(MAX(seq), 0) FROM changes", [], |r| r.get(0))?)
}

fn number(tx: &Transaction, changes: &[Change]) -> Result<usize> {
    let first = last(tx)?;
    let mut next = first;
    let mut held = tx.prepare("SELECT digest FROM changes WHERE key = ?")?;
    let mut put = tx.prepare(
        "INSERT INTO changes (key, seq, private, digest) VALUES (?,?,?,?) \
         ON CONFLICT(key) DO UPDATE SET seq=excluded.seq, private=excluded.private, digest=excluded.digest",
    )?;
    for c in changes {
        if !c.written && held.query_row([&c.key], |r| r.get::<_, String>(0)).optional()?.as_ref() == Some(&c.digest) {
            continue;
        }
        next += 1;
        put.execute(params![c.key, next, c.private, c.digest])?;
    }
    Ok((next - first) as usize)
}

impl Journals {
    /// Open this process's run. One that numbered nothing gives its place to the next.
    pub(crate) fn start_run(&self) -> Result<()> {
        self.db.blocking_write(|tx| {
            tx.execute_batch(SQL)?;
            let start = last(tx)? + 1;
            tx.execute("INSERT OR REPLACE INTO change_runs (start, run) VALUES (?, ?)", params![start, awm_store::new_uuid()])?;
            Ok(())
        })
    }

    pub(crate) fn number(&self, changes: Vec<Change>) -> Result<usize> {
        self.db.blocking_write(|tx| number(tx, &changes))
    }

    /// Number every post and link whose digest is not the recorded one; returns how many. A
    /// sweep that fails stays due.
    pub async fn sweep_changes(&self) -> Result<usize> {
        self.stale.store(false, Ordering::SeqCst);
        let swept = self.number_strays().await;
        if swept.is_err() {
            self.stale.store(true, Ordering::SeqCst);
        }
        swept
    }

    async fn number_strays(&self) -> Result<usize> {
        if Sight::peer().marks().is_none() {
            return Err(Fail::runtime("the private marks cannot be read"));
        }
        let _w = self.write.lock().await;
        let names = self.tag_names()?;
        let mut threads: BTreeMap<String, (Option<Post>, Vec<Post>)> = BTreeMap::new();
        for p in self.scan("true").await? {
            let thread = threads.entry(p.root().to_string()).or_default();
            if p.thread.is_none() {
                thread.0 = Some(p);
            } else {
                thread.1.push(p);
            }
        }
        let none = HashSet::new();
        let mut changes: Vec<Change> = threads.values().flat_map(|(root, comments)| thread_changes(root.as_ref(), comments, &names, &none)).collect();
        let links = self.db.blocking_read(links)?;
        changes.extend(links.iter().map(link_change));
        self.number(changes)
    }

    /// `held` when it is a position of this journal, and `None` when the copy must start over.
    fn resume(&self, held: Option<Position>) -> Result<Option<Position>> {
        let Some(p) = held else { return Ok(None) };
        let run = self.db.blocking_read(|c| run_of(c, p.seq))?;
        Ok((run == p.run).then_some(p))
    }

    /// What moved after `held`, at most one page of it.
    pub async fn page(&self, held: Option<Position>) -> Result<Page> {
        let sight = Sight::peer();
        if sight.marks().is_none() {
            return Err(Fail::runtime("the private marks cannot be read"));
        }
        let after = self.resume(held)?;
        let from = after.as_ref().map_or(0, |p| p.seq);
        let _w = self.write.lock().await;
        let (keys, withdraw, end, names, all_links) = self.db.blocking_read(|c| {
            let mut stmt = c.prepare("SELECT key, seq, private FROM changes WHERE seq > ? ORDER BY seq LIMIT ?")?;
            let keys: Vec<(String, i64, bool)> =
                stmt.query_map([from, PAGE_KEYS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<std::result::Result<_, _>>()?;
            let mut stmt = c.prepare("SELECT key FROM changes WHERE seq > ? AND private ORDER BY seq")?;
            let withdraw: Vec<String> = stmt.query_map([from], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
            let linked = if keys.iter().any(|k| k.0.starts_with(LINK)) { links(c)? } else { vec![] };
            Ok::<_, Fail>((keys, withdraw, last(c)?, crate::tags::names(c)?, linked))
        })?;
        let ids: Vec<String> = keys.iter().filter(|k| !k.0.starts_with(LINK)).map(|k| k.0.clone()).collect();
        let mut rows = self.rows_by_id(&ids).await?;
        let mut links: HashMap<String, Value> = all_links.into_iter().map(|l| (link_key(&l), l)).collect();
        let hidden_tags = names.iter().filter(|(_, n)| sight.hides_tag(n)).map(|(t, _)| t.clone()).collect();
        let mut page = Page { after, withdraw, hidden_tags, readers: self.edges().reached_by(&self.here()), ..Page::default() };
        let (mut bytes, mut to) = (0, from);
        for (key, seq, private) in keys {
            if let Some((post, row)) = rows.remove(&key) {
                let size = row.values().map(|v| v.to_string().len()).sum::<usize>();
                if bytes > 0 && bytes + size > PAGE_BYTES {
                    break;
                }
                bytes += size;
                page.tags.extend(post.tag_ids.iter().filter_map(|t| names.get(t).map(|n| (t.clone(), n.clone()))));
                // A mark made since the last sweep counts now.
                page.posts.push(Copied { private: private || hides_post(&sight, &post, &names), row });
            }
            page.links.extend(links.remove(&key));
            to = seq;
        }
        page.more = to < end;
        page.to = Position { run: self.db.blocking_read(|c| run_of(c, to))?, seq: to };
        Ok(page)
    }
}
