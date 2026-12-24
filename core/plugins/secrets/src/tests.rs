use std::sync::Mutex;

use awm_trust::grant::{payload_digest, sign_envelope};
use ed25519_dalek::SigningKey;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::*;
use crate::desk::{on_site, Answer, Purchase, Use};
use crate::vault::{item_of, Item, Kind, Level, Secret, Vault};

struct Place(Level, Mutex<Vec<Value>>);

impl Vault for Place {
    fn items(&self) -> BoxFuture<'_, Result<Vec<Item>, String>> {
        Box::pin(async { Ok(self.1.lock().unwrap().iter().filter_map(|r| item_of(r, self.0)).collect()) })
    }
    fn secret<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Secret, String>> {
        Box::pin(async move { vault::secret_of(self.1.lock().unwrap().iter().find(|r| r["id"] == id).unwrap()) })
    }
}

/// awm as the desk sees it: one approval at a time, decided by the test.
struct Fake {
    key: SigningKey,
    filed: Mutex<Vec<Value>>,
    decided: Mutex<Option<&'static str>>,
}

impl Outside for Fake {
    fn call<'a>(&'a self, _node: Option<&'a str>, tool: &'a str, verb: &'a str, args: Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            Ok(match (tool, verb) {
                ("channel", "holds_seat") => json!({"holds": args["session"] == "ccsecretary" && args["seat"] == "secretary/main"}),
                ("operations", "approval_request") => {
                    let mut filed = self.filed.lock().unwrap();
                    filed.push(args);
                    *self.decided.lock().unwrap() = None;
                    json!({"ok": true, "request_id": format!("q{}", filed.len()), "modal_url": "https://auth.example/q"})
                }
                ("operations", "approval_get") => {
                    let id = args["request_id"].as_str().unwrap();
                    let payload = &self.filed.lock().unwrap()[id[1..].parse::<usize>().unwrap() - 1]["payload"];
                    let body = json!({"kind": "window", "request_id": id, "payload_sha256": payload_digest(payload), "not_before": 0, "not_after": 9_000_000_000i64});
                    let status = self.decided.lock().unwrap().unwrap_or("pending");
                    json!({"status": status, "grant": if status == "approved" { sign_envelope(&self.key, "grant", body) } else { Value::Null }})
                }
                other => panic!("{other:?}"),
            })
        })
    }
}

struct Bench {
    desk: Arc<Desk>,
    awm: Arc<Fake>,
    everyday: Arc<Place>,
    dir: tempfile::TempDir,
}

fn fake(seed: u8) -> Arc<Fake> {
    Arc::new(Fake { key: SigningKey::from_bytes(&[seed; 32]), filed: Mutex::default(), decided: Mutex::default() })
}

fn desk(places: Vec<Arc<dyn Vault>>, awm: Arc<Fake>, signer: &Fake, dir: &Path) -> Arc<Desk> {
    Arc::new(Desk::new(places, awm, signer.key.verifying_key().to_bytes(), "secretary/main".into(), "mizar".into(), dir).unwrap())
}

fn bench() -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let login = |id: &str, name: &str, uri: &str| json!({"id": id, "type": 1, "name": name, "revisionDate": "r1", "login": {"username": "u", "password": "hunter2", "uris": [{"uri": uri}]}});
    let everyday = Arc::new(Place(Level::Everyday, Mutex::new(vec![login("a", "Library", "https://www.library.example/login")])));
    let card = json!({"id": "c", "type": 3, "name": "Visa", "revisionDate": "r1", "card": {"number": "4111111111111111", "code": "123"}});
    let ask = Arc::new(Place(Level::Ask, Mutex::new(vec![login("b", "Main Google", "https://accounts.google.com"), card])));
    let awm = fake(7);
    Bench { desk: desk(vec![everyday.clone(), ask], awm.clone(), &awm, dir.path()), awm, everyday, dir }
}

fn use_of(session: &str, item: &str, host: &str) -> Use {
    serde_json::from_value(json!({"asker": {"session": session, "node": "mizar"}, "item": item, "host": host})).unwrap()
}

fn said(a: &Answer) -> &'static str {
    match a {
        Answer::Secret(..) => "secret",
        Answer::Wait { .. } => "wait",
        Answer::Refused(_) => "refused",
    }
}

#[tokio::test]
async fn the_level_and_the_asker_decide_whether_a_tap_is_due() {
    for (session, node, item, host, want) in [
        ("ccsecretary", "mizar", "library", "library.example", "secret"),
        ("ccsecretary", "altair", "library", "library.example", "wait"),
        ("ccother", "mizar", "library", "library.example", "wait"),
        ("ccsecretary", "mizar", "main google", "accounts.google.com", "wait"),
        ("ccsecretary", "mizar", "library", "library.example.evil.test", "refused"),
        ("ccsecretary", "mizar", "visa", "shop.example", "refused"),
        ("ccsecretary", "mizar", "nothing", "library.example", "refused"),
    ] {
        let mut u = use_of(session, item, host);
        u.asker.node = node.into();
        assert_eq!(said(&bench().desk.take(&u).await), want, "{session}@{node} {item} on {host}");
    }
}

#[tokio::test]
async fn an_approval_opens_one_use_of_exactly_what_tony_saw() {
    let b = bench();
    let buy = |amount: &str| {
        let mut u = use_of("ccsecretary", "Visa", "shop.example");
        u.purchase = Some(Purchase { amount: amount.into(), currency: "CAD".into(), items: "1 kettle".into(), address: None, renews: None });
        u
    };
    assert_eq!(said(&b.desk.take(&buy("45.20")).await), "wait");
    let filed = b.awm.filed.lock().unwrap()[0].clone();
    assert!(["shop.example", "45.20 CAD", "Visa", "1 kettle"].iter().all(|w| filed["reason"].as_str().unwrap().contains(w)), "{filed}");
    assert_eq!((&filed["session_id"], &filed["session_node"], &filed["payload"]["gate"]), (&json!("ccsecretary"), &json!("mizar"), &json!("secret_use")));

    assert_eq!(said(&b.desk.take(&buy("45.20")).await), "wait", "still pending");
    assert_eq!(b.awm.filed.lock().unwrap().len(), 1, "the same use files one request");
    *b.awm.decided.lock().unwrap() = Some("approved");
    let Answer::Secret(s) = b.desk.take(&buy("45.20")).await else { panic!("approved") };
    assert_eq!(s.0["number"], "4111111111111111");
    assert_eq!(said(&b.desk.take(&buy("45.20")).await), "wait", "the approval is spent");

    *b.awm.decided.lock().unwrap() = Some("approved");
    assert_eq!(said(&b.desk.take(&buy("99.00")).await), "wait", "another amount needs another tap");
    *b.awm.decided.lock().unwrap() = Some("denied");
    assert_eq!(said(&b.desk.take(&buy("99.00")).await), "refused");

    // The card a shop holds needs the same tap, and no item of the vault.
    let mut saved = buy("12.00");
    saved.item = String::new();
    assert_eq!(said(&b.desk.take(&saved).await), "wait");
    *b.awm.decided.lock().unwrap() = Some("approved");
    let Answer::Secret(s) = b.desk.take(&saved).await else { panic!("approved") };
    assert_eq!(s.0, json!({}));
    assert_eq!(said(&b.desk.take(&saved).await), "wait", "the approval is spent");
}

#[tokio::test]
async fn an_approval_that_alcors_approver_did_not_sign_opens_nothing() {
    let b = bench();
    let forger = fake(8);
    let desk = desk(vec![b.everyday.clone()], forger.clone(), &b.awm, b.dir.path());
    let u = use_of("ccother", "Library", "library.example");
    desk.take(&u).await;
    *forger.decided.lock().unwrap() = Some("approved");
    assert_eq!(said(&desk.take(&u).await), "wait");
}

#[tokio::test]
async fn a_refused_login_is_held_and_asked_about_once_until_tony_changes_it() {
    let b = bench();
    let u = use_of("ccsecretary", "Library", "library.example");
    b.desk.refused(&u).await.unwrap();
    b.desk.refused(&u).await.unwrap();
    assert_eq!(b.awm.filed.lock().unwrap().iter().map(|f| f["type"].clone()).collect::<Vec<_>>(), ["ask"]);
    let Answer::Refused(why) = b.desk.take(&u).await else { panic!("held") };
    assert!(why.contains("refused"), "{why}");
    assert!(b.desk.list(None).await.unwrap()["items"][0]["refused"].is_string());
    b.everyday.1.lock().unwrap()[0]["revisionDate"] = json!("r2");
    assert_eq!(said(&b.desk.take(&u).await), "secret");
}

#[tokio::test]
async fn neither_the_list_nor_the_state_folder_holds_a_secret() {
    let b = bench();
    let list = b.desk.list(None).await.unwrap().to_string();
    assert!(list.contains("Library") && list.contains("Visa"));
    b.desk.take(&use_of("ccsecretary", "Library", "library.example")).await;
    b.desk.take(&use_of("ccother", "Library", "library.example")).await;
    let mut all = list;
    for f in std::fs::read_dir(b.dir.path()).unwrap() {
        all += &std::fs::read_to_string(f.unwrap().path()).unwrap();
    }
    assert!(all.contains("\"used\"") && !all.contains("hunter2") && !all.contains("4111"), "{all}");
}

#[tokio::test]
async fn the_door_opens_to_one_account() {
    // SAFETY: getuid cannot fail and touches no memory.
    let me = unsafe { libc::getuid() };
    for (uid, want) in [(me, "secret"), (me + 1, "refused")] {
        let b = bench();
        let path = b.dir.path().join("door.sock");
        tokio::spawn(door::serve(door::bind(&path).unwrap(), b.desk.clone(), uid));
        let mut s = tokio::net::UnixStream::connect(&path).await.unwrap();
        let call = json!({"op": "take", "asker": {"session": "ccsecretary", "node": "mizar"}, "item": "Library", "host": "library.example"});
        s.write_all(format!("{call}\n").as_bytes()).await.unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).await.unwrap();
        assert!(!serde_json::from_str::<Value>(&line).unwrap()[want].is_null(), "{line}");
    }
}

#[test]
fn a_page_is_the_items_site_only_on_a_saved_host_or_under_it() {
    let saved = ["www.shop.example".to_string(), "accounts.google.com".to_string()];
    for (host, want) in [
        ("shop.example", true),
        ("www.shop.example", true),
        ("pay.shop.example", true),
        ("evilshop.example", false),
        ("shop.example.evil.test", false),
        ("google.com", false),
        ("mail.google.com", false),
        ("accounts.google.com", true),
    ] {
        assert_eq!(on_site(host, &saved), want, "{host}");
    }
}

/// Against a real Vaultwarden and Bitwarden's client: `AWM_SECRETS_TEST` names the server and the
/// client, and the plugin's own credentials come from the environment. Without it this passes.
#[tokio::test]
async fn bitwardens_client_reads_each_place_and_only_its_own() {
    let Ok(at) = std::env::var("AWM_SECRETS_TEST") else {
        eprintln!("skipped: no test vault");
        return;
    };
    let (server, bw) = at.split_once(' ').unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cfg = crate::Config { server: server.into(), bw: bw.into(), door: "/x".into(), browser_uid: 0, seat: "s".into(), seat_node: "n".into() };
    let (everyday, ask) = (vault::Bw::new(Level::Everyday, &cfg, dir.path()), vault::Bw::new(Level::Ask, &cfg, dir.path()));
    let (a, b) = tokio::join!(everyday.items(), ask.items());
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.iter().map(|i| (i.name.as_str(), i.kind, i.hosts.clone())).collect::<Vec<_>>(), [("bank", Kind::Login, vec!["bank.example".to_string()])]);
    assert_eq!(b.iter().map(|i| (i.name.as_str(), i.kind)).collect::<Vec<_>>(), [("card", Kind::Card)]);
    let at = std::time::Instant::now();
    assert_eq!(everyday.secret(&a[0].id).await.unwrap().0, json!({"username": "ann", "password": "hunter2"}));
    eprintln!("one secret took {:.1?}", at.elapsed());
    assert_eq!(ask.secret(&b[0].id).await.unwrap().0["number"], "4242424242424242");
    assert!(everyday.secret(&b[0].id).await.is_err(), "a place does not read the other's items");
}
