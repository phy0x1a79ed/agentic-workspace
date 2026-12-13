//! The plugin's surface against the Python one.

use std::collections::BTreeSet;

use serde_json::{json, Value};

/// The surface changes the port plan lists; every other verb is the Python's byte for byte.
const REMOVED: [&str; 3] = ["keepers", "keep_reset", "keep_adopt"];
const ADDED: [&str; 7] = ["forward", "seat_remote_control", "seat_refresh", "seat_pull", "seat_report", "seat_act", "chat_patch"];
const REWORDED: [&str; 4] = ["send", "react", "seats", "mount"];

#[test]
fn the_surface_is_the_python_one_but_the_listed_changes() {
    let golden: Value = serde_json::from_str(include_str!("../tests/golden/social.api.json")).unwrap();
    let ours: Value = serde_json::from_str(crate::MANIFEST).unwrap();
    let names = |v: &Value| v["functions"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect::<BTreeSet<_>>();
    let (g, o) = (names(&golden), names(&ours));
    assert_eq!(g.difference(&o).cloned().collect::<BTreeSet<_>>(), REMOVED.iter().map(|s| s.to_string()).collect());
    let tonys: BTreeSet<String> = crate::own::VERBS.iter().map(|s| s.to_string()).collect();
    assert_eq!(o.difference(&g).cloned().collect::<BTreeSet<_>>().difference(&tonys).cloned().collect::<BTreeSet<_>>(), ADDED.iter().map(|s| s.to_string()).collect());
    let mut emitters = golden["emitters"].as_array().unwrap().clone();
    emitters.push(json!({"topic": "seats"}));
    assert_eq!((ours["emitters"].clone(), ours["sessions"].clone()), (json!(emitters), golden["sessions"].clone()));
    for f in golden["functions"].as_array().unwrap() {
        let name = f["name"].as_str().unwrap();
        let Some(mine) = ours["functions"].as_array().unwrap().iter().find(|x| x["name"] == name) else { continue };
        if !REWORDED.contains(&name) {
            assert_eq!(mine, f, "{name} is unchanged");
            continue;
        }
        let strip = |v: &Value| {
            let mut v = v.clone();
            v.as_object_mut().unwrap().remove("description");
            for p in v["params"].as_array_mut().into_iter().flatten() {
                p.as_object_mut().unwrap().remove("required");
            }
            v
        };
        assert_eq!(strip(mine), strip(f), "{name} changes only its text and which ids it requires");
    }
}

fn test_env() -> awm_plugin_sdk::Env {
    awm_plugin_sdk::Env::new("http://127.0.0.1:1", "social", "testnode", std::env::temp_dir())
}

// -- the verbs over a fake connector ---------------------------------------------------

mod verbs {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use awm_plugin_sdk::{Caller, Level, TestService};
    use serde_json::{json, Value};

    use crate::config::{AccountConfig, SeatChat, SeatRule, SeatsConfig};
    use crate::connectors::{self, Channel, Connector, Identity, Inbound, OutFile, Sent};

    #[derive(Default)]
    struct Fake {
        cfg: AccountConfig,
        sent: Mutex<Vec<(String, String, Option<String>)>>,
    }

    #[async_trait]
    impl Connector for Fake {
        fn platform(&self) -> &str {
            "slack"
        }
        fn account(&self) -> &AccountConfig {
            &self.cfg
        }
        fn keeps_history(&self) -> bool {
            true
        }
        async fn start(self: Arc<Self>) -> anyhow::Result<()> {
            Ok(())
        }
        async fn send(&self, channel: &str, text: &str, thread: Option<&str>, _f: &[OutFile]) -> connectors::Result<Sent> {
            self.sent.lock().unwrap().push((channel.into(), text.into(), thread.map(str::to_string)));
            Ok(serde_json::from_value(json!({"message_id": "9.9", "channel_id": channel, "ts": "9.9"})).unwrap())
        }
        async fn list_channels(&self, _dms: bool) -> connectors::Result<Vec<Channel>> {
            self.list_seats().await
        }
        async fn list_seats(&self) -> connectors::Result<Vec<Channel>> {
            Ok(vec![
                Channel { id: "D0TEST".into(), name: "tester".into(), kind: "dm".into() },
                Channel { id: "C0TEST".into(), name: "general".into(), kind: "channel".into() },
                Channel { id: "D0OPER".into(), name: "operator".into(), kind: "dm".into() },
                Channel { id: "C0OPER".into(), name: "ops".into(), kind: "channel".into() },
            ])
        }
        async fn identity(&self) -> connectors::Result<Identity> {
            Ok(Identity::default())
        }
        fn live(&self) -> bool {
            true
        }
    }

    struct Rig {
        svc: TestService,
        app: Arc<crate::app::Social>,
        fake: Arc<Fake>,
        _tmp: tempfile::TempDir,
    }

    async fn rig() -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&tmp.path().join("social.db")).unwrap();
        let account = AccountConfig { name: "opal".into(), platform: "slack".into(), token: "xoxb-test".into(), trust: "cooperative".into(), trusted_chats: vec!["D0OPER".into(), "C0OPER".into()], enabled: true, ..Default::default() };
        let fake = Arc::new(Fake { cfg: account.clone(), ..Default::default() });
        let conns: crate::app::Conns = Default::default();
        conns.write().unwrap().insert("opal".into(), fake.clone());
        let cfg = SeatsConfig {
            paused: true,
            rules: vec![SeatRule { account: "opal".into(), kind: "dm".into(), node: "altair".into(), level: Level::Cooperative, scope: "seats/{slug}".into(), except: vec![], agent: None }],
            chats: vec![SeatChat { account: "opal".into(), channel: "D0OPER".into(), node: "altair".into(), level: Level::Trusted, scope: "seats/operator".into(), agent: None }],
            ..Default::default()
        };
        let seats = crate::seats::Seats::new(db.clone(), cfg, vec![account.clone()]);
        let hub = awm_plugin_sdk::Hub::new(tmp.path(), "alcor", "social", tmp.path().join("social.key"));
        let app = crate::app::Social::new("alcor".into(), hub, db, vec![account], conns, seats);
        let svc = crate::service(awm_plugin_sdk::Service::new(super::test_env()), app.clone()).into_test().await.unwrap();
        Rig { svc, app, fake, _tmp: tmp }
    }

    /// A call from background session `session` on altair at `level`, as its token names it.
    fn from(session: &str, level: &str) -> Caller {
        let (session, name, kind, trust) = (Some(session.into()), Some(format!("seat:{session}")), Some("bg".into()), Some(level.into()));
        Caller { node: "altair".into(), lane: awm_plugin_sdk::Lane::Edge, session, name, kind, trust, ..Caller::default() }
    }

    impl Rig {
        async fn call(&self, verb: &str, session: &str, level: &str, mut args: Value) -> Result<Value, awm_plugin_sdk::VerbError> {
            args["_caller_trust"] = json!(level);
            self.svc.call_as(verb, args, from(session, level), None).await
        }
    }

    #[tokio::test]
    async fn mounting_a_declared_seat_names_seats_adopt_and_its_agent_sends_to_the_latest_line() {
        let r = rig().await;
        let out = r.call("mount", "j1", "cooperative", json!({"account": "opal", "channel": "D0TEST"})).await.unwrap();
        assert!(out["error"].as_str().unwrap().contains("a seat on altair: run `channel open kind=seat name=opal/D0TEST action=claim session=<session id>` there"), "{out}");
        assert!(r.app.db.holder("opal", "D0TEST").await.is_none());
        assert!(r.app.seats.store.waiting("altair", 10).await.iter().all(|row| row.kind != "adopt"));
        bind(&r, "D0TEST", "j1").await;
        assert!(r.call("send", "j1", "cooperative", json!({"text": "hi"})).await.unwrap_err().message.contains("No pushed line"));
        r.app.seats.store.set_line("altair", "j1", "opal", "D0TEST", "5.0", "6.0", 1.0).await;
        r.call("send", "j1", "cooperative", json!({"text": "answer"})).await.unwrap();
        r.call("send", "j1", "cooperative", json!({"channel": "DM", "text": "by label"})).await.unwrap();
        let sent = r.fake.sent.lock().unwrap().clone();
        assert_eq!(sent[0], ("D0TEST".into(), "answer".into(), Some("5.0".into())));
        assert_eq!(sent[1].0, "D0TEST", "the label DM names the held DM");
    }

    /// Bind `session` on altair to the chat, as the seats host does for the agent it starts.
    async fn bind(r: &Rig, channel: &str, session: &str) {
        r.app.db.mount(crate::db::Mount { account: "opal".into(), channel_id: channel.into(), node: "altair".into(), session_id: session.into(), ..Default::default() }).await.unwrap();
    }

    #[tokio::test]
    async fn a_lookup_or_a_new_dm_takes_a_trusted_session() {
        let r = rig().await;
        for verb in ["lookup", "open_dm", "list_operators", "channels"] {
            let e = r.call(verb, "j1", "cooperative", json!({"account": "opal", "platform": "slack", "platform_user_id": "U1", "user": "U1"})).await.unwrap_err();
            assert_eq!(e.error_class, "PermissionError", "{verb}");
        }
        r.call("lookup", "j1", "trusted", json!({"platform": "slack", "platform_user_id": "U1"})).await.unwrap();

        r.app.seats.store.save(&crate::seats::store::Seat { account: "opal".into(), channel_id: "D0TEST".into(), kind: "dm".into(), node: "altair".into(), state: "occupied".into(), session_id: "j1".into(), rc_url: "https://claude.ai/code/x".into(), ..Default::default() }).await;
        bind(&r, "D0TEST", "j1").await;
        bind(&r, "C0TEST", "j1").await;
        let ids = |out: &Value| out["seats"].as_array().unwrap().iter().map(|row| row["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let all = r.call("seats", "j9", "trusted", json!({"account": "opal"})).await.unwrap();
        assert_eq!(ids(&all), ["D0TEST", "C0TEST", "D0OPER", "C0OPER"]);
        assert_eq!((&all["seats"][0]["seat"]["session_id"], &all["seats"][0]["seat"]["rc_url"]), (&json!("j1"), &json!("https://claude.ai/code/x")));
        assert!(r.call("seats", "j2", "cooperative", json!({"account": "opal"})).await.unwrap()["seats"].as_array().unwrap().is_empty(), "a session that holds nothing sees nothing");
        let mine = r.call("seats", "j1", "cooperative", json!({"account": "opal"})).await.unwrap();
        assert_eq!(ids(&mine), ["D0TEST", "C0TEST"], "only the chats it holds");
        assert_eq!((&mine["seats"][0]["seat"]["session_id"], &mine["seats"][0]["seat"]["rc_url"], &mine["seats"][0]["seat"]["state"]), (&Value::Null, &Value::Null, &json!("occupied")));

        let accounts = |level| r.call("accounts", "j1", level, json!({}));
        assert_eq!(accounts("cooperative").await.unwrap()["accounts"], json!([{"name": "opal", "platform": "slack"}]));
        assert_eq!(accounts("trusted").await.unwrap()["accounts"][0]["kind"], "bot");
    }

    #[tokio::test]
    async fn seats_lists_each_stored_seat_by_its_name_even_before_the_platform_lists_its_chat() {
        let r = rig().await;
        r.app.seats.store.save(&crate::seats::store::Seat { account: "opal".into(), channel_id: "C0LATE".into(), channel_name: "general".into(), kind: "channel".into(), server: "Hallam Hive".into(), node: "altair".into(), state: "empty".into(), ..Default::default() }).await;
        r.app.seats.store.save(&crate::seats::store::Seat { account: "opal".into(), channel_id: "D0TEST".into(), channel_name: "Tester Display".into(), kind: "dm".into(), slug: "tester".into(), node: "altair".into(), state: "empty".into(), ..Default::default() }).await;
        let out = r.call("seats", "j1", "trusted", json!({"account": "opal"})).await.unwrap();
        let label = |id: &str| out["seats"].as_array().unwrap().iter().find(|row| row["id"] == id).map(|row| row["label"].clone());
        assert_eq!(label("C0LATE"), Some(json!("seat:slack/hallam-hive/general")), "{out}");
        assert_eq!(label("D0TEST"), Some(json!("seat:slack/dm/tester")), "a DM is named by its slug, not its display name");
        assert_eq!(label("C0TEST"), Some(Value::Null), "a chat that is no seat has no label");
        let guild = r.app.place("opal", &Channel { id: "1".into(), name: "Hallam Hive#general".into(), kind: "text".into() });
        assert_eq!(guild.session_name(), "seat:slack/hallam-hive/general", "a listed guild channel names its guild");
    }

    #[tokio::test]
    async fn a_cooperative_session_answers_only_what_it_holds_and_never_a_trusted_chat() {
        let r = rig().await;
        bind(&r, "D0TEST", "j1").await;
        let e = r.call("send", "j1", "cooperative", json!({"account": "opal", "channel": "C0TEST", "text": "x"})).await.unwrap_err();
        assert_eq!(e.error_class, "PermissionError");
        r.call("mount", "j1", "cooperative", json!({"account": "opal", "channel": "C0TEST"})).await.unwrap();
        let held = r.call("mount", "j2", "cooperative", json!({"account": "opal", "channel": "C0TEST"})).await.unwrap();
        assert!(held["error"].as_str().unwrap().contains("Pass force=true"), "{held}");
        let out = r.call("mount", "j2", "cooperative", json!({"account": "opal", "channel": "C0OPER"})).await.unwrap();
        assert!(out["error"].as_str().unwrap().contains("cannot hold a trusted chat"), "{out}");
    }

    #[tokio::test]
    async fn history_is_bound_to_held_chats_and_a_forward_opens_one_for_a_day() {
        let r = rig().await;
        let h = crate::db::History::new(r.app.db.clone(), "opal");
        for ch in ["D0TEST", "C0TEST"] {
            h.record(&Inbound { channel_id: ch.into(), message_id: format!("{ch}-1"), ts: "1.0".into(), ..Default::default() }, false, false).await;
        }
        r.call("mount", "j1", "cooperative", json!({"account": "opal", "channel": "C0TEST"})).await.unwrap();
        let got = r.call("history", "j1", "cooperative", json!({"account": "opal"})).await.unwrap();
        assert_eq!(got["count"], 1);
        assert!(r.call("history", "j1", "cooperative", json!({"account": "opal", "channel": "D0TEST"})).await.is_err());
        r.app.seats.store.grant_read(("opal", "C0TEST"), ("opal", "D0TEST"), crate::db::now() + 60.0).await;
        assert_eq!(r.call("history", "j1", "cooperative", json!({"account": "opal"})).await.unwrap()["count"], 2);
        assert_eq!(r.call("history", "x", "trusted", json!({"account": "opal"})).await.unwrap()["count"], 2, "an unbound trusted read");
    }

    #[test]
    fn a_file_without_bytes_or_a_name_is_refused() {
        for bad in [json!("/abs/path.md"), json!({"filename": "a.md"}), json!({"text": "t"}), json!({"filename": "", "b64": "eA=="})] {
            assert_eq!(OutFile::from_value(&bad).unwrap_err().error_class, "ValueError", "{bad}");
        }
        assert_eq!(OutFile::from_value(&json!({"path": "/d/r.md"})).unwrap().filename, "r.md");
        assert_eq!(OutFile::from_value(&json!({"filename": "n.txt", "text": ""})).unwrap().bytes().unwrap(), b"");
    }

    #[test]
    fn only_operations_on_this_node_flips_remote_control() {
        use crate::app::switch_caller;
        assert!(switch_caller(Some("operations"), false));
        assert!(!switch_caller(Some("operations"), true), "a peer");
        assert!(!switch_caller(None, false), "the CLI");
        assert!(!switch_caller(Some("trilium"), false), "another plugin");
    }

    #[tokio::test]
    async fn the_cli_and_a_peer_cannot_flip_remote_control() {
        let r = rig().await;
        let args = json!({"seat": "opal/D0OPER", "on": true});
        assert_eq!(r.svc.call("seat_remote_control", args.clone()).await.unwrap_err().error_class, "PermissionError");
        assert_eq!(r.call("seat_remote_control", "op", "trusted", args).await.unwrap_err().error_class, "PermissionError");
        let args = json!({"seat": "opal/D0OPER", "model": "sonnet", "effort": "low"});
        assert_eq!(r.svc.call("seat_refresh", args.clone()).await.unwrap_err().error_class, "PermissionError");
        assert_eq!(r.call("seat_refresh", "op", "trusted", args).await.unwrap_err().error_class, "PermissionError");
    }

    #[tokio::test]
    async fn a_reply_in_a_quiet_thread_reaches_nobody() {
        let r = rig().await;
        r.call("mount", "j1", "trusted", json!({"account": "opal", "channel": "C0TEST"})).await.unwrap();
        r.call("send", "j1", "trusted", json!({"account": "opal", "channel": "C0TEST", "text": "announcement", "quiet": true})).await.unwrap();
        assert!(r.app.db.is_quiet("opal", "C0TEST", "9.9").await);
        let reply = Inbound { account: "opal".into(), platform: "slack".into(), channel_id: "C0TEST".into(), thread_id: "9.9".into(), message_id: "10.0".into(), to_holder: true, ..Default::default() };
        r.app.on_message(reply).await;
        assert!(r.app.seats.store.waiting("altair", 10).await.iter().all(|row| row.kind != "line"));
    }
}
