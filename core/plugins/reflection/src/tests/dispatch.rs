//! `tests/test_reflection_dispatch.py`, one Rust test per Python test: reflection against fake
//! harness plugins, the contract seen from reflection's side. A parametrized Python test runs
//! each of its cases here.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::fake::*;
use crate::caller::Frame;
use crate::providers::Provider;
use crate::surface::specs;

async fn no_wake(_row: Value) -> Result<Value, String> {
    panic!("woke a waiter")
}

fn ok(v: &Value) -> bool {
    v["ok"] == json!(true)
}

fn refused(v: &Value) -> bool {
    v["ok"] == json!(false)
}

fn error(v: &Value) -> String {
    v["error"].as_str().unwrap_or_default().to_string()
}

fn reason(v: &Value) -> String {
    v["reason"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn test_every_published_verb_has_a_handler_and_a_reflection_name() {
    let fx = Fx::new();
    let table: Value = serde_json::from_str(include_str!("../surface.json")).unwrap();
    for f in table["functions"].as_array().unwrap() {
        assert_eq!(f["tool"], json!(format!("reflection_{}", f["name"].as_str().unwrap())), "{f}");
    }
    for s in specs() {
        let out = fx.run(&s.verb, json!({})).await;
        assert!(!error(&out).starts_with("unknown verb"), "{}: {out}", s.verb);
    }
}

#[tokio::test]
async fn test_message_self_goes_to_the_harness_that_owns_the_caller() {
    let fx = Fx::new();
    let out = fx.run_me("message_self", json!({"text": "/compact", "followup": "go on"})).await;
    assert!(ok(&out) && out["ticket"] == "t-1", "{out}");
    let (verb, args) = fx.cc().last();
    assert!(verb == "send" && args["session_id"] == json!(my_id()) && args["submit"] == true, "{args}");
    assert!(fx.ds().verbs().is_empty());
    let tickets = fx.app.open_tickets().await;
    assert_eq!(tickets.len(), 1);
    assert_eq!((tickets[0]["session_id"].as_str(), tickets[0]["tool"].as_str()), (Some(my_id().as_str()), Some("harness-cc")));
}

#[tokio::test]
async fn test_a_caller_no_harness_owns_is_refused() {
    let fx = Fx::new();
    let out = fx.app.handle("compact", &Frame { session_id: Some(third()), ..Frame::default() }, &json!({})).await;
    assert!(refused(&out) && error(&out).contains(&third()), "{out}");
    assert!(!fx.cc().verbs().contains(&"compact".to_string()));
}

#[tokio::test]
async fn test_a_call_with_no_calling_session_is_refused() {
    let fx = Fx::new();
    let out = fx.run("compact", json!({})).await;
    assert!(refused(&out) && error(&out).contains("could not tell which session"), "{out}");
}

#[tokio::test]
async fn test_a_name_two_harnesses_answer_to_is_refused() {
    let fx = Fx::new();
    fx.ds().set("d1", json!({"session_id": format!("ds{}", "b".repeat(32)), "name": "me"}));
    let out = fx.run_me("interrupt", json!({"to": {"name": "me"}})).await;
    assert!(refused(&out) && error(&out).contains(&my_id()) && error(&out).contains(&"b".repeat(32)), "{out}");
}

#[tokio::test]
async fn test_a_call_from_a_peer_does_not_fan_out_again() {
    let fx = Fx::new();
    fx.set_peers(&["altair"]);
    let out = fx.run("message", json!({"to": {"name": "nobody"}, "text": "hi"})).await;
    assert!(error(&out).contains("no session on this node"), "{out}");
    assert!(fx.gw().peer_calls().is_empty(), "fanned out");
}

#[tokio::test]
async fn test_a_peer_inside_to_says_where_it_goes() {
    let fx = Fx::new();
    let out = fx.run("message", json!({"to": {"id": other(), "node": "altair"}, "text": "hi"})).await;
    assert!(reason(&out).contains("node goes beside verb, not inside to"), "{out}");
}

/// Only a session a harness recorded, by hand with no level, reads trusted (R103 item 2).
#[tokio::test]
async fn test_a_session_no_harness_knows_reads_untrusted() {
    let fx = Fx::new();
    assert_eq!(fx.app.level(&json!({"session_id": my_id(), "known": false})).await, "trusted");
    fx.cc().answer("status", json!({"ok": false, "reason": "no such session"}));
    assert_eq!(fx.app.level(&json!({"session_id": format!("cc{}", "9".repeat(32)), "known": false})).await, "untrusted");
    assert_eq!(fx.app.level(&json!({"known": false})).await, "trusted", "a caller that is no session");
}

#[tokio::test]
async fn test_start_other_passes_the_spec_through_and_records_trust() {
    let fx = Fx::new();
    let out = fx
        .run_me("start_other", json!({"project": "awm", "scope": "x",
                                    "trust": "cooperative", "name": "ana"}))
        .await;
    let starts = fx.cc().calls_of("start");
    assert_eq!(starts.len(), 1);
    assert!(starts[0]["name"] == "ana" && starts[0].get("pid").is_none(), "{}", starts[0]);
    assert_eq!(out["trust"], "cooperative", "{out}");
    assert_eq!(fx.app.level(&json!({"session_id": new_id(), "known": false})).await, "cooperative");
    assert!(fx.trust_file().await[new_id()]["origin"].as_str().unwrap().starts_with("session:"));
}

#[tokio::test]
async fn test_a_clear_event_records_the_old_session_as_the_parent() {
    let fx = Fx::new();
    let old = "cc0e380e380e380e380e380e380e380e38";
    let new = format!("cc{}", "2".repeat(32));
    let out = fx.run("harness_event", json!({"session_id": new, "kind": "clear", "parent": old})).await;
    assert_eq!(out, json!({"ok": true, "recorded": true}));
    assert_eq!(fx.links(), [(new.clone(), my_id(), "clear".to_string())]);
    assert!(refused(&fx.run("harness_event", json!({"session_id": new, "kind": "clear"})).await));
}

#[tokio::test]
async fn test_an_isolated_start_is_untrusted_unless_trust_is_named() {
    let fx = Fx::new();
    let out = fx.run_me("start_other", json!({"project": "awm", "scope": "x", "isolated": true})).await;
    assert_eq!(fx.cc().calls_of("start")[0]["isolated"], true);
    assert_eq!(out["trust"], "untrusted");
}

#[tokio::test]
async fn test_a_start_above_the_callers_trust_is_refused() {
    let fx = Fx::new();
    fx.app.record_trust(&my_id(), "cooperative", "test").await;
    let out = fx.run_me("start_other", json!({"project": "awm", "scope": "x", "trust": "trusted"})).await;
    assert!(refused(&out) && error(&out).contains("cannot start a trusted session"), "{out}");
    assert!(!fx.cc().verbs().contains(&"start".to_string()));
}

#[tokio::test]
async fn test_a_steer_the_callers_trust_forbids_is_refused() {
    let fx = Fx::new();
    fx.cc().set("j2", peer_row());
    fx.deny_steers("no");
    let out = fx.run_me("interrupt", json!({"to": {"id": other()}})).await;
    assert_eq!(out, json!({"ok": false, "error": "no"}));
    assert!(!fx.cc().verbs().contains(&"interrupt".to_string()));
}

#[tokio::test]
async fn test_a_trusted_sessions_stop_of_another_session_still_runs_the_check() {
    for verb in ["stop", "stop_other"] {
        let fx = Fx::new();
        fx.cc().set("j2", peer_row());
        fx.deny_steers("no");
        let out = fx.run_me(verb, json!({"to": {"id": other()}, "confirm": true})).await;
        assert_eq!(out, json!({"ok": false, "error": "no"}), "{verb}");
        assert_eq!(fx.asked(), [("trusted".to_string(), verb.to_string(), Some("trusted".to_string()))]);
        assert!(!fx.cc().verbs().contains(&"stop".to_string()));
    }
}

#[tokio::test]
async fn test_a_caller_on_another_node_steers_at_the_level_its_call_carries() {
    for (trust, allowed) in [(Some("trusted"), true), (Some("cooperative"), false), (Some("bogus"), false), (None, false)] {
        let fx = Fx::new();
        fx.cc().set("j2", peer_row());
        let far = Frame { session_id: Some(new_id()), node: Some("far".into()), remote: true, trust: trust.map(str::to_string), ..Frame::default() };
        let out = fx.app.handle("stop_other", &far, &json!({"to": {"id": other()}, "confirm": true})).await;
        assert_eq!(ok(&out), allowed, "{trust:?}: {out}");
        assert_eq!(fx.cc().verbs().contains(&"stop".to_string()), allowed, "{trust:?}");
    }
    let fx = Fx::new();
    let far = Frame { session_id: Some(new_id()), node: Some("far".into()), remote: true, trust: Some("cooperative".into()), ..Frame::default() };
    let out = fx.app.handle("start_other", &far, &json!({"project": "awm", "scope": "x", "trust": "trusted"})).await;
    assert!(refused(&out) && error(&out).contains("cannot start a trusted session"), "{out}");
}

#[tokio::test]
async fn test_cd_claims_the_new_scope_and_releases_the_old() {
    let fx = Fx::new();
    *fx.gw().scope_fixed.lock().unwrap() = Some(json!({"ok": true, "claimed": true}));
    let out = fx.run_me("cd", json!({"path": "/w/projects/awm/new"})).await;
    assert!(ok(&out) && out["claim"]["claimed"] == true, "{out}");
    let calls = fx.gw().calls_to("scope");
    assert_eq!(calls.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["claim", "release"]);
    assert!(calls[0].1["scope"] == "new" && calls[1].1["scope"] == "old");
    assert_eq!(fx.cc().last(), ("set".to_string(), json!({"session_id": my_id(), "cwd": "/w/projects/awm/new"})));
}

#[tokio::test]
async fn test_a_background_session_does_not_move_into_a_held_scope() {
    let fx = Fx::new();
    *fx.gw().scope_fixed.lock().unwrap() = Some(json!({"ok": false, "claimed": false, "holder": "cc99"}));
    let out = fx.run_me("cd", json!({"path": "/w/projects/awm/new"})).await;
    assert!(refused(&out) && reason(&out).contains("cc99"), "{out}");
    assert!(!fx.cc().verbs().contains(&"set".to_string()));
}

#[tokio::test]
async fn test_a_lost_event_raises_the_alarm_and_closes_its_ticket() {
    let fx = Fx::new();
    fx.run_me("compact", json!({"followup": "go on"})).await;
    let out = fx.run("harness_event", json!({"session_id": my_id(), "ticket": "t-1", "kind": "lost", "reason": "worker swapped twice"})).await;
    assert!(ok(&out) && out["alarm"]["journal"] == true, "{out}");
    assert!(fx.app.open_tickets().await.is_empty());
    let lost = fx.app.recent_lost().await;
    assert_eq!(lost.len(), 1);
    assert!(lost[0]["reason"] == "worker swapped twice" && lost[0]["command"] == "/compact", "{}", lost[0]);
    let posts = fx.posts();
    assert_eq!(posts.len(), 1);
    assert_eq!((&posts[0]["project"], &posts[0]["scope"]), (&json!("awm"), &json!("old")));
    fx.app.settle().await;
}

#[tokio::test]
async fn test_an_event_that_beats_its_ticket_keeps_it_closed() {
    let fx = Fx::new();
    fx.run("harness_event", json!({"session_id": my_id(), "ticket": "t-1", "kind": "done"})).await;
    fx.app.settle().await;
    fx.run_me("compact", json!({"followup": "go on"})).await;
    assert!(fx.app.open_tickets().await.is_empty());
}

#[tokio::test]
async fn test_the_sweep_alarms_only_for_a_ticket_its_plugin_dropped() {
    use crate::ledger::Ticket;
    let fx = Fx::new();
    for t in ["held", "dropped", "unasked"] {
        let tool = if t == "unasked" { "harness-ds" } else { "harness-cc" };
        let ticket = Ticket { ticket: t.into(), session_id: my_id(), tool: tool.into(), command: "/compact".into(), followup: "go on".into(), ..Ticket::default() };
        fx.app.open_ticket(&ticket).await;
    }
    let later = 10_i64.pow(13);
    let held = |tool: String| async move { (tool == "harness-cc").then(|| vec!["held".to_string()]) };
    assert_eq!(fx.app.sweep(held, later).await, ["dropped"]);
    let open: BTreeSet<String> = fx.app.open_tickets().await.iter().map(|t| t["ticket"].as_str().unwrap().to_string()).collect();
    assert_eq!(open, BTreeSet::from(["held".to_string(), "unasked".to_string()]));
    assert!(fx.app.recent_lost().await[0]["reason"].as_str().unwrap().contains("no longer holds"));
}

#[tokio::test]
async fn test_a_failure_is_logged_without_the_callers_text() {
    let logs = Captured::default();
    let _guard = logs.install();
    let fx = Fx::new();
    fx.cc().clear();
    fx.run_me("message_self", json!({"text": "secret words"})).await;
    let text = logs.text();
    assert!(!text.contains("secret words"), "{text}");
    assert!(text.contains(&format!("message_self failed for caller {}", my_id())), "{text}");
}

/// No provider is named in reflection: the table lists them, each says its code.
#[tokio::test]
async fn test_the_providers_come_from_the_live_contract_table() {
    let fx = Fx::new();
    *fx.gw().rows.lock().unwrap() = Some(Ok(vec![
        json!({"name": "harness-cc", "major": 1, "plugin": "cch", "node": null}),
        json!({"name": "harness-ds", "major": 2, "plugin": "dsh", "node": null}),
        json!({"name": "harness-x", "major": 1, "plugin": "x", "node": "altair"}),
    ]));
    {
        let mut codes = fx.gw().codes.lock().unwrap();
        codes.remove("harness-ds");
        codes.insert("harness-x".into(), "ds".into());
    }
    assert_eq!(fx.app.providers().await, [Provider::new("harness-cc", Some("cc"), None), Provider::new("harness-x", Some("ds"), Some("altair"))]);
    assert_eq!(fx.gw().table_reads.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(crate::providers::CONTRACT, "harness@1");
}

// --- wait (sessions.md R51) -----------------------------------------------------

#[tokio::test]
async fn test_wait_records_the_wait_then_stops_the_caller_keeping_its_conversation() {
    let fx = Fx::new();
    let out = fx.run_me("wait", json!({"until": [other()]})).await;
    assert!(ok(&out) && out["waiting"] == true, "{out}");
    assert_eq!(fx.cc().last(), ("stop".to_string(), json!({"session_id": my_id(), "keep": true, "confirm": true})));
    let waits = fx.run("waits", json!({})).await["waits"].clone();
    assert_eq!(waits.as_array().unwrap().len(), 1);
    let row = &waits[0];
    assert_eq!((&row["session_id"], &row["until"], &row["kept"]), (&json!(my_id()), &json!([other()]), &json!(true)));
    assert_eq!((&row["project"], &row["scope"]), (&json!("awm"), &json!("old")));
}

#[tokio::test]
async fn test_a_wait_whose_stop_fails_is_not_left_behind() {
    let fx = Fx::new();
    fx.cc().answer("stop", json!({"ok": false, "reason": "claude stop failed"}));
    let out = fx.run_me("wait", json!({"until": [other()]})).await;
    assert!(refused(&out));
    assert_eq!(fx.run("waits", json!({})).await["waits"], json!([]));
}

#[tokio::test]
async fn test_the_last_retire_resumes_the_waiter_with_the_wake_line() {
    let fx = Fx::new();
    fx.run_me("wait", json!({"until": [other(), third()]})).await;
    fx.cc().set("w2", json!({"session_id": other(), "name": "w2"}));
    fx.cc().answer("stop", json!({"ok": true, "session_id": other()}));
    assert_eq!(fx.run("stop", json!({"to": {"id": other()}})).await["woken"], json!([]));
    assert!(!fx.cc().verbs().contains(&"resume".to_string()));
    assert_eq!(fx.run("waits", json!({})).await["waits"][0]["retired"], json!([other()]));
    fx.cc().answer("stop", json!({"ok": true, "session_id": third()}));
    assert_eq!(fx.run("stop", json!({"to": {"id": third()}})).await["woken"], json!([my_id()]));
    let (verb, args) = fx.cc().last();
    assert!(verb == "resume" && args["session_id"] == my_id() && args["prompt"].as_str().unwrap().contains(&other()), "{args}");
    assert_eq!(fx.run("waits", json!({})).await["waits"], json!([]));
    fx.app.settle().await;
}

#[tokio::test]
async fn test_a_failed_wake_raises_an_alarm_and_keeps_the_wait() {
    let fx = Fx::new();
    fx.run_me("wait", json!({"until": [other()]})).await;
    fx.cc().answer("resume", json!({"ok": false, "reason": "no transcript"}));
    assert_eq!(fx.run("retired", json!({"session_id": other()})).await["woken"], json!([]));
    assert!(fx.app.recent_lost().await[0]["reason"].as_str().unwrap().contains("no transcript"));
    assert_eq!(fx.run("waits", json!({})).await["waits"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn test_the_start_check_alarms_once_for_a_lost_session() {
    let fx = Fx::new();
    fx.run_me("wait", json!({"until": [other(), third()]})).await;
    let (o, t) = (other(), third());
    let state = |sid: String| {
        let (o, t) = (o.clone(), t.clone());
        async move {
            if sid == o {
                Some("gone".to_string())
            } else if sid == t {
                Some("live".to_string())
            } else {
                None
            }
        }
    };
    let lost = fx.app.check_waits(state, |_ids| async { vec![] }, no_wake).await;
    assert_eq!(lost, [other()]);
    assert!(fx.app.recent_lost().await[0]["reason"].as_str().unwrap().contains(&other()));
    assert_eq!(fx.run("waits", json!({})).await["waits"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn test_the_start_check_counts_a_retire_it_missed() {
    let fx = Fx::new();
    fx.run_me("wait", json!({"until": [other()]})).await;
    let woke = Arc::new(Mutex::new(vec![]));
    let w = woke.clone();
    let wake = move |row: Value| {
        w.lock().unwrap().push(row["session_id"].as_str().unwrap().to_string());
        async { Ok(json!({"ok": true})) }
    };
    let o = other();
    let state = |_sid: String| async { panic!("asked") };
    fx.app.check_waits(state, move |_ids| {
        let o = o.clone();
        async move { vec![o] }
    }, wake).await;
    assert_eq!(*woke.lock().unwrap(), [my_id()]);
    assert_eq!(fx.run("waits", json!({})).await["waits"], json!([]));
}

#[tokio::test]
async fn test_session_of_gives_the_gate_the_mode_and_the_trust() {
    let fx = Fx::new();
    let mut me = fx.cc().row("j1").unwrap();
    me["mode"] = json!("worker");
    fx.cc().set("j1", me);
    let out = fx.run("session_of", json!({"pid": ME})).await;
    assert!(out["known"] == true && out["session_id"] == json!(my_id()), "{out}");
    assert_eq!((&out["mode"], &out["trust"]), (&json!("worker"), &json!("trusted")));
}

/// Tony's own terminal sessions have no ledger entry: the gateway must not lock them out now
/// that a failed lookup is untrusted (fleet.md R103 item 2).
#[tokio::test]
async fn test_a_hand_started_session_reads_as_trusted_and_a_recorded_one_keeps_its_level() {
    let fx = Fx::new();
    assert_eq!(fx.run("session_of", json!({"pid": ME})).await["trust"], "trusted");
    fx.app.record_trust(&my_id(), "cooperative", "test").await;
    assert_eq!(fx.run("session_of", json!({"pid": ME})).await["trust"], "cooperative");
}

#[tokio::test]
async fn test_a_start_into_a_held_scope_is_refused_before_it_launches() {
    let fx = Fx::new();
    fx.gw().use_claims();
    fx.run_me("start_other", json!({"project": "awm", "scope": "x"})).await;
    let starts = fx.cc().calls_of("start").len();
    let out = fx.run_me("start_other", json!({"project": "awm", "scope": "x", "name": "two"})).await;
    assert!(refused(&out) && reason(&out).contains(&new_id()), "{out}");
    assert_eq!(fx.cc().calls_of("start").len(), starts);
}

#[tokio::test]
async fn test_a_start_that_loses_the_claim_stops_the_new_session() {
    let fx = Fx::new();
    fx.gw().use_claims();
    fx.gw().with_claims(|c| {
        c.unlisted = true;
        c.hold("awm", "x", json!({"session_id": format!("cc{}", "9".repeat(32)), "pid": 1}));
    });
    let out = fx.run_me("start_other", json!({"project": "awm", "scope": "x"})).await;
    assert!(refused(&out) && out["stopped"] == json!(new_id()), "{out}");
    let (verb, args) = fx.cc().last();
    assert!(verb == "stop" && args["session_id"] == json!(new_id()) && args["keep"] == false, "{args}");
}

#[tokio::test]
async fn test_a_stop_releases_the_sessions_claims() {
    for verb in ["stop", "stop_other"] {
        let fx = Fx::new();
        fx.gw().use_claims();
        fx.gw().with_claims(|c| {
            c.hold("awm", "x", json!({"session_id": my_id(), "pid": ME}));
            c.hold("awm", "y", json!({"session_id": format!("cc{}", "9".repeat(32)), "pid": 1}));
        });
        fx.cc().answer("stop", json!({"ok": true, "session_id": my_id()}));
        let out = fx.run_me(verb, json!({"to": {"id": my_id()}, "confirm": true})).await;
        assert!(ok(&out), "{verb}: {out}");
        let held: Vec<(String, String)> = fx.gw().with_claims(|c| c.held.iter().map(|(k, _)| k.clone()).collect());
        assert_eq!(held, [("awm".to_string(), "y".to_string())], "{verb}");
        fx.app.settle().await;
    }
}

/// Both harnesses with a catalogue; DeepSeek also runs its sessions in one process.
fn two_catalogues() -> Fx {
    let fx = Fx::new();
    let caps = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    fx.gw().capabilities.lock().unwrap().extend([
        ("harness-cc".to_string(), caps(&["models"])),
        ("harness-ds".to_string(), caps(&["models", "shared_process"])),
    ]);
    fx.gw().start_options.lock().unwrap().insert("harness-ds".into(), caps(&["project", "scope", "prompt", "name", "model", "effort", "pin", "suggest"]));
    fx.cc().answer("models", json!({"ok": true, "models": [{"id": "opus", "label": "Opus", "efforts": ["low"], "available": true}]}));
    fx.ds().answer("models", json!({"ok": true, "models": [
        {"id": "flash", "label": "Flash", "efforts": ["high"], "available": true},
        {"id": "local", "label": "Local", "available": false, "reason": "capella is off", "named_only": true}]}));
    fx
}

#[tokio::test]
async fn the_model_picks_the_harness_and_a_start_it_cannot_honour_creates_nothing() {
    let fx = two_catalogues();
    let ask = |given: Value| crate::app::merged(&json!({"name": "n"}), &given);
    let out = fx.run_me("start_other", ask(json!({"model": "flash", "node": "far"}))).await;
    assert_eq!((&out["ok"], &out["harness"]), (&json!(true), &json!("harness-ds")), "a start on another node keeps its `node` argument: {out}");
    let start = fx.ds().calls_of("start").pop().unwrap();
    assert_eq!((start["model"].clone(), start.get("effort"), start.get("platform"), start.get("node")), (json!("flash"), None, None, None), "no Claude default reaches another harness");
    let out = fx.run_me("start_other", ask(json!({"model": "claude-opus-5-5"}))).await;
    assert_eq!(out["harness"], "harness-cc", "{out}");
    let (cc, ds) = (fx.cc().calls_of("start").len(), fx.ds().calls_of("start").len());
    for (given, why) in [
        (json!({"model": "gpt-9"}), "cc: opus; ds: flash, local"),
        (json!({"platform": "ds"}), "names its model"),
        (json!({"platform": "ds", "model": "opus"}), "does not offer the model opus"),
        (json!({"model": "local"}), "capella is off"),
        (json!({"model": "flash", "effort": "low"}), "it takes high"),
        (json!({"model": "flash", "remote_control": true, "isolated": true}), "cannot honour remote_control, isolated"),
    ] {
        let out = fx.run_me("start_other", ask(given.clone())).await;
        assert!(out["ok"] == json!(false) && out["reason"].as_str().unwrap().contains(why), "{given}: {out}");
    }
    assert_eq!((fx.cc().calls_of("start").len(), fx.ds().calls_of("start").len()), (cc, ds), "a refused start creates nothing");
    fx.app.settle().await;
}

#[tokio::test]
async fn a_process_of_many_sessions_is_owned_until_a_key_names_one() {
    let fx = two_catalogues();
    fx.ds().answer("resolve", json!({"ok": true, "mine": true, "session_id": null, "error": "no valid session key"}));
    let out = fx.run("session_of", json!({"pid": 99})).await;
    assert_eq!((&out["known"], &out["owned"]), (&json!(false), &json!(true)), "{out}");
    let sid = format!("ds{}", "4".repeat(32));
    fx.ds().answer("resolve", json!({"ok": true, "mine": true, "session_id": sid, "mode": null}));
    let out = fx.run("session_of", json!({"pid": 99, "key": "k"})).await;
    assert_eq!((&out["known"], &out["session_id"]), (&json!(true), &json!(sid)), "{out}");
    assert_eq!(fx.ds().last().1, json!({"pid": 99, "key": "k"}));
}

#[tokio::test]
async fn claims_hold_for_live_sessions_of_a_shared_process_and_for_a_silent_harness() {
    let fx = two_catalogues();
    fx.ds().answer("list", json!({"ok": true, "sessions": [{"session_id": "dsaa", "live": true}, {"session_id": "dsbb", "live": false}]}));
    let out = fx.run("waits", json!({})).await;
    assert_eq!((&out["live"], &out["unsure"]), (&json!(["dsaa"]), &json!([])), "{out}");
    fx.ds().down.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(fx.run("waits", json!({})).await["unsure"], json!(["ds"]));
}

#[tokio::test]
async fn test_start_other_defaults_to_opus_at_medium_effort() {
    for (given, want) in [(json!({}), ("opus", "medium")), (json!({"model": "sonnet"}), ("sonnet", "medium")), (json!({"effort": "low"}), ("opus", "low"))] {
        let fx = Fx::new();
        let out = fx.run_me("start_other", crate::app::merged(&json!({"project": "awm", "scope": "x"}), &given)).await;
        assert!(!refused(&out), "{given}: {out}");
        let start = fx.cc().calls_of("start").pop().expect("a start");
        assert_eq!((start["model"].clone(), start["effort"].clone()), (json!(want.0), json!(want.1)), "{given}");
        fx.app.settle().await;
    }
}

#[tokio::test]
async fn test_effort_above_high_is_refused_on_start_and_on_the_effort_verb() {
    for (level, why) in [("xhigh", "upper limit for any model."), ("max", "upper limit for any model."), ("ultra", "one of low, medium, high")] {
        let fx = Fx::new();
        let out = fx.run_me("start_other", json!({"project": "awm", "scope": "x", "model": "opus", "effort": level})).await;
        assert!(refused(&out) && reason(&out).ends_with(why), "{level}: {out}");
        assert!(reason(&fx.run("effort", json!({"level": level})).await).ends_with(why), "{level}");
    }
}

#[tokio::test]
async fn only_houstons_own_start_carries_plain_words_and_any_effort() {
    let args = |effort: &str| json!({"model": "opus", "effort": effort, "prompt": "hello", "_person": true});
    let houston = || Frame { plugin: Some("houston".into()), plugin_node: Some("far".into()), remote: true, ..Frame::default() };
    let fx = Fx::new();
    let out = fx.app.handle("start_other", &houston(), &args("max")).await;
    assert!(ok(&out), "{out}");
    let start = fx.cc().calls_of("start").pop().unwrap();
    assert_eq!((&start["prompt"], &start["effort"], &start["_person"]), (&json!("hello"), &json!("max"), &json!(true)));
    let others = [me(), Frame { session_id: Some(my_id()), ..houston() }, Frame::service("houston-node"), Frame::default()];
    for (i, frame) in others.iter().enumerate() {
        let fx = Fx::new();
        assert!(refused(&fx.app.handle("start_other", frame, &args("max")).await), "caller {i}");
        fx.app.handle("start_other", frame, &args("high")).await;
        let start = fx.cc().calls_of("start").pop().unwrap();
        assert!(start["prompt"].as_str().unwrap().starts_with("from ") && start.get("_person").is_none(), "caller {i}: {start}");
        fx.app.settle().await;
    }
}

/// A pid names a process on this node only: a peer's harness would answer `unknown` for it and
/// lock every shell out of the gate.
#[tokio::test]
async fn test_session_of_asks_only_this_nodes_harnesses() {
    let fx = Fx::new();
    *fx.gw().rows.lock().unwrap() =
        Some(Ok(vec![json!({"name": "harness-cc", "major": 1, "node": "here"}), json!({"name": "harness-ds", "major": 1, "node": "alcor"})]));
    let out = fx.run("session_of", json!({"pid": 31337})).await;
    assert_eq!(out["known"], false, "{out}");
    assert!(fx.ds().calls_of("resolve").is_empty(), "asked a peer's harness about a local pid");
}

/// A subagent its harness started has no record of its own, and neither has a cleared session.
#[tokio::test]
async fn a_session_with_no_record_has_the_level_of_its_nearest_recorded_parent() {
    let fx = Fx::new();
    let (child, grandchild) = (format!("cc{}", "7".repeat(32)), format!("cc{}", "8".repeat(32)));
    fx.app.record_trust(&my_id(), "cooperative", "test").await;
    fx.cc().answer("status", json!({"ok": true, "session_id": child, "parent": my_id()}));
    assert_eq!(fx.app.level(&json!({"session_id": grandchild, "parent": child})).await, "cooperative");
    assert_eq!(fx.app.level(&json!({"session_id": child, "parent": null})).await, "trusted");
    let hook = Frame::service("cch");
    fx.app.handle("harness_event", &hook, &json!({"kind": "clear", "session_id": new_id(), "parent": my_id()})).await;
    assert_eq!(fx.trust_file().await[new_id()]["level"], "cooperative", "a clear keeps the level");
}

#[tokio::test]
async fn a_session_that_appears_while_a_lowered_start_runs_has_the_lowered_level() {
    let fx = Fx::new();
    let (p, _) = fx.app.for_session(&my_id()).await.unwrap();
    fx.cc().answer("list", json!({"ok": true, "sessions": [{"session_id": my_id()}]}));
    let held = fx.app.starting(&p, "untrusted").await;
    assert_eq!(fx.app.level(&json!({"session_id": new_id(), "known": true})).await, "untrusted");
    assert_eq!(fx.app.level(&json!({"session_id": my_id(), "known": true})).await, "trusted", "it was there before");
    fx.app.record_trust(&my_id(), "trusted", "test").await;
    let child = json!({"session_id": new_id(), "parent": my_id()});
    assert_eq!(fx.app.level(&child).await, "untrusted", "a trusted starter named as the parent does not raise it");
    drop(held);
    assert_eq!(fx.app.level(&json!({"session_id": new_id(), "known": true})).await, "trusted");
}

#[tokio::test]
async fn only_a_trusted_caller_learns_how_to_open_a_session() {
    let fx = Fx::new();
    fx.cc().answer("list", json!({"ok": true, "sessions": [{"session_id": other(), "open": {"kind": "url", "value": "http://x"}, "link": "https://claude.ai/code/x"}]}));
    let row = &fx.run_me("list_other", json!({})).await["sessions"][0];
    let node = row["node"].as_str().unwrap();
    assert_eq!(row["open"], json!({"kind": "url", "value": format!("https://houston.tony-xy-liu.com/#/s/{node}/{}", other())}));
    assert_eq!(row["rc_url"], "https://claude.ai/code/x", "the Remote Control link stays apart");
    fx.app.record_trust(&my_id(), "untrusted", "test").await;
    assert_eq!(fx.run_me("list_other", json!({})).await["sessions"][0]["open"], Value::Null);
}

/// The only test here that reads the process-wide `AWM_DIR`.
#[tokio::test]
async fn a_session_outside_a_private_project_is_not_shown_its_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    std::env::set_var("AWM_DIR", tmp.path().join("state"));
    awm_plugin_sdk::privacy::write_marks(&[json!({"project": "zqsecret", "path": tmp.path().join("zqsecret")})]).unwrap();
    let fx = Fx::new();
    fx.cc().answer("list", json!({"ok": true, "sessions": [
        {"session_id": my_id(), "project": "awm", "scope": "dev"},
        {"session_id": other(), "project": "zqsecret", "scope": "dev"},
    ]}));
    let row = |id: String| json!({"session_id": id, "command": "/compact"});
    fx.cc().answer("pending", json!({"ok": true, "pending": [row(my_id()), row(other())]}));
    let seen = |scope: Option<&'static str>| Frame { sight: awm_sight::Sight::local(scope), ..Frame::default() };
    for (frame, want) in [(seen(Some("awm/dev")), 1), (seen(None), 1), (seen(Some("zqsecret/dev")), 2), (Frame::default(), 2)] {
        for (verb, key) in [("list_other", "sessions"), ("pending", "pending")] {
            let out = fx.app.handle(verb, &frame, &json!({})).await;
            assert_eq!(out[key].as_array().unwrap().len(), want, "{verb}: {out}");
        }
    }
}

#[tokio::test]
async fn a_key_nobody_claims_reads_as_a_harness_that_may_be_restarting() {
    let fx = two_catalogues();
    for code in [fx.cc(), fx.ds()] {
        code.answer("resolve", json!({"ok": true, "mine": false, "mode": null}));
    }
    assert_eq!(fx.run("session_of", json!({"key": "cx1.00"})).await["mode"], "unknown");
    assert_eq!(fx.run("session_of", json!({"pid": 99, "key": "cx1.00"})).await["mode"], Value::Null);
}

#[tokio::test]
async fn test_a_start_continues_from_the_session_it_names_and_still_belongs_to_its_starter() {
    let ask = |from: &str| json!({"project": "awm", "scope": "x", "continues_from": from});
    let started = (new_id(), my_id(), "start".to_string());
    for named in [other(), "other".to_string()] {
        let fx = Fx::new();
        fx.cc().set("j2", peer_row());
        let out = fx.run_me("start_other", ask(&named)).await;
        assert!(ok(&out) && out["continues_from"] == json!(other()), "{out}");
        assert_eq!(fx.links(), [started.clone(), (new_id(), other(), "follows".into())]);
        assert!(fx.cc().calls_of("start")[0].get("continues_from").is_none(), "no harness takes it");
    }

    let fx = Fx::new();
    fx.cc().answer("read", json!({"ok": false}));
    for named in [other(), "nobody".to_string()] {
        let out = fx.run_me("start_other", ask(&named)).await;
        assert!(refused(&out) && reason(&out).contains(&named), "{out}");
    }
    assert!(fx.cc().calls_of("start").is_empty() && fx.links().is_empty(), "nothing starts on a wrong name");
    fx.run_me("start_other", json!({"project": "awm", "scope": "x"})).await;
    assert_eq!(fx.links(), [started]);
}

#[tokio::test]
async fn test_the_link_is_set_changed_and_cleared_on_a_session_that_ended() {
    let fx = Fx::new();
    let follows = |child: String, parent: &str| (child, parent.to_string(), "follows".to_string());
    // Neither runs: the harness holds their transcripts alone.
    let set = json!({"from": third(), "to": {"id": other()}});
    let out = fx.run_me("continues_from", set.clone()).await;
    assert!(ok(&out) && out["session_id"] == json!(other()) && out["continues_from"] == json!(third()), "{out}");
    assert!(ok(&fx.run_me("continues_from", json!({"clear": true})).await));
    let done = [follows(other(), &third()), follows(my_id(), "")];
    assert_eq!(fx.links(), done);

    for wrong in [json!({}), json!({"from": third(), "clear": true}), json!({"from": my_id()})] {
        assert!(refused(&fx.run_me("continues_from", wrong.clone()).await), "{wrong}");
    }
    fx.deny_steers("above you");
    assert!(error(&fx.run_me("continues_from", set).await).contains("above you"));
    assert_eq!(fx.links(), done, "a refusal records nothing");
}
