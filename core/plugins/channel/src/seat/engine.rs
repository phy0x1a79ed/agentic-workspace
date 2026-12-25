//! The seats of this node: every message in a seated chat goes to that chat's one agent, which
//! this plugin starts here and keeps for as long as it runs.
//!
//! A seat is `empty`, `starting` or `occupied`. An empty seat whose agent stopped with its
//! conversation kept lists as `asleep`, and its next line resumes that conversation: the seat
//! alone brings its agents back, so the harness never pins them. Every line goes into the
//! durable `seat_queue` first, and leaves it only when reflection took it, so no line is lost to
//! a dead agent, a failed push or a restart. Each seat's work runs under its own lock, and each
//! transition writes the database before it acts. [`Seats::drive`] reconciles one seat with its
//! queue and the clock, and every event and the tick only call it.
//!
//! Nothing here depends on the link to social. What social should hear goes in the outbox.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;
use awm_plugin_sdk::push::Outcome;
use awm_plugin_sdk::Backoff;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::brief;
use super::store::{Decl, Failure, Latest, Queued, Seat, Seed, State, Store, ROOM};

/// Transitions one look at a seat may take before it waits for the next tick.
const STEPS_PER_LOOK: usize = 3;

/// How long a started agent has to come up.
pub const UP_S: f64 = 180.0;
/// How long one line is retried before the seat counts its agent lost.
pub const PUSH_RETRY_S: f64 = 120.0;
/// The shortest wait before a seat's overdue clock is looked at again.
pub const TICK_S: u64 = 15;
/// How long a seat's agent may go with no message and no turn before the seat stops it.
pub const IDLE_S: f64 = 4.0 * 3600.0;


/// What `start_other` answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Started {
    Session(String),
    Refused(String),
}

/// Everything a seat does outside its own database.
#[async_trait]
pub trait World: Send + Sync {
    fn now(&self) -> f64;
    async fn sleep(&self, secs: f64);
    /// `reflection start_other` here.
    async fn start(&self, spec: Value) -> Started;
    /// `reflection resume_other` on a session the seat stopped, on `model` at `effort`, typing
    /// `prompt`, then the switch `remote_control` applied to the session it comes back as.
    async fn resume(&self, session: &str, model: &str, effort: &str, prompt: &str, remote_control: bool, name: &str) -> Started;
    /// `reflection stop_other`, or why it failed.
    async fn stop(&self, session: &str) -> Result<(), String>;
    /// `reflection message`: one line typed into `session`, after `from channel@<node>: `.
    async fn push(&self, session: &str, line: &str) -> Outcome;
    /// The harness's own `send`: Tony's words typed into `session` as he wrote them, with no sender before them.
    async fn say(&self, session: &str, text: &str) -> Outcome;
    /// The live sessions here, or None when it cannot tell.
    async fn live(&self) -> Option<Agents>;
    /// Whether the seat's scope exists here, or None when it cannot tell.
    async fn scope_ready(&self, project: &str, scope: &str) -> Option<bool>;
    /// `reflection remote_control` on `session`, or why it failed.
    async fn remote_control(&self, session: &str, on: bool, name: &str) -> Result<(), String>;
    /// `reflection rename` on `session`, or why it failed.
    async fn rename(&self, session: &str, name: &str) -> Result<(), String>;
    /// This node's sessions as `reflection list_other` gives them, or None when it cannot tell.
    async fn sessions(&self) -> Option<Vec<Value>>;
    /// `reflection trust_set` on `session`, or why it failed.
    async fn trust_set(&self, session: &str, level: &str) -> Result<(), String>;
    /// `reflection cd` on `session` into the scope's worktree, when it exists here.
    async fn cd(&self, session: &str, project: &str, scope: &str) -> Result<(), String>;
    /// Type one line into a hand-mounted chat's holder.
    fn hand(&self, session: &str, line: &str);
    /// Queue one row for social.
    async fn up(&self, kind: &str, body: Value);
}

/// What social sets for every seat. It arrives on each pull and is kept across a restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub paused: bool,
    pub project: String,
    pub model: String,
    pub effort: String,
    /// The seat docs on this node: `seat-sop.md` and `briefs/`.
    pub docs: String,
}

impl Default for Settings {
    /// Paused until social has said otherwise.
    fn default() -> Self {
        Self { paused: true, project: String::new(), model: String::new(), effort: String::new(), docs: String::new() }
    }
}

/// One line social sent for a seat.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Incoming {
    pub id: i64,
    pub seat: Decl,
    pub message_id: String,
    pub thread_id: String,
    pub line: String,
    /// The sender's name when the sender is outside the lab.
    pub outside: String,
    /// The first message of a new seat.
    pub new: bool,
    /// A line that waited in social before seats moved here, which a pause does not discard.
    pub kept: bool,
    /// The sender's own words, for the chat commands.
    pub text: String,
}

/// What a chat member sends to drop the seat's conversation and start a new agent.
pub const RESET_COMMAND: &str = "!reset";
const RESET_HINT: &str = "Send !reset to clear this conversation and try again.";

/// What a switch did to the seat's live session.
#[derive(Debug, Clone, PartialEq)]
pub enum Live {
    /// The seat has no live session to switch.
    None,
    Applied,
    Failed(String),
}

impl Live {
    /// How the seat event tells Ops the answer: `failed: <why>` when it failed.
    fn as_text(&self) -> String {
        match self {
            Self::None => "none".into(),
            Self::Applied => "applied".into(),
            Self::Failed(why) => format!("failed: {why}"),
        }
    }
}

type Key = (String, String);

/// What this node's session list says of one live session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Agent {
    pub name: String,
    /// Its claude.ai link, empty while its Remote Control is off.
    pub link: String,
    pub busy: bool,
    /// When its session last changed state, in epoch seconds, or 0 when unknown. Once it waits,
    /// this is the end of its last turn.
    pub active_at: f64,
    /// The CLI prompt it waits on mid-turn, which nobody in a chat can answer; empty when none.
    pub stuck: String,
}

/// Each live session here.
pub type Agents = HashMap<String, Agent>;

/// What a claim did: the seats the session let go of, and the occupant it stopped.
#[derive(Debug, PartialEq)]
pub struct Claimed {
    pub released: Vec<String>,
    pub stopped: Option<String>,
}

/// Take the seat's Remote Control state from its live session. True when that changed the seat.
fn sync_rc(seat: &mut Seat, live: Option<&Agents>) -> bool {
    let Some(link) = live.and_then(|l| l.get(&seat.session_id)).map(|a| &a.link) else { return false };
    if seat.rc_url == *link && seat.remote_control != link.is_empty() {
        return false;
    }
    seat.remote_control = !link.is_empty();
    seat.rc_url = link.clone();
    true
}

pub struct Seats {
    pub store: Store,
    settings: RwLock<Settings>,
    world: Arc<dyn World>,
    locks: Mutex<HashMap<Key, Arc<tokio::sync::Mutex<()>>>>,
    reported_live: Mutex<Option<Vec<String>>>,
    /// When each occupied seat's agent goes idle, as last seen, for the tick's timer.
    idle_at: Mutex<HashMap<Key, f64>>,
    /// The stuck agent each seat's chat was last told of, so it is told once.
    told_stuck: Mutex<HashMap<Key, String>>,
    /// The question a Houston seat's agent has open, which holds the seat's lines back.
    asking: Mutex<HashMap<Key, String>>,
    /// The `session/name` each seat last renamed back, so a rename still queued is not typed again.
    renamed: Mutex<HashMap<Key, String>>,
    wake: tokio::sync::Notify,
}

/// The sender and words of a line someone sent, `[<path>/<sender>, <level>…] <text>`; None for
/// the seat's own lines and the room's notices.
fn spoken(line: &str) -> Option<(&str, &str)> {
    let (head, text) = line.strip_prefix('[')?.split_once("] ")?;
    let who = head.split_once(", ")?.0.rsplit('/').next()?;
    let text = match text.strip_prefix('\u{21b3}') {
        Some(threaded) => threaded.split_once(' ').map_or("", |(_, t)| t),
        None => text,
    };
    Some((who, text))
}

/// The question that a refused send found open in the agent's terminal.
fn open_question(refusal: &str) -> Option<String> {
    let v: Value = serde_json::from_str(refusal).ok()?;
    let seen = v["seen"].as_str().filter(|s| !s.is_empty()).or(v["reason"].as_str()).unwrap_or("a question in its terminal");
    (v["kind"] == "modal").then(|| seen.to_string())
}

fn label(s: &Seat) -> String {
    let d = &s.decl;
    if s.is_room() {
        return format!("room {}/{}", d.project, d.scope);
    }
    let server = if d.kind == "dm" || d.server.is_empty() { d.account.clone() } else { d.server.clone() };
    let chat = match d.kind.as_str() {
        "dm" => format!("DM {}", d.slug),
        "group" => d.channel_name.clone(),
        _ => format!("#{}", d.channel_name.trim_start_matches('#')),
    };
    format!("{server}/{chat}")
}

impl Seats {
    pub fn new(store: Store, settings: Settings, world: Arc<dyn World>) -> Arc<Self> {
        Arc::new(Self { store, asking: Default::default(), settings: RwLock::new(settings), world, locks: Mutex::new(HashMap::new()), reported_live: Mutex::new(None), idle_at: Mutex::new(HashMap::new()), told_stuck: Mutex::new(HashMap::new()), renamed: Mutex::new(HashMap::new()), wake: tokio::sync::Notify::new() })
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn paused(&self) -> bool {
        self.settings.read().unwrap_or_else(|p| p.into_inner()).paused
    }

    /// Take what social set. Going from paused to on posts the summary of what was missed.
    pub async fn configure(self: &Arc<Self>, settings: Settings) {
        {
            let mut held = self.settings.write().unwrap_or_else(|p| p.into_inner());
            if *held == settings {
                return;
            }
            *held = settings.clone();
        }
        self.store.set_meta("settings", &serde_json::to_string(&settings).unwrap_or_default()).await;
        self.report_all().await;
        if !settings.paused {
            self.unpause_summary().await;
            self.wake();
        }
    }

    /// Write the row, and tell social when what it shows of the seat changed.
    async fn save(&self, s: &Seat) {
        if self.store.save(s).await {
            self.report(s, None).await;
        }
    }

    /// The model and effort the seat's next agent runs on: the board's pick, else social's, else
    /// the node's.
    pub fn pair(&self, s: &Seat) -> (String, String) {
        [(&s.pick_model, &s.pick_effort), (&s.decl.model, &s.decl.effort)]
            .into_iter()
            .find(|(model, _)| !model.is_empty())
            .map(|(model, effort)| (model.clone(), effort.clone()))
            .unwrap_or_else(|| {
                let settings = self.settings();
                (settings.model, settings.effort)
            })
    }

    /// The project the seat's agent runs in: its own, else social's.
    fn project(&self, s: &Seat) -> String {
        Some(s.decl.project.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| self.settings().project)
    }

    /// What `channel list` and `social seats` show of the seat.
    pub async fn public(&self, s: &Seat) -> Value {
        let mut public = s.public(self.queued(s.account(), s.channel()).await);
        let (model, effort) = self.pair(s);
        public["model"] = json!(model);
        public["effort"] = json!(effort);
        public["paused"] = json!(self.paused());
        public["asking"] = json!(self.asking.lock().unwrap().get(&s.key()));
        public
    }

    /// The seat's newest line someone spoke, which Houston shows under it.
    pub async fn last_line(&self, s: &Seat) -> Value {
        let said = |line: &str, at: f64, person: bool| {
            let (who, text) = if person { ("Tony", line) } else { spoken(line)? };
            Some(json!({"who": who, "text": text, "at": at}))
        };
        self.store.newest(s.account(), s.channel(), said).await.unwrap_or(Value::Null)
    }

    /// Tony's own lines that the seat's agent has not taken yet, oldest first.
    pub async fn waiting(&self, s: &Seat) -> Value {
        self.store.pending(s.account(), s.channel()).await.into_iter().filter(|q| q.person).map(|q| q.line).collect()
    }

    /// Tell social what it shows of the seat. `answer` is `(key, text)` for a flip or a refresh
    /// from Ops, which social passes on even when nothing changed.
    async fn report(&self, s: &Seat, answer: Option<(&str, &str)>) {
        let public = self.public(s).await;
        let mut event = s.event(&super::now_iso());
        for key in ["model", "effort", "refresh", "held", "paused"] {
            event[key] = public[key].clone();
        }
        event["hold_until"] = public["breaker"]["hold_until"].clone();
        if let Some((key, text)) = answer {
            event[key] = json!(text);
        }
        self.world
            .up("seat", json!({"account": s.account(), "channel_id": s.channel(), "state": s.state.as_str(), "session_id": s.session_id, "remote_control": s.remote_control, "rc_url": s.rc_url, "public": public, "event": event}))
            .await;
    }

    /// Tell social what it shows of every seat: at boot, and when the node's model or effort
    /// changed under the seats that use them.
    pub async fn report_all(&self) {
        for s in self.store.all().await {
            self.report(&s, None).await;
        }
    }

    /// The session name a seat's agent gets: Remote Control writes each `/` as `-` (R146).
    /// The session name as a plain label, which `/rc` takes: each run of other characters as `-`.
    fn rc_name(s: &Seat) -> String {
        let mut out = String::new();
        for c in s.decl.name.chars() {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                out.push(c);
            } else if !out.ends_with('-') {
                out.push('-');
            }
        }
        out.trim_matches(|c| "-._".contains(c)).chars().take(64).collect()
    }

    fn lock(&self, key: &Key) -> Arc<tokio::sync::Mutex<()>> {
        self.locks.lock().unwrap().entry(key.clone()).or_default().clone()
    }

    async fn notice(&self, text: &str) {
        self.world.up("notice", json!({"text": text})).await;
    }

    async fn ask(&self, kind: &str, text: &str) {
        self.world.up("ask", json!({"kind": kind, "text": text})).await;
    }

    /// Say what went wrong in the seat's own chat, where its people wait on an answer.
    async fn tell(&self, seat: &Seat, text: &str) {
        if !seat.is_room() {
            self.world.up("send", json!({"account": seat.account(), "channel": seat.channel(), "text": format!("[seat] {text}")})).await;
        }
    }

    /// Stop an agent the seat gives up on, so it frees the scope its next agent claims.
    async fn stop_abandoned(&self, seat: &Seat) {
        if seat.adopted || seat.session_id.is_empty() {
            return;
        }
        if let Err(why) = self.world.stop(&seat.session_id).await {
            tracing::info!("seat {}: stopping its abandoned agent {} failed: {why}", label(seat), seat.session_id);
        }
    }

    async fn mounted(&self, s: &Seat, session: &str) {
        if s.is_room() {
            return;
        }
        self.world.up("mount", json!({"account": s.account(), "channel_id": s.channel(), "channel_name": s.decl.channel_name, "session_id": session, "session_name": s.decl.name})).await;
    }

    async fn unbind(&self, seat: &Seat) {
        if seat.is_room() {
            return;
        }
        self.world.up("unmount", json!({"account": seat.account(), "channel_id": seat.channel(), "session_id": seat.session_id})).await;
    }

    /// Record the line an agent answers by default. A line that names no message, a room's or an agent's, leaves the last one standing.
    async fn set_line(&self, session: &str, latest: Latest, now: f64) {
        if latest.message_id.is_empty() {
            return;
        }
        if latest.account != ROOM {
            self.world.up("line", json!({"session_id": session, "account": latest.account, "channel_id": latest.channel, "thread_id": latest.thread, "message_id": latest.message_id})).await;
        }
        self.store.set_line(session, &latest, now).await;
    }

    /// The seat this row names, created or brought up to date from social's declaration.
    pub async fn upsert(&self, decl: &Decl) -> Seat {
        match self.store.get(&decl.account, &decl.channel_id).await {
            Some(mut s) => {
                if s.decl != *decl {
                    s.decl = decl.clone();
                    self.save(&s).await;
                }
                s
            }
            None => {
                let s = Seat { decl: decl.clone(), ..Default::default() };
                self.save(&s).await;
                s
            }
        }
    }

    /// A seat's state from social's old database. It never overwrites a seat already here.
    pub async fn seed(&self, decl: Decl, seed: Seed) {
        if self.store.get(&decl.account, &decl.channel_id).await.is_none() {
            self.save(&Seat::seeded(decl, seed)).await;
        }
    }

    /// Take one line from social.
    pub async fn take(self: &Arc<Self>, m: Incoming) {
        let seat = self.upsert(&m.seat).await;
        if m.outside.is_empty() && m.text.trim().eq_ignore_ascii_case(RESET_COMMAND) {
            return self.start_over(seat.key()).await;
        }
        let Some(mut seat) = self.queue(seat, Some(m.id), &m.message_id, &m.thread_id, &m.line, false, m.kept).await else { return };
        if !m.outside.is_empty() && seat.held != "admitted" && !seat.held.starts_with("outside") {
            seat.held = format!("outside:{}", m.outside);
            self.save(&seat).await;
            self.ask("blocked", &format!("A sender outside the lab wrote in the seat {}. Its messages wait until `channel patch kind=seat name={} action=admit` on {}.", label(&seat), seat.name(), seat.decl.node)).await;
            return;
        }
        if m.new {
            self.world.up("tag", json!({"name": format!("user:{}", seat.decl.slug), "description": format!("journals of the seat agent for {}", seat.decl.slug)})).await;
            if seat.decl.kind == "dm" {
                self.ask("review", &format!("A new DM seat opened: {} on {}. Its agent starts now.", label(&seat), seat.decl.node)).await;
            }
        }
        self.spawn_drive(seat.key());
    }

    /// Take one line that names no chat message: a room message, an agent's, or Tony's own
    /// words from Houston when `person`. False when the seat is gone.
    pub async fn take_line(self: &Arc<Self>, key: &Key, line: &str, person: bool) -> bool {
        let Some(seat) = self.store.get(&key.0, &key.1).await else { return false };
        if self.queue(seat, None, "", "", line, person, false).await.is_some() {
            self.spawn_drive(key.clone());
        }
        true
    }

    /// Queue one line for the seat, or count it missed while paused with nobody seated.
    #[allow(clippy::too_many_arguments)]
    async fn queue(&self, mut seat: Seat, origin: Option<i64>, message_id: &str, thread_id: &str, line: &str, person: bool, kept: bool) -> Option<Seat> {
        let now = self.world.now();
        if self.paused() && seat.state == State::Empty && !kept {
            seat.missed += 1;
            self.save(&seat).await;
            return None;
        }
        self.store.enqueue(origin, seat.account(), seat.channel(), message_id, thread_id, line, person, now).await;
        seat.last_message = now;
        self.save(&seat).await;
        Some(seat)
    }

    fn spawn_drive(self: &Arc<Self>, key: Key) {
        let me = self.clone();
        tokio::spawn(async move { me.drive(&key, None).await });
    }

    /// Record the room's link once channel gave it.
    pub async fn set_room_link(&self, key: &Key, link: &str) {
        let lock = self.lock(key);
        let _held = lock.lock().await;
        if let Some(mut s) = self.store.get(&key.0, &key.1).await.filter(|s| s.room_link != link) {
            s.room_link = link.into();
            self.save(&s).await;
        }
    }

    /// Bring one seat in line with its queue and the clock. `live` is this node's live sessions
    /// when the caller knows them.
    pub async fn drive(self: &Arc<Self>, key: &Key, live: Option<&Agents>) {
        let lock = self.lock(key);
        let _held = lock.lock().await;
        // A session started or adopted since `live` was read is not in it, and is not gone.
        let newer = match live {
            Some(l) => self.store.get(&key.0, &key.1).await.is_some_and(|s| !s.session_id.is_empty() && !l.contains_key(&s.session_id)),
            None => false,
        };
        let reread = if newer { self.world.live().await } else { None };
        let live = if newer { reread.as_ref() } else { live };
        for _ in 0..STEPS_PER_LOOK {
            let Some(seat) = self.store.get(&key.0, &key.1).await else { return };
            if !self.step(seat, live).await {
                return;
            }
        }
    }

    /// One transition. True when the seat should be looked at again at once.
    async fn step(self: &Arc<Self>, mut seat: Seat, live: Option<&Agents>) -> bool {
        let now = self.world.now();
        let pending = self.store.pending(seat.account(), seat.channel()).await;
        let gone = |s: &Seat| live.is_some_and(|l| !l.contains_key(&s.session_id));
        match seat.state {
            State::Empty => {
                let held = seat.held.starts_with("outside") || seat.held == "scope";
                if pending.is_empty() || self.paused() || held || !seat.breaker.allows(now) {
                    return false;
                }
                self.cold_start(seat, &pending).await;
                false
            }
            State::Starting => {
                if !seat.session_id.is_empty() && live.is_some_and(|l| l.contains_key(&seat.session_id)) {
                    return self.up(seat, now, live).await;
                }
                if now >= seat.deadline {
                    let here = match live {
                        Some(l) => Some(l.clone()),
                        None => self.world.live().await,
                    };
                    match here {
                        // Cannot tell: a start is never given up on a guess.
                        None => return false,
                        Some(l) if !seat.session_id.is_empty() && l.contains_key(&seat.session_id) => return self.up(seat, now, Some(&l)).await,
                        Some(_) => {}
                    }
                    tracing::info!("seat {}: its agent {} did not come up", label(&seat), seat.session_id);
                    self.failed_start(seat, "its agent did not come up within 3 minutes").await;
                    return true;
                }
                false
            }
            State::Occupied => {
                if gone(&seat) {
                    self.lost(&mut seat, "ended", true).await;
                    return !pending.is_empty();
                }
                if sync_rc(&mut seat, live) {
                    self.save(&seat).await;
                }
                self.keep_name(&seat, live).await;
                if let Some(prompt) = live.and_then(|l| l.get(&seat.session_id)).map(|a| a.stuck.as_str()).filter(|p| !p.is_empty()) {
                    self.stuck(&seat, prompt).await;
                }
                if !pending.is_empty() {
                    if let Err(refused) = self.pump(&mut seat, &pending).await {
                        if let Some(why) = refused {
                            self.stop_abandoned(&seat).await;
                            self.tell(&seat, &format!("The agent for this chat stopped taking messages ({why}), so a new one starts on your messages now.")).await;
                        }
                        // Only the roster tells a vanished agent: a push that finds it gone could find it gone again.
                        self.lost(&mut seat, "stopped taking messages", false).await;
                        return true;
                    }
                }
                self.stop_if_idle(seat, live, now).await
            }
        }
    }

    /// A seat's agent carries the seat's name, which finds it again after a lost save. One that
    /// renamed itself, or was adopted under its own name, is renamed back once per name it took.
    async fn keep_name(&self, seat: &Seat, live: Option<&Agents>) {
        let Some(name) = live.and_then(|l| l.get(&seat.session_id)).map(|a| a.name.as_str()).filter(|n| !n.is_empty() && *n != seat.decl.name) else { return };
        let tried = format!("{}/{name}", seat.session_id);
        if self.renamed.lock().unwrap().insert(seat.key(), tried.clone()).as_deref() == Some(tried.as_str()) {
            return;
        }
        tracing::info!("seat {}: its agent {} is named {name}; renaming it back", label(seat), seat.session_id);
        if let Err(why) = self.world.rename(&seat.session_id, &seat.decl.name).await {
            tracing::info!("seat {}: renaming {} back failed: {why}", label(seat), seat.session_id);
        }
    }

    /// The started agent is up: its brief's lines are delivered.
    async fn up(&self, mut seat: Seat, now: f64, live: Option<&Agents>) -> bool {
        let briefed = self.store.pending(seat.account(), seat.channel()).await;
        let latest = match briefed.iter().rev().find(|q| q.briefed_to == seat.session_id && !q.message_id.is_empty()) {
            Some(last) => Some(Latest { account: seat.account().into(), channel: seat.channel().into(), thread: last.thread_id.clone(), message_id: last.message_id.clone() }),
            // A refresh's own line names no message: the agent answers where its predecessor did.
            None => self.store.line(&seat.previous.session_id).await,
        };
        if let Some(latest) = latest {
            self.set_line(&seat.session_id, latest, now).await;
        }
        self.store.deliver_briefed(seat.account(), seat.channel(), &seat.session_id, now).await;
        seat.state = State::Occupied;
        seat.breaker.attempts.clear();
        sync_rc(&mut seat, live);
        self.save(&seat).await;
        true
    }

    /// Stop the seat's agent once it went `IDLE_S` with no message and no turn, else note when
    /// it would. Only an agent the seat started, and never mid-turn. True when it stopped.
    async fn stop_if_idle(&self, mut seat: Seat, live: Option<&Agents>, now: f64) -> bool {
        let Some(live) = live else { return false };
        let at = match live.get(&seat.session_id) {
            _ if seat.adopted => None,
            Some(a) if a.busy => Some(now + IDLE_S),
            // No event marks the end of a turn, so a refresh waits on the tick's next look.
            Some(_) if seat.refresh => Some(now),
            Some(a) if a.active_at > 0.0 => Some(seat.last_message.max(a.active_at) + IDLE_S),
            _ => None,
        };
        {
            let mut idle_at = self.idle_at.lock().unwrap();
            match at {
                Some(at) => idle_at.insert(seat.key(), at),
                None => idle_at.remove(&seat.key()),
            };
        }
        if !at.is_some_and(|at| at <= now) {
            return false;
        }
        let refresh = seat.refresh;
        // A failed stop leaves the deadline past, so the next tick tries again.
        match self.world.stop(&seat.session_id).await {
            Ok(()) => {
                tracing::info!("seat {}: stopped its {} agent {}", label(&seat), if refresh { "refreshed" } else { "idle" }, seat.session_id);
                self.vacate(&mut seat, true).await;
                if refresh {
                    let (model, effort) = self.pair(&seat);
                    let line = format!("[seat] The seat restarted you on {model} at {effort} effort, as Ops asked. Carry on where you left off.");
                    self.store.enqueue(None, seat.account(), seat.channel(), "", "", &line, false, now).await;
                }
                true
            }
            Err(why) => {
                tracing::info!("seat {}: stopping its idle agent {} failed: {why}", label(&seat), seat.session_id);
                false
            }
        }
    }

    /// Tell the chat and Ops, once per agent, that it waits on a prompt nobody there can answer.
    async fn stuck(&self, seat: &Seat, prompt: &str) {
        let first = self.told_stuck.lock().unwrap().insert(seat.key(), seat.session_id.clone()).as_deref() != Some(seat.session_id.as_str());
        if first {
            self.tell(seat, &format!("The agent for this chat is stuck on a prompt it cannot answer here: \"{prompt}\". {RESET_HINT}")).await;
            self.notice(&format!("the agent of the seat {} ({}@{}) is stuck on a prompt: {prompt}.", label(seat), seat.session_id, seat.decl.node)).await;
        }
    }

    /// The agent went without the seat stopping it: free the seat, with a notice unless the
    /// session was only adopted.
    async fn lost(&self, seat: &mut Seat, how: &str, asleep: bool) {
        tracing::info!("seat {}: its agent {} {how}", label(seat), seat.session_id);
        if !seat.adopted {
            let next = if asleep { "resumes its conversation" } else { "starts a new one" };
            self.notice(&format!("the agent of the seat {} ({}@{}) {how}. The next message {next}.", label(seat), seat.session_id, seat.decl.node)).await;
        }
        self.vacate(seat, asleep).await;
    }

    /// The agent is gone: free the seat and keep its lines for the next agent.
    async fn vacate(&self, seat: &mut Seat, asleep: bool) {
        self.asking.lock().unwrap().remove(&seat.key());
        if !seat.session_id.is_empty() {
            seat.previous = seat.as_previous(asleep);
            self.unbind(seat).await;
        }
        seat.clear_agent();
        self.store.unbrief(seat.account(), seat.channel()).await;
        self.save(seat).await;
    }

    async fn react(&self, seat: &Seat, pending: &[Queued]) {
        if seat.is_room() {
            return;
        }
        if let Some(last) = pending.iter().rev().find(|q| !q.message_id.is_empty()) {
            self.world.up("react", json!({"account": seat.account(), "channel": seat.channel(), "message_id": last.message_id, "emoji": "👀"})).await;
        }
    }

    async fn failed_start(&self, mut seat: Seat, why: &str) {
        let now = self.world.now();
        self.stop_abandoned(&seat).await;
        self.unbind(&seat).await;
        self.store.unbrief(seat.account(), seat.channel()).await;
        seat.state = State::Empty;
        seat.session_id.clear();
        // A resume that did not come up is not tried again.
        seat.previous.asleep = false;
        let failure = seat.breaker.fail(now);
        self.save(&seat).await;
        let reset = format!("`channel patch kind=seat name={} action=reset` on {}", seat.name(), seat.decl.node);
        match failure {
            Failure::Tripped => {
                self.notice(&format!("the seat {} could not start an agent 4 times in an hour ({why}). It holds its messages for 6 hours, or until {reset}.", label(&seat))).await;
                self.tell(&seat, &format!("I could not start an agent for this chat 4 times in an hour ({why}). Your messages wait for 6 hours. {RESET_HINT}")).await;
            }
            Failure::First => {
                self.notice(&format!("the seat {} could not start an agent ({why}). It tries again on its own, or now with {reset}.", label(&seat))).await;
                self.tell(&seat, &format!("I could not start an agent for this chat ({why}). I will try again on my own. {RESET_HINT}")).await;
            }
            Failure::Again => {}
        }
    }

    /// Start the seat's agent with every waiting line in its brief, or resume the one asleep in
    /// it. A resumed agent gets the lines pushed once it is up, because `claude respawn` takes
    /// no prompt. Tony's own words never go in a brief: they follow it as his own turns.
    async fn cold_start(&self, mut seat: Seat, pending: &[Queued]) {
        let now = self.world.now();
        let settings = self.settings();
        let project = self.project(&seat);
        if self.world.scope_ready(&project, &seat.decl.scope).await == Some(false) {
            if seat.held != "scope" {
                seat.held = "scope".into();
                self.save(&seat).await;
                self.ask("blocked", &format!("The seat {} has no scope {}/{} on {}. Create it, then run `channel patch kind=seat name={} action=reset` there.", label(&seat), project, seat.decl.scope, seat.decl.node, seat.name())).await;
            }
            return;
        }
        if seat.state == State::Empty {
            self.react(&seat, pending).await;
        }
        let previous = (!seat.previous.session_id.is_empty()).then(|| seat.previous.clone());
        let briefed: Vec<&Queued> = pending.iter().filter(|q| !q.person).collect();
        let lines: Vec<String> = briefed.iter().map(|q| q.line.clone()).collect();
        let facts = brief::Facts {
            docs: &settings.docs,
            decl: &seat.decl,
            project: &project,
            previous: previous.as_ref().map(|p| (p.session_id.as_str(), p.node.as_str())),
            missed: seat.missed,
            has_brief: std::path::Path::new(&settings.docs).join(&seat.decl.brief).is_file(),
            houston: seat.houston(),
        };
        let (model, effort) = self.pair(&seat);
        let mut spec = json!({
            "project": project, "scope": seat.decl.scope, "name": seat.decl.name, "prompt": brief::brief(&facts, &lines),
            "trust": seat.decl.level, "model": model, "effort": effort, "remote_control": seat.remote_control,
            "pin": false, "brief": false,
        });
        // An agent the seat gave up on may still run: the new one takes its place.
        if let Some(p) = previous.as_ref().filter(|p| !p.adopted && !p.asleep && p.node == seat.decl.node) {
            spec["replaces"] = json!(p.session_id);
        }
        let resume = seat.asleep().then(|| seat.previous.session_id.clone());
        let ids: Vec<i64> = briefed.iter().map(|q| q.id).collect();
        seat.state = State::Starting;
        seat.deadline = now + UP_S;
        seat.session_id.clear();
        seat.rc_url.clear();
        if seat.held == "scope" {
            seat.held.clear();
        }
        self.save(&seat).await;
        let fresh = |spec: Value| {
            let ids = ids.clone();
            async move {
                self.store.brief_to(ids, "starting").await;
                self.world.start(spec).await
            }
        };
        let (started, briefed) = match resume {
            Some(session) => match self.world.resume(&session, &model, &effort, &brief::missed(seat.missed), seat.remote_control, &Self::rc_name(&seat)).await {
                Started::Refused(why) => {
                    // A refusal can mean the session still runs, so the fresh start replaces it.
                    tracing::info!("seat {}: resuming {session} refused, starting afresh: {why}", label(&seat));
                    spec["replaces"] = json!(session);
                    (fresh(spec).await, true)
                }
                started => (started, false),
            },
            None => (fresh(spec).await, true),
        };
        match started {
            Started::Session(session) => {
                seat.session_id = session.clone();
                seat.missed = 0;
                self.save(&seat).await;
                if briefed {
                    self.store.brief_to(ids, &session).await;
                }
                self.mounted(&seat, &session).await;
                // The session's `started` event can come before this start answers.
                self.wake();
            }
            Started::Refused(why) => {
                tracing::info!("seat {}: start refused: {why}", label(&seat));
                self.failed_start(seat, &why).await;
            }
        }
    }

    /// Push every waiting line to the seat's agent, in order, Tony's own through the harness's
    /// `send`. Err when the agent is lost, with why it refused the line unless its session is
    /// simply gone. A question open in a Houston seat's agent holds the lines, because a new agent
    /// would lose Tony's conversation: he sees the question, and every tick tries the lines again.
    async fn pump(&self, seat: &mut Seat, pending: &[Queued]) -> Result<(), Option<String>> {
        for q in pending {
            let started = self.world.now();
            let mut delay = Backoff::doubling(2.0, 30.0);
            loop {
                let typed = if q.person { self.world.say(&seat.session_id, &q.line).await } else { self.world.push(&seat.session_id, &q.line).await };
                match typed {
                    Outcome::Delivered => {
                        self.asking.lock().unwrap().remove(&seat.key());
                        let now = self.world.now();
                        self.store.delivered(q.id, now).await;
                        let latest = Latest { account: seat.account().into(), channel: seat.channel().into(), thread: q.thread_id.clone(), message_id: q.message_id.clone() };
                        self.set_line(&seat.session_id, latest, now).await;
                        break;
                    }
                    Outcome::Gone => return Err(None),
                    Outcome::Retry(why) => {
                        if let Some(question) = open_question(&why).filter(|_| seat.houston()) {
                            self.asking.lock().unwrap().insert(seat.key(), question.clone());
                            self.stuck(seat, &question).await;
                            return Ok(());
                        }
                        if self.world.now() - started >= PUSH_RETRY_S {
                            tracing::info!("seat {}: {} refused a line past the retry window: {why}", label(seat), seat.session_id);
                            return Err(Some(serde_json::from_str::<Value>(&why).ok().and_then(|v| v["reason"].as_str().map(str::to_string)).unwrap_or(why)));
                        }
                        self.world.sleep(delay.wait().as_secs_f64()).await;
                    }
                }
            }
        }
        Ok(())
    }

    /// Every seat once, and social told when the set of live sessions changed.
    pub async fn tick(self: &Arc<Self>) {
        let live = self.world.live().await;
        if let Some(l) = &live {
            let mut sessions: Vec<String> = l.keys().cloned().collect();
            sessions.sort();
            let changed = {
                let mut reported = self.reported_live.lock().unwrap();
                let changed = reported.as_ref() != Some(&sessions);
                if changed {
                    *reported = Some(sessions.clone());
                }
                changed
            };
            if changed {
                self.world.up("live", json!({"session_ids": sessions})).await;
            }
        }
        let keys: Vec<Key> = self.store.all().await.iter().map(Seat::key).collect();
        futures_util::future::join_all(keys.iter().map(|key| self.drive(key, live.as_ref()))).await;
    }

    /// One line for a hand-mounted chat's holder here.
    pub fn hand(&self, session: &str, line: &str) {
        self.world.hand(session, line);
    }

    /// Tell a seat's agent that a reply it was told is queued did not go out.
    pub async fn refused(&self, body: &Value, why: &str) {
        let field = |k: &str| body[k].as_str().unwrap_or("").to_string();
        let Some(seat) = self.store.get(&field("account"), &field("channel")).await.filter(Seat::has_live_session) else { return };
        let text: String = field("text").chars().take(80).collect();
        self.hand(&seat.session_id, &format!("[seats] your queued reply was refused and not sent: {why}. It began: {text:?}. Fix it and send it again."));
    }

    /// A session started or stopped here, or a clock changed: look at every seat now.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Seconds until the next moment a seat's own clock needs a look. A moment already past that
    /// `tick` did not clear is looked at again after `TICK_S`.
    async fn next_due(&self) -> Option<f64> {
        let now = self.world.now();
        let mut due: Option<f64> = None;
        for s in self.store.all().await {
            let at = match s.state {
                State::Starting => s.deadline,
                State::Empty => s.breaker.next_try.max(s.breaker.hold_until),
                State::Occupied if self.asking.lock().unwrap().contains_key(&s.key()) => now,
                State::Occupied => match self.idle_at.lock().unwrap().get(&s.key()) {
                    Some(at) => *at,
                    None => continue,
                },
            };
            due = Some(due.map_or(at, |d| d.min(at)));
        }
        due.map(|at| (at - now).max(TICK_S as f64))
    }

    pub async fn tick_forever(self: Arc<Self>) {
        loop {
            self.tick().await;
            let wait = self.next_due().await.map(std::time::Duration::from_secs_f64);
            tokio::select! {
                _ = self.wake.notified() => {}
                _ = async { match wait { Some(w) => tokio::time::sleep(w).await, None => std::future::pending().await } } => {}
            }
        }
    }

    /// A chat member's `!reset`: stop the agent, forget its conversation and its failures, and
    /// start a new agent on the lines still unanswered.
    async fn start_over(self: &Arc<Self>, key: Key) {
        {
            let lock = self.lock(&key);
            let _held = lock.lock().await;
            let Some(mut seat) = self.store.get(&key.0, &key.1).await else { return };
            if seat.adopted {
                self.tell(&seat, "This chat's agent is a session Tony runs by hand, so !reset leaves it alone. Ask Tony to restart it.").await;
                return;
            }
            self.stop_abandoned(&seat).await;
            if !seat.session_id.is_empty() {
                self.unbind(&seat).await;
            }
            seat.clear_agent();
            seat.previous = Default::default();
            seat.breaker = Default::default();
            if seat.held == "scope" {
                seat.held.clear();
            }
            self.store.unbrief(seat.account(), seat.channel()).await;
            self.save(&seat).await;
            self.told_stuck.lock().unwrap().remove(&key);
            let text = match self.store.pending(seat.account(), seat.channel()).await.is_empty() {
                true => "Cleared. Your next message starts a fresh conversation.",
                false => "Starting over with a fresh conversation. Your unanswered messages go to the new agent.",
            };
            self.tell(&seat, text).await;
        }
        self.spawn_drive(key);
    }

    pub async fn reset(self: &Arc<Self>, account: &str, channel: &str) -> Option<Seat> {
        let mut s = self.store.get(account, channel).await?;
        s.breaker = Default::default();
        if s.held == "scope" {
            s.held.clear();
        }
        self.save(&s).await;
        self.drive(&s.key(), None).await;
        self.store.get(account, channel).await
    }

    pub async fn admit(self: &Arc<Self>, account: &str, channel: &str) -> Option<Seat> {
        let mut s = self.store.get(account, channel).await?;
        s.held = "admitted".into();
        self.save(&s).await;
        self.drive(&s.key(), None).await;
        self.store.get(account, channel).await
    }

    /// Let the seat's occupant go: the seat is empty with its link, and the session runs on.
    /// Answers the seat and the session it let go, if any.
    pub async fn release(&self, key: &Key) -> Option<(Seat, String)> {
        let lock = self.lock(key);
        let _held = lock.lock().await;
        let mut seat = self.store.get(&key.0, &key.1).await?;
        let old = seat.session_id.clone();
        if !old.is_empty() {
            self.vacate(&mut seat, false).await;
        }
        Some((seat, old))
    }

    /// End the seat's occupant: the seat is empty with its link. `asleep` keeps its
    /// conversation for the next line, as the idle stop does. Answers the session it ended.
    pub async fn stop_agent(&self, key: &Key, asleep: bool) -> Result<Option<String>, String> {
        let lock = self.lock(key);
        let _held = lock.lock().await;
        let Some(mut seat) = self.store.get(&key.0, &key.1).await else { return Ok(None) };
        let old = seat.session_id.clone();
        if old.is_empty() {
            return Ok(None);
        }
        if asleep && seat.adopted {
            return Err(format!("its agent {old} is a session the seat adopted, which only its starter stops; `close release` lets it go"));
        }
        self.world.stop(&old).await?;
        self.vacate(&mut seat, asleep).await;
        Ok(Some(old))
    }

    /// Change the seat's own row under its lock.
    pub async fn update(&self, key: &Key, change: impl FnOnce(&mut Seat)) -> Option<Seat> {
        let lock = self.lock(key);
        let _held = lock.lock().await;
        let mut seat = self.store.get(&key.0, &key.1).await?;
        change(&mut seat);
        self.save(&seat).await;
        Some(seat)
    }

    /// Delete the seat, letting its occupant go first. Its waiting lines go with it.
    pub async fn remove(&self, key: &Key) -> Option<(Seat, String)> {
        let lock = self.lock(key);
        let _held = lock.lock().await;
        let mut seat = self.store.get(&key.0, &key.1).await?;
        let old = seat.session_id.clone();
        if !old.is_empty() {
            self.vacate(&mut seat, false).await;
        }
        self.store.delete(seat.account(), seat.channel()).await;
        Some((seat, old))
    }

    /// Make `session` the seat's agent, keeping its conversation.
    pub async fn adopt(&self, decl: &Decl, session: &str) -> Seat {
        let key = (decl.account.clone(), decl.channel_id.clone());
        let lock = self.lock(&key);
        let _held = lock.lock().await;
        let mut seat = self.upsert(decl).await;
        let now = self.world.now();
        if !seat.session_id.is_empty() && seat.session_id != session {
            seat.previous = seat.as_previous(false);
        }
        seat.state = State::Occupied;
        seat.session_id = session.into();
        seat.adopted = true;
        seat.refresh = false;
        seat.rc_url.clear();
        if seat.remote_control {
            sync_rc(&mut seat, self.world.live().await.as_ref());
        }
        self.save(&seat).await;
        if !seat.remote_control {
            if let Err(why) = self.world.remote_control(session, false, &Self::rc_name(&seat)).await {
                tracing::info!("seat {}: Remote Control off for {session} failed: {why}", label(&seat));
            }
        }
        self.store.deliver_briefed(seat.account(), seat.channel(), session, now).await;
        self.mounted(&seat, session).await;
        seat
    }

    /// Forget each seat social's roster lacks, with the lines that wait for it. A live agent
    /// keeps running, without the seat. A room seat is this node's own, so social never lists it.
    pub async fn keep(&self, roster: HashSet<&str>) {
        for s in self.store.all().await {
            if !s.is_room() && !roster.contains(s.id().as_str()) {
                let lock = self.lock(&s.key());
                let _held = lock.lock().await;
                tracing::info!("seat {}: social no longer declares it, forgotten", label(&s));
                self.store.delete(s.account(), s.channel()).await;
            }
        }
    }

    /// A hand mount let go of a declared seat: the seat is empty again.
    pub async fn released(&self, account: &str, channel: &str, session: &str) {
        if let Some(mut s) = self.store.get(account, channel).await {
            if s.session_id == session && s.state != State::Empty {
                s.previous = s.as_previous(false);
                s.clear_agent();
                self.save(&s).await;
            }
        }
    }

    /// With the seats unpaused, one notice line per seat chat that got messages while paused.
    pub async fn unpause_summary(&self) {
        if self.paused() {
            return;
        }
        let missed: Vec<Seat> = self.store.all().await.into_iter().filter(|s| s.missed > 0).collect();
        if missed.is_empty() {
            return;
        }
        let lines: Vec<String> = missed.iter().map(|s| format!("- {}: {} message{}", label(s), s.missed, if s.missed == 1 { "" } else { "s" })).collect();
        self.notice(&format!("the seats are on again. These chats got messages while they were paused, and nobody answered them:\n{}", lines.join("\n"))).await;
    }

    /// Set the seat's Remote Control switch, and switch its live session too. The row then holds
    /// what the session really is, and social hears the answer even when the row did not change.
    pub async fn set_remote_control(&self, account: &str, channel: &str, on: bool) -> Option<(Seat, Live)> {
        let key = (account.to_string(), channel.to_string());
        let lock = self.lock(&key);
        let _held = lock.lock().await;
        let mut seat = self.store.get(account, channel).await?;
        // The switch is what the seat's next start uses, whether or not a live session took it.
        seat.remote_control = on;
        seat.rc_url.clear();
        let live = if !seat.has_live_session() {
            Live::None
        } else {
            match self.world.remote_control(&seat.session_id, on, &Self::rc_name(&seat)).await {
                Ok(()) => {
                    sync_rc(&mut seat, self.world.live().await.as_ref());
                    Live::Applied
                }
                Err(why) => {
                    tracing::info!("seat {}: Remote Control {} for {} failed: {why}", label(&seat), if on { "on" } else { "off" }, seat.session_id);
                    Live::Failed(why)
                }
            }
        };
        self.store.save(&seat).await;
        self.report(&seat, Some(("rc_live", &live.as_text()))).await;
        Some((seat, live))
    }

    /// Pick the seat's model and effort. An agent the seat started restarts on them once it is
    /// between turns, through the idle stop and its resume. Social hears the answer.
    pub async fn set_refresh(&self, account: &str, channel: &str, model: &str, effort: &str) -> Option<Seat> {
        let key = (account.to_string(), channel.to_string());
        let lock = self.lock(&key);
        let _held = lock.lock().await;
        let mut seat = self.store.get(account, channel).await?;
        seat.pick_model = model.into();
        seat.pick_effort = effort.into();
        seat.refresh = !seat.adopted && seat.has_live_session();
        self.store.save(&seat).await;
        self.report(&seat, Some(("refresh_live", if seat.refresh { "pending" } else { "kept" }))).await;
        self.wake();
        Some(seat)
    }

    /// The brief a session that claims the seat reads: the seat's, with no lines.
    pub fn claim_brief(&self, seat: &Seat) -> String {
        let settings = self.settings();
        let project = self.project(seat);
        let facts = brief::Facts {
            docs: &settings.docs,
            decl: &seat.decl,
            project: &project,
            previous: None,
            missed: 0,
            has_brief: std::path::Path::new(&settings.docs).join(&seat.decl.brief).is_file(),
            houston: seat.houston(),
        };
        brief::brief(&facts, &[])
    }

    /// This node's sessions, or None when reflection cannot tell.
    pub async fn sessions(&self) -> Option<Vec<Value>> {
        self.world.sessions().await
    }

    /// Make `session` the seat's agent, keeping its conversation (DECISIONS § Seats, claim).
    /// Refused while another session holds the seat, unless `replace`. The session lets go of
    /// its other seats first, and the new occupant is recorded before the old one stops, so a
    /// crash leaves one agent.
    pub async fn claim(&self, key: &Key, session: &str, replace: bool) -> Result<Claimed, String> {
        let seat = self.store.get(&key.0, &key.1).await.ok_or_else(|| format!("no seat {}/{}", key.0, key.1))?;
        let occupant = (seat.state != State::Empty && !seat.session_id.is_empty() && seat.session_id != session).then(|| seat.session_id.clone());
        if let (Some(old), false) = (&occupant, replace) {
            let rows = self.world.sessions().await.unwrap_or_default();
            let since = rows.iter().find(|r| r["session_id"] == json!(old)).and_then(|r| r["started_at"].as_str()).unwrap_or("an unknown time").to_string();
            return Err(format!("seat {} is held by session {old} on {}, running since {since}; claim with `replace: true` to move it, which tells and stops that session", seat.name(), seat.decl.node));
        }
        let mut released = vec![];
        for other in self.store.of_session(session).await.into_iter().filter(|o| o.key() != *key) {
            self.release(&other.key()).await;
            released.push(other.name());
        }
        let seat = self.adopt(&seat.decl, session).await;
        let d = &seat.decl;
        let steps = [
            ("rename", self.world.rename(session, &d.name).await),
            ("trust_set", self.world.trust_set(session, &d.level).await),
            ("cd", self.world.cd(session, &self.project(&seat), &d.scope).await),
        ];
        for (step, why) in steps.iter().filter_map(|(s, r)| r.as_ref().err().map(|e| (s, e))) {
            tracing::info!("seat {}: {step} for the claiming {session} failed: {why}", label(&seat));
        }
        self.world.push(session, &self.claim_brief(&seat)).await;
        if let Some(old) = &occupant {
            let notice = format!("[seat {}] session {session} claimed this seat, so you no longer answer it. Stop answering its chat.", seat.name());
            self.world.push(old, &notice).await;
            if let Err(why) = self.world.stop(old).await {
                tracing::info!("seat {}: stopping the replaced {old} failed: {why}", label(&seat));
            }
        }
        self.wake();
        Ok(Claimed { released, stopped: occupant })
    }

    /// The pending lines of a seat.
    pub async fn queued(&self, account: &str, channel: &str) -> i64 {
        self.store.pending(account, channel).await.len() as i64
    }
}
