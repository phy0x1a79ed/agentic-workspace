//! `scope private` and `scope tag`, and how search, resolve and heal report them to local
//! and peer callers.

use crate::common;
use awm_plugin_scopes::db;

use awm_plugin_sdk::privacy;
use serde_json::{json, Value};

fn private(r: &common::Rig, args: Value) -> Result<Value, awm_plugin_sdk::VerbError> {
    r.call("private", args, None)
}

fn marks_file(r: &common::Rig) -> Value {
    serde_json::from_str(&std::fs::read_to_string(r.awm_dir.join("marks/private.json")).unwrap()).unwrap()
}

fn search(r: &common::Rig, args: Value, as_: Option<&str>) -> Value {
    let mut a = json!({"status": "all"});
    a.as_object_mut().unwrap().extend(args.as_object().unwrap().clone());
    r.call("search", a, as_).unwrap()
}

fn tag(r: &common::Rig, args: Value, as_: Option<&str>) -> Result<Value, awm_plugin_sdk::VerbError> {
    r.call("tag", args, as_)
}

#[test]
fn mark_and_unmark_a_project() {
    let r = common::rig();
    common::seeded(&r);
    let out = private(&r, json!({"project": "proj-a", "private": true})).unwrap();
    let marks: Vec<Value> = [r.projects.join("proj-a"), r.ws.join("private/projects/proj-a")].iter().map(|p| json!({"project": "proj-a", "scope": null, "path": p.to_string_lossy()})).collect();
    assert_eq!(out, json!({"project": "proj-a", "scope": null, "private": true, "marks": marks}));
    assert_eq!(marks_file(&r), json!({"version": 1, "marks": out["marks"]}));
    assert!(privacy::hidden("proj-a", Some("scope-1")));
    assert_eq!(std::fs::read_link(r.awm_dir.join("private.json")).unwrap(), std::path::Path::new("marks/private.json"));

    let out = private(&r, json!({"project": "proj-a", "private": false})).unwrap();
    assert_eq!((out["marks"].clone(), out["private"].clone()), (json!([]), json!(false)));
    assert_eq!(marks_file(&r)["marks"], json!([]));
}

/// Everything that names the project's folder follows it, there and back.
#[test]
fn a_private_project_moves_out_of_the_projects_folder_and_back() {
    let r = common::rig();
    let bare = common::bare_project(&r, "hid");
    common::git(&bare, &["worktree", "add", "-q", "../main", "main"]);
    common::create(&r.op, "hid", "group/one").unwrap();
    let outside = r.tmp.path().join("elsewhere");
    common::git(&bare, &["worktree", "add", "-q", "-b", "side", &outside.to_string_lossy()]);
    let (open, hidden) = (r.projects.join("hid"), r.ws.join("private/projects/hid"));
    std::fs::write(open.join("group/one/unsaved"), "x").unwrap();
    let go = |private: bool, link: bool| r.call("relocate", json!({"project": "hid", "private": private, "link": link}), None);

    assert!(go(true, true).unwrap_err().message.contains("is not marked private"));
    assert!(open.join(".bare").is_dir() && !hidden.exists());
    private(&r, json!({"project": "hid", "private": true})).unwrap();

    let check = |home: &std::path::Path, link: Option<&std::path::Path>| {
        assert!(home.join(".bare").is_dir() && !home.is_symlink());
        for wt in ["main", "group/one"] {
            let found = common::git(&home.join(wt), &["rev-parse", "--path-format=absolute", "--git-common-dir"]);
            assert_eq!(std::path::Path::new(&found).canonicalize().unwrap(), home.join(".bare").canonicalize().unwrap());
            assert!(common::git(&home.join(".bare"), &["worktree", "list"]).contains(&*home.join(wt).to_string_lossy()), "{wt}");
        }
        common::git(&outside, &["status"]);
        assert_eq!(std::fs::read_to_string(home.join("group/one/unsaved")).unwrap(), "x");
        let rows = search(&r, json!({"project": "hid"}), None);
        let one = rows["scopes"].as_array().unwrap().iter().find(|s| s["scope"] == "group/one").unwrap().clone();
        assert_eq!(one["worktree"], json!(home.join("group/one").to_string_lossy()));
        assert_eq!(r.op.bare_projects(), ["hid"]);
        for (at, is_link) in [(&open, link == Some(&open)), (&hidden, link == Some(&hidden))] {
            assert_eq!(at.is_symlink(), is_link, "{}", at.display());
            let slug = privacy::slug(&at.join("group/one").to_string_lossy());
            assert!(privacy::hidden_slug(&slug), "old and new transcripts stay hidden: {slug}");
        }
    };
    let out = go(true, true).unwrap();
    assert_eq!((out["moved"].clone(), out["path"].clone()), (json!(true), json!(hidden.to_string_lossy())));
    check(&hidden, Some(&open));
    assert_eq!(go(true, false).unwrap()["moved"], json!(false));
    check(&hidden, None);
    common::create(&r.op, "hid", "two").unwrap();
    assert!(hidden.join("two/.git").exists() && !open.exists(), "a new scope lands beside its project");
    for private_ in [false, true] {
        private(&r, json!({"project": "hid", "private": private_})).unwrap();
    }
    check(&hidden, None);
    go(false, true).unwrap();
    check(&open, Some(&hidden));
    go(false, false).unwrap();
    check(&open, None);
}

#[test]
fn a_failed_move_puts_the_project_back() {
    let r = common::rig_with(|app| {
        app.fault = Some(std::sync::Arc::new(|p| if p == "relocate" { Err(awm_plugin_scopes::Fail::runtime("stopped")) } else { Ok(()) }));
    });
    common::bare_project(&r, "hid");
    let one = r.projects.join("hid/one");
    common::create(&r.op, "hid", "one").unwrap();
    private(&r, json!({"project": "hid", "private": true})).unwrap();
    assert_eq!(r.call("relocate", json!({"project": "hid", "private": true}), None).unwrap_err().message, "stopped");
    common::git(&one, &["status"]);
    assert_eq!(search(&r, json!({"project": "hid"}), None)["scopes"][0]["worktree"], json!(one.to_string_lossy()));
    assert!(!r.projects.join("hid").is_symlink() && !r.ws.join("private/projects/hid").exists());
}

#[test]
fn a_broken_marks_file_is_not_overwritten() {
    let r = common::rig();
    common::seeded(&r);
    let path = r.awm_dir.join("private.json");
    std::fs::write(&path, "{broken").unwrap();
    let e = private(&r, json!({"project": "proj-a", "private": true})).unwrap_err();
    assert_eq!(e.error_class, "MarksUnreadable");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{broken");
}

#[test]
fn a_mark_whose_slug_covers_another_is_refused() {
    let r = common::rig();
    let wts = common::seeded(&r);
    std::fs::create_dir_all(r.projects.join("proj/.bare")).unwrap();
    let e = private(&r, json!({"project": "proj", "private": true})).unwrap_err();
    assert!(e.error_class == "ValueError" && e.message.contains("proj-a"), "{e:?}");
    std::fs::create_dir_all(r.projects.join("proj_a/.bare")).unwrap();
    assert!(private(&r, json!({"project": "proj_a", "private": true})).unwrap_err().message.contains("share its slug prefix"));
    assert!(!r.awm_dir.join("marks/private.json").exists());

    let sibling = format!("{}-b", wts[0].display());
    r.op.write(|c| db::ensure_agent(c, "proj-a", "scope-1-b", &db::NewAgent { worktree: &sibling, status: "active", ..db::NewAgent::default() })).unwrap();
    assert!(private(&r, json!({"project": "proj-a", "scope": "scope-1", "private": true})).unwrap_err().message.contains("scope-1-b"));
}

fn peer_marks(r: &common::Rig) {
    common::seeded(r);
    std::fs::create_dir_all(r.projects.join("loose/.bare")).unwrap();
    private(r, json!({"project": "proj-a", "scope": "scope-1", "private": true})).unwrap();
    private(r, json!({"project": "proj-b", "private": true})).unwrap();
    private(r, json!({"project": "loose", "private": true})).unwrap();
}

#[test]
fn a_peer_search_lists_no_private_scope_or_project() {
    let r = common::rig();
    peer_marks(&r);
    for as_ in ["peer", "peer:altair"] {
        let out = search(&r, json!({}), Some(as_));
        assert_eq!(common::pairs(&out), [("proj-a".to_string(), "scope-2".to_string())]);
        let names: Vec<&str> = out["projects"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["proj-a"]);
        assert_eq!(search(&r, json!({"project": "proj-b"}), Some(as_))["scopes"], json!([]));
        assert_eq!(common::pairs(&search(&r, json!({"query": "scope"}), Some(as_))), [("proj-a".to_string(), "scope-2".to_string())]);
        assert!(!search(&r, json!({"query": "proj-b"}), Some(as_)).to_string().contains("proj-b"));
    }
    let out = search(&r, json!({}), None);
    assert_eq!(out["scopes"].as_array().unwrap().len(), 3);
    assert_eq!(out["projects"].as_array().unwrap().len(), 3);
}

#[test]
fn a_session_lists_no_private_project_it_works_outside_and_still_reaches_one_it_names() {
    let r = common::rig();
    peer_marks(&r);
    let listed = |scope: Option<&str>| {
        let out = r.call_in("search", json!({"status": "all"}), scope).unwrap();
        let names: Vec<String> = out["projects"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
        (common::pairs(&out).len(), names)
    };
    let strs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(listed(Some("proj-a/scope-2")), (1, strs(&["proj-a"])));
    assert_eq!(listed(None), (1, strs(&["proj-a"])));
    assert_eq!(listed(Some("proj-b/scope-3")), (2, strs(&["proj-a", "proj-b"])));
    assert_eq!(listed(Some("proj-a/scope-1")), (2, strs(&["proj-a"])));
    let named = r.call_in("resolve", json!({"project": "proj-b", "scope": "scope-3"}), Some("proj-a/scope-2")).unwrap();
    assert_eq!(named["exists"], json!(true));
}

#[test]
fn a_broken_marks_file_shows_a_peer_no_scope() {
    let r = common::rig();
    peer_marks(&r);
    std::fs::write(r.awm_dir.join("marks/private.json"), "{broken").unwrap();
    let out = search(&r, json!({}), Some("peer"));
    assert_eq!((out["scopes"].clone(), out["projects"].clone()), (json!([]), json!([])));
    assert_eq!(search(&r, json!({}), None)["scopes"].as_array().unwrap().len(), 3);
}

#[test]
fn a_peer_resolves_a_private_scope_as_missing() {
    let r = common::rig();
    peer_marks(&r);
    let resolve = |p: &str, s: &str, as_| r.call("resolve", json!({"project": p, "scope": s}), as_).unwrap();
    assert_eq!(resolve("proj-b", "scope-3", Some("peer")), json!({"exists": false, "project": "proj-b", "scope": "scope-3"}));
    assert_eq!(resolve("proj-b", "scope-3", None)["exists"], json!(true));
    assert_eq!(resolve("proj-a", "scope-2", Some("peer"))["exists"], json!(true));
    assert_eq!(r.call("ref_resolve", json!({"literal": "agent:proj-a/scope-1"}), Some("peer:altair")).unwrap(), Value::Null);
    assert_eq!(r.call("ref_resolve", json!({"literal": "proj-a/scope-1"}), None).unwrap(), json!({"kind": "agent", "project": "proj-a", "scope": "scope-1"}));
}

#[test]
fn a_peer_heal_reports_no_private_scope() {
    let r = common::rig();
    peer_marks(&r);
    let peer = r.call("heal", json!({"dry_run": true}), Some("peer")).unwrap();
    let local = r.call("heal", json!({"dry_run": true}), None).unwrap();
    let scopes: Vec<&str> = local["scopes"].as_array().unwrap().iter().map(|s| s["scope"].as_str().unwrap()).collect();
    assert_eq!(scopes, ["scope-1"]);
    assert_eq!((peer["scopes"].clone(), peer["count"].clone()), (json!([]), json!(0)));
    for key in ["unregistered_worktrees", "orphaned_rows", "audit_errors"] {
        assert!(peer[key].as_array().unwrap().iter().all(|row| !["proj-b", "loose"].contains(&row["project"].as_str().unwrap())));
    }
    let local_errors: Vec<&str> = local["audit_errors"].as_array().unwrap().iter().map(|e| e["project"].as_str().unwrap()).collect();
    assert!(local_errors.contains(&"proj-b") && local_errors.contains(&"loose"));
    assert_eq!(r.call("heal", json!({"project": "proj-b", "dry_run": true}), Some("peer")).unwrap()["audit_errors"], json!([]));
}

#[test]
fn a_peer_cannot_set_or_clear_a_mark() {
    let r = common::rig();
    common::seeded(&r);
    private(&r, json!({"project": "proj-a", "scope": "scope-1", "private": true})).unwrap();
    let before = privacy::marks().unwrap();
    for as_ in ["peer", "peer:altair"] {
        for args in [
            json!({"project": "proj-a", "private": true}),
            json!({"project": "proj-a", "private": false}),
            json!({"project": "no-such-project", "private": true}),
            json!({"project": "proj-a", "private": "maybe"}),
        ] {
            let e = r.call("private", args, Some(as_)).unwrap_err();
            assert_eq!((e.error_class.as_str(), e.message.as_str()), ("RuntimeError", "unknown function 'scope_private'"));
        }
    }
    assert_eq!(privacy::marks().unwrap(), before);
    assert_eq!(r.call("private", json!({"project": "proj-a", "private": true}), None).unwrap()["private"], json!(true));
}

#[test]
fn project_tags_reach_its_scopes_and_a_nearer_level_replaces_them() {
    let r = common::rig();
    common::seeded(&r);
    let out = tag(&r, json!({"project": "proj-a", "tags": ["tony"]}), None).unwrap();
    assert_eq!(out, json!({"project": "proj-a", "scope": null, "tags": ["tony"], "effective": ["tony"], "effective_from": "proj-a"}));
    let read = tag(&r, json!({"project": "proj-a", "scope": "scope-1"}), None).unwrap();
    assert_eq!((read["tags"].clone(), read["effective"].clone(), read["effective_from"].clone()), (json!([]), json!(["tony"]), json!("proj-a")));

    tag(&r, json!({"project": "proj-a", "tags": "tony"}), None).unwrap();
    tag(&r, json!({"project": "proj-a", "scope": "lab", "tags": ["lab"]}), None).unwrap();
    tag(&r, json!({"project": "proj-a", "scope": "lab/ana", "tags": ["lab", "ana"]}), None).unwrap();
    let eff = |p: &str, s: &str| r.op.effective_tags(p, Some(s)).unwrap();
    assert_eq!(eff("proj-a", "lab/bo"), ["lab"]);
    assert_eq!(eff("proj-a", "lab/ana/deep"), ["ana", "lab"]);
    assert_eq!(eff("proj-a", "scope-1"), ["tony"]);
    assert!(eff("proj-b", "scope-3").is_empty());
    let lab = tag(&r, json!({"project": "proj-a", "scope": "lab/ana/deep"}), None).unwrap();
    assert_eq!(lab["effective_from"], json!("proj-a/lab/ana"));
}

#[test]
fn tag_refuses_an_unknown_project_and_a_peer_write() {
    let r = common::rig();
    common::seeded(&r);
    assert_eq!(tag(&r, json!({"project": "nope", "tags": ["lab"]}), None).unwrap_err().error_class, "FileNotFoundError");
    tag(&r, json!({"project": "proj-a", "tags": ["tony"]}), None).unwrap();
    assert_eq!(tag(&r, json!({"project": "proj-a"}), Some("peer:capella")).unwrap()["tags"], json!(["tony"]));
    let e = tag(&r, json!({"project": "proj-a", "tags": ["lab"]}), Some("peer:capella")).unwrap_err();
    assert_eq!((e.error_class.as_str(), e.message.as_str()), ("ValueError", "scope tag: a peer may read tags, not set them"));
    private(&r, json!({"project": "proj-a", "private": true})).unwrap();
    assert_eq!(tag(&r, json!({"project": "proj-a"}), Some("peer")).unwrap_err().error_class, "FileNotFoundError");
}

#[test]
fn search_carries_tags_and_filters_by_them() {
    let r = common::rig();
    common::seeded(&r);
    tag(&r, json!({"project": "proj-a", "tags": ["tony"]}), None).unwrap();
    tag(&r, json!({"project": "proj-a", "scope": "scope-2", "tags": ["lab", "ana"]}), None).unwrap();
    let out = search(&r, json!({}), None);
    let by: Vec<(String, Value)> = out["scopes"].as_array().unwrap().iter().map(|s| (s["scope"].as_str().unwrap().into(), s["tags"].clone())).collect();
    assert_eq!(by, [("scope-1".into(), json!(["tony"])), ("scope-2".into(), json!(["ana", "lab"])), ("scope-3".into(), json!([]))]);
    let ptags: Vec<Value> = out["projects"].as_array().unwrap().iter().map(|p| p["tags"].clone()).collect();
    assert_eq!(ptags, [json!(["tony"]), json!([])]);
    assert_eq!(out["tags"], json!({"ana": 1, "lab": 1, "tony": 1}));

    assert_eq!(common::pairs(&search(&r, json!({"tag": "ana"}), None)), [("proj-a".into(), "scope-2".into())]);
    assert_eq!(common::pairs(&search(&r, json!({"tag": "Tony"}), None)), [("proj-a".into(), "scope-1".into())]);
    assert_eq!(search(&r, json!({"tag": "lab"}), None)["tags"], json!({"ana": 1, "lab": 1, "tony": 1}));
    assert_eq!(search(&r, json!({"tag": "collab"}), None)["scopes"], json!([]));
    let one = search(&r, json!({"project": "proj-a"}), None);
    assert!(one.get("tags").is_none() && one.get("projects").is_none());
    assert_eq!(one["scopes"][0]["tags"], json!(["tony"]));
    assert_eq!(r.call("resolve", json!({"project": "proj-a", "scope": "scope-1"}), None).unwrap()["tags"], json!(["tony"]));
}

/// A mask starts blank, is its scope's own, and goes with the scope. Only Houston reads it.
#[test]
fn a_scopes_mask_of_exhibits_ends_with_the_scope() {
    let r = common::rig();
    let bare = common::bare_project(&r, "p");
    common::git(&bare, &["worktree", "add", "-q", "../main", "main"]);
    for scope in ["a", "b"] {
        r.call("create", json!({"project": "p", "scope": scope}), None).unwrap();
    }
    assert_eq!(r.call("exhibits", json!({"project": "p"}), None).unwrap_err().error_class, "PermissionError");
    let sight = awm_sight::Sight::service();
    let ask = |scope: &str, expose: &[&str], hide: &[&str]| {
        let own = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        r.op.exhibits("p", Some(scope), &own(expose), &own(hide), &sight).unwrap()
    };
    assert_eq!(ask("a", &[], &[])["exposed"], json!([]));
    assert_eq!(ask("a", &["x2", "x1", "x1"], &[])["exposed"], json!(["x1", "x2"]));
    assert_eq!(ask("a", &[], &["x1"])["exposed"], json!(["x2"]));
    let other = ask("b", &[], &[]);
    assert_eq!((&other["exposed"], &other["hub"]), (&json!([]), &json!("main")));
    assert_eq!(other["roots"]["a"], json!(r.projects.join("p/a").to_string_lossy()));
    r.call("delete", json!({"project": "p", "scope": "a", "force": true}), None).unwrap();
    let gone = ask("a", &[], &[]);
    assert_eq!((&gone["exposed"], gone["roots"].get("a")), (&json!([]), None));
    private(&r, json!({"project": "p", "private": true})).unwrap();
    assert!(r.op.exhibits("p", Some("b"), &[], &[], &awm_sight::Sight::peer()).is_err(), "another node does not see a private project");
}
