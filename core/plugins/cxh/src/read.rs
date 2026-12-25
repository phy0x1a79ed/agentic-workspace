//! The `read` verb: pages one session's conversation out of its rollout, from the end, and follows it.
//!
//! A rollout is an append-only jsonl, so nothing here reads it whole. A page is found by reading
//! chunks backward from a line boundary, and a cursor is that boundary plus the thread id. One line
//! can give two items (a tool and its result), so a page always holds whole lines and may exceed the
//! limit slightly.
//!
//! The rollout holds most things twice: a `response_item` as the model saw it, and an `item_completed`
//! event as the app-server shows it. Messages, commands, MCP calls and searches come from the events.
//! The one `response_item` read is the model's question to the person, which has no event.
//! The text an item is still being written with comes from the server's deltas ([`crate::threads`]).

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use awm_harness::contract::args::{int_lenient, text as arg_text};
use awm_plugin_sdk::privacy;
use regex::Regex;
use serde_json::{json, Map, Value};
use tokio::io::unix::AsyncFd;
use tokio::io::Interest;
use tokio::sync::watch;
use tokio::time::{sleep, sleep_until, Instant};

use crate::app::{text, App, Done, Fail, Who};
use crate::store::Record;

const DEFAULT_LIMIT: i64 = 60;
const MAX_LIMIT: i64 = 200;
const MAX_WAIT_S: i64 = 25;
const CHUNK: u64 = 256 * 1024;
const MAX_CHUNK: u64 = 16 * 1024 * 1024;
/// How much of the file's end the last token count is read from, and how far back it is searched for.
const TAIL_WINDOW: u64 = 1024 * 1024;
const TAIL_REACH: u64 = 16 * 1024 * 1024;
/// A change is answered this long after it, so a stream of deltas makes at most five answers a second.
const COALESCE: Duration = Duration::from_millis(200);
const CUT_AT: usize = 4000;
const TITLE_MAX: usize = 120;
const COMPACTED: &str = "The conversation was compacted";

/// Who a line is from. A peer's line comes through channel, which names the peer after itself.
static SENDER_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:from channel@[A-Za-z0-9_.-]+(?: \([a-z]+\))?: )?from ([^\n@]+)@[A-Za-z0-9_.-]+(?: \[[^\]]*\])?(?: \([a-z]+\))?: ").expect("valid regex"));
/// The brief that awm types into a session that moved to another scope.
static BRIEF_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\AThe brief of [^\s/]+/[^\s:]+: ").expect("valid regex"));
static TASK_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\AYour task, from the session (\S+)(?: \([^)]*\))?:\n\n").expect("valid regex"));
/// Text the harness or a hook wrapped, which no person typed.
const ENVELOPES: [&str; 3] = ["<system-reminder>", "<task-notification>", "<subagent_notification>"];

// --- the request ------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Cursor {
    thread: String,
    offset: u64,
}

impl Cursor {
    /// A cursor that is not one of ours parses to one that fits no file.
    fn parse(text: &str) -> Self {
        match text.rsplit_once(':').and_then(|(thread, offset)| Some((thread, offset.parse().ok()?))) {
            Some((thread, offset)) => Self { thread: thread.into(), offset },
            None => Self { thread: String::new(), offset: 0 },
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
struct Request {
    limit: usize,
    wait: Duration,
    at: At,
}

impl Request {
    /// The request `args` make, or why they make none.
    fn parse(args: &Value) -> Result<Self, String> {
        let limit = int_lenient(args.get("limit"), DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
        let wait = Duration::from_secs(int_lenient(args.get("wait_s"), 0).clamp(0, MAX_WAIT_S) as u64);
        let cursor = |key| arg_text(args.get(key)).filter(|c| !c.is_empty()).map(|c| Cursor::parse(&c));
        let at = match (cursor("before"), cursor("after")) {
            (Some(_), Some(_)) => return Err("`before` and `after` exclude each other".into()),
            (Some(c), None) => At::Before(c),
            (None, Some(c)) => At::After(c),
            (None, None) => At::End,
        };
        Ok(Self { limit, wait, at })
    }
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

fn str_of(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or_default()
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

fn first_line(text: &str) -> String {
    text.trim().lines().next().unwrap_or_default().chars().take(TITLE_MAX).collect()
}

fn stamp_ms(entry: &Map<String, Value>) -> i64 {
    chrono::DateTime::parse_from_rfc3339(str_of(entry.get("timestamp"))).map_or(0, |t| t.timestamp_millis())
}

/// A tool call and, when it has one, its result.
struct Call<'a> {
    id: &'a str,
    tool: String,
    title: String,
    input: String,
    started: i64,
    /// Whether the call failed, and what it printed.
    result: Option<(bool, String)>,
    ended: i64,
}

impl Call<'_> {
    fn items(self) -> Vec<Value> {
        let (input, input_cut) = cut(&self.input);
        let mut out = vec![item(self.id.into(), self.started, "tool", json!({"tool": self.tool, "title": self.title, "input": input, "cut": input_cut}))];
        if let Some((error, said)) = self.result {
            let (said, said_cut) = cut(&said);
            out.push(item(format!("{}:result", self.id), self.ended, "tool_result", json!({"for": self.id, "error": error, "text": said, "cut": said_cut})));
        }
        out
    }
}

enum Said {
    User { text: String, from: &'static str, sender: Option<String> },
    Nothing,
}

fn agent(sender: &str, text: &str) -> Said {
    Said::User { text: text.into(), from: "agent", sender: Some(sender.into()) }
}

fn classify(raw: &str) -> Said {
    let body = raw.trim();
    if body.is_empty() {
        return Said::Nothing;
    }
    if ENVELOPES.iter().any(|e| body.starts_with(e)) || BRIEF_LINE.is_match(body) {
        return Said::User { text: body.into(), from: "system", sender: None };
    }
    let (header, body) = match TASK_HEADER.captures(body) {
        Some(h) => (Some(h[1].to_string()), &body[h[0].len()..]),
        None => (None, body),
    };
    match (SENDER_LINE.captures(body), header) {
        (Some(line), _) => agent(&line[1], &body[line[0].len()..]),
        (None, Some(session)) => agent(&session, body),
        (None, None) => Said::User { text: body.into(), from: "person", sender: None },
    }
}

/// A waiting message and who sent it; None for the harness's own.
fn queued_item(raw: &str, at: i64) -> Option<Value> {
    match classify(raw) {
        Said::User { from: "system", .. } => None,
        Said::User { text, from: "agent", sender } => Some(json!({"text": text, "at": at, "from": "agent", "sender": sender})),
        _ => Some(json!({"text": raw, "at": at, "from": "person"})),
    }
}

/// Whether a person wrote `raw`, and no agent or harness.
pub fn from_person(raw: &str) -> bool {
    matches!(classify(raw), Said::User { from: "person", .. })
}

fn image_mime(reference: &str) -> String {
    let ext = reference.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    match (reference.strip_prefix("data:").and_then(|d| d.split([';', ',']).next()), ext.as_str()) {
        (Some(mime), _) => mime.into(),
        (None, "png") => "image/png".into(),
        (None, "jpg" | "jpeg") => "image/jpeg".into(),
        (None, "gif") => "image/gif".into(),
        (None, "webp") => "image/webp".into(),
        _ => "application/octet-stream".into(),
    }
}

fn user_items(id: &str, at: i64, content: &Value) -> Vec<Value> {
    let (mut texts, mut images) = (vec![], vec![]);
    for (k, part) in content.as_array().into_iter().flatten().enumerate() {
        match str_of(part.get("type")) {
            "text" => texts.push(str_of(part.get("text"))),
            "image" => images.push(json!({"ref": format!("{id}:{k}"), "mime": image_mime(str_of(part.get("url")))})),
            "local_image" => images.push(json!({"ref": str_of(part.get("path")), "mime": image_mime(str_of(part.get("path")))})),
            _ => {}
        }
    }
    let (text, from, sender) = match classify(&texts.join("\n")) {
        Said::User { text, from, sender } => (text, from, sender),
        Said::Nothing if images.is_empty() => return vec![],
        Said::Nothing => (String::new(), "person", None),
    };
    let mut out = item(id.into(), at, "user", json!({"text": text, "from": from}));
    if let Some(sender) = sender {
        out["sender"] = json!(sender);
    }
    if !images.is_empty() {
        out["images"] = json!(images);
    }
    vec![out]
}

fn command_text(command: &Value) -> String {
    match command {
        Value::String(s) => s.clone(),
        Value::Array(words) => {
            let words: Vec<&str> = words.iter().filter_map(Value::as_str).collect();
            match words.as_slice() {
                [_, flag, script] if flag.ends_with('c') && flag.starts_with('-') => (*script).to_string(),
                _ => words.join(" "),
            }
        }
        _ => String::new(),
    }
}

fn mcp_text(result: &Value) -> String {
    let parts = result.get("content").and_then(Value::as_array).into_iter().flatten();
    parts.filter(|p| str_of(p.get("type")) == "text").map(|p| str_of(p.get("text"))).collect::<Vec<_>>().join("\n")
}

fn paths_of(changes: &Value) -> Vec<String> {
    let names: Vec<&str> = match changes {
        Value::Object(map) => map.keys().map(String::as_str).collect(),
        Value::Array(list) => list.iter().filter_map(|c| c.get("path").and_then(Value::as_str)).collect(),
        _ => vec![],
    };
    names.iter().map(|p| Path::new(p).file_name().map_or(p.to_string(), |n| n.to_string_lossy().into_owned())).collect()
}

/// A typed item that carries no result of its own: its fields are the input.
fn plain_call<'a>(id: &'a str, tool: String, title: String, it: &Map<String, Value>, at: (i64, i64)) -> Call<'a> {
    let mut rest = it.clone();
    for key in ["type", "id", "started_at_ms", "completed_at_ms"] {
        rest.remove(key);
    }
    let failed = str_of(it.get("status")) == "failed";
    Call { id, tool, title, input: pretty(&Value::Object(rest)), started: at.0, result: failed.then(|| (true, "failed".into())), ended: at.1 }
}

/// What became of a subagent, from the kind of its activity. Codex gives no report with it.
fn agent_event(kind: &str) -> Option<&'static str> {
    match kind {
        "started" => Some("started"),
        "completed" => Some("finished"),
        "failed" | "errored" => Some("failed"),
        "interrupted" => Some("stopped"),
        _ => None,
    }
}

/// The items one `item_completed` event gives.
fn event_items(it: &Map<String, Value>, line_at: i64) -> Vec<Value> {
    let id = str_of(it.get("id"));
    let at = (it.get("started_at_ms").and_then(Value::as_i64).unwrap_or(line_at), it.get("completed_at_ms").and_then(Value::as_i64).unwrap_or(line_at));
    let said = |text: &str| if text.trim().is_empty() { vec![] } else { vec![item(id.into(), line_at, "text", json!({"text": text}))] };
    match str_of(it.get("type")) {
        "UserMessage" => user_items(id, line_at, it.get("content").unwrap_or(&Value::Null)),
        "AgentMessage" => {
            let parts = it.get("content").and_then(Value::as_array).into_iter().flatten();
            said(&parts.map(|p| str_of(p.get("text"))).collect::<Vec<_>>().join(""))
        }
        "Plan" => said(str_of(it.get("text"))),
        "ContextCompaction" => vec![item(id.into(), line_at, "notice", json!({"text": COMPACTED}))],
        "Reasoning" | "HookPrompt" | "EnteredReviewMode" | "ExitedReviewMode" | "FunctionCallOutput" => vec![],
        "CommandExecution" => {
            let command = command_text(it.get("command").unwrap_or(&Value::Null));
            let failed = str_of(it.get("status")) == "failed" || it.get("exit_code").and_then(Value::as_i64).is_some_and(|c| c != 0);
            let result = Some((failed, str_of(it.get("aggregated_output")).to_string()));
            Call { id, tool: "shell".into(), title: first_line(&command), input: command, started: at.0, result, ended: at.1 }.items()
        }
        "McpToolCall" => {
            let (tool, args) = (str_of(it.get("tool")), it.get("arguments").unwrap_or(&Value::Null));
            let title = match args.get("verb").and_then(Value::as_str) {
                Some(verb) => format!("{tool} {verb}"),
                None => tool.to_string(),
            };
            let failure = it.get("error").filter(|e| !e.is_null()).map(|e| e.get("message").and_then(Value::as_str).map_or_else(|| e.to_string(), str::to_string));
            let result = it.get("result").filter(|r| !r.is_null());
            let error = failure.is_some() || result.is_some_and(|r| r.get("isError") == Some(&json!(true)));
            let said = failure.unwrap_or_else(|| result.map(mcp_text).unwrap_or_default());
            if let (true, Some(path)) = (str_of(it.get("server")) == "awm" && tool == "basic" && args.get("verb") == Some(&json!("file")), args.get("path").and_then(Value::as_str)) {
                return vec![item(id.into(), at.0, "file", json!({"path": path, "caption": args.get("caption").and_then(Value::as_str).unwrap_or_default()}))];
            }
            let tool = format!("mcp__{}__{tool}", str_of(it.get("server")));
            Call { id, tool, title, input: pretty(args), started: at.0, result: Some((error, said)), ended: at.1 }.items()
        }
        "Extension" if str_of(it.get("kind")) == "web.search" => {
            let queries: Vec<&str> = it.get("action").and_then(|a| a.get("queries")).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
            let query = if str_of(it.get("query")).is_empty() { queries.join("\n") } else { str_of(it.get("query")).to_string() };
            let results = it.get("results").and_then(Value::as_array).into_iter().flatten();
            let said: Vec<String> = results.map(|r| format!("{} {}", str_of(r.get("title")), str_of(r.get("url"))).trim().to_string()).collect();
            Call { id, tool: "web_search".into(), title: first_line(&query), input: query, started: at.0, result: Some((false, said.join("\n"))), ended: at.1 }.items()
        }
        "Extension" => plain_call(id, str_of(it.get("kind")).into(), str_of(it.get("kind")).into(), it, at).items(),
        "ImageView" => {
            let path = str_of(it.get("path"));
            let path = path.strip_prefix("file://").and_then(|p| urlencoding::decode(p).ok()).unwrap_or(path.into());
            vec![item(id.into(), at.0, "file", json!({"path": path, "caption": ""}))]
        }
        "FileChange" => {
            let names = paths_of(it.get("changes").unwrap_or(&Value::Null)).join(", ");
            let title = if names.is_empty() { "apply_patch".into() } else { first_line(&names) };
            plain_call(id, "apply_patch".into(), title, it, at).items()
        }
        other => match (other, agent_event(str_of(it.get("kind")))) {
            ("SubAgentActivity", Some(event)) => {
                let title = str_of(it.get("agent_path")).rsplit('/').next().unwrap_or_default();
                vec![item(format!("{id}:{event}"), at.0, "agent", json!({"title": title, "event": event, "text": ""}))]
            }
            _ => plain_call(id, other.into(), other.into(), it, at).items(),
        },
    }
}

/// The model's question to the person, which the rollout holds only as the call.
fn question_items(payload: &Map<String, Value>, at: i64) -> Vec<Value> {
    let args: Value = serde_json::from_str(str_of(payload.get("arguments"))).unwrap_or(Value::Null);
    let title = args.pointer("/questions/0/question").and_then(Value::as_str).unwrap_or("request_user_input");
    let id = str_of(payload.get("call_id"));
    Call { id, tool: "request_user_input".into(), title: first_line(title), input: pretty(&args), started: at, result: None, ended: at }.items()
}

/// The person's answers to a question, as the rollout retained them.
fn answer_items(payload: &Map<String, Value>, at: i64) -> Vec<Value> {
    let call = str_of(payload.get("call_id"));
    let rows = payload.get("questions").and_then(Value::as_array).into_iter().flatten();
    let said: Vec<String> = rows.map(|q| format!("{}\n{}", str_of(q.get("question")), str_of(q.get("answer")))).collect();
    let (said, was_cut) = cut(&said.join("\n\n"));
    vec![item(format!("{call}:result"), at, "tool_result", json!({"for": call, "error": false, "text": said, "cut": was_cut}))]
}

fn entry_items(entry: &Map<String, Value>) -> Vec<Value> {
    let (payload, at) = (entry.get("payload").and_then(Value::as_object), stamp_ms(entry));
    let Some(payload) = payload else { return vec![] };
    match (str_of(entry.get("type")), str_of(payload.get("type"))) {
        ("event_msg", "item_completed") => payload.get("item").and_then(Value::as_object).map(|it| event_items(it, at)).unwrap_or_default(),
        ("event_msg", "turn_aborted") => {
            let said = match str_of(payload.get("reason")) {
                "interrupted" | "" => "Interrupted".to_string(),
                other => format!("The turn ended: {other}"),
            };
            vec![item(format!("aborted:{}", str_of(payload.get("turn_id"))), at, "notice", json!({"text": said}))]
        }
        ("event_msg", "error") => vec![item(format!("error:{}", entry.get("ordinal").and_then(Value::as_u64).unwrap_or(0)), at, "notice", json!({"text": str_of(payload.get("message"))}))],
        ("response_item", "function_call") if str_of(payload.get("name")) == "request_user_input" => question_items(payload, at),
        ("retained_context", "verified_answer") => answer_items(payload, at),
        _ => vec![],
    }
}

/// The items one rollout line gives. Lines of the kinds that never give any are not parsed.
fn line_items(line: &[u8]) -> Vec<Value> {
    let head = &line[..line.len().min(200)];
    let key: &[u8] = br#""type":""#;
    let typed = head.windows(key.len()).position(|w| w == key).and_then(|i| head[i + key.len()..].split(|b| *b == b'"').next());
    if typed.is_some_and(|t| !matches!(t, b"event_msg" | b"response_item" | b"retained_context")) {
        return vec![];
    }
    match serde_json::from_slice::<Value>(line) {
        Ok(Value::Object(entry)) => entry_items(&entry),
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
fn page_back(file: &mut File, end: u64, limit: usize) -> io::Result<Page> {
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
            let items = line_items(&held[from..hi - 1]);
            count += items.len();
            lines.push(items);
            (start, hi) = (pos + from as u64, from);
        }
        if count >= limit || pos == 0 {
            break;
        }
        held.truncate(first);
    }
    Ok(Page { items: lines.into_iter().rev().flatten().collect(), start, end })
}

/// The whole lines after `from` (a line boundary) below `size`, oldest first, until `limit` items are in hand.
fn page_forward(file: &mut File, from: u64, size: u64, limit: usize) -> io::Result<Page> {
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
            items.extend(line_items(&held[used..used + len]));
            used += len + 1;
            end += len as u64 + 1;
        }
        held.drain(..used);
    }
    Ok(Page { items, start: from, end })
}

/// Whether `cursor` names a line boundary of this thread's file.
fn fits(file: &mut File, size: u64, thread: &str, cursor: &Cursor) -> io::Result<bool> {
    if cursor.thread != thread || cursor.offset > size {
        return Ok(false);
    }
    Ok(cursor.offset == 0 || read_range(file, cursor.offset - 1, cursor.offset)? == b"\n")
}

/// The tokens the last request held and the model's window, from the last token count in the file.
fn tail_context(path: &Path) -> io::Result<Option<Value>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut window = TAIL_WINDOW;
    loop {
        let from = size.saturating_sub(window);
        let bytes = read_range(&mut file, from, size)?;
        let mut lines: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
        lines.pop();
        if from > 0 && !lines.is_empty() {
            lines.remove(0);
        }
        let known = lines.iter().rev().filter(|l| l.windows(13).any(|w| w == b"\"token_count\"")).find_map(|l| {
            let entry: Value = serde_json::from_slice(l).ok()?;
            let info = entry.pointer("/payload/info").filter(|i| !i.is_null())?;
            Some(json!({"used": info.pointer("/last_token_usage/total_tokens")?, "limit": info.get("model_context_window")?}))
        });
        if known.is_some() || from == 0 || window >= TAIL_REACH {
            return Ok(known);
        }
        window *= 4;
    }
}

// --- following --------------------------------------------------------------

/// inotify on the rollout file.
struct Wake {
    fd: AsyncFd<OwnedFd>,
}

impl Wake {
    fn on(path: &Path) -> io::Result<Self> {
        // SAFETY: inotify_init1 takes flags and returns a new fd or -1.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the kernel just returned this fd and nothing else owns it; an OwnedFd keeps it open until dropped.
        let fd = unsafe { AsyncFd::register_with_interest(OwnedFd::from_raw_fd(raw), Interest::READABLE)? };
        let c = CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;
        // SAFETY: the fd is ours and `c` is a valid NUL-terminated path.
        if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), libc::IN_MODIFY | libc::IN_CLOSE_WRITE) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { fd })
    }

    fn drain(&self) {
        let mut buf = [0u8; 4096];
        // SAFETY: `buf` is valid for `buf.len()` bytes and the fd is ours.
        while unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
    }

    async fn written(&self) {
        match self.fd.readable().await {
            Ok(mut ready) => ready.clear_ready(),
            Err(_) => std::future::pending().await,
        }
    }
}

/// What can end a wait: the file growing, and news of the thread from the server.
struct Watch {
    file: Option<Wake>,
    news: watch::Receiver<u64>,
}

impl Watch {
    /// Wait for a change and for the burst that follows to end; false at `deadline`.
    async fn changed(&mut self, deadline: Instant) -> bool {
        let wake = &self.file;
        let file = async {
            match wake {
                Some(wake) => wake.written().await,
                None => std::future::pending().await,
            }
        };
        let woke = tokio::select! {
            () = file => true,
            news = self.news.changed() => news.is_ok(),
            () = sleep_until(deadline) => false,
        };
        if woke {
            sleep(COALESCE).await;
            if let Some(wake) = &self.file {
                wake.drain();
            }
            self.news.borrow_and_update();
        }
        woke
    }
}

// --- the verb ---------------------------------------------------------------

/// What a change of state, queue or live text shows in an answer.
#[derive(Debug, PartialEq)]
struct Snap {
    state: &'static str,
    queued: Vec<Value>,
    live: Vec<Value>,
    task: Option<String>,
}

struct Convo<'a> {
    app: &'a App,
    rec: Record,
    path: Option<PathBuf>,
}

impl Convo<'_> {
    fn cursor(&self, offset: u64) -> String {
        format!("{}:{offset}", self.rec.thread)
    }

    fn snap(&self) -> Snap {
        let (state, live) = (self.app.state_of(&self.rec), self.app.live(&self.rec));
        let queued = live.queued.iter().filter_map(|q| queued_item(&q.text, q.at)).collect();
        let task = live.todos.iter().find(|(_, state)| *state == "in_progress").map(|(step, _)| step.clone());
        let live = live.drafts.iter().map(|d| json!({"id": d.id, "kind": "text", "text": d.text})).collect();
        Snap { state, queued: if matches!(state, "busy" | "waiting") { queued } else { vec![] }, live, task }
    }

    async fn context(&self) -> io::Result<Option<Value>> {
        match self.path.clone() {
            Some(path) => tokio::task::spawn_blocking(move || tail_context(&path)).await.map_err(io::Error::other)?,
            None => Ok(None),
        }
    }

    async fn answer(&self, page: Page, snap: Snap) -> io::Result<Value> {
        Ok(json!({
            "ok": true, "items": page.items, "start": (page.start > 0).then(|| self.cursor(page.start)), "end": self.cursor(page.end),
            "state": snap.state, "queued": snap.queued, "live": snap.live, "model": self.rec.model, "effort": self.rec.effort,
            "context": self.context().await?, "task": snap.task, "agents": self.app.agents(&self.rec).await,
        }))
    }

    async fn forward(&self, from: u64, limit: usize) -> io::Result<Page> {
        let Some(path) = self.path.clone() else { return Ok(Page { items: vec![], start: from, end: from }) };
        tokio::task::spawn_blocking(move || {
            let mut file = File::open(&path)?;
            let size = file.metadata()?.len();
            page_forward(&mut file, from, size, limit)
        })
        .await
        .map_err(io::Error::other)?
    }

    /// Items past `cursor`, waiting up to `wait` for the first change of an item, the state, the queue or the live text.
    async fn follow(&self, cursor: Cursor, limit: usize, wait: Duration) -> io::Result<Value> {
        let deadline = Instant::now() + wait;
        let mut waiting = match wait.is_zero() {
            true => None,
            false => Some(Watch { file: self.path.as_deref().map(Wake::on).transpose()?, news: self.app.server.tracker.news() }),
        };
        let before = self.snap();
        let mut at = cursor.offset;
        loop {
            let mut page = self.forward(at, limit).await?;
            at = page.end;
            page.start = cursor.offset;
            let now = self.snap();
            let Some(waiting) = waiting.as_mut().filter(|_| page.items.is_empty() && now == before) else { return self.answer(page, now).await };
            if !waiting.changed(deadline).await {
                return self.answer(page, now).await;
            }
        }
    }

    async fn serve(&self, request: Request) -> io::Result<Value> {
        let Some(path) = self.path.clone() else { return self.answer(Page { items: vec![], start: 0, end: 0 }, self.snap()).await };
        let size = std::fs::metadata(&path)?.len();
        let cursor = match &request.at {
            At::Before(c) | At::After(c) => Some(c.clone()),
            At::End => None,
        };
        if let Some(c) = &cursor {
            let (path, thread, c) = (path.clone(), self.rec.thread.clone(), c.clone());
            if !tokio::task::spawn_blocking(move || fits(&mut File::open(path)?, size, &thread, &c)).await.map_err(io::Error::other)?? {
                return Ok(json!({"ok": false, "code": "stale_cursor", "error": "the cursor no longer fits the conversation; read from the end again"}));
            }
        }
        let limit = request.limit;
        if let (At::After(_), Some(c)) = (&request.at, cursor.clone()) {
            return self.follow(c, limit, request.wait).await;
        }
        let before = matches!(request.at, At::Before(_)).then(|| cursor.map_or(0, |c| c.offset));
        let page = tokio::task::spawn_blocking(move || {
            let mut file = File::open(path)?;
            let end = match before {
                Some(end) => end,
                None => last_line_end(&mut file, size)?,
            };
            page_back(&mut file, end, limit)
        })
        .await
        .map_err(io::Error::other)??;
        self.answer(page, self.snap()).await
    }
}

impl App {
    /// The rollout of `rec`: where Codex wrote it, or where it moved it when the thread was archived.
    fn rollout_of(&self, rec: &Record) -> Option<PathBuf> {
        let named = rec.rollout.as_ref().map(PathBuf::from).filter(|p| p.is_file());
        named.or_else(|| {
            let archived = std::fs::read_dir(self.paths.home_dir().join("archived_sessions")).ok()?;
            let tail = format!("-{}.jsonl", rec.thread);
            archived.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&tail)))
        })
    }

    /// Whether a mark covers the session: the folder it runs in, or any folder its rollout ran in.
    fn private(&self, rec: &Record, rollout: Option<&Path>) -> bool {
        privacy::visible_rows(vec![self.row(rec)], true).is_empty() || rollout.is_some_and(privacy::transcript_entered)
    }

    /// The session `args` name and its rollout, or the refusal that hides a private one from another node.
    pub fn visible(&self, args: &Value, who: &Who) -> Done<(Record, Option<PathBuf>)> {
        let Some(sid) = text(args, "session_id") else { return Err(Fail::refused("this verb needs a session_id")) };
        let hidden = || Fail::refused("no such session here for another node");
        let rec = match (self.target(&json!({"session_id": sid}), who), who.remote) {
            (Ok(rec), _) => rec,
            (Err(_), true) => return Err(hidden()),
            (Err(e), false) => return Err(e),
        };
        let path = self.rollout_of(&rec);
        if who.remote && self.private(&rec, path.as_deref()) {
            return Err(hidden());
        }
        Ok((rec, path))
    }

    /// One session's conversation, or with `agent` one of its subagents', as `read` answers it.
    pub async fn read(&self, args: &Value, who: &Who) -> Done {
        let request = Request::parse(args).map_err(Fail::refused)?;
        let (mut rec, mut path) = self.visible(args, who)?;
        if let Some(agent) = text(args, "agent") {
            let child = self.child(&rec, agent).await?;
            path = child["path"].as_str().map(PathBuf::from);
            if who.remote && self.private(&rec, path.as_deref()) {
                return Err(Fail::refused("no such session here for another node"));
            }
            rec = Record { thread: agent.to_string(), rollout: path.as_ref().map(|p| p.display().to_string()), ..rec };
        }
        let convo = Convo { app: self, rec, path };
        match convo.serve(request).await {
            Ok(answer) => Ok(answer),
            Err(e) => Err(Fail::refused(format!("could not read the rollout: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::Arc;

    use tempfile::TempDir;

    use super::*;
    use crate::rpc::Notice;
    use crate::store::tests::{record, R9, THREAD};
    use crate::threads::{Queued, Status};

    struct Fx {
        dir: TempDir,
        app: Arc<App>,
        path: PathBuf,
    }

    fn fx() -> Fx {
        let dir = TempDir::new().unwrap();
        let paths = crate::paths::Paths::under(dir.path());
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        let hub = awm_plugin_sdk::Hub::new(dir.path(), "test", "cxh", dir.path().join("cxh.key"));
        let (app, _effects, _events) = App::new(paths, hub).unwrap();
        let path = dir.path().join(format!("rollout-2026-01-01T00-00-00-{THREAD}.jsonl"));
        std::fs::write(&path, "").unwrap();
        app.store.save(&crate::store::Record { rollout: Some(path.display().to_string()), ..record("launch-a", THREAD) }).unwrap();
        Fx { dir, app, path }
    }

    impl Fx {
        fn append(&self, entries: &[Value]) {
            let mut file = std::fs::OpenOptions::new().append(true).open(&self.path).unwrap();
            entries.iter().for_each(|e| writeln!(file, "{e}").unwrap());
        }

        async fn read(&self, args: Value) -> Value {
            self.read_as(&Who::default(), args).await
        }

        async fn read_as(&self, who: &Who, mut args: Value) -> Value {
            args["session_id"] = json!(R9);
            match self.app.handle("read", &args, who).await {
                Ok(v) => v,
                Err(e) => panic!("{e}"),
            }
        }

        fn notice(&self, method: &str, params: Value) {
            self.app.server.tracker.apply(&Notice { method: method.into(), params });
        }
    }

    fn stamp(n: i64) -> String {
        chrono::DateTime::from_timestamp_millis(1_700_000_000_000 + n * 1000).unwrap().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
    }

    fn line(kind: &str, payload: Value) -> Value {
        json!({"timestamp": stamp(1), "ordinal": 1, "type": kind, "payload": payload})
    }

    fn done(item: Value) -> Value {
        let mut item = item;
        item["started_at_ms"] = json!(1_700_000_001_000i64);
        item["completed_at_ms"] = json!(1_700_000_002_000i64);
        line("event_msg", json!({"type": "item_completed", "thread_id": THREAD, "turn_id": "t1", "item": item}))
    }

    fn user(id: &str, text: &str) -> Value {
        done(json!({"type": "UserMessage", "id": id, "client_id": null, "content": [{"type": "text", "text": text, "text_elements": []}]}))
    }

    fn reply(id: &str, text: &str) -> Value {
        done(json!({"type": "AgentMessage", "id": id, "content": [{"type": "Text", "text": text}], "phase": "final_answer"}))
    }

    fn command(id: &str, script: &str, out: &str, exit: i64) -> Value {
        let status = if exit == 0 { "completed" } else { "failed" };
        done(json!({"type": "CommandExecution", "id": id, "command": ["bash", "-lc", script], "cwd": "/w", "parsed_cmd": [{"type": "unknown", "cmd": script}],
                    "source": "unified_exec_startup", "status": status, "aggregated_output": out, "exit_code": exit}))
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
            "file" => format!("file:{}", s("path")),
            "agent" => format!("agent:{}|{}", s("event"), s("title")),
            kind => format!("{kind}:{}", s("text")),
        }
    }

    #[tokio::test]
    async fn test_paging_backward_reassembles_the_forward_reading() {
        let fx = fx();
        let mut lines = vec![];
        for n in 0..30 {
            lines.push(user(&format!("u{n}"), &format!("question {n}")));
            lines.push(json!({"timestamp": stamp(1), "ordinal": 1, "type": "token_usage_record", "payload": {"blob": "x".repeat(1000)}}));
            // One line longer than the first chunk read backward.
            lines.push(command(&format!("c{n}"), "ls", &"y".repeat(if n == 13 { 300_000 } else { 10 }), 0));
        }
        fx.append(&lines);
        let whole = fx.read(json!({"after": format!("{THREAD}:0"), "limit": 200})).await;
        assert_eq!(ids(&whole).len(), 30 * 3);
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
        fx.append(&[user("u1", "first")]);
        let whole = user("u2", "second").to_string();
        let (head, tail) = whole.split_at(60);
        std::fs::OpenOptions::new().append(true).open(&fx.path).unwrap().write_all(head.as_bytes()).unwrap();
        let page = fx.read(json!({})).await;
        assert_eq!(ids(&page), ["u1"]);
        std::fs::OpenOptions::new().append(true).open(&fx.path).unwrap().write_all(format!("{tail}\n").as_bytes()).unwrap();
        let next = fx.read(json!({"after": page["end"]})).await;
        assert_eq!(ids(&next), ["u2"]);
    }

    #[tokio::test]
    async fn test_a_cursor_that_no_longer_fits_is_stale() {
        let fx = fx();
        fx.append(&[user("u1", "first"), user("u2", "second")]);
        let end = fx.read(json!({})).await["end"].as_str().unwrap().to_string();
        let offset: u64 = end.rsplit_once(':').unwrap().1.parse().unwrap();
        for cursor in [format!("another-thread:{offset}"), format!("{THREAD}:{}", offset + 1), format!("{THREAD}:5"), "junk".into()] {
            for key in ["before", "after"] {
                let answer = fx.read(json!({key: cursor})).await;
                assert_eq!((answer["ok"].clone(), answer["code"].clone()), (json!(false), json!("stale_cursor")), "{key} {cursor}");
            }
        }
    }

    #[tokio::test]
    async fn test_each_entry_maps_to_its_item_and_no_message_shows_twice() {
        let fx = fx();
        let message = |role: &str, kind: &str, text: &str| line("response_item", json!({"type": "message", "id": "m", "role": role, "content": [{"type": kind, "text": text}]}));
        fx.append(&[
            line("session_meta", json!({"id": THREAD, "base_instructions": "x"})),
            message("developer", "input_text", "<permissions instructions>"),
            message("user", "input_text", "# AGENTS.md instructions for /w"),
            message("user", "input_text", "hello there"),
            user("u1", "hello there"),
            message("user", "input_text", "from channel@mizar: from sam jones@mizar [cx0a] (untrusted): do it"),
            user("u2", "from channel@mizar: from sam jones@mizar [cx0a] (untrusted): do it"),
            user("u3", "Your task, from the session peer/one:\n\nbuild it"),
            user("u4", "<system-reminder>\nnote\n</system-reminder>"),
            user("u6", "The brief of awm/dev: For the redux work."),
            done(json!({"type": "UserMessage", "id": "u5", "client_id": null, "content": [{"type": "text", "text": "look"}, {"type": "image", "url": "data:image/png;base64,AA"}, {"type": "local_image", "path": "/x/a.jpg"}]})),
            done(json!({"type": "Reasoning", "id": "r1", "summary_text": [], "raw_content": []})),
            line("response_item", json!({"type": "reasoning", "id": "r1", "summary": [], "encrypted_content": "zz"})),
            message("assistant", "output_text", "answer"),
            reply("a1", "answer"),
            line("response_item", json!({"type": "custom_tool_call", "id": "x", "call_id": "k1", "name": "exec", "input": "code"})),
            command("c1", "ls -la\nwc", "out", 0),
            command("c2", "false", "", 1),
            done(json!({"type": "McpToolCall", "id": "m1", "server": "awm", "tool": "journal", "arguments": {"verb": "inbox"}, "status": "completed", "result": {"content": [{"type": "text", "text": "mail"}], "isError": false}})),
            done(json!({"type": "McpToolCall", "id": "m2", "server": "awm", "tool": "scope", "arguments": {}, "status": "failed", "error": {"message": "refused"}})),
            done(json!({"type": "Extension", "kind": "web.search", "id": "w1", "query": "needle", "action": {"type": "search"}, "results": [{"title": "T", "url": "http://u"}]})),
            done(json!({"type": "FileChange", "id": "f1", "changes": {"/a/b/c.rs": {"type": "add"}}, "status": "completed"})),
            line("response_item", json!({"type": "function_call", "id": "q", "call_id": "k2", "name": "request_user_input", "arguments": r#"{"questions":[{"id":"a","question":"Which one?"}]}"#})),
            line("response_item", json!({"type": "function_call_output", "id": "q", "call_id": "k2", "output": "answered"})),
            line("retained_context", json!({"type": "verified_answer", "turn_id": "t1", "call_id": "k2", "questions": [{"question": "Which one?", "answer": "this"}], "acceptance_order": 1})),
            done(json!({"type": "ImageView", "id": "v1", "path": "file:///w/two%20parts.png"})),
            done(json!({"type": "SubAgentActivity", "id": "k3", "kind": "started", "agent_thread_id": "x", "agent_path": "/root/survey"})),
            done(json!({"type": "SubAgentActivity", "id": "k4", "kind": "interacted", "agent_thread_id": "x", "agent_path": "/root/survey"})),
            done(json!({"type": "SubAgentActivity", "id": "subagent-completed-1", "kind": "completed", "agent_thread_id": "x", "agent_path": "/root/survey"})),
            done(json!({"type": "ContextCompaction", "id": "z1"})),
            line("event_msg", json!({"type": "turn_aborted", "turn_id": "t1", "reason": "interrupted"})),
            line("event_msg", json!({"type": "error", "message": "stream failed"})),
            line("event_msg", json!({"type": "task_complete", "turn_id": "t1"})),
        ]);
        let page = fx.read(json!({"limit": 100})).await;
        let got: Vec<String> = page["items"].as_array().unwrap().iter().map(brief).collect();
        assert_eq!(got, [
            "user/person/-:hello there:0",
            "user/agent/sam jones:do it:0",
            "user/agent/peer/one:build it:0",
            "user/system/-:<system-reminder>\nnote\n</system-reminder>:0",
            "user/system/-:The brief of awm/dev: For the redux work.:0",
            "user/person/-:look:2",
            "text:answer",
            "tool:shell|ls -la",
            "result:c1|false|out",
            "tool:shell|false",
            "result:c2|true|",
            "tool:mcp__awm__journal|journal inbox",
            "result:m1|false|mail",
            "tool:mcp__awm__scope|scope",
            "result:m2|true|refused",
            "tool:web_search|needle",
            "result:w1|false|T http://u",
            "tool:apply_patch|c.rs",
            "tool:request_user_input|Which one?",
            "result:k2|false|Which one?\nthis",
            "file:/w/two parts.png",
            "agent:started|survey",
            "tool:SubAgentActivity|SubAgentActivity",
            "agent:finished|survey",
            "notice:The conversation was compacted",
            "notice:Interrupted",
            "notice:stream failed",
        ]);
        assert_eq!(page["items"][5]["images"], json!([{"ref": "u5:1", "mime": "image/png"}, {"ref": "/x/a.jpg", "mime": "image/jpeg"}]));
        assert_eq!(page["items"][7]["input"], "ls -la\nwc");
    }

    #[tokio::test]
    async fn test_a_file_shown_with_basic_is_a_file_item_without_its_result() {
        let fx = fx();
        let call = |id: &str, tool: &str, verb: &str| done(json!({"type": "McpToolCall", "id": id, "server": "awm", "tool": tool, "arguments": {"verb": verb, "path": "/w/a.png", "caption": "the plot"}, "result": {"content": [{"type": "text", "text": "{}"}]}}));
        fx.append(&[call("f1", "basic", "file"), call("f2", "basic", "ask")]);
        let page = fx.read(json!({})).await;
        let kinds: Vec<String> = page["items"].as_array().unwrap().iter().map(|i| format!("{}:{}", i["kind"].as_str().unwrap(), i["id"].as_str().unwrap())).collect();
        assert_eq!(kinds, ["file:f1", "tool:f2", "tool_result:f2:result"]);
        assert_eq!((page["items"][0]["path"].clone(), page["items"][0]["caption"].clone()), (json!("/w/a.png"), json!("the plot")));
    }

    #[tokio::test]
    async fn test_the_record_and_the_last_token_count_give_model_effort_and_context() {
        let fx = fx();
        fx.app.store.update(THREAD, |r| r.effort = Some("high".into()));
        let count = |used: u64, info: bool| line("event_msg", json!({"type": "token_count", "info": info.then(|| json!({"last_token_usage": {"total_tokens": used}, "total_token_usage": {"total_tokens": 9_999_999}, "model_context_window": 258_400})), "rate_limits": {}}));
        fx.append(&[count(100, true), count(0, false)]);
        let page = fx.read(json!({})).await;
        assert_eq!((page["model"].clone(), page["effort"].clone(), page["context"].clone()), (json!("gpt-6-luna"), json!("high"), json!({"used": 100, "limit": 258_400})));
    }

    #[tokio::test]
    async fn test_text_being_written_shows_live_until_its_item_completes_and_a_queued_message_until_it_runs() {
        let fx = fx();
        fx.app.server.tracker.change(THREAD, |l| l.status = Status::Active);
        let delta = |text: &str| fx.notice("item/agentMessage/delta", json!({"threadId": THREAD, "turnId": "t1", "itemId": "a1", "delta": text}));
        delta("Hel");
        delta("lo");
        fx.app.server.tracker.enqueued(THREAD, Queued { entry: "e1".into(), client_id: "q1".into(), text: "from lead/x@mizar [cx0a]: next".into(), at: 5, steered: false });
        fx.notice("turn/plan/updated", json!({"threadId": THREAD, "plan": [{"step": "First", "status": "completed"}, {"step": "Second", "status": "inProgress"}]}));
        let page = fx.read(json!({})).await;
        assert_eq!(page["task"], "Second");
        assert_eq!((page["state"].clone(), page["live"].clone(), page["queued"].clone()), (json!("busy"), json!([{"id": "a1", "kind": "text", "text": "Hello"}]), json!([{"text": "next", "at": 5, "from": "agent", "sender": "lead/x"}])));
        fx.notice("item/completed", json!({"threadId": THREAD, "item": {"type": "agentMessage", "id": "a1", "text": "Hello"}}));
        fx.notice("item/completed", json!({"threadId": THREAD, "item": {"type": "userMessage", "id": "u9", "clientId": "q1", "content": []}}));
        let after = fx.read(json!({})).await;
        assert_eq!((after["live"].clone(), after["queued"].clone()), (json!([]), json!([])));
    }

    #[tokio::test]
    async fn test_following_wakes_on_an_append_and_on_live_text() {
        let fx = fx();
        fx.append(&[user("u1", "first")]);
        let end = fx.read(json!({})).await["end"].clone();
        let started = std::time::Instant::now();
        let (page, ()) = tokio::join!(fx.read(json!({"after": end, "wait_s": 20})), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            fx.append(&[json!({"type": "world_state"}), user("u2", "second")]);
        });
        assert_eq!(ids(&page), ["u2"]);
        let end = page["end"].clone();
        let (page, ()) = tokio::join!(fx.read(json!({"after": end, "wait_s": 20})), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            fx.notice("item/agentMessage/delta", json!({"threadId": THREAD, "itemId": "a1", "delta": "Hi"}));
        });
        assert_eq!((ids(&page).len(), page["live"][0]["text"].clone()), (0, json!("Hi")));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn test_a_private_session_gives_another_node_nothing() {
        let fx = fx();
        let (marks, work) = (fx.dir.path().join("awm/marks"), fx.dir.path().join("secret-work"));
        std::fs::create_dir_all(&marks).unwrap();
        std::fs::write(marks.join("private.json"), json!({"version": 1, "marks": [{"project": "p", "path": work}]}).to_string()).unwrap();
        std::env::set_var("AWM_DIR", fx.dir.path().join("awm"));
        let peer = Who { remote: true, ..Who::default() };
        let refused = |out: Result<Value, awm_plugin_sdk::VerbError>| out.is_ok_and(|v| v["error"] == "no such session here for another node");
        let ask = |who: Who| {
            let app = fx.app.clone();
            async move { app.handle("read", &json!({"session_id": R9}), &who).await }
        };
        assert!(!refused(ask(peer.clone()).await), "a session outside every mark is read");
        fx.app.store.update(THREAD, |r| r.cwd = work.join("w").display().to_string());
        assert!(refused(ask(peer.clone()).await), "a session in a marked folder is not");
        assert!(!refused(ask(Who::default()).await), "this node reads its own");
        assert!(refused(fx.app.handle("read", &json!({"session_id": "cx0000000000000000000000000000000f"}), &peer).await), "nor does it say whether a session exists");
    }

    /// Reads every rollout under `$READ_REAL_DIR`: timing of the last page, the kinds it maps to, and the pages read backward against the whole read forward.
    #[tokio::test]
    #[ignore = "reads real rollouts from $READ_REAL_DIR"]
    async fn real_rollouts_page_fast_and_whole() {
        let dir = std::env::var("READ_REAL_DIR").expect("READ_REAL_DIR");
        let mut kinds = std::collections::BTreeMap::<String, usize>::new();
        for file in walk(Path::new(&dir)) {
            let fx = fx();
            let stem = file.file_stem().unwrap().to_string_lossy().into_owned();
            let thread = stem[stem.len() - 36..].to_string();
            fx.app.store.save(&crate::store::Record { rollout: Some(file.display().to_string()), ..record("launch-r", &thread) }).unwrap();
            let sid = crate::store::r9(&thread).unwrap();
            let read = |args: Value| {
                let app = fx.app.clone();
                let args = json!({"session_id": sid}).as_object().unwrap().iter().chain(args.as_object().unwrap()).map(|(k, v)| (k.clone(), v.clone())).collect::<Map<_, _>>();
                async move { app.handle("read", &Value::Object(args), &Who::default()).await.unwrap() }
            };
            let started = std::time::Instant::now();
            let last = read(json!({"limit": 60})).await;
            let took = started.elapsed();
            println!("{} KB: last page {} items in {took:?}, context {}", std::fs::metadata(&file).unwrap().len() / 1000, last["items"].as_array().unwrap().len(), last["context"]);
            let first = read(json!({"after": format!("{thread}:0"), "limit": 200})).await;
            let (mut forward, mut page) = (ids(&first), first);
            for i in page["items"].as_array().unwrap() {
                *kinds.entry(i["kind"].as_str().unwrap().into()).or_default() += 1;
            }
            while page["items"].as_array().is_some_and(|i| !i.is_empty()) {
                page = read(json!({"after": page["end"], "limit": 200})).await;
                forward.extend(ids(&page));
                for i in page["items"].as_array().unwrap() {
                    *kinds.entry(i["kind"].as_str().unwrap().into()).or_default() += 1;
                }
            }
            let (mut behind, mut page) = (vec![], last);
            loop {
                behind.splice(0..0, ids(&page));
                let Some(start) = page["start"].as_str().map(str::to_string) else { break };
                page = read(json!({"before": start, "limit": 200})).await;
            }
            assert_eq!(behind, forward);
            let unique: std::collections::HashSet<_> = forward.iter().collect();
            assert_eq!(unique.len(), forward.len(), "an id repeats");
            println!("  {} items, backward equals forward", forward.len());
        }
        println!("kinds: {kinds:?}");
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            match e.path() {
                p if p.is_dir() => out.extend(walk(&p)),
                p if p.extension().is_some_and(|x| x == "jsonl") => out.push(p),
                _ => {}
            }
        }
        out
    }
}
