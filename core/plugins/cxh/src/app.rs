//! The state every verb shares: the server, the records, the reporter, and the reads of a
//! session's row. `control.rs` and `start.rs` hold the verbs that change a session.

use std::sync::Arc;
use std::time::Duration;

use awm_harness::contract::catalogue::{Allowance, Model, Open};
use awm_harness::contract::{self, Reporter};
use awm_plugin_sdk::{CallOpts, Hub};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex, Notify};

use crate::catalogue;
use crate::hooks;
use crate::paths::Paths;
use crate::rpc::{Rpc, RpcError};
use crate::server::{Server, Unavailable};
use crate::store::{thread_of, Record, Store};
use crate::threads::{Effect, Live};

pub const PLATFORM: &str = "cx";
pub const NAME: &str = "Codex";
/// Each read of the allowance is a server call, so one answer serves this long.
const DOC_MAX_BYTES: u64 = 131072;
const USAGE_TTL_MS: i64 = 5 * 60 * 1000;

pub const CAPABILITIES: [&str; 8] =
    ["models", "allowance", "shared_process", "mcp", "pending", "revive_pinned", "revive_report", "live_session_ids"];
/// Every argument `start` honours. A start that sets another is refused by name before it begins.
pub const START_OPTIONS: [&str; 14] = [
    "project", "scope", "suggest", "prompt", "system_prompt", "name", "model", "effort", "permission", "pin", "brief", "started_by",
    "replaces", "tags",
];

/// Why a verb did not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    Refused(String),
    /// The harness has no such thing, whatever the arguments.
    Unsupported(String),
}

impl Fail {
    pub fn refused(why: impl Into<String>) -> Self {
        Self::Refused(why.into())
    }

    pub fn json(self) -> Value {
        match self {
            Self::Refused(why) => contract::refusal(why),
            Self::Unsupported(what) => contract::unsupported(format!("Codex cannot {what}")),
        }
    }
}

impl From<Unavailable> for Fail {
    fn from(e: Unavailable) -> Self {
        Self::Refused(e.0)
    }
}

impl From<RpcError> for Fail {
    fn from(e: RpcError) -> Self {
        Self::Refused(e.to_string())
    }
}

pub type Done<T = Value> = Result<T, Fail>;

/// The calling session of a verb, when the call names one.
#[derive(Debug, Clone, Default)]
pub struct Who {
    pub session: Option<String>,
    /// The call runs at the trusted level.
    pub trusted: bool,
    /// A plugin made the call, not an agent through the gateway.
    pub plugin: bool,
}

impl Who {
    /// Whether this caller may approve a plan: a person's trusted call, or a plugin acting for
    /// one, and never a call that names a session. A session that drops its key arrives with no
    /// session and no trust, so it is not let in by being unnamed.
    pub fn may_approve(&self) -> bool {
        self.session.is_none() && (self.trusted || self.plugin)
    }
}

pub struct App {
    pub paths: Paths,
    pub store: Store,
    pub server: Server,
    pub hub: Hub,
    pub reporter: Reporter,
    /// Lifecycle events for reflection: `started`, `stopped`, `renamed`.
    pub events: mpsc::UnboundedSender<Value>,
    /// Signalled whenever a connection to the server is made.
    pub connected: Notify,
    pub usage: Mutex<Option<Allowance>>,
    /// Serialises the name check and the thread start, so two starts of one name cannot both pass.
    pub start_lock: Mutex<()>,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

impl App {
    pub fn new(paths: Paths, hub: Hub) -> anyhow::Result<(Arc<Self>, mpsc::UnboundedReceiver<Effect>, mpsc::UnboundedReceiver<Value>)> {
        let store = Store::open(&paths.state_dir, &paths.secret(), paths.sessions_dir())?;
        let (effects_tx, effects) = mpsc::unbounded_channel();
        let (events, events_rx) = mpsc::unbounded_channel();
        let reporter = Reporter::new(hub.clone(), paths.spool());
        let app = Arc::new(Self {
            server: Server::new(paths.clone(), effects_tx),
            paths,
            store,
            hub,
            reporter,
            events,
            connected: Notify::new(),
            usage: Mutex::default(),
            start_lock: Mutex::default(),
        });
        Ok((app, effects, events_rx))
    }

    /// A connection to the server, starting it when none runs.
    pub async fn rpc(&self) -> Done<Arc<Rpc>> {
        let (rpc, fresh) = self.server.connect(true).await?;
        if fresh {
            self.on_connect(&rpc).await;
        }
        Ok(rpc)
    }

    /// The connection if a server already runs, with nothing started.
    pub async fn attached(&self) -> Option<Arc<Rpc>> {
        if let Some(rpc) = self.server.peek().await {
            return Some(rpc);
        }
        let (rpc, fresh) = self.server.connect(false).await.ok()?;
        if fresh {
            self.on_connect(&rpc).await;
        }
        Some(rpc)
    }

    /// What a new connection needs: awm's hooks installed and trusted, and the state of the
    /// threads this plugin owns, which no notification has yet reported.
    async fn on_connect(&self, rpc: &Arc<Rpc>) {
        // Codex stops reading instructions at 32 KB, and loadout's rendered AGENTS.md alone nears that.
        let edits = [
            json!({"keyPath": "project_doc_max_bytes", "value": DOC_MAX_BYTES, "mergeStrategy": "replace"}),
            json!({"keyPath": "project_doc_fallback_filenames", "value": ["CLAUDE.md"], "mergeStrategy": "replace"}),
        ];
        if let Err(e) = rpc.call("config/batchWrite", json!({"edits": edits})).await {
            tracing::warn!("cxh: could not set the instruction file limits: {e}");
        }
        let done = hooks::reconcile(&self.paths, rpc).await;
        if !done.changes.is_empty() || done.trusted > 0 {
            tracing::info!("cxh: hooks reconciled: {} changed, {} trusted", done.changes.len(), done.trusted);
        }
        if !done.unknown.is_empty() {
            tracing::warn!("cxh: hooks.json holds entries no table accounts for, left untrusted: {}", done.unknown.join("; "));
        }
        if let Ok(loaded) = rpc.call("thread/loaded/list", json!({})).await {
            for id in loaded["data"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if self.store.get(id).is_none() {
                    continue;
                }
                if let Ok(read) = rpc.call("thread/read", json!({"threadId": id})).await {
                    self.server.tracker.set_status(id, &read["thread"]["status"]);
                }
            }
        }
        self.connected.notify_waiters();
    }

    pub fn live(&self, rec: &Record) -> Live {
        self.server.tracker.get(&rec.thread).unwrap_or_default()
    }

    /// The session a verb names: `session_id`, else the calling session.
    pub fn target(&self, args: &Value, who: &Who) -> Done<Record> {
        let named = text(args, "session_id").map(str::to_string).or_else(|| who.session.clone());
        let Some(sid) = named else { return Err(Fail::refused("name a session with session_id")) };
        let unknown = || Fail::refused(format!("no Codex session matches '{sid}'"));
        self.store.get(&thread_of(&sid).ok_or_else(unknown)?).ok_or_else(unknown)
    }

    pub fn open_of(&self, rec: &Record) -> Value {
        json!(Open::Command(self.paths.open_command(&rec.thread)))
    }

    /// A session as `status` and `list` show it.
    pub fn row(&self, rec: &Record) -> Value {
        let live = self.live(rec);
        // A session that is neither retired nor parked is live, loaded in the server or not: an idle
        // thread unloads about a minute after its last subscriber, and its scope is still its.
        let up = rec.is_live();
        let state = if !up { "stopped" } else if live.loaded() { live.state() } else { "idle" };
        let place = if rec.project.is_some() { json!(format!("{}/{}", rec.project.as_deref().unwrap_or(""), rec.scope.as_deref().unwrap_or(""))) } else { Value::Null };
        json!({
            "session_id": rec.session_id(), "job": null, "name": rec.name, "pid": null,
            "live": up, "alive": up, "kind": awm_plugin_sdk::holders::kind_of(Some("background")),
            "state": state, "loaded": live.loaded(),
            "cwd": rec.cwd, "project": rec.project, "scope": rec.scope, "place": place,
            "parent": rec.parent, "transcript": rec.rollout, "pinned": rec.pinned, "started_by": rec.started_by,
            "model": live.model.as_ref().unwrap_or(&rec.model), "effort": live.effort.clone().or_else(|| rec.effort.clone()),
            "mode": if rec.plan_mode { "plan" } else { "default" },
            "retired": rec.retired,
            "open": self.open_of(rec),
        })
    }

    pub async fn status(&self, args: &Value, who: &Who) -> Done {
        let rec = self.target(args, who)?;
        self.attached().await;
        let mut row = self.row(&rec);
        row["ok"] = json!(true);
        Ok(row)
    }

    pub fn find(&self, name: &str) -> Value {
        let sessions: Vec<Value> = self
            .store
            .all()
            .into_iter()
            .filter(|r| !r.retired && r.name.trim().to_lowercase() == name.trim().to_lowercase())
            .map(|r| {
                let row = self.row(&r);
                json!({"session_id": row["session_id"], "name": row["name"], "job": null, "live": row["live"]})
            })
            .collect();
        json!({"ok": true, "sessions": sessions})
    }

    pub async fn list(&self, args: &Value) -> Value {
        self.attached().await;
        let stopped = args.get("include_stopped").is_some_and(|v| matches!(v, Value::Bool(true)) || v.as_str() == Some("true"));
        let wanted = |k: &str, v: &Option<String>| text(args, k).is_none_or(|w| v.as_deref() == Some(w));
        let mut rows: Vec<Value> = self
            .store
            .all()
            .iter()
            .filter(|r| wanted("project", &r.project) && wanted("scope", &r.scope))
            .map(|r| self.row(r))
            .filter(|row| stopped || row["live"] == true)
            .collect();
        rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        json!({"ok": true, "sessions": rows})
    }

    pub async fn models(&self) -> Done {
        let rpc = self.rpc().await?;
        let list = rpc.call("model/list", json!({})).await?;
        Ok(json!({"ok": true, "models": catalogue::models(&list)}))
    }

    /// The catalogue as `choose` of a start needs it.
    pub async fn catalogue(&self, rpc: &Rpc) -> Done<Vec<Model>> {
        Ok(catalogue::models(&rpc.call("model/list", json!({})).await?))
    }

    pub async fn allowance(&self) -> Done {
        let mut held = self.usage.lock().await;
        let now = now_ms();
        if let Some(a) = held.as_ref().filter(|a| now - a.at_ms < USAGE_TTL_MS) {
            return Ok(json!({"ok": true, "allowance": [a]}));
        }
        let got = match self.rpc().await {
            Ok(rpc) => match rpc.call("account/rateLimits/read", json!({})).await {
                Ok(read) => catalogue::allowance(&read, now),
                Err(e) => Allowance { service: "chatgpt".into(), label: "ChatGPT".into(), at_ms: now, error: Some(format!("{e}")), ..Allowance::default() },
            },
            Err(Fail::Refused(why)) => Allowance { service: "chatgpt".into(), label: "ChatGPT".into(), at_ms: now, error: Some(why), ..Allowance::default() },
            Err(f) => return Err(f),
        };
        *held = got.error.is_none().then(|| got.clone());
        Ok(json!({"ok": true, "allowance": [got]}))
    }

    /// The Codex thread ids a running process holds: every thread the server has loaded, and a
    /// thread a person resumed in a terminal of their own.
    pub async fn live_session_ids(&self) -> Done {
        self.attached().await;
        let mut ids = self.server.tracker.loaded_threads();
        for (_, argv) in awm_plugin_sdk::procfs::all_cmdlines() {
            let codex = argv.first().is_some_and(|a| a.rsplit('/').next().is_some_and(|n| n.starts_with("codex")));
            if let (true, Some(at)) = (codex, argv.iter().position(|a| a == "resume")) {
                ids.extend(argv.get(at + 1).filter(|a| uuid::Uuid::parse_str(a).is_ok()).cloned());
            }
        }
        ids.sort();
        ids.dedup();
        Ok(json!({"ok": true, "session_ids": ids}))
    }

    pub fn pending(&self) -> Value {
        let mut rows = vec![];
        for entry in std::fs::read_dir(self.paths.promises_dir()).into_iter().flatten().flatten() {
            if let Some(v) = std::fs::read(entry.path()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
                rows.push(v);
            }
        }
        rows.sort_by_key(|r| r["created_ms"].as_i64());
        json!({"ok": true, "pending": rows})
    }

    pub fn platform(&self) -> Value {
        contract::platform(PLATFORM, NAME, &CAPABILITIES, &START_OPTIONS)
    }

    /// Tell reflection a session started, stopped or was renamed. A refusal is dropped: a
    /// lifecycle event is not a ticket.
    pub fn announce(&self, kind: &str, rec: &Record) {
        let _ = self.events.send(json!({
            "kind": kind, "session_id": rec.session_id(), "name": rec.name, "cwd": rec.cwd,
            "session_kind": "background", "job": null,
        }));
    }
}

/// Send each lifecycle event to reflection, in order.
pub async fn report_events(hub: Hub, mut rx: mpsc::UnboundedReceiver<Value>) {
    while let Some(ev) = rx.recv().await {
        let kind = ev["kind"].as_str().unwrap_or_default().to_string();
        let opts = CallOpts { timeout: Duration::from_secs(5), ..CallOpts::default() };
        match hub.call_with("reflection", "harness_event", ev, &opts).await {
            Ok(a) if a.get("ok") != Some(&json!(false)) => {}
            Ok(a) => tracing::debug!("cxh: the {kind} event was refused: {a}"),
            Err(e) => tracing::debug!("cxh: the {kind} event was dropped: {e}"),
        }
    }
}
