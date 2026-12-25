//! The `read` verb: pages one session's conversation from the fork's history, newest page first,
//! and follows it.
//!
//! The fork keeps a session as an append-only event log, a `seq` on every event, and serves it
//! from its end by `session.history`, so nothing here reads a store whole. A cursor is the fork's
//! session id and a seq: `before` is the first event of the page after it, `after` is the next
//! event not read yet. The tail page also carries the text of the message still being written,
//! which `live` shows, and a projection block with the context size. What a reader follows is the
//! fork's `events.mux` stream, which [`crate::feed::Feed`] turns into a wake.

use std::time::Duration;

use awm_harness::contract::args::{int_lenient, text};
use regex::Regex;
use serde_json::{json, Value};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::time::{sleep, timeout_at, Instant};

use crate::fork::ForkError;
use crate::sessions::Sessions;

const DEFAULT_LIMIT: i64 = 60;
const MAX_LIMIT: i64 = 200;
const MAX_WAIT_S: i64 = 25;
/// Events within this long of the first one are one wake.
const COALESCE: Duration = Duration::from_millis(100);
const CUT_AT: usize = 4000;
const TITLE_MAX: usize = 120;
const COMPACTED: &str = "The conversation was compacted";

static SENDER_LINE: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(r"\A(?:from channel@[A-Za-z0-9_.-]+(?: \([a-z]+\))?: )?from ([^\n@]+)@[A-Za-z0-9_.-]+(?: \[[^\]]*\])?(?: \([a-z]+\))?: ").expect("valid regex"));
/// The brief that awm types into a session that moved to another scope.
static BRIEF_LINE: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(r"\AThe brief of [^\s/]+/[^\s:]+: ").expect("valid regex"));
static TASK_HEADER: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(r"\AYour task, from the session (\S+)(?: \([^)]*\))?:\n\n").expect("valid regex"));

// --- the request ------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Cursor {
    session: String,
    seq: i64,
}

impl Cursor {
    /// A cursor that is not one of ours parses to one that fits no session.
    fn parse(text: &str) -> Self {
        match text.rsplit_once(':').and_then(|(session, seq)| Some((session, seq.parse::<i64>().ok().filter(|s| *s >= 0)?))) {
            Some((session, seq)) => Self { session: session.into(), seq },
            None => Self { session: String::new(), seq: 0 },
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

/// Whether a private mark covers the session, or this node cannot place it: another node reads
/// no such session.
pub fn private(row: &Value, hidden_path: impl Fn(&str) -> bool, hidden: impl Fn(&str, Option<&str>) -> bool) -> bool {
    let (cwd, project) = (row["cwd"].as_str(), row["project"].as_str());
    if cwd.is_none() && project.is_none() {
        return true;
    }
    cwd.is_some_and(hidden_path) || project.is_some_and(|p| hidden(p, row["scope"].as_str()))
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

fn blocks<'a>(content: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> {
    content.as_array().into_iter().flatten().filter(move |b| b["type"] == kind)
}

fn texts(content: &Value) -> String {
    blocks(content, "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")
}

fn images(content: &Value) -> Vec<Value> {
    blocks(content, "image").map(|b| json!({"ref": b["attachment"]["attachmentId"], "mime": b["attachment"]["mediaType"]})).collect()
}

struct Said {
    text: String,
    from: &'static str,
    sender: Option<String>,
}

fn agent(sender: &str, text: &str) -> Said {
    Said { text: text.into(), from: "agent", sender: Some(sender.into()) }
}

/// What a user message says and who it is from; None for the setup text the harness puts in
/// front of a conversation.
fn classify(raw: &str, source: &Value) -> Option<Said> {
    let kind = source["kind"].as_str().unwrap_or_default();
    if matches!(kind, "agent-instructions" | "skill-catalog") || source.get("form").is_some() {
        return None;
    }
    let raw = raw.trim();
    if kind != "user" || BRIEF_LINE.is_match(raw) {
        return Some(Said { text: raw.into(), from: "system", sender: None });
    }
    let (header, body) = match TASK_HEADER.captures(raw) {
        Some(h) => (Some(h[1].to_string()), &raw[h[0].len()..]),
        None => (None, raw),
    };
    Some(match (SENDER_LINE.captures(body), header) {
        (Some(line), _) => agent(&line[1], &body[line[0].len()..]),
        (None, Some(session)) => agent(&session, body),
        (None, None) => Said { text: body.into(), from: "person", sender: None },
    })
}

/// A waiting message with who sent it.
fn queued_item(held: &Value) -> Value {
    let mut out = held.clone();
    out["from"] = json!("person");
    if let Some(said) = classify(held["text"].as_str().unwrap_or_default(), &json!({"kind": "user"})).filter(|s| s.from == "agent") {
        (out["text"], out["from"], out["sender"]) = (json!(said.text), json!(said.from), json!(said.sender));
    }
    out
}

/// Whether a person wrote `raw`, and no agent.
pub fn from_person(raw: &str) -> bool {
    classify(raw, &json!({"kind": "user"})).is_some_and(|s| s.from == "person")
}

/// The tools that start a subagent.
const SPAWNS: [&str; 4] = ["subagent", "subagent_fork", "subagent_codex", "subagent_claude_code"];
/// What such a call answers when the subagent goes on in the background.
const LAUNCHED: [&str; 2] = ["started subagent ", "started background subagent job "];

/// The end of a background subagent. `child` is its id, which [`Convo::back`] turns into a title.
fn agent_end(seq: i64, at: i64, data: &Value) -> Value {
    let summary = data["source"]["summary"].as_str().unwrap_or_default();
    let event = match summary {
        s if s.contains(" finished and ") => "finished",
        s if s.contains(" was stopped ") => "stopped",
        _ => "failed",
    };
    let said: Vec<&str> = blocks(&data["content"], "text").filter_map(|b| b["text"].as_str()).collect();
    let text = match said.iter().position(|t| *t == "Its closing message:") {
        Some(i) => said[i + 1..].join("\n"),
        None if event == "finished" => String::new(),
        None => summary.to_string(),
    };
    item(seq.to_string(), at, "agent", json!({"title": "subagent", "event": event, "text": text, "child": data["source"]["senderSessionId"]}))
}

fn user_items(seq: i64, at: i64, data: &Value) -> Vec<Value> {
    if data["source"]["kind"] == "subagent-settled" {
        return vec![agent_end(seq, at, data)];
    }
    let (raw, images) = (texts(&data["content"]), images(&data["content"]));
    let Some(said) = classify(&raw, &data["source"]).filter(|s| !s.text.is_empty() || !images.is_empty()) else { return vec![] };
    let mut out = item(seq.to_string(), at, "user", json!({"text": said.text, "from": said.from}));
    if let Some(sender) = said.sender {
        out["sender"] = json!(sender);
    }
    if !images.is_empty() {
        out["images"] = json!(images);
    }
    vec![out]
}

/// The id of block `index` of the assistant message of a step, which a live entry shares with its item.
fn block_id(turn: i64, step: i64, index: i64) -> String {
    format!("a{turn}.{step}.{index}")
}

fn text_items(at: i64, data: &Value) -> Vec<Value> {
    let (turn, step) = (data["turn"].as_i64().unwrap_or(0), data["step"].as_i64().unwrap_or(0));
    let content = data["message"]["content"].as_array().map(Vec::as_slice).unwrap_or_default();
    let said = content.iter().enumerate().filter(|(_, b)| b["type"] == "text" && !b["text"].as_str().unwrap_or_default().trim().is_empty());
    said.map(|(i, b)| item(block_id(turn, step, i as i64), at, "text", json!({"text": b["text"]}))).collect()
}

fn title_of(tool: &str, input: &Value) -> String {
    let arg = |key: &str| input.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let file = |key: &str| arg(key).map(|p| std::path::Path::new(p).file_name().map_or(p.to_string(), |n| n.to_string_lossy().into_owned()));
    let title = arg("description")
        .map(str::to_string)
        .or_else(|| arg("verb").map(|verb| format!("{} {verb}", tool.rsplit("__").next().unwrap_or(tool))))
        .or_else(|| file("file_path").or_else(|| file("path")))
        .or_else(|| ["pattern", "command", "url", "query", "skill"].iter().find_map(|k| arg(k).map(str::to_string)))
        .unwrap_or_else(|| tool.to_string());
    title.lines().next().unwrap_or_default().chars().take(TITLE_MAX).collect()
}

fn tool_items(at: i64, data: &Value) -> Vec<Value> {
    let (id, tool) = (data["callId"].as_str().unwrap_or_default(), data["name"].as_str().unwrap_or_default());
    let raw = data["arguments"].as_str().unwrap_or_default();
    let input = serde_json::from_str::<Value>(raw).unwrap_or(Value::Null);
    if tool.rsplit("__").next() == Some("basic") && input["verb"] == "file" {
        if let Some(path) = input.pointer("/args/path").and_then(Value::as_str) {
            let caption = input.pointer("/args/caption").and_then(Value::as_str).unwrap_or_default();
            return vec![item(id.into(), at, "file", json!({"path": path, "caption": caption}))];
        }
    }
    let shown = match input.get("command").and_then(Value::as_str) {
        Some(command) if tool == "bash" => command.to_string(),
        _ if input.is_null() => raw.to_string(),
        _ => serde_json::to_string_pretty(&input).unwrap_or_default(),
    };
    let (input_text, cut) = cut(&shown);
    let mut out = item(id.into(), at, "tool", json!({"tool": tool, "title": title_of(tool, &input), "input": input_text, "cut": cut}));
    if SPAWNS.contains(&tool) {
        out["agent"] = json!(true);
    }
    vec![out]
}

fn result_items(seq: i64, at: i64, data: &Value) -> Vec<Value> {
    let results = data["message"]["content"].as_array().into_iter().flatten().enumerate().filter(|(_, b)| b["type"] == "tool-result");
    results
        .map(|(i, block)| {
            let (text, cut) = cut(&texts(&block["content"]));
            let mut out = item(
                format!("{seq}:{i}"),
                at,
                "tool_result",
                json!({"for": block["toolCallId"], "error": block["isError"] == true, "text": text, "cut": cut}),
            );
            if LAUNCHED.iter().any(|l| out["text"].as_str().is_some_and(|t| t.starts_with(l))) {
                out["launched"] = json!(true);
            }
            let pictures = images(&block["content"]);
            if !pictures.is_empty() {
                out["images"] = json!(pictures);
            }
            out
        })
        .collect()
}

fn turn_end_items(seq: i64, at: i64, data: &Value) -> Vec<Value> {
    let reason = &data["reason"];
    let said = match reason["kind"].as_str() {
        Some("aborted" | "interrupted") => "Interrupted".to_string(),
        Some("error") => reason["error"]["message"].as_str().unwrap_or("The turn failed").to_string(),
        _ => return vec![],
    };
    vec![item(seq.to_string(), at, "notice", json!({"text": said}))]
}

/// The items one history entry gives. Only a message that entered the conversation at its own
/// place counts: the copies a compaction makes for the model alone restate messages shown already.
fn entry_items(entry: &Value) -> Vec<Value> {
    let event = &entry["event"];
    let (seq, at, data) = (event["seq"].as_i64().unwrap_or(0), event["time"].as_i64().unwrap_or(0), &event["data"]);
    let appended = event["surfaceOp"] == "append";
    match event["type"].as_str().unwrap_or_default() {
        "user/message" if appended => user_items(seq, at, data),
        "assistant/message" if appended => text_items(at, data),
        "tool/call" => tool_items(at, data),
        "tool/result" if appended => result_items(seq, at, data),
        "compaction/end" => vec![item(seq.to_string(), at, "notice", json!({"text": COMPACTED}))],
        "turn/end" => turn_end_items(seq, at, data),
        _ => vec![],
    }
}

// --- the tail's facts -------------------------------------------------------

/// The text of the message still being written: its deltas after the last finished message.
fn live_of(events: &[Value]) -> Vec<Value> {
    let kind = |e: &Value| e["event"]["type"].as_str().unwrap_or_default().to_string();
    let seq = |e: &Value| e["event"]["seq"].as_i64().unwrap_or(0);
    let finished = events.iter().filter(|e| kind(e) == "assistant/message").map(seq).max().unwrap_or(-1);
    let mut live: Vec<(String, String)> = vec![];
    for e in events.iter().filter(|e| kind(e) == "assistant/chunk" && seq(e) > finished) {
        let data = &e["event"]["data"];
        let chunk = &data["chunk"];
        if chunk["type"] != "text-delta" {
            continue;
        }
        let id = block_id(data["turn"].as_i64().unwrap_or(0), data["step"].as_i64().unwrap_or(0), chunk["index"].as_i64().unwrap_or(0));
        let delta = chunk["text"].as_str().unwrap_or_default();
        match live.iter_mut().find(|(i, _)| *i == id) {
            Some((_, text)) => text.push_str(delta),
            None => live.push((id, delta.into())),
        }
    }
    live.into_iter().map(|(id, text)| json!({"id": id, "kind": "text", "text": text})).collect()
}

/// A page of `session.history`.
struct Page {
    events: Vec<Value>,
    more: bool,
    projections: Value,
}

impl Page {
    fn lowest(&self) -> i64 {
        self.events.first().and_then(|e| e["event"]["seq"].as_i64()).unwrap_or(0)
    }

    /// The seq of the newest event of the session: the projection block says it on the tail page.
    fn as_of(&self) -> i64 {
        self.projections["asOfSeq"].as_i64().or_else(|| self.events.last().and_then(|e| e["event"]["seq"].as_i64())).unwrap_or(-1)
    }

    fn rows(&self) -> Vec<Row> {
        self.events.iter().map(|e| Row { seq: e["event"]["seq"].as_i64().unwrap_or(0), items: entry_items(e) }).filter(|r| !r.items.is_empty()).collect()
    }
}

struct Row {
    seq: i64,
    items: Vec<Value>,
}

fn count(rows: &[Row]) -> usize {
    rows.iter().map(|r| r.items.len()).sum()
}

/// What the tail page says of the session itself.
struct Facts {
    as_of: i64,
    /// Whether a turn is open, when the page shows a turn start or end.
    running: Option<bool>,
    live: Vec<Value>,
    model: Option<String>,
    effort: Option<String>,
    context: Value,
}

impl Facts {
    fn of(tail: &Page) -> Self {
        let events = &tail.events;
        let newest = |kinds: &[&str]| events.iter().rev().find(|e| kinds.contains(&e["event"]["type"].as_str().unwrap_or_default())).map(|e| &e["event"]);
        let header = newest(&["request/header"]).map(|e| &e["data"]["header"]["config"]);
        let model = newest(&["request/context"]).and_then(|e| e["data"]["model"].as_str()).or_else(|| header.and_then(|c| c["model"].as_str()));
        let pressure = &tail.projections["values"]["contextPressure"];
        let context = match (pressure["pressureTokens"].as_u64(), pressure["contextWindow"].as_u64()) {
            (Some(used), Some(limit)) => json!({"used": pressure["projectedTokens"].as_u64().unwrap_or(used), "limit": limit}),
            _ => Value::Null,
        };
        Self {
            as_of: tail.as_of(),
            running: newest(&["turn/start", "turn/end"]).map(|e| e["type"] == "turn/start"),
            live: live_of(events),
            model: model.map(str::to_string),
            effort: header.and_then(|c| c["reasoningEffort"].as_str()).map(str::to_string),
            context,
        }
    }
}

// --- the verb ---------------------------------------------------------------

/// A subagent's place under its parent, which `subagent.history` addresses it by.
pub struct Child {
    pub parent: String,
    pub mode: String,
}

/// The task in progress, from the todos of a session's row.
fn task_of(todos: &Value) -> Value {
    todos.as_array().into_iter().flatten().find(|t| t["status"] == "in_progress").map_or(Value::Null, |t| t["subject"].clone())
}

struct Convo<'a> {
    s: &'a Sessions,
    fork_id: String,
    row: &'a Value,
    child: Option<&'a Child>,
}

/// What a follower has seen change, besides items.
#[derive(PartialEq)]
struct Signs {
    state: &'static str,
    queued: Vec<Value>,
    live: Vec<Value>,
}

fn stale() -> Value {
    json!({"ok": false, "code": "stale_cursor", "error": "the cursor no longer fits the conversation; read from the end again"})
}

impl Convo<'_> {
    fn cursor(&self, seq: i64) -> String {
        format!("{}:{seq}", self.fork_id)
    }

    async fn page(&self, before: Option<i64>, max_messages: usize) -> Result<Page, ForkError> {
        let (method, mut payload) = match self.child {
            Some(c) => ("subagent.history", json!({"parentSessionId": c.parent, "childSessionId": self.fork_id, "mode": c.mode, "maxMessages": max_messages})),
            None => ("session.history", json!({"sessionId": self.fork_id, "maxMessages": max_messages})),
        };
        if let Some(before) = before {
            payload["beforeSeq"] = json!(before);
        }
        let got = self.s.fork.rpc(method, payload).await?;
        Ok(Page {
            events: got["events"].as_array().cloned().unwrap_or_default(),
            more: got["hasMore"] == true,
            projections: got["projections"].clone(),
        })
    }

    /// The rows of `first` and of the pages before it, until `limit` items are in hand or the log
    /// goes no further back than seq `floor`. Whether older events remain comes with them.
    async fn back(&self, first: &Page, limit: usize, floor: i64) -> Result<(Vec<Row>, bool), ForkError> {
        let (mut rows, mut lowest, mut more) = (first.rows(), first.lowest(), first.more);
        while more && lowest > floor && count(&rows) < limit {
            let page = self.page(Some(lowest), limit).await?;
            more = page.more && !page.events.is_empty();
            lowest = page.lowest();
            rows.splice(0..0, page.rows());
        }
        // A `file` item is the call itself, so the call's own result is not shown.
        let files: Vec<String> = rows.iter().flat_map(|r| &r.items).filter(|i| i["kind"] == "file").filter_map(|i| i["id"].as_str().map(str::to_string)).collect();
        for item in rows.iter_mut().flat_map(|r| &mut r.items) {
            if item["kind"] == "tool_result" && files.iter().any(|f| item["for"] == f.as_str()) {
                *item = Value::Null;
            }
        }
        rows.iter_mut().for_each(|r| r.items.retain(|i| !i.is_null()));
        self.name_agents(&mut rows).await?;
        Ok((rows, more))
    }

    /// Give the subagents that ended their titles, which only the fork's list holds.
    async fn name_agents(&self, rows: &mut [Row]) -> Result<(), ForkError> {
        let mut ends: Vec<&mut Value> = rows.iter_mut().flat_map(|r| &mut r.items).filter(|i| i["kind"] == "agent").collect();
        if ends.is_empty() {
            return Ok(());
        }
        let children = self.s.children(self.row["fork_session_id"].as_str().unwrap_or_default()).await?;
        for end in &mut ends {
            let child = end.as_object_mut().and_then(|e| e.remove("child")).unwrap_or_default();
            if let Some(label) = children.iter().find(|c| child == c.0.as_str()).and_then(|c| c.3.clone()) {
                end["title"] = json!(label);
            }
        }
        Ok(())
    }

    fn state(&self, running: bool) -> &'static str {
        match () {
            _ if self.row["live"] == false => "stopped",
            _ if !self.s.waiting.of(&self.fork_id).is_empty() => "waiting",
            _ if running => "busy",
            _ => "idle",
        }
    }

    async fn answer(&self, rows: Vec<Row>, start: Option<i64>, end: i64, facts: Facts, state: &str) -> Value {
        let queued: Vec<Value> = if state == "stopped" { vec![] } else { self.s.lifecycle.feed.queued(&self.fork_id).iter().map(queued_item).collect() };
        let agents = self.s.children(&self.fork_id).await.ok().map(|c| c.iter().filter(|(_, _, running, _)| *running).count());
        let row_text = |k: &str| self.row[k].as_str().map(str::to_string);
        json!({
            "ok": true, "items": rows.into_iter().flat_map(|r| r.items).collect::<Vec<_>>(),
            "start": start.map(|s| self.cursor(s)), "end": self.cursor(end),
            "state": state, "queued": queued, "live": facts.live,
            "model": facts.model.or_else(|| row_text("model")), "effort": facts.effort.or_else(|| row_text("effort")),
            "context": facts.context, "task": task_of(&self.row["todos"]), "agents": agents,
        })
    }

    /// The newest `limit` items of `rows`, and the cursor of the page before them.
    fn newest(&self, mut rows: Vec<Row>, more: bool, limit: usize) -> (Vec<Row>, Option<i64>) {
        let (mut seen, mut from) = (0, 0);
        for (i, row) in rows.iter().enumerate().rev() {
            seen += row.items.len();
            if seen >= limit {
                from = i;
                break;
            }
        }
        rows.drain(..from);
        let start = (more || from > 0).then(|| rows.first().map_or(0, |r| r.seq));
        (rows, start)
    }

    /// The items from seq `from` on, oldest first and `limit` at most, with the facts of the tail.
    async fn after(&self, from: i64, limit: usize) -> Result<Option<(Vec<Row>, i64, Facts)>, ForkError> {
        let tail = self.page(None, limit).await?;
        let facts = Facts::of(&tail);
        if from > facts.as_of + 1 {
            return Ok(None);
        }
        let (mut rows, _) = self.back(&tail, usize::MAX, from).await?;
        rows.retain(|r| r.seq >= from);
        let mut seen = 0;
        let kept = rows.iter().position(|r| {
            seen += r.items.len();
            seen >= limit
        });
        let end = match kept {
            Some(i) => {
                rows.truncate(i + 1);
                rows[i].seq + 1
            }
            None => facts.as_of + 1,
        };
        Ok(Some((rows, end, facts)))
    }

    /// Items past `from`, waiting up to `wait` for the first change of an item, the live text, the
    /// state or the queue.
    async fn follow(&self, from: i64, limit: usize, wait: Duration) -> Result<Value, ForkError> {
        let deadline = Instant::now() + wait;
        let mut news = (!wait.is_zero()).then(|| self.s.lifecycle.feed.subscribe());
        let mut running = matches!(self.row["state"].as_str(), Some("busy" | "waiting"));
        let mut first: Option<Signs> = None;
        loop {
            let Some((rows, end, facts)) = self.after(from, limit).await? else { return Ok(stale()) };
            running = facts.running.unwrap_or(running);
            let state = self.state(running);
            let signs = Signs { state, queued: self.s.lifecycle.feed.queued(&self.fork_id), live: facts.live.clone() };
            let changed = first.as_ref().is_some_and(|f| *f != signs);
            let Some(news) = news.as_mut().filter(|_| rows.is_empty() && !changed) else { return Ok(self.answer(rows, Some(from), end, facts, state).await) };
            first.get_or_insert(signs);
            if !woken(news, &self.fork_id, deadline).await {
                return Ok(self.answer(rows, Some(from), end, facts, state).await);
            }
        }
    }

    async fn serve(&self, request: Request) -> Result<Value, ForkError> {
        let limit = request.limit;
        let running = matches!(self.row["state"].as_str(), Some("busy" | "waiting"));
        let (first, facts, end) = match request.at {
            At::After(c) if c.session != self.fork_id => return Ok(stale()),
            At::After(c) => return self.follow(c.seq, limit, request.wait).await,
            At::End => {
                let tail = self.page(None, limit).await?;
                let facts = Facts::of(&tail);
                let end = facts.as_of + 1;
                (tail, facts, end)
            }
            At::Before(c) => {
                let tail = self.page(None, 1).await?;
                let facts = Facts::of(&tail);
                if c.session != self.fork_id || c.seq > facts.as_of + 1 {
                    return Ok(stale());
                }
                (self.page(Some(c.seq), limit).await?, facts, c.seq)
            }
        };
        let (rows, more) = self.back(&first, limit, 0).await?;
        let (rows, start) = self.newest(rows, more, limit);
        let state = self.state(facts.running.unwrap_or(running));
        Ok(self.answer(rows, start, end, facts, state).await)
    }
}

/// Wait for a frame about the session, and for the burst that follows to end; false at `deadline`.
async fn woken(news: &mut broadcast::Receiver<String>, fork_id: &str, deadline: Instant) -> bool {
    loop {
        match timeout_at(deadline, news.recv()).await {
            Err(_) | Ok(Err(RecvError::Closed)) => return false,
            Ok(Ok(id)) if id != fork_id => {}
            Ok(_) => {
                sleep(COALESCE).await;
                while news.try_recv().is_ok() {}
                return true;
            }
        }
    }
}

/// The conversation of the session `row` names, or of its subagent `child`, as the verb answers it.
pub async fn serve(s: &Sessions, row: &Value, child: Option<(&str, &Child)>, request: Request) -> Result<Value, ForkError> {
    let (fork_id, child) = match child {
        Some((id, c)) => (id.to_string(), Some(c)),
        None => (row["fork_session_id"].as_str().unwrap_or_default().to_string(), None),
    };
    Convo { s, fork_id, row, child }.serve(request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{item as listed, FORK, R9};
    use crate::sessions::tests::{world, World};
    use crate::sessions::Who;

    /// A `session.history` entry the way the fork sends one.
    fn entry(seq: i64, kind: &str, data: Value) -> Value {
        json!({"event": {"type": kind, "seq": seq, "time": 1_700_000_000_000i64 + seq, "data": data}})
    }

    fn appended(mut e: Value) -> Value {
        e["event"]["surfaceOp"] = json!("append");
        e
    }

    fn said(seq: i64, source: Value, content: Value) -> Value {
        appended(entry(seq, "user/message", json!({"content": content, "source": source, "role": "user", "id": format!("m{seq}")})))
    }

    fn user(seq: i64, text: &str) -> Value {
        said(seq, json!({"kind": "user", "rpcId": "r"}), json!([{"type": "text", "text": text}]))
    }

    fn assistant(seq: i64, step: i64, blocks: Value) -> Value {
        appended(entry(seq, "assistant/message", json!({"turn": 1, "step": step, "message": {"role": "assistant", "content": blocks}})))
    }

    fn call(seq: i64, id: &str, name: &str, args: Value) -> Value {
        entry(seq, "tool/call", json!({"turn": 1, "step": 1, "callId": id, "name": name, "arguments": args.to_string()}))
    }

    fn result(seq: i64, id: &str, error: bool, text: &str) -> Value {
        let block = json!({"type": "tool-result", "toolCallId": id, "isError": error, "content": [{"type": "text", "text": text}]});
        appended(entry(seq, "tool/result", json!({"turn": 1, "step": 1, "message": {"role": "user", "content": [block]}})))
    }

    fn chunk(seq: i64, step: i64, index: i64, delta: &str) -> Value {
        entry(seq, "assistant/chunk", json!({"turn": 1, "step": step, "chunk": {"type": "text-delta", "index": index, "text": delta}}))
    }

    async fn rig(history: Vec<Value>) -> World {
        let w = world(vec![listed("list_idle")]).await;
        w.stub.with(|g| g.history = history);
        w
    }

    async fn read(w: &World, args: Value) -> Value {
        let mut args = args;
        args["session_id"] = json!(R9);
        w.s.read(&args, &Who::default()).await.unwrap()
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
            "agent" => format!("agent:{}|{}|{}", s("event"), s("title"), s("text")),
            kind => format!("{kind}:{}", s("text")),
        }
    }

    #[tokio::test]
    async fn paging_backward_reassembles_the_forward_reading() {
        let mut log = vec![entry(0, "permission/preset", json!({"preset": "x"}))];
        for n in 0..30 {
            let base = 10 * n + 1;
            log.push(user(base, &format!("question {n}")));
            log.push(entry(base + 1, "request/header", json!({"header": {"config": {"model": "m"}}})));
            log.push(chunk(base + 2, 1, 0, "looking"));
            log.push(assistant(base + 3, 1, json!([{"type": "reasoning", "text": "hm"}, {"type": "text", "text": "looking"}, {"type": "tool-call", "id": format!("c{n}"), "name": "bash", "arguments": "{}"}])));
            log.push(call(base + 4, &format!("c{n}"), "bash", json!({"command": "ls", "description": "list"})));
            log.push(result(base + 5, &format!("c{n}"), false, "out"));
        }
        let w = rig(log).await;
        let whole = read(&w, json!({"after": format!("{FORK}:0"), "limit": 200})).await;
        assert_eq!(ids(&whole).len(), 30 * 4);
        let mut behind = vec![];
        let mut page = read(&w, json!({"limit": 7})).await;
        assert_eq!(page["end"], whole["end"]);
        loop {
            behind.splice(0..0, ids(&page));
            let Some(start) = page["start"].as_str().map(str::to_string) else { break };
            page = read(&w, json!({"before": start, "limit": 7})).await;
        }
        assert_eq!(behind, ids(&whole));
    }

    #[tokio::test]
    async fn a_message_still_being_written_is_live_until_it_lands_and_then_shown_once() {
        let w = rig(vec![user(1, "go"), entry(2, "turn/start", json!({"turn": 1})), chunk(3, 1, 0, "hel"), chunk(4, 1, 0, "lo")]).await;
        let page = read(&w, json!({})).await;
        assert_eq!((ids(&page), page["state"].clone()), (vec!["1".to_string()], json!("busy")));
        assert_eq!(page["live"], json!([{"id": "a1.1.0", "kind": "text", "text": "hello"}]));
        w.stub.with(|g| {
            let message = assistant(6, 1, json!([{"type": "text", "text": "hello"}]));
            g.history.push(message);
            g.history.push(entry(7, "turn/end", json!({"turn": 1, "reason": {"kind": "completed"}})));
        });
        let next = read(&w, json!({"after": page["end"]})).await;
        assert_eq!((ids(&next), next["live"].clone(), next["state"].clone()), (vec!["a1.1.0".to_string()], json!([]), json!("idle")));
    }

    #[tokio::test]
    async fn a_cursor_that_no_longer_fits_is_stale() {
        let w = rig(vec![user(1, "first"), user(2, "second")]).await;
        let end = read(&w, json!({})).await["end"].as_str().unwrap().to_string();
        assert_eq!(end, format!("{FORK}:3"));
        for cursor in [format!("session-other:{}", 3), format!("{FORK}:4"), format!("{FORK}:-1"), "junk".into()] {
            for key in ["before", "after"] {
                let answer = read(&w, json!({key: cursor})).await;
                assert_eq!((answer["ok"].clone(), answer["code"].clone()), (json!(false), json!("stale_cursor")), "{key} {cursor}");
            }
        }
    }

    #[tokio::test]
    async fn each_event_maps_to_its_item_and_a_compaction_copy_is_not_shown_twice() {
        let plugin = |form: Option<&str>| match form {
            Some(f) => json!({"kind": "plugin", "plugin": "p", "form": f}),
            None => json!({"kind": "plugin", "plugin": "hooks"}),
        };
        let text = |t: &str| json!([{"type": "text", "text": t}]);
        let mut copy = user(40, "hello there");
        copy["event"]["surfaceOp"] = json!({"op": "replace", "start": 1, "end": 2});
        let w = rig(vec![
            said(1, plugin(Some("snapshot")), text("runtime context")),
            said(2, json!({"kind": "agent-instructions", "form": "instructions"}), text("instructions")),
            user(3, "hello there"),
            said(4, json!({"kind": "user"}), json!([{"type": "text", "text": "look"}, {"type": "image", "attachment": {"attachmentId": "att1", "mediaType": "image/png"}}])),
            user(5, "from channel@mizar: from sam jones@mizar [cc0a] (untrusted): do it"),
            user(6, "Your task, from the session lead/x (cc01):\n\nbuild it"),
            said(7, plugin(None), text("hook says hi")),
            assistant(8, 1, json!([{"type": "reasoning", "text": "hm"}, {"type": "text", "text": "answer"}, {"type": "tool-call", "id": "t1", "name": "bash", "arguments": "{}"}])),
            call(9, "t1", "bash", json!({"command": "ls -la", "description": "List the files"})),
            call(10, "t2", "mcp__awm__journal", json!({"verb": "inbox", "args": {}})),
            call(11, "t3", "read", json!({"file_path": "/a/b/c.rs"})),
            result(12, "t1", false, "out"),
            result(13, "t3", true, "nope"),
            entry(14, "compaction/end", json!({"compactionId": "c"})),
            copy,
            entry(41, "turn/end", json!({"turn": 1, "reason": {"kind": "aborted", "reason": {"kind": "user"}}})),
            entry(42, "turn/end", json!({"turn": 2, "reason": {"kind": "error", "error": {"message": "API down", "code": "X"}}})),
            entry(43, "turn/end", json!({"turn": 3, "reason": {"kind": "completed"}})),
            call(44, "t4", "mcp__awm__basic", json!({"verb": "file", "args": {"path": "/tmp/report.txt", "caption": "the report"}})),
            result(45, "t4", false, "shown"),
        ])
        .await;
        let page = read(&w, json!({"limit": 100})).await;
        let got: Vec<String> = page["items"].as_array().unwrap().iter().map(brief).collect();
        assert_eq!(got, [
            "user/person/-:hello there:0",
            "user/person/-:look:1",
            "user/agent/sam jones:do it:0",
            "user/agent/lead/x:build it:0",
            "user/system/-:hook says hi:0",
            "text:answer",
            "tool:bash|List the files",
            "tool:mcp__awm__journal|journal inbox",
            "tool:read|c.rs",
            "result:t1|false|out",
            "result:t3|true|nope",
            "notice:The conversation was compacted",
            "notice:Interrupted",
            "notice:API down",
            "file:-",
        ]);
        assert_eq!(ids(&page)[4..9], ["7", "a1.1.1", "t1", "t2", "t3"]);
        assert_eq!(page["items"][1]["images"], json!([{"ref": "att1", "mime": "image/png"}]));
        assert_eq!(page["items"][6]["input"], "ls -la");
        let file = page["items"].as_array().unwrap().iter().find(|i| i["kind"] == "file").unwrap();
        assert_eq!((file["path"].clone(), file["caption"].clone(), file["id"].clone()), (json!("/tmp/report.txt"), json!("the report"), json!("t4")));
    }

    #[test]
    fn the_task_is_the_first_todo_in_progress() {
        let todos = crate::sessions::card_todos(&json!([{"content": "a", "status": "completed"}, {"content": "b", "status": "in_progress"}, {"content": "c", "status": "in_progress"}]));
        assert_eq!((task_of(&json!(todos)), task_of(&json!([]))), (json!("b"), Value::Null));
    }

    #[tokio::test]
    async fn a_subagent_shows_when_it_starts_and_how_it_ends() {
        let settled = |seq: i64, child: &str, summary: &str, closing: Option<&str>| {
            let mut content = vec![json!({"type": "text", "text": summary})];
            match closing {
                Some(c) => content.extend([json!({"type": "text", "text": "Its closing message:"}), json!({"type": "text", "text": c})]),
                None => content.push(json!({"type": "text", "text": "It left no closing message."})),
            }
            said(seq, json!({"kind": "subagent-settled", "form": "notice", "summary": summary, "senderSessionId": child}), json!(content))
        };
        let w = rig(vec![
            call(1, "t1", "subagent", json!({"description": "Review it", "prompt": "p"})),
            result(2, "t1", false, "started subagent session-c1"),
            settled(3, "session-c1", "Background subagent session-c1 finished and will do no further work unless you send it more.", Some("All good.")),
            settled(4, "session-c2", "Background subagent session-c2 was stopped before it finished.", None),
            settled(5, "session-c2", "Background subagent session-c2 ran out of room before it finished.", None),
        ])
        .await;
        w.stub.with(|g| g.children = vec![json!({"kind": "child", "id": "session-c1", "mode": "continuable", "activity": "idle", "hasChildren": false, "label": "Review it"})]);
        let page = read(&w, json!({})).await;
        let items = page["items"].as_array().unwrap();
        assert_eq!((items[0]["agent"].clone(), items[1]["launched"].clone()), (json!(true), json!(true)));
        assert_eq!(items[2..].iter().map(brief).collect::<Vec<_>>(), [
            "agent:finished|Review it|All good.",
            "agent:stopped|subagent|Background subagent session-c2 was stopped before it finished.",
            "agent:failed|subagent|Background subagent session-c2 ran out of room before it finished.",
        ]);
    }

    #[tokio::test]
    async fn the_tail_gives_state_model_effort_context_and_the_queue() {
        let header = entry(3, "request/header", json!({"header": {"config": {"provider": "p", "model": "deepseek/x", "reasoningEffort": "high"}}}));
        let w = rig(vec![user(1, "go"), entry(2, "turn/start", json!({"turn": 1})), header]).await;
        w.stub.with(|g| g.projections = json!({"contextPressure": {"pressureTokens": 15886, "projectedTokens": 16205, "contextWindow": 1048576}}));
        let queue = json!({"type": "server-request", "method": "session/queue", "payload": {"sessionId": FORK, "items": [
            {"id": "q1", "placement": "queued", "message": {"role": "user", "content": [{"type": "text", "text": "from lead/x@mizar [cc0a]: and this"}]}}]}});
        w.s.lifecycle.frame(&queue);
        let page = read(&w, json!({})).await;
        assert_eq!((page["state"].clone(), page["model"].clone(), page["effort"].clone()), (json!("busy"), json!("deepseek/x"), json!("high")));
        assert_eq!(page["context"], json!({"used": 16205, "limit": 1048576}));
        assert_eq!((page["queued"][0]["text"].clone(), page["queued"][0]["from"].clone(), page["queued"][0]["sender"].clone()), (json!("and this"), json!("agent"), json!("lead/x")));
        w.stub.with(|g| g.projections = Value::Null);
        assert_eq!(read(&w, json!({})).await["context"], Value::Null, "where the store does not say, null");
    }

    #[tokio::test]
    async fn following_wakes_on_a_frame_and_returns_for_a_queue_or_an_item() {
        let w = rig(vec![user(1, "first")]).await;
        let end = read(&w, json!({})).await["end"].clone();
        let started = std::time::Instant::now();
        let frame = |method: &str, items: Value| json!({"type": "server-request", "method": method, "payload": {"sessionId": FORK, "items": items}});
        let (page, ()) = tokio::join!(read(&w, json!({"after": end, "wait_s": 20})), async {
            sleep(Duration::from_millis(200)).await;
            let queued = json!([{"id": "q1", "placement": "queued", "message": {"role": "user", "content": [{"type": "text", "text": "next"}]}}]);
            w.s.lifecycle.frame(&frame("session/queue", queued));
        });
        assert_eq!((page["items"].clone(), page["queued"][0]["text"].clone()), (json!([]), json!("next")));
        let end = page["end"].clone();
        let (page, ()) = tokio::join!(read(&w, json!({"after": end, "wait_s": 20})), async {
            sleep(Duration::from_millis(200)).await;
            w.stub.with(|g| g.history.push(user(2, "second")));
            w.s.lifecycle.frame(&frame("session/event", json!([])));
        });
        assert_eq!(ids(&page), ["2"]);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn another_node_reads_no_private_session_and_none_this_node_cannot_place() {
        let marked = |p: &str| p.starts_with("/secret");
        let project = |p: &str, s: Option<&str>| p == "hush" && s.is_none_or(|s| s == "a");
        let hides = |row: Value| private(&row, marked, project);
        assert!(hides(json!({"cwd": "/secret/work", "project": null})));
        assert!(hides(json!({"cwd": "/open", "project": "hush", "scope": "a"})));
        assert!(hides(json!({"cwd": null, "project": null})), "a session with no place counts as private");
        assert!(!hides(json!({"cwd": "/open", "project": "p", "scope": "s"})));
    }

    #[tokio::test]
    async fn a_session_this_node_cannot_place_gives_a_peer_nothing_and_its_own_node_everything() {
        let mut unplaced = listed("list_idle");
        unplaced["cwd"] = Value::Null;
        let w = world(vec![unplaced]).await;
        w.stub.with(|g| g.history = vec![user(1, "hello")]);
        let args = json!({"session_id": R9});
        let peer = w.s.read(&args, &Who { peer: true, ..Who::default() }).await.unwrap();
        assert_eq!((peer["ok"].clone(), peer["error"].clone()), (json!(false), json!("no such session here for another node")));
        assert_eq!(ids(&w.s.read(&args, &Who::default()).await.unwrap()), ["1"]);
    }
}
