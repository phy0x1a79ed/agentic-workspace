//! What the plugin does in answer to the server's notifications and at its own start: the board
//! card's todos, session renames, letting an unpinned thread go, reviving pinned sessions, and
//! settling the follow-ups a restart left owing.

use std::sync::Arc;
use std::time::Duration;

use awm_harness::contract::{HarnessEvent, Kind};
use awm_harness::hooks::{card, hub::HttpHub};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::app::{text, App};
use crate::threads::Effect;

const REVIVE_TRIES: usize = 5;
const REVIVE_WAIT: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(30) };

pub async fn run(app: Arc<App>, mut rx: mpsc::UnboundedReceiver<Effect>) {
    while let Some(effect) = rx.recv().await {
        match effect {
            Effect::Todos { thread, items } => {
                if let Some(rec) = app.store.get(&thread) {
                    let sid = rec.session_id();
                    tokio::task::spawn_blocking(move || card::todos(&HttpHub::here("cxh"), &sid, &items));
                }
            }
            Effect::Renamed { thread, name } => {
                if let Some(rec) = app.store.get(&thread).filter(|r| r.name != name) {
                    if let Some(r) = app.store.update(&rec.thread, |r| r.name = name.clone()) {
                        app.announce("renamed", &r);
                    }
                }
            }
            Effect::Plan { thread, text } => app.plan_moved(&thread, Some(text)),
            Effect::Said { thread, copy } => {
                app.plan_moved(&thread, None);
                if let Some(entry) = copy {
                    app.drop_copy(&thread, &entry).await;
                }
            }
            Effect::Step { thread, turn } => app.steer_waiting(&thread, &turn).await,
            Effect::Settings { thread, model, effort, cwd, mode } => app.settings_changed(&thread, model, effort, cwd, mode),
            Effect::TurnDone { thread } => {
                let Some(rec) = app.store.get(&thread).filter(|r| r.is_live() && !r.pinned) else { continue };
                let live = app.live(&rec);
                if let (Some(rpc), true) = (app.server.peek().await, live.state() == "idle" && live.cmds.iter().all(|c| c.ended.is_some())) {
                    let _ = rpc.call("thread/unsubscribe", json!({"threadId": thread})).await;
                    app.server.tracker.detached(&thread);
                }
            }
        }
    }
}

impl App {
    /// Bring each pinned session back that the server does not hold.
    pub async fn revive_pinned(self: &Arc<Self>) -> Value {
        let wanted: Vec<_> = self.store.all().into_iter().filter(|r| r.pinned && r.is_live()).collect();
        if wanted.is_empty() {
            return json!({"ok": true, "revived": [], "live": [], "failed": []});
        }
        let rpc = match self.rpc().await {
            Ok(rpc) => rpc,
            Err(f) => return json!({"ok": false, "revived": [], "live": [], "failed": [{"session_id": null, "error": f.json()["error"]}]}),
        };
        let (mut revived, mut live, mut failed) = (vec![], vec![], vec![]);
        for rec in wanted {
            let sid = rec.session_id();
            if self.live(&rec).subscribed {
                live.push(sid);
                continue;
            }
            match self.ensure_loaded(&rpc, &rec).await {
                Ok(()) => {
                    self.announce("started", &rec);
                    revived.push(sid);
                }
                Err(f) => failed.push(json!({"session_id": sid, "error": f.json()["error"]})),
            }
        }
        json!({"ok": failed.is_empty(), "revived": revived, "live": live, "failed": failed})
    }

    pub fn revive_report(&self) -> Value {
        let rec: Value = std::fs::read(self.paths.revive_record()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let boot = awm_plugin_sdk::procfs::boot_id();
        let this_boot = boot.is_some() && rec["boot"].as_str() == boot.as_deref();
        json!({"ok": true, "this_boot": this_boot, "report": rec.get("report")})
    }

    /// After a reboot the server is gone with every thread it held: bring the pinned ones back.
    /// The pass is recorded when it succeeds, and after the last try when it does not, with its
    /// failures, so boot standby reads a report and does not wait for one. A pass the process died in
    /// leaves no record and runs again.
    async fn revive_after_boot(self: &Arc<Self>) {
        let Some(boot) = awm_plugin_sdk::procfs::boot_id() else { return };
        if self.revive_report()["this_boot"] == true {
            return;
        }
        let mut report = Value::Null;
        for try_no in 0..REVIVE_TRIES {
            report = self.revive_pinned().await;
            tracing::info!("cxh: after the reboot, revived {}, still live {}, failed {}", report["revived"], report["live"], report["failed"]);
            if report["ok"] == true {
                break;
            }
            if try_no + 1 < REVIVE_TRIES {
                tokio::time::sleep(REVIVE_WAIT).await;
            }
        }
        let (file, tmp) = (self.paths.revive_record(), self.paths.revive_record().with_extension("tmp"));
        let _ = std::fs::write(&tmp, json!({"boot": boot, "report": report}).to_string()).and_then(|()| std::fs::rename(&tmp, file));
    }

    /// A follow-up owed when the plugin last stopped cannot be traced to its end: say it is lost.
    async fn settle_promises(&self) {
        for owed in self.pending()["pending"].as_array().cloned().unwrap_or_default() {
            let Some(ticket) = text(&owed, "ticket") else { continue };
            let mut e = HarnessEvent::new(text(&owed, "session_id").unwrap_or_default(), Kind::Lost);
            e.ticket = Some(ticket.to_string());
            e.command = text(&owed, "command").map(str::to_string);
            e.followup = text(&owed, "followup").map(str::to_string);
            e.name = text(&owed, "name").map(str::to_string);
            e.cwd = text(&owed, "cwd").map(str::to_string);
            e.told_session = Some(false);
            e.reason = Some("the cxh plugin restarted while the command was running, so its end was not seen".into());
            self.reporter.report(&e).await;
            let _ = std::fs::remove_file(self.paths.promises_dir().join(format!("{ticket}.json")));
        }
    }

    /// Keep the pinned sessions loaded: when the connection to the server is lost, reconnect and
    /// bring them back. With nothing pinned, wait for the next connection.
    async fn keep(self: Arc<Self>) {
        loop {
            match self.server.peek().await {
                Some(rpc) => {
                    rpc.closed().await;
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                None if self.store.all().iter().any(|r| r.pinned && r.is_live()) => {
                    if self.revive_pinned().await["ok"] != true {
                        tokio::time::sleep(REVIVE_WAIT).await;
                    }
                }
                None => self.connected.notified().await,
            }
        }
    }

    /// Everything that runs once the plugin is reachable.
    pub async fn ready(self: &Arc<Self>) {
        let sent = self.reporter.resend().await;
        if sent > 0 {
            tracing::info!("cxh: resent {sent} spooled harness events");
        }
        self.settle_promises().await;
        // A signed-in node gets its server now, so the first start does not wait for it.
        if self.paths.home_dir().join("auth.json").exists() {
            let app = self.clone();
            tokio::spawn(async move {
                if let Err(f) = app.rpc().await {
                    tracing::warn!("cxh: the Codex server did not come up at start: {f:?}");
                }
            });
        }
        let (app, keeper) = (self.clone(), self.clone());
        tokio::spawn(async move {
            app.revive_after_boot().await;
            keeper.keep().await;
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::store::tests::{record, THREAD};

    /// A session that cannot be revived still ends the pass with a report that names it, so boot
    /// standby has an answer after the last try and does not wait on one.
    #[tokio::test]
    async fn a_revive_that_never_succeeds_still_leaves_a_report_with_its_failures() {
        let dir = tempfile::tempdir().unwrap();
        let hub = awm_plugin_sdk::Hub::new(dir.path(), "test", "cxh", dir.path().join("cxh.key"));
        let (app, _e, _v) = App::new(crate::paths::Paths::under(dir.path()), hub).unwrap();
        app.store.save(&crate::store::Record { pinned: true, ..record("launch-a", THREAD) }).unwrap();
        assert_eq!(app.revive_report()["this_boot"], false);
        app.revive_after_boot().await;
        let got = app.revive_report();
        assert_eq!(got["this_boot"], true);
        assert_eq!(got["report"]["ok"], false);
        assert!(got["report"]["failed"][0]["error"].is_string(), "{got}");
    }
}
