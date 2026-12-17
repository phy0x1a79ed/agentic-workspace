//! Who is calling: harness@1's `resolve`.
//!
//! Every thread's tools run in one Codex server, so a pid cannot tell the sessions apart. Each
//! thread's MCP process and shell carry the key cxh signed for it. A valid key names the session.
//! A process of Codex with no valid key is claimed and named no session, so the gateway gives the
//! call no trust and stops there. A pid that is no Codex process is not ours.

use serde_json::{json, Value};

use crate::app::App;
use crate::store::Record;

/// Whether `pid` runs Codex, or is the server this plugin started.
fn is_codex(app: &App, pid: u32) -> bool {
    if app.server.pid() == Some(pid) {
        return true;
    }
    let name = |path: &str| path.rsplit('/').next().unwrap_or("").to_string();
    awm_plugin_sdk::procfs::exe(pid).is_some_and(|exe| name(&exe).starts_with("codex"))
}

fn owned_without_session(pid: Option<u32>, why: &str) -> Value {
    json!({"ok": true, "mine": true, "session_id": null, "pid": pid, "error": why})
}

fn known(app: &App, rec: &Record) -> Value {
    let live = app.live(rec);
    json!({
        "ok": true, "mine": true, "session_id": rec.session_id(), "name": rec.name, "hosting": "background",
        "kind": awm_plugin_sdk::holders::kind_of(Some("background")), "job": null, "pid": null,
        "cwd": live.cwd.as_ref().unwrap_or(&rec.cwd), "mode": null, "harness_session_id": rec.thread,
    })
}

pub fn resolve(app: &App, pid: Option<u32>, key: Option<&str>) -> Value {
    let owned = pid.is_some_and(|p| is_codex(app, p));
    match key.filter(|k| !k.is_empty()) {
        // Another harness's session may hold a Codex session's key. The process decides first.
        Some(_) if pid.is_some() && !owned => json!({"ok": true, "mine": false}),
        Some(key) => match app.store.by_key(key) {
            Some(rec) if !rec.retired && app.live(&rec).loaded() => known(app, &rec),
            Some(rec) => owned_without_session(pid, &format!("the key names the session {}, which is not live", rec.session_id())),
            None if owned => owned_without_session(pid, "the key is not one the cxh plugin signed"),
            None => json!({"ok": true, "mine": false, "error": "the key is not one the cxh plugin signed"}),
        },
        None if owned => owned_without_session(
            pid,
            "this is a Codex process that carries no session key, so cxh cannot tell which session called: a thread cxh started has one, a codex started by hand does not",
        ),
        None => json!({"ok": true, "mine": false}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::{record, R9, THREAD};
    use crate::threads::Status;

    fn app(dir: &std::path::Path) -> std::sync::Arc<App> {
        let paths = crate::paths::Paths::under(dir);
        let hub = awm_plugin_sdk::Hub::new(dir, "test", "cxh", dir.join("cxh.key"));
        App::new(paths, hub).unwrap().0
    }

    /// Two sessions share one server. Each key names its own session, and a session cannot take
    /// the other's id by presenting the other's name, a forged key or none.
    #[tokio::test]
    async fn a_key_names_only_its_own_live_session_and_a_codex_process_with_none_names_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let (b_thread, b_r9) = ("01a2836b-3798-78c2-8dae-e2584065e782", "cx01a2836b379878c28daee2584065e782");
        app.store.save(&record("launch-a", THREAD)).unwrap();
        app.store.save(&record("launch-b", b_thread)).unwrap();
        for t in [THREAD, b_thread] {
            app.server.tracker.change(t, |l| l.status = Status::Idle);
        }
        let (ka, kb) = (app.store.key_of("launch-a"), app.store.key_of("launch-b"));
        let me = std::process::id();
        assert_eq!(resolve(&app, None, Some(&ka))["session_id"], R9);
        assert_eq!(resolve(&app, Some(1), Some(&ka)), json!({"ok": true, "mine": false}), "a process of no Codex, whatever key it holds");
        assert_eq!(resolve(&app, None, Some(&kb))["session_id"], b_r9, "a key with no pid, as in a detached shell");
        let forged_key = ka.replace("launch-a", "launch-b");
        let forged = resolve(&app, Some(me), Some(&forged_key));
        assert_eq!((forged["mine"].clone(), forged["session_id"].clone()), (json!(false), Value::Null), "a forged key from a process that is no Codex's");
        app.server.tracker.change(THREAD, |l| l.status = Status::NotLoaded);
        let gone = resolve(&app, None, Some(&ka));
        assert_eq!((gone["mine"].clone(), gone["session_id"].clone()), (json!(true), Value::Null), "a key of a session that is not live");
        // The test binary is no Codex's, so with no key it is the gateway's shell case.
        assert_eq!(resolve(&app, Some(me), None), json!({"ok": true, "mine": false}));
        // Make it the server: now a call from it with no key, or a forged one, is Codex's and untrusted.
        std::fs::write(app.paths.state_dir.join("app-server.pid"), me.to_string()).unwrap();
        app.server.tracker.change(THREAD, |l| l.status = Status::Idle);
        assert_eq!(resolve(&app, Some(me), Some(&ka))["session_id"], R9, "a key from Codex's own process");
        app.server.tracker.change(THREAD, |l| l.status = Status::NotLoaded);
        for key in [None, Some("launch-a.00".to_string()), Some(forged_key)] {
            let r = resolve(&app, Some(me), key.as_deref());
            assert_eq!((r["mine"].clone(), r["session_id"].clone()), (json!(true), Value::Null), "{key:?}");
        }
    }
}
