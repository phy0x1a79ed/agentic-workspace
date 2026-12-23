//! dsh's side of harness@1 (harness-contract.md § dsh): the fork's sessions.
//!
//! A fork session id is `session-<uuid>`, and its R9 id is `ds` plus the 32 hex digits of that
//! UUID. A verb the fork cannot serve answers `unsupported`. What the fork does not keep, such as
//! who started a session or whether it is retired, lives in dsh's own record of it (`records.rs`).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use awm_harness::contract::keys::Keys;
use awm_harness::contract::{self, HarnessEvent, Kind, Reporter};
use awm_harness::hooks::start::scope_of;
use awm_plugin_sdk::ids::{Name, Platform, SessionId};
use awm_projects::Projects;
use serde_json::{json, Map, Value};

use crate::read::from_person;
use crate::brief::{self, Place};
use crate::catalogue::Catalogue;
use crate::fork::{Fork, ForkError};
use crate::lifecycle::{Lifecycle, Seen};
use crate::paths::Paths;
use crate::read;
use crate::records::{Phase, Record, Records};
use crate::waiting::{Ask, Waiting};

pub const PLATFORM: &str = Platform::DeepSeek.code();
pub const NAME: &str = "DeepSeek harness";
/// How long a command waits for the session's turn to end before it runs.
pub const IDLE_WAIT: Duration = Duration::from_secs(1800);
pub const POLL: Duration = Duration::from_secs(2);
/// The one permission a start may ask for: reflection passes `plan` and nothing else.
const PERMISSIONS: [&str; 1] = ["plan"];

/// What `resolve` and `mcp` read of other processes. The live one is `/proc`; tests pass a fake.
pub trait Procs: Send + Sync {
    /// The parent pid, 0 when unreadable.
    fn ppid(&self, pid: u32) -> u32;
    /// The processes under `root` that run an awm MCP server.
    fn mcp_servers(&self, root: u32) -> Vec<u32>;
}

pub struct ProcFs;

impl Procs for ProcFs {
    fn ppid(&self, pid: u32) -> u32 {
        awm_plugin_sdk::procfs::ppid(pid).unwrap_or(0)
    }

    fn mcp_servers(&self, root: u32) -> Vec<u32> {
        let kids = awm_plugin_sdk::procfs::children();
        awm_plugin_sdk::procfs::all_cmdlines()
            .into_iter()
            .filter(|(pid, argv)| {
                awm_plugin_sdk::procfs::subtree_contains(root, *pid, &kids)
                    && argv.iter().any(|a| a == "mcp")
                    && argv.first().is_some_and(|a| a.rsplit('/').next().is_some_and(|n| n.starts_with("awm")))
            })
            .map(|(pid, _)| pid)
            .collect()
    }
}

/// Who called a verb, from the call and never from its arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Who {
    pub session: Option<String>,
    pub name: Option<String>,
    /// Whether the caller runs on another node.
    pub peer: bool,
    /// The plugin `houston` made the call, for a person.
    pub houston: bool,
}

/// The R9 id of a fork id, or None when it holds no hex id.
pub fn r9(fork_id: &str) -> Option<String> {
    SessionId::canonical_of_native(Platform::DeepSeek, fork_id.strip_prefix("session-").unwrap_or(fork_id))
}

pub fn unsupported(what: &str) -> Value {
    contract::unsupported(format!("the DeepSeek harness cannot {what}"))
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn nonempty(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Where the fork keeps a session's transcript: `sessions/--<cwd as a slug>--/<session>/`.
pub fn transcript(home: &Path, cwd: &str, fork_id: &str) -> Option<std::path::PathBuf> {
    let slug = cwd.trim_start_matches('/').replace('/', "-");
    let file = home.join("sessions").join(format!("--{slug}--")).join(fork_id).join("session.jsonl.zstd");
    file.is_file().then_some(file)
}

/// The todo rows of a card from the fork's `{content, status}` list.
pub fn card_todos(todos: &Value) -> Vec<Value> {
    todos
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, t)| json!({"id": (i + 1).to_string(), "subject": t["content"], "status": t["status"]}))
        .collect()
}

fn secs(ms: Option<i64>) -> Option<f64> {
    ms.map(|ms| ms as f64 / 1000.0)
}

/// A `session.list` item as a harness@1 row, or None for an item with no R9 id. The fork lists
/// every conversation it ever kept, so one dsh has no record of is live only while it runs or waits.
pub fn row(item: &Value, rec: Option<&Record>, waiting: &Waiting, home: &Path) -> Option<Value> {
    let fork_id = item.get("sessionId").and_then(Value::as_str).unwrap_or("");
    let sid = r9(fork_id)?;
    let values = item.pointer("/projections/values").cloned().unwrap_or(Value::Null);
    let cwd = item.get("cwd").cloned().unwrap_or(Value::Null);
    let place = cwd.as_str().and_then(scope_of);
    let asks = waiting.of(fork_id);
    let running = truthy(item.get("running"));
    let stopped = match rec {
        Some(r) => r.phase.map_or_else(|| truthy(item.get("archived")), Phase::stopped),
        None => !running && asks.is_empty(),
    };
    let state = match () {
        _ if stopped => "stopped",
        _ if !asks.is_empty() => "waiting",
        _ if running => "busy",
        _ => "idle",
    };
    // A pending `/plan` holds from the session's next step.
    let planning = (values["plan"]["active"] == true) != (values["plan"]["pending"] == true);
    let parent = rec.and_then(|r| r.parent.clone()).or_else(|| nonempty(item.get("parentSessionId")).and_then(r9));
    let project = rec.and_then(|r| r.project.clone()).or_else(|| place.as_ref().map(|p| p.0.clone()));
    let scope = rec.and_then(|r| r.scope.clone()).or_else(|| place.as_ref().map(|p| p.1.clone()));
    Some(json!({
        "session_id": sid, "fork_session_id": fork_id, "job": null,
        "name": nonempty(values.get("title")),
        "kind": "web", "live": !stopped, "alive": !stopped, "pid": null,
        "state": state, "needs": asks.first().map(|p| p.needs()),
        "cwd": cwd, "project": project, "scope": scope,
        "started_at": rec.and_then(|r| secs(r.created_ms)), "active_at": secs(item.get("updatedAt").and_then(Value::as_i64)),
        "parent": parent, "preset": item.get("agentPreset").cloned().unwrap_or(Value::Null),
        "pinned": rec.is_some_and(|r| r.pinned), "started_by": rec.and_then(|r| r.started_by.clone()),
        "model": rec.and_then(|r| r.model.clone()), "effort": rec.and_then(|r| r.effort.clone()),
        "todos": card_todos(values.get("todos").unwrap_or(&Value::Null)),
        "plan_mode": !stopped && planning, "plan": values["plan"],
        "transcript": cwd.as_str().and_then(|c| transcript(home, c, fork_id)),
    }))
}

fn stopped_row(rec: &Record) -> Value {
    json!({"session_id": rec.session_id, "fork_session_id": rec.fork_session_id, "job": null, "name": rec.name,
           "kind": "web", "live": false, "alive": false, "pid": null, "state": "stopped", "needs": null,
           "cwd": rec.cwd, "project": rec.project, "scope": rec.scope, "parent": rec.parent, "preset": null,
           "started_at": secs(rec.created_ms), "active_at": null,
           "pinned": rec.pinned, "started_by": rec.started_by, "model": rec.model, "effort": rec.effort, "todos": [], "plan_mode": false, "transcript": null})
}

/// A session dsh holds while the fork is down. Its conversation sits on disk and the next prompt
/// brings it back, so claims on its worktree still hold: it counts as live, though nothing runs.
fn held_row(rec: &Record) -> Value {
    let mut row = stopped_row(rec);
    row["live"] = json!(!rec.phase.is_some_and(Phase::stopped));
    row
}

pub(crate) fn text_of(row: &Value, k: &str) -> String {
    row.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

pub struct Sessions {
    pub fork: Fork,
    pub procs: Box<dyn Procs>,
    pub reporter: Reporter,
    pub lifecycle: Arc<Lifecycle>,
    pub records: Arc<Records>,
    pub waiting: Arc<Waiting>,
    pub keys: Keys,
    pub catalogue: Arc<Catalogue>,
    pub paths: Paths,
    pub hub: awm_plugin_sdk::Hub,
    pub idle_wait: Duration,
    pub poll: Duration,
    /// How long a session that stops or replaces itself has to read the answer first.
    pub retire_delay: Duration,
    /// The follow-ups still owed, by ticket.
    pub tickets: Mutex<Vec<Value>>,
}

/// Every `session.list` item, page by page.
pub async fn list_all(fork: &Fork) -> Result<Vec<Value>, ForkError> {
    let (mut items, mut cursor) = (vec![], None::<String>);
    for _ in 0..50 {
        let payload = match &cursor {
            Some(c) => json!({"cursor": c}),
            None => json!({}),
        };
        let page = fork.rpc("session.list", payload).await?;
        items.extend(page.get("items").and_then(Value::as_array).cloned().unwrap_or_default());
        cursor = nonempty(page.get("nextCursor")).or_else(|| nonempty(page.get("cursor"))).map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    Ok(items)
}

/// The record a start makes of a session.
struct Started {
    fork_id: String,
    sid: String,
    cwd: String,
}

/// Everything a start asks for, checked before anything is created.
struct StartSpec {
    project: Option<String>,
    scope: Option<String>,
    lobby: bool,
    name: Option<String>,
    prompt: Option<String>,
    system_prompt: Option<String>,
    model: (String, &'static str),
    effort: Option<&'static str>,
    plan: bool,
    pin: bool,
    brief: bool,
    started_by: Option<String>,
    replaces: Option<String>,
    tags: Vec<String>,
    preset: Option<String>,
}

fn plain(part: &str) -> bool {
    !part.is_empty() && !part.starts_with('.') && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn flag(v: Option<&Value>, field: &str, default: bool) -> Result<bool, String> {
    match v {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("{field} must be true or false")),
    }
}

fn text_arg(v: Option<&Value>, field: &str) -> Result<Option<String>, String> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone()).filter(|s| !s.is_empty())),
        Some(_) => Err(format!("{field} must be a string")),
    }
}

impl Sessions {
    async fn all(&self) -> Result<Vec<Value>, ForkError> {
        let ticket = self.lifecycle.ticket();
        let items = list_all(&self.fork).await?;
        self.lifecycle.listed(ticket, &items);
        Ok(items)
    }

    fn row_of(&self, item: &Value) -> Option<Value> {
        let rec = r9(item.get("sessionId")?.as_str()?).and_then(|s| self.records.get(&s));
        row(item, rec.as_ref(), &self.waiting, &self.paths.home)
    }

    /// Every session: the fork's, and the retired ones it no longer lists.
    pub async fn rows(&self) -> Result<Vec<Value>, ForkError> {
        let mut rows: Vec<Value> = self.all().await?.iter().filter_map(|i| self.row_of(i)).collect();
        for rec in self.records.all().into_iter().filter(|r| r.phase == Some(Phase::Retired)) {
            if !rows.iter().any(|r| r["session_id"] == rec.session_id.as_str()) {
                rows.push(stopped_row(&rec));
            }
        }
        Ok(rows)
    }

    /// Every session dsh has a record of, for when the fork cannot answer.
    pub fn held_rows(&self) -> Vec<Value> {
        self.records.all().iter().map(held_row).collect()
    }

    pub async fn by_id(&self, session_id: &str) -> Result<Option<Value>, ForkError> {
        Ok(self.rows().await?.into_iter().find(|row| text_of(row, "session_id") == session_id))
    }

    /// Every live session whose whole name is `name`, any case.
    pub async fn named(&self, name: &str) -> Result<Vec<Value>, ForkError> {
        let Ok(name) = Name::new(name) else { return Ok(vec![]) };
        Ok(self.rows().await?.into_iter().filter(|row| row["live"] == true && name.matches(&text_of(row, "name"))).collect())
    }

    /// Who is calling, from a valid key and from nothing else. A key names its session. A caller
    /// with no valid key is the fork's own process or not dsh's, and a session id is no proof.
    pub async fn resolve(&self, pid: Option<i64>, key: Option<&str>, fork_pid: Option<u32>) -> Value {
        let owned = || {
            let (Some(mut pid), Some(root)) = (pid, fork_pid) else { return false };
            for _ in 0..64 {
                if pid <= 1 {
                    return false;
                }
                if pid as u32 == root {
                    return true;
                }
                pid = self.procs.ppid(pid as u32) as i64;
            }
            false
        };
        let untrusted = |why: &str| json!({"ok": true, "mine": true, "kind": "web", "session_id": null, "hosting": "web", "pid": fork_pid,
            "error": format!("{why}, so dsh cannot say which session called")});
        if let Some(key) = key.filter(|k| !k.is_empty()) {
            // Another harness's session may hold a dsh session's key. The process decides first.
            if pid.is_some() && !owned() {
                return json!({"ok": true, "mine": false});
            }
            return match self.keys.verify(key) {
                Some(subject) if subject.starts_with(PLATFORM) => match self.live_seen(subject).await {
                    Ok(Some(seen)) => json!({"ok": true, "mine": true, "kind": "web", "session_id": subject, "name": seen.name, "cwd": seen.cwd,
                        "hosting": "web", "fork_session_id": seen.fork_id, "parent": seen.parent, "pid": fork_pid, "mode": null}),
                    Ok(None) => untrusted("the key names a session that is not live"),
                    Err(e) => untrusted(&format!("the fork did not list its sessions ({e})")),
                },
                Some(_) => json!({"ok": true, "mine": false}),
                None if key.rsplit_once('.').is_some_and(|(s, _)| s.starts_with(PLATFORM)) || owned() => untrusted("the key did not verify"),
                None => json!({"ok": true, "mine": false}),
            };
        }
        if owned() {
            return untrusted("the call carries no session key");
        }
        json!({"ok": true, "mine": false})
    }

    /// What the lifecycle last saw of a live session. A session it has not seen is looked for in
    /// one listing, which also brings its view up to date.
    async fn live_seen(&self, sid: &str) -> Result<Option<Seen>, ForkError> {
        let fresh = |s: &Self| s.lifecycle.seen(sid).filter(|_| !s.records.get(sid).and_then(|r| r.phase).is_some_and(Phase::stopped));
        if let Some(seen) = fresh(self) {
            return Ok(Some(seen));
        }
        self.all().await?;
        Ok(fresh(self))
    }

    /// The row a verb names by `session_id`, or the caller's own session when it names none.
    pub async fn target(&self, args: &Value, who: &Who) -> Result<Value, ForkError> {
        let reference = contract::args::text(args.get("session_id")).or_else(|| who.session.clone());
        let Some(reference) = reference else { return Err(ForkError("name a session with session_id".into())) };
        self.by_id(&reference).await?.ok_or_else(|| ForkError(format!("no DeepSeek harness session matches '{reference}'")))
    }

    /// Page the conversation of the session `session_id` names, live or stopped. Another node
    /// reads nothing of a session a private mark covers.
    pub async fn read(&self, args: &Value, who: &Who) -> Result<Value, ForkError> {
        if contract::args::text(args.get("session_id")).is_none() {
            return Ok(contract::refusal("read needs a session_id"));
        }
        let request = match read::Request::parse(args) {
            Ok(request) => request,
            Err(why) => return Ok(contract::refusal(why)),
        };
        let row = self.target(args, who).await?;
        if let Some(refusal) = Self::barred(&row, who) {
            return Ok(refusal);
        }
        let Some(agent) = contract::args::text(args.get("agent")) else { return read::serve(self, &row, None, request).await };
        let Some((child, mode, running)) = self.child(&row, &agent).await? else { return Ok(contract::refusal(format!("no subagent {agent}"))) };
        let place = read::Child { parent: text_of(&row, "fork_session_id"), mode };
        let of_child = json!({"live": true, "state": if running { "busy" } else { "idle" }});
        read::serve(self, &of_child, Some((&child, &place)), request).await
    }

    /// The refusal for a session another node may not see: one a private mark covers, or this
    /// node cannot place.
    pub fn barred(row: &Value, who: &Who) -> Option<Value> {
        (who.peer && read::private(row, awm_plugin_sdk::privacy::hidden_path, awm_plugin_sdk::privacy::hidden))
            .then(|| contract::refusal("no such session here for another node"))
    }

    pub(crate) fn live(row: &Value) -> Result<(), ForkError> {
        match row["live"] == true {
            true => Ok(()),
            false => Err(ForkError(format!("{} is stopped; resume it first", text_of(row, "session_id")))),
        }
    }

    /// Note the model a prompt goes out on, and that its sections are due when it changed.
    async fn note_model(&self, row: &Value) {
        let fork_id = text_of(row, "fork_session_id");
        let Ok(models) = self.fork.rpc("session.models", json!({"sessionId": fork_id})).await else { return };
        let Some(model) = models.pointer("/current/model").and_then(Value::as_str) else { return };
        self.records.update(&text_of(row, "session_id"), &fork_id, |rec| {
            if rec.due.is_none() && rec.sent_model.as_deref().is_some_and(|m| m != model) {
                rec.due = Some("model".into());
            }
            rec.model = Some(model.to_string());
        });
    }

    async fn prompt(&self, row: &Value, text: &str) -> Result<(), ForkError> {
        self.note_model(row).await;
        let id = text_of(row, "fork_session_id");
        let send = || self.fork.rpc("session.prompt", json!({"sessionId": id, "mode": "queue", "content": [{"type": "text", "text": text}]}));
        // A prompt that arrives as the session unloads or moves is refused once with "send it again".
        match send().await {
            Err(e) if e.0.contains("agent-busy") && e.0.contains("send it again") => send().await.map(|_| ()),
            other => other.map(|_| ()),
        }
    }

    /// Wait for the session's turn to end. The caller of a compact is the session itself, still
    /// mid-turn when it asks.
    async fn until_idle(&self, fork_id: &str) -> Result<(), String> {
        let deadline = Instant::now() + self.idle_wait;
        loop {
            let items = list_all(&self.fork).await.map_err(|e| e.0)?;
            let busy = items.iter().find(|i| i["sessionId"] == fork_id).map(|i| truthy(i.get("running")));
            match busy {
                None => return Err("the session is gone".into()),
                Some(false) => return Ok(()),
                Some(true) if Instant::now() >= deadline => return Err(format!("its turn did not end within {} minutes", self.idle_wait.as_secs() / 60)),
                Some(true) => tokio::time::sleep(self.poll).await,
            }
        }
    }

    fn owe(&self, ticket: &str, row: &Value, command: &str, followup: &str) {
        self.tickets.lock().unwrap().push(json!({"ticket": ticket, "session_id": row["session_id"], "command": command, "followup": followup}));
    }

    /// Run `line` once the turn ends, then queue `followup` and tell reflection how it ended.
    pub async fn run_then(&self, row: Value, line: String, followup: Option<String>, ticket: Option<String>) -> Kind {
        let fork_id = text_of(&row, "fork_session_id");
        let report = |kind: Kind, reason: Option<String>| {
            let mut e = HarnessEvent::new(text_of(&row, "session_id"), kind);
            e.ticket = ticket.clone();
            e.command = Some(line.clone());
            e.followup = followup.clone();
            e.cwd = row.get("cwd").and_then(Value::as_str).map(str::to_string);
            e.name = Some(text_of(&row, "name"));
            e.reason = reason;
            e
        };
        let outcome = async {
            self.until_idle(&fork_id).await?;
            self.fork.command(&fork_id, &line).await.map_err(|e| e.0)?;
            if line == "/compact" {
                self.records.update(&text_of(&row, "session_id"), &fork_id, |rec| rec.due = Some("compact".into()));
            }
            match &followup {
                Some(f) => self.prompt(&row, f).await.map_err(|e| format!("the follow-up did not go in: {e}")),
                None => Ok(()),
            }
        }
        .await;
        let kind = if outcome.is_ok() { Kind::Done } else { Kind::Lost };
        if let Some(t) = &ticket {
            self.tickets.lock().unwrap().retain(|v| v["ticket"] != t.as_str());
            self.reporter.report(&report(kind, outcome.err())).await;
        } else if let Err(e) = outcome {
            tracing::warn!("dsh: {line} on {} failed: {e}", text_of(&row, "session_id"));
        }
        kind
    }

    /// A text or slash command into a session. A command runs to its end. With a `followup` it
    /// runs in the background and the answer carries a ticket.
    pub async fn send(self: &Arc<Self>, row: &Value, text: &str, followup: Option<&str>) -> Result<Value, ForkError> {
        Self::live(row)?;
        let fork_id = text_of(row, "fork_session_id");
        if !text.starts_with('/') {
            if followup.is_some() {
                return Ok(unsupported("hold a follow-up behind plain text; only a command has an end"));
            }
            let _one = self.lifecycle.feed.sending.lock().await;
            // A queue held by an interrupt starts only with a new prompt.
            if row["state"] == "idle" || !self.join_waiting(&fork_id, text).await {
                self.prompt(row, text).await?;
            }
            return Ok(json!({"ok": true, "submitted": true, "confirmed": "enqueued", "session": row["session_id"], "text": text}));
        }
        if text == "/compact" || followup.is_some() {
            return self.background(row, text, followup).await;
        }
        let answer = self.fork.command(&fork_id, text).await?;
        Ok(json!({"ok": true, "submitted": true, "confirmed": "executed", "session": row["session_id"], "text": text, "output": answer}))
    }

    /// Add a person's message to the person's message that waits last. The fork starts one turn per
    /// waiting message, so joined ones go in together. False when none waits.
    async fn join_waiting(&self, fork_id: &str, text: &str) -> bool {
        let feed = &self.lifecycle.feed;
        let Some((item, waiting)) = feed.last(fork_id).filter(|(_, w)| from_person(w) && from_person(text)) else { return false };
        let joined = format!("{waiting}\n\n{text}");
        let edit = json!({"sessionId": fork_id, "itemId": item, "action": {"kind": "edit", "content": [{"type": "text", "text": joined}]}});
        // A refusal means that its turn started meanwhile.
        let done = self.fork.rpc("session.updateQueue", edit).await.is_ok();
        if done {
            feed.edited(fork_id, &item, &joined);
        }
        done
    }

    /// Take a person's waiting messages out of the fork's queue.
    pub async fn take_back(&self, args: &Value, who: &Who) -> Result<Value, ForkError> {
        let row = match self.visible(args, who).await? {
            Ok(row) => row,
            Err(refusal) => return Ok(refusal),
        };
        let fork_id = text_of(&row, "fork_session_id");
        let feed = &self.lifecycle.feed;
        let _one = feed.sending.lock().await;
        let mut texts = vec![];
        for (item, text) in feed.held(&fork_id).into_iter().filter(|(_, t)| from_person(t)) {
            let remove = json!({"sessionId": fork_id, "itemId": item, "action": {"kind": "remove"}});
            // A refusal means that its turn started meanwhile.
            if self.fork.rpc("session.updateQueue", remove).await.is_ok() {
                feed.removed(&fork_id, &item);
                texts.push(text);
            }
        }
        Ok(json!({"ok": true, "texts": texts}))
    }

    async fn background(self: &Arc<Self>, row: &Value, line: &str, followup: Option<&str>) -> Result<Value, ForkError> {
        let followup = followup.filter(|f| !f.is_empty()).map(str::to_string);
        let ticket = followup.as_ref().map(|_| uuid::Uuid::new_v4().simple().to_string());
        if let (Some(t), Some(f)) = (&ticket, &followup) {
            self.owe(t, row, line, f);
        }
        let (me, row_c, line_c, f_c, t_c) = (self.clone(), row.clone(), line.to_string(), followup.clone(), ticket.clone());
        tokio::spawn(async move {
            me.run_then(row_c, line_c, f_c, t_c).await;
        });
        let mut out = json!({"ok": true, "submitted": true, "text": line, "followup": followup});
        if let Some(t) = ticket {
            out["ticket"] = json!(t);
            out["followup_deferred"] = json!(true);
        }
        Ok(out)
    }

    pub async fn compact(self: &Arc<Self>, row: &Value, followup: Option<&str>, who: &Who) -> Result<Value, ForkError> {
        if who.session.as_deref().is_some_and(|s| s != text_of(row, "session_id")) {
            return Ok(contract::refusal("a session compacts only itself; name no other session"));
        }
        Self::live(row)?;
        if row.get("preset").and_then(Value::as_str) == Some("minimal") {
            return Ok(unsupported("compact a session of the minimal preset"));
        }
        self.background(row, "/compact", followup).await
    }

    pub async fn interrupt(&self, row: &Value) -> Result<Value, ForkError> {
        let fork_id = text_of(row, "fork_session_id");
        let feed = &self.lifecycle.feed;
        let _one = feed.sending.lock().await;
        self.fork.rpc("session.cancel", json!({"sessionId": fork_id})).await?;
        // The fork now holds its queue until a prompt comes, so the message that waits last goes in again as one.
        if let Some((item, text)) = feed.last(&fork_id) {
            let remove = json!({"sessionId": fork_id, "itemId": item, "action": {"kind": "remove"}});
            if self.fork.rpc("session.updateQueue", remove).await.is_ok() {
                self.prompt(row, &text).await?;
            }
        }
        Ok(json!({"ok": true, "interrupted": true}))
    }

    /// Stop the session's turn. Without `keep`, retire it too: unload it from the fork, archive
    /// it, and mark dsh's record, which outranks the fork's own flag.
    pub async fn stop(self: &Arc<Self>, row: &Value, keep: bool, confirm: bool, who: &Who) -> Result<Value, ForkError> {
        let sid = text_of(row, "session_id");
        let own = who.session.as_deref() == Some(sid.as_str());
        if own && !confirm {
            return Ok(contract::refusal("this is your own session; stopping it ends you. Pass confirm to do it"));
        }
        let id = text_of(row, "fork_session_id");
        let live = row["live"] == true;
        let retire_record = || {
            self.records.update(&sid, &id, |rec| {
                rec.phase = Some(if keep { Phase::Parked } else { Phase::Retired });
                rec.pinned &= keep;
            });
            self.lifecycle.retired();
        };
        if own {
            retire_record();
            // The caller's own turn ends with the cancel, so the answer goes out first.
            let me = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(me.retire_delay).await;
                if let Err(e) = me.retire_in_fork(&id, live, keep).await {
                    tracing::warn!("dsh: {e}");
                }
            });
            return Ok(json!({"ok": true, "stopped": true, "kept": keep, "retired": !keep, "deferred": true}));
        }
        let (unloaded, archived) = self.retire_in_fork(&id, live, keep).await?;
        retire_record();
        if keep {
            return Ok(json!({"ok": true, "stopped": true, "kept": true}));
        }
        Ok(json!({"ok": true, "stopped": true, "retired": true, "unloaded": unloaded, "archived": archived}))
    }

    /// Cancel a session's turn. The fork answers `session-not-found` for a session with no loaded
    /// agent, as after a restart of the fork or a move, and that is nothing to cancel.
    async fn cancel(&self, id: &str) -> Result<(), ForkError> {
        match self.fork.rpc("session.cancel", json!({"sessionId": id})).await {
            Err(e) if e.0.contains("session-not-found") => Ok(()),
            other => other.map(|_| ()),
        }
    }

    /// Cancel the turn and, without `keep`, unload and archive the session in the fork.
    async fn retire_in_fork(&self, id: &str, live: bool, keep: bool) -> Result<(bool, bool), ForkError> {
        if live {
            self.cancel(id).await?;
        }
        if keep {
            return Ok((false, false));
        }
        let unloaded = self.fork.rpc("session.unload", json!({"sessionId": id})).await.map_err(|e| tracing::warn!("dsh: {e}")).is_ok();
        let archived = self.fork.rpc("workspace.archiveSession", json!({"sessionId": id})).await.map_err(|e| tracing::warn!("dsh: {e}")).is_ok();
        Ok((unloaded, archived))
    }

    /// Select a model and effort for a session. An absent effort clears the one it had.
    async fn select(&self, id: &str, model: &str, provider: &str, effort: Option<&str>) -> Result<Value, ForkError> {
        let mut payload = json!({"sessionId": id, "provider": provider, "model": model});
        if let Some(e) = effort {
            payload["reasoningEffort"] = json!(e);
        }
        self.fork.rpc("session.selectModel", payload).await
    }

    pub async fn set(self: &Arc<Self>, row: &Value, args: &Value) -> Result<Value, ForkError> {
        Self::live(row)?;
        let id = text_of(row, "fork_session_id");
        let mut applied = Map::new();
        let (asked_model, asked_effort) = (nonempty(args.get("model")), nonempty(args.get("effort")));
        if asked_model.is_some() || asked_effort.is_some() {
            let model = match asked_model {
                Some(m) => m.to_string(),
                None => {
                    let current = self.fork.rpc("session.models", json!({"sessionId": id})).await?;
                    current.pointer("/current/model").and_then(Value::as_str).unwrap_or_default().to_string()
                }
            };
            let Some(provider) = self.catalogue.provider_of(&model) else {
                return Ok(contract::refusal(format!("the DeepSeek harness has no model {model}; models lists them")));
            };
            let effort = match self.catalogue.effort_for(&model, asked_effort) {
                Ok(e) => e,
                Err(why) => return Ok(contract::refusal(why)),
            };
            applied.insert("model".into(), self.select(&id, &model, provider, effort).await?);
            self.records.update(&text_of(row, "session_id"), &id, |rec| {
                if asked_model.is_some() && rec.due.is_none() {
                    rec.due = Some("model".into());
                }
                rec.model = Some(model.clone());
                rec.effort = effort.map(str::to_string);
            });
        }
        if let Some(name) = nonempty(args.get("name")) {
            applied.insert("name".into(), self.fork.rpc("session.rename", json!({"sessionId": id, "title": name})).await?);
        }
        let mut deferred = false;
        if let Some(cwd) = nonempty(args.get("cwd")) {
            if !Path::new(cwd).is_dir() {
                return Ok(contract::refusal(format!("no folder {cwd}")));
            }
            let brief = nonempty(args.get("brief")).map(str::to_string);
            if row["state"] == "idle" {
                applied.insert("cwd".into(), self.move_to(row, cwd).await?);
                if let Some(brief) = brief {
                    self.prompt(row, &brief).await?;
                }
            } else {
                // The fork refuses a move while the session runs, and a session moves itself from
                // inside its own turn: answer now, move when the turn ends, then deliver the brief.
                let (me, row, cwd) = (self.clone(), row.clone(), cwd.to_string());
                tokio::spawn(async move { me.move_when_idle(&row, &cwd, brief).await });
                applied.insert("cwd".into(), json!("applies when the turn ends"));
                deferred = true;
            }
        }
        if applied.is_empty() {
            return Ok(contract::refusal("set needs one of model, name or cwd"));
        }
        let mut out = json!({"ok": true, "applied": applied});
        if deferred {
            out["moved"] = json!(false);
        }
        Ok(out)
    }

    /// Note the move, ask the fork for it, and record the new folder.
    async fn move_to(&self, row: &Value, cwd: &str) -> Result<Value, ForkError> {
        let id = text_of(row, "fork_session_id");
        self.note_move(&id, row["cwd"].as_str().unwrap_or_default(), cwd).map_err(|e| ForkError(format!("the move is not noted, so it is not made: {e}")))?;
        let moved = self.fork.rpc("session.move", json!({"sessionId": id, "cwd": cwd})).await?;
        let place = scope_of(cwd);
        self.records.update(&text_of(row, "session_id"), &id, |rec| {
            rec.cwd = Some(cwd.to_string());
            rec.project = place.as_ref().map(|p| p.0.clone());
            rec.scope = place.as_ref().map(|p| p.1.clone());
        });
        Ok(moved)
    }

    /// A move that waited for the turn to end. The session hears of its result as a typed line:
    /// the brief when it moved, the reason when it did not.
    async fn move_when_idle(&self, row: &Value, cwd: &str, brief: Option<String>) {
        let id = text_of(row, "fork_session_id");
        let moved = match self.until_idle(&id).await {
            Ok(()) => self.move_to(row, cwd).await.map(|_| ()).map_err(|e| e.0),
            Err(e) => Err(e),
        };
        let line = match moved {
            Ok(()) => brief,
            Err(why) => Some(format!("Your move to {cwd} did not happen: {why}. You are still in {}.", row["cwd"].as_str().unwrap_or("your old folder"))),
        };
        if let Some(Err(e)) = match line {
            Some(line) => Some(self.prompt(row, &line).await),
            None => None,
        } {
            tracing::warn!("dsh: could not tell {id} about its move: {e}");
        }
    }

    /// Append the move to `awm-moves.jsonl` in the fork's home before the fork rewrites the
    /// session's header, which would otherwise lose the old folder.
    fn note_move(&self, fork_id: &str, from: &str, to: &str) -> std::io::Result<()> {
        use std::io::Write;
        let line = json!({"session_id": fork_id, "from": from, "to": to, "at": now_ms()});
        std::fs::create_dir_all(&self.paths.home)?;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(self.paths.home.join("awm-moves.jsonl"))?;
        writeln!(file, "{line}")
    }

    pub async fn resume(self: &Arc<Self>, row: &Value, prompt: Option<&str>) -> Result<Value, ForkError> {
        let (sid, id) = (text_of(row, "session_id"), text_of(row, "fork_session_id"));
        self.records.update(&sid, &id, |rec| {
            rec.phase = Some(Phase::Live);
        });
        let row = self.by_id(&sid).await?.ok_or_else(|| ForkError(format!("{sid} is not in the fork any more")))?;
        if let Some(p) = prompt.filter(|p| !p.is_empty()) {
            self.send(&row, p, None).await?;
        }
        Ok(json!({"ok": true, "session_id": sid, "live": true}))
    }

    // --- start -----------------------------------------------------------------------

    async fn parse_start(&self, args: &Value) -> Result<StartSpec, String> {
        let given = |k: &str| args.get(k).filter(|v| truthy(Some(v)));
        let project = text_arg(given("project"), "project")?;
        let scope = text_arg(given("scope"), "scope")?;
        if project.as_deref().is_some_and(|p| !plain(p)) {
            return Err("project must be a plain project name".into());
        }
        if scope.as_deref().is_some_and(|s| !s.split('/').all(plain)) {
            return Err("scope must be a scope name (nested scopes use '/')".into());
        }
        if scope.is_some() && project.is_none() {
            return Err("a scope needs its project".into());
        }
        let suggest = flag(given("suggest"), "suggest", false)?;
        let plan = match text_arg(given("permission"), "permission")?.as_deref() {
            None => false,
            Some("plan") => true,
            Some(other) => return Err(format!("permission {other} is not one the DeepSeek harness takes: only {} (it runs with full access otherwise)", PERMISSIONS.join(", "))),
        };
        let name = text_arg(given("name"), "name")?;
        if let Some(n) = &name {
            Name::new(n).map_err(|e| e.to_string())?;
            if n.starts_with('-') {
                return Err("name must not start with '-'".into());
            }
            if !self.named(n).await.map_err(|e| e.0)?.is_empty() {
                return Err(format!("a live session is already named {n}"));
            }
        }
        let (model, effort) = (text_arg(given("model"), "model")?, text_arg(given("effort"), "effort")?);
        let (wanted, effort) = match model {
            Some(model) => (model, effort),
            None => {
                let default = self.catalogue.default_model();
                (default.model, effort.or(default.effort))
            }
        };
        let offered = self.catalogue.models(self.paths.openrouter_key()).await;
        let Some(provider) = self.catalogue.provider_of(&wanted) else {
            let known: Vec<String> = offered.into_iter().map(|m| m.id).collect();
            return Err(format!("the DeepSeek harness has no model {wanted}; it offers {}", known.join(", ")));
        };
        if let Some(row) = offered.into_iter().find(|x| x.id == wanted).filter(|x| !x.available) {
            return Err(format!("{wanted} is not available: {}", row.reason.unwrap_or_default()));
        }
        let model = (wanted, provider);
        let effort = self.catalogue.effort_for(&model.0, effort.as_deref())?;
        let replaces = match text_arg(given("replaces"), "replaces")? {
            None => None,
            Some(r) if SessionId::parse(&r).is_ok_and(|id| id.platform() == Platform::DeepSeek) => Some(r),
            Some(_) => return Err("replaces must be the session_id of a DeepSeek session".into()),
        };
        let tags = match given("tags") {
            None => vec![],
            Some(Value::Array(a)) if a.iter().all(Value::is_string) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            Some(Value::String(s)) => s.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
            Some(_) => return Err("tags must be a list of strings".into()),
        };
        Ok(StartSpec {
            lobby: scope.is_none() || suggest,
            project,
            scope,
            name,
            prompt: text_arg(given("prompt"), "prompt")?,
            system_prompt: text_arg(given("system_prompt"), "system_prompt")?,
            model,
            effort,
            plan,
            pin: flag(given("pin"), "pin", false)?,
            brief: flag(args.get("brief"), "brief", true)?,
            started_by: text_arg(given("started_by"), "started_by")?,
            replaces,
            tags,
            preset: text_arg(given("preset"), "preset")?,
        })
    }

    /// The last turns of a session `old`, for a start that replaces it.
    async fn tail_of(&self, old: &str) -> Option<String> {
        let row = self.by_id(old).await.ok()??;
        let page = self.fork.rpc("session.history", json!({"sessionId": row["fork_session_id"], "maxMessages": 40})).await.ok()?;
        let mut turns: Vec<String> = vec![];
        for e in page.get("events")?.as_array()? {
            let ev = &e["event"];
            let role = match ev["type"].as_str() {
                Some("user/message") if ev.pointer("/data/source/kind") == Some(&json!("user")) => "user",
                Some("assistant/message") => "assistant",
                _ => continue,
            };
            let content = ev.pointer("/data/content").or_else(|| ev.pointer("/data/message/content"))?;
            let text: Vec<&str> = content.as_array()?.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect();
            if !text.is_empty() {
                turns.push(format!("{role}: {}", text.join("\n")));
            }
        }
        let tail: String = turns.iter().rev().take(6).rev().cloned().collect::<Vec<_>>().join("\n\n");
        let tail: String = tail.chars().rev().take(6000).collect::<Vec<_>>().into_iter().rev().collect();
        (!tail.is_empty()).then(|| format!("The session you replace ({old}) ended with these turns:\n\n{tail}"))
    }

    fn lobby_dir(&self) -> std::path::PathBuf {
        self.paths.state_dir.join("lobby")
    }

    /// Start a session. Every option is checked first, so a refusal creates nothing, and a later
    /// failure retires what was created.
    pub async fn start(self: &Arc<Self>, args: &Value, who: &Who) -> Result<Value, ForkError> {
        let spec = match self.parse_start(args).await {
            Ok(s) => s,
            Err(why) => return Ok(contract::refusal(why)),
        };
        let cwd = if spec.lobby {
            let dir = self.lobby_dir();
            std::fs::create_dir_all(&dir).map_err(|e| ForkError(format!("cannot make the lobby {}: {e}", dir.display())))?;
            let _ = std::fs::write(dir.join("AGENTS.md"), brief::LOBBY_AGENTS_MD);
            dir
        } else {
            let (Some(p), Some(s)) = (&spec.project, &spec.scope) else { return Ok(contract::refusal("start needs project and scope, or neither for the lobby")) };
            let dir = Projects::of(&self.paths.workspace).scope(p, s);
            if !dir.is_dir() {
                return Ok(contract::refusal(format!("no worktree at {}", dir.display())));
            }
            dir
        };
        let fork_id = format!("session-{}", uuid::Uuid::new_v4());
        let Some(sid) = r9(&fork_id) else { return Ok(contract::refusal("the new session has no id")) };
        let made = Started { fork_id, sid, cwd: cwd.display().to_string() };
        let mut payload = json!({"cwd": made.cwd, "sessionId": made.fork_id});
        if let Some(p) = &spec.preset {
            payload["agentPreset"] = json!(p);
        }
        self.fork.rpc("session.create", payload).await?;
        match self.finish_start(&spec, &made, who).await {
            Ok(out) => Ok(out),
            Err(e) => {
                let _ = self.fork.rpc("session.cancel", json!({"sessionId": made.fork_id})).await;
                let _ = self.fork.rpc("session.unload", json!({"sessionId": made.fork_id})).await;
                let _ = self.fork.rpc("workspace.archiveSession", json!({"sessionId": made.fork_id})).await;
                self.records.remove(&made.sid);
                Err(e)
            }
        }
    }

    async fn finish_start(self: &Arc<Self>, spec: &StartSpec, made: &Started, who: &Who) -> Result<Value, ForkError> {
        let id = &made.fork_id;
        let parent_name = who.session.clone().map(|s| (s, who.name.clone()));
        let (started_by, report_to) = brief::starter(spec.started_by.as_deref(), parent_name.as_ref());
        let place = Place { project: spec.project.as_deref(), scope: spec.scope.as_deref(), lobby: spec.lobby };
        let mut context = vec![];
        if spec.brief {
            context.push(brief::brief_text(&place, &started_by, &report_to));
        }
        context.extend(spec.system_prompt.clone());
        let model = Some(spec.model.0.clone());
        self.records.put(&Record {
            session_id: made.sid.clone(),
            fork_session_id: id.clone(),
            project: spec.project.clone(),
            scope: spec.scope.clone(),
            parent: who.session.clone(),
            started_by: Some(started_by.clone()),
            pinned: spec.pin,
            extra_context: Some(context.join("\n\n")).filter(|c| !c.is_empty()),
            due: Some("start".into()),
            cwd: Some(made.cwd.clone()),
            name: spec.name.clone(),
            model: model.clone(),
            effort: spec.effort.map(str::to_string),
            created_ms: Some(chrono::Utc::now().timestamp_millis()),
            ..Record::default()
        })
        .map_err(|e| ForkError(format!("cannot record the session: {e}")))?;
        self.select(id, &spec.model.0, spec.model.1, spec.effort).await?;
        let name = spec.name.clone().or_else(|| spec.lobby.then(|| format!("lobby-{}", &made.sid[2..6])));
        if let Some(n) = &name {
            self.fork.rpc("session.rename", json!({"sessionId": id, "title": n})).await?;
        }
        if spec.plan {
            self.fork.command(id, "/plan").await?;
        }
        let mut warning = None;
        if !spec.tags.is_empty() && !spec.lobby {
            warning = self.tag_scope(spec).await;
        }
        let row = json!({"session_id": made.sid, "fork_session_id": id, "live": true, "cwd": made.cwd, "name": name});
        let mut prompt = spec.prompt.clone();
        if let Some(old) = &spec.replaces {
            let tail = self.tail_of(old).await;
            prompt = Some([prompt, tail].into_iter().flatten().collect::<Vec<_>>().join("\n\n")).filter(|p| !p.is_empty());
        }
        if let Some(p) = prompt {
            let text = if spec.brief { brief::task_prompt(&p, &started_by) } else { p };
            self.prompt(&row, &text).await?;
        }
        // The old session goes only once the new one has taken its first prompt.
        if let Some(old_row) = match &spec.replaces {
            Some(old) => self.by_id(old).await.ok().flatten(),
            None => None,
        } {
            let _ = self.stop(&old_row, false, true, who).await;
        }
        let mut out = json!({"ok": true, "session_id": made.sid, "fork_session_id": id, "job": null, "name": name, "cwd": made.cwd,
                             "project": spec.project, "scope": spec.scope, "pinned": spec.pin, "parent": who.session});
        if let Some(w) = warning {
            out["warning"] = json!(w);
        }
        Ok(out)
    }

    /// Set the scope's tags through the scope service. A failure is a warning.
    async fn tag_scope(&self, spec: &StartSpec) -> Option<String> {
        let args = json!({"project": spec.project, "scope": spec.scope, "tags": spec.tags});
        self.hub.call("scope", "tag", args, None).await.err().map(|e| format!("the session started, but its scope was not tagged: {e}"))
    }

    // --- the optional verbs ----------------------------------------------------------

    pub fn pending(&self) -> Value {
        json!({"ok": true, "pending": self.tickets.lock().unwrap().clone()})
    }

    /// The fork's own ids of the sessions it holds that dsh has not retired.
    pub async fn live_session_ids(&self) -> Result<Value, ForkError> {
        let rows = self.rows().await?;
        let ids: Vec<String> = rows.iter().filter(|r| r["live"] == true).filter_map(|r| r["fork_session_id"].as_str()?.strip_prefix("session-").map(str::to_string)).collect();
        Ok(json!({"ok": true, "session_ids": ids}))
    }

    /// Answer what a session waits on. `decision` is `allow` or `reject` for an approval, and
    /// `answer` the chosen labels for a question.
    pub async fn respond(&self, row: &Value, args: &Value) -> Result<Value, ForkError> {
        let fork_id = text_of(row, "fork_session_id");
        let Some(pending) = self.waiting.of(&fork_id).into_iter().next() else {
            return Ok(contract::refusal("the session is waiting on nothing"));
        };
        let value = match &pending.ask {
            Ask::Approval { approval_id, .. } => {
                let outcome = match nonempty(args.get("decision")) {
                    Some("allow") => "allowed-once",
                    Some("reject") => "rejected",
                    _ => return Ok(contract::refusal("the session waits on an approval: pass decision allow or reject")),
                };
                json!({"sessionId": fork_id, "approvalId": approval_id, "outcome": outcome})
            }
            Ask::Question { questions } => {
                let labels: Vec<String> = match args.get("answer") {
                    Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                    Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
                    _ => return Ok(contract::refusal("the session waits on a question: pass answer, the label to select")),
                };
                let first = questions.get(0).and_then(|q| q["id"].as_str()).unwrap_or_default();
                let mut one = json!({"id": first, "selected": labels});
                if let Some(custom) = nonempty(args.get("custom")) {
                    one["custom"] = json!(custom);
                }
                json!({"sessionId": fork_id, "answer": {"answers": [one]}})
            }
        };
        self.fork.respond(&pending.rpc_id, value).await?;
        Ok(json!({"ok": true, "answered": pending.needs()}))
    }

    /// Reconnect the tools of the fork's sessions by stopping its awm MCP server. The fork's MCP
    /// client starts it again. One server serves every session, so every session reconnects.
    pub fn mcp(&self, args: &Value, fork_pid: Option<u32>) -> Value {
        match nonempty(args.get("action")) {
            Some("reconnect") => {}
            Some(other) => return unsupported(&format!("{other} an MCP server: the fork runs one for every session; only reconnect works")),
            None => return contract::refusal("mcp needs action: reconnect"),
        }
        let Some(root) = fork_pid else { return contract::refusal("the DeepSeek harness is not running, so no tools are connected") };
        let servers = self.procs.mcp_servers(root);
        for pid in &servers {
            unsafe { libc::kill(*pid as i32, libc::SIGTERM) };
        }
        json!({"ok": true, "action": "reconnect", "stopped": servers, "applies": "all sessions"})
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A `pid` argument as Python's `int()` reads it: an integer, an integer string or a bool.
pub fn pid_arg(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::fixtures::{item, recorded, value, FORK, R9};
    use crate::fork::stub::{self, Stub};
    use std::collections::HashMap;

    #[derive(Default)]
    pub struct FakeProcs {
        pub parents: HashMap<u32, u32>,
    }

    impl Procs for FakeProcs {
        fn ppid(&self, pid: u32) -> u32 {
            self.parents.get(&pid).copied().unwrap_or(0)
        }
        fn mcp_servers(&self, _: u32) -> Vec<u32> {
            vec![]
        }
    }

    pub type Seen = Arc<Mutex<Vec<Value>>>;

    /// A reporter that records each event and answers `reply` (true: taken).
    pub fn recording(spool: std::path::PathBuf, taken: bool) -> (Reporter, Seen) {
        let seen: Seen = Arc::default();
        let s = seen.clone();
        let send: contract::Sender = Arc::new(move |v| {
            s.lock().unwrap().push(v);
            Box::pin(async move { if taken { Ok(json!({"ok": true})) } else { Err("reflection is down".to_string()) } })
        });
        (Reporter::with_sender(send, spool), seen)
    }

    pub struct World {
        pub stub: Stub,
        pub s: Arc<Sessions>,
        pub seen: Seen,
        pub dir: tempfile::TempDir,
    }

    /// Sessions over a stub fork that lists `items`, each with a record.
    pub async fn world(items: Vec<Value>) -> World {
        let stub = Stub::default();
        let ids: Vec<String> = items.iter().filter_map(|i| i["sessionId"].as_str().map(str::to_string)).collect();
        stub.with(|g| g.items = items);
        let port = stub::serve(stub.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path(), port);
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        std::fs::write(&paths.auth_json, r#"{"openrouter": {"key": "test-not-a-key"}}"#).unwrap();
        std::fs::create_dir_all(paths.workspace.join("projects/awm/cxh-dsh")).unwrap();
        let (reporter, seen) = recording(paths.spool(), true);
        let (records, waiting) = (Arc::new(Records::new(paths.records_dir())), Arc::new(Waiting::default()));
        for id in &ids {
            records.update(&r9(id).unwrap(), id, |_| ());
        }
        let (lifecycle, _events) = Lifecycle::new(records.clone(), waiting.clone(), paths.home.clone());
        let s = Arc::new(Sessions {
            fork: Fork::new(port, crate::fork::stub::TOKEN),
            procs: Box::new(FakeProcs { parents: [(30, 20), (20, 10)].into() }),
            reporter,
            lifecycle,
            records,
            waiting,
            keys: Keys::new(vec![7u8; 32]),
            catalogue: Arc::new(Catalogue::new(paths.local_route_file(), String::new())),
            paths,
            hub: awm_plugin_sdk::Hub::new(dir.path(), "test", "dsh", dir.path().join("dsh.key")),
            idle_wait: Duration::from_secs(5),
            poll: Duration::from_millis(10),
            retire_delay: Duration::from_millis(100),
            tickets: Default::default(),
        });
        World { stub, s, seen, dir }
    }

    pub fn busy() -> Value {
        item("list_busy_todos")
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[test]
    fn a_row_reads_title_todos_and_plan_from_the_recorded_projections_and_waits_on_an_approval() {
        let waiting = Waiting::default();
        let home = Path::new("/none");
        let mut r = row(&busy(), None, &waiting, home).unwrap();
        assert_eq!((r["session_id"].as_str(), r["name"].as_str(), r["state"].as_str(), r["pid"].clone()), (Some(R9), Some("probe/dsh"), Some("busy"), Value::Null));
        assert_eq!(r["todos"][1], json!({"id": "2", "subject": "Run the bash probe command and report results", "status": "pending"}));
        assert_eq!(r["plan_mode"], false);
        waiting.apply(&recorded("approval/requested"));
        r = row(&busy(), None, &waiting, home).unwrap();
        assert_eq!((r["state"].as_str(), r["needs"].as_str().map(|n| n.starts_with("approve bash"))), (Some("waiting"), Some(true)));
        for (item, rec, asks, state, live) in [
            (item("list_idle"), None, &Waiting::default(), "stopped", false),
            (item("list_idle"), None, &waiting, "waiting", true),
            (busy(), None, &Waiting::default(), "busy", true),
            (item("list_idle"), Some(Record::default()), &Waiting::default(), "idle", true),
        ] {
            let r = row(&item, rec.as_ref(), asks, home).unwrap();
            assert_eq!((r["state"].as_str(), r["live"].as_bool()), (Some(state), Some(live)), "record: {rec:?}");
        }
        let rec = Record { session_id: R9.into(), phase: Some(Phase::Retired), pinned: true, model: Some("m".into()), effort: Some("high".into()), created_ms: Some(1_797_500_000_500), ..Record::default() };
        r = row(&item("list_idle"), Some(&rec), &waiting, home).unwrap();
        assert_eq!((r["state"].as_str(), r["live"].clone(), r["pinned"].clone()), (Some("stopped"), json!(false), json!(true)));
        assert_eq!((r["started_at"].as_f64(), r["active_at"].as_f64()), (Some(1_797_500_000.5), Some(1_797_501_849.552)), "epoch seconds");
        assert_eq!((r["model"].as_str(), r["effort"].as_str()), (Some("m"), Some("high")), "a row names the model and effort it runs on");
    }

    #[tokio::test]
    async fn a_command_goes_in_the_recorded_shape_and_a_failed_or_unknown_one_is_refused() {
        let w = world(vec![busy()]).await;
        w.stub.with(|g| {
            g.commands.push(("/permission danger-full-access".into(), value("command /permission danger-full-access")));
            g.commands.push(("/compact".into(), value("command /compact")));
            g.commands.push(("/nosuch".into(), Value::Null));
        });
        let row = w.s.target(&json!({"session_id": R9}), &Who::default()).await.unwrap();
        let ok = w.s.send(&row, "/permission danger-full-access", None).await.unwrap();
        assert_eq!(ok["confirmed"], "executed");
        assert_eq!(w.stub.last(), ("commands/execute".into(), json!({"args": {"agentId": FORK, "line": "/permission danger-full-access", "images": []}})));
        assert!(w.s.send(&row, "/nosuch", None).await.unwrap_err().0.contains("no command"));
        w.stub.with(|g| g.commands.push(("/plan".into(), json!({"commandId": "c", "result": {"kind": "error", "text": "Cannot run while busy"}}))));
        assert!(w.s.send(&row, "/plan", None).await.unwrap_err().0.contains("Cannot run while busy"));
    }

    #[tokio::test]
    async fn a_compact_with_a_follow_up_waits_for_the_turn_then_runs_and_reports_done_with_its_ticket() {
        let w = world(vec![busy()]).await;
        let row = w.s.target(&json!({"session_id": R9}), &Who { session: Some(R9.into()), ..Who::default() }).await.unwrap();
        let out = w.s.compact(&row, Some("carry on"), &Who { session: Some(R9.into()), ..Who::default() }).await.unwrap();
        let ticket = out["ticket"].as_str().unwrap().to_string();
        assert_eq!(w.s.pending()["pending"][0]["ticket"], ticket.as_str());
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(w.stub.count("commands/execute"), 0, "the turn is still running");
        w.stub.with(|g| g.items = vec![item("list_idle")]);
        until("the report", || !w.seen.lock().unwrap().is_empty()).await;
        let sent = w.seen.lock().unwrap()[0].clone();
        assert_eq!((sent["kind"].as_str(), sent["ticket"].as_str(), sent["command"].as_str(), sent["followup"].as_str()), (Some("done"), Some(ticket.as_str()), Some("/compact"), Some("carry on")));
        let methods = w.stub.methods();
        let run = methods.iter().position(|m| m == "commands/execute").unwrap();
        assert!(methods[run..].contains(&"session.prompt".to_string()), "{methods:?}");
        assert_eq!(w.s.records.get(R9).unwrap().due.as_deref(), Some("compact"));
        assert!(w.s.pending()["pending"].as_array().unwrap().is_empty());
        let other = w.s.compact(&row, None, &Who { session: Some("ds00".into()), ..Who::default() }).await.unwrap();
        assert_eq!(other["ok"], false);
    }

    #[tokio::test]
    async fn a_refused_compact_is_reported_lost() {
        let w = world(vec![item("list_idle")]).await;
        w.stub.with(|g| g.commands.push(("/compact".into(), value("command /compact"))));
        let row = w.s.target(&json!({"session_id": R9}), &Who::default()).await.unwrap();
        w.s.compact(&row, Some("go"), &Who::default()).await.unwrap();
        until("the report", || !w.seen.lock().unwrap().is_empty()).await;
        let sent = w.seen.lock().unwrap()[0].clone();
        assert_eq!(sent["kind"], "lost");
        assert!(sent["reason"].as_str().unwrap().contains("compact"), "{sent}");
        assert_eq!(w.stub.count("session.prompt"), 0);
    }

    #[tokio::test]
    async fn only_a_valid_ds_key_names_a_session_and_a_pid_alone_never_does() {
        let w = world(vec![item("list_idle")]).await;
        let resolve = |pid: Option<i64>, key: Option<String>| {
            let s = w.s.clone();
            async move { s.resolve(pid, key.as_deref(), Some(10)).await }
        };
        let good = w.s.keys.sign(R9);
        let r = resolve(Some(30), Some(good.clone())).await;
        assert_eq!((r["mine"].clone(), r["session_id"].as_str(), r["kind"].as_str()), (json!(true), Some(R9), Some("web")));
        let r = resolve(None, Some(good.clone())).await;
        assert_eq!(r["session_id"].as_str(), Some(R9), "a detached shell with a key resolves itself");
        assert_eq!(w.stub.count("session.list"), 1, "the first call looks once, and the lifecycle answers the rest");
        w.s.records.update(R9, FORK, |rec| rec.phase = Some(Phase::Retired));
        assert_eq!(resolve(None, Some(good)).await["session_id"], Value::Null, "a session that is not live names nobody");
        w.s.records.update(R9, FORK, |rec| rec.phase = None);
        let mut forged = w.s.keys.sign(R9);
        forged.replace_range(forged.len() - 2.., "00");
        let r = resolve(Some(30), Some(forged)).await;
        assert_eq!((r["mine"].clone(), r["session_id"].clone()), (json!(true), Value::Null), "{r}");
        let other = Keys::new(vec![9u8; 32]).sign(R9);
        assert_eq!(resolve(Some(30), Some(other)).await["session_id"], Value::Null);
        let r = resolve(Some(30), None).await;
        assert_eq!((r["mine"].clone(), r["session_id"].clone()), (json!(true), Value::Null), "a fork process with no key is untrusted: {r}");
        assert_eq!(resolve(Some(99), None).await["mine"], false);
        assert_eq!(resolve(Some(99), Some(w.s.keys.sign(R9))).await["mine"], false, "another process's use of the key");
        assert_eq!(resolve(None, Some(w.s.keys.sign("cc0e38"))).await["mine"], false, "another harness's key is not ours");
        let gone = w.s.keys.sign("ds00000000000000000000000000000000");
        assert_eq!(resolve(None, Some(gone)).await["session_id"], Value::Null);
        std::env::set_var("DSH_SESSION_ID", FORK);
        assert_eq!(resolve(Some(99), None).await["mine"], false, "no variable names a session");
    }

    #[tokio::test]
    async fn an_approval_is_answered_with_the_recorded_body_and_a_stale_one_is_refused() {
        let w = world(vec![busy()]).await;
        w.s.waiting.apply(&recorded("approval/requested"));
        let row = w.s.target(&json!({"session_id": R9}), &Who::default()).await.unwrap();
        assert_eq!(w.s.respond(&row, &json!({})).await.unwrap()["ok"], false, "a decision is needed");
        w.s.respond(&row, &json!({"decision": "allow"})).await.unwrap();
        let body = w.stub.with(|g| g.responses[0].clone());
        let approval = recorded("approval/requested");
        assert_eq!(body, json!({"type": "client-response", "rpcId": approval["rpcId"], "result": {"ok": true, "value":
            {"sessionId": FORK, "approvalId": approval["payload"]["approvalId"], "outcome": "allowed-once"}}}));
        w.stub.with(|g| g.receipt = Some(json!({"accepted": false, "reason": "not-pending"})));
        assert!(w.s.respond(&row, &json!({"decision": "reject"})).await.unwrap_err().0.contains("not-pending"));
        w.s.waiting.reset();
        assert_eq!(w.s.respond(&row, &json!({"decision": "reject"})).await.unwrap()["ok"], false);
    }

    #[tokio::test]
    async fn a_start_with_an_option_it_cannot_honour_is_refused_by_name_and_creates_nothing() {
        let w = world(vec![]).await;
        let caller = Who::default();
        for (args, named) in [
            (json!({"project": "awm", "scope": "cxh-dsh", "permission": "auto"}), "permission auto"),
            (json!({"project": "awm", "scope": "cxh-dsh", "effort": "max"}), "low, medium, high, not max"),
            (json!({"project": "awm", "scope": "cxh-dsh", "model": "gpt-9"}), "model gpt-9"),
            (json!({"project": "awm", "scope": "nowhere"}), "no worktree"),
            (json!({"scope": "x"}), "needs its project"),
        ] {
            let out = w.s.start(&args, &caller).await.unwrap();
            assert!(out["error"].as_str().unwrap().contains(named), "{named}: {out}");
        }
        std::fs::remove_file(&w.s.paths.auth_json).unwrap();
        let out = w.s.start(&json!({"project": "awm", "scope": "cxh-dsh"}), &caller).await.unwrap();
        assert!(out["error"].as_str().unwrap().contains("no OpenRouter key"), "the default model needs the key too: {out}");
        assert_eq!(w.stub.count("session.create"), 0);
        assert!(w.s.records.all().is_empty());
    }

    #[tokio::test]
    async fn a_pinned_briefed_start_is_recorded_and_a_failing_step_leaves_no_session_behind() {
        let w = world(vec![]).await;
        let by = Who { session: Some("ds11111111111141118111111111111111".into()), name: Some("lead/x".into()), ..Who::default() };
        let out = w.s.start(&json!({"project": "awm", "scope": "cxh-dsh", "name": "worker", "pin": true, "permission": "plan",
                                    "prompt": "do it", "system_prompt": "be brief", "tags": ["a"]}), &by).await.unwrap();
        assert_eq!(out["ok"], true, "{out}");
        let rec = w.s.records.get(out["session_id"].as_str().unwrap()).unwrap();
        assert_eq!((rec.pinned, rec.parent.as_deref(), rec.due.as_deref()), (true, Some("ds11111111111141118111111111111111"), Some("start")));
        let extra = rec.extra_context.unwrap();
        assert!(extra.contains("started by the session lead/x") && extra.ends_with("be brief"), "{extra}");
        assert_eq!(w.stub.with(|g| g.commands.len()), 0);
        let methods = w.stub.methods();
        assert_eq!(methods[0], "session.list", "the name was checked first");
        assert!(methods.contains(&"commands/execute".to_string()), "plan mode: {methods:?}");
        let calls = w.stub.calls();
        let at = |m: &str| calls.iter().position(|(n, _)| n == m).unwrap();
        assert_eq!(calls[at("commands/execute")].1["args"]["line"], "/plan", "a bare /plan, before the first prompt, so the task is planned and not run");
        assert!(at("commands/execute") < at("session.prompt"));
        let prompt = w.stub.calls().into_iter().find(|(m, _)| m == "session.prompt").unwrap().1;
        assert!(prompt["content"][0]["text"].as_str().unwrap().contains("do it"));
        w.stub.with(|g| g.refuse.push("session.rename".into()));
        let before = w.s.records.all().len();
        let failed = w.s.start(&json!({"project": "awm", "scope": "cxh-dsh", "name": "other"}), &by).await.unwrap_err();
        assert!(failed.0.contains("session.rename"));
        assert_eq!(w.s.records.all().len(), before, "the record of the failed start is gone");
        let m = w.stub.methods();
        assert!(m.ends_with(&["session.cancel".to_string(), "session.unload".to_string(), "workspace.archiveSession".to_string()]), "{m:?}");
    }

    #[tokio::test]
    async fn stopping_retires_the_session_and_resume_brings_it_back() {
        let w = world(vec![item("list_idle")]).await;
        let row = w.s.target(&json!({"session_id": R9}), &Who::default()).await.unwrap();
        let kept = w.s.stop(&row, true, false, &Who::default()).await.unwrap();
        assert_eq!(kept["kept"], true);
        assert_eq!(w.s.by_id(R9).await.unwrap().unwrap()["state"], "stopped", "a parked session reads as stopped");
        w.s.records.update(R9, FORK, |rec| rec.pinned = true);
        let out = w.s.stop(&row, false, false, &Who { session: Some("ds00".into()), ..Who::default() }).await.unwrap();
        assert!(!w.s.records.get(R9).unwrap().pinned, "another session's stop unpins and stops a pinned session");
        assert_eq!((out["retired"].clone(), out["archived"].clone()), (json!(true), json!(true)));
        assert_eq!(w.s.records.get(R9).unwrap().phase, Some(Phase::Retired));
        let row = w.s.by_id(R9).await.unwrap().unwrap();
        assert_eq!((row["live"].clone(), row["state"].as_str()), (json!(false), Some("stopped")));
        assert!(w.s.send(&row, "hi", None).await.unwrap_err().0.contains("resume it first"));
        // The fork cannot unarchive: its flag stays set, and dsh's record outranks it.
        w.stub.with(|g| g.items[0]["archived"] = json!(true));
        w.s.resume(&row, Some("back")).await.unwrap();
        assert_eq!(w.stub.last().0, "session.prompt");
        assert_eq!(w.s.records.get(R9).unwrap().phase, Some(Phase::Live));
        let back = w.s.by_id(R9).await.unwrap().unwrap();
        assert_eq!((back["live"].clone(), back["state"].as_str()), (json!(true), Some("idle")), "resumed despite the fork's archived flag");
        w.s.stop(&back, false, false, &Who::default()).await.unwrap();
        assert_eq!(w.s.by_id(R9).await.unwrap().unwrap()["live"], false, "a later stop retires it again");
        w.s.resume(&row, None).await.unwrap();
        // A session with no loaded agent has nothing to cancel, and is still unloaded and archived.
        w.stub.with(|g| g.errors.push(("session.cancel".into(), "session-not-found".into(), "no agent".into())));
        let archives = w.stub.count("workspace.archiveSession");
        let out = w.s.stop(&back, false, false, &Who::default()).await.unwrap();
        assert_eq!((out["retired"].clone(), out["archived"].clone()), (json!(true), json!(true)), "{out}");
        assert_eq!(w.stub.count("workspace.archiveSession"), archives + 1);
        assert_eq!(w.s.records.get(R9).unwrap().phase, Some(Phase::Retired));
        w.s.resume(&row, None).await.unwrap();
        w.stub.with(|g| g.errors.clear());
        let me = Who { session: Some(R9.into()), ..Who::default() };
        let own = w.s.stop(&row, false, false, &me).await.unwrap();
        assert_eq!(own["ok"], false, "stopping oneself needs confirm");
        // Confirmed: the answer comes back before the fork hears anything, and the retire follows.
        let cancels = w.stub.count("session.cancel");
        let own = w.s.stop(&back, false, true, &me).await.unwrap();
        assert_eq!((own["ok"].clone(), own["deferred"].clone()), (json!(true), json!(true)));
        assert_eq!(w.stub.count("session.cancel"), cancels, "nothing is cancelled yet");
        until("the deferred retire", || w.stub.count("session.cancel") > cancels && w.stub.count("workspace.archiveSession") > 1).await;
    }

    #[tokio::test]
    async fn a_move_is_noted_before_the_fork_moves_the_session_and_refused_when_it_cannot_be_noted() {
        let w = world(vec![item("list_idle")]).await;
        let row = w.s.target(&json!({"session_id": R9}), &Who::default()).await.unwrap();
        let to = w.dir.path().join("elsewhere");
        std::fs::create_dir_all(&to).unwrap();
        let moves = w.s.paths.home.join("awm-moves.jsonl");
        w.s.set(&row, &json!({"cwd": to})).await.unwrap();
        let line: Value = serde_json::from_str(std::fs::read_to_string(&moves).unwrap().lines().next().unwrap()).unwrap();
        assert_eq!((line["session_id"].as_str(), line["from"].clone(), line["to"].as_str()), (Some(row["fork_session_id"].as_str().unwrap()), row["cwd"].clone(), to.to_str()));
        assert!(line["at"].as_i64().unwrap() > 0);
        assert_eq!(w.stub.last().0, "session.move");
        std::fs::remove_file(&moves).unwrap();
        std::fs::create_dir(&moves).unwrap();
        let moved = w.stub.count("session.move");
        let out = w.s.set(&row, &json!({"cwd": to})).await.unwrap_err();
        assert!(out.0.contains("not noted"), "{out:?}");
        assert_eq!(w.stub.count("session.move"), moved, "a move that cannot be noted is not made");
        // A refusal from the fork reaches the caller as it came and leaves the record's folder alone.
        std::fs::remove_dir(&moves).unwrap();
        w.stub.with(|g| g.errors.push(("session.move".into(), "session-busy".into(), "a compaction is running".into())));
        let before = w.s.records.get(R9).and_then(|r| r.cwd);
        let refused = w.s.set(&row, &json!({"cwd": to})).await.unwrap_err();
        assert!(refused.0.contains("session-busy") && refused.0.contains("a compaction is running"), "{refused:?}");
        assert_eq!(w.s.records.get(R9).and_then(|r| r.cwd), before);
        // A running session moves itself: answered at once, moved when its turn ends, then told.
        w.stub.with(|g| g.errors.clear());
        let prompts = |w: &World| w.stub.calls().iter().filter(|(m, _)| m == "session.prompt").map(|(_, p)| p["content"][0]["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        w.stub.with(|g| g.items = vec![busy()]);
        let running = w.s.target(&json!({"session_id": R9}), &Who::default()).await.unwrap();
        let moved = w.stub.count("session.move");
        let out = w.s.set(&running, &json!({"cwd": to, "brief": "the brief"})).await.unwrap();
        assert_eq!((out["ok"].clone(), out["moved"].clone()), (json!(true), json!(false)));
        assert!(out["applied"]["cwd"].as_str().unwrap().contains("turn ends"), "{out}");
        assert_eq!(w.stub.count("session.move"), moved, "nothing moves while the turn runs");
        w.stub.with(|g| g.items = vec![item("list_idle")]);
        until("the move and the brief", || w.stub.count("session.move") > moved && prompts(&w).contains(&"the brief".to_string())).await;
        assert_eq!(w.s.records.get(R9).and_then(|r| r.cwd).as_deref(), to.to_str());
        // A move the fork then refuses reaches the session as a line with the reason, and is not recorded.
        let (before, moved) = (w.s.records.get(R9).and_then(|r| r.cwd), w.stub.count("session.move"));
        let reason = format!("session {FORK} is running; cancel it before moving it");
        w.stub.with(|g| {
            g.items = vec![busy()];
            g.errors.push(("session.move".into(), "agent-busy".into(), reason.clone()));
        });
        w.s.set(&running, &json!({"cwd": w.dir.path(), "brief": "again"})).await.unwrap();
        w.stub.with(|g| g.items = vec![item("list_idle")]);
        until("the typed refusal", || prompts(&w).iter().any(|p| p.contains("did not happen") && p.contains("cancel it before moving it"))).await;
        assert!(w.stub.count("session.move") > moved && !prompts(&w).contains(&"again".to_string()));
        assert_eq!(w.s.records.get(R9).and_then(|r| r.cwd), before);
    }

    #[tokio::test]
    async fn a_persons_waiting_messages_go_in_as_one_and_an_agents_apart() {
        let w = world(vec![item("list_idle")]).await;
        let mut row = w.s.target(&json!({"session_id": R9}), &Who::default()).await.unwrap();
        row["state"] = json!("busy");
        let fork_id = text_of(&row, "fork_session_id");
        let held = |text: &str| json!({"method": "session/queue", "payload": {"sessionId": fork_id, "items": [{"id": "m1", "placement": "queued", "message": {"content": [{"type": "text", "text": text}]}}]}});
        w.s.lifecycle.feed.apply(&held("one"));
        w.s.send(&row, "two", None).await.unwrap();
        w.s.send(&row, "three", None).await.unwrap();
        assert_eq!(w.stub.last().1["action"]["content"][0]["text"], "one\n\ntwo\n\nthree");
        assert_eq!(w.stub.count("session.prompt"), 0);
        w.s.send(&row, "from sam@mizar [cx0a]: hi", None).await.unwrap();
        assert_eq!(w.stub.count("session.prompt"), 1, "an agent's message waits apart");
        w.stub.with(|g| g.refuse.push("session.updateQueue".into()));
        w.s.send(&row, "four", None).await.unwrap();
        assert_eq!(w.stub.count("session.prompt"), 2, "its turn started, so the message waits on its own");
        let edits = w.stub.count("session.updateQueue");
        row["state"] = json!("idle");
        w.s.send(&row, "five", None).await.unwrap();
        assert_eq!((w.stub.count("session.updateQueue"), w.stub.count("session.prompt")), (edits, 3), "a held queue starts with a prompt");
    }

    #[tokio::test]
    async fn an_interrupt_sends_the_last_waiting_message_again_which_starts_the_held_queue() {
        let w = world(vec![item("list_idle")]).await;
        let row = w.s.target(&json!({"session_id": R9}), &Who::default()).await.unwrap();
        let fork_id = text_of(&row, "fork_session_id");
        w.s.interrupt(&row).await.unwrap();
        assert_eq!((w.stub.count("session.cancel"), w.stub.count("session.prompt")), (1, 0), "nothing waits");
        let waits = |id: &str, text: &str| json!({"id": id, "placement": "queued", "message": {"content": [{"type": "text", "text": text}]}});
        w.s.lifecycle.feed.apply(&json!({"method": "session/queue", "payload": {"sessionId": fork_id, "items": [waits("m1", "one"), waits("m2", "two")]}}));
        w.s.interrupt(&row).await.unwrap();
        let m: Vec<String> = w.stub.methods().into_iter().filter(|m| m != "session.models").collect();
        assert_eq!(m[m.len() - 3..], ["session.cancel", "session.updateQueue", "session.prompt"], "{m:?}");
        assert!(w.stub.last().1.to_string().contains("\"two\""));
        w.stub.with(|g| g.refuse.push("session.updateQueue".into()));
        w.s.interrupt(&row).await.unwrap();
        assert_eq!(w.stub.count("session.prompt"), 1, "its turn had started");
    }

    #[tokio::test]
    async fn a_person_takes_back_their_waiting_messages_and_an_agents_stay() {
        let w = world(vec![item("list_idle")]).await;
        let args = json!({"session_id": R9});
        let row = w.s.target(&args, &Who::default()).await.unwrap();
        let fork_id = text_of(&row, "fork_session_id");
        let waits = |id: &str, text: &str| json!({"id": id, "placement": "queued", "message": {"content": [{"type": "text", "text": text}]}});
        w.s.lifecycle.feed.apply(&json!({"method": "session/queue", "payload": {"sessionId": fork_id, "items": [waits("m1", "one"), waits("m2", "from sam@mizar [cx0a]: hi"), waits("m3", "two")]}}));
        assert_eq!(w.s.take_back(&args, &Who::default()).await.unwrap()["texts"], json!(["one", "two"]));
        assert_eq!(w.stub.last().1["action"]["kind"], "remove");
        assert_eq!(w.s.lifecycle.feed.held(&fork_id), [("m2".to_string(), "from sam@mizar [cx0a]: hi".to_string())]);
        w.s.lifecycle.feed.apply(&json!({"method": "session/queue", "payload": {"sessionId": fork_id, "items": [waits("m4", "late")]}}));
        w.stub.with(|g| g.refuse.push("session.updateQueue".into()));
        assert_eq!(w.s.take_back(&args, &Who::default()).await.unwrap()["texts"], json!([]), "its turn had started");
    }

    #[tokio::test]
    async fn a_replacing_start_stops_the_old_session_only_after_the_new_one_took_its_prompt() {
        let w = world(vec![item("list_idle")]).await;
        let by = Who::default();
        let row = w.s.target(&json!({"session_id": R9}), &by).await.unwrap();
        w.stub.with(|g| g.once.push(("session.prompt".into(), "agent-busy".into(), "session was unloaded or moved as the prompt arrived; send it again".into())));
        w.s.send(&row, "hi", None).await.unwrap();
        assert_eq!(w.stub.count("session.prompt"), 2, "a prompt refused as the session closed goes once more");
        w.stub.with(|g| g.refuse.push("session.prompt".into()));
        let failed = w.s.start(&json!({"project": "awm", "scope": "cxh-dsh", "prompt": "go", "replaces": R9}), &by).await;
        assert!(failed.is_err());
        assert!(w.s.records.get(R9).is_none_or(|r| r.phase.is_none()), "a failed prompt loses neither session");
        w.stub.with(|g| g.refuse.clear());
        let ok = w.s.start(&json!({"project": "awm", "scope": "cxh-dsh", "prompt": "go", "replaces": R9}), &by).await.unwrap();
        assert_eq!(ok["ok"], true, "{ok}");
        let m = w.stub.methods();
        let (prompt, unload) = (m.iter().rposition(|x| x == "session.prompt").unwrap(), m.iter().rposition(|x| x == "session.unload").unwrap());
        assert!(prompt < unload, "{m:?}");
        assert_eq!(w.s.records.get(R9).unwrap().phase, Some(Phase::Retired));
    }

    #[test]
    fn with_the_fork_down_the_sessions_dsh_holds_still_count_as_live_and_a_retired_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let records = Records::new(dir.path().join("records"));
        records.put(&Record { session_id: R9.into(), fork_session_id: "session-a".into(), project: Some("awm".into()), scope: Some("cxh-dsh".into()), ..Record::default() }).unwrap();
        records.put(&Record { session_id: "ds22".into(), fork_session_id: "session-b".into(), phase: Some(Phase::Retired), ..Record::default() }).unwrap();
        let rows: Vec<Value> = records.all().iter().map(held_row).collect();
        let by = |id: &str| rows.iter().find(|r| r["session_id"] == id).unwrap().clone();
        assert_eq!((by(R9)["live"].clone(), by("ds22")["live"].clone()), (json!(true), json!(false)));
        assert_eq!(by(R9)["scope"], "cxh-dsh", "the claim names its scope");
    }

    #[tokio::test]
    async fn effort_is_honoured_at_start_and_set_and_a_level_the_model_lacks_is_refused() {
        let w = world(vec![item("list_idle")]).await;
        let select = |w: &World| w.stub.calls().into_iter().rev().find(|(m, _)| m == "session.selectModel").unwrap().1;
        let by = Who::default();
        w.s.start(&json!({"project": "awm", "scope": "cxh-dsh", "effort": "high"}), &by).await.unwrap();
        assert_eq!((select(&w)["model"].as_str(), select(&w)["reasoningEffort"].as_str()), (Some("deepseek/deepseek-v4.1-flash-1214"), Some("high")));
        w.s.start(&json!({"project": "awm", "scope": "cxh-dsh"}), &by).await.unwrap();
        assert_eq!(select(&w)["reasoningEffort"], "medium", "no effort asked: the model's default");
        let row = w.s.target(&json!({"session_id": R9}), &by).await.unwrap();
        w.stub.with(|g| g.values.push(("session.models".into(), json!({"current": {"provider": "openrouter", "model": "deepseek/deepseek-v4.1-flash-1214"}}))));
        w.s.set(&row, &json!({"effort": "low"})).await.unwrap();
        assert_eq!((select(&w)["model"].as_str(), select(&w)["reasoningEffort"].as_str()), (Some("deepseek/deepseek-v4.1-flash-1214"), Some("low")));
        let refused = w.s.set(&row, &json!({"effort": "xhigh"})).await.unwrap();
        assert!(refused["error"].as_str().unwrap().contains("not xhigh"), "{refused}");
        let models = w.s.catalogue.models(None).await;
        assert_eq!((models[0].efforts.clone(), models[0].default_effort.as_deref()), (vec!["low".to_string(), "medium".into(), "high".into()], Some("medium")));
    }
}
