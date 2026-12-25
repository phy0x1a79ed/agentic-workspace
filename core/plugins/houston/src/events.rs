//! Events: the questions, reports and reviews agents file with `basic`, each session's plan and the open approvals, as one list
//! (docs/harness-chat/API.md § Events).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::comments;
use crate::conv::{self, Failure, Target};
use crate::fixes;
use crate::fleet::Fleet;
use crate::http::App;
use crate::sessions::Snapshot;
use crate::util::{cut, lock, now_ms, save};

/// Closed entries kept in the state folder.
pub const KEEP_CLOSED: usize = 500;
/// The list cuts `text` here; `GET /api/event/<id>` gives the rest.
const CUT: usize = 600;
const OPEN_PER_SESSION: usize = 30;
const TITLE_MAX: usize = 200;
const TEXT_MAX: usize = 20_000;
const OPTIONS_MAX: usize = 12;
const OPTION_MAX: usize = 200;
/// The node that runs `operations`, which keeps the approvals.
pub(crate) const APPROVER_NODE: &str = "alcor";
const APPROVALS_EVERY: Duration = Duration::from_secs(15);
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Question,
    /// Something to read. The stored history holds its old name too.
    #[serde(alias = "product")]
    Report,
    /// Something that waits for an approval.
    Review,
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
    /// The version of the text, which an approval names. A plan's is the harness's.
    #[serde(default)]
    pub version: Option<String>,
    /// The entry needs the person.
    #[serde(default)]
    pub waiting: bool,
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

pub struct Events {
    file: PathBuf,
    /// Every entry but the approvals, oldest first.
    kept: Mutex<Vec<Entry>>,
    approvals: Mutex<Vec<Entry>>,
    sending: Mutex<HashSet<String>>,
    approvals_stale: AtomicBool,
    /// Rung when the list may have changed.
    pub poke: Notify,
}

fn short(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for p in parts {
        hash.update(p.as_bytes());
        hash.update([0]);
    }
    hex::encode(&hash.finalize()[..6])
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
        let mut kept: Vec<Entry> = crate::util::kept(&file);
        // A question stored before `waiting` was a field.
        kept.iter_mut().filter(|e| e.state == State::Open && e.kind == Kind::Question).for_each(|e| e.waiting = true);
        Events { file, kept: Mutex::new(kept), approvals: Mutex::default(), sending: Mutex::default(), approvals_stale: AtomicBool::new(false), poke: Notify::new() }
    }

    /// Keep a change that the browsers have to hear of.
    fn changed(&self, kept: &mut Vec<Entry>) -> Result<(), String> {
        self.persist(kept)?;
        self.poke.notify_one();
        Ok(())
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
        save(&self.file, &*kept).map_err(|e| format!("could not keep the entry: {e}"))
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
            version: Some(short(&[&new.text])),
            waiting: matches!(new.kind, Kind::Question | Kind::Review),
        };
        let mut kept = lock(&self.kept);
        if kept.iter().filter(|e| e.state == State::Open && (&e.node, &e.session) == (&entry.node, &entry.session)).count() >= OPEN_PER_SESSION {
            return Err(format!("{OPEN_PER_SESSION} entries of yours are open: withdraw some first"));
        }
        kept.push(entry.clone());
        self.changed(&mut kept)?;
        Ok(entry)
    }

    /// The open entry `id` that the session itself filed.
    fn own<'a>(kept: &'a mut [Entry], node: &str, session: &str, id: &str) -> Result<&'a mut Entry, String> {
        kept.iter_mut().find(|e| e.id == id && e.state == State::Open && e.node == node && e.session == session && e.kind != Kind::Plan).ok_or_else(|| "none of your open entries has this id".to_string())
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
            next.version = Some(short(&[t]));
        }
        if let Some(o) = &patch.options {
            next.options = checked_options(o)?;
        }
        if let Some(p) = patch.path {
            next.path = Some(p).filter(|p| !p.is_empty());
        }
        *entry = next.clone();
        self.changed(&mut kept)?;
        Ok(next)
    }

    pub fn withdraw(&self, node: &str, session: &str, id: &str) -> Result<Entry, String> {
        let mut kept = lock(&self.kept);
        let entry = Self::own(&mut kept, node, session, id)?;
        (entry.state, entry.closed_at, entry.waiting) = (State::Withdrawn, Some(now_ms()), false);
        let closed = entry.clone();
        self.changed(&mut kept)?;
        Ok(closed)
    }

    pub fn mine(&self, node: &str, session: &str) -> Vec<Entry> {
        lock(&self.kept).iter().filter(|e| e.state == State::Open && e.node == node && e.session == session && e.kind != Kind::Plan).cloned().collect()
    }

    /// Reserve `id` for one answer. None: another answer is on its way.
    pub fn claim(&self, id: &str) -> Option<Claim<'_>> {
        lock(&self.sending).insert(id.to_string()).then(|| Claim { events: self, id: id.to_string() })
    }

    /// The open entry `id`.
    pub fn find_open(&self, id: &str) -> Option<Entry> {
        if let Some(e) = lock(&self.kept).iter().find(|e| e.id == id) {
            return (e.state == State::Open).then(|| e.clone());
        }
        lock(&self.approvals).iter().find(|e| e.id == id).cloned()
    }

    /// Any entry by id, open or closed, for `GET /api/event/<id>`.
    pub fn find(&self, id: &str) -> Option<Entry> {
        let kept = lock(&self.kept).iter().find(|e| e.id == id).cloned();
        kept.or_else(|| self.find_open(id))
    }

    /// One entry whole, with its session's current name.
    pub fn get(&self, id: &str, sessions: &Snapshot) -> Option<Entry> {
        self.find(id).map(|e| Entry { text: e.text.clone(), cut: false, ..shown(e, sessions) })
    }

    /// Close an entry that was open.
    pub fn close(&self, mut entry: Entry, state: State, answer: &str) -> Result<Entry, String> {
        (entry.state, entry.closed_at, entry.answer, entry.waiting) = (state, Some(now_ms()), Some(answer.to_string()), false);
        let mut kept = lock(&self.kept);
        if let Some(slot) = kept.iter_mut().find(|e| e.id == entry.id) {
            *slot = entry.clone();
        }
        self.changed(&mut kept)?;
        Ok(entry)
    }

    /// Every open entry, newest first, then the newest `closed` closed ones. Names come from the sessions.
    pub fn list(&self, sessions: &Snapshot, closed: usize) -> Vec<Entry> {
        let kept = lock(&self.kept);
        let mut open: Vec<Entry> = kept.iter().filter(|e| e.state == State::Open).cloned().collect();
        let mut shut: Vec<&Entry> = kept.iter().filter(|e| e.state != State::Open).collect();
        shut.sort_by_key(|e| std::cmp::Reverse(e.closed_at));
        shut.truncate(closed);
        let shut: Vec<Entry> = shut.into_iter().cloned().collect();
        drop(kept);
        open.extend(lock(&self.approvals).iter().cloned());
        open.sort_by_key(|e| std::cmp::Reverse(e.at));
        open.into_iter().chain(shut).map(|e| shown(e, sessions)).collect()
    }

    /// Ask each session in plan mode for its plan, and each session with an open plan entry, whose plan mode may have
    /// ended. A failed call keeps the entry as it is.
    pub async fn refresh_plans(&self, fleet: &dyn Fleet, known: &[String], sessions: &Snapshot) {
        let open: HashSet<String> = lock(&self.kept).iter().filter(|e| e.kind == Kind::Plan && e.state == State::Open).map(|e| e.id.clone()).collect();
        let asked = sessions.sessions.iter().filter(|s| s.plan_mode || open.contains(&plan_id(&s.node, &s.id)));
        let targets: Vec<Target> = asked.filter_map(|s| Target::new(known, &s.node, &s.id).ok()).collect();
        for done in join_all(targets.iter().map(|t| self.ask_plan(fleet, t))).await {
            if let Err(Failure::Refused(why)) = done {
                tracing::warn!("houston: a plan was not read: {why}");
            }
        }
    }

    /// Ask the harness for the session's plan and bring its entry up to date. Gives whether plan mode is on, and the entry.
    pub async fn read_plan(&self, fleet: &dyn Fleet, t: &Target) -> Result<(bool, Option<Entry>), Failure> {
        let (on, entry, changed) = self.ask_plan(fleet, t).await?;
        if changed {
            self.poke.notify_one();
        }
        Ok((on, entry))
    }

    /// [`Events::read_plan`] without the ring, for the loop that publishes the list itself. The last value says whether the entry changed.
    async fn ask_plan(&self, fleet: &dyn Fleet, t: &Target) -> Result<(bool, Option<Entry>, bool), Failure> {
        let answer = conv::harness(fleet, t, "plan", json!({}), CALL_TIMEOUT).await?;
        let (entry, changed) = self.take_plan(&t.node, &t.id, &answer["plan"]).map_err(Failure::Refused)?;
        Ok((answer["plan_mode"] == true, entry, changed))
    }

    /// Make the session's one plan entry say what its harness said. Gives the entry, and whether it changed.
    fn take_plan(&self, node: &str, session: &str, plan: &Value) -> Result<(Option<Entry>, bool), String> {
        let mut kept = lock(&self.kept);
        let id = plan_id(node, session);
        let slot = kept.iter().position(|e| e.id == id);
        let was = slot.map(|i| kept[i].clone());
        let Some(entry) = plan_entry(id, node, session, was.as_ref(), plan) else { return Ok((None, false)) };
        if was.as_ref() == Some(&entry) {
            return Ok((was, false));
        }
        match slot {
            Some(i) => kept[i] = entry.clone(),
            None => kept.push(entry.clone()),
        }
        self.persist(&mut kept)?;
        Ok((Some(entry), true))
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

impl Events {
    /// Whether the session's plan waits for an answer.
    pub fn plan_waits(&self, node: &str, session: &str) -> bool {
        self.find_open(&plan_id(node, session)).is_some_and(|e| e.waiting)
    }
}

fn shown(mut e: Entry, sessions: &Snapshot) -> Entry {
    if let Some(s) = sessions.sessions.iter().find(|s| s.node == e.node && s.id == e.session) {
        e.name = s.name.clone();
    }
    if e.text.chars().count() > CUT {
        (e.text, e.cut) = (cut(&e.text, CUT), true);
    }
    e
}

/// The entry for what `plan` answered, after the entry that `was`. None: there is no plan to show.
fn plan_entry(id: String, node: &str, session: &str, was: Option<&Entry>, plan: &Value) -> Option<Entry> {
    let text = |key: &str| plan.get(key).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
    let Some(body) = text("text") else {
        // The doc is gone, and its plan with it.
        let open = was.filter(|w| w.state == State::Open)?;
        return Some(Entry { state: State::Withdrawn, waiting: false, closed_at: Some(now_ms()), ..open.clone() });
    };
    let at = plan.get("at").and_then(Value::as_i64).unwrap_or_else(now_ms);
    let (state, waiting, answer) = match plan["state"].as_str() {
        Some("proposed") => (State::Open, true, None),
        Some("approved") => (State::Answered, false, Some("approved".to_string())),
        Some("dropped") => (State::Withdrawn, false, None),
        _ => (State::Open, false, None),
    };
    let closed_at = match was {
        _ if state == State::Open => None,
        None => Some(at),
        Some(w) if w.state == state => w.closed_at.or_else(|| Some(now_ms())),
        Some(_) => Some(now_ms()),
    };
    Some(Entry {
        id,
        kind: Kind::Plan,
        node: node.into(),
        session: session.into(),
        name: was.map(|w| w.name.clone()).unwrap_or_default(),
        title: plan_title(&body),
        text: body,
        options: vec![],
        path: text("path"),
        frame: None,
        state,
        answer,
        at,
        closed_at,
        cut: false,
        version: text("version"),
        waiting,
    })
}

fn plan_title(text: &str) -> String {
    let first = text.lines().map(|l| l.trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or("");
    if first.is_empty() { "Plan".into() } else { format!("Plan: {}", cut(first, 120)) }
}

fn plan_id(node: &str, session: &str) -> String {
    format!("p{}", short(&[node, session]))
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
        title: format!("{kind}: {}", cut(reason.lines().next().unwrap_or(""), 100)),
        text: reason,
        options: vec![],
        path: None,
        frame: text("modal_url"),
        state: State::Open,
        answer: None,
        at: secs("asked_at").unwrap_or_else(now_ms),
        closed_at: None,
        cut: false,
        version: None,
        waiting: true,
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
        while *browsers.borrow_and_update() == 0 && !app.comments.any() && !app.fixes.any() {
            approvals_at = None;
            if browsers.changed().await.is_err() {
                return;
            }
        }
        let snapshot = sessions.borrow_and_update().clone();
        let known = app.sessions.known_nodes();
        app.events.refresh_plans(app.fleet.as_ref(), &known, &snapshot).await;
        // Its own task: a slow session must not hold back the browsers.
        tokio::spawn({ let app = app.clone(); async move { comments::release(&app).await } });
        tokio::spawn({ let app = app.clone(); async move { fixes::release(&app).await } });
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
        let found = events.find_open(&e.id).unwrap();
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

    #[test]
    fn the_history_from_before_reports_still_loads() {
        let (_, dir) = events();
        let old = |id: &str, kind: &str| json!({"id": id, "kind": kind, "node": "mizar", "session": CC, "name": "n", "title": "t", "text": "", "options": [], "path": null,
            "frame": null, "state": "open", "answer": null, "at": 1, "closed_at": null});
        std::fs::write(dir.path().join("events.json"), json!([old("e1", "product"), old("e2", "question")]).to_string()).unwrap();
        let events = Events::open(dir.path().join("events.json"));
        assert_eq!((events.find("e1").unwrap().kind, events.find("e1").unwrap().waiting), (Kind::Report, false));
        assert!(events.find("e2").unwrap().waiting);
    }

    fn plan(state: &str, text: &str) -> Value {
        json!({"ok": true, "plan_mode": matches!(state, "drafting" | "proposed"), "plan": {"text": text, "path": "/tmp/plan.md", "at": 5, "state": state, "version": text.len().to_string()}})
    }

    #[tokio::test]
    async fn a_session_has_one_plan_entry_that_follows_its_harness() {
        let (events, dir) = events();
        let fake = Fake::new(&[("mizar", true)]);
        let snap = Sessions::new(fake.clone(), None);
        let known = ["mizar".to_string()];
        let row = |on: bool| json!({"ok": true, "sessions": [{"session_id": CC, "name": "worker", "state": "working", "plan_mode": on}]});
        let mut ids = HashSet::new();
        for (on, said, want) in [
            (true, json!({"ok": true, "plan_mode": true, "plan": null}), None),
            (true, plan("drafting", "# Build it"), Some((State::Open, false))),
            (true, plan("proposed", "# Build it\nsteps"), Some((State::Open, true))),
            (false, plan("approved", "# Build it\nsteps"), Some((State::Answered, false))),
            (true, plan("drafting", "# Build more"), Some((State::Open, false))),
            (false, plan("dropped", "# Build more"), Some((State::Withdrawn, false))),
        ] {
            fake.say("mizar", "list", row(on));
            fake.say("mizar", "plan", said);
            snap.refresh().await;
            events.refresh_plans(fake.as_ref(), &known, &snap.snapshot()).await;
            let listed = events.list(&snap.snapshot(), 9);
            assert_eq!(listed.first().map(|e| (e.state, e.waiting)), want);
            ids.extend(listed.into_iter().map(|e| e.id));
        }
        assert_eq!(ids.len(), 1);
        assert_eq!(Events::open(dir.path().join("events.json")).list(&snap.snapshot(), 9)[0].title, "Plan: Build more");
        let asked = || fake.calls.lock().unwrap().iter().filter(|c| c.2 == "plan").count();
        let before = asked();
        events.refresh_plans(fake.as_ref(), &known, &snap.snapshot()).await;
        assert_eq!(asked(), before, "a closed plan of a session out of plan mode is not asked again");
        assert!(events.mine("mizar", CC).is_empty() && events.withdraw("mizar", CC, ids.iter().next().unwrap()).is_err(), "a plan is the harness's");
    }

    #[tokio::test]
    async fn an_approval_joins_the_list_with_its_frame() {
        let (events, _dir) = events();
        let fake = Fake::new(&[("mizar", true)]);
        fake.say("alcor", "open_requests", json!({"ok": true, "requests": [
            {"request_id": "qabc", "type": "window", "node": "mizar", "reason": "open the gate", "session_id": CC, "session_node": "mizar", "asked_at": 7.0, "expires_at": 99.0, "modal_url": "https://auth.test/modal/approve/qabc"}]}));
        events.refresh_approvals(fake.as_ref()).await;
        let listed = events.list(&nothing(), 0);
        assert_eq!((listed[0].kind, listed[0].waiting), (Kind::Approval, true));
        assert_eq!(listed[0].frame.as_deref(), Some("https://auth.test/modal/approve/qabc"));
    }
}
