//! Events: the questions and products agents file with `basic`, the plans that wait and the open approvals, as one list
//! (docs/harness-chat/API.md § Events).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::conv::{self, Failure, Target};
use crate::fleet::Fleet;
use crate::http::App;
use crate::sessions::{RunState, Snapshot};

/// Closed questions, products and plans kept in the state folder.
pub const KEEP_CLOSED: usize = 500;
/// The list cuts `text` here; `GET /api/event/<id>` gives the rest.
const CUT: usize = 600;
const OPEN_PER_SESSION: usize = 30;
const TITLE_MAX: usize = 200;
const TEXT_MAX: usize = 20_000;
const OPTIONS_MAX: usize = 12;
const OPTION_MAX: usize = 200;
/// The node that runs `operations`, which keeps the approvals.
const APPROVER_NODE: &str = "alcor";
const APPROVALS_EVERY: Duration = Duration::from_secs(15);
const CALL_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Question,
    Product,
    Plan,
    Approval,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Open,
    Answered,
    Dismissed,
    Withdrawn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub kind: Kind,
    pub node: String,
    pub session: String,
    pub name: String,
    pub title: String,
    pub text: String,
    pub options: Vec<String>,
    pub path: Option<String>,
    pub frame: Option<String>,
    pub state: State,
    pub answer: Option<String>,
    pub at: i64,
    pub closed_at: Option<i64>,
    /// Set on a list's copy whose `text` was cut.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

/// What `ask` and `show` file.
pub struct New {
    pub kind: Kind,
    pub node: String,
    pub session: String,
    pub name: String,
    pub title: String,
    pub text: String,
    pub options: Vec<String>,
    pub path: Option<String>,
}

/// What `edit` changes.
#[derive(Default)]
pub struct Patch {
    pub title: Option<String>,
    pub text: Option<String>,
    pub options: Option<Vec<String>>,
    pub path: Option<String>,
}

struct Plan {
    harness_id: String,
    entry: Entry,
}

/// An entry that one answer is sending. A second answer for it is refused until this one ends.
pub struct Claim<'a> {
    events: &'a Events,
    id: String,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        lock(&self.events.sending).remove(&self.id);
    }
}

/// An open entry, and for a plan the id its harness knows it by.
pub struct Found {
    pub entry: Entry,
    pub harness_id: Option<String>,
}

pub struct Events {
    file: PathBuf,
    /// Questions, products and answered plans, oldest first.
    kept: Mutex<Vec<Entry>>,
    /// The plan of each waiting session, as its harness last gave it. None: the harness has no `plan`.
    plans: Mutex<HashMap<(String, String), Option<Plan>>>,
    approvals: Mutex<Vec<Entry>>,
    sending: Mutex<HashSet<String>>,
    approvals_stale: AtomicBool,
    /// Rung when the list may have changed.
    pub poke: Notify,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn short(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for p in parts {
        hash.update(p.as_bytes());
        hash.update([0]);
    }
    hex::encode(&hash.finalize()[..6])
}

fn cut_at(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

fn checked_options(options: &[String]) -> Result<Vec<String>, String> {
    let options: Vec<String> = options.iter().map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).collect();
    if options.len() > OPTIONS_MAX || options.iter().any(|o| o.chars().count() > OPTION_MAX) {
        return Err(format!("at most {OPTIONS_MAX} options of {OPTION_MAX} characters"));
    }
    Ok(options)
}

fn checked_title(title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > TITLE_MAX {
        return Err(format!("a title of 1 to {TITLE_MAX} characters"));
    }
    Ok(title.to_string())
}

fn checked_text(text: &str) -> Result<String, String> {
    if text.chars().count() > TEXT_MAX {
        return Err(format!("text of at most {TEXT_MAX} characters"));
    }
    Ok(text.to_string())
}

impl Events {
    /// Read the kept entries from `file`. A missing or unreadable file starts empty.
    pub fn open(file: PathBuf) -> Events {
        let kept = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Events { file, kept: Mutex::new(kept), plans: Mutex::default(), approvals: Mutex::default(), sending: Mutex::default(), approvals_stale: AtomicBool::new(false), poke: Notify::new() }
    }

    /// Write the file whole through a rename, after the oldest closed entries beyond the bound are dropped.
    fn persist(&self, kept: &mut Vec<Entry>) -> Result<(), String> {
        let extra = kept.iter().filter(|e| e.state != State::Open).count().saturating_sub(KEEP_CLOSED);
        if extra > 0 {
            let mut closed: Vec<(i64, &str)> = kept.iter().filter(|e| e.state != State::Open).map(|e| (e.closed_at.unwrap_or(0), e.id.as_str())).collect();
            closed.sort();
            let gone: HashSet<String> = closed.iter().take(extra).map(|(_, id)| id.to_string()).collect();
            kept.retain(|e| !gone.contains(&e.id));
        }
        let tmp = self.file.with_extension("tmp");
        let bytes = serde_json::to_vec(&*kept).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &self.file)).map_err(|e| format!("could not keep the entry: {e}"))?;
        self.poke.notify_one();
        Ok(())
    }

    pub fn add(&self, new: New) -> Result<Entry, String> {
        let entry = Entry {
            id: format!("e{}", hex::encode(rand::random::<[u8; 6]>())),
            kind: new.kind,
            node: new.node,
            session: new.session,
            name: new.name,
            title: checked_title(&new.title)?,
            text: checked_text(&new.text)?,
            options: checked_options(&new.options)?,
            path: new.path.filter(|p| !p.is_empty()),
            frame: None,
            state: State::Open,
            answer: None,
            at: now_ms(),
            closed_at: None,
            cut: false,
        };
        let mut kept = lock(&self.kept);
        if kept.iter().filter(|e| e.state == State::Open && (&e.node, &e.session) == (&entry.node, &entry.session)).count() >= OPEN_PER_SESSION {
            return Err(format!("{OPEN_PER_SESSION} entries of yours are open: withdraw some first"));
        }
        kept.push(entry.clone());
        self.persist(&mut kept)?;
        Ok(entry)
    }

    /// The open entry `id` that the session itself filed.
    fn own<'a>(kept: &'a mut [Entry], node: &str, session: &str, id: &str) -> Result<&'a mut Entry, String> {
        kept.iter_mut().find(|e| e.id == id && e.state == State::Open && e.node == node && e.session == session && matches!(e.kind, Kind::Question | Kind::Product)).ok_or_else(|| "none of your open entries has this id".to_string())
    }

    pub fn edit(&self, node: &str, session: &str, id: &str, patch: Patch) -> Result<Entry, String> {
        let mut kept = lock(&self.kept);
        let entry = Self::own(&mut kept, node, session, id)?;
        let mut next = entry.clone();
        if let Some(t) = &patch.title {
            next.title = checked_title(t)?;
        }
        if let Some(t) = &patch.text {
            next.text = checked_text(t)?;
        }
        if let Some(o) = &patch.options {
            next.options = checked_options(o)?;
        }
        if let Some(p) = patch.path {
            next.path = Some(p).filter(|p| !p.is_empty());
        }
        *entry = next.clone();
        self.persist(&mut kept)?;
        Ok(next)
    }

    pub fn withdraw(&self, node: &str, session: &str, id: &str) -> Result<Entry, String> {
        let mut kept = lock(&self.kept);
        let entry = Self::own(&mut kept, node, session, id)?;
        (entry.state, entry.closed_at) = (State::Withdrawn, Some(now_ms()));
        let closed = entry.clone();
        self.persist(&mut kept)?;
        Ok(closed)
    }

    pub fn mine(&self, node: &str, session: &str) -> Vec<Entry> {
        lock(&self.kept).iter().filter(|e| e.state == State::Open && e.node == node && e.session == session).cloned().collect()
    }

    /// Reserve `id` for one answer. None: another answer is on its way.
    pub fn claim(&self, id: &str) -> Option<Claim<'_>> {
        lock(&self.sending).insert(id.to_string()).then(|| Claim { events: self, id: id.to_string() })
    }

    pub fn find_open(&self, id: &str) -> Option<Found> {
        if let Some(e) = lock(&self.kept).iter().find(|e| e.id == id && e.state == State::Open) {
            return Some(Found { entry: e.clone(), harness_id: None });
        }
        if let Some(p) = lock(&self.plans).values().flatten().find(|p| p.entry.id == id) {
            let closed = lock(&self.kept).iter().any(|e| e.id == id);
            return (!closed).then(|| Found { entry: p.entry.clone(), harness_id: Some(p.harness_id.clone()) });
        }
        lock(&self.approvals).iter().find(|e| e.id == id).map(|e| Found { entry: e.clone(), harness_id: None })
    }

    /// Any entry by id, open or closed, for `GET /api/event/<id>`.
    pub fn find(&self, id: &str) -> Option<Entry> {
        let kept = lock(&self.kept).iter().find(|e| e.id == id).cloned();
        kept.or_else(|| self.find_open(id).map(|f| f.entry))
    }

    /// One entry whole, with its session's current name.
    pub fn get(&self, id: &str, sessions: &Snapshot) -> Option<Entry> {
        self.find(id).map(|e| Entry { text: e.text.clone(), cut: false, ..shown(e, sessions) })
    }

    /// Close an entry that was open. A plan, which the harness holds, joins the kept entries here.
    pub fn close(&self, mut entry: Entry, state: State, answer: &str) -> Result<Entry, String> {
        (entry.state, entry.closed_at, entry.answer) = (state, Some(now_ms()), Some(answer.to_string()));
        let mut kept = lock(&self.kept);
        match kept.iter_mut().find(|e| e.id == entry.id) {
            Some(slot) => *slot = entry.clone(),
            None => kept.push(entry.clone()),
        }
        self.persist(&mut kept)?;
        Ok(entry)
    }

    /// Every open entry, newest first, then the newest `closed` closed ones. Names come from the sessions.
    pub fn list(&self, sessions: &Snapshot, closed: usize) -> Vec<Entry> {
        let kept = lock(&self.kept).clone();
        let mut open: Vec<Entry> = kept.iter().filter(|e| e.state == State::Open).cloned().collect();
        let known: HashSet<&str> = kept.iter().map(|e| e.id.as_str()).collect();
        open.extend(lock(&self.plans).values().flatten().filter(|p| !known.contains(p.entry.id.as_str())).map(|p| p.entry.clone()));
        open.extend(lock(&self.approvals).iter().cloned());
        open.sort_by_key(|e| std::cmp::Reverse(e.at));
        let mut shut: Vec<Entry> = kept.into_iter().filter(|e| e.state != State::Open).collect();
        shut.sort_by_key(|e| std::cmp::Reverse(e.closed_at));
        shut.truncate(closed);
        open.into_iter().chain(shut).map(|e| shown(e, sessions)).collect()
    }

    /// Ask each waiting session for its plan, and forget the plans of sessions that stopped waiting. A failed call
    /// keeps the last plan.
    pub async fn refresh_plans(&self, fleet: &dyn Fleet, known: &[String], sessions: &Snapshot) {
        let waiting: Vec<_> = sessions.sessions.iter().filter(|s| s.state == RunState::Waiting).map(|s| (s.node.clone(), s.id.clone())).collect();
        let to_ask: Vec<_> = {
            let mut plans = lock(&self.plans);
            plans.retain(|k, _| waiting.contains(k));
            waiting.into_iter().filter(|k| !matches!(plans.get(k), Some(None))).collect()
        };
        let answers = join_all(to_ask.into_iter().map(|key| async move {
            let target = Target::new(known, &key.0, &key.1).ok()?;
            Some((conv::harness(fleet, &target, "plan", json!({}), CALL_TIMEOUT).await, key))
        }))
        .await;
        let mut plans = lock(&self.plans);
        for (answer, key) in answers.into_iter().flatten() {
            match answer {
                Ok(v) => match plan_of(&key.0, &key.1, v.get("plan")) {
                    Some(plan) => drop(plans.insert(key, Some(plan))),
                    None => drop(plans.remove(&key)),
                },
                Err(Failure::Unsupported) => drop(plans.insert(key, None)),
                Err(_) => {}
            }
        }
    }

    /// Ask alcor for the open approvals. A failed call keeps the last list.
    pub async fn refresh_approvals(&self, fleet: &dyn Fleet) {
        let Ok(answer) = fleet.call("operations", "open_requests", json!({}), APPROVER_NODE, CALL_TIMEOUT).await else { return };
        if let Some(rows) = answer.get("requests").and_then(Value::as_array) {
            *lock(&self.approvals) = rows.iter().filter_map(approval_of).collect();
        }
    }

    /// The browser says an approval was decided: ask alcor again at the next turn of the loop.
    pub fn approvals_changed(&self) {
        self.approvals_stale.store(true, Ordering::SeqCst);
        self.poke.notify_one();
    }
}

fn shown(mut e: Entry, sessions: &Snapshot) -> Entry {
    if let Some(s) = sessions.sessions.iter().find(|s| s.node == e.node && s.id == e.session) {
        e.name = s.name.clone();
    }
    if e.text.chars().count() > CUT {
        (e.text, e.cut) = (cut_at(&e.text, CUT), true);
    }
    e
}

fn plan_title(text: &str) -> String {
    let first = text.lines().map(|l| l.trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or("");
    if first.is_empty() { "Plan".into() } else { format!("Plan: {}", cut_at(first, 120)) }
}

fn plan_of(node: &str, session: &str, plan: Option<&Value>) -> Option<Plan> {
    let plan = plan.filter(|p| p.is_object())?;
    let harness_id = plan.get("id").and_then(Value::as_str).filter(|i| !i.is_empty())?.to_string();
    let text = plan.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
    let entry = Entry {
        id: format!("p{}", short(&[node, session, &harness_id])),
        kind: Kind::Plan,
        node: node.into(),
        session: session.into(),
        name: String::new(),
        title: plan_title(&text),
        text,
        options: vec![],
        path: plan.get("path").and_then(Value::as_str).filter(|p| !p.is_empty()).map(str::to_string),
        frame: None,
        state: State::Open,
        answer: None,
        at: plan.get("at").and_then(Value::as_i64).unwrap_or_else(now_ms),
        closed_at: None,
        cut: false,
    };
    Some(Plan { harness_id, entry })
}

fn approval_of(row: &Value) -> Option<Entry> {
    let text = |k: &str| row.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
    let reason = text("reason").unwrap_or_default();
    let kind = text("type").unwrap_or_else(|| "approval".into());
    let secs = |k: &str| row.get(k).and_then(Value::as_f64).map(|s| (s * 1000.0) as i64);
    Some(Entry {
        id: text("request_id")?,
        kind: Kind::Approval,
        node: text("session_node").or_else(|| text("node")).unwrap_or_default(),
        session: text("session_id").unwrap_or_default(),
        name: String::new(),
        title: format!("{kind}: {}", cut_at(reason.lines().next().unwrap_or(""), 100)),
        text: reason,
        options: vec![],
        path: None,
        frame: text("modal_url"),
        state: State::Open,
        answer: None,
        at: secs("asked_at").unwrap_or_else(now_ms),
        closed_at: None,
        cut: false,
    })
}

/// The `events` push: the open entries.
pub fn open_push(open: &[Entry]) -> Value {
    json!({"t": "events", "open": open})
}

/// Keep the open entries current for the connected browsers: on a change of sessions or of the store, and approvals every few seconds.
pub async fn keep(app: Arc<App>) {
    let mut sessions = app.live.sessions_watch();
    let mut browsers = app.live.browsers_watch();
    let mut approvals_at: Option<Instant> = None;
    loop {
        while *browsers.borrow_and_update() == 0 {
            approvals_at = None;
            if browsers.changed().await.is_err() {
                return;
            }
        }
        let snapshot = sessions.borrow_and_update().clone();
        let known = app.sessions.known_nodes();
        app.events.refresh_plans(app.fleet.as_ref(), &known, &snapshot).await;
        let stale = app.events.approvals_stale.swap(false, Ordering::SeqCst);
        if stale || approvals_at.is_none_or(|t| t.elapsed() >= APPROVALS_EVERY) {
            app.events.refresh_approvals(app.fleet.as_ref()).await;
            approvals_at = Some(Instant::now());
        }
        app.live.publish_events(open_push(&app.events.list(&snapshot, 0)));
        let next = APPROVALS_EVERY.saturating_sub(approvals_at.map_or(Duration::ZERO, |t| t.elapsed()));
        tokio::select! {
            _ = sessions.changed() => {}
            _ = app.events.poke.notified() => {}
            _ = tokio::time::sleep(next) => {}
            _ = browsers.changed() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::tests::Fake;
    use crate::fleet::CallError;
    use crate::sessions::Sessions;

    const CC: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";

    fn events() -> (Events, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Events::open(dir.path().join("events.json")), dir)
    }

    fn question(session: &str) -> New {
        New { kind: Kind::Question, node: "mizar".into(), session: session.into(), name: "n".into(), title: "Which?".into(), text: "t".into(), options: vec!["a".into(), "b".into()], path: None }
    }

    fn nothing() -> Snapshot {
        Snapshot { sessions: vec![], nodes: vec![] }
    }

    #[test]
    fn an_entry_closes_once_and_only_its_own_session_changes_it() {
        let (events, dir) = events();
        let e = events.add(question(CC)).unwrap();
        assert!(events.edit("mizar", "other", &e.id, Patch::default()).is_err());
        assert!(events.withdraw("elsewhere", CC, &e.id).is_err());
        let patch = Patch { title: Some("Which one?".into()), ..Patch::default() };
        assert_eq!(events.edit("mizar", CC, &e.id, patch).unwrap().title, "Which one?");
        assert_eq!(events.mine("mizar", CC).len(), 1);
        let found = events.find_open(&e.id).unwrap().entry;
        events.close(found, State::Answered, "a").unwrap();
        assert!(events.find_open(&e.id).is_none());
        assert!(events.withdraw("mizar", CC, &e.id).is_err(), "a closed entry stays closed");
        let again = Events::open(dir.path().join("events.json"));
        assert_eq!(again.find(&e.id).unwrap().answer.as_deref(), Some("a"));
    }

    #[test]
    fn two_answers_for_one_entry_do_not_both_go() {
        let (events, _dir) = events();
        let first = events.claim("e1").unwrap();
        assert!(events.claim("e1").is_none());
        drop(first);
        assert!(events.claim("e1").is_some());
    }

    #[test]
    fn the_history_keeps_the_newest_closed_and_every_open_entry() {
        let (events, _dir) = events();
        let open = events.add(question(CC)).unwrap();
        for _ in 0..KEEP_CLOSED + 3 {
            let e = events.add(question("cc11111111111111111111111111111111")).unwrap();
            events.withdraw("mizar", "cc11111111111111111111111111111111", &e.id).unwrap();
        }
        let all = events.list(&nothing(), 10_000);
        assert_eq!(all.iter().filter(|e| e.state == State::Open).count(), 1);
        assert_eq!(all.len(), KEEP_CLOSED + 1);
        assert!(all.iter().any(|e| e.id == open.id));
    }

    #[test]
    fn the_list_cuts_long_text_and_says_so() {
        let (events, _dir) = events();
        let mut new = question(CC);
        new.text = "x".repeat(2000);
        let e = events.add(new).unwrap();
        let listed = &events.list(&nothing(), 0)[0];
        assert!(listed.cut && listed.text.chars().count() <= CUT + 1);
        assert_eq!(events.find(&e.id).unwrap().text.len(), 2000);
    }

    #[tokio::test]
    async fn plans_and_approvals_join_the_list_and_a_plan_leaves_with_its_session() {
        let (events, _dir) = events();
        let fake = Fake::new(&[("mizar", true)]);
        let snap = Sessions::new(fake.clone(), None);
        fake.say("mizar", "list", json!({"ok": true, "sessions": [{"session_id": CC, "name": "worker", "state": "blocked"}]}));
        fake.say("mizar", "plan", json!({"ok": true, "plan": {"id": "pl1", "at": 5, "text": "# Build it\nsteps", "path": "/tmp/plan.md"}}));
        fake.say("alcor", "open_requests", json!({"ok": true, "requests": [
            {"request_id": "qabc", "type": "window", "node": "mizar", "reason": "open the gate", "session_id": CC, "session_node": "mizar", "asked_at": 7.0, "expires_at": 99.0, "modal_url": "https://auth.test/modal/approve/qabc"}]}));
        snap.refresh().await;
        let known = snap.known_nodes();
        events.refresh_plans(fake.as_ref(), &known, &snap.snapshot()).await;
        events.refresh_approvals(fake.as_ref()).await;
        let listed = events.list(&snap.snapshot(), 0);
        let kinds: Vec<(Kind, &str)> = listed.iter().map(|e| (e.kind, e.name.as_str())).collect();
        assert_eq!(kinds, [(Kind::Approval, "worker"), (Kind::Plan, "worker")]);
        assert_eq!(listed[1].title, "Plan: Build it");
        assert_eq!(listed[0].frame.as_deref(), Some("https://auth.test/modal/approve/qabc"));

        let found = events.find_open(&listed[1].id).unwrap();
        assert_eq!(found.harness_id.as_deref(), Some("pl1"));
        events.close(found.entry, State::Answered, "approved").unwrap();
        assert_eq!(events.list(&snap.snapshot(), 5).iter().filter(|e| e.kind == Kind::Plan).count(), 1, "answered once, not also open");
        fake.say("mizar", "plan", json!({"ok": true, "plan": {"id": "pl2", "at": 6, "text": "# Build less"}}));
        events.refresh_plans(fake.as_ref(), &known, &snap.snapshot()).await;
        assert!(events.list(&snap.snapshot(), 0).iter().any(|e| e.title == "Plan: Build less"), "the next plan of the same wait");

        fake.say("mizar", "list", json!({"ok": true, "sessions": [{"session_id": CC, "state": "working"}]}));
        snap.refresh().await;
        events.refresh_plans(fake.as_ref(), &known, &snap.snapshot()).await;
        assert!(lock(&events.plans).is_empty());
    }

    #[tokio::test]
    async fn a_harness_without_plan_is_asked_once_per_wait() {
        let (events, _dir) = events();
        let fake = Fake::new(&[("mizar", true)]);
        let sessions = Sessions::new(fake.clone(), None);
        fake.say("mizar", "list", json!({"ok": true, "sessions": [{"session_id": CC, "state": "blocked"}]}));
        fake.script("mizar", "plan", vec![Err(CallError::Unsupported)]);
        sessions.refresh().await;
        let known = sessions.known_nodes();
        for _ in 0..3 {
            events.refresh_plans(fake.as_ref(), &known, &sessions.snapshot()).await;
        }
        assert_eq!(fake.calls.lock().unwrap().iter().filter(|c| c.2 == "plan").count(), 1);
        assert!(events.list(&sessions.snapshot(), 0).is_empty());
    }
}
