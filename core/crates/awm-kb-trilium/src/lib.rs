//! trilium, the source inside kb that answers from the vault's notes. It reads them through the
//! trilium tool's `note_search` and `note_get` on this node, and keeps them in its own LanceDB at
//! `<AWM_DIR>/services/kb/lance/trilium/`.
//!
//! The index follows the vault on read. A query starts a pass when the last one is older than
//! [`PASS_EVERY`], waits for it up to [`PASS_WAIT`], and answers from the index. A pass lists
//! every note's metadata in one call and fetches the body of each note whose metadata changed,
//! so a burst of attribute writes costs one fetch per note it touched, once. kb's start runs the
//! first pass.
//!
//! The vault holds Tony's own notes and the board's cards, and the trust gate refuses the
//! trilium tool whole below trusted. So search asks this source only for a trusted caller on
//! this node, and a caller on another node gets nothing. Protected notes and Trilium's own
//! system notes are never indexed.

pub mod text;

use awm_embed::Embedder;
use awm_index::fields::{Class, Field, Fields};
use awm_index::{Index, Spec, Veil};
use awm_kb_source::{Ask, Source, SourceError};
use futures_util::future::BoxFuture;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const NAME: &str = "trilium";
/// The least time between two passes.
pub const PASS_EVERY: Duration = Duration::from_secs(60);
/// How long a query waits for the pass it started before it answers from the index.
pub const PASS_WAIT: Duration = Duration::from_secs(3);
/// A Trilium search every note matches: its modification time compares above 1970 as a
/// number and as a string.
pub const EVERY_NOTE: &str = "note.utcDateModified >= '1970'";
/// The most notes one listing returns.
pub const LIST_LIMIT: u64 = 100_000;
/// The note types whose body is text worth matching.
pub const TEXT_TYPES: [&str; 3] = ["text", "code", "mermaid"];
/// The most characters of one note's body the index holds.
pub const MAX_TEXT: usize = 200_000;
/// Rows written per upsert during a pass.
const WRITE_BATCH: usize = 100;
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// What the source asks of the vault. Tests stand in for it.
pub trait Vault: Send + Sync {
    /// Every note's metadata, without bodies.
    fn list(&self) -> BoxFuture<'_, Result<Vec<Value>, String>>;
    /// One note's body.
    fn body<'a>(&'a self, note_id: &'a str) -> BoxFuture<'a, Result<String, String>>;
}

/// The trilium tool on this node, through the SDK's hub client.
pub struct HubVault(pub awm_plugin_sdk::Hub);

impl HubVault {
    async fn call(&self, verb: &str, args: Value) -> Result<Value, String> {
        let opts = awm_plugin_sdk::CallOpts { node: Some("local".into()), timeout: CALL_TIMEOUT };
        self.0.call_with("trilium", verb, args, &opts).await.map_err(|e| e.to_string())
    }
}

impl Vault for HubVault {
    fn list(&self) -> BoxFuture<'_, Result<Vec<Value>, String>> {
        Box::pin(async move {
            let found = self.call("note_search", json!({"query": EVERY_NOTE, "limit": LIST_LIMIT, "fast": true})).await?;
            Ok(found["results"].as_array().cloned().unwrap_or_default())
        })
    }

    fn body<'a>(&'a self, note_id: &'a str) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let note = self.call("note_get", json!({"note_id": note_id, "content": true})).await?;
            Ok(note["content"].as_str().unwrap_or("").to_string())
        })
    }
}

pub fn fields() -> Fields {
    Fields(vec![
        Field::new("title", Class::Content),
        Field::new("text", Class::Content),
        Field::new("type", Class::Categorical),
        Field::new("label", Class::Categorical),
        Field::new("modified", Class::Datetime),
    ])
}

pub fn hit() -> Vec<String> {
    ["title", "modified"].map(String::from).to_vec()
}

/// Whether a listed note stays out of the index.
fn skipped(note: &Value) -> bool {
    note["isProtected"].as_bool().unwrap_or(false) || note["noteId"].as_str().is_none_or(|id| id.is_empty() || id.starts_with('_'))
}

/// A note's own labels: each name, and `name=value` for one with a value.
fn labels(note: &Value) -> Vec<String> {
    let mut out = BTreeSet::new();
    for a in note["attributes"].as_array().into_iter().flatten().filter(|a| a["type"] == "label") {
        let Some(name) = a["name"].as_str() else { continue };
        out.insert(name.to_string());
        if let Some(v) = a["value"].as_str().filter(|v| !v.is_empty()) {
            out.insert(format!("{name}={v}"));
        }
    }
    out.into_iter().collect()
}

/// What a note's row is built from: its body's blob, its time, title, type and labels.
fn digest(note: &Value) -> String {
    let mut h = Sha256::new();
    for k in ["blobId", "utcDateModified", "title", "type"] {
        h.update(note[k].as_str().unwrap_or("").as_bytes());
        h.update([0u8]);
    }
    for l in labels(note) {
        h.update(l.as_bytes());
        h.update([0u8]);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Trilium's `2026-12-12 10:00:00.000Z` as ISO-8601.
fn iso(ts: &str) -> String {
    let t = ts.replacen(' ', "T", 1);
    match t.strip_suffix('Z') {
        Some(head) => format!("{head}+00:00"),
        None => t,
    }
}

fn row(note: &Value, body: &str) -> Map<String, Value> {
    let kind = note["type"].as_str().unwrap_or("");
    let text = if kind == "text" { text::of_html(body) } else { text::tidy(body) };
    let text: String = text.chars().take(MAX_TEXT).collect();
    let mut m = Map::new();
    m.insert("id".into(), note["noteId"].clone());
    m.insert("title".into(), json!(note["title"].as_str().unwrap_or("")));
    m.insert("text".into(), json!(text));
    m.insert("type".into(), json!(kind));
    m.insert("label".into(), json!(labels(note)));
    m.insert("modified".into(), json!(iso(note["utcDateModified"].as_str().unwrap_or(""))));
    m
}

/// What one pass changed, by note id count.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Changed {
    pub written: usize,
    pub deleted: usize,
    /// Notes whose body did not come back: the next pass tries them again.
    pub failed: usize,
}

struct Inner {
    index: Index,
    fields: Fields,
    hit: Vec<String>,
    embedder: Option<Arc<dyn Embedder>>,
    vault: Arc<dyn Vault>,
    state_path: PathBuf,
    /// Each indexed note's digest.
    notes: tokio::sync::Mutex<BTreeMap<String, String>>,
    running: Arc<tokio::sync::Mutex<()>>,
    started: Mutex<Option<Instant>>,
    last: Mutex<(Option<String>, Option<String>)>,
}

pub struct Trilium(Arc<Inner>);

fn load(path: &Path) -> BTreeMap<String, String> {
    let Ok(text) = std::fs::read_to_string(path) else { return BTreeMap::new() };
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => v["notes"].as_object().into_iter().flatten().filter_map(|(k, d)| Some((k.clone(), d.as_str()?.to_string()))).collect(),
        Err(_) => {
            tracing::warn!("trilium: {} unreadable; every note is written again", path.display());
            BTreeMap::new()
        }
    }
}

impl Trilium {
    /// Open the source's LanceDB under `awm_dir` and its state beside it.
    pub async fn open(awm_dir: &Path, embedder: Option<Arc<dyn Embedder>>, vault: Arc<dyn Vault>) -> anyhow::Result<Arc<Trilium>> {
        let kb = awm_dir.join("services").join("kb");
        let store = awm_index::Store::open(&kb.join("lance").join(NAME)).await?;
        let (fields, hit) = (fields(), hit());
        let index = store.index(Spec { name: NAME.into(), fields: fields.clone(), hit: hit.clone(), ..Default::default() }).await?;
        let state_path = kb.join("trilium.json");
        // An index rebuilt from nothing writes every note again.
        let notes = if index.count(None).await? == 0 { BTreeMap::new() } else { load(&state_path) };
        Ok(Arc::new(Trilium(Arc::new(Inner {
            index,
            fields,
            hit,
            embedder,
            vault,
            state_path,
            notes: tokio::sync::Mutex::new(notes),
            running: Arc::new(tokio::sync::Mutex::new(())),
            started: Mutex::new(None),
            last: Mutex::new((None, None)),
        }))))
    }

    pub fn index(&self) -> &Index {
        &self.0.index
    }

    /// Start the first pass and return at once.
    pub fn start(&self) {
        let inner = self.0.clone();
        tokio::spawn(async move { inner.refresh(Duration::ZERO).await });
    }

    /// One pass now, whatever the time since the last, unless one is running.
    pub async fn pass(&self) -> anyhow::Result<Changed> {
        let _held = self.0.running.lock().await;
        self.0.noted_pass().await
    }
}

impl Inner {
    /// Start a pass when one is due and none runs, and wait for it up to `wait`.
    async fn refresh(self: Arc<Self>, wait: Duration) {
        let due = self.started.lock().unwrap().is_none_or(|t| t.elapsed() >= PASS_EVERY);
        if !due {
            return;
        }
        let Ok(held) = self.running.clone().try_lock_owned() else { return };
        *self.started.lock().unwrap() = Some(Instant::now());
        let task = tokio::spawn(async move {
            let _held = held;
            if let Err(e) = self.noted_pass().await {
                tracing::warn!("trilium: pass failed: {e:#}");
            }
        });
        let _ = tokio::time::timeout(wait, task).await;
    }

    async fn noted_pass(&self) -> anyhow::Result<Changed> {
        let out = self.pass().await;
        let mut last = self.last.lock().unwrap();
        last.0 = Some(awm_pycompat::time::now_iso());
        last.1 = out.as_ref().err().map(|e| format!("{e:#}"));
        out
    }

    async fn pass(&self) -> anyhow::Result<Changed> {
        let listed = self.vault.list().await.map_err(anyhow::Error::msg)?;
        let mut notes = self.notes.lock().await;
        let mut changed = Changed::default();
        let mut seen = BTreeSet::new();
        let mut rows = Vec::new();
        let mut digests = Vec::new();
        for note in listed.iter().filter(|n| !skipped(n)) {
            let id = note["noteId"].as_str().unwrap_or_default().to_string();
            let d = digest(note);
            seen.insert(id.clone());
            if notes.get(&id) == Some(&d) {
                continue;
            }
            let body = if TEXT_TYPES.contains(&note["type"].as_str().unwrap_or("")) {
                match self.vault.body(&id).await {
                    Ok(b) => b,
                    Err(e) => {
                        tracing::warn!("trilium: note {id} not read: {e}");
                        changed.failed += 1;
                        continue;
                    }
                }
            } else {
                String::new()
            };
            rows.push(row(note, &body));
            digests.push((id, d));
            if rows.len() >= WRITE_BATCH {
                changed.written += self.write(&mut notes, &mut rows, &mut digests).await?;
            }
        }
        changed.written += self.write(&mut notes, &mut rows, &mut digests).await?;
        let gone: Vec<String> = notes.keys().filter(|id| !seen.contains(*id)).cloned().collect();
        if !gone.is_empty() {
            self.index.delete(&gone).await?;
            for id in &gone {
                notes.remove(id);
            }
            changed.deleted = gone.len();
            self.save(&notes);
        }
        if changed != Changed::default() {
            tracing::info!("trilium: pass: {} written, {} deleted, {} not read", changed.written, changed.deleted, changed.failed);
        }
        Ok(changed)
    }

    async fn write(&self, notes: &mut BTreeMap<String, String>, rows: &mut Vec<Map<String, Value>>, digests: &mut Vec<(String, String)>) -> anyhow::Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let written = self.index.upsert(rows, self.embedder.as_deref()).await?;
        if let Some(e) = written.error {
            tracing::warn!("trilium: notes stored, their vectors wait: {e}");
        }
        let n = rows.len();
        rows.clear();
        notes.extend(digests.drain(..));
        self.save(notes);
        Ok(n)
    }

    fn save(&self, notes: &BTreeMap<String, String>) {
        let text = json!({"notes": notes}).to_string();
        let tmp = self.state_path.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &self.state_path)) {
            tracing::warn!("trilium: {} not saved: {e}", self.state_path.display());
        }
    }
}

impl Source for Trilium {
    fn name(&self) -> &str {
        NAME
    }

    fn default(&self) -> Option<Value> {
        None
    }

    fn fields(&self) -> (&Fields, &[String]) {
        (&self.0.fields, &self.0.hit)
    }

    fn takes_vectors(&self) -> bool {
        true
    }

    fn trusted_only(&self) -> bool {
        true
    }

    fn query(&self, ask: Ask) -> BoxFuture<'_, Result<Value, SourceError>> {
        Box::pin(async move {
            if ask.veil != Veil::None {
                return Ok(json!({"exact": [], "veiled": true}));
            }
            self.0.clone().refresh(PASS_WAIT).await;
            let q = awm_index::Ask::new(&self.0.fields, ask.text.as_ref(), &ask.source, &ask.veil, ask.max, ask.vector).map_err(SourceError::of)?;
            let mut out = self.0.index.answer(&q).await.map_err(SourceError::of)?.to_json();
            out["veiled"] = json!(true);
            let error = self.0.last.lock().unwrap().1.clone();
            if let Some(e) = error {
                out["error"] = json!(format!("the vault was not read, answering from the index: {e}"));
            }
            Ok(out)
        })
    }

    fn get<'a>(&'a self, id: &'a str, veil: &'a Veil, _session: Option<&'a str>) -> BoxFuture<'a, Result<Option<Map<String, Value>>, SourceError>> {
        Box::pin(async move {
            if *veil != Veil::None {
                return Ok(None);
            }
            self.0.index.document(id, "true").await.map_err(SourceError::of)
        })
    }

    fn status(&self) -> BoxFuture<'_, Value> {
        Box::pin(async move {
            let (at, error) = self.0.last.lock().unwrap().clone();
            json!({
                "count": self.0.index.count(None).await.ok(),
                "passed": at,
                "running": self.0.running.try_lock().is_err(),
                "error": error,
            })
        })
    }
}
