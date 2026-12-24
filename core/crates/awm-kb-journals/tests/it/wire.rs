//! What the gateway, the hooks and the CLI rely on: the describe surface and the answers.

use std::collections::BTreeMap;

use awm_kb_journals::verbs::specs;
use awm_kb_journals::{Fail, Who};
use serde_json::{json, Value};

use crate::common::*;

#[test]
fn describe_lists_every_verb_with_its_required_params() {
    let want: &[(&str, &[&str])] = &[
        ("edit", &["post_id"]),
        ("history", &["post_id"]),
        ("addenda", &[]),
        ("post", &["author", "body"]),
        ("fetch", &[]),
        ("reads", &[]),
        ("note_read", &["post_id"]),
        ("inbox", &["project", "scope"]),
        ("ack", &["project", "scope"]),
        ("tag_add", &["description", "name"]),
        ("tag_edit", &["tag"]),
        ("tag_list", &[]),
        ("retag", &["post_id"]),
        ("tag_receive", &["tags"]),
        ("brief_read", &["project", "scope"]),
        ("brief_history", &["project", "scope"]),
        ("brief_set", &["project", "scope", "text"]),
        ("brief_edit", &["new", "old", "project", "scope"]),
        ("render", &["project", "scope"]),
        ("cache_push", &[]),
        ("cache_query", &["owner"]),
        ("cache_private", &["approval"]),
        ("cache_get", &["id", "owner"]),
        ("journal_query", &[]),
        ("journal_get", &["id"]),
        ("precedent_import", &[]),
        ("lineage", &[]),
        ("session_parent", &["parent", "session_id"]),
        ("lineage_import", &["path"]),
    ];
    let want: BTreeMap<String, Vec<String>> =
        want.iter().map(|(v, req)| (v.to_string(), req.iter().map(|r| r.to_string()).collect())).collect();
    let got: BTreeMap<String, Vec<String>> = specs()
        .iter()
        .map(|(verb, _, params)| {
            let mut req: Vec<String> = params
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["required"] == json!(true))
                .map(|p| str_of(&p["name"]))
                .collect();
            req.sort();
            (verb.to_string(), req)
        })
        .collect();
    assert_eq!(got, want);
}

#[tokio::test]
async fn post_answers_with_the_post_and_a_reply_joins_its_threads_channel() {
    let r = rig().await;
    let first = r.call("post", json!({"project": "awm", "scope": "dev", "author": "tony", "body": "first"})).await.unwrap();
    assert_eq!(keys(&first), ["post", "wake"]);
    let post = &first["post"];
    assert_eq!(keys(post), ["author", "body", "id", "meta", "project", "scope", "tags", "ts"]);
    assert_eq!((post["author"].as_str(), post["tags"].clone()), (Some("user:tony"), json!(["message"])));

    let reply = r.call("post", json!({"reply_to": [post["id"]], "author": "agent:awm/dev", "body": "second"})).await.unwrap();
    let c = &reply["post"];
    assert_eq!((c["project"].as_str(), c["scope"].as_str()), (Some("awm"), Some("dev")));
    assert_eq!((c["reply_to"].clone(), c["thread"].clone()), (json!([post["id"]]), post["id"].clone()));
}

#[tokio::test]
async fn a_message_wakes_the_scopes_live_sessions_and_a_journal_does_not() {
    let r = rig().await;
    *r.out.live.lock().unwrap() = vec!["cc-seat".into(), "cc-me".into()];
    let mut me = Who::service();
    me.session = Some("cc-me".into());
    let post = |tags: Value, wake: Value| json!({"project": "awm", "scope": "dev", "author": "tony", "tags": tags, "wake": wake, "body": "x"});
    for (tags, wake, want) in [
        (json!([]), Value::Null, Some(json!({"woke": ["cc-seat"]}))),
        (json!(["journal"]), Value::Null, None),
        (json!([]), json!(false), None),
        (json!(["journal"]), json!(true), Some(json!({"woke": ["cc-seat"]}))),
    ] {
        let out = r.call_as("post", post(tags.clone(), wake.clone()), &me).await.unwrap();
        assert_eq!(out.get("wake").cloned(), want, "tags {tags} wake {wake}");
    }
    let woken = r.out.woken.lock().unwrap().clone();
    assert_eq!(woken.len(), 2);
    let (scope, skip, text) = &woken[0];
    assert_eq!((scope.as_str(), skip.as_str()), ("awm/dev", "cc-me"));
    assert!(text.contains("journal(verb=\"fetch\"") && !text.contains(" x"), "{text}");

    r.out.live.lock().unwrap().clear();
    let out = r.call("post", post(json!([]), Value::Null)).await.unwrap();
    assert_eq!(out["wake"], json!({"woke": [], "skipped": "no live session in awm/dev on home"}));
}

#[tokio::test]
async fn fetch_answers_a_channel_a_search_and_a_post_with_its_thread() {
    let r = rig().await;
    let root = r.post("awm", "dev", "user:tony", "root post", json!(["message"])).await;
    let comment = r.call("post", json!({"reply_to": [root.id], "author": "user:tony", "body": "a comment"})).await.unwrap();

    let channel = r.call("fetch", json!({"project": "awm", "scope": "dev"})).await.unwrap();
    assert_eq!(keys(&channel), ["posts", "total"]);
    assert_eq!(channel["total"], json!(2));

    let one = r.call("fetch", json!({"post_id": root.id})).await.unwrap();
    assert_eq!(keys(&one), ["posts", "thread", "total"]);
    assert_eq!(one["posts"][0]["comments"], json!(1));
    assert_eq!(one["thread"][0]["id"], comment["post"]["id"]);
    assert_eq!(one["thread"][0]["replies"], json!([]));

    let missing = r.call("fetch", json!({"post_id": "nope"})).await.unwrap();
    assert_eq!(missing, json!({"posts": [], "total": 0}));
}

#[tokio::test]
async fn render_answers_markdown_and_its_line_count() {
    let r = rig().await;
    r.post("awm", "dev", "agent:awm/dev", "did the thing", json!(["journal"])).await;
    let out = r.call("render", json!({"project": "awm", "scope": "dev"})).await.unwrap();
    assert_eq!(keys(&out), ["content", "history_lines"]);
    let content = out["content"].as_str().unwrap();
    assert!(content.starts_with("# Project History: awm"), "{content}");
    assert!(content.contains("## This Scope's Journal (dev)"), "{content}");
    assert_eq!(out["history_lines"].as_u64().unwrap() as usize, content.lines().count());
}

#[tokio::test]
async fn inbox_lists_unread_lines_with_the_cursor_and_the_ack_id() {
    let r = rig().await;
    let a = r.post_at("awm", "dev", "user:tony", "# Heading\nbody one", json!(["message"]), Some(1000)).await;
    let inbox = r.call("inbox", json!({"project": "awm", "scope": "dev"})).await.unwrap();
    assert_eq!(keys(&inbox), ["ack_through", "cursor", "more", "next", "posts", "project", "scope", "tags", "total", "unread"]);
    assert_eq!((inbox["unread"].clone(), inbox["cursor"].clone(), inbox["ack_through"].clone()), (json!(1), Value::Null, json!(a.id)));
    assert_eq!(keys(&inbox["posts"][0]), ["age", "asks", "author", "chars", "gist", "id"]);
    assert_eq!(inbox["posts"][0]["gist"], json!("Heading"));
}

#[tokio::test]
async fn failures_carry_the_class_the_python_raised() {
    let r = rig().await;
    let existing = r.post("awm", "dev", "user:tony", "x", json!(["message"])).await;
    let trusted = Who::service();
    let cases: Vec<(&str, Value, Who, &str)> = vec![
        ("post", json!({"author": "tony", "body": "no home"}), trusted.clone(), "ValueError"),
        ("post", json!({"project": "awm", "scope": "dev", "author": "peer:x", "body": "b"}), trusted.clone(), "ValueError"),
        ("tag_add", json!({"name": "fresh", "description": ""}), trusted.clone(), "TagError"),
        ("ack", json!({"project": "awm", "scope": "dev", "through": "nope"}), trusted.clone(), "ValueError"),
        ("edit", json!({"post_id": "nope", "body": "b"}), trusted.clone(), "ValueError"),
        ("edit", json!({"post_id": existing.id, "body": "x"}), trusted.clone(), "ValueError"),
        ("fetch", json!({}), Who::default(), "Refused"),
        ("no_such_verb", json!({}), trusted.clone(), "RuntimeError"),
    ];
    for (verb, args, who, class) in cases {
        let got: Result<Value, Fail> = r.call_as(verb, args.clone(), &who).await;
        assert_eq!(got.err().map(|e| e.class), Some(class), "{verb} {args}");
    }
}

#[tokio::test]
async fn reads_tells_an_opened_journal_from_a_listed_one() {
    let r = rig().await;
    let reader = format!("cc{}", "1".repeat(32));
    let me = Who { session: Some(reader.clone()), ..Who::service() };
    let (a, b) = (r.post("awm", "dev", "agent:awm/dev", "a", json!(["journal"])).await, r.post("awm", "dev", "agent:awm/dev", "b", json!(["journal"])).await);
    let opened = || async { r.call("reads", json!({"sessions": [reader, "not an id"]})).await.unwrap()["opened"].clone() };

    r.call_as("fetch", json!({"project": "awm", "scope": "dev"}), &me).await.unwrap();
    assert_eq!(opened().await, json!({}), "a list opens nothing");

    r.call_as("fetch", json!({"post_id": b.id}), &me).await.unwrap();
    r.call_as("fetch", json!({"project": "awm", "scope": "dev"}), &me).await.unwrap();
    let got = opened().await;
    let rows = got[&reader].as_array().unwrap();
    assert_eq!((rows.len(), rows[0]["journal"].clone(), rows[0]["project"].clone()), (1, json!(b.id), json!("awm")));

    let mine = r.call_as("reads", json!({}), &me).await.unwrap();
    let marks: BTreeMap<String, bool> = mine["reads"].as_array().unwrap().iter().map(|x| (str_of(&x["journal"]), x["opened"].is_i64())).collect();
    assert_eq!(marks, BTreeMap::from([(a.id, false), (b.id, true)]), "both stay candidates to cite, and a later list keeps the mark");
}

#[tokio::test]
async fn many_sessions_parents_come_in_one_answer_with_their_own_parents() {
    let r = rig().await;
    let ids: Vec<String> = (1..=4u8).map(|n| format!("cc{n:032x}")).collect();
    for (s, p) in [(1, 0), (2, 1)] {
        r.call("session_parent", json!({"session_id": ids[s], "parent": ids[p]})).await.unwrap();
    }
    let got = r.call("lineage", json!({"sessions": [ids[2], ids[3], ids[2], "not an id"]})).await.unwrap();
    let links: Vec<(String, String)> = got["edges"].as_array().unwrap().iter().map(|e| (str_of(&e["from"]), str_of(&e["to"]))).collect();
    assert_eq!(links, [(ids[2].clone(), ids[1].clone()), (ids[1].clone(), ids[0].clone())]);
}

#[tokio::test]
async fn a_handover_stands_beside_the_start_and_only_this_node_reads_its_text() {
    let r = rig().await;
    let ids: Vec<String> = (1..=3u8).map(|n| format!("cc{n:032x}")).collect();
    let link = |parent: usize, how: &str, text: &str| json!({"session_id": ids[2], "parent": ids[parent], "how": how, "node": "altair", "text": text});
    for (args, new) in [(link(0, "start", ""), true), (link(1, "continued", "the work"), true), (link(1, "seeded", "again"), false), (link(1, "clear", ""), false)] {
        assert_eq!(r.call("session_parent", args.clone()).await.unwrap()["recorded"], json!(new), "{args}");
    }
    r.call("session_parent", link(1, "adopted", "")).await.expect_err("an unknown how");

    let ask = json!({"sessions": [ids[2]], "text": true});
    let edges = |v: Value| -> Vec<(String, String, Value)> { v["edges"].as_array().unwrap().iter().map(|e| (str_of(&e["to"]), str_of(&e["how"]), e["text"].clone())).collect() };
    let want = |text: Value| vec![(ids[1].clone(), "continued".to_string(), text), (ids[0].clone(), "start".to_string(), Value::Null)];
    assert_eq!(edges(r.call("lineage", ask.clone()).await.unwrap()), want(json!("the work")));

    let _marks = marks(&[]).await;
    let houston = Who { plugin: Some("houston".into()), ..peer("away") };
    assert_eq!(edges(r.call_as("lineage", ask.clone(), &houston).await.unwrap()), want(Value::Null));
    r.call_as("reads", ask.clone(), &houston).await.expect("Houston reads the history of every node");
    let cooperative = Who { trust: Some("cooperative".into()), ..houston.clone() };
    for who in [peer("away"), Who { plugin: Some("other".into()), ..peer("away") }, cooperative] {
        for verb in ["reads", "lineage"] {
            r.call_as(verb, ask.clone(), &who).await.expect_err("a session's history stays on its node");
        }
    }
    let follows = |v: Value| -> Vec<String> { edges(v).into_iter().filter(|e| e.1 == "follows").map(|e| e.0).collect() };
    for (parent, new, now) in [(&ids[0], true, vec![ids[0].clone()]), (&ids[1], true, vec![ids[1].clone()]), (&ids[1], false, vec![ids[1].clone()]), (&String::new(), true, vec![])] {
        let args = json!({"session_id": ids[2], "parent": parent, "how": "follows"});
        assert_eq!(r.call("session_parent", args).await.unwrap()["recorded"], json!(new), "{parent}");
        let got = r.call("lineage", ask.clone()).await.unwrap();
        assert_eq!(follows(got.clone()), now, "the last one named stands");
        assert_eq!(edges(got).into_iter().filter(|e| e.1 != "follows").collect::<Vec<_>>(), want(json!("the work")), "beside the others");
    }

    r.call_as("session_parent", link(0, "seeded", "x"), &houston).await.expect_err("a link is written on its own node");
}

#[tokio::test]
async fn a_sessions_vector_is_the_average_of_the_journals_the_caller_may_see() {
    let r = rig_with_model().await;
    let ids: Vec<String> = (1..=2u8).map(|n| format!("cc{n:032x}")).collect();
    for (project, session, body) in [("awm", 0, "one body"), ("awm", 0, "another body"), ("avatar", 1, "hidden body")] {
        let args = json!({"project": project, "scope": "dev", "author": "agent:awm/dev", "tags": ["journal"], "meta": {"session": ids[session]}, "body": body});
        r.call("post", args).await.unwrap();
    }
    let _marks = marks(&[("avatar", None)]).await;
    let mine = r.j.session_vectors(&ids, &Who::service().sight()).await.unwrap();
    assert_eq!((mine.len(), mine[&ids[0]].len()), (2, awm_embed::MINILM.dim));
    let theirs = r.j.session_vectors(&ids, &peer("away").sight()).await.unwrap();
    assert_eq!(theirs.keys().collect::<Vec<_>>(), [&ids[0]]);
    let covered = r.call("fetch", json!({"session": ids[1], "tags": "journal"})).await.unwrap();
    assert_eq!((covered["total"].clone(), covered["posts"][0]["body"].clone()), (json!(1), json!("hidden body")));
}
