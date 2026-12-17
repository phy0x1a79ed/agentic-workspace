//! The five Claude Code hooks, run as `cch hook <name>`: blocking work with no tokio runtime, and
//! an exit 0 on every path, a panic included, so a hook never costs a session a turn.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use awm_harness::claude::ClaudeHome;
use awm_harness::contract::context::ContextAsk;
use awm_harness::hooks::cap::subagent_cap;
use awm_harness::hooks::hub::{level, parent_pid, truthy, HttpHub, Hub, PostError};
use awm_harness::hooks::{epoch_now, payload as object, start};
use serde_json::{json, Map, Value};

use crate::ledger::{self, Stage};
use crate::paths::Paths;
use crate::resume::PLATFORM;

/// The clear's report shares the hook's 6-second budget with the brief.
pub const CLEAR_TIMEOUT: Duration = Duration::from_millis(1500);

/// The tool whose approval the plan-mode hook acts on.
pub const PLAN_TOOL: &str = "ExitPlanMode";
/// The TUI is still repainting the moment the tool returns, and the mode is read off that paint.
/// A beat here is cheaper than a retry later.
pub const SETTLE_S: f64 = 0.6;
/// Every attempt fits inside the settings entry's 20 s timeout, or Claude Code kills the hook
/// mid-POST.
pub const HTTP_TIMEOUT_S: f64 = 15.0;
/// The whole hook's budget, retries included.
pub const DEADLINE_S: f64 = 17.0;
/// The pause between two attempts.
pub const RETRY_GAP_S: f64 = 1.5;
/// No attempt starts with less than this left.
pub const MIN_ATTEMPT_S: f64 = 3.0;

/// What vendor Claude Code truncates an intent to.
pub const INTENT_MAX: usize = 500;

/// The tools that start a subagent.
const AGENT_TOOLS: [&str; 2] = ["Agent", "Task"];

fn state_home() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".local").join("state"))
}

/// The Claude Code process that ran this hook: the nearest ancestor with a session record.
pub fn claude_pid(records: &Path) -> Option<u32> {
    nearest_with_record(records, parent_pid())
}

/// `pid` or the nearest of its first five ancestors with a record in `records`.
fn nearest_with_record(records: &Path, mut pid: u32) -> Option<u32> {
    for _ in 0..6 {
        if pid <= 1 {
            return None;
        }
        if records.join(format!("{pid}.json")).exists() {
            return Some(pid);
        }
        pid = awm_plugin_sdk::procfs::ppid(pid).unwrap_or(0);
    }
    None
}

/// `$XDG_STATE_HOME/awm/cch/session-start`: the last session id each Claude Code process had.
pub fn seen_dir() -> PathBuf {
    state_home().join("awm").join("cch").join("session-start")
}

/// Records `session_id` as the last id of `pid` and answers the one before it. Drops the records
/// of processes that are gone, so the folder stays small.
pub fn swap_seen(folder: &Path, pid: u32, session_id: &str) -> String {
    let path = folder.join(pid.to_string());
    let before = fs::read_to_string(&path).map(|t| t.trim().to_string()).unwrap_or_default();
    let _ = (|| -> io::Result<()> {
        fs::create_dir_all(folder)?;
        fs::write(&path, session_id)?;
        for entry in fs::read_dir(folder)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) && !Path::new("/proc").join(&name).exists() {
                fs::remove_file(folder.join(&name))?;
            }
        }
        Ok(())
    })();
    before
}

/// `cch hook brief` on a SessionStart payload: what it prints, if anything.
pub fn brief(input: &[u8], hub: &dyn Hub, seen: &Path, claude_pid: impl FnOnce() -> Option<u32>) -> Option<String> {
    let payload = object(input)?;
    let session_id = payload.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty());
    if let Some(sid) = session_id {
        if let Some(pid) = claude_pid() {
            let before = swap_seen(seen, pid, sid);
            let cleared = payload.get("source").and_then(Value::as_str) == Some("clear") && before != sid;
            if let (true, Some(id), Some(parent)) = (cleared, ledger::key(sid), ledger::key(&before)) {
                let args = json!({"session_id": id, "kind": "clear", "parent": parent});
                let _ = hub.invoke("reflection_harness_event", &args, parent_pid(), CLEAR_TIMEOUT);
                // The hook verbs face plugins, and a plugin's call carries no session: name the new id.
                let _ = hub.call_as_plugin("operations", "hook_session_clear", &json!({"session_id": id, "parent": parent}), CLEAR_TIMEOUT);
            }
        }
    }
    let field = |key: &str| payload.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let ask = ContextAsk {
        harness: PLATFORM.into(),
        model: field("model"),
        cwd: field("cwd")?,
        session_id: session_id.and_then(ledger::key),
        event: if field("source").as_deref() == Some("compact") { "compact" } else { "start" }.into(),
    };
    Some(start::answer("SessionStart", &start::context(hub, &ask)?))
}

/// The plan-mode hook's clock: monotonic seconds and a sleep.
pub trait Pace {
    /// Seconds since an arbitrary fixed start.
    fn monotonic(&self) -> f64;
    /// Blocks for `secs`.
    fn sleep(&self, secs: f64);
}

/// [`Pace`] on the real clock.
pub struct RealPace(Instant);

impl Default for RealPace {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Pace for RealPace {
    fn monotonic(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }

    fn sleep(&self, secs: f64) {
        std::thread::sleep(Duration::try_from_secs_f64(secs).unwrap_or(Duration::ZERO));
    }
}

/// Whether the payload is an approved plan in a session not already in bypass. A rejection would
/// be cycled out of plan mode, worse than doing nothing; `plan` means something unmodelled
/// happened, since ExitPlanMode restores the earlier mode before this runs.
pub fn should_act(payload: &Map<String, Value>) -> bool {
    if payload.get("tool_name").and_then(Value::as_str) != Some(PLAN_TOOL) {
        return false;
    }
    if !payload.get("tool_response").and_then(Value::as_object).is_some_and(|r| r.contains_key("plan")) {
        return false;
    }
    !matches!(payload.get("permission_mode").and_then(Value::as_str), Some("bypassPermissions" | "plan"))
}

/// One `reflection_mode` call. Sends the hook's own pid: the gateway walks its ancestry to the
/// session, and `expect_session` makes reflection refuse a walk that climbed past it.
pub fn call_mode(hub: &dyn Hub, session_id: &str, timeout: f64) -> Result<Value, PostError> {
    let args = json!({"expect_session": session_id});
    let timeout = Duration::try_from_secs_f64(timeout.max(0.0)).unwrap_or(Duration::ZERO);
    let payload = hub.invoke("reflection_mode", &args, std::process::id(), timeout)?;
    let result = payload.get("result").cloned();
    Ok(if truthy(result.as_ref()) { result.unwrap_or_default() } else { json!({}) })
}

/// `~/.claude/awm-reflection-mode.log`: the whole answer to "it silently didn't happen".
pub fn log_path(home: &ClaudeHome) -> PathBuf {
    home.root.join("awm-reflection-mode.log")
}

/// Appends one stamped line to the log at `path`.
pub fn note(path: &Path, message: &str) {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    if let Ok(mut fh) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(fh, "{stamp} {message}");
    }
}

/// Calls `reflection_mode` until it switches, within [`DEADLINE_S`]. Retries a gateway that could
/// not be reached and a footer that read `unknown` (a modal, transient after an approval), never a
/// timeout: the walk a timed-out call started is still pressing Shift+Tab, and a second walk on
/// top of it steps past bypass.
pub fn ensure_bypass(
    session_id: &str,
    call: &mut dyn FnMut(&str, f64) -> Result<Value, PostError>,
    pace: &dyn Pace,
    note: &mut dyn FnMut(&str),
) {
    let deadline = pace.monotonic() + DEADLINE_S;
    let mut last: String;
    loop {
        let budget = HTTP_TIMEOUT_S.min(deadline - pace.monotonic());
        match call(session_id, budget) {
            Err(PostError::Status(code)) => last = format!("HTTP {code} from the gateway"),
            Err(PostError::Timeout) => {
                note(&format!(
                    "session {session_id}: the mode call timed out after {budget:.0}s and was not retried, \
                     because its walk may still be running"
                ));
                return;
            }
            Err(PostError::Failed(why)) => last = format!("could not reach the gateway: {why}"),
            Ok(result) => {
                let Some(result) = result.as_object() else { return };
                if truthy(result.get("ok")) {
                    return;
                }
                let why = [result.get("error"), result.get("reason")].into_iter().flatten().find(|v| truthy(Some(v)));
                last = match why {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => Value::Object(result.clone()).to_string(),
                };
                if result.get("mode").and_then(Value::as_str) != Some("unknown") {
                    break;
                }
            }
        }
        if deadline - pace.monotonic() < RETRY_GAP_S + MIN_ATTEMPT_S {
            break;
        }
        pace.sleep(RETRY_GAP_S);
    }
    note(&format!("session {session_id} not switched to bypass: {last}"));
}

/// `cch hook plan-mode` on a PostToolUse payload. Prints nothing: a PostToolUse hook's stdout is
/// parsed as a JSON control object. Runs synchronously, since detaching would reparent the hook
/// away from the session and break the ancestry walk.
pub fn plan_mode(input: &[u8], pace: &dyn Pace, ensure: impl FnOnce(&str)) -> Option<String> {
    let payload = object(input)?;
    let session_id = payload.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    if !should_act(&payload) {
        return None;
    }
    pace.sleep(SETTLE_S);
    ensure(session_id);
    None
}

/// The part of the prompt the user typed, without injected context.
pub fn spoken(prompt: Option<&Value>) -> String {
    let Some(Value::String(prompt)) = prompt else { return String::new() };
    const TAG: &str = "</system-reminder>";
    let tail = prompt.rfind(TAG).map_or(prompt.as_str(), |cut| &prompt[cut + TAG.len()..]);
    tail.trim().to_string()
}

/// Drops the name and records the intent in the job record at `path`, or leaves it exactly as it
/// is. Read, modify, write with no lock: the session writes the same file, so only the two keys
/// change between the read and the replace.
fn clear_name(path: &Path, intent: &str) {
    let Ok(bytes) = fs::read(path) else { return };
    let Ok(Value::Object(mut state)) = serde_json::from_slice::<Value>(&bytes) else { return };
    state.shift_remove("name");
    state.shift_remove("nameSource");
    // `??`, not `||`, merges this field back on every later write, so an empty string would
    // survive the whole session and the namer would never run.
    state.insert("intent".into(), Value::String(intent.into()));
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".state-{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = (|| -> io::Result<()> {
        let mut fh = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        fh.write_all(&serde_json::to_vec(&state).map_err(io::Error::other)?)?;
        drop(fh);
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

/// `cch hook name` on a UserPromptSubmit payload. Acts only while the pool ledger at `ledger`
/// says the session is `claimed`, and only on a person's first real request; it then marks the
/// session `kept`, so it fires once.
pub fn name(input: &[u8], job_dir: Option<&Path>, ledger: &Path) -> Option<String> {
    let payload = object(input)?;
    // Only a person at the composer, not a wake-up, a schedule or an SDK caller, titles a session.
    let source = payload.get("source");
    if truthy(source) && source.and_then(Value::as_str) != Some("user") {
        return None;
    }
    let prompt = spoken(payload.get("prompt"));
    // A slash command is not a request; Claude Code's own intent capture skips them too.
    if prompt.is_empty() || prompt.starts_with('/') {
        return None;
    }
    let job = job_dir.filter(|j| !j.as_os_str().is_empty())?;
    let id = ledger::key(payload.get("session_id")?.as_str()?)?;
    if ledger::load(ledger).get(&id) != Some(&Stage::Claimed) {
        return None;
    }
    let intent: String = prompt.chars().take(INTENT_MAX).collect();
    clear_name(&job.join("state.json"), &intent);
    let _ = ledger::set(ledger, &id, Stage::Kept);
    None
}

/// `$XDG_STATE_HOME/awm/cch/subagents`: one `<session id>.json` counter per session.
pub fn subagents_dir() -> PathBuf {
    state_home().join("awm").join("cch").join("subagents")
}

const PLUGIN: &str = "cch";

/// The hook names `cch hook <name>` accepts.
pub const HOOKS: [&str; 5] = ["brief", "plan-mode", "name", "subagent-cap", "report"];

/// Runs hook `name` on `input` against the real environment, and answers what it prints.
pub fn dispatch(name: &str, input: &[u8]) -> Option<String> {
    match name {
        "brief" => {
            let home = ClaudeHome::from_env();
            brief(input, &HttpHub::here(PLUGIN), &seen_dir(), || claude_pid(&home.sessions()))
        }
        "plan-mode" => {
            let pace = RealPace::default();
            let log = log_path(&ClaudeHome::from_env());
            let hub = HttpHub::here(PLUGIN);
            plan_mode(input, &pace, |sid| {
                ensure_bypass(sid, &mut |s, t| call_mode(&hub, s, t), &pace, &mut |m| note(&log, m))
            })
        }
        "name" => {
            let job = std::env::var_os("CLAUDE_JOB_DIR").map(PathBuf::from);
            self::name(input, job.as_deref(), &Paths::from_env().ledger_path())
        }
        "subagent-cap" => subagent_cap(&object(input)?, &AGENT_TOOLS, &subagents_dir(), epoch_now, || level(&HttpHub::here(PLUGIN))),
        "report" => {
            let payload = serde_json::from_slice(input).ok()?;
            crate::hook_report::handle(&HttpHub::here(PLUGIN), &ClaudeHome::from_env().root, &payload);
            None
        }
        _ => None,
    }
}

/// `cch hook <name>`.
pub fn main(name: Option<&str>) -> i32 {
    awm_harness::hooks::main(|input| dispatch(name?, input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::net::TcpListener;

    type Answer = Box<dyn Fn(&str, &Value) -> Result<Value, PostError>>;

    /// A [`Hub`] that records each call and answers from `answer`.
    struct FakeHub {
        calls: RefCell<Vec<(String, Value, u32, Duration)>>,
        answer: Answer,
    }

    impl FakeHub {
        fn new(answer: impl Fn(&str, &Value) -> Result<Value, PostError> + 'static) -> Self {
            Self { calls: RefCell::new(Vec::new()), answer: Box::new(answer) }
        }

    }

    impl Hub for FakeHub {
        fn invoke(&self, name: &str, args: &Value, caller_pid: u32, timeout: Duration) -> Result<Value, PostError> {
            self.calls.borrow_mut().push((name.into(), args.clone(), caller_pid, timeout));
            (self.answer)(name, args)
        }

        /// Recorded as `tool.verb`, apart from the agent route's `tool_verb`.
        fn call_as_plugin(&self, tool: &str, verb: &str, args: &Value, timeout: Duration) -> Result<Value, PostError> {
            let name = format!("{tool}.{verb}");
            self.calls.borrow_mut().push((name.clone(), args.clone(), 0, timeout));
            (self.answer)(&name, args)
        }
    }

    fn fire(hub: &FakeHub, seen: &Path, source: &str, session_id: &str) {
        let input = json!({"cwd": "/tmp", "source": source, "session_id": session_id}).to_string();
        assert_eq!(brief(input.as_bytes(), hub, seen, || Some(std::process::id())), None);
    }

    fn clears(hub: &FakeHub) -> Vec<Value> {
        hub.calls.borrow().iter().filter(|c| c.0 == "reflection_harness_event").map(|c| c.1.clone()).collect()
    }

    #[test]
    fn test_a_clear_reports_the_id_the_process_had_before() {
        let state = tempfile::tempdir().unwrap();
        let seen = state.path().join("awm/cch/session-start");
        let hub = FakeHub::new(|_, _| Ok(json!({})));
        let (old, new) = ("00000000-0000-4000-8000-000000000001", "00000000-0000-4000-8000-000000000002");
        fire(&hub, &seen, "startup", old);
        fire(&hub, &seen, "compact", old);
        assert!(clears(&hub).is_empty());
        fire(&hub, &seen, "clear", new);
        let parent = "cc00000000000040008000000000000001";
        assert_eq!(clears(&hub), vec![json!({"session_id": "cc00000000000040008000000000000002", "kind": "clear", "parent": parent})]);
        assert_eq!(hub.calls.borrow()[0].3, CLEAR_TIMEOUT);
        let ops: Vec<Value> = hub.calls.borrow().iter().filter(|c| c.0 == "operations.hook_session_clear").map(|c| c.1.clone()).collect();
        assert_eq!(ops, vec![json!({"session_id": "cc00000000000040008000000000000002", "parent": parent})], "a plugin's call names the new id beside parent");
        assert!(hub.calls.borrow().iter().all(|c| !c.0.starts_with("operations_")), "no hook verb takes the agent route");
    }

    fn payload(over: Value) -> Map<String, Value> {
        let mut base = json!({"hook_event_name": "PostToolUse", "tool_name": "ExitPlanMode",
            "session_id": "sid-1", "permission_mode": "acceptEdits",
            "tool_response": {"plan": "# a plan", "isAgent": false}});
        for (k, v) in over.as_object().unwrap() {
            base[k] = v.clone();
        }
        base.as_object().unwrap().clone()
    }

    #[test]
    fn test_an_approved_plan_is_acted_on() {
        assert!(should_act(&payload(json!({}))));
        assert!(should_act(&payload(json!({"permission_mode": "auto"}))));
        assert!(should_act(&payload(json!({"permission_mode": "default"}))));
    }

    #[test]
    fn test_a_rejected_plan_is_left_alone() {
        // Cycling the mode after a rejection would kick the session out of plan mode.
        assert!(!should_act(&payload(json!({"tool_response": {"status": "denied"}}))));
        assert!(!should_act(&payload(json!({"tool_response": "user rejected"}))));
        assert!(!should_act(&payload(json!({"tool_response": null}))));
    }

    /// A clock that moves only when slept on.
    #[derive(Default)]
    struct FakePace(Cell<f64>);

    impl Pace for FakePace {
        fn monotonic(&self) -> f64 {
            self.0.get()
        }

        fn sleep(&self, secs: f64) {
            self.0.set(self.0.get() + secs);
        }
    }

    fn covered_footer_is_retried(hosting: &str) {
        let pace = FakePace::default();
        let calls = RefCell::new(Vec::new());
        let results = [json!({"ok": false, "mode": "unknown", "hosting": hosting}), json!({"ok": true})];
        let mut call = |sid: &str, _t: f64| {
            calls.borrow_mut().push(sid.to_string());
            Ok(results[calls.borrow().len() - 1].clone())
        };
        ensure_bypass("sid-1", &mut call, &pace, &mut |m| panic!("logged: {m}"));
        assert_eq!(*calls.borrow(), ["sid-1", "sid-1"]);
    }

    #[test]
    fn test_a_covered_footer_is_retried_tmux() {
        covered_footer_is_retried("tmux");
    }

    fn timed_out_call_is_never_retried(call_once: &dyn Fn() -> Result<Value, PostError>) {
        // The walk a timed-out call started is still pressing keys on the server; a second walk
        // on top of it steps past bypass.
        let pace = FakePace::default();
        let (mut calls, mut logged) = (0, Vec::new());
        let mut call = |_: &str, _: f64| {
            calls += 1;
            call_once()
        };
        ensure_bypass("sid-1", &mut call, &pace, &mut |m| logged.push(m.to_string()));
        assert_eq!(calls, 1);
        assert_eq!(logged.len(), 1);
        assert!(logged[0].contains("not retried"));
    }

    #[test]
    fn test_a_timed_out_call_is_never_retried_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let hub = HttpHub::new(&format!("http://{}", listener.local_addr().unwrap()), PLUGIN);
        timed_out_call_is_never_retried(&|| call_mode(&hub, "sid-1", 0.2));
    }

    #[test]
    fn test_every_attempt_fits_inside_the_hook_budget() {
        // Claude Code kills the hook at its settings timeout, so a late attempt gets less.
        let pace = FakePace::default();
        let timeouts = RefCell::new(Vec::new());
        let mut call = |_: &str, t: f64| {
            timeouts.borrow_mut().push(t);
            pace.sleep(t);
            Err(PostError::Failed("connection refused".into()))
        };
        ensure_bypass("sid-1", &mut call, &pace, &mut |_| {});
        let timeouts = timeouts.borrow();
        assert!(timeouts.iter().sum::<f64>() + RETRY_GAP_S * (timeouts.len() as f64 - 1.0) <= DEADLINE_S);
    }

    #[test]
    fn test_main_writes_nothing_to_stdout() {
        // A PostToolUse hook's stdout is parsed as a JSON control object.
        let pace = FakePace::default();
        let ensured = RefCell::new(Vec::new());
        let input = Value::Object(payload(json!({}))).to_string();
        assert_eq!(plan_mode(input.as_bytes(), &pace, |sid| ensured.borrow_mut().push(sid.to_string())), None);
        assert_eq!(*ensured.borrow(), ["sid-1"]);
        assert_eq!(pace.monotonic(), SETTLE_S);
    }

    #[test]
    fn test_main_survives_junk_on_stdin() {
        let pace = FakePace::default();
        assert_eq!(plan_mode(b"not json", &pace, |_| panic!("acted on junk")), None);
        assert_eq!(dispatch("plan-mode", b"not json"), None);
    }
}
