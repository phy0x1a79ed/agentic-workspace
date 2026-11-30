//! The card store on alcor: one card per session, its event feed and the Ops notices
//! (fleet.md R106, queue.md R61).
//!
//! A card's key is the first session id of a /clear lineage, and `lineage` maps every later id
//! to it. The section is never written directly: `place` derives it from what the store knows
//! of the session (its roster state, an open request_human, a pending approval, whether it
//! ended), and only the store writes it (R66). Every change appends to `events`, and each
//! appended event is announced to the `on_event` hook once its transaction commits:
//! `vault_push` carries `board_changes` to the vault from that announcement.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde_json::{json, Map, Value};

pub const NEEDS_YOU: &str = "needs_you";
pub const WORKING: &str = "working";
pub const IDLE: &str = "idle";
pub const ENDED: &str = "ended";
pub const ASK_KINDS: [&str; 2] = ["blocked", "review"];
pub const APPROVAL_OUTCOMES: [&str; 4] = ["approved", "denied", "expired", "cancelled"];
pub const PLAN_CHARS: usize = 20_000;
pub const TODO_ITEMS: usize = 200;
pub const REASON_CHARS: usize = 20_000;
pub const CHANGES_MAX: i64 = 500;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS cards (
    card_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    node TEXT,
    name TEXT,
    section TEXT NOT NULL,
    status TEXT,
    state TEXT,
    needs TEXT,
    ask_kind TEXT,
    ask_reason TEXT,
    approval INTEGER NOT NULL DEFAULT 0,
    plan TEXT,
    todos TEXT,
    rc_url TEXT,
    project TEXT,
    scope TEXT,
    private INTEGER NOT NULL DEFAULT 0,
    source_note TEXT,
    created REAL NOT NULL,
    updated REAL NOT NULL,
    ended_at REAL
);
CREATE INDEX IF NOT EXISTS cards_live ON cards(node, ended_at);
CREATE TABLE IF NOT EXISTS lineage (
    session_id TEXT PRIMARY KEY,
    card_id TEXT NOT NULL REFERENCES cards(card_id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    card_id TEXT NOT NULL,
    ts REAL NOT NULL,
    kind TEXT NOT NULL,
    data TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS applied_ops (
    op_id TEXT PRIMARY KEY,
    result TEXT NOT NULL,
    ts REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS ops_notes (
    kind TEXT NOT NULL,
    node TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    ts REAL NOT NULL,
    PRIMARY KEY (kind, node)
);
";

#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("{0}")]
    Refused(String),
    #[error("sqlite: {0}")]
    Db(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, QueueError>;

fn refuse<T>(msg: impl Into<String>) -> Result<T> {
    Err(QueueError::Refused(msg.into()))
}

/// One appended event.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardEvent {
    pub card_id: String,
    pub seq: i64,
    pub ts: f64,
}

pub type EventHook = Arc<dyn Fn(&BoardEvent) + Send + Sync>;
pub type NoticeHook = Arc<dyn Fn() + Send + Sync>;
/// A card's approvals as `board_changes` carries them, read from the approver's own store.
pub type ApprovalsOf = Arc<dyn Fn(&str) -> Vec<Value> + Send + Sync>;
pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

/// A live session as telemetry lists it.
#[derive(Debug, Clone, Default)]
pub struct LiveSession {
    pub session_id: String,
    pub name: Option<String>,
    pub link: Option<String>,
    pub project: Option<String>,
    pub scope: Option<String>,
    /// `working`, `blocked` or `done`, from the session's own record.
    pub state: Option<String>,
    pub needs: Option<String>,
    pub private: bool,
}

/// The sessions telemetry lists, per node it lists.
pub type Roster = HashMap<String, Vec<LiveSession>>;

/// One card, as its row holds it.
#[derive(Debug, Clone, PartialEq)]
struct Card {
    card_id: String,
    session_id: String,
    node: Option<String>,
    name: Option<String>,
    section: String,
    status: Option<String>,
    state: Option<String>,
    needs: Option<String>,
    ask_kind: Option<String>,
    ask_reason: Option<String>,
    approval: bool,
    plan: Option<String>,
    todos: Option<String>,
    rc_url: Option<String>,
    project: Option<String>,
    scope: Option<String>,
    private: bool,
    source_note: Option<String>,
    created: f64,
    updated: f64,
    ended_at: Option<f64>,
}

const CARD_COLS: &str = "card_id, session_id, node, name, section, status, state, needs, ask_kind, ask_reason, approval, plan, todos, \
rc_url, project, scope, private, source_note, created, updated, ended_at";

fn card_row(r: &Row) -> rusqlite::Result<Card> {
    Ok(Card {
        card_id: r.get(0)?,
        session_id: r.get(1)?,
        node: r.get(2)?,
        name: r.get(3)?,
        section: r.get(4)?,
        status: r.get(5)?,
        state: r.get(6)?,
        needs: r.get(7)?,
        ask_kind: r.get(8)?,
        ask_reason: r.get(9)?,
        approval: r.get::<_, i64>(10)? != 0,
        plan: r.get(11)?,
        todos: r.get(12)?,
        rc_url: r.get(13)?,
        project: r.get(14)?,
        scope: r.get(15)?,
        private: r.get::<_, i64>(16)? != 0,
        source_note: r.get(17)?,
        created: r.get(18)?,
        updated: r.get(19)?,
        ended_at: r.get(20)?,
    })
}

impl Card {
    fn new(session_id: &str, node: Option<&str>, now: f64) -> Card {
        Card {
            card_id: session_id.into(),
            session_id: session_id.into(),
            node: node.map(str::to_string),
            name: None,
            section: IDLE.into(),
            status: None,
            state: None,
            needs: None,
            ask_kind: None,
            ask_reason: None,
            approval: false,
            plan: None,
            todos: None,
            rc_url: None,
            project: None,
            scope: None,
            private: false,
            source_note: None,
            created: now,
            updated: now,
            ended_at: None,
        }
    }

    /// The section and status the card's facts put it in.
    fn place(&self) -> (&'static str, Option<String>) {
        if self.ended_at.is_some() {
            (ENDED, None)
        } else if self.approval {
            (NEEDS_YOU, Some("approval".into()))
        } else if let Some(k) = &self.ask_kind {
            (NEEDS_YOU, Some(k.clone()))
        } else {
            match self.state.as_deref() {
                Some("blocked") => (NEEDS_YOU, Some("blocked".into())),
                Some("working") => (WORKING, None),
                _ => (IDLE, None),
            }
        }
    }

    /// The session's live state. A move into `working` means Tony answered, so an open ask closes.
    fn set_state(&mut self, state: Option<String>, needs: Option<String>) {
        if state != self.state && state.as_deref() == Some("working") {
            self.ask_kind = None;
            self.ask_reason = None;
        }
        self.state = state;
        self.needs = needs;
    }

    /// What the board shows as the reason a card waits.
    fn reason(&self) -> Option<&str> {
        match self.status.as_deref() {
            Some("blocked") if self.ask_kind.is_none() => self.needs.as_deref(),
            Some("approval") | None => None,
            _ => self.ask_reason.as_deref(),
        }
    }

    fn title(&self) -> String {
        self.name.clone().filter(|n| !n.is_empty()).or_else(|| self.plan.as_deref().and_then(heading)).unwrap_or_default()
    }
}

/// The first Markdown heading of a plan.
pub fn heading(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let rest = l.trim_end().strip_prefix('#')?.trim_start_matches('#');
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let h = rest.trim().trim_end_matches('#').trim_end();
        (!h.is_empty()).then(|| h.to_string())
    })
}

pub struct Store {
    path: PathBuf,
    db: Mutex<Connection>,
    clock: Clock,
    on_event: Mutex<Option<EventHook>>,
    on_notice: Mutex<Option<NoticeHook>>,
    approvals: Mutex<Option<ApprovalsOf>>,
}

struct Tx<'a> {
    tx: Transaction<'a>,
    now: f64,
    events: Vec<BoardEvent>,
}

impl Tx<'_> {
    fn event(&mut self, card_id: &str, kind: &str, data: Value) -> Result<()> {
        self.tx.execute("INSERT INTO events(card_id, ts, kind, data) VALUES (?,?,?,?)", params![card_id, self.now, kind, data.to_string()])?;
        self.events.push(BoardEvent { card_id: card_id.into(), seq: self.tx.last_insert_rowid(), ts: self.now });
        Ok(())
    }

    fn card_of(&self, session_id: &str) -> Result<Option<Card>> {
        card_of(&self.tx, session_id)
    }

    /// The card of `session_id`, opened now when the session has none.
    fn ensure(&mut self, session_id: &str, node: Option<&str>) -> Result<Card> {
        if session_id.is_empty() {
            return refuse("no session");
        }
        if let Some(c) = self.card_of(session_id)? {
            return Ok(c);
        }
        let card = Card::new(session_id, node, self.now);
        self.insert(&card)?;
        self.tx.execute("INSERT INTO lineage(session_id, card_id) VALUES (?,?)", params![session_id, card.card_id])?;
        self.event(&card.card_id, "open", json!({"session_id": session_id}))?;
        Ok(card)
    }

    fn insert(&self, c: &Card) -> Result<()> {
        self.tx.execute(
            &format!("INSERT INTO cards({CARD_COLS}) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"),
            params![c.card_id, c.session_id, c.node, c.name, c.section, c.status, c.state, c.needs, c.ask_kind, c.ask_reason,
                    c.approval as i64, c.plan, c.todos, c.rc_url, c.project, c.scope, c.private as i64, c.source_note,
                    c.created, c.updated, c.ended_at],
        )?;
        Ok(())
    }

    /// Write `card` back when it differs from `before`, placed by its facts, with one event.
    fn save(&mut self, before: &Card, mut card: Card, why: &str, data: Value) -> Result<Card> {
        let (section, status) = card.place();
        card.section = section.into();
        card.status = status;
        if card == *before && data.is_null() {
            return Ok(card);
        }
        card.updated = self.now;
        self.tx.execute(
            "UPDATE cards SET session_id=?, node=?, name=?, section=?, status=?, state=?, needs=?, ask_kind=?, ask_reason=?, approval=?, \
             plan=?, todos=?, rc_url=?, project=?, scope=?, private=?, source_note=?, updated=?, ended_at=? WHERE card_id=?",
            params![card.session_id, card.node, card.name, card.section, card.status, card.state, card.needs, card.ask_kind,
                    card.ask_reason, card.approval as i64, card.plan, card.todos, card.rc_url, card.project, card.scope,
                    card.private as i64, card.source_note, card.updated, card.ended_at, card.card_id],
        )?;
        let mut d = json!({"section": card.section, "status": card.status});
        if let (Some(m), Value::Object(extra)) = (d.as_object_mut(), data) {
            m.extend(extra);
        }
        self.event(&card.card_id, why, d)?;
        Ok(card)
    }
}

fn card_of(db: &Connection, session_id: &str) -> Result<Option<Card>> {
    Ok(db
        .query_row(&format!("SELECT {CARD_COLS} FROM cards WHERE card_id=(SELECT card_id FROM lineage WHERE session_id=?)"), [session_id], card_row)
        .optional()?)
}

fn card_by_id(db: &Connection, card_id: &str) -> Result<Option<Card>> {
    Ok(db.query_row(&format!("SELECT {CARD_COLS} FROM cards WHERE card_id=?"), [card_id], card_row).optional()?)
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

impl Store {
    /// Open the store at `path`. A missing file is refused unless `create` is set: alcor's
    /// queue is the source of truth, and a fresh empty one would hide every card.
    pub fn open(path: impl AsRef<Path>, create: bool) -> anyhow::Result<Store> {
        Store::open_with_clock(path, create, Arc::new(crate::now))
    }

    pub fn open_with_clock(path: impl AsRef<Path>, create: bool, clock: Clock) -> anyhow::Result<Store> {
        let path = path.as_ref().to_path_buf();
        if !path.exists() {
            if !create {
                anyhow::bail!("{} is missing: refusing to start with an empty queue (set AWM_OPERATIONS_INIT=1 to create one)", path.display());
            }
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
        }
        let mut db = Connection::open(&path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        db.pragma_update(None, "busy_timeout", 5000)?;
        db.execute_batch(SCHEMA)?;
        migrate(&mut db, clock())?;
        Ok(Store { path, db: Mutex::new(db), clock, on_event: Mutex::new(None), on_notice: Mutex::new(None), approvals: Mutex::new(None) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn set_on_event(&self, hook: EventHook) {
        *self.on_event.lock().expect("hook lock") = Some(hook);
    }

    pub fn set_on_notice(&self, hook: NoticeHook) {
        *self.on_notice.lock().expect("hook lock") = Some(hook);
    }

    pub fn set_approvals(&self, f: ApprovalsOf) {
        *self.approvals.lock().expect("approvals lock") = Some(f);
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run `f` in one IMMEDIATE transaction, replaying a relay write's first answer for a
    /// seen `op_id` (fleet.md R106 item 6), and announce its events after the commit.
    fn write(&self, op_id: Option<&str>, f: impl FnOnce(&mut Tx) -> Result<Value>) -> Result<Value> {
        let mut db = self.conn();
        let op = op_id.filter(|s| !s.is_empty());
        if let Some(op) = op {
            let seen: Option<String> = db.query_row("SELECT result FROM applied_ops WHERE op_id=?", [op], |r| r.get(0)).optional()?;
            if let Some(s) = seen {
                return Ok(serde_json::from_str(&s).unwrap_or(Value::Null));
            }
        }
        let now = (self.clock)();
        let (out, events) = {
            let mut tx = Tx { tx: db.transaction_with_behavior(TransactionBehavior::Immediate)?, now, events: vec![] };
            let out = f(&mut tx)?;
            if let Some(op) = op {
                tx.tx.execute("INSERT INTO applied_ops VALUES (?,?,?)", params![op, out.to_string(), now])?;
            }
            let Tx { tx, events, .. } = tx;
            tx.commit()?;
            (out, events)
        };
        drop(db);
        let hook = self.on_event.lock().expect("hook lock").clone();
        if let Some(h) = hook {
            events.iter().for_each(|e| h(e));
        }
        Ok(out)
    }

    // -- a session's own writes (sessions.md R57) ---------------------------------------

    /// request_human: the session's card waits in Needs you until the session works again.
    pub fn card_ask(&self, session_id: &str, node: Option<&str>, kind: &str, reason: &str, op_id: Option<&str>) -> Result<Value> {
        if !ASK_KINDS.contains(&kind) {
            return refuse(format!("kind must be one of {ASK_KINDS:?}, not {kind:?}"));
        }
        self.write(op_id, |tx| {
            let before = tx.ensure(session_id, node)?;
            let mut card = before.clone();
            card.ask_kind = Some(kind.into());
            card.ask_reason = Some(clip(reason, REASON_CHARS));
            let card = tx.save(&before, card, "ask", json!({"session_id": session_id}))?;
            Ok(json!({"card_id": card.card_id, "section": card.section, "status": card.status}))
        })
    }

    /// A session's plan or todo list. Neither moves the card.
    pub fn card_detail(&self, session_id: &str, node: Option<&str>, plan: Option<&str>, todos: Option<&[Value]>, op_id: Option<&str>) -> Result<Value> {
        self.write(op_id, |tx| {
            let before = tx.ensure(session_id, node)?;
            let mut card = before.clone();
            if let Some(p) = plan {
                card.plan = Some(clip(p, PLAN_CHARS));
            }
            if let Some(items) = todos {
                card.todos = Some(Value::Array(items.iter().take(TODO_ITEMS).filter_map(Value::as_object).map(todo).collect()).to_string());
            }
            let card = tx.save(&before, card, "detail", Value::Null)?;
            Ok(json!({"card_id": card.card_id}))
        })
    }

    /// A /clear gave the session `session_id` in place of `parent`: the card follows the new id.
    /// A card the new id got before this call folds back into the parent's.
    pub fn card_clear(&self, session_id: &str, parent: &str, node: Option<&str>, op_id: Option<&str>) -> Result<Value> {
        self.write(op_id, |tx| {
            let before = tx.ensure(parent, node)?;
            if let Some(own) = tx.card_of(session_id)?.filter(|c| c.card_id != before.card_id) {
                tx.tx.execute("DELETE FROM cards WHERE card_id=?", [&own.card_id])?;
                tx.event(&own.card_id, "folded", json!({"into": before.card_id}))?;
            }
            tx.tx.execute("INSERT OR REPLACE INTO lineage(session_id, card_id) VALUES (?,?)", params![session_id, before.card_id])?;
            let mut card = before.clone();
            card.session_id = session_id.into();
            card.ended_at = None;
            let card = tx.save(&before, card, "clear", json!({"session_id": session_id, "parent": parent}))?;
            Ok(json!({"card_id": card.card_id}))
        })
    }

    /// The note a vault `agent` order started the session from.
    pub fn card_note(&self, session_id: &str, node: Option<&str>, note_id: &str) -> Result<Value> {
        self.write(None, |tx| {
            let before = tx.ensure(session_id, node)?;
            let mut card = before.clone();
            card.source_note = Some(note_id.into());
            let card = tx.save(&before, card, "note", Value::Null)?;
            Ok(json!({"card_id": card.card_id}))
        })
    }

    /// One card by its id or by any session id of its lineage.
    pub fn card_get(&self, id: &str) -> Result<Value> {
        let db = self.conn();
        let card = match card_by_id(&db, id)? {
            Some(c) => c,
            None => card_of(&db, id)?.ok_or_else(|| QueueError::Refused(format!("no card {id:?}")))?,
        };
        Ok(card_json(&card))
    }

    pub fn max_event_id(&self) -> Result<i64> {
        Ok(self.conn().query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |r| r.get(0))?)
    }

    // -- approvals (fleet.md R97 item 1: a request belongs to its session's card) -------

    /// Put the requester's card in Needs you for one new request. A request with no session has no card.
    pub fn approval_attach(&self, session_id: Option<&str>, request_id: &str) -> Result<Option<String>> {
        let Some(sid) = session_id.filter(|s| !s.is_empty()) else { return Ok(None) };
        let out = self.write(None, |tx| {
            let before = tx.ensure(sid, None)?;
            let mut card = before.clone();
            card.approval = true;
            let card = tx.save(&before, card, "approval", json!({"request_id": request_id, "state": "pending"}))?;
            Ok(json!(card.card_id))
        })?;
        Ok(out.as_str().map(str::to_string))
    }

    /// One decision on a request. The card leaves Needs you once no other request of its waits.
    pub fn approval_resolve(&self, card_id: &str, request_id: &str, outcome: &str, others_pending: bool) -> Result<Value> {
        if !APPROVAL_OUTCOMES.contains(&outcome) {
            return refuse(format!("outcome must be one of {APPROVAL_OUTCOMES:?}"));
        }
        let state = if outcome == "denied" { "rejected" } else { outcome };
        self.write(None, |tx| {
            let Some(before) = card_by_id(&tx.tx, card_id)? else { return Ok(Value::Null) };
            let mut card = before.clone();
            card.approval = others_pending;
            let card = tx.save(&before, card, "approval", json!({"request_id": request_id, "state": state, "outcome": outcome}))?;
            Ok(json!({"card_id": card.card_id, "status": outcome}))
        })
    }

    // -- the roster ----------------------------------------------------------------------

    /// Fold telemetry's roster into the cards. Each session it lists has a card, with the
    /// roster's name, link, place and privacy, and its state. On each node it lists, a card whose
    /// session it no longer lists ends. Nodes the roster does not list are left alone.
    pub fn reconcile(&self, roster: &Roster) -> Result<Value> {
        self.write(None, |tx| {
            let mut changed = 0;
            for (node, live) in roster {
                let mut listed = HashSet::new();
                for l in live {
                    let before = tx.ensure(&l.session_id, Some(node))?;
                    if before.session_id != l.session_id {
                        // The id before a /clear, still listed for a moment.
                        continue;
                    }
                    listed.insert(before.card_id.clone());
                    let mut card = before.clone();
                    card.node = Some(node.clone());
                    card.name = l.name.clone().or(card.name);
                    card.rc_url = l.link.clone();
                    card.project = l.project.clone();
                    card.scope = l.scope.clone();
                    card.private = l.private;
                    card.ended_at = None;
                    card.set_state(l.state.clone(), l.needs.clone());
                    if tx.save(&before, card, "roster", Value::Null)? != before {
                        changed += 1;
                    }
                }
                let open: Vec<Card> = {
                    let mut st = tx.tx.prepare(&format!("SELECT {CARD_COLS} FROM cards WHERE node=? AND ended_at IS NULL"))?;
                    let rows = st.query_map([node], card_row)?.collect::<rusqlite::Result<_>>()?;
                    rows
                };
                for before in open.into_iter().filter(|c| !listed.contains(&c.card_id)) {
                    let mut card = before.clone();
                    card.ended_at = Some(tx.now);
                    tx.save(&before, card, "ended", Value::Null)?;
                    changed += 1;
                }
            }
            Ok(json!({"changed": changed}))
        })
    }

    // -- the board feed for trilium (CONTRACT.md b11adebc items 2 to 5) -----------------

    /// The cards that changed after event `after`, at most `limit` events at a time. A card that
    /// folded into another answers `deleted`.
    pub fn board_changes(&self, after: i64, limit: Option<i64>) -> Result<Value> {
        let limit = limit.unwrap_or(CHANGES_MAX).clamp(1, CHANGES_MAX);
        let approvals = self.approvals.lock().expect("approvals lock").clone();
        let db = self.conn();
        let mut st = db.prepare("SELECT id, card_id FROM events WHERE id>? ORDER BY id LIMIT ?")?;
        let rows: Vec<(i64, String)> = st.query_map(params![after, limit + 1], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let more = rows.len() as i64 > limit;
        let page = &rows[..rows.len().min(limit as usize)];
        let mark = page.last().map(|(id, _)| *id).unwrap_or(after);
        let mut seen = HashSet::new();
        let mut cards = vec![];
        for (_, id) in page {
            if !seen.insert(id.clone()) {
                continue;
            }
            cards.push(match card_by_id(&db, id)? {
                Some(c) => {
                    let mut j = card_json(&c);
                    j["approvals"] = json!(approvals.as_ref().map(|f| f(id)).unwrap_or_default());
                    j
                }
                None => json!({"card_id": id, "deleted": true}),
            });
        }
        Ok(json!({"cards": cards, "mark": mark, "more": more}))
    }

    /// The Ops notices, for the vault's Ops book.
    pub fn ops_list(&self) -> Result<Value> {
        let db = self.conn();
        let mut st = db.prepare("SELECT kind, node, title, body, ts FROM ops_notes ORDER BY kind, node")?;
        let notes: Vec<Value> = st
            .query_map([], |r| {
                Ok(json!({"kind": r.get::<_, String>(0)?, "node": r.get::<_, String>(1)?, "title": r.get::<_, String>(2)?,
                          "body": r.get::<_, String>(3)?, "ts": r.get::<_, f64>(4)?}))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(json!({"notes": notes}))
    }

    /// One service's notice, one per kind and node.
    pub fn ops_post(&self, kind: &str, node: &str, title: &str, body: &str, op_id: Option<&str>) -> Result<Value> {
        let out = self.write(op_id, |tx| {
            tx.tx.execute(
                "INSERT INTO ops_notes(kind, node, title, body, ts) VALUES (?,?,?,?,?) ON CONFLICT(kind, node) DO UPDATE SET \
                 title=excluded.title, body=excluded.body, ts=excluded.ts",
                params![kind, node, title, body, tx.now],
            )?;
            Ok(json!({"ok": true}))
        })?;
        let hook = self.on_notice.lock().expect("hook lock").clone();
        if let Some(h) = hook {
            h();
        }
        Ok(out)
    }
}

fn todo(i: &Map<String, Value>) -> Value {
    let f = |k: &str| match i.get(k) {
        None | Some(Value::Null) | Some(Value::Bool(false)) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => crate::api::py_str(v),
    };
    json!({"id": f("id"), "subject": f("subject"), "status": f("status")})
}

/// A card as `card_get` and `board_changes` carry it (CONTRACT.md item 4).
fn card_json(c: &Card) -> Value {
    json!({
        "card_id": c.card_id, "session_id": c.session_id, "node": c.node, "title": c.title(), "name": c.name,
        "section": c.section, "status": c.status, "reason": c.reason(), "state": c.state, "plan": c.plan,
        "todos": c.todos.as_deref().and_then(|t| serde_json::from_str::<Value>(t).ok()),
        "rc_url": c.rc_url, "project": c.project, "scope": c.scope, "private": c.private, "source_note": c.source_note,
        "created": c.created, "updated": c.updated, "ended_at": c.ended_at,
    })
}

fn table_exists(db: &Connection, table: &str) -> rusqlite::Result<bool> {
    db.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", [table], |_| Ok(())).optional().map(|r| r.is_some())
}

/// The task store's last shape becomes session cards, once. Each open task gives a card to each
/// of its live sessions, or to its last session when none is live. The old feed is dropped and
/// every card is announced again, so the vault redraws the board from scratch.
fn migrate(db: &mut Connection, now: f64) -> rusqlite::Result<()> {
    if !table_exists(db, "tasks")? {
        return Ok(());
    }
    let tx = db.transaction()?;
    type Old = (String, String, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, f64, Option<f64>, bool, String, Option<String>, Option<String>, f64);
    let rows: Vec<Old> = {
        let mut st = tx.prepare(
            "SELECT s.task_id, s.session_id, s.node, s.name, s.rc_url, s.project, s.scope, s.started, s.ended, s.active, t.title, t.meta, \
             t.source_note, t.updated FROM sessions s JOIN tasks t ON t.task_id=s.task_id \
             WHERE t.section<>'history' AND t.folded_into IS NULL ORDER BY s.task_id, s.active DESC, s.started DESC",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?,
                    r.get::<_, i64>(9)? != 0, r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    tx.execute("DELETE FROM events", [])?;
    if tx.prepare("SELECT task_id FROM events LIMIT 0").is_ok() {
        tx.execute("ALTER TABLE events RENAME COLUMN task_id TO card_id", [])?;
    }
    let mut kept_task: Option<(String, bool)> = None;
    for (task, sid, node, name, rc_url, project, scope, started, ended, active, title, meta, source_note, updated) in rows {
        let first = kept_task.as_ref().is_none_or(|(t, _)| *t != task);
        if !first && !(active && kept_task.as_ref().is_some_and(|(_, a)| *a)) {
            continue;
        }
        if first {
            kept_task = Some((task, active));
        }
        let meta: Value = meta.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null);
        let mut c = Card::new(&sid, node.as_deref(), started);
        c.name = name.or(Some(title));
        c.plan = meta["plan"].as_str().map(str::to_string);
        c.todos = meta.get("todos").filter(|t| t.is_array()).map(Value::to_string);
        c.rc_url = rc_url;
        c.project = project;
        c.scope = scope;
        c.source_note = source_note;
        c.updated = updated;
        c.ended_at = (!active).then(|| ended.unwrap_or(updated));
        let (section, status) = c.place();
        c.section = section.into();
        c.status = status;
        tx.execute(
            &format!("INSERT OR IGNORE INTO cards({CARD_COLS}) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"),
            params![c.card_id, c.session_id, c.node, c.name, c.section, c.status, c.state, c.needs, c.ask_kind, c.ask_reason,
                    c.approval as i64, c.plan, c.todos, c.rc_url, c.project, c.scope, c.private as i64, c.source_note,
                    c.created, c.updated, c.ended_at],
        )?;
        tx.execute("INSERT OR IGNORE INTO lineage(session_id, card_id) VALUES (?,?)", params![sid, sid])?;
        tx.execute("INSERT INTO events(card_id, ts, kind, data) VALUES (?,?,'import','{}')", params![sid, now])?;
    }
    tx.execute_batch("DROP TABLE IF EXISTS messages; DROP TABLE sessions; DROP TABLE tasks; DROP TABLE IF EXISTS kv;")?;
    tx.commit()
}
