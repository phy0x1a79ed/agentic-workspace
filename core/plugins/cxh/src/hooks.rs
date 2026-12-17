//! Codex's hooks: `cxh hook <name>` runs the shared bodies of `awm_harness::hooks`, and the
//! reconcile puts awm's entries into `$CODEX_HOME/hooks.json` and trusts them.
//!
//! Codex runs only hooks it trusts, and its flag that skips the check does nothing on
//! `app-server`. The trust is `hooks.state.<key>.trusted_hash` in `config.toml`, written through
//! `config/batchWrite`. Only awm's own entries get it: any other entry in the file stays untrusted.

use std::path::Path;

use awm_harness::contract::context::ContextAsk;
use awm_harness::hooks::cap::subagent_cap;
use awm_harness::hooks::hub::{level, HttpHub};
use awm_harness::hooks::install::{install, quoted, unknown, Entry, Hook};
use awm_harness::hooks::{epoch_now, payload as object, start};
use serde_json::{json, Map, Value};

use crate::paths::Paths;
use crate::rpc::Rpc;
use crate::store::r9;

pub const PLATFORM: &str = "cx";
const PLUGIN: &str = "cxh";
/// The tool that starts a subagent, as a Codex hook payload names it.
pub const AGENT_TOOLS: [&str; 1] = ["collaborationspawn_agent"];

fn command(paths: &Paths, name: &str) -> String {
    format!("{} hook {name} 2>/dev/null || true", quoted(&paths.cxh_bin().to_string_lossy()))
}

/// cxh's own hooks, as `(name, events as (event, matcher, timeout seconds))`.
type Own = (&'static str, &'static [(&'static str, Option<&'static str>, u64)]);
const OWN: [Own; 2] = [
    ("brief", &[("SessionStart", None, 6), ("UserPromptSubmit", None, 6)]),
    ("subagent-cap", &[("PreToolUse", Some("collaborationspawn_agent"), 5), ("SubagentStart", None, 5), ("SubagentStop", None, 5)]),
];

fn own(paths: &Paths) -> Vec<Hook> {
    OWN.iter()
        .map(|&(name, entries)| Hook {
            name: name.into(),
            command: command(paths, name),
            was: vec![format!("cxh\" hook {name} "), format!("cxh hook {name} ")],
            entries: [(
                PLATFORM.to_string(),
                entries
                    .iter()
                    .map(|&(event, matcher, timeout)| Entry { event: event.into(), matcher: matcher.map(str::to_string), timeout: Some(timeout), ..Entry::default() })
                    .collect(),
            )]
            .into(),
            ..Hook::default()
        })
        .collect()
}

/// The tracked hooks of this release. None on a checkout without them.
fn tracked(folder: &Path) -> Result<Vec<Hook>, String> {
    let table = folder.join("table.json");
    match std::fs::read(&table) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", table.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("{}: {e}", table.display())),
    }
}

/// What one reconcile did. It never fails: an error stops it and lands in `error`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Reconciled {
    pub changes: Vec<String>,
    /// How many of awm's entries got their trust written.
    pub trusted: usize,
    /// Entries no table accounts for. They are left alone and stay untrusted.
    pub unknown: Vec<String>,
    pub error: Option<String>,
}

/// Put awm's entries in `hooks.json` and trust them. Safe to repeat: a second run changes nothing.
pub async fn reconcile(paths: &Paths, rpc: &Rpc) -> Reconciled {
    let mut out = Reconciled::default();
    if let Err(e) = run(paths, rpc, &mut out).await {
        tracing::warn!("cxh: the hooks reconcile stopped: {e}");
        out.error = Some(e);
    }
    out
}

fn is_ours(hooks: &[Hook], cmd: &str) -> bool {
    let mut probe = Map::new();
    probe.insert("_".into(), json!([{"hooks": [{"command": cmd}]}]));
    unknown(&probe, hooks).is_empty()
}

async fn run(paths: &Paths, rpc: &Rpc, out: &mut Reconciled) -> Result<(), String> {
    let file = paths.home_dir().join("hooks.json");
    let fail = |e: std::io::Error| format!("{}: {e}", file.display());
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(fail(e)),
    };
    let mut doc: Map<String, Value> = match text.trim() {
        "" => Map::new(),
        t => match serde_json::from_str(t) {
            Ok(Value::Object(d)) => d,
            _ => return Err(format!("{} is not a JSON object", file.display())),
        },
    };
    let folder = paths.tracked_hooks();
    let mut hooks = own(paths);
    hooks.extend(tracked(&folder)?);
    let Value::Object(entries) = doc.entry("hooks").or_insert_with(|| json!({})) else {
        return Err("hooks.json `hooks` is not an object".into());
    };
    out.changes = install(entries, &hooks, PLATFORM, &folder.to_string_lossy())?;
    out.unknown = unknown(entries, &hooks);
    if !out.changes.is_empty() {
        std::fs::create_dir_all(paths.home_dir()).map_err(fail)?;
        if !text.is_empty() {
            let backup = paths.home_dir().join(format!("hooks.json.{}.cxh", epoch_now() as u64));
            std::fs::copy(&file, backup).map_err(fail)?;
        }
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&doc).expect("a map serializes")).map_err(fail)?;
        std::fs::rename(&tmp, &file).map_err(fail)?;
    }
    let listed = rpc.call("hooks/list", json!({"cwds": [paths.workspace]})).await.map_err(|e| format!("hooks/list: {e}"))?;
    let edits: Vec<Value> = listed["data"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["hooks"].as_array().into_iter().flatten())
        .filter(|h| h["source"] == "user" && h["trustStatus"] != "trusted")
        .filter(|h| h["command"].as_str().is_some_and(|c| is_ours(&hooks, c)))
        .filter_map(|h| {
            let (key, hash) = (h["key"].as_str()?, h["currentHash"].as_str()?);
            Some(json!({"keyPath": format!("hooks.state.\"{key}\".trusted_hash"), "value": hash, "mergeStrategy": "replace"}))
        })
        .collect();
    out.trusted = edits.len();
    if !edits.is_empty() {
        rpc.call("config/batchWrite", json!({"edits": edits, "reloadUserConfig": true}))
            .await
            .map_err(|e| format!("config/batchWrite: {e}"))?;
    }
    Ok(())
}

// --- the hooks themselves ------------------------------------------------------------------

fn field(p: &Map<String, Value>, k: &str) -> Option<String> {
    p.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn model_file(paths: &Paths, thread: &str) -> std::path::PathBuf {
    paths.hook_state_dir().join(format!("{}.model", thread.replace('/', "_")))
}

/// SessionStart: the scope's brief and the harness and model sections, on a start, a resume and
/// after a compact. UserPromptSubmit: the model sections alone, when the prompt's model is not the
/// one the session last read them for. Every Codex payload names the model, so a change through
/// awm or the terminal is seen on the next prompt.
pub fn brief(input: &[u8], hub: &dyn awm_harness::hooks::hub::Hub, paths: &Paths) -> Option<String> {
    let p = object(input)?;
    let thread = field(&p, "session_id")?;
    let event = field(&p, "hook_event_name")?;
    let model = field(&p, "model");
    let seen = model_file(paths, &thread);
    let before = std::fs::read_to_string(&seen).ok();
    let mut ask = ContextAsk { harness: PLATFORM.into(), model: model.clone(), cwd: field(&p, "cwd")?, session_id: r9(&thread), event: "start".into() };
    let (text, hook) = match event.as_str() {
        "SessionStart" => {
            if field(&p, "source").as_deref() == Some("compact") {
                ask.event = "compact".into();
            }
            (start::context(hub, &ask)?, "SessionStart")
        }
        // A model the sections were not fetched for: a change through awm or the terminal, or a start whose fetch failed.
        "UserPromptSubmit" if model.is_some() && before != model => {
            ask.event = "model".into();
            (start::sections(hub, &ask)?, "UserPromptSubmit")
        }
        _ => return None,
    };
    // Remember the model only once the session has the sections for it, so a failed fetch is tried again.
    if let Some(m) = &model {
        let _ = std::fs::create_dir_all(paths.hook_state_dir()).and_then(|()| std::fs::write(&seen, m));
    }
    Some(start::answer(hook, &text))
}

fn subagents_dir(paths: &Paths) -> std::path::PathBuf {
    paths.state_dir.join("subagents")
}

/// The calling session's key, so that the trust level the cap asks for is the session's own.
fn session_key(paths: &Paths, thread: &str) -> Option<String> {
    let rec: crate::store::Record = serde_json::from_slice(&std::fs::read(paths.sessions_dir().join(format!("{thread}.json"))).ok()?).ok()?;
    let keys = awm_harness::contract::keys::Keys::open(&paths.secret()).ok()?;
    Some(keys.sign(&rec.launch))
}

pub fn dispatch(name: &str, input: &[u8], paths: &Paths) -> Option<String> {
    let hub = HttpHub::here(PLUGIN);
    match name {
        "brief" => brief(input, &hub, paths),
        "subagent-cap" => {
            let p = object(input)?;
            if let Some(key) = field(&p, "session_id").and_then(|t| session_key(paths, &t)) {
                // A hook's process is a child of the Codex server, which no key names.
                std::env::set_var(awm_proto::native::SESSION_KEY_ENV, key);
            }
            subagent_cap(&p, &AGENT_TOOLS, &subagents_dir(paths), epoch_now, || level(&hub))
        }
        _ => None,
    }
}

pub fn main(name: Option<&str>) -> i32 {
    let paths = Paths::from_env();
    awm_harness::hooks::main(|input| dispatch(name?, input, &paths))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::fake;
    use std::sync::Arc;

    const HOOKS_S2: &str = include_str!("../../../../docs/cxh/probes/codex/s2-hooks-parallel.jsonl");

    /// The probe's `hooks/list` answer: eight user entries, none trusted yet.
    fn listed() -> Value {
        let line = HOOKS_S2
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|d| d["dir"] == "<" && d["msg"]["id"] == 2)
            .unwrap();
        line["msg"]["result"].clone()
    }

    #[tokio::test]
    async fn awms_entries_get_trust_and_a_foreign_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        std::fs::create_dir_all(paths.home_dir()).unwrap();
        let ours = command(&paths, "brief");
        let mut all = listed();
        let rows = all["data"][0]["hooks"].as_array_mut().unwrap();
        rows.truncate(3);
        rows[0]["command"] = json!(ours.clone());
        rows[1]["command"] = json!("python3 /somebody/elses.py");
        rows[2]["command"] = json!(ours);
        rows[2]["trustStatus"] = json!("trusted");
        let (key0, hash0) = (rows[0]["key"].clone(), rows[0]["currentHash"].clone());
        let answer: fake::Answer = Arc::new(move |m, _| match m {
            "initialize" => Ok(json!({"userAgent": "x/0.178.0"})),
            "hooks/list" => Ok(all.clone()),
            "config/batchWrite" => Ok(json!({"status": "ok"})),
            _ => Err(format!("unexpected {m}")),
        });
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        let srv = fake::serve(paths.socket(), answer);
        let rpc = Rpc::connect(&srv.socket).await.unwrap();
        let got = reconcile(&paths, &rpc).await;
        assert_eq!(got.error, None);
        assert_eq!(got.trusted, 1);
        let edits = srv.last("config/batchWrite").unwrap();
        assert_eq!(edits["edits"][0]["keyPath"], json!(format!("hooks.state.\"{}\".trusted_hash", key0.as_str().unwrap())));
        assert_eq!(edits["edits"][0]["value"], hash0);
        assert_eq!(edits["reloadUserConfig"], true);
        let file: Value = serde_json::from_slice(&std::fs::read(paths.home_dir().join("hooks.json")).unwrap()).unwrap();
        assert!(file["hooks"]["SessionStart"][0]["hooks"][0]["command"].as_str().unwrap().contains("cxh\" hook brief"));
        assert_eq!(file["hooks"]["PreToolUse"][0]["matcher"], "collaborationspawn_agent");
        assert_eq!(reconcile(&paths, &rpc).await.changes, Vec::<String>::new(), "a second run changes nothing");
    }

    /// The model is remembered only once its sections were fetched, so a fetch that failed is tried
    /// again on the next prompt.
    #[test]
    fn the_seen_model_is_written_only_after_the_sections_came_back() {
        use awm_harness::hooks::hub::{Hub, PostError};
        use std::cell::Cell;
        struct Loadout(Cell<bool>);
        impl Hub for Loadout {
            fn invoke(&self, _: &str, _: &Value, _: u32, _: std::time::Duration) -> Result<Value, PostError> {
                Err(PostError::Failed("no gateway".into()))
            }
            fn call_as_plugin(&self, tool: &str, _: &str, _: &Value, _: std::time::Duration) -> Result<Value, PostError> {
                match (tool, self.0.get()) {
                    ("loadout", true) => Ok(json!({"text": "the sections", "sections": []})),
                    _ => Err(PostError::Failed("down".into())),
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let start = json!({"session_id": "t1", "hook_event_name": "SessionStart", "model": "m", "cwd": "/w", "source": "startup"}).to_string();
        let hub = Loadout(Cell::new(false));
        assert_eq!(brief(start.as_bytes(), &hub, &paths), None);
        assert!(!model_file(&paths, "t1").exists(), "a failed fetch leaves no mark");
        hub.0.set(true);
        assert!(brief(start.as_bytes(), &hub, &paths).unwrap().contains("the sections"));
        assert_eq!(std::fs::read_to_string(model_file(&paths, "t1")).unwrap(), "m");
    }
}
