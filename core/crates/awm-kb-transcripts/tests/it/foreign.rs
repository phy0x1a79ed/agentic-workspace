//! Codex and DeepSeek transcripts reach the archive and search, and a harness that did not
//! answer is unknown, not idle. The lines are the shapes the harnesses write: a Codex rollout
//! file and the fork's `session.jsonl.zstd`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use awm_kb_transcripts::foreign::{Kind, Roots};
use awm_kb_transcripts::{BoxFut, Live};
use awm_sight::Sight;
use serde_json::{json, Value};

use crate::common::*;

const THREAD: &str = "01a12f8c-9d61-7da2-bc4f-3cd7a1115249";
const THREAD_R9: &str = "cx01a12f8c9d617da2bc4f3cd7a1115249";
const FORK: &str = "session-5bef7a49-fad6-45af-a2c9-4d8c2668f3e9";
const FORK_R9: &str = "ds5bef7a49fad645afa2c94d8c2668f3e9";
const CWD: &str = "/home/tony/agentic_workspace/projects/awm/cxh";
const SLUG: &str = "-home-tony-agentic-workspace-projects-awm-cxh";

type Answer = Result<HashSet<String>, String>;

struct PerKind {
    claude: Answer,
    codex: Answer,
    deepseek: Answer,
}

impl Live for PerKind {
    fn session_ids(&self) -> BoxFut<'_, Answer> {
        let out = self.claude.clone();
        Box::pin(async move { out })
    }
    fn harness_ids(&self, kind: Kind) -> BoxFut<'_, Answer> {
        let out = if kind == Kind::Codex { self.codex.clone() } else { self.deepseek.clone() };
        Box::pin(async move { out })
    }
}

fn none() -> Answer {
    Ok(HashSet::new())
}

fn rollout(thread: &str, said: &str) -> String {
    [
        json!({"timestamp": "2026-10-12T09:58:47.311Z", "ordinal": 0, "type": "session_meta", "payload": {"id": thread, "cwd": CWD, "originator": "codex-tui"}}),
        json!({"timestamp": "2026-10-12T09:58:47.573Z", "ordinal": 2, "type": "response_item", "payload": {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "a secret instruction block"}]}}),
        json!({"timestamp": "2026-10-12T09:58:47.610Z", "ordinal": 9, "type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "UserMessage", "content": [{"type": "text", "text": said}]}}}),
        json!({"timestamp": "2026-10-12T09:58:50.230Z", "ordinal": 12, "type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "AgentMessage", "content": [{"type": "Text", "text": "I will review the journal first"}]}}}),
        json!({"timestamp": "2026-10-12T09:58:52.267Z", "ordinal": 19, "type": "event_msg", "payload": {"type": "token_count", "info": {}}}),
    ]
    .iter()
    .map(|l| format!("{l}\n"))
    .collect()
}

fn fork_events(said: &str) -> String {
    [
        json!({"type": "session", "version": 0, "id": FORK, "createdAt": 1787359045356_i64, "cwd": CWD, "agentPreset": "standard"}),
        json!({"type": "permission/preset", "seq": 0, "time": 1787359045468_i64, "data": {"preset": "workspace-write"}}),
        json!({"type": "user/message", "seq": 8, "time": 1787359046000_i64, "data": {"content": [{"type": "text", "text": said}], "role": "user"}, "surfaceOp": "append"}),
        json!({"type": "assistant/message", "seq": 40, "time": 1787359050000_i64, "data": {"message": {"role": "assistant", "content": [{"type": "reasoning", "text": "private musings"}, {"type": "text", "text": "the todo list is written"}]}}}),
    ]
    .iter()
    .map(|l| format!("{l}\n"))
    .collect()
}

struct Harnesses {
    rig: Rig,
    codex: PathBuf,
    fork: PathBuf,
}

fn put_codex(h: &Harnesses, thread: &str, said: &str, days: f64) -> PathBuf {
    let path = h.codex.join(format!("sessions/2026/10/12/rollout-2026-10-12T02-58-26-{thread}.jsonl"));
    write(&path, &rollout(thread, said), days);
    path
}

fn put_fork(h: &Harnesses, said: &str, days: f64) -> PathBuf {
    let path = h.fork.join(format!("sessions/--home-tony-agentic_workspace-projects-awm-cxh--/{FORK}/session.jsonl.zstd"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, zstd::encode_all(fork_events(said).as_bytes(), 0).unwrap()).unwrap();
    age(&path, days);
    path
}

fn harnesses(live: PerKind) -> Harnesses {
    let mut rig = rig();
    let (codex, fork) = (rig.dir.path().join("codex"), rig.dir.path().join("fork"));
    rig.app.live = Box::new(live);
    rig.app.roots = Roots { codex: Some(codex.clone()), deepseek: Some(fork.clone()) };
    Harnesses { rig, codex, fork }
}

fn copy(h: &Harnesses, id: &str) -> PathBuf {
    h.rig.archive().join(SLUG).join(format!("{id}.jsonl.gz"))
}

fn names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

/// The sweep deletes Claude files after archiving, so each harness's silence must hold back
/// its own files and no one else's.
#[tokio::test]
async fn a_silent_harness_keeps_everything_and_the_others_go_on() {
    let h = harnesses(PerKind { claude: none(), codex: Err("harness-cx did not answer live_session_ids: down".into()), deepseek: none() });
    make_session(&h.rig.projects(), "proj", "sess", 30.0, true, true);
    let thread = put_codex(&h, THREAD, "summarise the plan", 30.0);
    let fork = put_fork(&h, "write a todo list", 30.0);

    let out = h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();

    assert!(!h.rig.projects().join("proj/sess.jsonl").exists(), "the answering harness is swept");
    assert!(thread.exists() && !copy(&h, THREAD_R9).exists(), "no answer: not copied, not deleted");
    assert!(out["foreign"]["codex"]["skipped"].as_str().unwrap().contains("did not answer"), "{out}");
    assert!(fork.exists() && copy(&h, FORK_R9).exists(), "a Codex outage leaves DeepSeek alone, and the originals stay");
    assert_eq!(out["foreign"]["deepseek"]["copied"], 1);
}

#[tokio::test]
async fn a_silent_claude_harness_stops_the_whole_sweep() {
    let h = harnesses(PerKind { claude: Err("cch did not answer live_session_ids: down".into()), codex: none(), deepseek: none() });
    make_session(&h.rig.projects(), "proj", "sess", 30.0, true, true);
    put_codex(&h, THREAD, "summarise the plan", 30.0);
    assert!(h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.is_err());
    assert!(h.rig.projects().join("proj/sess.jsonl").exists() && !copy(&h, THREAD_R9).exists());
}

#[tokio::test]
async fn a_live_or_fresh_session_waits() {
    let h = harnesses(PerKind { claude: none(), codex: Ok(HashSet::from([THREAD.to_string()])), deepseek: none() });
    put_codex(&h, THREAD, "still running", 30.0);
    put_codex(&h, "01a12f8c-0000-7da2-bc4f-3cd7a1115249", "just now", 0.0);
    let out = h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();
    assert_eq!((out["foreign"]["codex"]["busy"].clone(), out["foreign"]["codex"]["copied"].clone()), (json!(2), json!(0)), "{out}");
    assert!(names(&h.rig.archive()).is_empty());
}

/// A Codex and a DeepSeek transcript are found by search, under the session's R9 id, and what
/// the model thought or was told is not text a person said.
#[tokio::test]
async fn codex_and_deepseek_transcripts_are_searchable() {
    let h = harnesses(PerKind { claude: none(), codex: none(), deepseek: none() });
    put_codex(&h, THREAD, "summarise the plan for the kangaroo release", 30.0);
    put_fork(&h, "write a todo list for the wombat release", 30.0);
    h.rig.start().await;
    h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();

    let hits = |v: Value| v["hits"].as_array().unwrap().iter().map(|h| h["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let q = |words: &str| json!({"query": words});
    assert_eq!(hits(h.rig.app.query(&q("kangaroo release"), &Sight::service()).await.unwrap()), [format!("{THREAD_R9}:1")]);
    assert_eq!(hits(h.rig.app.query(&q("wombat release"), &Sight::service()).await.unwrap()), [format!("{FORK_R9}:1")]);
    assert_eq!(hits(h.rig.app.query(&q("todo list is written"), &Sight::service()).await.unwrap()), [format!("{FORK_R9}:2")]);
    assert!(hits(h.rig.app.query(&q("secret instruction"), &Sight::service()).await.unwrap()).is_empty());
    assert!(hits(h.rig.app.query(&q("private musings"), &Sight::service()).await.unwrap()).is_empty());
    let found = h.rig.app.search(&json!({"pattern": "journal first", "project": "awm-cxh"}), &Sight::service()).await.unwrap();
    assert_eq!(found["hits"][0]["project"], SLUG);
}

/// A resumed session writes again: its copy is made again, from the newer source.
#[tokio::test]
async fn a_session_that_grew_is_copied_again() {
    let h = harnesses(PerKind { claude: none(), codex: none(), deepseek: none() });
    let path = put_codex(&h, THREAD, "first words", 30.0);
    h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();
    let again = h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();
    assert_eq!(again["foreign"]["codex"]["current"], 1);
    write(&path, &rollout(THREAD, "second words"), 10.0);
    let grown = h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();
    assert_eq!(grown["foreign"]["codex"]["copied"], 1);
    assert!(gunzip(&copy(&h, THREAD_R9)).contains("second words"));
}

/// A prune deletes the copy, and the source stays: the next sweep must not copy it back until
/// the source changes.
#[tokio::test]
async fn a_pruned_copy_stays_pruned_until_its_source_grows() {
    let h = harnesses(PerKind { claude: none(), codex: none(), deepseek: none() });
    let path = put_codex(&h, THREAD, "first words", 30.0);
    h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();
    assert!(copy(&h, THREAD_R9).exists());

    let pruned = h.rig.app.prune(&json!({"days": 1, "dry_run": false}), &Sight::service()).await.unwrap();
    assert_eq!(pruned["sessions"], 1);
    assert!(!copy(&h, THREAD_R9).exists() && path.exists());
    let again = h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();
    assert_eq!((again["foreign"]["codex"]["copied"].clone(), again["foreign"]["codex"]["current"].clone()), (json!(0), json!(1)));
    assert!(!copy(&h, THREAD_R9).exists());

    write(&path, &rollout(THREAD, "second words"), 10.0);
    let grown = h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();
    assert_eq!(grown["foreign"]["codex"]["copied"], 1);
    assert!(copy(&h, THREAD_R9).exists());
}

/// Restoring would hand Claude Code a session it cannot resume, so it is refused by name.
#[tokio::test]
async fn a_mirrored_session_is_not_restored_into_claudes_tree() {
    let h = harnesses(PerKind { claude: none(), codex: none(), deepseek: none() });
    put_codex(&h, THREAD, "first words", 30.0);
    put_fork(&h, "write a todo list", 30.0);
    h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();
    for (id, who) in [(THREAD_R9, "codex"), (FORK_R9, "deepseek")] {
        let e = h.rig.app.restore(&json!({"project": SLUG, "session": id}), &Sight::service()).await.unwrap_err();
        assert!(e.message.contains(who) && e.message.contains("original is in the harness's own store"), "{}", e.message);
    }
    assert!(names(&h.rig.projects()).is_empty());
}

/// The veil reads the folders from the lines, so the archive must show every folder a moved
/// session worked in.
#[tokio::test]
async fn a_moved_session_keeps_every_folder_it_worked_in() {
    let h = harnesses(PerKind { claude: none(), codex: none(), deepseek: none() });
    let path = put_codex(&h, THREAD, "summarise the plan", 30.0);
    let moved = [
        json!({"type": "turn_context", "payload": {"cwd": "/private/x"}}),
        json!({"timestamp": "2026-10-12T10:00:00.000Z", "type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "AgentMessage", "content": [{"type": "Text", "text": "now elsewhere"}]}}}),
    ];
    write(&path, &(rollout(THREAD, "summarise the plan") + &moved.iter().map(|l| format!("{l}\n")).collect::<String>()), 30.0);
    put_fork(&h, "write a todo list", 30.0);
    let left = json!({"session_id": FORK, "from": "/private/y", "to": CWD, "at": 1787359048000_i64});
    std::fs::write(h.fork.join("awm-moves.jsonl"), format!("{left}\n")).unwrap();

    h.rig.app.sweep(&json!({}), &Sight::service(), "manual").await.unwrap();

    let folders = |id: &str| -> Vec<String> {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(std::fs::File::open(copy(&h, id)).unwrap()), &mut text).unwrap();
        text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["cwd"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(folders(THREAD_R9), [CWD, CWD, "/private/x"]);
    assert_eq!(folders(FORK_R9), ["/private/y", CWD]);
}
