//! The harness@1 providers (harness-contract.md): the live contract table, each provider's
//! `platform` answer, the down marks, one call, the parallel fan-out, and the lookups that find
//! the provider of a session. reflection names no provider itself (install.md R117 item 4).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use awm_plugin_sdk::ids;
use futures_util::future::join_all;
use serde_json::{json, Map, Value};

use awm_pycompat::repr::str_repr;
use crate::app::{is_false, text, truthy, App};
use crate::caller::Frame;
use crate::gateway::{Call, CallError, Gateway};

pub const CONTRACT: &str = "harness@1";
/// A provider on another node that fails a call is skipped for this long, so a node without dsh
/// does not pay a failed call on every reflection verb. A local one is asked again on the next
/// call: it fails at once, and skipping it would read every session here as mode unknown.
pub const DOWN_FOR: Duration = Duration::from_secs(60);
/// The provider list is read again after this.
pub const TABLE_FOR: Duration = Duration::from_secs(30);

/// The platform a session id names: its first two characters.
pub fn platform_of(id: &str) -> &str {
    id.get(..2).unwrap_or_default()
}

/// A session a verb names in its `to`: `{id}`, the canonical id, or `{name}`, the whole name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ref {
    Id(ids::SessionId),
    Name(ids::Name),
}

impl Ref {
    /// The `to` in `args`, None when it is absent.
    pub fn from_args(args: &Value) -> Result<Option<Self>, String> {
        const FORM: &str = "to is {id: <canonical session id>} or {name: <session name>}. A node goes beside verb, not inside to";
        let to = match args.get("to") {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::Object(to)) if to.len() == 1 => to,
            Some(_) => return Err(FORM.into()),
        };
        match (to.get("id").and_then(Value::as_str), to.get("name").and_then(Value::as_str)) {
            (Some(id), None) => ids::SessionId::parse(id).map(|id| Some(Ref::Id(id))).map_err(|e| format!("{e}. {FORM}")),
            (None, Some(name)) => ids::Name::new(name).map(|n| Some(Ref::Name(n))).map_err(|e| e.to_string()),
            _ => Err(FORM.into()),
        }
    }

    /// A session that one string names: a canonical id, or else a whole name.
    pub fn parse(named: &str) -> Result<Self, String> {
        ids::SessionId::parse(named).map(Ref::Id).or_else(|_| ids::Name::new(named).map(Ref::Name)).map_err(|e| e.to_string())
    }

    /// The id or the name, as an error shows it.
    pub fn shown(&self) -> String {
        match self {
            Ref::Id(id) => id.canonical(),
            Ref::Name(n) => n.display().into(),
        }
    }
}

/// One harness plugin: its tool, the platform code it serves, the node it runs on, and what its
/// `platform` answer says of it: its name, its optional verbs and the arguments its `start`
/// honours, None when it does not say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub tool: String,
    pub code: Option<String>,
    pub node: Option<String>,
    pub name: String,
    pub capabilities: Vec<String>,
    pub start_options: Option<Vec<String>>,
}

impl Provider {
    pub fn new(tool: &str, code: Option<&str>, node: Option<&str>) -> Self {
        Self { tool: tool.into(), code: code.map(str::to_string), node: node.map(str::to_string), name: tool.into(), capabilities: vec![], start_options: None }
    }

    pub fn serves(&self, verb: &str) -> bool {
        self.capabilities.iter().any(|c| c == verb)
    }
}

/// No harness plugin could do what was asked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HarnessError {
    #[error("{0}")]
    Failed(String),
    /// A pid or a name that more than one session answers to.
    #[error("{0}")]
    Ambiguous(String),
    /// A harness owns the process, and cannot tell which of its sessions is calling.
    #[error("{0}")]
    Owned(String),
    /// An id or a name no provider on this node knows.
    #[error("no session on this node has the id or name {}; `list_other` shows them", str_repr(.0))]
    Unknown(String),
}

/// The cached contract table, platform answers and down marks.
#[derive(Default)]
pub struct Table {
    pub(crate) rows: Mutex<Option<(Instant, Vec<Value>)>>,
    platforms: Mutex<HashMap<(String, Option<String>), Value>>,
    /// Down by tool and node: a peer's harness failing says nothing of this node's.
    down: Mutex<HashMap<(String, Option<String>), Instant>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The client timeout of one provider verb.
pub fn timeout_of(verb: &str) -> Duration {
    Duration::from_secs(match verb {
        "start" => 1800,
        "revive_pinned" => 600,
        "resume" => 90,
        "set" => 120,
        "probe" => 25,
        _ => 60,
    })
}

/// The session at `pid` among the `resolve` answers: the one provider that says `mine`. A
/// provider whose process runs many sessions says `mine` with no `session_id` when the call
/// brought no valid key, which is [`HarnessError::Owned`].
pub fn pid_owner(pid: i64, answers: &[(Provider, Value)]) -> Result<(Provider, Value), HarnessError> {
    let mine: Vec<&(Provider, Value)> = answers.iter().filter(|(_, r)| truthy(r.get("mine"))).collect();
    match mine.as_slice() {
        [] => Err(HarnessError::Failed(format!("no harness plugin on this node knows pid {pid} as a session"))),
        [(p, who)] => {
            if text(who, "session_id").is_none() {
                let why = text(who, "error")
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{} owns pid {pid} but cannot tell which of its sessions is calling", p.tool));
                return Err(HarnessError::Owned(why));
            }
            Ok((p.clone(), who.clone()))
        }
        many => {
            let tools: Vec<&str> = many.iter().map(|(p, _)| p.tool.as_str()).collect();
            Err(HarnessError::Ambiguous(format!("pid {pid} is claimed by {}", tools.join(", "))))
        }
    }
}

/// A contract row's `major`, where a missing or zero one reads as 1.
fn major_of(row: &Value) -> i64 {
    match awm_harness::contract::args::int_lenient(row.get("major"), 1) {
        0 => 1,
        m => m,
    }
}

/// `args` without its null values, as a provider is sent them.
fn without_nulls(args: Value) -> Value {
    match args {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(_, v)| !v.is_null()).collect()),
        other => other,
    }
}

impl<G: Gateway> App<G> {
    /// The live providers of the contract, read at most every [`TABLE_FOR`]. A failed read keeps
    /// the last rows.
    async fn contract_rows(&self) -> Vec<Value> {
        let cached = lock(&self.table.rows).clone();
        if let Some((at, rows)) = &cached {
            if !rows.is_empty() && at.elapsed() < TABLE_FOR {
                return rows.clone();
            }
        }
        let stale = cached.map(|(_, r)| r).unwrap_or_default();
        let got = match self.gw.contract_rows("harness", 1).await {
            Ok(got) => got,
            Err(e) => {
                tracing::warn!("reflection: cannot list the providers of {CONTRACT}: {e}");
                return stale;
            }
        };
        let rows: Vec<Value> = got
            .into_iter()
            .filter(|r| text(r, "name").is_some() && major_of(r) == 1)
            .collect();
        *lock(&self.table.rows) = Some((Instant::now(), rows.clone()));
        rows
    }

    /// The `platform` answer of `tool`, kept once it names a known platform code.
    async fn platform_of(&self, tool: &str, node: Option<&str>) -> Option<Value> {
        let key = (tool.to_string(), node.map(str::to_string));
        if let Some(v) = lock(&self.table.platforms).get(&key) {
            return Some(v.clone());
        }
        let out = match self.harness_call(&Provider::new(tool, None, node), "platform", json!({})).await {
            Ok(out) => out,
            Err(e) => {
                tracing::info!("reflection: {e}");
                return None;
            }
        };
        let code = out.get("code").and_then(Value::as_str)?;
        if ids::Platform::from_code(code).is_err() {
            return None;
        }
        lock(&self.table.platforms).insert(key, out.clone());
        Some(out)
    }

    fn is_down(&self, tool: &str, node: Option<&str>) -> bool {
        lock(&self.table.down).get(&(tool.to_string(), node.map(str::to_string))).is_some_and(|until| *until > Instant::now())
    }

    /// Every provider reflection may call, and those left out because a call failed lately.
    pub async fn providers_and_down(&self) -> (Vec<Provider>, Vec<Provider>) {
        let tool = |row: &Value| text(row, "name").unwrap_or_default().to_string();
        let (up, down): (Vec<Value>, Vec<Value>) = self.contract_rows().await.into_iter().partition(|r| !self.is_down(&tool(r), text(r, "node")));
        let platforms = join_all(up.iter().map(|r| async move { self.platform_of(&tool(r), text(r, "node")).await })).await;
        let live = up
            .iter()
            .zip(platforms)
            .filter_map(|(row, platform)| {
                let platform = platform?;
                let mut p = Provider::new(&tool(row), platform.get("code").and_then(Value::as_str), text(row, "node"));
                let words = |key: &str| platform.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
                p.capabilities = words("capabilities").unwrap_or_default();
                p.start_options = words("start_options");
                p.name = text(&platform, "name").unwrap_or(&p.tool).to_string();
                Some(p)
            })
            .collect();
        (live, down.iter().map(|r| Provider::new(&tool(r), None, text(r, "node"))).collect())
    }

    /// Every provider reflection may call, the ones marked down left out.
    pub async fn providers(&self) -> Vec<Provider> {
        self.providers_and_down().await.0
    }

    /// The provider of platform `code`.
    pub async fn for_platform(&self, code: &str) -> Result<Provider, HarnessError> {
        self.providers()
            .await
            .into_iter()
            .find(|p| p.code.as_deref() == Some(code))
            .ok_or_else(|| HarnessError::Failed(format!("no harness plugin for platform {} runs on this node", str_repr(code))))
    }

    /// `verb` on provider `p`. A transport failure marks a provider on another node down. A
    /// result that is not an object reads as `{ok: true, result}`.
    pub async fn harness_call(&self, p: &Provider, verb: &str, args: Value) -> Result<Value, HarnessError> {
        let call = Call::new(&p.tool, verb, without_nulls(args), timeout_of(verb)).node(p.node.as_deref());
        match self.gw.call(call).await {
            Ok(out @ Value::Object(_)) => Ok(out),
            Ok(other) => Ok(json!({"ok": true, "result": other})),
            Err(CallError::Refused(why)) => Err(HarnessError::Failed(why)),
            Err(CallError::Down(why)) => {
                if p.node.as_deref().is_some_and(|n| n != self.node.name()) {
                    lock(&self.table.down).insert((p.tool.clone(), p.node.clone()), Instant::now() + DOWN_FOR);
                }
                Err(HarnessError::Failed(format!("{} did not answer {verb}: {why}", p.tool)))
            }
        }
    }

    /// `verb` on every provider at once, with each one's outcome.
    pub async fn everyone(&self, verb: &str, args: &Value) -> Vec<(Provider, Result<Value, HarnessError>)> {
        self.ask(self.providers().await, verb, args).await
    }

    /// The providers that run on this node.
    pub async fn local_providers(&self) -> Vec<Provider> {
        let here = self.node.name();
        self.providers().await.into_iter().filter(|p| p.node.as_deref().is_none_or(|n| n == here)).collect()
    }

    /// `verb` on every provider of this node. A pid means nothing on another node.
    pub async fn everyone_here(&self, verb: &str, args: &Value) -> Vec<(Provider, Result<Value, HarnessError>)> {
        self.ask(self.local_providers().await, verb, args).await
    }

    async fn ask(&self, providers: Vec<Provider>, verb: &str, args: &Value) -> Vec<(Provider, Result<Value, HarnessError>)> {
        let asks = providers.iter().map(|p| self.harness_call(p, verb, args.clone()));
        providers.iter().cloned().zip(join_all(asks).await).collect()
    }

    /// The answers of every provider that answered `verb`. A failure is logged and skipped.
    pub async fn answers(&self, verb: &str, args: &Value) -> Vec<(Provider, Value)> {
        let mut out = vec![];
        for (p, got) in self.everyone(verb, args).await {
            match got {
                Ok(v) => out.push((p, v)),
                Err(e) => tracing::info!("reflection: {e}"),
            }
        }
        out
    }

    /// The provider of an R9 `session_id`, and what it says about that session.
    pub async fn for_session(&self, session_id: &str) -> Result<(Provider, Value), HarnessError> {
        let p = self.for_platform(platform_of(session_id)).await?;
        let who = self.harness_call(&p, "status", json!({"session_id": session_id})).await?;
        if is_false(&who, "ok") {
            let why = text(&who, "reason")
                .or_else(|| text(&who, "error"))
                .map(str::to_string)
                .unwrap_or_else(|| format!("{} does not know session {session_id}", p.tool));
            return Err(HarnessError::Failed(why));
        }
        let mut who = crate::app::object(&who);
        who.insert("session_id".into(), json!(session_id));
        Ok((p, Value::Object(who)))
    }

    /// The provider of the session `to` names, and the args that name it there: its id.
    pub async fn resolve(&self, to: &Ref) -> Result<(Provider, Map<String, Value>), HarnessError> {
        let (p, sid) = match to {
            Ref::Id(id) => (self.for_platform(id.platform().code()).await?, id.canonical()),
            Ref::Name(name) => self.by_name(name).await?,
        };
        Ok((p, Map::from_iter([("session_id".to_string(), json!(sid))])))
    }

    /// The one session, of every provider, whose whole name is `name`.
    async fn by_name(&self, name: &ids::Name) -> Result<(Provider, String), HarnessError> {
        let mut hits: Vec<(Provider, Value)> = vec![];
        for (p, out) in self.answers("find", &json!({"name": name.display()})).await {
            for row in out.get("sessions").and_then(Value::as_array).into_iter().flatten() {
                if text(row, "session_id").is_some() {
                    hits.push((p.clone(), row.clone()));
                }
            }
        }
        match hits.as_slice() {
            [] => Err(HarnessError::Unknown(name.display().into())),
            [(p, row)] => Ok((p.clone(), text(row, "session_id").unwrap_or_default().into())),
            many => {
                let listed: Vec<String> = many
                    .iter()
                    .map(|(_, r)| format!("{} ({})", text(r, "session_id").unwrap_or_default(), if truthy(r.get("live")) { "live" } else { "stopped" }))
                    .collect();
                Err(HarnessError::Ambiguous(format!(
                    "{} names {} sessions: {}. Pass to: {{id}} with one of them",
                    str_repr(name.display()),
                    many.len(),
                    listed.join(", ")
                )))
            }
        }
    }

    /// The provider and target args of a verb with an optional `to`: the session `to` names,
    /// else the caller's own session through [`App::resolve_caller`].
    pub async fn target(&self, to: Option<&Ref>, frame: &Frame) -> Result<(Provider, Map<String, Value>), HarnessError> {
        if let Some(to) = to {
            return self.resolve(to).await;
        }
        let (p, _who) = self.resolve_caller(frame).await?;
        Ok((p, crate::app::object(&frame.me())))
    }
}
