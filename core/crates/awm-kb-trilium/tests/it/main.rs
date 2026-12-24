//! The trilium source follows a fake vault: a first pass, a burst of label writes read once, a
//! deleted note, the throttle on reads, and nothing for a caller on another node.

use awm_embed::Stub;
use awm_index::grammar::{parse_source, parse_text};
use awm_kb_source::{Ask, Reader, Source};
use awm_kb_trilium::{Changed, Trilium, Vault};
use futures_util::future::BoxFuture;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct FakeVault {
    notes: Mutex<BTreeMap<String, (Value, String)>>,
    lists: Mutex<usize>,
    reads: Mutex<Vec<String>>,
}

impl FakeVault {
    fn put(&self, id: &str, kind: &str, title: &str, body: &str, labels: &[(&str, &str)], blob: &str) {
        let attributes: Vec<Value> = labels.iter().map(|(n, v)| json!({"type": "label", "name": n, "value": v})).collect();
        let note = json!({"noteId": id, "title": title, "type": kind, "blobId": blob, "isProtected": false,
                          "utcDateModified": "2026-12-12 10:00:00.000Z", "attributes": attributes});
        self.notes.lock().unwrap().insert(id.into(), (note, body.into()));
    }

    fn reads(&self) -> Vec<String> {
        std::mem::take(&mut *self.reads.lock().unwrap())
    }
}

impl Vault for FakeVault {
    fn list(&self) -> BoxFuture<'_, Result<Vec<Value>, String>> {
        *self.lists.lock().unwrap() += 1;
        let out = self.notes.lock().unwrap().values().map(|(n, _)| n.clone()).collect();
        Box::pin(async move { Ok(out) })
    }

    fn body<'a>(&'a self, note_id: &'a str) -> BoxFuture<'a, Result<String, String>> {
        self.reads.lock().unwrap().push(note_id.into());
        let out = self.notes.lock().unwrap().get(note_id).map(|(_, b)| b.clone()).ok_or_else(|| format!("{note_id}: gone"));
        Box::pin(async move { out })
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    vault: Arc<FakeVault>,
    source: Arc<Trilium>,
}

async fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(FakeVault::default());
    vault.put("n1", "text", "Kitchen plan", "<p>Fish &amp; chips on <b>Friday</b></p>", &[("status", "Doing")], "b1");
    vault.put("n2", "code", "Script", "echo   kitchen\n\n", &[], "b2");
    vault.put("n3", "image", "Kitchen photo", "\u{89}PNG", &[], "b3");
    vault.put("_hidden", "text", "Kitchen system note", "kitchen", &[], "b4");
    let mut secret = vault.notes.lock().unwrap()["n1"].0.clone();
    secret["noteId"] = json!("n4");
    secret["isProtected"] = json!(true);
    vault.notes.lock().unwrap().insert("n4".into(), (secret, "kitchen secret".into()));
    let source = Trilium::open(dir.path(), Some(Arc::new(Stub::default())), vault.clone()).await.unwrap();
    Rig { _dir: dir, vault, source }
}

async fn found(r: &Rig, phrase: &str, filter: Value, reader: Reader) -> Vec<String> {
    let text = parse_text(&json!({"$contains": phrase})).unwrap();
    let source = parse_source(&filter, &awm_kb_trilium::fields(), "trilium", "query.trilium").unwrap();
    let out = r.source.query(Ask { text: Some(text), source, max: 20, vector: None, reader }).await.unwrap();
    assert_eq!(out["veiled"], true);
    let mut ids: Vec<String> = out["exact"].as_array().unwrap().iter().map(|h| h["id"].as_str().unwrap().to_string()).collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn a_pass_indexes_the_readable_notes_and_reads_each_body_once() {
    let r = rig().await;
    assert_eq!(r.source.pass().await.unwrap(), Changed { written: 3, deleted: 0, failed: 0 });
    assert_eq!(r.vault.reads(), ["n1", "n2"], "an image has no body worth reading");
    assert_eq!(found(&r, "kitchen", json!({}), Reader::default()).await, ["n1", "n2", "n3"]);
    assert_eq!(found(&r, "chips on friday", json!({}), Reader::default()).await, ["n1"]);
    assert_eq!(found(&r, "kitchen", json!({"label": "status=Doing"}), Reader::default()).await, ["n1"]);
    let doc = r.source.get("n1", &Reader::default()).await.unwrap().unwrap();
    assert_eq!(doc["text"], "Fish & chips on Friday");
    assert_eq!(r.source.get("n4", &Reader::default()).await.unwrap(), None, "a protected note is never indexed");

    for status in ["Done", "Doing", "Blocked", "Done"] {
        r.vault.put("n1", "text", "Kitchen plan", "<p>Fish &amp; chips on <b>Friday</b></p>", &[("status", status)], "b1");
    }
    assert_eq!(r.source.pass().await.unwrap().written, 1, "a burst of label writes is one write");
    assert_eq!(r.vault.reads(), ["n1"]);
    assert_eq!(found(&r, "kitchen", json!({"label": "status=Done"}), Reader::default()).await, ["n1"]);
    assert_eq!(r.source.pass().await.unwrap(), Changed::default(), "an unchanged vault reads nothing");
    assert!(r.vault.reads().is_empty());

    r.vault.notes.lock().unwrap().remove("n2");
    assert_eq!(r.source.pass().await.unwrap().deleted, 1);
    assert_eq!(found(&r, "kitchen", json!({}), Reader::default()).await, ["n1", "n3"]);
}

#[tokio::test]
async fn a_query_reads_the_vault_at_most_once_a_minute_and_a_peer_gets_nothing() {
    let r = rig().await;
    assert_eq!(found(&r, "kitchen", json!({}), Reader::default()).await, ["n1", "n2", "n3"], "the first query waits for its pass");
    r.vault.put("n5", "text", "Kitchen list", "<p>kitchen</p>", &[], "b5");
    assert_eq!(found(&r, "kitchen", json!({}), Reader::default()).await, ["n1", "n2", "n3"], "the next pass is not due");
    assert_eq!(*r.vault.lists.lock().unwrap(), 1);

    let peer = Reader { node: Some("altair".into()), session: None, name: None, sight: awm_sight::Sight::peer() };
    assert!(found(&r, "kitchen", json!({}), peer.clone()).await.is_empty());
    assert_eq!(r.source.get("n1", &peer).await.unwrap(), None);
    assert_eq!(*r.vault.lists.lock().unwrap(), 1, "a peer's query starts no pass");
}
