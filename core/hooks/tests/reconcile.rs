//! Not built here. Move it to `core/plugins/cch/tests/it/hooks_table.rs` and add `mod hooks_table;`
//! to that folder's `main.rs`: the coordinator owns that crate. Run it with
//! `docs/cxh/build.sh test -p awm-plugin-cch --test it hooks_table -- --nocapture`.
//!
//! cch's reconcile on copies of the `hooks` of mizar's, altair's and alcor's Claude settings,
//! taken before the tracked table: each hook ends up once, nothing is unknown, and a second run
//! changes nothing. The table is `core/hooks/table.json`, read through a `core` link in the
//! scratch workspace, as a deployed checkout lays it out.

use cch::hooks_reconcile::reconcile_at;
use cch::paths::Paths;
use serde_json::Value;

fn lines(settings: &Value) -> Vec<(String, String)> {
    let mut out = vec![];
    for (event, list) in settings["hooks"].as_object().unwrap() {
        for entry in list.as_array().unwrap() {
            for hook in entry["hooks"].as_array().unwrap() {
                out.push((event.clone(), format!("{} {}", entry["matcher"].as_str().unwrap_or("-"), hook["command"].as_str().unwrap())));
            }
        }
    }
    out
}

#[tokio::test]
async fn each_hook_is_left_once_and_nothing_is_unknown() {
    let hooks = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hooks");
    let table: Vec<Value> = serde_json::from_slice(&std::fs::read(hooks.join("table.json")).unwrap()).unwrap();
    for node in ["mizar", "altair", "alcor"] {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::under(tmp.path());
        std::fs::create_dir_all(&paths.home.root).unwrap();
        std::os::unix::fs::symlink(&hooks, {
            std::fs::create_dir_all(tmp.path().join("core")).unwrap();
            tmp.path().join("core/hooks")
        })
        .unwrap();
        let fixture = hooks.join("tests/settings").join(format!("{node}.json"));
        std::fs::copy(&fixture, paths.home.settings()).unwrap();
        let before: Value = serde_json::from_slice(&std::fs::read(&fixture).unwrap()).unwrap();

        let done = reconcile_at(&paths, None, chrono::Utc::now()).await;
        assert_eq!(done.error, None, "{node}");
        assert!(done.unknown.is_empty(), "{node}: {:?}", done.unknown);
        let after: Value = serde_json::from_slice(&std::fs::read(paths.home.settings()).unwrap()).unwrap();
        println!("== {node} before");
        lines(&before).iter().for_each(|(e, l)| println!("  {e} {l}"));
        println!("== {node} after");
        lines(&after).iter().for_each(|(e, l)| println!("  {e} {l}"));

        let after_lines = lines(&after);
        for hook in &table {
            let name = hook["name"].as_str().unwrap();
            let Some(file) = hook["file"].as_str() else { continue };
            let wanted: Vec<&Value> = hook["entries"]["cc"].as_array().map_or(vec![], |e| e.iter().collect());
            for event in ["PreToolUse", "PostToolUse", "PermissionRequest", "SubagentStart", "SubagentStop"] {
                let here = after_lines.iter().filter(|(e, l)| e == event && l.contains(&format!("/{file}\""))).count();
                let want = wanted.iter().filter(|e| e["event"] == event).count();
                assert_eq!((node, name, event, here), (node, name, event, want));
            }
        }
        let cch_own = |name: &str| after_lines.iter().filter(|(_, l)| l.contains(&format!("cch\" hook {name} "))).count();
        assert_eq!(cch_own("subagent-cap"), 3, "{node}");
        for name in ["name", "plan-mode", "brief", "report"] {
            assert_eq!(cch_own(name), 1, "{node} {name}");
        }
        for retired in ["awm-reporting-hook.py", "awm-admin-gate-hook.py", "$sid.count", "subagent_type // empty", "grep -Eq"] {
            assert!(!after.to_string().contains(retired), "{node}: {retired} is left");
        }

        let again = reconcile_at(&paths, None, chrono::Utc::now()).await;
        assert!(again.changes.is_empty() && again.error.is_none(), "{node}: {:?}", again);
    }
}
