//! The `plan` and `plan_answer` verbs: the plan that waits for a person, and the answer to it.
//!
//! The plan is the last `ExitPlanMode` call in the transcript with no result yet. The answer is
//! keys pressed in the dialog, found by the words of its options: their numbers move with the mode
//! and the settings. A screen that does not read as the plan dialog gets no key, and an answer
//! counts only once the transcript holds the call's result.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};
use tokio::time::{sleep, Instant};

use crate::control::{require_running, resolve, ControlError, Effects, Screen, KEY_SETTLE};
use crate::guards::current_screen;
use crate::lane::{Key, Lane};
use crate::read::Wake;
use crate::transcript::{self, stamp_ms, str_of, truthy};

pub(crate) const TAIL_START: u64 = 1024 * 1024;
pub(crate) const TAIL_REACH: u64 = 64 * 1024 * 1024;
/// How long after the final key the transcript may take to show the call's result.
const ANSWER_WAIT: Duration = Duration::from_secs(12);
const QUESTION: &str = "would you like to proceed?";
const REJECT: &str = "tell claude what to change";
/// The approvals that keep the context, best first. An option that clears it is never among them.
const APPROVE: [&str; 3] = ["bypass permissions", "manually approve edits", "auto mode"];

static OPTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*([❯›▶])?\s*(\d+)\.\s+(.*\S)\s*$").expect("valid regex"));

/// The plan that waits.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub id: String,
    pub at: i64,
    pub text: String,
    pub path: Option<String>,
}

impl Plan {
    pub fn json(&self) -> Value {
        json!({"id": self.id, "at": self.at, "text": self.text, "path": self.path})
    }
}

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

fn plan_call(line: &str) -> Option<Plan> {
    if !line.contains("ExitPlanMode") {
        return None;
    }
    let Ok(Value::Object(entry)) = serde_json::from_str::<Value>(line) else { return None };
    if str_of(entry.get("type")) != "assistant" || truthy(entry.get("isSidechain")) {
        return None;
    }
    let blocks = entry.get("message")?.get("content")?.as_array()?;
    let call = blocks.iter().rev().find(|b| str_of(b.get("type")) == "tool_use" && str_of(b.get("name")) == "ExitPlanMode")?;
    let input = call.get("input")?;
    Some(Plan {
        id: str_of(call.get("id")).to_string(),
        at: stamp_ms(&entry),
        text: str_of(input.get("plan")).to_string(),
        path: input.get("planFilePath").and_then(Value::as_str).map(str::to_string),
    })
}

/// The result line of call `id` among `lines`: whether it is an error, and its text.
fn result_of(lines: &[String], id: &str) -> Option<(bool, String)> {
    let key = format!("\"tool_use_id\":\"{id}\"");
    lines.iter().rev().filter(|l| l.contains(&key)).find_map(|l| {
        let Ok(Value::Object(entry)) = serde_json::from_str::<Value>(l) else { return None };
        let blocks = entry.get("message")?.get("content")?.as_array()?;
        let block = blocks.iter().find(|b| str_of(b.get("type")) == "tool_result" && str_of(b.get("tool_use_id")) == id)?;
        let text = match block.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts.iter().map(|p| str_of(p.get("text"))).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        };
        Some((truthy(block.get("is_error")), text))
    })
}

/// The newest `ExitPlanMode` call of the transcript at `path` that has no result, if it is the last call.
pub fn waiting(path: &Path) -> io::Result<Option<Plan>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut window = TAIL_START;
    loop {
        let (lines, whole) = tail_lines(&mut file, size, window)?;
        if let Some(at) = lines.iter().rposition(|l| plan_call(l).is_some()) {
            let plan = plan_call(&lines[at]).expect("found above");
            return Ok(result_of(&lines[at + 1..], &plan.id).is_none().then_some(plan));
        }
        if whole || window >= TAIL_REACH {
            return Ok(None);
        }
        window *= 4;
    }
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

/// Wait for the transcript to hold the result of call `id`.
async fn confirmed(path: &Path, id: &str) -> Option<(bool, String)> {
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

/// Answer plan `id` of the session `job` names, through the dialog on its screen.
pub async fn answer<E: Effects>(
    fx: &E,
    id: &str,
    approve: bool,
    reason: &str,
    job: Option<&str>,
    caller: Option<&str>,
) -> Result<Value, ControlError> {
    let reason = reason.trim();
    if !approve && reason.is_empty() {
        return Ok(refused("rejecting a plan needs a reason"));
    }
    let t = resolve(fx, job, caller).await?;
    require_running(&t)?;
    let Some(path) = transcript::path_for(fx.home(), t.session_id.as_deref().unwrap_or_default()).await else {
        return Ok(refused("the session has no transcript here"));
    };
    let wait = path.clone();
    let plan = crate::verbs::blocking(move || waiting(&wait)).await;
    if !matches!(&plan, Ok(Some(p)) if p.id == id) {
        return Ok(refused("that plan is not the one waiting"));
    }
    let mut sess = fx.open_screen(&t).await?;
    let _held = sess.hold().await?;
    let pressed = press_answer(&mut sess, approve, reason).await;
    sess.close().await;
    if let Err(why) = pressed? {
        return Ok(refused(why));
    }
    match confirmed(&path, id).await {
        Some((error, _)) if error == approve => Ok(refused("the transcript holds the opposite answer to the one pressed")),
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

    fn write(dir: &Path, lines: &[Value]) -> PathBuf {
        let path = dir.join("s.jsonl");
        std::fs::write(&path, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        path
    }

    fn call(id: &str, plan: &str) -> Value {
        json!({"type": "assistant", "timestamp": "2026-01-01T00:00:00.000Z", "message": {"content": [
            {"type": "tool_use", "id": id, "name": "ExitPlanMode", "input": {"plan": plan, "planFilePath": "/p/plan.md"}}]}})
    }

    fn result(id: &str, error: bool) -> Value {
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "is_error": error, "content": "ok"}]}})
    }

    #[test]
    fn the_waiting_plan_is_the_last_call_without_a_result() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), &[call("p1", "# One"), result("p1", false), call("p2", "# Two")]);
        let plan = waiting(&path).unwrap().unwrap();
        assert_eq!((plan.id.as_str(), plan.text.as_str(), plan.path.as_deref()), ("p2", "# Two", Some("/p/plan.md")));
        let path = write(dir.path(), &[call("p1", "# One"), call("p2", "# Two"), result("p2", true)]);
        assert_eq!(waiting(&path).unwrap(), None);
        let path = write(dir.path(), &[json!({"type": "user", "message": {"content": "hi"}})]);
        assert_eq!(waiting(&path).unwrap(), None);
    }
}
