//! The `work`, `work_output` and `work_stop` verbs: a session's todos, its subagents and its
//! background commands.
//!
//! A launch is in the transcript, an end is a `<task-notification>` there, and the job record's
//! `fan` lists what runs now. A command's output is a file under the session's temp folder. A
//! command is stopped only through the process group that writes that file, and only when that
//! group's leader is a child of the session's own process.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use awm_harness::claude::home::ClaudeHome;
use awm_harness::claude::records;
use regex::bytes::Regex as BytesRegex;
use regex::Regex;
use serde_json::{json, Value};
use tokio::time::Instant;

use crate::hook_report::{task_items, todowrite_items};
use crate::plan::{tail_lines, TAIL_REACH, TAIL_START};
use crate::read::Wake;
use crate::transcript::{stamp_ms, str_of, truthy};

const ENDED_KEPT: usize = 20;
const OUTPUT_PAGE: u64 = 64 * 1024;
const MAX_WAIT_S: u64 = 25;
const DETAIL_MAX: usize = 300;
const STOP_WAIT: Duration = Duration::from_secs(5);

static WORTH_PARSING: LazyLock<BytesRegex> =
    LazyLock::new(|| BytesRegex::new(r#"run_in_background|<task-notification>|in background with ID|agentId: |"name":"TaskUpdate"|Task #\d+ created|Updated task #"#).expect("valid regex"));
static LAUNCHED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"background with ID: (\w+)|agentId: (\w+)").expect("valid regex"));
static NOTE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<task-id>([^<]*)</task-id>").expect("valid regex"));
static NOTE_STATUS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<status>([^<]*)</status>").expect("valid regex"));
pub fn is_safe_id(id: &str) -> bool {
    SAFE_ID.is_match(id)
}

/// A command that a signal ended is reported as failed, with its exit code in the summary.
static SIGNALLED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"exit code (143|137)\b").expect("valid regex"));
static SAFE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9_-]{1,64}\z").expect("valid regex"));

/// The session whose work is asked for.
pub struct Session<'a> {
    pub home: &'a ClaudeHome,
    pub uuid: &'a str,
    pub transcript: Option<&'a Path>,
    pub job: Option<&'a str>,
    /// The live process of the session, which is None for a stopped one.
    pub pid: Option<u32>,
}

impl Session<'_> {
    fn told(&self) -> Scan {
        self.transcript.map(scan).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Work {
    pub id: String,
    pub kind: &'static str,
    pub title: String,
    pub detail: String,
    pub state: &'static str,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub can_stop: bool,
}

impl Work {
    fn json(&self) -> Value {
        json!({"id": self.id, "kind": self.kind, "title": self.title, "detail": self.detail, "state": self.state,
               "started_at": self.started_at, "ended_at": self.ended_at, "can_stop": self.can_stop})
    }
}

// --- todos ---------------------------------------------------------------------

/// The newest `TodoWrite` list of the transcript.
fn todowrite_list(path: &Path) -> Vec<Value> {
    let Ok(mut file) = File::open(path) else { return vec![] };
    let Ok(size) = file.metadata().map(|m| m.len()) else { return vec![] };
    let mut window = TAIL_START;
    loop {
        let Ok((lines, whole)) = tail_lines(&mut file, size, window) else { return vec![] };
        let found = lines.iter().rev().filter(|l| l.contains("\"TodoWrite\"")).find_map(|l| {
            let entry: Value = serde_json::from_str(l).ok()?;
            let blocks = entry.pointer("/message/content")?.as_array()?;
            let call = blocks.iter().rev().find(|b| str_of(b.get("name")) == "TodoWrite")?;
            Some(todowrite_items(call.pointer("/input/todos")))
        });
        match found {
            Some(items) => return items,
            None if whole || window >= TAIL_REACH => return vec![],
            None => window *= 4,
        }
    }
}

/// The session's todo list: the task files when it keeps any, else the task list of its transcript,
/// else its last `TodoWrite`. Claude Code deletes the files when it completes the last task.
fn todos(s: &Session, told: &[Value]) -> Vec<Value> {
    let mut items = task_items(&s.home.root, s.uuid);
    if items.is_empty() {
        items = told.to_vec();
    }
    if items.is_empty() {
        items = s.transcript.map(todowrite_list).unwrap_or_default();
    }
    todo_rows(&items)
}

fn todo_rows(items: &[Value]) -> Vec<Value> {
    items
        .iter()
        .filter(|t| str_of(t.get("status")) != "deleted")
        .map(|t| json!({"id": str_of(t.get("id")), "text": str_of(t.get("subject")), "state": str_of(t.get("status"))}))
        .collect()
}

// --- the transcript's account of the work ----------------------------------------

struct Launch {
    tool_use_id: String,
    tool: String,
    input: Value,
    at: i64,
}

#[derive(Default)]
struct Scan {
    launches: Vec<Launch>,
    /// A launch's work id, by the id of its call.
    ids: HashMap<String, String>,
    /// How work ended, by its id: the notification's status, and when.
    ended: HashMap<String, (String, i64)>,
    tasks: Vec<Value>,
    /// The finished lists that a newer one replaced, oldest first.
    earlier: Vec<Vec<Value>>,
    /// The `TaskUpdate` calls that have no result yet, by the id of the call.
    updates: HashMap<String, Value>,
}

impl Scan {
    /// A task made after every other one is completed starts a new list, as Claude Code does.
    fn create(&mut self, task: &Value) {
        if !self.tasks.is_empty() && self.tasks.iter().all(|t| t["status"] == "completed") {
            self.earlier.push(std::mem::take(&mut self.tasks));
        }
        self.tasks.push(json!({"id": task["id"], "subject": task["subject"], "status": "pending"}));
    }

    fn update(&mut self, call: &Value) {
        if call["status"] == "deleted" {
            self.tasks.retain(|t| t["id"] != call["taskId"]);
        }
        for task in self.tasks.iter_mut().filter(|t| t["id"] == call["taskId"]) {
            for key in ["subject", "status"] {
                if call[key].is_string() {
                    task[key] = call[key].clone();
                }
            }
        }
    }
}

/// The task list that the transcript at `path` tells of, after the `TaskUpdate` call `last`.
pub(crate) fn told_tasks(path: &Path, last: &Value) -> Vec<Value> {
    let mut scan = scan(path);
    scan.update(last);
    scan.tasks
}

fn scan_entry(scan: &mut Scan, entry: &Value) {
    let at = stamp_ms(entry.as_object().unwrap_or(&serde_json::Map::new()));
    match str_of(entry.get("type")) {
        "assistant" => {
            for block in entry.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
                let input = block.get("input").cloned().unwrap_or(Value::Null);
                if block["name"] == "TaskUpdate" {
                    scan.updates.insert(str_of(block.get("id")).into(), input);
                    continue;
                }
                let background = input.get("run_in_background").is_some_and(|v| truthy(Some(v)) || v == "true");
                if str_of(block.get("type")) == "tool_use" && background {
                    scan.launches.push(Launch { tool_use_id: str_of(block.get("id")).into(), tool: str_of(block.get("name")).into(), input, at });
                }
            }
        }
        "user" => {
            let content = entry.pointer("/message/content");
            let text = match content {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(blocks)) => blocks.iter().filter(|b| str_of(b.get("type")) == "text").map(|b| str_of(b.get("text"))).collect::<Vec<_>>().join("\n"),
                _ => String::new(),
            };
            if text.starts_with("<task-notification>") {
                if let (Some(id), Some(status)) = (NOTE_ID.captures(&text), NOTE_STATUS.captures(&text)) {
                    let status = if SIGNALLED.is_match(&text) { "killed" } else { &status[1] };
                    scan.ended.insert(id[1].to_string(), (status.to_string(), at));
                }
            }
            for block in content.and_then(Value::as_array).into_iter().flatten().filter(|b| str_of(b.get("type")) == "tool_result") {
                if let Some(task) = entry.pointer("/toolUseResult/task").filter(|t| t["id"].is_string() && t["subject"].is_string()) {
                    scan.create(task);
                }
                if let Some(call) = scan.updates.remove(str_of(block.get("tool_use_id"))) {
                    if entry.pointer("/toolUseResult/success") == Some(&Value::Bool(true)) {
                        scan.update(&call);
                    }
                }
                let said = match block.get("content") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Array(parts)) => parts.iter().map(|p| str_of(p.get("text"))).collect::<Vec<_>>().join("\n"),
                    _ => continue,
                };
                if let Some(found) = LAUNCHED.captures(&said) {
                    let id = found.get(1).or_else(|| found.get(2)).map_or("", |m| m.as_str());
                    scan.ids.insert(str_of(block.get("tool_use_id")).into(), id.into());
                }
            }
        }
        _ => {}
    }
}

/// Reads the transcript once, parsing only the lines that can hold a launch, an end or a task.
fn scan(path: &Path) -> Scan {
    let mut out = Scan::default();
    let Ok(file) = File::open(path) else { return out };
    let (mut reader, mut line) = (BufReader::with_capacity(1 << 20, file), Vec::new());
    while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        if WORTH_PARSING.is_match(&line) {
            if let Ok(entry) = serde_json::from_slice::<Value>(&line) {
                scan_entry(&mut out, &entry);
            }
        }
        line.clear();
    }
    out
}

// --- the job record and the subagent folder --------------------------------------

struct Fan {
    id: String,
    kind: String,
    label: String,
    started: Option<i64>,
}

/// What the job record says runs now, or None when the session has no record.
fn fan(s: &Session) -> Option<Vec<Fan>> {
    let state = records::read_json(&s.home.job_state(s.job?));
    let rows = state.get("fan")?.as_array()?;
    Some(
        rows.iter()
            .filter(|r| matches!(str_of(r.get("kind")), "shell" | "agent"))
            .map(|r| Fan {
                id: str_of(r.get("id")).into(),
                kind: str_of(r.get("kind")).into(),
                label: str_of(r.get("label")).into(),
                started: r.get("startedAt").and_then(Value::as_i64).filter(|t| *t > 0),
            })
            .collect(),
    )
}

fn ms(time: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    let since = time.ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(since.as_millis() as i64)
}

fn first_stamp(path: &Path) -> Option<i64> {
    let mut head = vec![0; 256 * 1024];
    let n = File::open(path).ok()?.read(&mut head).ok()?;
    let line = head[..n].split(|b| *b == b'\n').next()?;
    stamp_ms(serde_json::from_slice::<Value>(line).ok()?.as_object()?).into()
}

fn subagents_dir(transcript: &Path) -> PathBuf {
    transcript.with_extension("").join("subagents")
}

/// Where a command's output is written: the session's folder under the temp directory.
fn tasks_dir(transcript: &Path, uuid: &str) -> Option<PathBuf> {
    let slug = transcript.parent()?.file_name()?;
    // SAFETY: getuid has no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    Some(PathBuf::from(format!("/tmp/claude-{uid}")).join(slug).join(uuid).join("tasks"))
}

fn cut(text: &str) -> String {
    text.lines().next().unwrap_or_default().chars().take(DETAIL_MAX).collect()
}

fn ended_state(status: &str) -> &'static str {
    match status {
        "completed" => "done",
        "failed" | "error" => "failed",
        _ => "stopped",
    }
}

/// How many subagents run now, from the job record, or without one from the subagents' own marks.
/// Cheaper than [`list`], which reads the whole transcript.
pub fn running_agents(s: &Session) -> usize {
    // The record of a stopped session still lists what ran when it stopped.
    if s.pid.is_none() {
        return 0;
    }
    if let Some(fan) = fan(s) {
        return fan.iter().filter(|f| f.kind == "agent").count();
    }
    let Some(dir) = s.transcript.map(subagents_dir) else { return 0 };
    let marks = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(".meta.json"));
    marks.filter(|p| !truthy(records::read_json(p).get("finished"))).count()
}

// --- the list ----------------------------------------------------------------------

/// All running work, then the newest [`ENDED_KEPT`] that ended.
fn list(s: &Session, found: &Scan) -> Vec<Work> {
    let fan = fan(s);
    let mut by_id: HashMap<String, Work> = HashMap::new();
    let mut order = Vec::new();
    fn put(by_id: &mut HashMap<String, Work>, order: &mut Vec<String>, w: Work) {
        if !by_id.contains_key(&w.id) {
            order.push(w.id.clone());
        }
        by_id.insert(w.id.clone(), w);
    }
    let base = |id: &str, kind| Work { id: id.into(), kind, title: id.into(), detail: String::new(), state: "running", started_at: None, ended_at: None, can_stop: false };
    for l in &found.launches {
        let Some(id) = found.ids.get(&l.tool_use_id) else { continue };
        let kind = if matches!(l.tool.as_str(), "Agent" | "Task") { "agent" } else { "task" };
        let say = |key: &str| l.input.get(key).and_then(Value::as_str).unwrap_or_default();
        let title = if say("description").is_empty() { cut(say("command")) } else { cut(say("description")) };
        let detail = if kind == "agent" { cut(say("prompt")) } else { cut(say("command")) };
        put(&mut by_id, &mut order, Work { title: if title.is_empty() { id.clone() } else { title }, detail, started_at: Some(l.at), ..base(id, kind) });
    }
    if let Some(dir) = s.transcript.map(subagents_dir) {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_prefix("agent-").and_then(|n| n.strip_suffix(".meta.json")) else { continue };
            let meta = records::read_json(&entry.path());
            let log = dir.join(format!("agent-{id}.jsonl"));
            let known = by_id.get(id).cloned().unwrap_or_else(|| base(id, "agent"));
            let finished = truthy(meta.get("finished"));
            let description = str_of(meta.get("description"));
            put(&mut by_id, &mut order, Work {
                title: if known.title == id && !description.is_empty() { cut(description) } else { known.title.clone() },
                detail: if known.detail.is_empty() { str_of(meta.get("agentType")).into() } else { known.detail.clone() },
                started_at: known.started_at.or_else(|| first_stamp(&log)),
                ended_at: finished.then(|| ms(std::fs::metadata(&log).and_then(|m| m.modified()))).flatten(),
                state: if finished { "done" } else { "running" },
                ..known
            });
        }
    }
    for f in fan.iter().flatten() {
        let known = by_id.get(&f.id).cloned().unwrap_or_else(|| base(&f.id, if f.kind == "agent" { "agent" } else { "task" }));
        put(&mut by_id, &mut order, Work { title: if known.title == f.id { cut(&f.label) } else { known.title.clone() }, started_at: known.started_at.or(f.started), ..known });
    }
    let live: HashSet<&str> = fan.iter().flatten().map(|f| f.id.as_str()).collect();
    let mut all: Vec<Work> = order.iter().filter_map(|id| by_id.remove(id)).collect();
    for w in &mut all {
        let note = found.ended.get(&w.id);
        w.ended_at = note.map(|n| n.1).or(w.ended_at);
        let running = match (&fan, note) {
            (_, Some(_)) => false,
            (Some(_), None) => live.contains(w.id.as_str()),
            (None, None) => s.pid.is_some() && w.state == "running",
        };
        w.state = match (note, running) {
            (Some((status, _)), _) => ended_state(status),
            (None, true) => "running",
            (None, false) if w.state == "done" => "done",
            (None, false) => "stopped",
        };
        if w.state != "running" && w.ended_at.is_none() {
            w.ended_at = w.started_at;
        }
    }
    let (mut running, mut ended): (Vec<Work>, Vec<Work>) = all.into_iter().partition(|w| w.state == "running");
    running.sort_by_key(|w| w.started_at);
    ended.sort_by_key(|w| std::cmp::Reverse(w.ended_at));
    ended.truncate(ENDED_KEPT);
    let wanted: HashSet<PathBuf> = running.iter().filter(|w| w.kind == "task").filter_map(|w| output_path(s, &w.id)).collect();
    let holders = holders_of(&wanted);
    for w in &mut running {
        w.can_stop = w.kind == "task" && output_path(s, &w.id).is_some_and(|p| stop_target(s.pid, holders.get(&p)).is_some());
    }
    running.extend(ended);
    running
}

/// The `work` verb's answer.
pub fn answer(s: &Session) -> Value {
    let found = s.told();
    let earlier: Vec<_> = found.earlier.iter().rev().map(|l| todo_rows(l)).collect();
    json!({"ok": true, "todos": todos(s, &found.tasks), "earlier": earlier, "work": list(s, &found).iter().map(Work::json).collect::<Vec<_>>()})
}

// --- output ------------------------------------------------------------------------

fn output_path(s: &Session, id: &str) -> Option<PathBuf> {
    let path = tasks_dir(s.transcript?, s.uuid)?.join(format!("{id}.output"));
    path.is_file().then_some(path)
}

fn output_slice(path: &Path, after: Option<u64>) -> std::io::Result<Result<(String, u64, bool), ()>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let (mut from, skipped) = match after {
        Some(a) if a > size => return Ok(Err(())),
        Some(a) => (a, false),
        None => (size.saturating_sub(OUTPUT_PAGE), size > OUTPUT_PAGE),
    };
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.take(OUTPUT_PAGE).read_to_end(&mut bytes)?;
    // A cut can land inside a character at either edge.
    let lead = bytes.iter().take(3).take_while(|b| (**b & 0xC0) == 0x80).count();
    if after.is_none() {
        bytes.drain(..lead);
        from += lead as u64;
    }
    let valid = match std::str::from_utf8(&bytes) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => bytes.len(),
    };
    bytes.truncate(valid);
    Ok(Ok((String::from_utf8_lossy(&bytes).into_owned(), from + valid as u64, skipped)))
}

/// A command's output after the byte `after`, waiting up to `wait` for more or for its end.
pub async fn output(s: &Session<'_>, id: &str, after: Option<u64>, wait: Duration) -> Value {
    if !SAFE_ID.is_match(id) {
        return json!({"ok": false, "error": "no such work"});
    }
    let Some(path) = output_path(s, id) else { return json!({"ok": false, "error": "that work has no output file"}) };
    let deadline = Instant::now() + wait.min(Duration::from_secs(MAX_WAIT_S));
    let watches: Vec<(PathBuf, String)> = [
        path.parent().map(|d| (d.to_path_buf(), format!("{id}.output"))),
        s.job.map(|j| (s.home.jobs().join(j), "state.json".to_string())),
        s.transcript.and_then(|t| Some((t.parent()?.to_path_buf(), t.file_name()?.to_string_lossy().into_owned()))),
    ]
    .into_iter()
    .flatten()
    .collect();
    let wake = if wait.is_zero() { None } else { Wake::new(&watches).ok() };
    loop {
        let read = {
            let path = path.clone();
            crate::verbs::blocking(move || output_slice(&path, after)).await
        };
        let (text, end, skipped) = match read {
            Ok(Ok(found)) => found,
            Ok(Err(())) => return json!({"ok": false, "code": "stale_cursor", "error": "the output is shorter than the cursor; read from the end again"}),
            Err(e) => return json!({"ok": false, "error": format!("could not read the output: {e}")}),
        };
        let done = list_state(s, id).await != Some("running");
        let more = after.is_some_and(|a| end > a) || (after.is_none() && !text.is_empty());
        let Some(wake) = wake.as_ref().filter(|_| !more && !done) else {
            return json!({"ok": true, "text": text, "end": end.to_string(), "done": done, "skipped": skipped});
        };
        if !wake.changed(deadline).await {
            return json!({"ok": true, "text": text, "end": end.to_string(), "done": false, "skipped": skipped});
        }
    }
}

async fn list_state(s: &Session<'_>, id: &str) -> Option<&'static str> {
    let (home, uuid, transcript, job, pid) = (s.home.clone(), s.uuid.to_string(), s.transcript.map(Path::to_path_buf), s.job.map(str::to_string), s.pid);
    let id = id.to_string();
    crate::verbs::blocking(move || {
        let s = Session { home: &home, uuid: &uuid, transcript: transcript.as_deref(), job: job.as_deref(), pid };
        list(&s, &s.told()).into_iter().find(|w| w.id == id).map(|w| w.state)
    })
    .await
}

// --- stopping ----------------------------------------------------------------------

/// The processes whose stdout or stderr is one of `files`.
fn holders_of(files: &HashSet<PathBuf>) -> HashMap<PathBuf, Vec<u32>> {
    let mut out: HashMap<PathBuf, Vec<u32>> = HashMap::new();
    if files.is_empty() {
        return out;
    }
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        for fd in ["1", "2"] {
            if let Ok(target) = std::fs::read_link(entry.path().join("fd").join(fd)) {
                if files.contains(&target) {
                    out.entry(target).or_default().push(pid);
                }
            }
        }
    }
    out
}

/// Parent and process group of `pid`.
fn family(pid: u32) -> Option<(u32, u32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat[stat.rfind(')')? + 2..].split(' ').skip(1);
    Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
}

/// The process group to stop: the one led by a child of the session's own process that holds the
/// command's output. A command the session did not start, or a group that is not its own, gives none.
fn stop_target(session_pid: Option<u32>, holders: Option<&Vec<u32>>) -> Option<u32> {
    let session = session_pid?;
    holders?.iter().copied().find(|pid| family(*pid) == Some((session, *pid)))
}

fn gone(pgid: u32) -> bool {
    // SAFETY: signal 0 only checks that the group exists.
    unsafe { libc::kill(-(pgid as i32), 0) != 0 }
}

/// Stop the command `id`: its process group gets SIGTERM, and SIGKILL if it outlives [`STOP_WAIT`].
pub async fn stop(s: &Session<'_>, id: &str) -> Value {
    if !SAFE_ID.is_match(id) {
        return json!({"ok": false, "error": "no such work"});
    }
    let (home, uuid, transcript, job, pid) = (s.home.clone(), s.uuid.to_string(), s.transcript.map(Path::to_path_buf), s.job.map(str::to_string), s.pid);
    let id = id.to_string();
    crate::verbs::blocking(move || {
        let s = Session { home: &home, uuid: &uuid, transcript: transcript.as_deref(), job: job.as_deref(), pid };
        let Some(work) = list(&s, &s.told()).into_iter().find(|w| w.id == id) else { return json!({"ok": false, "error": "no such work"}) };
        if work.state != "running" {
            return json!({"ok": false, "error": "that work is not running"});
        }
        if work.kind != "task" {
            return json!({"ok": true, "stopped": false, "unsupported": true, "reason": "a subagent cannot be stopped from outside its session"});
        }
        let Some(out) = output_path(&s, &id) else { return json!({"ok": true, "stopped": false, "unsupported": true, "reason": "the command's output file is gone"}) };
        let holders = holders_of(&HashSet::from([out.clone()]));
        let Some(pgid) = stop_target(pid, holders.get(&out)) else {
            return json!({"ok": true, "stopped": false, "unsupported": true, "reason": "no process group of this session holds the command's output"});
        };
        // SAFETY: `pgid` is a process group this session's own child leads, found just above.
        unsafe { libc::kill(-(pgid as i32), libc::SIGTERM) };
        let deadline = std::time::Instant::now() + STOP_WAIT;
        while !gone(pgid) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        if !gone(pgid) {
            // SAFETY: the same group, still alive after the grace period.
            unsafe { libc::kill(-(pgid as i32), libc::SIGKILL) };
            std::thread::sleep(Duration::from_millis(300));
        }
        json!({"ok": true, "stopped": gone(pgid)})
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(v: Value) -> String {
        format!("{v}\n")
    }

    #[test]
    fn work_comes_from_launches_notes_and_the_job_record() {
        let dir = tempfile::tempdir().unwrap();
        let home = ClaudeHome::at(dir.path().join("claude"), dir.path().join("claude.json"));
        let slug = home.projects().join("-w");
        std::fs::create_dir_all(&slug).unwrap();
        let transcript = slug.join("s1.jsonl");
        let tool = |id: &str, name: &str, input: Value| json!({"type": "assistant", "timestamp": "2026-01-01T00:00:01.000Z",
            "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}});
        let result = |id: &str, text: &str| json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": text}]}});
        let note = |id: &str, status: &str| json!({"type": "user", "timestamp": "2026-01-01T00:05:00.000Z",
            "message": {"content": format!("<task-notification>\n<task-id>{id}</task-id>\n<status>{status}</status>\n</task-notification>")}});
        let lines = [
            tool("c1", "Bash", json!({"command": "make all", "description": "Build it", "run_in_background": true})),
            result("c1", "Command running in background with ID: bg1. Output is being written to: /x"),
            tool("c2", "Bash", json!({"command": "sleep 9", "run_in_background": true})),
            result("c2", "Command running in background with ID: bg2. Output is being written to: /x"),
            tool("c3", "Agent", json!({"description": "Look around", "prompt": "do it", "run_in_background": "true"})),
            result("c3", "Async agent launched.\nagentId: ag1 (internal)"),
            note("bg1", "failed"),
            json!({"type": "user", "message": {"content": "<task-notification>\n<task-id>bg2</task-id>\n<status>failed</status>\n<summary>Background command \"x\" failed with exit code 143</summary>\n</task-notification>"}}),
        ];
        std::fs::write(&transcript, lines.map(line).concat()).unwrap();
        let job = home.jobs().join("j1");
        std::fs::create_dir_all(&job).unwrap();
        std::fs::write(job.join("state.json"), json!({"fan": [
            {"id": "bg2", "kind": "shell", "label": "sleep 9", "startedAt": 5},
            {"id": "ag1", "kind": "agent", "label": "Look around"},
            {"id": "todo:1", "kind": "todo", "label": "x"}]}).to_string()).unwrap();
        let s = Session { home: &home, uuid: "s1", transcript: Some(&transcript), job: Some("j1"), pid: Some(1) };
        let got: Vec<(String, &str, &str, String)> = list(&s, &s.told()).into_iter().map(|w| (w.id, w.kind, w.state, w.title)).collect();
        assert_eq!(got, [
            ("ag1".into(), "agent", "running", "Look around".into()),
            ("bg1".into(), "task", "failed", "Build it".into()),
            ("bg2".into(), "task", "stopped", "sleep 9".into()),
        ]);
        assert!(list(&s, &s.told()).iter().all(|w| !w.can_stop), "no process holds these outputs");
        assert_eq!((running_agents(&s), running_agents(&Session { pid: None, ..s })), (1, 0));
    }

    #[test]
    fn a_finished_task_list_comes_from_the_transcript_until_a_new_one_starts() {
        let dir = tempfile::tempdir().unwrap();
        let home = ClaudeHome::at(dir.path().join("claude"), dir.path().join("claude.json"));
        let transcript = dir.path().join("s1.jsonl");
        let create = |id: &str, subject: &str| line(json!({"type": "user", "toolUseResult": {"task": {"id": id, "subject": subject}},
            "message": {"content": [{"type": "tool_result", "tool_use_id": format!("c{id}"), "content": format!("Task #{id} created successfully: {subject}")}]}}));
        let update = |call: &str, input: Value, ok: bool| {
            let said = format!("Updated task #{}", str_of(input.get("taskId")));
            line(json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": call, "name": "TaskUpdate", "input": input}]}}))
                + &line(json!({"type": "user", "toolUseResult": {"success": ok}, "message": {"content": [{"type": "tool_result", "tool_use_id": call, "content": said}]}}))
        };
        let done = |call: &str, id: &str| update(call, json!({"taskId": id, "status": "completed"}), true);
        let mut told = [
            create("1", "a"), create("2", "b"), create("3", "c"),
            update("u1", json!({"taskId": "2", "status": "deleted"}), true),
            update("u2", json!({"taskId": "3", "subject": "c, renamed"}), true),
            update("u3", json!({"taskId": "3", "status": "deleted"}), false),
            done("u4", "1"), done("u5", "3"),
        ].concat();
        std::fs::write(&transcript, &told).unwrap();
        let s = Session { home: &home, uuid: "s1", transcript: Some(&transcript), job: None, pid: None };
        let shown = |s: &Session| answer(s)["todos"].as_array().unwrap().iter().map(|t| format!("{} {} {}", str_of(t.get("id")), str_of(t.get("text")), str_of(t.get("state")))).collect::<Vec<_>>();
        assert_eq!(shown(&s), ["1 a completed", "3 c, renamed completed"]);
        told += &create("4", "d");
        std::fs::write(&transcript, &told).unwrap();
        assert_eq!(shown(&s), ["4 d pending"], "a new list takes its place");
        assert_eq!(answer(&s)["earlier"], json!([[{"id": "1", "text": "a", "state": "completed"}, {"id": "3", "text": "c, renamed", "state": "completed"}]]));
        let files = home.root.join("tasks/s1");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("4.json"), json!({"id": "4", "subject": "d", "status": "in_progress"}).to_string()).unwrap();
        assert_eq!(shown(&s), ["4 d in_progress"], "the files come first");
    }

    #[test]
    fn only_a_group_led_by_a_child_of_the_session_is_stopped() {
        let me = std::process::id();
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = other.id();
        assert_eq!(stop_target(Some(me), Some(&vec![pid])), None, "a child that leads no group of its own");
        assert_eq!(stop_target(Some(1), Some(&vec![pid])), None, "not the session's child");
        assert_eq!(stop_target(None, Some(&vec![pid])), None);
        other.kill().unwrap();
        other.wait().unwrap();
    }

    #[test]
    fn output_pages_end_on_a_whole_character() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("o.output");
        std::fs::write(&path, "tick 1\nüber\n").unwrap();
        let (text, end, skipped) = output_slice(&path, None).unwrap().unwrap();
        assert_eq!((text.as_str(), end, skipped), ("tick 1\nüber\n", 13, false));
        let (text, end, _) = output_slice(&path, Some(7)).unwrap().unwrap();
        assert_eq!((text.as_str(), end), ("über\n", 13));
        assert!(output_slice(&path, Some(99)).unwrap().is_err());
    }
}
