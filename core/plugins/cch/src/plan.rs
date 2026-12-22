//! The `plan`, `plan_answer` and `plan_mode` verbs: the session's plan doc, its state, and the
//! person's answer to it.
//!
//! The transcript says whether plan mode is on and whether an `ExitPlanMode` call waits. The text is
//! the doc's, because the call's own input can be empty. The answer is keys pressed in the dialog,
//! found by the words of its options: their numbers move with the mode and the settings. A screen
//! that does not read as the plan dialog gets no key, and an answer counts only once the transcript
//! holds the call's result.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use awm_harness::claude::home::ClaudeHome;
use awm_plan::{self as plan, Doc, Mode};
use regex::Regex;
use serde_json::{json, Value};
use tokio::time::{sleep, Instant};

use crate::control::{require_running, resolve, ControlError, Effects, Screen, KEY_SETTLE};
use crate::guards::current_screen;
use crate::lane::{Key, Lane};
use crate::read::Wake;
use crate::transcript::{self, content_blocks, stamp_ms, str_of, truthy};

pub(crate) const TAIL_START: u64 = 1024 * 1024;
pub(crate) const TAIL_REACH: u64 = 64 * 1024 * 1024;
/// How long after the final key the transcript may take to show the call's result.
const ANSWER_WAIT: Duration = Duration::from_secs(12);
const QUESTION: &str = "would you like to proceed?";
const REJECT: &str = "tell claude what to change";
/// The approvals that keep the context, best first. An option that clears it is never among them.
const APPROVE: [&str; 3] = ["bypass permissions", "manually approve edits", "auto mode"];

static OPTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*([❯›▶])?\s*(\d+)\.\s+(.*\S)\s*$").expect("valid regex"));

/// The whole lines in the last `window` bytes of the file, and whether that reaches its start.
pub(crate) fn tail_lines(file: &mut File, size: u64, window: u64) -> io::Result<(Vec<String>, bool)> {
    let from = size.saturating_sub(window);
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = vec![0; (size - from) as usize];
    file.read_exact(&mut bytes)?;
    let mut pieces: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
    pieces.pop();
    if from > 0 && !pieces.is_empty() {
        pieces.remove(0);
    }
    Ok((pieces.iter().map(|p| String::from_utf8_lossy(p).into_owned()).collect(), from == 0))
}

/// Whether the result of call `id` in `entry` is an error, when `entry` holds it.
fn answered(entry: &serde_json::Map<String, Value>, id: &str) -> Option<bool> {
    let block = content_blocks(entry).find(|b| str_of(b.get("type")) == "tool_result" && str_of(b.get("tool_use_id")) == id)?;
    Some(truthy(block.get("is_error")))
}

/// The same for call `id` among `lines`.
fn result_of(lines: &[String], id: &str) -> Option<bool> {
    let key = format!("\"tool_use_id\":\"{id}\"");
    lines.iter().rev().filter(|l| l.contains(&key)).find_map(|l| {
        let Ok(Value::Object(entry)) = serde_json::from_str::<Value>(l) else { return None };
        answered(&entry, id)
    })
}

/// What a transcript says of plan mode, read forward line by line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trail {
    /// Its `proposed` is left to [`look`], which knows whether the session can still wait.
    pub mode: Mode,
    /// The `ExitPlanMode` call that has no result.
    pub call: Option<String>,
    /// The text that call carried, when it carried any.
    given: String,
    path: Option<PathBuf>,
    /// Whether any line named the mode, and whether a plan mode of the trail ended.
    marked: bool,
    ended: bool,
}

const MARKS: [&str; 3] = ["\"permission-mode\"", "\"plan_mode", "ExitPlanMode"];

impl Trail {
    fn of(lines: &[String]) -> Trail {
        let mut trail = Trail::default();
        for line in lines {
            if !MARKS.iter().any(|m| line.contains(m)) && !trail.call.as_ref().is_some_and(|id| line.contains(id)) {
                continue;
            }
            if let Ok(Value::Object(entry)) = serde_json::from_str::<Value>(line) {
                if !truthy(entry.get("isSidechain")) {
                    trail.take(&entry);
                }
            }
        }
        trail
    }

    fn turn(&mut self, on: bool, at: i64) {
        self.marked = true;
        if on && !self.mode.on {
            (self.mode.on, self.mode.since) = (true, at);
        } else if !on && self.mode.on {
            self.end(false);
        }
    }

    fn end(&mut self, approved: bool) {
        self.mode = Mode { on: false, approved, ..self.mode };
        (self.call, self.ended) = (None, true);
    }

    fn take(&mut self, entry: &serde_json::Map<String, Value>) {
        let at = stamp_ms(entry);
        match str_of(entry.get("type")) {
            "permission-mode" => self.turn(str_of(entry.get("permissionMode")) == "plan", at),
            "attachment" => {
                let Some(mark) = entry.get("attachment") else { return };
                let kind = str_of(mark.get("type"));
                if !kind.starts_with("plan_mode") || truthy(mark.get("isSubAgent")) {
                    return;
                }
                self.path = mark.get("planFilePath").and_then(Value::as_str).map(PathBuf::from).or(self.path.take());
                self.turn(kind != "plan_mode_exit", at);
            }
            "assistant" => {
                let asked = content_blocks(entry).rev().find(|b| str_of(b.get("type")) == "tool_use" && str_of(b.get("name")) == "ExitPlanMode");
                if let Some(call) = asked {
                    self.turn(true, at);
                    self.call = Some(str_of(call.get("id")).to_string());
                    self.given = call.get("input").map(|i| str_of(i.get("plan")).to_string()).unwrap_or_default();
                }
            }
            "user" => {
                match self.call.as_ref().and_then(|id| answered(entry, id)) {
                    Some(true) => self.call = None,
                    Some(false) => self.end(true),
                    None => {}
                }
            }
            _ => {}
        }
    }
}

/// The trail of the transcript's last `window` bytes, widened until `enough` and at most to `reach`.
fn trail(path: &Path, mut window: u64, reach: u64, enough: impl Fn(&Trail) -> bool) -> io::Result<Trail> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    loop {
        let (lines, whole) = tail_lines(&mut file, size, window)?;
        let trail = Trail::of(&lines);
        if whole || enough(&trail) || window >= reach {
            return Ok(trail);
        }
        window *= 4;
    }
}

/// The mode this plugin switched a session to, with the transcript's size then. Claude Code writes
/// the new mode into the transcript only with its next turn, and that line then replaces this.
static SWITCHED: LazyLock<Mutex<HashMap<String, (bool, u64, i64)>>> = LazyLock::new(Mutex::default);

fn switched(uuid: &str, path: &Path) -> Option<(bool, i64)> {
    let (on, size, at) = *SWITCHED.lock().unwrap().get(uuid)?;
    let mut file = File::open(path).ok()?;
    let now = file.metadata().ok()?.len();
    let since = tail_lines(&mut file, now, now.saturating_sub(size) + 1).ok()?.0;
    if Trail::of(&since).marked {
        SWITCHED.lock().unwrap().remove(uuid);
        return None;
    }
    Some((on, at))
}

/// Remember that session `uuid` was switched, for [`look`] and [`planning`].
pub fn note_switch(uuid: &str, path: Option<&Path>, on: bool) {
    let size = path.and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len());
    SWITCHED.lock().unwrap().insert(uuid.to_string(), (on, size, crate::watcher::now_ms()));
}

/// What each transcript said of plan mode at the size it was read.
static PLANNING: LazyLock<Mutex<HashMap<String, (u64, bool)>>> = LazyLock::new(Mutex::default);

/// Whether the session is in plan mode, for a row of `list`. Every list asks this of every live
/// session, so a transcript that did not grow is not read again.
pub fn planning(uuid: &str, path: &Path) -> bool {
    if let Some((on, _)) = switched(uuid, path) {
        return on;
    }
    let Ok(size) = std::fs::metadata(path).map(|m| m.len()) else { return false };
    if let Some((_, on)) = PLANNING.lock().unwrap().get(uuid).filter(|(at, _)| *at == size) {
        return *on;
    }
    let on = trail(path, TAIL_START / 16, 4 * TAIL_START, |t| t.marked).is_ok_and(|t| t.mode.on);
    PLANNING.lock().unwrap().insert(uuid.to_string(), (size, on));
    on
}

/// The plan doc Claude Code keeps for session `uuid`: its name ends with the id.
fn doc_path(home: &ClaudeHome, uuid: &str) -> Option<PathBuf> {
    let end = format!("-of-{uuid}.md");
    std::fs::read_dir(home.root.join("plans")).ok()?.flatten().find(|f| f.file_name().to_string_lossy().ends_with(&end)).map(|f| f.path())
}

/// What `plan` answers with, and the call that waits.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub mode: Mode,
    pub call: Option<String>,
    pub doc: Option<Doc>,
}

/// Read the session's plan. `held` says that its process runs and may wait on a dialog.
pub fn look(home: &ClaudeHome, uuid: &str, path: &Path, held: bool) -> io::Result<Look> {
    let found = doc_path(home, uuid);
    let reach = if found.is_some() { TAIL_REACH } else { 4 * TAIL_START };
    let mut t = trail(path, TAIL_START, reach, |t| t.mode.on || t.ended)?;
    if !held {
        t.call = None;
    }
    if let Some((on, at)) = switched(uuid, path) {
        if on != t.mode.on {
            t.mode = Mode { on, since: at, proposed: false, approved: on && t.mode.approved };
            t.call = None;
        }
    }
    t.mode.proposed = t.call.is_some();
    let doc = found.or(t.path.take()).and_then(|p| Doc::read(&p));
    let given = Some(t.given).filter(|g| t.call.is_some() && !g.trim().is_empty()).map(|text| Doc { text, path: None, at: t.mode.since });
    Ok(Look { mode: t.mode, call: t.call, doc: doc.or(given) })
}

// --- the dialog ---------------------------------------------------------------

/// The options of the plan dialog, in order, and the index the cursor is on.
#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub options: Vec<String>,
    pub selected: Option<usize>,
}

/// The dialog `screen` shows, or None when it is not the plan dialog. Numbered lines count only
/// below the question, because the plan above it can hold numbered lists.
pub fn parse_dialog(screen: &str) -> Option<Dialog> {
    let shown = current_screen(screen);
    let lines: Vec<&str> = shown.lines().collect();
    let asked = lines.iter().rposition(|l| l.to_lowercase().contains(QUESTION))?;
    let (mut options, mut selected) = (Vec::new(), None);
    for line in &lines[asked + 1..] {
        let Some(found) = OPTION.captures(line) else { continue };
        if found[2].parse::<usize>().ok()? != options.len() + 1 {
            return None;
        }
        if found.get(1).is_some() {
            selected = Some(options.len());
        }
        options.push(found[3].to_string());
    }
    let reject = options.iter().any(|o| o.to_lowercase().contains(REJECT));
    (options.len() >= 2 && reject).then_some(Dialog { options, selected })
}

impl Dialog {
    /// The option to press for the answer, or None when no option reads as it.
    pub fn target(&self, approve: bool) -> Option<usize> {
        let lower: Vec<String> = self.options.iter().map(|o| o.to_lowercase()).collect();
        if !approve {
            return lower.iter().position(|o| o.contains(REJECT));
        }
        let keeps = |o: &&String| o.starts_with("yes") && !o.contains("clear context");
        APPROVE.iter().find_map(|word| lower.iter().position(|o| keeps(&o) && o.contains(word)))
    }
}

/// Move the cursor onto option `want`, one key at a time, checking each step. The reason it could
/// not is the error.
async fn walk<L: Lane>(sess: &mut Screen<L>, mut dialog: Dialog, want: usize) -> Result<Dialog, String> {
    for _ in 0..=dialog.options.len() {
        let Some(at) = dialog.selected else { return Err("the dialog shows no selection cursor".into()) };
        if at == want {
            return Ok(dialog);
        }
        let key = if want > at { Key::Down } else { Key::Up };
        sess.press(key).await.map_err(|e| e.to_string())?;
        sleep(KEY_SETTLE).await;
        let screen = sess.read().await.map_err(|e| e.to_string())?;
        dialog = parse_dialog(&screen).ok_or("the dialog changed while the cursor moved")?;
    }
    Err("the cursor did not reach the option".into())
}

// --- the verb -----------------------------------------------------------------

fn refused(why: impl std::fmt::Display) -> Value {
    json!({"ok": false, "error": why.to_string()})
}

/// Wait for the transcript to hold the result of call `id`, and give whether it is an error.
async fn confirmed(path: &Path, id: &str) -> Option<bool> {
    let dir_name = path.parent().zip(path.file_name())?;
    let wake = Wake::new(&[(dir_name.0.to_path_buf(), dir_name.1.to_string_lossy().into_owned())]).ok()?;
    let deadline = Instant::now() + ANSWER_WAIT;
    loop {
        let found = {
            let path: PathBuf = path.to_path_buf();
            let id = id.to_string();
            crate::verbs::blocking(move || {
                let mut file = File::open(path).ok()?;
                let size = file.metadata().ok()?.len();
                result_of(&tail_lines(&mut file, size, TAIL_START).ok()?.0, &id)
            })
            .await
        };
        if found.is_some() || !wake.changed(deadline).await {
            return found;
        }
    }
}

/// Answer the proposed plan of the session `job` names, through the dialog on its screen.
pub async fn answer<E: Effects>(
    fx: &E,
    version: &str,
    approve: bool,
    reason: &str,
    job: Option<&str>,
    caller: Option<&str>,
) -> Result<Value, ControlError> {
    let reason = reason.trim();
    let t = resolve(fx, job, caller).await?;
    require_running(&t)?;
    let uuid = t.session_id.clone().unwrap_or_default();
    let Some(path) = transcript::path_for(fx.home(), &uuid).await else {
        return Ok(refused("the session has no transcript here"));
    };
    let (home, from) = (fx.home().clone(), path.clone());
    let seen = match crate::verbs::blocking(move || look(&home, &uuid, &from, true)).await {
        Ok(seen) => seen,
        Err(e) => return Ok(refused(e)),
    };
    if let Some(no) = plan::refusal(seen.mode, seen.doc.as_ref(), approve, reason, version) {
        return Ok(no);
    }
    let Some(id) = seen.call else { return Ok(refused("no plan waits for an answer")) };
    let mut sess = fx.open_screen(&t).await?;
    let _held = sess.hold().await?;
    let pressed = press_answer(&mut sess, approve, reason).await;
    sess.close().await;
    if let Err(why) = pressed? {
        return Ok(refused(why));
    }
    match confirmed(&path, &id).await {
        Some(error) if error == approve => Ok(refused("the transcript holds the opposite answer to the one pressed")),
        Some(_) => Ok(json!({"ok": true, "answered": true})),
        None => Ok(refused("the keys were pressed, but the transcript shows no answer yet")),
    }
}

/// Press the keys of one answer. The inner error is a reason nothing, or nothing past a cursor
/// move, was pressed.
async fn press_answer<L: Lane>(sess: &mut Screen<L>, approve: bool, reason: &str) -> Result<Result<(), String>, ControlError> {
    let screen = sess.read().await?;
    let Some(dialog) = parse_dialog(&screen) else {
        return Ok(Err("the screen does not show the plan dialog; nothing was pressed".into()));
    };
    let Some(want) = dialog.target(approve) else {
        return Ok(Err("no option in the dialog reads as that answer; nothing was pressed".into()));
    };
    let dialog = match walk(sess, dialog, want).await {
        Ok(d) => d,
        Err(why) => return Ok(Err(format!("{why}; nothing was submitted"))),
    };
    if dialog.target(approve) != Some(want) {
        return Ok(Err("the dialog changed; nothing was submitted".into()));
    }
    if !approve {
        sess.write(reason).await?;
    }
    sess.press(Key::Enter).await?;
    Ok(Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(options: &[&str], cursor: usize) -> String {
        let mut out = String::from("Plan\n 1. a numbered line inside the plan\n ──────────\n Would you like to proceed?\n");
        for (n, o) in options.iter().enumerate() {
            out += &format!(" {} {}. {o}\n", if n == cursor { "❯" } else { " " }, n + 1);
        }
        out + "   esc to cancel\n"
    }

    const BYPASS: [&str; 3] = ["Yes, clear context (4% used) and use auto mode", "Yes, and switch to BYPASS PERMISSIONS", "Tell Claude what to change"];
    const DEFAULT: [&str; 4] =
        ["Yes, clear context (4% used) and use auto mode", "Yes, and use auto mode", "Yes, manually approve edits", "Tell Claude what to change"];

    #[test]
    fn options_are_found_by_their_words_and_never_the_one_that_clears_the_context() {
        let d = parse_dialog(&screen(&BYPASS, 0)).unwrap();
        assert_eq!((d.selected, d.target(true), d.target(false)), (Some(0), Some(1), Some(2)));
        let d = parse_dialog(&screen(&DEFAULT, 2)).unwrap();
        assert_eq!((d.selected, d.target(true), d.target(false)), (Some(2), Some(2), Some(3)));
        let only_clear = Dialog { options: vec![DEFAULT[0].into(), DEFAULT[3].into()], selected: Some(0) };
        assert_eq!(only_clear.target(true), None);
    }

    #[test]
    fn a_similar_dialog_is_not_the_plan_dialog() {
        assert_eq!(parse_dialog(&screen(&["Yes", "Yes, and don't ask again", "No"], 0)), None);
        assert_eq!(parse_dialog("Would you like to proceed?\n 1. Yes\n 3. Tell Claude what to change\n"), None);
        assert_eq!(parse_dialog("Do you want to proceed?\n ❯ 1. Yes\n 2. Tell Claude what to change\n"), None);
        assert_eq!(parse_dialog("no dialog here\n 1. Yes\n 2. Tell Claude what to change\n"), None);
    }

    const UUID: &str = "eb8e3f20-37a7-4a4a-8e2f-9e5374ae8869";

    fn call(id: &str, input: Value) -> Value {
        json!({"type": "assistant", "timestamp": "2026-01-01T00:00:02.000Z", "message": {"content": [{"type": "tool_use", "id": id, "name": "ExitPlanMode", "input": input}]}})
    }

    fn result(id: &str, error: bool) -> Value {
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "is_error": error, "content": "ok"}]}})
    }

    fn pm(mode: &str) -> Value {
        json!({"type": "permission-mode", "permissionMode": mode})
    }

    fn mark(kind: &str) -> Value {
        json!({"type": "attachment", "timestamp": "2026-01-01T00:00:01.000Z", "attachment": {"type": kind, "planFilePath": "/gone.md"}})
    }

    /// The lines 2.1.353 writes, whose `ExitPlanMode` has an empty input: the text is the doc's.
    #[test]
    fn the_transcript_gives_the_state_and_the_doc_gives_the_text() {
        let dir = tempfile::tempdir().unwrap();
        let home = ClaudeHome::at(dir.path(), dir.path().join("trust"));
        std::fs::create_dir_all(dir.path().join("plans")).unwrap();
        std::fs::write(dir.path().join(format!("plans/a-b-of-{UUID}.md")), "# One").unwrap();
        std::fs::write(dir.path().join(format!("plans/a-b-of-{UUID}-agent-a1.md")), "# A subagent's").unwrap();
        let path = dir.path().join("s.jsonl");
        let state = |lines: &[Value], held: bool| {
            std::fs::write(&path, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
            let seen = look(&home, UUID, &path, held).unwrap();
            let out = plan::answer(seen.mode, seen.doc.as_ref());
            assert_eq!(out["plan"]["text"], "# One");
            assert_eq!(planning(UUID, &path), seen.mode.on);
            (seen.mode.on, out["plan"]["state"].as_str().unwrap().to_string(), seen.call)
        };
        let is = |on: bool, state: &str, call: Option<&str>| (on, state.to_string(), call.map(str::to_string));
        let start = [pm("bypassPermissions"), mark("plan_mode")];
        let with = |more: &[Value]| [&start[..], more].concat();
        assert_eq!(state(&start, true), is(true, "drafting", None));
        let asked = with(&[call("p1", json!({})), pm("plan")]);
        assert_eq!(state(&asked, true), is(true, "proposed", Some("p1")));
        assert_eq!(state(&asked, false), is(true, "drafting", None), "a stopped session waits for nothing");
        assert_eq!(state(&with(&[call("p1", json!({})), result("p1", true)]), true), is(true, "drafting", None));
        let done = with(&[call("p1", json!({})), result("p1", false), mark("plan_mode_exit"), pm("auto")]);
        assert_eq!(state(&done, true), is(false, "approved", None));
        assert_eq!(state(&with(&[pm("bypassPermissions")]), true), is(false, "dropped", None));
    }

    #[test]
    fn a_switch_counts_until_the_transcript_names_the_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        std::fs::write(&path, format!("{}\n", pm("bypassPermissions"))).unwrap();
        note_switch("switched", Some(&path), true);
        assert!(planning("switched", &path));
        std::fs::write(&path, format!("{}\n{}\n", pm("bypassPermissions"), pm("default"))).unwrap();
        assert!(!planning("switched", &path));
    }
}
