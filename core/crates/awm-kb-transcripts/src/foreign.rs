//! Codex and DeepSeek transcripts, mirrored into the archive.
//!
//! Each harness keeps its own store: Codex writes a rollout file per thread under
//! `CODEX_HOME/sessions` (and moves a retired thread to `archived_sessions`), and the DeepSeek
//! fork writes `sessions/<folder slug>/<session>/session.jsonl.zstd` under its home. Neither is
//! ours to delete, so a sweep copies: it rewrites the messages of a session as the lines Claude
//! Code writes (`message.content` text, `cwd`, `timestamp`) and puts them in the archive under
//! the session's R9 id. Search, the index and the privacy veil then read them like any archived
//! Claude session.
//!
//! **CAUTION** A session whose harness did not say it is idle is never copied: a harness that
//! gave no answer is unknown, not empty.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use awm_plugin_sdk::ids::{Platform, SessionId};
use awm_plugin_sdk::privacy;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};

use crate::layout::{walk_files, Tree};
use crate::sweep::{mkdirs, os_error, tmp_of};

/// A session whose source changed this recently may still be growing, so it waits.
pub const QUIET_S: f64 = 3600.0;
const FILE_MODE: u32 = 0o600;
/// dsh's log of the folders its sessions moved from, in the fork's home.
const MOVES: &str = "awm-moves.jsonl";

/// The harnesses whose transcripts are mirrored. Claude Code's own tree is swept in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Codex,
    DeepSeek,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Codex, Kind::DeepSeek];

    pub fn platform(self) -> Platform {
        match self {
            Kind::Codex => Platform::Codex,
            Kind::DeepSeek => Platform::DeepSeek,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Codex => "codex",
            Kind::DeepSeek => "deepseek",
        }
    }
}

/// Where each harness keeps its sessions. A harness with no root is not mirrored.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    /// `CODEX_HOME`, holding `sessions/` and `archived_sessions/`.
    pub codex: Option<PathBuf>,
    /// The fork's home, holding `sessions/`.
    pub deepseek: Option<PathBuf>,
}

/// The mirrored harness an archived session id belongs to, or None for a Claude session.
pub fn kind_of_id(session: &str) -> Option<Kind> {
    Kind::ALL.into_iter().find(|k| SessionId::parse(session).is_ok_and(|id| id.platform() == k.platform()))
}

/// Where a prune notes what it deleted, in the archive's own folder. `sessions()` skips a file.
fn pruned_file(tree: &Tree) -> PathBuf {
    tree.archive.join(".pruned-mirrors.json")
}

/// Mirrored copies a prune deleted: the R9 id, and the source's modification time at the copy.
fn pruned(tree: &Tree) -> std::collections::HashMap<String, f64> {
    std::fs::read(pruned_file(tree)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Note that a prune deleted the copy of `id` made from a source last changed at `mtime`, so
/// [`mirror`] leaves that source alone until it changes.
pub fn remember_pruned(tree: &Tree, gone: &[(String, f64)]) {
    if gone.is_empty() {
        return;
    }
    let mut all = pruned(tree);
    all.extend(gone.iter().cloned());
    let file = pruned_file(tree);
    let tmp = tmp_of(&file);
    let written = std::fs::create_dir_all(&tree.archive).and_then(|_| std::fs::write(&tmp, json!(all).to_string())).and_then(|_| std::fs::rename(&tmp, &file));
    if let Err(e) = written {
        tracing::warn!("transcripts: the pruned mirrors are not noted, so they will be copied again: {e}");
    }
}

impl Roots {
    /// `CODEX_HOME` or `~/.codex`, and the fork's `DSH_HOME` or `<AWM_DIR>/services/dsh/home`.
    pub fn from_env(awm_dir: &Path) -> Self {
        let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty()).map(PathBuf::from);
        #[allow(deprecated)]
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let dsh_state = var("DSH_STATE_DIR").unwrap_or_else(|| awm_dir.join("services").join("dsh"));
        Roots { codex: Some(var("CODEX_HOME").unwrap_or_else(|| home.join(".codex"))), deepseek: Some(var("DSH_HOME").unwrap_or_else(|| dsh_state.join("home"))) }
    }

    pub fn root(&self, kind: Kind) -> Option<&Path> {
        match kind {
            Kind::Codex => self.codex.as_deref(),
            Kind::DeepSeek => self.deepseek.as_deref(),
        }
    }
}

/// One session's source file.
#[derive(Debug, Clone)]
pub struct Found {
    pub kind: Kind,
    /// The archive project: Claude Code's slug of the session's folder.
    pub project: String,
    /// The R9 id, which names the archived copy.
    pub id: String,
    /// The harness's own id, as `live_session_ids` may list it.
    pub native: String,
    pub cwd: String,
    pub source: PathBuf,
}

impl Found {
    /// Whether the harness's live list holds the session, in any form it may use for an id.
    pub fn is_live(&self, live: &HashSet<String>) -> bool {
        let bare = self.native.strip_prefix("session-").unwrap_or(&self.native);
        [self.id.as_str(), self.native.as_str(), bare].iter().any(|k| live.contains(*k)) || live.contains(&bare.replace('-', ""))
    }
}

fn open_lines(path: &Path) -> Option<Box<dyn Iterator<Item = String>>> {
    let file = std::fs::File::open(path).ok()?;
    let read: Box<dyn std::io::Read> = if path.extension().is_some_and(|e| e == "zstd") { Box::new(zstd::stream::read::Decoder::new(file).ok()?) } else { Box::new(file) };
    Some(Box::new(BufReader::with_capacity(1 << 16, read).split(b'\n').map_while(Result::ok).map(|l| String::from_utf8_lossy(&l).into_owned())))
}

fn first_json(path: &Path) -> Option<Value> {
    open_lines(path)?.next().and_then(|l| serde_json::from_str(&l).ok())
}

fn found(kind: Kind, native: &str, cwd: &str, source: &Path) -> Option<Found> {
    let bare = native.strip_prefix("session-").unwrap_or(native);
    let id = SessionId::canonical_of_native(kind.platform(), bare)?;
    let project = if cwd.is_empty() { kind.name().to_string() } else { privacy::slug(cwd) };
    Some(Found { kind, project, id, native: native.to_string(), cwd: cwd.to_string(), source: source.to_path_buf() })
}

/// Every session of `kind` under `roots`, in path order.
pub fn find(roots: &Roots, kind: Kind) -> Vec<Found> {
    let Some(root) = roots.root(kind) else { return vec![] };
    let mut out = vec![];
    match kind {
        Kind::Codex => {
            for dir in ["sessions", "archived_sessions"] {
                for path in walk_files(&root.join(dir)) {
                    let Some(stem) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("rollout-")?.strip_suffix(".jsonl")) else { continue };
                    let Some(thread) = stem.get(stem.len().saturating_sub(36)..) else { continue };
                    let cwd = first_json(&path).and_then(|m| m["payload"]["cwd"].as_str().map(str::to_string)).unwrap_or_default();
                    out.extend(found(kind, thread, &cwd, &path));
                }
            }
        }
        Kind::DeepSeek => {
            for path in walk_files(&root.join("sessions")) {
                if path.file_name().is_none_or(|n| n != "session.jsonl.zstd") {
                    continue;
                }
                let Some(native) = path.parent().and_then(Path::file_name).and_then(|n| n.to_str()) else { continue };
                let cwd = first_json(&path).and_then(|m| m["cwd"].as_str().map(str::to_string)).unwrap_or_default();
                out.extend(found(kind, native, &cwd, &path));
            }
        }
    }
    out
}

fn texts(blocks: &Value, field: &str) -> String {
    let parts: Vec<&str> = blocks.as_array().into_iter().flatten().filter_map(|b| b.get(field).and_then(Value::as_str)).filter(|t| !t.trim().is_empty()).collect();
    parts.join("\n")
}

fn zulu_ms(ms: i64) -> String {
    awm_pycompat::time::zulu(&awm_pycompat::time::DateTime::from_utc_us(ms * 1000))
}

/// One message of a source line as `(role, text, timestamp)`.
fn message(kind: Kind, line: &Value) -> Option<(&'static str, String, Value)> {
    match kind {
        Kind::Codex => {
            if line["type"] != "event_msg" || line["payload"]["type"] != "item_completed" {
                return None;
            }
            let item = &line["payload"]["item"];
            let role = match item["type"].as_str()? {
                "UserMessage" => "user",
                "AgentMessage" => "assistant",
                _ => return None,
            };
            Some((role, texts(&item["content"], "text"), line["timestamp"].clone()))
        }
        Kind::DeepSeek => {
            let (role, blocks) = match line["type"].as_str()? {
                "user/message" => ("user", &line["data"]["content"]),
                "assistant/message" => ("assistant", &line["data"]["message"]["content"]),
                _ => return None,
            };
            let text: String = blocks.as_array().into_iter().flatten().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
            Some((role, text, line["time"].as_i64().map_or(Value::Null, |ms| json!(zulu_ms(ms)))))
        }
    }
}

/// The folders a DeepSeek session left, as `(when in ms, folder)` in order. The fork's move
/// rewrites the log's header, so dsh notes each one in `awm-moves.jsonl` beside `sessions/`.
fn left(f: &Found) -> Vec<(i64, String)> {
    let moves = f.source.ancestors().find(|a| a.file_name().is_some_and(|n| n == "sessions")).and_then(Path::parent).map(|home| home.join(MOVES));
    let rows = moves.and_then(|m| open_lines(&m)).into_iter().flatten().filter_map(|l| serde_json::from_str::<Value>(&l).ok());
    rows.filter(|r| r["session_id"] == f.native.as_str()).filter_map(|r| Some((r["at"].as_i64()?, r["from"].as_str()?.to_string()))).collect()
}

/// The session as Claude-shaped lines: each user and assistant message, with the folder the
/// session worked in then. The privacy veil hides a session that any line places under a private
/// folder, so a move must show.
pub fn convert(f: &Found) -> Option<String> {
    let mut out = String::new();
    let moves = if f.kind == Kind::DeepSeek { left(f) } else { vec![] };
    let mut cwd = f.cwd.clone();
    for line in open_lines(&f.source)? {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if f.kind == Kind::Codex {
            let now = if v["type"] == "turn_context" { &v["payload"]["cwd"] } else { &v["payload"]["thread_settings"]["cwd"] };
            if let Some(now) = now.as_str() {
                cwd = now.to_string();
            }
        }
        let Some((role, text, ts)) = message(f.kind, &v) else { continue };
        if text.trim().is_empty() {
            continue;
        }
        if let Some(at) = v["time"].as_i64() {
            cwd = moves.iter().find(|(gone, _)| at < *gone).map_or(&f.cwd, |(_, from)| from).clone();
        }
        let line = json!({"type": role, "timestamp": ts, "cwd": cwd, "sessionId": f.id, "message": {"role": role, "content": text}});
        out += &line.to_string();
        out.push('\n');
    }
    Some(out)
}

fn mtime_s(path: &Path) -> Option<f64> {
    path.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs_f64())
}

fn write_copy(dest: &Path, body: &str, like: &Path) -> Result<(), String> {
    if let Some(dir) = dest.parent() {
        mkdirs(dir).map_err(|e| os_error(&e, dir))?;
    }
    let tmp = tmp_of(dest);
    let written = (|| {
        let out = OpenOptions::new().write(true).create(true).truncate(true).mode(FILE_MODE).open(&tmp)?;
        let mut enc = GzEncoder::new(out, Compression::best());
        enc.write_all(body.as_bytes())?;
        let out = enc.finish()?;
        if let Ok(m) = like.metadata().and_then(|m| m.modified()) {
            out.set_modified(m)?;
        }
        std::fs::rename(&tmp, dest)
    })();
    written.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        os_error(&e, dest)
    })
}

/// Copy each session of `found` that its harness holds idle into the archive, leaving every
/// source where it is. `live` is the harness's own answer. Returns the counts, and the
/// `(project, session)` of each copy written, for the index.
pub fn mirror(tree: &Tree, found: &[Found], live: &HashSet<String>, dry_run: bool, now: f64) -> (Value, Vec<(String, String)>) {
    let (mut copied, mut current, mut busy, mut empty) = (0, 0, 0, 0);
    let mut failed: Vec<Value> = vec![];
    let mut moved = vec![];
    let skip = pruned(tree);
    for f in found {
        let Some(modified) = mtime_s(&f.source) else { continue };
        if skip.get(&f.id).is_some_and(|at| modified <= *at) {
            current += 1;
            continue;
        }
        let dest = tree.archive.join(&f.project).join(format!("{}.jsonl.gz", f.id));
        if f.is_live(live) || now - modified < QUIET_S {
            busy += 1;
        } else if mtime_s(&dest).is_some_and(|d| d >= modified) {
            current += 1;
        } else if dry_run {
            copied += 1;
        } else {
            match convert(f) {
                Some(body) if !body.is_empty() => match write_copy(&dest, &body, &f.source) {
                    Ok(()) => {
                        copied += 1;
                        moved.push((f.project.clone(), f.id.clone()));
                    }
                    Err(error) => failed.push(json!({"session": f.id, "error": error})),
                },
                Some(_) => empty += 1,
                None => failed.push(json!({"session": f.id, "error": "the transcript could not be read"})),
            }
        }
    }
    (json!({"found": found.len(), "copied": copied, "current": current, "busy": busy, "empty": empty, "failed": failed}), moved)
}
