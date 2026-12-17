//! The copy another node keeps of a journal: what each change sends, what starts it over, what a
//! private mark takes back, and who reads it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use awm_kb_journals::cache::Cache;
use awm_kb_journals::{Fail, Journals};
use awm_kb_source::approval::{Approval, Checker, GATE};
use awm_trust::session_grant::{testing::FakeApprover, Approver};
use serde_json::{json, Value};

use crate::common::*;

const EDGES: &str = "version: 1
nodes:
  capella: {role: desktop}
  alcor: {role: standby}
  mizar: {role: homebase}
  altair: {role: work}
edges:
  capella: {alcor: tailscale}
  mizar: {capella: tailscale, alcor: tailscale}
  altair: {alcor: tailscale}
";

const SESSION: &str = "cc0000000000000000000000000000000c";

struct Copied {
    r: Rig,
    cache: Arc<Cache>,
    tony: Arc<FakeApprover>,
    dir: tempfile::TempDir,
}

/// capella's journal, with a cache its link reaches.
async fn rig() -> Copied {
    let dir = tempfile::tempdir().unwrap();
    let tony = Arc::new(FakeApprover::default());
    let cache = Arc::new(Cache::open(dir.path(), Some(Arc::new(awm_embed::Stub::default())), Checker::new(tony.clone())).unwrap());
    let r = rig_on("capella").await;
    std::fs::write(r.dir.path().join("edges.yml"), EDGES).unwrap();
    *r.out.cache.lock().unwrap() = Some(cache.clone());
    Copied { r, cache, tony, dir }
}

impl Copied {
    /// Send what moved, from what the cache says it holds. Returns the ids of the posts sent.
    async fn push(&self) -> Vec<String> {
        self.r.out.pages.lock().unwrap().clear();
        self.r.j.sweep_changes().await.unwrap();
        assert!(self.r.j.push("alcor", &mut None).await.unwrap());
        let pages = self.r.out.pages.lock().unwrap();
        let mut ids: Vec<String> = pages.iter().flat_map(|p| p["posts"].as_array().unwrap()).map(|p| str_of(&p["row"]["id"])).collect();
        ids.sort();
        ids
    }

    /// Tony's approval of the session for `minutes`, or a lapsed one.
    async fn approval(&self, gate: &str, node: &str, minutes: i64) -> Approval {
        self.tony.approve(SESSION, gate, node, SESSION, minutes);
        let rec = self.tony.call("approval_get", json!({"request_id": SESSION})).await.unwrap();
        Approval { session: SESSION.into(), grant: rec["grant"].clone() }
    }

    async fn ids(&self, node: &str, private: bool) -> Result<Vec<String>, Fail> {
        let args = json!({"max": 100});
        let out = match private {
            true => self.cache.private_query(node, &self.approval(GATE, node, 60).await, &args).await?["capella"].clone(),
            false => self.cache.query("capella", node, &args).await?,
        };
        assert!(out["cached"].is_string() && out["veiled"] == json!(true));
        let mut ids: Vec<String> = out["exact"].as_array().unwrap().iter().map(|h| str_of(&h["id"])).collect();
        ids.sort();
        Ok(ids)
    }
}

fn sorted(ids: &[&String]) -> Vec<String> {
    let mut v: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

/// Every file under `dir` that holds `text`.
fn files_with(dir: &Path, text: &str) -> Vec<String> {
    let mut found = vec![];
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            found.extend(files_with(&p, text));
        } else if std::fs::read(&p).unwrap().windows(text.len()).any(|w| w == text.as_bytes()) {
            found.push(p.display().to_string());
        }
    }
    found
}

#[tokio::test]
async fn a_copy_takes_the_whole_journal_once_and_then_only_what_moved() {
    let _m = marks(&[]).await;
    let c = rig().await;
    let a = c.r.post("cedar", "dev", "agent:cedar/dev", "the turbine report", json!(["journal"])).await.id;
    let b = c.r.post("cedar", "dev", "agent:cedar/dev", "the second report", json!(["journal"])).await.id;
    assert_eq!(c.push().await, sorted(&[&a, &b]));
    assert!(c.push().await.is_empty(), "nothing moved");

    c.r.call("edit", json!({"post_id": a, "old": "turbine", "new": "compressor"})).await.unwrap();
    assert_eq!(c.push().await, [a.clone()]);
    let hit = c.cache.query("capella", "mizar", &json!({"text": {"$contains": "compressor report"}})).await.unwrap();
    assert_eq!(hit["exact"][0]["id"], json!(a));

    c.r.call("tag_add", json!({"name": "ui", "description": "ui work"})).await.unwrap();
    c.r.call("retag", json!({"post_id": b, "add": ["ui"]})).await.unwrap();
    assert_eq!(c.push().await, [b.clone()]);
    c.r.call("tag_edit", json!({"tag": "ui", "name": "screens"})).await.unwrap();
    assert_eq!(c.push().await, [b.clone()], "a renamed tag moves the posts that carry it");
    assert_eq!(c.cache.get("capella", "mizar", None, &b).await.unwrap()["tag"], json!(["journal", "screens"]));

    let reply = c.r.call("post", json!({"author": "agent:cedar/dev", "body": "and a comment", "reply_to": [a]})).await.unwrap();
    assert_eq!(c.push().await, sorted(&[&a, &str_of(&reply["post"]["id"])]), "a comment moves the thread's text too");
    assert!(str_of(&c.cache.get("capella", "mizar", None, &a).await.unwrap()["text"]).contains("and a comment"));

    let (s, p) = ("cc0000000000000000000000000000000a", "cc0000000000000000000000000000000b");
    if c.r.j.set_parent(s, p, "start", "capella", None).unwrap() {
        assert!(c.push().await.is_empty());
        assert_eq!(c.r.out.pages.lock().unwrap()[0]["links"][0]["parent"], json!(p));
    } else {
        panic!("the link was not recorded");
    }
}

#[tokio::test]
async fn a_post_without_its_number_is_found_by_the_sweep() {
    let _m = marks(&[]).await;
    let c = rig().await;
    let a = c.r.post("cedar", "dev", "agent:cedar/dev", "one", json!(["journal"])).await.id;
    let b = c.r.post("cedar", "dev", "agent:cedar/dev", "two", json!(["journal"])).await.id;
    c.push().await;
    // The previous build wrote a post and numbered nothing.
    c.r.sql().execute("DELETE FROM changes WHERE key = ?", [&a]).unwrap();
    assert_eq!(c.push().await, [a]);
    // A crash came between the number of a write and the write.
    c.r.sql().execute("UPDATE changes SET digest = 'of the text that was lost' WHERE key = ?", [&b]).unwrap();
    assert_eq!(c.push().await, [b]);
    // A number whose post was never stored sends nothing and stops nothing.
    c.r.sql().execute("INSERT INTO changes VALUES ('lost', (SELECT MAX(seq) + 1 FROM changes), 0, '')", []).unwrap();
    assert!(c.push().await.is_empty());
}

#[tokio::test]
async fn a_journal_restored_from_a_backup_starts_its_copy_over() {
    let _m = marks(&[]).await;
    let mut c = rig().await;
    let a = c.r.post("cedar", "dev", "agent:cedar/dev", "one", json!(["journal"])).await.id;
    c.push().await;
    let backup = tempfile::tempdir().unwrap();
    let copy = |from: &Path, to: &Path| assert!(std::process::Command::new("cp").arg("-a").arg(from.join("services")).arg(to).status().unwrap().success());
    copy(c.r.dir.path(), backup.path());
    let lost = c.r.post("cedar", "dev", "agent:cedar/dev", "two", json!(["journal"])).await.id;
    c.push().await;
    assert_eq!(c.ids("mizar", false).await.unwrap(), sorted(&[&a, &lost]));

    std::fs::write(backup.path().join("edges.yml"), EDGES).unwrap();
    c.r = from_dir(backup, "capella").await;
    *c.r.out.cache.lock().unwrap() = Some(c.cache.clone());
    // As many writes as were lost, so the numbers alone would match.
    let b = c.r.post("cedar", "dev", "agent:cedar/dev", "three", json!(["journal"])).await.id;
    let d = c.r.post("cedar", "dev", "agent:cedar/dev", "four", json!(["journal"])).await.id;
    assert_eq!(c.push().await, sorted(&[&a, &b, &d]));
    assert_eq!(c.ids("mizar", false).await.unwrap(), sorted(&[&a, &b, &d]));
    c.r = c.r.reopen().await;
    *c.r.out.cache.lock().unwrap() = Some(c.cache.clone());
    assert!(c.push().await.is_empty(), "a plain restart starts nothing over");
}

#[tokio::test]
async fn a_post_that_becomes_private_leaves_the_open_copy_and_its_files() {
    let guard = marks(&[("awm", Some("secret"))]).await;
    let c = rig().await;
    let open = c.r.post("cedar", "dev", "agent:cedar/dev", "plain words", json!(["journal"])).await.id;
    let later = c.r.post("avatar", "Face", "agent:avatar/Face", "Zyxomma petiolatum", json!(["journal"])).await.id;
    let hidden = c.r.post("awm", "secret", "agent:awm/secret", "hushed words", json!(["journal"])).await.id;
    c.r.call("tag_add", json!({"name": "avatar", "description": "x"})).await.unwrap();
    let tagged = c.r.post("cedar", "dev", "agent:cedar/dev", "tagged words", json!(["journal", "avatar"])).await.id;
    c.push().await;
    assert_eq!(c.ids("mizar", false).await.unwrap(), sorted(&[&open, &later, &tagged]));
    assert_eq!(c.ids("mizar", true).await.unwrap(), [hidden.clone()]);
    let files = Cache::path(c.dir.path()).join("capella").join("open");
    assert!(!files_with(&files, "petiolatum").is_empty(), "the bytes can be found while they are there");

    drop(guard);
    let _m = marks(&[("awm", Some("secret")), ("avatar", None)]).await;
    assert_eq!(c.push().await, sorted(&[&later, &tagged]));
    assert_eq!(c.r.out.pages.lock().unwrap()[0]["withdraw"].as_array().unwrap().len(), 2);
    assert_eq!(c.ids("mizar", false).await.unwrap(), [open.clone()]);
    assert_eq!(c.ids("mizar", true).await.unwrap(), sorted(&[&later, &hidden, &tagged]));
    assert_eq!(files_with(&files, "petiolatum"), Vec::<String>::new());
    let sql = awm_store::rusqlite::Connection::open(Cache::path(c.dir.path()).join("cache.db")).unwrap();
    let names: i64 = sql.query_row("SELECT COUNT(*) FROM tags WHERE name = 'avatar' AND NOT private", [], |r| r.get(0)).unwrap();
    assert_eq!(names, 0);

    break_marks();
    assert!(c.r.j.sweep_changes().await.is_err() && c.r.j.page(None).await.is_err(), "unreadable marks send nothing");
}

#[tokio::test]
async fn a_copy_answers_only_the_nodes_that_read_its_owner() {
    let _m = marks(&[]).await;
    let c = rig().await;
    let a = c.r.post("cedar", "dev", "agent:cedar/dev", "one", json!(["journal"])).await.id;
    c.push().await;
    for node in ["mizar", "capella"] {
        assert_eq!(c.ids(node, false).await.unwrap(), [a.clone()], "{node}");
        assert!(c.cache.get("capella", node, None, &a).await.is_ok());
    }
    for (owner, node) in [("capella", "altair"), ("lyra", "mizar")] {
        assert_eq!(c.cache.query(owner, node, &json!({})).await.unwrap_err().class, "Refused", "{node} of {owner}");
        for approval in [None, Some(c.approval(GATE, node, 60).await)] {
            assert_eq!(c.cache.get(owner, node, approval.as_ref(), &a).await.unwrap_err().class, "Refused");
        }
    }
    let approval = c.approval(GATE, "altair", 60).await;
    assert_eq!(c.cache.private_query("altair", &approval, &json!({})).await.unwrap(), json!({}), "an approval opens no journal its node may not read");
    let home = rig_on("capella").await;
    std::fs::write(home.dir.path().join("edges.yml"), EDGES).unwrap();
    assert_eq!(home.j.cache().err().unwrap().class, "Refused", "only the standby node keeps copies");
}

#[tokio::test]
async fn a_private_copy_opens_only_with_tonys_live_approval_of_that_session() {
    let _m = marks(&[("avatar", None)]).await;
    let c = rig().await;
    let id = c.r.post("avatar", "Face", "agent:avatar/Face", "hushed words", json!(["journal"])).await.id;
    c.push().await;
    let good = c.approval(GATE, "mizar", 60).await;
    let hits = c.cache.private_query("mizar", &good, &json!({"text": "hushed"})).await.unwrap();
    assert_eq!(hits["capella"]["exact"][0]["id"], json!(id));
    assert!(str_of(&c.cache.get("capella", "mizar", Some(&good), &id).await.unwrap()["text"]).contains("hushed words"));
    assert_eq!(c.cache.get("capella", "mizar", None, &id).await.unwrap_err().class, "ValueError", "without one the post does not exist");

    for (why, bad) in [
        ("another session's", Approval { session: "cc0000000000000000000000000000000d".into(), ..good.clone() }),
        ("another node's", c.approval(GATE, "altair", 60).await),
        ("another gate's", c.approval("tony_accounts", "mizar", 60).await),
        ("a lapsed one", c.approval(GATE, "mizar", -1).await),
        ("none", Approval { session: SESSION.into(), grant: json!(null) }),
    ] {
        assert_eq!(c.cache.private_query("mizar", &bad, &json!({})).await.unwrap_err().class, "PermissionError", "{why}");
        assert_eq!(c.cache.get("capella", "mizar", Some(&bad), &id).await.unwrap_err().class, "PermissionError", "{why}");
    }
}

/// Wait for a page that carries the post.
async fn sent(r: &Rig, id: &str) {
    let seen = || r.out.pages.lock().unwrap().iter().any(|p| p["posts"].as_array().unwrap().iter().any(|p| p["row"]["id"] == json!(id)));
    tokio::time::timeout(Duration::from_secs(30), async {
        while !seen() {
            r.out.paged.notified().await;
        }
    })
    .await
    .expect("the change was not sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_and_a_link_that_returns_each_send_at_once_and_no_write_waits() {
    let _m = marks(&[]).await;
    let c = rig().await;
    std::fs::create_dir_all(c.r.dir.path().join("run")).unwrap();
    let task = tokio::spawn(Journals::follow(c.r.j.clone()));
    let a = c.r.post("cedar", "dev", "agent:cedar/dev", "one", json!(["journal"])).await.id;
    sent(&c.r, &a).await;

    let cache = c.r.out.cache.lock().unwrap().take();
    let b = tokio::time::timeout(Duration::from_secs(10), c.r.post("cedar", "dev", "agent:cedar/dev", "two", json!(["journal"]))).await.expect("a write waited").id;
    *c.r.out.cache.lock().unwrap() = cache;
    let catalogue = c.r.dir.path().join("run/catalogue.json");
    std::fs::write(catalogue.with_extension("tmp"), "{}").unwrap();
    std::fs::rename(catalogue.with_extension("tmp"), &catalogue).unwrap();
    sent(&c.r, &b).await;
    let first: &Value = &c.r.out.pages.lock().unwrap()[0].clone();
    assert!(first["after"].is_null());
    task.abort();
}
