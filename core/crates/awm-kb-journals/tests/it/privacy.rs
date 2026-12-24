//! The private marks and the peer rules: what a caller outside a private project, or on another
//! node, cannot read, write or learn.

use awm_kb_journals::{Opts, Who};
use awm_kb_source::{Reader, Source};
use serde_json::json;

use crate::common::*;

const SEEDED: [(&str, &str); 5] =
    [("avatar", "Avatar"), ("avatar", "Avatar/dev"), ("awm", "dev"), ("awm", "secret"), ("awm", "secret/sub")];

async fn seeded(r: &Rig) -> Vec<String> {
    let mut ids = vec![];
    for (project, scope) in SEEDED {
        let p = r.post(project, scope, &format!("agent:{project}/{scope}"), &format!("entry {project} {scope}"), json!(["journal"])).await;
        ids.push(p.id);
    }
    ids
}

fn open_channel() -> Vec<(String, String)> {
    vec![("awm".into(), "dev".into())]
}

#[tokio::test]
async fn only_a_caller_inside_a_private_channel_reads_it() {
    let _m = marks(&[("avatar", None), ("awm", Some("secret"))]).await;
    let r = rig().await;
    let ids = seeded(&r).await;

    for who in [peer("altair"), session(Some("awm/dev"))] {
        assert_eq!(r.owners(json!({"tags": "journal"}), &who).await, open_channel(), "all channels: {who:?}");
        assert_eq!(r.owners(json!({"tags": "journal", "query": "entry"}), &who).await, open_channel(), "search: {who:?}");
        for (project, scope) in [("avatar", "Avatar"), ("awm", "secret/sub")] {
            assert!(r.owners(json!({"project": project, "scope": scope}), &who).await.is_empty(), "{project}/{scope}: {who:?}");
        }
        assert!(r.owners(json!({"post_id": ids[0]}), &who).await.is_empty(), "by id: {who:?}");
        assert_eq!(r.owners(json!({"post_id": ids[2]}), &who).await, open_channel(), "open post by id: {who:?}");
        for (verb, args) in [
            ("history", json!({"post_id": ids[0]})),
            ("edit", json!({"post_id": ids[0], "body": "x"})),
            ("retag", json!({"post_id": ids[0], "add": ["closed"]})),
            ("brief_read", json!({"project": "avatar", "scope": "Avatar"})),
            ("ack", json!({"project": "avatar", "scope": "Avatar"})),
            ("inbox", json!({"project": "avatar", "scope": "Avatar"})),
        ] {
            let e = r.call_as(verb, args, &who).await.expect_err(verb);
            assert_eq!(e.class, "ValueError", "{verb}: {who:?}");
        }
        let e = r.call_as("fetch", json!({"scope": "Avatar"}), &who).await.expect_err("a scope with no project");
        assert!(!e.message.contains("avatar"), "{}", e.message);
    }
    let inside = session(Some("avatar/Face"));
    assert_eq!(r.owners(json!({"tags": "journal"}), &inside).await.len(), 3, "its project, and what is open");
    assert_eq!(r.owners(json!({"post_id": ids[0]}), &inside).await.len(), 1);
    r.call_as("post", json!({"project": "avatar", "scope": "Face", "author": "a", "body": "b"}), &inside).await.unwrap();
    assert_eq!(r.owners(json!({"tags": "journal"}), &Who::service()).await.len(), 5);
    let general = json!({"project": "", "scope": "workspace", "author": "a", "body": "a decision for all", "tags": ["precedent"]});
    r.call_as("post", general, &inside).await.expect("a decision that holds beyond its project");
    assert_eq!(r.owners(json!({"tags": "precedent"}), &session(Some("awm/dev"))).await, [(String::new(), "workspace".into())]);
}

/// A session that starts another in a private project hands it work and reads its answers, and
/// finds nothing else of that project.
#[tokio::test]
async fn a_private_project_answers_the_scope_that_wrote_to_it() {
    let _m = marks(&[("avatar", None)]).await;
    let r = rig().await;
    let (outside, inside) = (session(Some("awm/dev")), session(Some("avatar/Face")));
    let post = |project: &str, scope: &str, author: &str, reply: Option<&str>| {
        json!({"project": project, "scope": scope, "author": author, "body": format!("from {author}"), "tags": ["message"], "reply_to": reply})
    };
    let id = |v: serde_json::Value| str_of(&v["post"]["id"]);
    let ask = id(r.call_as("post", post("avatar", "Face", "agent:awm/dev", None), &outside).await.expect("a scope it names"));
    let answer = id(r.call_as("post", post("", "", "agent:avatar/Face", Some(&ask)), &inside).await.unwrap());
    let other = id(r.call_as("post", post("avatar", "Face", "agent:avatar/Body", None), &inside).await.unwrap());

    let unread = r.call_as("inbox", json!({"project": "awm", "scope": "dev"}), &outside).await.unwrap();
    assert_eq!(unread["posts"].as_array().unwrap().iter().map(|p| str_of(&p["id"])).collect::<Vec<_>>(), [answer.clone()]);
    let read = r.call_as("fetch", json!({"post_id": answer}), &outside).await.unwrap();
    assert_eq!(read["posts"][0]["body"], json!("from agent:avatar/Face"));
    r.call_as("post", post("", "", "agent:awm/dev", Some(&answer)), &outside).await.expect("a reply to the answer");
    assert!(r.owners(json!({"post_id": other}), &outside).await.is_empty());
    assert!(r.owners(json!({"tags": "message"}), &outside).await.is_empty());
    assert!(r.owners(json!({"post_id": answer}), &session(Some("cedar/dev"))).await.is_empty(), "another scope");
}

#[tokio::test]
async fn a_peer_cannot_write_or_inbox_a_marked_scope_and_its_posts_carry_the_edge_identity() {
    let _m = marks(&[("avatar", None)]).await;
    let r = rig().await;
    let post = |project: &str| json!({"project": project, "scope": "main", "author": "agent:awm/dev", "body": "b"});

    let refused = r.call_as("post", post("avatar"), &peer("altair")).await.expect_err("marked");
    assert_eq!((refused.class, refused.message.as_str()), ("ValueError", "no scope avatar/main"));
    r.call_as("inbox", json!({"project": "avatar", "scope": "main"}), &peer("altair")).await.expect_err("peer inbox");

    let made = r.call_as("post", post("awm"), &peer("altair")).await.unwrap();
    assert_eq!(made["post"]["author"], json!("peer:altair"));
    assert_eq!(made["post"]["meta"]["claimed_author"], json!("agent:awm/dev"));
}

#[tokio::test]
async fn a_render_omits_the_channels_its_caller_may_not_read() {
    let _m = marks(&[("avatar", None), ("awm", Some("secret"))]).await;
    let r = rig().await;
    seeded(&r).await;
    let render = |project: &str, scope: &str, who: Who| {
        let (project, scope) = (project.to_string(), scope.to_string());
        let r = &r;
        async move { str_of(&r.call_as("render", json!({"project": project, "scope": scope}), &who).await.unwrap()["content"]) }
    };
    let peer_view = render("awm", "dev", peer("altair")).await;
    assert!(peer_view.contains("entry awm dev") && !peer_view.contains("entry awm secret"), "{peer_view}");
    assert!(!render("awm", "dev", session(Some("awm/dev"))).await.contains("entry awm secret"));
    assert!(render("awm", "dev", session(Some("awm/secret"))).await.contains("entry awm secret"));
    let marked = render("avatar", "Avatar", peer("altair")).await;
    assert!(marked.contains("No journal entries yet") && !marked.contains("entry avatar"), "{marked}");
}

#[tokio::test]
async fn a_tag_named_for_a_marked_project_hides_its_posts_and_itself_outside_it() {
    let _m = marks(&[("avatar", None)]).await;
    let r = rig().await;
    r.j.tag_add(&json!("avatar"), "the avatar project", "tony", None).await.unwrap();
    r.post("awm", "dev", "user:tony", "tagged", json!(["avatar"])).await;
    r.post("awm", "dev", "user:tony", "plain", json!(["message"])).await;

    let bodies = |got: serde_json::Value| -> Vec<String> {
        let mut b: Vec<String> = got["posts"].as_array().unwrap().iter().map(|p| str_of(&p["body"])).collect();
        b.sort();
        b
    };
    let args = json!({"project": "awm", "scope": "dev"});
    for (who, sees) in [(peer("altair"), false), (session(Some("awm/dev")), false), (session(Some("avatar/Face")), true), (Who::service(), true)] {
        let want: &[&str] = if sees { &["plain", "tagged"] } else { &["plain"] };
        assert_eq!(bodies(r.call_as("fetch", args.clone(), &who).await.unwrap()), want, "{who:?}");
        assert_eq!(names_of(&r.call_as("tag_list", json!({}), &who).await.unwrap()).contains(&"avatar".to_string()), sees, "{who:?}");
    }

    // marks that cannot be read hide everything from every caller but awm's own services
    break_marks();
    for who in [peer("altair"), session(Some("awm/dev")), session(Some("avatar/Face"))] {
        assert!(bodies(r.call_as("fetch", args.clone(), &who).await.unwrap()).is_empty(), "{who:?}");
        assert!(names_of(&r.call_as("tag_list", json!({}), &who).await.unwrap()).is_empty(), "{who:?}");
    }
    assert_eq!(bodies(r.call("fetch", args).await.unwrap()).len(), 2);
}

#[tokio::test]
async fn the_search_source_hides_marked_posts_outside_them() {
    let _m = marks(&[("avatar", None)]).await;
    let r = rig().await;
    let ids = seeded(&r).await;
    let get = |id: &str, who: Who| {
        let (r, id) = (&r, id.to_string());
        async move { r.call_as("journal_get", json!({"id": id}), &who).await }
    };
    for (who, sees) in [(peer("altair"), false), (session(Some("awm/dev")), false), (session(Some("avatar/Face")), true), (Who::service(), true)] {
        assert_eq!(get(&ids[0], who.clone()).await.map_err(|e| e.class).map(|_| ()), if sees { Ok(()) } else { Err("ValueError") }, "{who:?}");
        assert!(get(&ids[2], who.clone()).await.is_ok());
        let found = r.call_as("journal_query", json!({"query": "entry"}), &who).await.unwrap().to_string();
        assert!(found.contains(&ids[2]) && found.contains(&ids[0]) == sees, "{who:?}: {found}");
    }
}

/// The occupant of a seat that `AWM_KB_STANDING_REVEAL` names reads every private journal, through
/// the journal and through search. A name is the session's own to choose, so it grants nothing
/// without the seat engine's record on this node.
#[tokio::test]
async fn a_standing_seat_reads_every_private_journal() {
    const SEAT: &str = "seat:room/secretary/main";
    let _m = marks(&[("avatar", None), ("awm", Some("secret")), ("secretary", None)]).await;
    let dir = tempfile::tempdir().unwrap();
    let (j, out) = open_with(dir.path(), Opts { node: "home".into(), other_dbs: vec![], standing_reveal: vec![SEAT.into()] }).await.unwrap();
    let r = Rig { dir, j, out };
    let ids = seeded(&r).await;
    let seat = |node: &str, occupant: &str| json!({"name": "room/secretary/main", "session_name": SEAT, "occupant": occupant, "node": node});
    *r.out.seats.lock().unwrap() = json!({"channels": [seat("home", "cc0a"), seat("elsewhere", "cc0c")]});
    let all = r.owners(json!({"tags": "journal"}), &Who::service()).await;
    let as_ = |id: &str, name: Option<&str>| Who { session: Some(id.into()), name: name.map(str::to_string), ..session(Some("secretary/main")) };
    for (who, w, sees) in [
        ("the seat's occupant", as_("cc0a", Some(SEAT)), true),
        ("an ordinary session", as_("cc0b", None), false),
        ("a session that names itself the seat", as_("cc0b", Some(SEAT)), false),
        ("the occupant of a seat on another node", as_("cc0c", Some(SEAT)), false),
    ] {
        assert_eq!(r.owners(json!({"tags": "journal"}), &w).await, if sees { all.clone() } else { open_channel() }, "{who}");
        assert_eq!(r.call_as("inbox", json!({"project": "avatar", "scope": "Avatar"}), &w).await.is_ok(), sees, "{who}");
        let render = r.call_as("render", json!({"project": "awm", "scope": "dev"}), &w).await.unwrap().to_string();
        assert_eq!(render.contains("entry awm secret"), sees, "{who}");
        let reader = Reader { node: None, session: w.session.clone(), name: w.name.clone(), sight: w.sight() };
        assert_eq!(Source::get(&*r.j, &ids[0], &reader).await.unwrap().is_some(), sees, "search: {who}");
    }
}

#[tokio::test]
async fn tag_receive_takes_tags_only_from_an_edge_stamped_peer() {
    let r = rig().await;
    let tags = json!([remote(&"b".repeat(32), "from-altair", 10, 1, "altair")]);
    let got = r.call_as("tag_receive", json!({"tags": tags}), &Who::service()).await;
    assert_eq!(got.err().map(|e| e.class), Some("PermissionError"));
    assert!(r.j.tag_by_name("from-altair").unwrap().is_none());
    let got = r.call_as("tag_receive", json!({"tags": tags}), &peer("altair")).await.unwrap();
    assert_eq!(got["added"], json!(1));
    assert!(r.j.tag_by_name("from-altair").unwrap().is_some());
}
