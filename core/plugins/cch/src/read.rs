//! The `read` verb: pages one session's conversation out of its transcript, from the end, and follows it.
//!
//! A transcript is an append-only jsonl that grows to hundreds of MB, so nothing here reads it whole.
//! A page is found by reading chunks backward from a line boundary, and a cursor is that boundary
//! plus the Claude session uuid. One line can give several items, so a page always holds whole lines
//! and may exceed the limit slightly. A queued message shows in `queued` until it is taken up, and
//! then in the line that took it up, which is where the transcript records it.

use std::collections::HashMap;
use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use awm_harness::claude::home::ClaudeHome;
use awm_harness::claude::records;
use awm_harness::contract::args::{int_lenient, text};
use regex::Regex;
use serde_json::{json, Map, Value};
use tokio::io::unix::AsyncFd;
use tokio::io::Interest;
use tokio::time::{sleep, timeout_at, Instant};

use crate::session_events::parse_inotify;
use crate::transcript::{self, stamp_ms, str_of, truthy, unwrapped, ANSI, COMMAND_STDOUT};
use crate::watcher;

const DEFAULT_LIMIT: i64 = 60;
const MAX_LIMIT: i64 = 200;
const MAX_WAIT_S: i64 = 25;
const CHUNK: u64 = 256 * 1024;
const MAX_CHUNK: u64 = 16 * 1024 * 1024;
/// How much of the file's end the queue and the model are read from.
const TAIL_WINDOW: u64 = 1024 * 1024;
/// How far back the last assistant entry is searched for when the tail window holds none.
const TAIL_REACH: u64 = 16 * 1024 * 1024;
/// Events within this long of the first one are one wake.
const COALESCE: Duration = Duration::from_millis(100);
const CUT_AT: usize = 4000;
const TITLE_MAX: usize = 120;
const COMPACTED: &str = "The conversation was compacted";
const SMALL_WINDOW: u64 = 200_000;
const LARGE_WINDOW: u64 = 1_000_000;
/// Claude Code's own "auto" compaction window on a 1M model.
const AUTO_COMPACT: u64 = 400_000;

static CROSS_SESSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\A<(?:cross-session|agent)-message([^>]*)>(.*?)</(?:cross-session|agent)-message>").expect("valid regex"));
/// The label Claude Code puts on a message that joins the queue and leaves off when the message is taken.
static HOP_CHAIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\A(<(?:cross-session|agent)-message[^>]*?) hop-chain="[^"]*""#).expect("valid regex"));
static FROM_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"from-name="([^"]*)""#).expect("valid regex"));
static FROM_ADDR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bfrom="([^"]*)""#).expect("valid regex"));
/// Who a line is from. A peer's line comes through channel, which names the peer after itself.
static SENDER_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:from channel@[A-Za-z0-9_.-]+(?: \([a-z]+\))?: )?from ([^\n@]+)@[A-Za-z0-9_.-]+(?: \[[^\]]*\])?(?: \([a-z]+\))?: ").expect("valid regex"));
/// The brief that awm types into a session that moved to another scope.
static BRIEF_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\AThe brief of [^\s/]+/[^\s:]+: ").expect("valid regex"));
static TASK_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\AYour task, from the session (\S+)(?: \([^)]*\))?:\n\n").expect("valid regex"));
/// How a background agent ended, in the notice of its end. An agent that only waits on its own work has not ended.
static AGENT_ENDED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)<summary>(Agent "(.*?)" (finished|failed|was stopped)\b.*?)</summary>"#).expect("valid regex"));
static AGENT_REPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<result>(.*)</result>").expect("valid regex"));
static DELIVERED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\A\d+ files? delivered to user").expect("valid regex"));

// --- the request ------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Cursor {
    uuid: String,
    offset: u64,
}

impl Cursor {
    /// A cursor that is not one of ours parses to one that fits no file.
    fn parse(text: &str) -> Self {
        match text.rsplit_once(':').and_then(|(uuid, offset)| Some((uuid, offset.parse().ok()?))) {
            Some((uuid, offset)) => Self { uuid: uuid.into(), offset },
            None => Self { uuid: String::new(), offset: 0 },
        }
    }
}

#[derive(Debug, PartialEq)]
enum At {
    End,
    Before(Cursor),
    After(Cursor),
}

/// The arguments of one `read`.
#[derive(Debug, PartialEq)]
pub struct Request {
    limit: usize,
    wait: Duration,
    at: At,
}

impl Request {
    /// The request `args` make, or why they make none.
    pub fn parse(args: &Value) -> Result<Self, String> {
        let limit = int_lenient(args.get("limit"), DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
        let wait = Duration::from_secs(int_lenient(args.get("wait_s"), 0).clamp(0, MAX_WAIT_S) as u64);
        let cursor = |key| text(args.get(key)).filter(|c| !c.is_empty()).map(|c| Cursor::parse(&c));
        let at = match (cursor("before"), cursor("after")) {
            (Some(_), Some(_)) => return Err("`before` and `after` exclude each other".into()),
            (Some(c), None) => At::Before(c),
            (None, Some(c)) => At::After(c),
            (None, None) => At::End,
        };
        Ok(Self { limit, wait, at })
    }
}

/// The session to read, as the caller's resolve found it.
#[derive(Debug, Clone)]
pub struct Subject {
    /// Claude Code's own session id, which names the transcript.
    pub uuid: String,
    /// The process of a live session, whose record holds its state.
    pub pid: Option<u32>,
    /// The background job that holds the session, whose record holds its launch flags.
    pub job: Option<String>,
    /// A subagent of the session, whose conversation is read instead.
    pub agent: Option<String>,
}

// --- items ------------------------------------------------------------------

fn item(id: String, at: i64, kind: &str, fields: Value) -> Value {
    let mut out = json!({"id": id, "at": at, "kind": kind});
    if let (Some(out), Value::Object(fields)) = (out.as_object_mut(), fields) {
        out.extend(fields);
    }
    out
}

fn cut(text: &str) -> (String, bool) {
    match text.char_indices().nth(CUT_AT) {
        Some((i, _)) => (text[..i].to_string(), true),
        None => (text.to_string(), false),
    }
}

fn image_ref(reference: String, block: &Value) -> Value {
    let mime = block.pointer("/source/media_type").and_then(Value::as_str).unwrap_or("application/octet-stream");
    json!({"ref": reference, "mime": mime})
}

/// Who a user message says it comes from, as the entry records it.
struct Origin<'a> {
    kind: &'a str,
    meta: bool,
    summary: bool,
}

enum Said {
    User { text: String, from: &'static str, sender: Option<String> },
    Notice(&'static str),
    Nothing,
}

fn system(text: &str) -> Said {
    Said::User { text: text.into(), from: "system", sender: None }
}

fn agent(sender: &str, text: &str) -> Said {
    Said::User { text: text.into(), from: "agent", sender: Some(sender.into()) }
}

/// A message from another session or from this session's own subagent, as the CLI wraps one.
fn cross_session(text: &str) -> Option<Said> {
    let rest = text.strip_prefix("Another Claude session sent a message:").unwrap_or(text).trim_start();
    let found = CROSS_SESSION.captures(rest)?;
    let attr = |re: &Regex| re.captures(&found[1]).map(|c| c[1].to_string());
    // A subagent gives only an id, which means nothing to a reader.
    let own = rest.starts_with("<agent-message");
    let sender = attr(&FROM_NAME).or_else(|| if own { Some("a subagent".into()) } else { attr(&FROM_ADDR) }).unwrap_or_default();
    let body = found[2].trim();
    let body = body.strip_prefix(&format!("From {sender}: ")).unwrap_or(body);
    Some(agent(&sender, body))
}

fn classify(raw: &str, origin: &Origin) -> Said {
    let raw = raw.trim();
    if raw.is_empty() {
        return Said::Nothing;
    }
    if origin.summary {
        return system(raw);
    }
    if raw.starts_with("[Request interrupted") {
        return Said::Notice("Interrupted");
    }
    if let Some(out) = COMMAND_STDOUT.captures(raw) {
        let out = ANSI.replace_all(&out[1], "");
        // The compaction notice carries the same news as the boundary entry.
        return if out.trim().is_empty() || out.starts_with("Compacted (") { Said::Nothing } else { system(out.trim()) };
    }
    if raw.starts_with("<local-command-caveat>") || (origin.meta && raw.starts_with("[Image:")) {
        return Said::Nothing;
    }
    if let Some(said) = cross_session(raw) {
        return said;
    }
    let body = unwrapped(raw);
    let envelope = body.starts_with("<system-reminder>") || body.starts_with("<task-notification>");
    if origin.meta || envelope || !matches!(origin.kind, "" | "human") || BRIEF_LINE.is_match(&body) {
        return system(&body);
    }
    let (header, body) = match TASK_HEADER.captures(&body) {
        Some(h) => (Some(h[1].to_string()), body[h[0].len()..].to_string()),
        None => (None, body),
    };
    match SENDER_LINE.captures(&body) {
        Some(line) => agent(&line[1], &body[line[0].len()..]),
        None => match header {
            Some(session) => agent(&session, &body),
            None => Said::User { text: body, from: "person", sender: None },
        },
    }
}

/// A waiting message and who sent it; None for the harness's own, such as the notice that a background task ended.
fn queued_item(raw: &str, at: i64) -> Option<Value> {
    match classify(raw, &Origin { kind: "", meta: false, summary: false }) {
        Said::User { from: "system", .. } => None,
        Said::User { text, from: "agent", sender } => Some(json!({"text": text, "at": at, "from": "agent", "sender": sender})),
        _ => Some(json!({"text": raw, "at": at, "from": "person"})),
    }
}

/// Whether a waiting message is a person's own words.
pub(crate) fn from_person(raw: &str) -> bool {
    matches!(classify(raw, &Origin { kind: "", meta: false, summary: false }), Said::User { from: "person", .. })
}

/// The end of a background agent, with its report or else the reason.
fn agent_end(id: &str, at: i64, notice: &str) -> Option<Value> {
    if !notice.starts_with("<task-notification>") {
        return None;
    }
    let end = AGENT_ENDED.captures(notice)?;
    let event = if &end[3] == "was stopped" { "stopped" } else { &end[3] };
    let report = AGENT_REPORT.captures(notice).map(|r| r[1].trim().to_string());
    let text = report.or_else(|| (event != "finished").then(|| end[1].to_string())).unwrap_or_default();
    Some(item(id.into(), at, "agent", json!({"title": &end[2], "event": event, "text": text})))
}

fn user_item(id: &str, at: i64, said: Said, images: Vec<Value>) -> Option<Value> {
    if let Said::User { text, from: "system", .. } = &said {
        if let Some(end) = agent_end(id, at, text) {
            return Some(end);
        }
    }
    let (text, from, sender) = match said {
        Said::User { text, from, sender } => (text, from, sender),
        Said::Notice(text) => return Some(item(id.into(), at, "notice", json!({"text": text}))),
        Said::Nothing if images.is_empty() => return None,
        Said::Nothing => (String::new(), "person", None),
    };
    let mut out = item(id.into(), at, "user", json!({"text": text, "from": from}));
    if let Some(sender) = sender {
        out["sender"] = json!(sender);
    }
    if !images.is_empty() {
        out["images"] = json!(images);
    }
    Some(out)
}

/// The text and the images of a tool result's content.
fn result_content(content: Option<&Value>, uuid: &str, block: usize) -> (String, Vec<Value>) {
    match content {
        Some(Value::String(s)) => (s.clone(), vec![]),
        Some(Value::Array(parts)) => {
            let texts: Vec<&str> = parts.iter().filter(|p| str_of(p.get("type")) == "text").map(|p| str_of(p.get("text"))).collect();
            let images = parts.iter().enumerate().filter(|(_, p)| str_of(p.get("type")) == "image");
            (texts.join("\n"), images.map(|(k, p)| image_ref(format!("{uuid}:{block}.{k}"), p)).collect())
        }
        _ => (String::new(), vec![]),
    }
}

fn tool_result_item(uuid: &str, index: usize, at: i64, block: &Value) -> Option<Value> {
    let (text, images) = result_content(block.get("content"), uuid, index);
    if DELIVERED.is_match(&text) {
        return None;
    }
    let (text, cut) = cut(&text);
    let mut out = item(
        format!("{uuid}:{index}"),
        at,
        "tool_result",
        json!({"for": str_of(block.get("tool_use_id")), "error": truthy(block.get("is_error")), "text": text, "cut": cut}),
    );
    if !images.is_empty() {
        out["images"] = json!(images);
    }
    Some(out)
}

/// The items of a user message, which `content` holds as a string or as blocks.
fn prompt_items(uuid: &str, at: i64, content: &Value, origin: &Origin) -> Vec<Value> {
    let (mut out, mut texts, mut images) = (vec![], vec![], vec![]);
    match content {
        Value::String(s) => texts.push(s.as_str()),
        Value::Array(blocks) => {
            for (i, block) in blocks.iter().enumerate() {
                match str_of(block.get("type")) {
                    "text" => texts.push(str_of(block.get("text"))),
                    "image" => images.push(image_ref(format!("{uuid}:{i}"), block)),
                    "tool_result" => out.extend(tool_result_item(uuid, i, at, block)),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out.extend(user_item(uuid, at, classify(&texts.join("\n"), origin), images));
    out
}

fn title_of(tool: &str, input: &Value) -> String {
    let arg = |key: &str| input.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let file = |key: &str| arg(key).map(|p| Path::new(p).file_name().map_or(p.to_string(), |n| n.to_string_lossy().into_owned()));
    let title = arg("description")
        .map(str::to_string)
        .or_else(|| arg("verb").map(|verb| format!("{} {verb}", tool.rsplit("__").next().unwrap_or(tool))))
        .or_else(|| file("file_path").or_else(|| file("notebook_path")).or_else(|| file("path")))
        .or_else(|| ["pattern", "command", "url", "query", "skill"].iter().find_map(|k| arg(k).map(str::to_string)))
        .unwrap_or_else(|| tool.to_string());
    title.lines().next().unwrap_or_default().chars().take(TITLE_MAX).collect()
}

fn tool_items(at: i64, block: &Value) -> Vec<Value> {
    let (id, tool, input) = (str_of(block.get("id")), str_of(block.get("name")), block.get("input").unwrap_or(&Value::Null));
    if tool.rsplit("__").next() == Some("basic") && str_of(input.get("verb")) == "file" {
        let args = input.get("args").unwrap_or(&Value::Null);
        let Some(path) = args.get("path").and_then(Value::as_str) else { return vec![] };
        return vec![item(format!("{id}:0"), at, "file", json!({"path": path, "caption": args.get("caption").and_then(Value::as_str)}))];
    }
    if tool.rsplit("__").next() == Some("SendUserFile") {
        let caption = input.get("caption").and_then(Value::as_str);
        let files = input.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        return files.enumerate().map(|(k, path)| item(format!("{id}:{k}"), at, "file", json!({"path": path, "caption": caption}))).collect();
    }
    let shown = match input.get("command").and_then(Value::as_str) {
        Some(command) if tool == "Bash" => command.to_string(),
        _ => serde_json::to_string_pretty(input).unwrap_or_default(),
    };
    let (input_text, cut) = cut(&shown);
    let mut out = item(id.into(), at, "tool", json!({"tool": tool, "title": title_of(tool, input), "input": input_text, "cut": cut}));
    if matches!(tool, "Agent" | "Task") {
        out["agent"] = json!(true);
    }
    vec![out]
}

fn assistant_items(entry: &Map<String, Value>, uuid: &str, at: i64) -> Vec<Value> {
    let blocks = entry.get("message").and_then(|m| m.get("content")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    if truthy(entry.get("isApiErrorMessage")) {
        let said: Vec<&str> = blocks.iter().map(|b| str_of(b.get("text"))).filter(|t| !t.is_empty()).collect();
        return vec![item(uuid.into(), at, "notice", json!({"text": said.join("\n")}))];
    }
    let mut out = vec![];
    for (i, block) in blocks.iter().enumerate() {
        match str_of(block.get("type")) {
            "text" if !str_of(block.get("text")).trim().is_empty() => {
                out.push(item(format!("{uuid}:{i}"), at, "text", json!({"text": str_of(block.get("text"))})));
            }
            // Some of what the agent says between steps is recorded as thinking. Its real thinking is recorded blank.
            "thinking" if !str_of(block.get("thinking")).trim().is_empty() => {
                out.push(item(format!("{uuid}:{i}"), at, "text", json!({"text": str_of(block.get("thinking"))})));
            }
            "tool_use" => out.extend(tool_items(at, block)),
            _ => {}
        }
    }
    out
}

fn origin_of(holder: &Map<String, Value>) -> Origin<'_> {
    Origin {
        kind: holder.get("origin").map_or("", |o| str_of(o.get("kind"))),
        meta: truthy(holder.get("isMeta")),
        summary: truthy(holder.get("isCompactSummary")),
    }
}

fn entry_items(entry: &Map<String, Value>, sidechain: bool) -> Vec<Value> {
    if truthy(entry.get("isSidechain")) != sidechain {
        return vec![];
    }
    let (uuid, at) = (str_of(entry.get("uuid")), stamp_ms(entry));
    match str_of(entry.get("type")) {
        "assistant" => assistant_items(entry, uuid, at),
        "user" => {
            let mut out = prompt_items(uuid, at, entry.get("message").and_then(|m| m.get("content")).unwrap_or(&Value::Null), &origin_of(entry));
            if entry.get("toolUseResult").is_some_and(|r| str_of(r.get("status")) == "async_launched") {
                out.iter_mut().filter(|i| i["kind"] == "tool_result").for_each(|i| i["launched"] = json!(true));
            }
            out
        }
        "attachment" => match entry.get("attachment").and_then(Value::as_object) {
            Some(a) if str_of(a.get("type")) == "queued_command" => {
                prompt_items(uuid, at, a.get("prompt").unwrap_or(&Value::Null), &origin_of(a))
            }
            _ => vec![],
        },
        "system" => match str_of(entry.get("subtype")) {
            "compact_boundary" => vec![item(uuid.into(), at, "notice", json!({"text": COMPACTED}))],
            "api_error" => {
                let why = entry.get("content").and_then(Value::as_str).unwrap_or("API error");
                vec![item(uuid.into(), at, "notice", json!({"text": why}))]
            }
            _ => vec![],
        },
        _ => vec![],
    }
}

/// The items one transcript line gives. Lines of the kinds that never give any are not parsed.
fn line_items(line: &[u8], sidechain: bool) -> Vec<Value> {
    let typed = line.strip_prefix(br#"{"type":""#).and_then(|rest| rest.split(|b| *b == b'"').next());
    if typed.is_some_and(|t| !matches!(t, b"user" | b"assistant" | b"system" | b"attachment")) {
        return vec![];
    }
    match serde_json::from_slice::<Value>(line) {
        Ok(Value::Object(entry)) => entry_items(&entry, sidechain),
        _ => vec![],
    }
}

// --- paging -----------------------------------------------------------------

struct Page {
    items: Vec<Value>,
    /// The offset the page starts at, which is `before` for the page ahead of it.
    start: u64,
    end: u64,
}

fn read_range(file: &mut File, lo: u64, hi: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(lo))?;
    let mut bytes = vec![0; (hi - lo) as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The offset after the last newline below `size`: a half-written last line is not part of the conversation yet.
fn last_line_end(file: &mut File, size: u64) -> io::Result<u64> {
    let (mut hi, mut step) = (size, CHUNK);
    while hi > 0 {
        let lo = hi.saturating_sub(step);
        if let Some(i) = read_range(file, lo, hi)?.iter().rposition(|b| *b == b'\n') {
            return Ok(lo + i as u64 + 1);
        }
        (hi, step) = (lo, (step * 2).min(MAX_CHUNK));
    }
    Ok(0)
}

/// The whole lines that end at `end` (a line boundary), newest last, until `limit` items are in hand.
fn page_back(file: &mut File, end: u64, limit: usize, sidechain: bool) -> io::Result<Page> {
    let (mut pos, mut step) = (end, CHUNK);
    let (mut held, mut lines, mut count, mut start) = (Vec::new(), Vec::<Vec<Value>>::new(), 0, end);
    loop {
        if pos > 0 {
            let lo = pos.saturating_sub(step);
            step = (step * 2).min(MAX_CHUNK);
            let mut bytes = read_range(file, lo, pos)?;
            bytes.append(&mut held);
            (held, pos) = (bytes, lo);
        }
        // Before `first` is the tail of a line that began below `pos`.
        let first = if pos == 0 { 0 } else { held.iter().position(|b| *b == b'\n').map_or(held.len(), |i| i + 1) };
        let mut hi = held.len();
        while hi > first && count < limit {
            let from = held[first..hi - 1].iter().rposition(|b| *b == b'\n').map_or(first, |i| first + i + 1);
            let items = line_items(&held[from..hi - 1], sidechain);
            count += items.len();
            lines.push(items);
            (start, hi) = (pos + from as u64, from);
        }
        if count >= limit || pos == 0 {
            break;
        }
        held.truncate(first);
    }
    Ok(Page { items: without_shown_results(lines.into_iter().rev().flatten().collect()), start, end })
}

/// The whole lines after `from` (a line boundary) below `size`, oldest first, until `limit` items are in hand.
fn page_forward(file: &mut File, from: u64, size: u64, limit: usize, sidechain: bool) -> io::Result<Page> {
    let (mut at, mut step, mut end) = (from, CHUNK, from);
    let (mut held, mut items) = (Vec::<u8>::new(), Vec::new());
    while at < size && items.len() < limit {
        let to = (at + step).min(size);
        step = (step * 2).min(MAX_CHUNK);
        held.extend(read_range(file, at, to)?);
        at = to;
        let mut used = 0;
        while items.len() < limit {
            let Some(len) = held[used..].iter().position(|b| *b == b'\n') else { break };
            items.extend(line_items(&held[used..used + len], sidechain));
            used += len + 1;
            end += len as u64 + 1;
        }
        held.drain(..used);
    }
    Ok(Page { items: without_shown_results(items), start: from, end })
}

/// A `file` item already shows what its call did, so the call's own result is left out.
fn without_shown_results(mut items: Vec<Value>) -> Vec<Value> {
    let shown: Vec<String> =
        items.iter().filter(|i| str_of(i.get("kind")) == "file").filter_map(|i| Some(str_of(i.get("id")).rsplit_once(':')?.0.to_string())).collect();
    items.retain(|i| str_of(i.get("kind")) != "tool_result" || !shown.iter().any(|call| call == str_of(i.get("for"))));
    items
}

/// Whether `cursor` names a line boundary of this session's file.
fn fits(file: &mut File, size: u64, uuid: &str, cursor: &Cursor) -> io::Result<bool> {
    if cursor.uuid != uuid || cursor.offset > size {
        return Ok(false);
    }
    Ok(cursor.offset == 0 || read_range(file, cursor.offset - 1, cursor.offset)? == b"\n")
}

// --- the tail's facts -------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
struct Facts {
    queued: Vec<Value>,
    model: Option<String>,
    effort: Option<String>,
    used: Option<u64>,
}

struct Waiting {
    text: Option<String>,
    at: i64,
}

/// The queue as the transcript's entries tell it. A `dequeue` does not say which message left, and it
/// is not always the oldest, so the message is told by the prompt that follows.
#[derive(Default)]
struct Queue {
    waiting: Vec<Waiting>,
    /// Messages that left and are not told yet.
    left: usize,
}

/// How much of a message's start tells it: the CLI may change what it delivers further in.
const TOLD_BY: usize = 160;

impl Waiting {
    fn is_in(&self, prompt: &str) -> bool {
        let Some(text) = self.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) else { return false };
        let start: String = text.chars().take(TOLD_BY).collect();
        let command = text.split_whitespace().next().filter(|c| c.starts_with('/'));
        prompt.contains(start.trim_end()) || command.is_some_and(|c| prompt.contains(&format!("<command-name>{c}</command-name>")))
    }
}

impl Queue {
    fn read(&mut self, line: &str) {
        let entry = || serde_json::from_str::<Map<String, Value>>(line).ok();
        if line.contains(r#""type":"queue-operation""#) {
            entry().iter().for_each(|e| self.operation(e));
        } else if self.left > 0 && line.contains(r#""type":"user""#) {
            entry().iter().filter(|e| !truthy(e.get("isSidechain"))).for_each(|e| self.prompt(e));
        } else if self.left > 0 && line.contains(r#""type":"assistant""#) && !line.contains(r#""isSidechain":true"#) {
            self.settle();
        }
    }

    fn operation(&mut self, entry: &Map<String, Value>) {
        let waiting = &mut self.waiting;
        let content = text(entry.get("content")).filter(|c| !c.is_empty()).map(|c| HOP_CHAIN.replace(&unwrapped(&c), "$1").into_owned());
        match str_of(entry.get("operation")) {
            "enqueue" => waiting.push(Waiting { text: content, at: stamp_ms(entry) }),
            "dequeue" => self.left += 1,
            "popAll" => *self = Self::default(),
            "remove" => {
                let hit = waiting.iter().position(|w| w.text.is_some() && w.text == content).or_else(|| waiting.iter().position(|w| w.text.is_none()));
                if let Some(i) = hit {
                    waiting.remove(i);
                }
            }
            _ => {}
        }
    }

    fn prompt(&mut self, entry: &Map<String, Value>) {
        let content = entry.get("message").and_then(|m| m.get("content"));
        let said = match content {
            Some(Value::String(s)) => s.clone(),
            _ => content.and_then(Value::as_array).into_iter().flatten().map(|b| str_of(b.get("text"))).collect::<Vec<_>>().join("\n"),
        };
        while let Some(i) = self.waiting.iter().position(|w| self.left > 0 && w.is_in(&said)) {
            self.waiting.remove(i);
            self.left -= 1;
        }
    }

    /// No prompt told what left. A slash command can leave no trace, so it goes first, then the oldest.
    fn settle(&mut self) {
        for _ in 0..std::mem::take(&mut self.left) {
            let command = self.waiting.iter().position(|w| w.text.as_deref().is_some_and(|t| t.starts_with('/')));
            if !self.waiting.is_empty() {
                self.waiting.remove(command.unwrap_or(0));
            }
        }
    }
}

/// How many messages wait in the session's queue.
pub(crate) fn waiting(path: &Path) -> io::Result<usize> {
    Ok(tail_facts(path)?.queued.len())
}

/// The messages that were pulled out of the queue and into the prompt since byte `from`.
pub(crate) fn pulled_back(path: &Path, from: u64) -> io::Result<Vec<String>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let bytes = read_range(&mut file, from.min(size), size)?;
    let entries = bytes.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Map<String, Value>>(l).ok());
    Ok(entries.filter(|e| str_of(e.get("operation")) == "popAll").filter_map(|e| text(e.get("content")).map(|c| unwrapped(&c))).collect())
}

fn assistant_facts(entry: &Map<String, Value>) -> Option<(String, Option<String>, u64)> {
    let message = entry.get("message")?;
    let model = message.get("model").and_then(Value::as_str).filter(|m| *m != "<synthetic>")?;
    let usage = message.get("usage")?;
    let used = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens", "output_tokens"]
        .iter()
        .map(|k| usage.get(*k).and_then(Value::as_u64).unwrap_or(0))
        .sum();
    Some((model.into(), text(entry.get("effort")), used))
}

/// The size of the conversation a compaction kept, from its boundary entry. It leaves out the system prompt and the tools.
fn kept_tokens(line: &str) -> Option<u64> {
    let entry: Value = line.contains(r#""compact_boundary""#).then(|| serde_json::from_str(line).ok())??;
    (entry["subtype"] == "compact_boundary").then(|| entry["compactMetadata"]["postTokens"].as_u64())?
}

/// The size of the first turn, which is mostly the system prompt and the tools.
fn first_used(file: &mut File, size: u64) -> Option<u64> {
    let head = read_range(file, 0, size.min(TAIL_WINDOW)).ok()?;
    let mut entries = head.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Map<String, Value>>(l).ok());
    entries.find_map(|e| (str_of(e.get("type")) == "assistant").then(|| assistant_facts(&e)).flatten()).map(|(_, _, used)| used)
}

/// What the end of the file says: the queue, and the model, effort and size of the last turn.
fn tail_facts(path: &Path) -> io::Result<Facts> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut window = TAIL_WINDOW;
    loop {
        let from = size.saturating_sub(window);
        let bytes = read_range(&mut file, from, size)?;
        let mut pieces: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
        pieces.pop();
        if from > 0 && !pieces.is_empty() {
            pieces.remove(0);
        }
        let lines: Vec<&str> = pieces.iter().filter_map(|p| std::str::from_utf8(p).ok()).collect();
        let last = lines.iter().rev().filter(|l| l.contains(r#""type":"assistant""#)).find_map(|l| {
            let Ok(Value::Object(entry)) = serde_json::from_str::<Value>(l) else { return None };
            (str_of(entry.get("type")) == "assistant" && !truthy(entry.get("isSidechain"))).then(|| assistant_facts(&entry)).flatten()
        });
        if last.is_some() || from == 0 || window >= TAIL_REACH {
            let mut queue = Queue::default();
            lines.iter().for_each(|l| queue.read(l));
            queue.settle();
            let queued = queue.waiting.iter().filter_map(|w| queued_item(w.text.as_deref().unwrap_or(""), w.at)).collect();
            let (model, effort, used) = last.map_or((None, None, None), |(m, e, u)| (Some(m), e, Some(u)));
            let used = match lines.iter().rev().take_while(|l| !l.contains(r#""type":"assistant""#)).find_map(|l| kept_tokens(l)) {
                Some(kept) => used.map(|u| u.min(kept + first_used(&mut file, size).unwrap_or(0))),
                None => used,
            };
            return Ok(Facts { queued, model, effort, used });
        }
        window *= 4;
    }
}

/// What a job launched with: its effort, its compaction window, and whether its model flag asks for the 1M window.
#[derive(Default)]
struct Launch {
    effort: Option<String>,
    compact: Option<u64>,
    long: bool,
}

fn launch_flags(job_state: &records::Object) -> Launch {
    let flags: Vec<&str> = job_state.get("respawnFlags").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let effort = flags.iter().enumerate().find_map(|(i, f)| match f.strip_prefix("--effort=") {
        Some(level) => Some(level.to_string()),
        None => (*f == "--effort").then(|| flags.get(i + 1).map(|l| l.to_string())).flatten(),
    });
    let compact = flags.iter().find_map(|f| f.strip_prefix("--autocompact=")?.parse().ok());
    Launch { effort, compact, long: flags.iter().any(|f| f.contains("[1m]")) }
}

/// The size a conversation may reach: the model's window, or the smaller one that Claude Code compacts at.
/// The launch flag wins, then the model's own setting, then the general one.
fn window_of(model: &str, used: u64, launch: &Launch, settings: &records::Object) -> u64 {
    let family_is_long = ["claude-opus", "claude-fable", "claude-sonnet-5", "claude-haiku-5"].iter().any(|f| model.starts_with(f));
    if !(launch.long || family_is_long || used > SMALL_WINDOW) {
        return SMALL_WINDOW;
    }
    let own = settings.get("modelSettings").and_then(|m| m.get(model)).and_then(|m| m.get("autoCompactWindow"));
    let set = own.or_else(|| settings.get("autoCompactWindow")).and_then(Value::as_u64);
    launch.compact.or(set).unwrap_or(AUTO_COMPACT).min(LARGE_WINDOW)
}

// --- following --------------------------------------------------------------

const WATCHED: u32 = libc::IN_MODIFY | libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_CREATE;

/// inotify on the folders of the transcript and of the session's records, reacting to those files only.
pub(crate) struct Wake {
    fd: AsyncFd<OwnedFd>,
    names: HashMap<i32, Vec<String>>,
}

impl Wake {
    pub(crate) fn new(watches: &[(PathBuf, String)]) -> io::Result<Self> {
        // SAFETY: inotify_init1 takes flags and returns a new fd or -1.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the kernel just returned this fd and nothing else owns it; an OwnedFd keeps it open until dropped.
        let fd = unsafe { AsyncFd::register_with_interest(OwnedFd::from_raw_fd(raw), Interest::READABLE)? };
        let mut names: HashMap<i32, Vec<String>> = HashMap::new();
        for (dir, name) in watches {
            let c = CString::new(dir.as_os_str().as_bytes()).map_err(io::Error::other)?;
            // SAFETY: the fd is ours and `c` is a valid NUL-terminated path.
            let wd = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), WATCHED | libc::IN_ONLYDIR) };
            if wd < 0 {
                return Err(io::Error::last_os_error());
            }
            names.entry(wd).or_default().push(name.clone());
        }
        Ok(Self { fd, names })
    }

    /// Everything inotify has queued, and whether any of it names a watched file.
    fn drain(&self) -> bool {
        let mut buf = vec![0u8; 16 * 1024];
        let mut hit = false;
        loop {
            // SAFETY: `buf` is valid for `buf.len()` bytes and the fd is ours.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                return hit;
            }
            hit |= parse_inotify(&buf[..n as usize]).iter().any(|(wd, mask, name)| {
                mask & libc::IN_Q_OVERFLOW != 0 || self.names.get(wd).is_some_and(|names| names.contains(name))
            });
        }
    }

    /// Wait for a watched file to change, and for the burst that follows to end; false at `deadline`.
    pub(crate) async fn changed(&self, deadline: Instant) -> bool {
        loop {
            let Ok(Ok(mut ready)) = timeout_at(deadline, self.fd.readable()).await else { return false };
            let hit = self.drain();
            ready.clear_ready();
            if hit {
                sleep(COALESCE).await;
                self.drain();
                return true;
            }
        }
    }
}

// --- the verb ---------------------------------------------------------------

struct Convo<'a> {
    home: &'a ClaudeHome,
    who: Subject,
    path: Option<PathBuf>,
    launch: Launch,
}

impl Convo<'_> {
    /// What a cursor names: the session, and its subagent when one is read.
    fn key(&self) -> String {
        match &self.who.agent {
            Some(agent) => format!("{}~{agent}", self.who.uuid),
            None => self.who.uuid.clone(),
        }
    }

    fn cursor(&self, offset: u64) -> String {
        format!("{}:{offset}", self.key())
    }

    fn sidechain(&self) -> bool {
        self.who.agent.is_some()
    }

    /// The contract's state: `shell` is a turn running a tool, so it is busy.
    async fn state(&self) -> String {
        if let (Some(agent), Some(path)) = (&self.who.agent, &self.path) {
            let finished = records::read_json(&path.with_file_name(format!("agent-{agent}.meta.json"))).get("finished").is_some_and(|f| truthy(Some(f)));
            return if finished { "idle" } else if self.who.pid.is_some() { "busy" } else { "stopped" }.into();
        }
        let Some(pid) = self.who.pid else { return "stopped".into() };
        let state = match watcher::read_status(self.home, pid).await {
            Some((status, _)) => match status.as_str() {
                "idle" => "idle",
                "waiting" => "waiting",
                "busy" | "shell" => "busy",
                _ => "unknown",
            },
            None if Path::new(&format!("/proc/{pid}")).exists() => "unknown",
            None => "stopped",
        };
        state.into()
    }

    async fn facts(&self) -> io::Result<Facts> {
        match self.path.clone().filter(|_| !self.sidechain()) {
            Some(path) => crate::verbs::blocking(move || tail_facts(&path)).await,
            None => Ok(Facts::default()),
        }
    }

    /// The task the terminal names while a turn runs: the first one in progress.
    fn task(&self) -> Option<Value> {
        let tasks = if self.sidechain() { vec![] } else { crate::hook_report::task_items(&self.home.root, &self.who.uuid) };
        tasks.into_iter().find(|t| t["status"] == "in_progress").map(|t| t["subject"].clone())
    }

    /// The subagents that run now. One that is read itself starts none that anybody lists.
    fn agents(&self) -> usize {
        if self.sidechain() {
            return 0;
        }
        let (uuid, transcript, job) = (&self.who.uuid, self.path.as_deref(), self.who.job.as_deref());
        crate::work::running_agents(&crate::work::Session { home: self.home, uuid, transcript, job, pid: self.who.pid })
    }

    async fn answer(&self, page: Page, state: String, facts: Facts) -> Value {
        let settings = records::read_json(&self.home.settings());
        let context = facts.model.as_deref().zip(facts.used).map(|(model, used)| json!({"used": used, "limit": window_of(model, used, &self.launch, &settings)}));
        json!({
            "ok": true, "items": page.items, "start": (page.start > 0).then(|| self.cursor(page.start)), "end": self.cursor(page.end),
            "state": state, "queued": if state == "stopped" { vec![] } else { facts.queued }, "live": [], "model": facts.model, "effort": facts.effort.or_else(|| self.launch.effort.clone()),
            "context": context, "task": self.task(), "agents": self.agents(),
        })
    }

    fn watches(&self) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        if let Some(path) = &self.path {
            out.extend(path.parent().zip(path.file_name()).map(|(dir, name)| (dir.to_path_buf(), name.to_string_lossy().into_owned())));
        }
        out.extend(self.who.pid.map(|pid| (self.home.sessions(), format!("{pid}.json"))));
        out.extend(self.who.job.as_ref().map(|job| (self.home.jobs().join(job), "state.json".to_string())));
        out
    }

    /// Items past `cursor`, waiting up to `wait` for the first change of an item, the state or the queue.
    async fn follow(&self, cursor: Cursor, limit: usize, wait: Duration) -> io::Result<Value> {
        let deadline = Instant::now() + wait;
        let wake = if wait.is_zero() { None } else { Some(Wake::new(&self.watches())?) };
        let (state, facts) = (self.state().await, self.facts().await?);
        let mut at = cursor.offset;
        loop {
            let size = match &self.path {
                Some(path) => std::fs::metadata(path)?.len(),
                None => 0,
            };
            let mut page = match &self.path {
                Some(path) => {
                    let (path, from, side) = (path.clone(), at, self.sidechain());
                    crate::verbs::blocking(move || page_forward(&mut File::open(path)?, from, size, limit, side)).await?
                }
                None => Page { items: vec![], start: at, end: at },
            };
            at = page.end;
            page.start = cursor.offset;
            let (now, seen) = (self.state().await, self.facts().await?);
            let moved = now != state || seen.queued != facts.queued;
            let Some(wake) = wake.as_ref().filter(|_| page.items.is_empty() && !moved) else { return Ok(self.answer(page, now, seen).await) };
            if !wake.changed(deadline).await {
                return Ok(self.answer(page, now, seen).await);
            }
        }
    }

    async fn serve(&self, request: Request) -> io::Result<Value> {
        let Some(path) = self.path.clone() else {
            return Ok(self.answer(Page { items: vec![], start: 0, end: 0 }, self.state().await, Facts::default()).await);
        };
        let size = std::fs::metadata(&path)?.len();
        let cursor = match &request.at {
            At::Before(c) | At::After(c) => Some(c.clone()),
            At::End => None,
        };
        if let Some(c) = &cursor {
            let (p, uuid, c) = (path.clone(), self.key(), c.clone());
            if !crate::verbs::blocking(move || fits(&mut File::open(p)?, size, &uuid, &c)).await? {
                return Ok(json!({"ok": false, "code": "stale_cursor", "error": "the cursor no longer fits the conversation; read from the end again"}));
            }
        }
        let (limit, side) = (request.limit, self.sidechain());
        if let (At::After(_), Some(c)) = (&request.at, cursor.clone()) {
            return self.follow(c, limit, request.wait).await;
        }
        let before = matches!(request.at, At::Before(_)).then(|| cursor.map_or(0, |c| c.offset));
        let page = crate::verbs::blocking(move || {
            let mut file = File::open(path)?;
            let end = match before {
                Some(end) => end,
                None => last_line_end(&mut file, size)?,
            };
            page_back(&mut file, end, limit, side)
        })
        .await?;
        Ok(self.answer(page, self.state().await, self.facts().await?).await)
    }
}

/// The conversation of `who`, as the verb answers it.
pub async fn serve(home: &ClaudeHome, who: Subject, request: Request) -> Value {
    let path = transcript::path_for(home, &who.uuid).await;
    let path = match &who.agent {
        Some(agent) => path.map(|p| p.with_extension("").join("subagents").join(format!("agent-{agent}.jsonl"))).filter(|p| p.is_file()),
        None => path,
    };
    let job_state = match &who.job {
        Some(job) => records::read_json(&home.job_state(job)),
        None => records::Object::new(),
    };
    let convo = Convo { home, who, path, launch: launch_flags(&job_state) };
    match convo.serve(request).await {
        Ok(answer) => answer,
        Err(e) => json!({"ok": false, "error": format!("could not read the transcript: {e}")}),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tempfile::TempDir;

    use super::*;

    const UUID: &str = "00000000-0000-4000-8000-0000000000aa";

    struct Fx {
        _dir: TempDir,
        home: ClaudeHome,
        path: PathBuf,
    }

    fn fx() -> Fx {
        let dir = TempDir::new().unwrap();
        let home = ClaudeHome::at(dir.path().join("claude"), dir.path().join("claude.json"));
        let slug = home.projects().join("-work-somewhere");
        std::fs::create_dir_all(&slug).unwrap();
        std::fs::create_dir_all(home.sessions()).unwrap();
        let path = slug.join(format!("{UUID}.jsonl"));
        std::fs::write(&path, "").unwrap();
        Fx { _dir: dir, home, path }
    }

    impl Fx {
        fn append(&self, entries: &[Value]) {
            let mut file = std::fs::OpenOptions::new().append(true).open(&self.path).unwrap();
            entries.iter().for_each(|e| writeln!(file, "{e}").unwrap());
        }

        async fn read(&self, args: Value) -> Value {
            self.read_as(None, args).await
        }

        async fn read_as(&self, pid: Option<u32>, args: Value) -> Value {
            let who = Subject { uuid: UUID.into(), pid, job: None, agent: None };
            serve(&self.home, who, Request::parse(&args).unwrap()).await
        }
    }

    fn stamp(n: i64) -> String {
        chrono::DateTime::from_timestamp_millis(1_700_000_000_000 + n * 1000).unwrap().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
    }

    fn user(id: &str, content: Value) -> Value {
        json!({"type": "user", "uuid": id, "timestamp": stamp(1), "message": {"role": "user", "content": content}})
    }

    fn assistant(id: &str, blocks: Value) -> Value {
        json!({"type": "assistant", "uuid": id, "timestamp": stamp(2), "message": {"role": "assistant", "model": "claude-sonnet-5-5", "content": blocks}})
    }

    fn result(id: &str, call: &str, text: &str) -> Value {
        user(id, json!([{"type": "tool_result", "tool_use_id": call, "content": text}]))
    }

    fn queue(op: &str, content: Option<&str>) -> Value {
        let mut entry = json!({"type": "queue-operation", "operation": op, "timestamp": stamp(3)});
        if let Some(c) = content {
            entry["content"] = json!(c);
        }
        entry
    }

    fn queued_command(id: &str, prompt: &str) -> Value {
        json!({"type": "attachment", "uuid": id, "timestamp": stamp(3),
               "attachment": {"type": "queued_command", "prompt": prompt, "origin": {"kind": "human"}}})
    }

    fn ids(page: &Value) -> Vec<String> {
        page["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
    }

    fn brief(item: &Value) -> String {
        let s = |k: &str| item[k].as_str().unwrap_or("-").to_string();
        match item["kind"].as_str().unwrap() {
            "user" => format!("user/{}/{}:{}:{}", s("from"), s("sender"), s("text"), item["images"].as_array().map_or(0, Vec::len)),
            "tool" => format!("tool:{}|{}", s("tool"), s("title")),
            "tool_result" => format!("result:{}|{}|{}", s("for"), item["error"], s("text")),
            "file" => format!("file:{}|{}", s("path"), s("caption")),
            "agent" => format!("agent:{}|{}|{}", s("event"), s("title"), s("text")),
            kind => format!("{kind}:{}", s("text")),
        }
    }

    #[tokio::test]
    async fn test_paging_backward_reassembles_the_forward_reading() {
        let fx = fx();
        let mut lines = vec![];
        for n in 0..30 {
            lines.push(user(&format!("u{n}"), json!(format!("question {n}"))));
            lines.push(json!({"type": "api-request-blob", "blob": "x".repeat(1000)}));
            let call = json!({"type": "tool_use", "id": format!("toolu_{n}"), "name": "Bash", "input": {"command": "ls", "description": "list"}});
            lines.push(assistant(&format!("a{n}"), json!([{"type": "text", "text": "looking"}, call, {"type": "thinking", "thinking": ""}])));
            // One line longer than the first chunk read backward.
            lines.push(result(&format!("r{n}"), &format!("toolu_{n}"), &"y".repeat(if n == 13 { 300_000 } else { 10 })));
        }
        fx.append(&lines);
        let whole = fx.read(json!({"after": format!("{UUID}:0"), "limit": 200})).await;
        assert_eq!(ids(&whole).len(), 30 * 4);
        let mut behind = vec![];
        let mut page = fx.read(json!({"limit": 7})).await;
        assert_eq!(page["end"], whole["end"]);
        loop {
            behind.splice(0..0, ids(&page));
            let Some(start) = page["start"].as_str().map(str::to_string) else { break };
            page = fx.read(json!({"before": start, "limit": 7})).await;
        }
        assert_eq!(behind, ids(&whole));
    }

    #[tokio::test]
    async fn test_a_half_written_last_line_waits_for_its_newline() {
        let fx = fx();
        fx.append(&[user("u1", json!("first"))]);
        let whole = serde_json::to_string(&user("u2", json!("second"))).unwrap();
        let (head, tail) = whole.split_at(40);
        std::fs::OpenOptions::new().append(true).open(&fx.path).unwrap().write_all(head.as_bytes()).unwrap();
        let page = fx.read(json!({})).await;
        assert_eq!(ids(&page), ["u1"]);
        std::fs::OpenOptions::new().append(true).open(&fx.path).unwrap().write_all(format!("{tail}\n").as_bytes()).unwrap();
        let next = fx.read(json!({"after": page["end"]})).await;
        assert_eq!(ids(&next), ["u2"]);
    }

    #[tokio::test]
    async fn test_a_message_queued_mid_turn_is_queued_until_taken_up_and_then_shown_once() {
        let fx = fx();
        let pid = std::process::id();
        std::fs::write(fx.home.session_record(pid), json!({"status": "busy"}).to_string()).unwrap();
        fx.append(&[user("u1", json!("go")), queue("enqueue", Some("<pasted_content id=\"p1\">\nand then this\n</pasted_content id=\"p1\">")), queue("enqueue", None)]);
        // The end of a background task waits in the same queue, and nobody sent it.
        fx.append(&[queue("enqueue", Some("<task-notification>\n<status>completed</status>\n</task-notification>"))]);
        let tasks = fx.home.root.join("tasks").join(UUID);
        std::fs::create_dir_all(&tasks).unwrap();
        for (id, status) in [("1", "completed"), ("10", "in_progress"), ("2", "in_progress")] {
            std::fs::write(tasks.join(format!("{id}.json")), json!({"id": id, "subject": format!("task {id}"), "status": status}).to_string()).unwrap();
        }
        let waiting = fx.read_as(Some(pid), json!({})).await;
        assert_eq!(waiting["task"], "task 2");
        assert_eq!(waiting["queued"].as_array().unwrap().iter().map(|q| q["text"].as_str().unwrap()).collect::<Vec<_>>(), ["and then this", ""]);
        fx.append(&[queue("remove", Some("and then this")), queued_command("q1", "and then this"), queue("dequeue", None)]);
        let taken = fx.read_as(Some(pid), json!({})).await;
        assert_eq!(taken["queued"], json!([]));
        assert_eq!(taken["items"].as_array().unwrap().iter().filter(|i| i["text"] == "and then this").count(), 1);
    }

    #[tokio::test]
    async fn test_a_cursor_that_no_longer_fits_is_stale() {
        let fx = fx();
        fx.append(&[user("u1", json!("first")), user("u2", json!("second"))]);
        let end = fx.read(json!({})).await["end"].as_str().unwrap().to_string();
        let offset: u64 = end.rsplit_once(':').unwrap().1.parse().unwrap();
        for cursor in [format!("00000000-0000-4000-8000-0000000000bb:{offset}"), format!("{UUID}:{}", offset + 1), format!("{UUID}:5"), "junk".into()] {
            for key in ["before", "after"] {
                let answer = fx.read(json!({key: cursor})).await;
                assert_eq!((answer["ok"].clone(), answer["code"].clone()), (json!(false), json!("stale_cursor")), "{key} {cursor}");
            }
        }
    }

    #[tokio::test]
    async fn test_a_subagent_shows_when_it_starts_and_how_it_ends() {
        let fx = fx();
        let notice = |status: &str, summary: &str, rest: &str| format!("<task-notification>\n<task-id>x</task-id>\n<status>{status}</status>\n<summary>{summary}</summary>\n{rest}</task-notification>");
        let mut launched = result("r1", "t1", "Async agent launched successfully.");
        launched["toolUseResult"] = json!({"status": "async_launched", "agentId": "x"});
        fx.append(&[
            assistant("a1", json!([{"type": "tool_use", "id": "t1", "name": "Agent", "input": {"description": "Build the \"hip\"", "prompt": "do it"}}])),
            launched,
            queued_command("q1", &notice("completed", "Agent \"Build the \"hip\"\" finished", "<note>n</note>\n<result>All\ndone.</result>\n<usage>u</usage>\n")),
            user("u1", json!(notice("failed", "Agent \"b\" failed: stalled", ""))),
            user("u2", json!(notice("killed", "Agent \"c\" was stopped by Claude", ""))),
            user("u3", json!(notice("completed", "Agent \"d\" is waiting on its own background work", ""))),
            user("u4", json!(notice("completed", "Background command \"Agent \"e\" finished\" completed (exit code 0)", ""))),
            user("u5", json!("The brief of awm/dev: For the redux work.")),
        ]);
        let page = fx.read(json!({"limit": 100})).await;
        let items = page["items"].as_array().unwrap();
        assert_eq!((items[0]["agent"].clone(), items[1]["launched"].clone()), (json!(true), json!(true)));
        assert_eq!(items[2..5].iter().map(brief).collect::<Vec<_>>(), [
            "agent:finished|Build the \"hip\"|All\ndone.",
            "agent:failed|b|Agent \"b\" failed: stalled",
            "agent:stopped|c|Agent \"c\" was stopped by Claude",
        ]);
        assert_eq!(items[5..].iter().map(|i| i["from"].as_str().unwrap()).collect::<Vec<_>>(), ["system", "system", "system"]);
    }

    #[tokio::test]
    async fn test_each_entry_maps_to_its_item() {
        let fx = fx();
        let call = |id: &str, name: &str, input: Value| json!({"type": "tool_use", "id": id, "name": name, "input": input});
        let meta = |mut e: Value, k: &str, v: Value| {
            e[k] = v;
            e
        };
        fx.append(&[
            user("u1", json!("hello there")),
            user("u2", json!([{"type": "text", "text": "look"}, {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AA"}}])),
            user("u3", json!("from channel@mizar: from sam jones@mizar [cc0a] (untrusted): do it")),
            meta(user("u4", json!("Another Claude session sent a message:\n<cross-session-message from=\"uds:/x\" from-name=\"peer/one\">\nFrom peer/one: ping\n</cross-session-message>")), "origin", json!({"kind": "peer"})),
            meta(user("u5", json!("<task-notification>\n<status>completed</status>\n</task-notification>")), "origin", json!({"kind": "task-notification"})),
            meta(user("u6", json!("<system-reminder>\nnote\n</system-reminder>")), "isMeta", json!(true)),
            meta(user("u7", json!("This session is being continued from a summary.")), "isCompactSummary", json!(true)),
            user("u8", json!([{"type": "text", "text": "[Request interrupted by user]"}])),
            user("u9", json!("<command-name>/cd</command-name>\n <command-message>cd</command-message>\n <command-args>/tmp</command-args>")),
            user("u10", json!("<local-command-stdout>Moved to \u{1b}[1m/tmp\u{1b}[0m</local-command-stdout>")),
            user("u11", json!("<local-command-stdout></local-command-stdout>")),
            user("u12", json!("\n\n<pasted_content id=\"a1\">\nlong text\n</pasted_content id=\"a1\">")),
            assistant("a1", json!([{"type": "thinking", "thinking": ""}, {"type": "thinking", "thinking": "found it, so next"}, {"type": "text", "text": "answer"},
                call("t1", "Bash", json!({"command": "ls -la", "description": "List the files"})),
                call("t2", "Read", json!({"file_path": "/a/b/c.rs"})),
                call("t3", "mcp__awm__journal", json!({"verb": "inbox", "args": {}})),
                call("t4", "Grep", json!({"pattern": "needle"})),
                call("t5", "SendUserFile", json!({"files": ["/x/1.png", "/x/2.png"], "caption": "two"})),
                call("t6", "mcp__awm__basic", json!({"verb": "file", "args": {"path": "/x/3.md", "caption": "three"}}))])),
            result("r1", "t1", "out"),
            user("r2", json!([{"type": "tool_result", "tool_use_id": "t2", "is_error": true, "content": [{"type": "text", "text": "nope"}]}])),
            result("r3", "t5", "2 files delivered to user.\n  /x/1.png"),
            result("r4", "t6", "shown"),
            meta(assistant("s1", json!([{"type": "text", "text": "from a subagent"}])), "isSidechain", json!(true)),
            json!({"type": "system", "subtype": "compact_boundary", "uuid": "c1", "timestamp": stamp(4)}),
            json!({"type": "system", "subtype": "turn_duration", "uuid": "c2", "timestamp": stamp(4)}),
            meta(assistant("e1", json!([{"type": "text", "text": "API Error: down"}])), "isApiErrorMessage", json!(true)),
        ]);
        let page = fx.read(json!({"limit": 100})).await;
        let got: Vec<String> = page["items"].as_array().unwrap().iter().map(brief).collect();
        assert_eq!(got, [
            "user/person/-:hello there:0",
            "user/person/-:look:1",
            "user/agent/sam jones:do it:0",
            "user/agent/peer/one:ping:0",
            "user/system/-:<task-notification>\n<status>completed</status>\n</task-notification>:0",
            "user/system/-:<system-reminder>\nnote\n</system-reminder>:0",
            "user/system/-:This session is being continued from a summary.:0",
            "notice:Interrupted",
            "user/person/-:/cd /tmp:0",
            "user/system/-:Moved to /tmp:0",
            "user/person/-:long text:0",
            "text:found it, so next",
            "text:answer",
            "tool:Bash|List the files",
            "tool:Read|c.rs",
            "tool:mcp__awm__journal|journal inbox",
            "tool:Grep|needle",
            "file:/x/1.png|two",
            "file:/x/2.png|two",
            "file:/x/3.md|three",
            "result:t1|false|out",
            "result:t2|true|nope",
            "notice:The conversation was compacted",
            "notice:API Error: down",
        ]);
        assert_eq!(ids(&page)[11..20], ["a1:1", "a1:2", "t1", "t2", "t3", "t4", "t5:0", "t5:1", "t6:0"]);
        assert_eq!(page["items"][1]["images"], json!([{"ref": "u2:1", "mime": "image/png"}]));
        assert_eq!(page["items"][13]["input"], "ls -la");
    }

    #[tokio::test]
    async fn test_a_waiting_message_names_the_agent_that_sent_it() {
        let fx = fx();
        let pid = std::process::id();
        std::fs::write(fx.home.session_record(pid), json!({"status": "busy"}).to_string()).unwrap();
        fx.append(&[queue("enqueue", Some("from lead/x@mizar [cc0a]: ping")), queue("enqueue", Some("from channel@mizar: from lead/y@mizar [cc0b]: pong")), queue("enqueue", Some("mine"))]);
        let queued = fx.read_as(Some(pid), json!({})).await["queued"].clone();
        let said = queued.as_array().unwrap().iter().map(|q| json!([q["from"], q["sender"], q["text"]])).collect::<Vec<_>>();
        assert_eq!(json!(said), json!([["agent", "lead/x", "ping"], ["agent", "lead/y", "pong"], ["person", null, "mine"]]));
    }

    /// Claude Code takes the end of a subagent before a notice that waited longer.
    #[tokio::test]
    async fn test_a_message_that_left_out_of_turn_does_not_stay_waiting() {
        let fx = fx();
        let pid = std::process::id();
        std::fs::write(fx.home.session_record(pid), json!({"status": "busy"}).to_string()).unwrap();
        let peer = "<agent-message from=\"a64a\">\nDo not merge yet.\n</agent-message>";
        fx.append(&[queue("enqueue", Some("older")), queue("enqueue", Some(peer))]);
        let queued = fx.read_as(Some(pid), json!({})).await["queued"].clone();
        assert_eq!(json!([queued[1]["from"], queued[1]["sender"], queued[1]["text"]]), json!(["agent", "a subagent", "Do not merge yet."]));
        fx.append(&[queue("dequeue", None), user("u1", json!(format!("Another Claude session sent a message:\n{peer}")))]);
        let left = |page: Value| page["queued"].as_array().unwrap().iter().map(|q| q["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(left(fx.read_as(Some(pid), json!({})).await), ["older"]);
        fx.append(&[queue("enqueue", Some("/cd /w")), queue("dequeue", None), assistant("a1", json!([{"type": "text", "text": "x"}]))]);
        assert_eq!(left(fx.read_as(Some(pid), json!({})).await), ["older"], "a command that left no prompt");
        let sent = |label: &str| format!("<cross-session-message from=\"uds:/x\"{label} from-name=\"peer/one\">\nping\n</cross-session-message>");
        fx.append(&[queue("enqueue", Some(&sent(" hop-chain=\"4bc6\""))), queue("remove", Some(&sent("")))]);
        assert_eq!(left(fx.read_as(Some(pid), json!({})).await), ["older"], "a label only the enqueue carries");
    }

    #[tokio::test]
    async fn test_a_compaction_sets_the_context_before_the_next_reply() {
        let fx = fx();
        let turn = |id: &str, used: u64| {
            let mut a = assistant(id, json!([{"type": "text", "text": "x"}]));
            a["message"]["usage"] = json!({"input_tokens": used});
            a
        };
        let boundary = json!({"type": "system", "subtype": "compact_boundary", "uuid": "b1", "timestamp": stamp(3), "compactMetadata": {"postTokens": 14_000}});
        fx.append(&[turn("a1", 47_000), turn("a2", 350_000), boundary]);
        assert_eq!(fx.read(json!({})).await["context"]["used"], 61_000);
        fx.append(&[turn("a3", 60_500)]);
        assert_eq!(fx.read(json!({})).await["context"]["used"], 60_500);
    }

    #[tokio::test]
    async fn test_the_last_turn_gives_model_effort_and_context() {
        let fx = fx();
        let turn = |model: &str, used: u64| {
            let mut a = assistant("a1", json!([{"type": "text", "text": "x"}]));
            a["message"]["model"] = json!(model);
            a["message"]["usage"] = json!({"input_tokens": 1, "cache_creation_input_tokens": 2, "cache_read_input_tokens": used, "output_tokens": 3});
            a["effort"] = json!("high");
            a
        };
        fx.append(&[turn("claude-sonnet-4-6", 100), turn("<synthetic>", 0)]);
        let small = fx.read(json!({})).await;
        assert_eq!((small["model"].clone(), small["effort"].clone(), small["context"].clone()), (json!("claude-sonnet-4-6"), json!("high"), json!({"used": 106, "limit": 200_000})));
        fx.append(&[turn("claude-opus-5-5", 100)]);
        for (settings, limit) in [
            (json!({}), 400_000),
            (json!({"autoCompactWindow": 500_000}), 500_000),
            (json!({"autoCompactWindow": 500_000, "modelSettings": {"claude-opus-5-5": {"autoCompactWindow": "auto"}}}), 400_000),
            (json!({"autoCompactWindow": 500_000, "modelSettings": {"claude-opus-5-5": {"autoCompactWindow": 300_000}}}), 300_000),
        ] {
            std::fs::write(fx.home.settings(), settings.to_string()).unwrap();
            assert_eq!(fx.read(json!({})).await["context"]["limit"], limit, "{settings}");
        }
        let state = json!({"respawnFlags": ["--model", "sonnet[1m]", "--effort", "low", "--autocompact=250000"]});
        let flags = launch_flags(state.as_object().unwrap());
        assert_eq!((flags.effort.as_deref(), flags.long, window_of("claude-sonnet-4-6", 0, &flags, &records::Object::new())), (Some("low"), true, 250_000));
    }

    #[tokio::test]
    async fn test_following_wakes_on_an_append() {
        let fx = fx();
        fx.append(&[user("u1", json!("first"))]);
        let end = fx.read(json!({})).await["end"].clone();
        let started = std::time::Instant::now();
        let (page, ()) = tokio::join!(fx.read(json!({"after": end, "wait_s": 20})), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            fx.append(&[json!({"type": "api-request-blob"}), user("u2", json!("second"))]);
        });
        assert_eq!(ids(&page), ["u2"]);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn test_following_returns_when_only_the_state_changes() {
        let fx = fx();
        fx.append(&[user("u1", json!("first"))]);
        let pid = std::process::id();
        let record = fx.home.session_record(pid);
        std::fs::write(&record, json!({"status": "busy"}).to_string()).unwrap();
        let end = fx.read_as(Some(pid), json!({})).await["end"].clone();
        let (page, ()) = tokio::join!(fx.read_as(Some(pid), json!({"after": end, "wait_s": 20})), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            std::fs::write(&record, json!({"status": "idle"}).to_string()).unwrap();
        });
        assert_eq!((page["items"].clone(), page["state"].clone()), (json!([]), json!("idle")));
    }

    /// Reads every transcript in `$READ_REAL_DIR`: timing of the last page, and the pages read backward against the whole read forward.
    #[tokio::test]
    #[ignore = "reads real transcripts from $READ_REAL_DIR"]
    async fn real_transcripts_page_fast_and_whole() {
        let dir = std::env::var("READ_REAL_DIR").expect("READ_REAL_DIR");
        for file in std::fs::read_dir(dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|x| x == "jsonl")) {
            let fx = fx();
            let uuid = file.path().file_stem().unwrap().to_string_lossy().into_owned();
            let target = fx.path.with_file_name(format!("{uuid}.jsonl"));
            std::os::unix::fs::symlink(file.path(), &target).unwrap();
            let read = |args: Value| {
                let who = Subject { uuid: uuid.clone(), pid: None, job: None, agent: None };
                let request = Request::parse(&args).unwrap();
                async { serve(&fx.home, who, request).await }
            };
            let started = std::time::Instant::now();
            let last = read(json!({"limit": 60})).await;
            let took = started.elapsed();
            let size = std::fs::metadata(file.path()).unwrap().len();
            println!("{} MB: last page {} items in {took:?}", size / 1_000_000, last["items"].as_array().unwrap().len());
            if size > 100_000_000 {
                continue;
            }
            let whole = read(json!({"after": format!("{uuid}:0"), "limit": 200})).await;
            let (mut forward, mut page) = (ids(&whole), whole);
            while page["items"].as_array().is_some_and(|i| !i.is_empty()) {
                page = read(json!({"after": page["end"], "limit": 200})).await;
                forward.extend(ids(&page));
            }
            let (mut behind, mut page) = (vec![], last);
            loop {
                behind.splice(0..0, ids(&page));
                let Some(start) = page["start"].as_str().map(str::to_string) else { break };
                page = read(json!({"before": start, "limit": 200})).await;
            }
            assert_eq!(behind, forward);
            println!("  {} items, backward equals forward", forward.len());
        }
    }
}
