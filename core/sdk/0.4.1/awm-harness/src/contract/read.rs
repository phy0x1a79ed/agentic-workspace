//! What the `read` verb of every harness answers the same way: the request, the items, how a user
//! message is told from an agent's, and the pager over an append-only jsonl.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use super::args::{int_lenient, text, wait_s};

const DEFAULT_LIMIT: i64 = 60;
const MAX_LIMIT: i64 = 200;
const CHUNK: u64 = 256 * 1024;
const MAX_CHUNK: u64 = 16 * 1024 * 1024;
/// Text of an item past this many characters is cut.
const CUT_AT: usize = 4000;
/// A title is the first line of its source, cut to this many characters.
pub const TITLE_MAX: usize = 120;
pub const COMPACTED: &str = "The conversation was compacted";

static SENDER_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\Afrom ([^\n@]+)@[A-Za-z0-9_.-]+(?: \[[^\]]*\])?: ").expect("valid regex"));
static TASK_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\AYour task, from the session (\S+)(?: \([^)]*\))?:\n\n").expect("valid regex"));

// --- the request ------------------------------------------------------------

/// A place in a conversation: the id of what is read, and where in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Cursor {
    pub id: String,
    pub offset: u64,
}

impl Cursor {
    /// A cursor that is not one of ours parses to one that fits nothing.
    fn parse(text: &str) -> Self {
        match text.rsplit_once(':').and_then(|(id, offset)| Some((id, offset.parse().ok()?))) {
            Some((id, offset)) => Self { id: id.into(), offset },
            None => Self { id: String::new(), offset: 0 },
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum At {
    End,
    Before(Cursor),
    After(Cursor),
}

impl At {
    pub fn cursor(&self) -> Option<&Cursor> {
        match self {
            At::Before(c) | At::After(c) => Some(c),
            At::End => None,
        }
    }
}

/// The arguments of one `read`.
#[derive(Debug, PartialEq)]
pub struct Request {
    pub limit: usize,
    pub wait: Duration,
    pub at: At,
}

impl Request {
    /// The request `args` make, or why they make none.
    pub fn parse(args: &Value) -> Result<Self, String> {
        let limit = int_lenient(args.get("limit"), DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
        let cursor = |key| text(args.get(key)).map(|c| Cursor::parse(&c));
        let at = match (cursor("before"), cursor("after")) {
            (Some(_), Some(_)) => return Err("`before` and `after` exclude each other".into()),
            (Some(c), None) => At::Before(c),
            (None, Some(c)) => At::After(c),
            (None, None) => At::End,
        };
        Ok(Self { limit, wait: wait_s(args), at })
    }
}

/// The answer to a cursor that names nothing in the conversation.
pub fn stale() -> Value {
    json!({"ok": false, "code": "stale_cursor", "error": "the cursor no longer fits the conversation; read from the end again"})
}

// --- items ------------------------------------------------------------------

pub fn item(id: String, at: i64, kind: &str, fields: Value) -> Value {
    let mut out = json!({"id": id, "at": at, "kind": kind});
    if let (Some(out), Value::Object(fields)) = (out.as_object_mut(), fields) {
        out.extend(fields);
    }
    out
}

/// `text` cut to [`CUT_AT`] characters, and whether it was cut.
pub fn cut(text: &str) -> (String, bool) {
    match text.char_indices().nth(CUT_AT) {
        Some((i, _)) => (text[..i].to_string(), true),
        None => (text.to_string(), false),
    }
}

/// The first line of `text`, at most `max` characters.
pub fn first_line(text: &str, max: usize) -> String {
    text.trim().lines().next().unwrap_or_default().chars().take(max).collect()
}

/// A tool call: `input` is what it was given, cut.
pub fn tool_item(id: String, at: i64, tool: &str, title: String, input: &str) -> Value {
    let (input, cut) = cut(input);
    item(id, at, "tool", json!({"tool": tool, "title": title, "input": input, "cut": cut}))
}

/// What the call `call` returned, cut.
pub fn result_item(id: String, at: i64, call: impl Into<Value>, error: bool, text: &str) -> Value {
    let (text, cut) = cut(text);
    item(id, at, "tool_result", json!({"for": call.into(), "error": error, "text": text, "cut": cut}))
}

/// What names a tool call: its description, its verb, the file it works on, or the first of its usual arguments.
/// `file_keys` are the arguments of the harness's tools that hold a path.
pub fn title_of(tool: &str, input: &Value, file_keys: &[&str]) -> String {
    let arg = |key: &str| input.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let file = |key: &&str| arg(key).map(|p| Path::new(p).file_name().map_or(p.to_string(), |n| n.to_string_lossy().into_owned()));
    let title = arg("description")
        .map(str::to_string)
        .or_else(|| arg("verb").map(|verb| format!("{} {verb}", tool.rsplit("__").next().unwrap_or(tool))))
        .or_else(|| file_keys.iter().find_map(file))
        .or_else(|| ["pattern", "command", "url", "query", "skill"].iter().find_map(|k| arg(k).map(str::to_string)))
        .unwrap_or_else(|| tool.to_string());
    first_line(&title, TITLE_MAX)
}

/// What a user message says, and who it is from.
pub struct Said {
    pub text: String,
    pub from: &'static str,
    pub sender: Option<String>,
}

impl Said {
    pub fn system(text: &str) -> Self {
        Self { text: text.into(), from: "system", sender: None }
    }

    pub fn agent(sender: &str, text: &str) -> Self {
        Self { text: text.into(), from: "agent", sender: Some(sender.into()) }
    }

    /// A message with no envelope: from a person, or from an agent that says so in its first line
    /// or in the header of the task it was given.
    pub fn of(body: &str) -> Self {
        let (header, body) = match TASK_HEADER.captures(body) {
            Some(h) => (Some(h[1].to_string()), &body[h[0].len()..]),
            None => (None, body),
        };
        match (SENDER_LINE.captures(body), header) {
            (Some(line), _) => Self::agent(&line[1], &body[line[0].len()..]),
            (None, Some(session)) => Self::agent(&session, body),
            (None, None) => Self { text: body.into(), from: "person", sender: None },
        }
    }

    pub fn item(self, id: &str, at: i64, images: Vec<Value>) -> Value {
        let mut out = item(id.into(), at, "user", json!({"text": self.text, "from": self.from}));
        if let Some(sender) = self.sender {
            out["sender"] = json!(sender);
        }
        if !images.is_empty() {
            out["images"] = json!(images);
        }
        out
    }
}

// --- paging -----------------------------------------------------------------

/// Items of whole lines.
pub struct Page {
    pub items: Vec<Value>,
    /// The offset the page starts at, which is `before` for the page ahead of it.
    pub start: u64,
    pub end: u64,
}

pub fn read_range(file: &mut File, lo: u64, hi: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(lo))?;
    let mut bytes = vec![0; (hi - lo) as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The offset after the last newline below `size`: a half-written last line is not part of the conversation yet.
pub fn last_line_end(file: &mut File, size: u64) -> io::Result<u64> {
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

/// The whole lines that end at `end` (a line boundary), newest last, until `limit` items are in
/// hand. `line_items` gives the items of one line.
pub fn page_back(file: &mut File, end: u64, limit: usize, line_items: impl Fn(&[u8]) -> Vec<Value>) -> io::Result<Page> {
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
pub fn page_forward(file: &mut File, from: u64, size: u64, limit: usize, line_items: impl Fn(&[u8]) -> Vec<Value>) -> io::Result<Page> {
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

/// Whether `cursor` names a line boundary of the file of `id`.
pub fn fits(file: &mut File, size: u64, id: &str, cursor: &Cursor) -> io::Result<bool> {
    if cursor.id != id || cursor.offset > size {
        return Ok(false);
    }
    Ok(cursor.offset == 0 || read_range(file, cursor.offset - 1, cursor.offset)? == b"\n")
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn a_request_is_clamped_and_a_cursor_that_is_not_ours_fits_nothing() {
        let got = Request::parse(&json!({"limit": "9999", "wait_s": 99, "after": "abc:12"})).unwrap();
        assert_eq!(got, Request { limit: 200, wait: Duration::from_secs(25), at: At::After(Cursor { id: "abc".into(), offset: 12 }) });
        assert_eq!(Request::parse(&json!({"before": "junk"})).unwrap().at, At::Before(Cursor { id: String::new(), offset: 0 }));
        assert_eq!(Request::parse(&json!({})).unwrap(), Request { limit: 60, wait: Duration::ZERO, at: At::End });
        assert!(Request::parse(&json!({"before": "a:1", "after": "a:2"})).is_err());
    }

    #[test]
    fn a_sender_is_named_by_its_first_line_or_by_the_task_header() {
        let said = |t: &str| {
            let s = Said::of(t);
            (s.text, s.from, s.sender)
        };
        assert_eq!(said("hello"), ("hello".into(), "person", None));
        assert_eq!(said("from ann@node [x]: hi"), ("hi".into(), "agent", Some("ann".into())));
        assert_eq!(said("Your task, from the session s1 (x):\n\ndo it"), ("do it".into(), "agent", Some("s1".into())));
    }

    #[test]
    fn pages_hold_whole_lines_in_both_directions_and_a_half_line_waits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let mut file = File::create(&path).unwrap();
        write!(file, "a\nbb\nccc\ndd").unwrap();
        let items = |line: &[u8]| vec![json!(String::from_utf8_lossy(line))];
        let mut file = File::open(&path).unwrap();
        let end = last_line_end(&mut file, 11).unwrap();
        assert_eq!(end, 9);
        let back = page_back(&mut file, end, 2, items).unwrap();
        assert_eq!((back.items, back.start), (vec![json!("bb"), json!("ccc")], 2));
        let fwd = page_forward(&mut file, 2, 11, 1, items).unwrap();
        assert_eq!((fwd.items, fwd.end), (vec![json!("bb")], 5));
        assert!(fits(&mut file, 11, "x", &Cursor { id: "x".into(), offset: 5 }).unwrap());
        assert!(!fits(&mut file, 11, "x", &Cursor { id: "x".into(), offset: 4 }).unwrap());
    }
}
