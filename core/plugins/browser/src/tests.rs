//! The service against a fake extension over the real sockets: the hello's code hash, the
//! caller's identity, group confinement, the notices, close and the session's end, the list of
//! groups and holders, publish, the service window and downloads.

use super::*;
use std::sync::Mutex;

use base64::Engine as _;

use awm_plugin_sdk::{Caller, Env, Identity};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

/// A Chrome as the extension sees it.
#[derive(Default)]
struct Fake {
    /// Tab id, URL, group (-1 for none) and window.
    tabs: Vec<(i64, String, i64, i64)>,
    titles: Vec<(i64, String)>,
    next: i64,
    ops: Vec<String>,
    /// The sign-in page every tab shows: `in` lets the login in, `keeps` does and keeps the password.
    page: String,
    enters: usize,
}

/// What the payment scripts read from a shop with a saved card, whose button was pressed `enters` times.
fn fake_shop(enters: usize) -> Value {
    json!({"url": "https://shop.example/pay", "host": "shop.example", "https": true, "ready": true, "did": true, "fields": {}, "sums": [[false, "$45.20"]], "all_labels": ["Place order"],
           "order": ["Place order"], "next": [], "bad": "", "thanks": enters > 0})
}

/// What the sign-in's scripts read from the page after `enters` presses of Enter.
fn fake_page(page: &str, enters: usize, js: &str) -> Value {
    if js.contains("sessionStorage") {
        return json!(if page == "keeps" { "<p>hunter2</p>" } else { "<p>hello</p>" });
    }
    if !js.contains("new_password") {
        return json!("We sent a code. hunter2");
    }
    let (pass, code) = (enters == 0 || page == "refuses", page == "code" && enters == 1);
    json!({"host": "bank.example", "https": true, "url": "https://bank.example/in", "page": enters, "ready": true, "user": false, "pass": pass, "code": code,
           "length": if enters == 0 { 7 } else { 6 }, "bad": if page == "refuses" && enters > 0 { "Wrong password" } else { "" }, "did": true})
}

/// A door that records each JSON line and answers it.
fn fake_socket(path: &Path, answer: fn(&Value) -> Value) -> Arc<Mutex<Vec<Value>>> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let listener = tokio::net::UnixListener::bind(path).unwrap();
    let calls: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = calls.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut line = String::new();
            tokio::io::BufReader::new(&mut s).read_line(&mut line).await.unwrap();
            let call: Value = serde_json::from_str(&line).unwrap();
            let out = answer(&call);
            seen.lock().unwrap().push(call);
            s.write_all(format!("{out}\n").as_bytes()).await.unwrap();
        }
    });
    calls
}

/// The secrets plugin's door: it hands `bank` over, and `slow` waits for Tony.
fn fake_door(path: &Path) -> Arc<Mutex<Vec<Value>>> {
    fake_socket(path, |call| match (call["op"].as_str().unwrap(), call["item"].as_str().unwrap()) {
        ("take", "bank") => json!({"secret": {"username": "ann", "password": "hunter2"}, "kind": "login"}),
        ("take", "") if call["purchase"]["items"] == "1 kettle" => json!({"secret": {}, "kind": "card"}),
        ("take", "slow") => json!({"wait": "req1", "url": "https://auth.example/req1"}),
        ("take", _) => json!({"refused": "no such item"}),
        _ => json!({"ok": true}),
    })
}

/// Latchkey's door, whose phone answers at once.
fn fake_phone(path: &Path) -> Arc<Mutex<Vec<Value>>> {
    fake_socket(path, |call| if call["do"] == "request" { json!({"request": "r1"}) } else { json!({"status": "code", "code": "123456"}) })
}

impl Fake {
    fn run(&mut self, op: &str, a: &Value) -> Value {
        let id = a["tabId"].as_i64().unwrap_or(-1);
        self.ops.push(format!("{op} {id}"));
        let row = |t: &(i64, String, i64, i64)| json!({"id": t.0, "url": t.1, "groupId": t.2, "windowId": t.3, "title": format!("title {}", t.0), "active": false});
        match op {
            "tabs" => json!(self.tabs.iter().filter(|t| a["groupId"].as_i64().is_none_or(|g| t.2 == g)).map(row).collect::<Vec<_>>()),
            "groups" => json!(self.titles.iter().filter(|(g, _)| self.tabs.iter().any(|t| t.2 == *g)).map(|(id, title)| json!({"id": id, "title": title})).collect::<Vec<_>>()),
            "create" | "window" => {
                self.next += 1;
                let window = if op == "window" { 100 + self.next } else { a["windowId"].as_i64().unwrap_or(1) };
                self.tabs.push((self.next, a["url"].as_str().unwrap().into(), a["groupId"].as_i64().unwrap_or(-1), window));
                row(self.tabs.last().unwrap())
            }
            "group" => {
                self.ops.push(format!("color {}", a["color"].as_str().unwrap_or("")));
                let g = 500 + self.next;
                self.titles.push((g, a["title"].as_str().unwrap_or("").into()));
                for t in self.tabs.iter_mut().filter(|t| a["tabIds"].as_array().unwrap().contains(&json!(t.0))) {
                    t.2 = g;
                }
                json!(g)
            }
            "ungroup" => {
                for t in self.tabs.iter_mut().filter(|t| a["tabIds"].as_array().unwrap().contains(&json!(t.0))) {
                    t.2 = -1;
                }
                json!(true)
            }
            "close" => {
                let ids: Vec<i64> = a["tabIds"].as_array().map(|v| v.iter().filter_map(Value::as_i64).collect()).unwrap_or(vec![id]);
                self.ops.push(format!("closed {ids:?}"));
                self.tabs.retain(|t| !ids.contains(&t.0));
                json!(true)
            }
            "blank" => {
                self.tabs.iter_mut().filter(|t| t.0 == id).for_each(|t| t.1 = "about:blank".into());
                json!(true)
            }
            "fetch" => json!({"id": "d1", "url": a["url"], "size": FILE.len(), "type": "image/jpeg", "disposition": ""}),
            "read" => {
                let (at, len) = (a["offset"].as_u64().unwrap() as usize, a["length"].as_u64().unwrap() as usize);
                json!(base64::engine::general_purpose::STANDARD.encode(&FILE[at.min(FILE.len())..(at + len).min(FILE.len())]))
            }
            "join" => {
                let g = a["groupId"].as_i64().unwrap();
                for t in self.tabs.iter_mut().filter(|t| a["tabIds"].as_array().unwrap().contains(&json!(t.0))) {
                    t.2 = g;
                }
                json!(true)
            }
            "send" if a["method"] == "Page.navigate" => {
                self.ops.push(format!("send Page.navigate {}", a["params"]));
                if let Some(t) = self.tabs.iter_mut().find(|t| t.0 == id) {
                    t.1 = a["params"]["url"].as_str().unwrap().into();
                }
                json!({"frameId": "f"})
            }
            "send" if a["method"] == "Runtime.evaluate" && !self.page.is_empty() => {
                let js = a["params"]["expression"].as_str().unwrap();
                if self.page == "shop" && js.contains("sums") {
                    self.enters += js.contains("(\"press\"") as usize;
                    return json!({"result": {"value": fake_shop(self.enters)}});
                }
                json!({"result": {"value": fake_page(&self.page, self.enters, js)}})
            }
            "send" if a["method"] == "Input.dispatchKeyEvent" && a["params"]["key"] == "Enter" && a["params"]["type"] == "keyUp" => {
                self.enters += 1;
                json!({})
            }
            "send" if a["method"] == "Page.getFrameTree" => json!({"frameTree": {"frame": {"id": "top"}}}),
            "send" if a["method"] == "Page.createIsolatedWorld" => json!({"executionContextId": 7}),
            "send" => {
                self.ops.push(format!("send {} {}", a["method"].as_str().unwrap_or(""), a["params"]));
                json!({"frameId": "f"})
            }
            _ => json!(true),
        }
    }
}

const PAGE_URL: &str = "https://tony.example/inbox";
/// A download a little over two pieces long.
static FILE: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| (0..(2 * PIECE + 7)).map(|i| i as u8).collect());

const ORIGIN: &str = "chrome-extension://knobinmkopodgjkejegomnbhieplbnge";

/// The extension: connect, say hello with `hash`, and answer each op from `chrome`. Answers the
/// first frame the service sent when it is a reload.
async fn extension<S>(stream: S, origin: &str, hash: &str, chrome: Arc<Mutex<Fake>>) -> anyhow::Result<Option<String>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let mut req = "ws://127.0.0.1:17321".into_client_request()?;
    req.headers_mut().insert("origin", origin.parse()?);
    let (mut ws, _) = tokio_tungstenite::client_async(req, stream).await?;
    ws.send(Message::text(json!({"hello": true, "hash": hash}).to_string())).await?;
    let first = match ws.next().await {
        Some(Ok(Message::Text(t))) => serde_json::from_str::<Value>(&t)?,
        other => anyhow::bail!("no first frame: {other:?}"),
    };
    if first["op"] == "reload" {
        return Ok(Some("reload".into()));
    }
    tokio::spawn(async move {
        while let Some(Ok(Message::Text(t))) = ws.next().await {
            let m: Value = serde_json::from_str(&t).unwrap();
            let result = chrome.lock().unwrap().run(m["op"].as_str().unwrap(), &m["args"]);
            let _ = ws.send(Message::text(json!({"id": m["id"], "result": result}).to_string())).await;
        }
    });
    Ok(None)
}

fn who(node: &str, session: &str, trust: &str) -> (Caller, Identity) {
    let caller = Caller { node: node.into(), session: Some(session.into()), trust: Some(trust.into()), ..Caller::default() };
    let id = Identity { node: node.into(), session: Some(session.into()), name: Some(format!("{session}-name")), trust: Some(trust.into()), holder: "browser".into(), ..Identity::default() };
    (caller, id)
}

struct Fx {
    svc: awm_plugin_sdk::TestService,
    links: Arc<Links>,
    chrome: Arc<Mutex<Fake>>,
    host: H,
}

impl Fx {
    /// A host on `node` whose one browser is Tony's: a desktop, or alcor's shared Chrome.
    async fn new(node: &str, alcor: bool) -> Fx {
        Fx::with_door(node, alcor, None).await
    }

    async fn with_door(node: &str, alcor: bool, secrets_door: Option<PathBuf>) -> Fx {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let links = Links::new(link::code_hash(), tx);
        let tmp = std::env::temp_dir().join(format!("browser-test-{}-{node}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        let colors = Arc::new(Colors::new(tmp.join("settings.json")));
        std::fs::create_dir_all(&tmp).unwrap();
        let chrome = alcor.then(|| Arc::new(Chrome::new(None, node, links.clone(), &tmp, "", None)));
        let settings = Settings { viewer: "https://viewer".into(), service_sites: vec![("teams".into(), "https://teams.example/".into())], codes_door: secrets_door.as_ref().map(|d| d.with_file_name("codes.sock")), secrets_door, ..Settings::default() };
        let host: H = Arc::new(Host { book: SeatBook::new(node, links.clone(), chrome.clone(), colors.clone()), settings, chrome, logins: Default::default() });
        tokio::spawn(follow(host.clone(), rx));
        let env = Env::new("http://127.0.0.1:1", TOOL, node, "/nonexistent");
        let svc = service(Service::new(env), host.clone(), colors).into_test().await.unwrap();
        let fake = Arc::new(Mutex::new(Fake { tabs: vec![(1, PAGE_URL.into(), -1, 1), (2, "https://tony.example/bank".into(), -1, 1), (3, "chrome://newtab/".into(), -1, 1), (4, "chrome://settings/".into(), -1, 1)], next: 10, ..Fake::default() }));
        Fx { svc, links, chrome: fake, host }
    }

    /// Connect the fake extension over the browser's socket: TCP for a desktop, the Unix socket for alcor.
    async fn connect(&self, browser: &str, path: Option<&std::path::Path>) {
        match path {
            Some(path) => {
                self.links.serve_unix(path, browser).unwrap();
                let s = tokio::net::UnixStream::connect(path).await.unwrap();
                extension(s, ORIGIN, &link::code_hash(), self.chrome.clone()).await.unwrap();
            }
            None => {
                let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
                let port = listener.local_addr().unwrap().port();
                tokio::spawn(self.links.clone().serve_tcp(listener, browser.into(), absent(browser)));
                let s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                extension(s, ORIGIN, &link::code_hash(), self.chrome.clone()).await.unwrap();
            }
        }
        assert!(self.links.wait(browser, Duration::from_secs(5)).await);
    }

    async fn call(&self, verb: &str, mut args: Value, (c, id): (Caller, Identity)) -> Result<Value, VerbError> {
        args["_caller_trust"] = json!(c.trust.clone());
        self.svc.call_from("channel", verb, args, c, Some(id)).await
    }

    fn ops(&self) -> Vec<String> {
        self.chrome.lock().unwrap().ops.clone()
    }
}

#[tokio::test]
async fn the_ready_api_matches_the_golden_manifest() {
    {
        let golden: Value = serde_json::from_str(include_str!("../tests/golden/browser.api.json")).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let links = Links::new(link::code_hash(), tx);
        let colors = Arc::new(Colors::new("/nonexistent/settings.json".into()));
        let host: H = Arc::new(Host { book: SeatBook::new("lyra", links, None, colors.clone()), settings: Settings::default(), chrome: None, logins: Default::default() });
        let env = Env::new("http://127.0.0.1:1", TOOL, "lyra", "/nonexistent");
        assert_eq!(service(Service::new(env), host, colors).manifest(), golden);
    }
}

#[test]
fn the_hash_is_the_source_text_of_awm_as_the_worker_reads_it() {
    let js = link::FILES[1].1;
    assert!(js.ends_with("}\nawm();\n"), "background.js ends by calling awm(), its one function");
    let (start, end) = (js.find("function awm()").unwrap(), js.len() - "\nawm();\n".len());
    assert!(js[..start].lines().all(|l| l.is_empty() || l.starts_with("//")), "nothing but comments sits outside awm()");
    use sha2::Digest;
    assert_eq!(link::code_hash(), hex::encode(sha2::Sha256::digest(&js.as_bytes()[start..end])));
    assert!(!js.contains('\r'), "the hash reads the bytes Chrome loads, so the file keeps LF endings");
}

#[tokio::test]
async fn an_extension_with_other_code_is_asked_to_reload_once_then_let_in() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let links = Links::new(link::code_hash(), tx);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(links.clone().serve_tcp(listener, "capella".into(), absent("capella")));
    let dial = || tokio::net::TcpStream::connect(("127.0.0.1", port));
    let chrome = Arc::new(Mutex::new(Fake::default()));
    assert!(extension(dial().await.unwrap(), "https://evil.example", &link::code_hash(), chrome.clone()).await.is_err(), "only the extension's origin connects");
    let err = links.call("capella", "groups", json!({})).await.unwrap_err();
    assert!(err.to_string().contains("Load unpacked"), "{err}");
    assert_eq!(extension(dial().await.unwrap(), ORIGIN, "old", chrome.clone()).await.unwrap().as_deref(), Some("reload"));
    assert!(links.generation("capella").is_none());
    assert_eq!(extension(dial().await.unwrap(), ORIGIN, "old", chrome.clone()).await.unwrap(), None, "a second mismatch in a row is let in");
    assert!(links.wait("capella", Duration::from_secs(5)).await && links.stale("capella"));
    assert_eq!(extension(dial().await.unwrap(), ORIGIN, &link::code_hash(), chrome.clone()).await.unwrap(), None);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!links.stale("capella"));
    assert_eq!(extension(dial().await.unwrap(), ORIGIN, "old", chrome).await.unwrap().as_deref(), Some("reload"), "a match resets the one reload");
}

#[tokio::test]
async fn a_desktop_seat_is_a_group_its_session_drives_and_closes_with_it() {
    let fx = Fx::new("lyra", false).await;
    let me = || who("mizar", "sess-a", "trusted");

    let no_token = fx.svc.call_from("channel", "open", json!({"_caller_trust": "trusted"}), me().0, None).await.unwrap_err();
    assert!(no_token.message.contains("identity"), "{no_token:?}");
    let absent = fx.call("open", json!({}), me()).await.unwrap_err();
    assert!(absent.message.contains("no awm extension"), "{absent:?}");
    fx.connect("lyra", None).await;

    for (trust, why) in [("untrusted", "untrusted"), ("cooperative", "only a trusted session")] {
        let refused = fx.call("open", json!({"tab": PAGE_URL}), who("mizar", "sess-u", trust)).await.unwrap();
        assert!(refused["error"].as_str().unwrap().contains(why), "{trust}: {refused}");
    }
    assert!(fx.call("open", json!({"blank": true}), me()).await.unwrap()["error"].as_str().unwrap().contains("no fresh containers"));

    // With a tab, the seat joins it in a new group.
    let seat = fx.call("open", json!({"tab": PAGE_URL}), me()).await.unwrap();
    let name = seat["name"].as_str().unwrap().to_string();
    assert!(name.starts_with("lyra:") && words::WORDS.contains(&seat["group"].as_str().unwrap()), "{seat}");
    assert!(seat.get("tonys_tabs").is_none(), "an open that named its tab gets no list of the others");
    assert!(fx.ops().contains(&"color red".to_string()), "red until the settings say otherwise");
    let opened = fx.call("post", json!({"name": name, "action": "tab_open", "url": "https://example.com"}), me()).await.unwrap();
    let tabs = fx.call("get", json!({"name": name, "action": "tabs"}), me()).await.unwrap();
    assert_eq!(tabs["tabs"].as_array().unwrap().iter().map(|t| t["tab"].clone()).collect::<Vec<_>>(), [json!("1"), opened["tab"].clone()]);
    let outside = fx.call("post", json!({"name": name, "action": "tab_activate", "tab": "2"}), me()).await.unwrap();
    assert_eq!(outside["error"], "that tab is not in this channel's group");
    let other = fx.call("get", json!({"name": name, "action": "tabs"}), who("capella", "sess-a", "trusted")).await.unwrap();
    assert!(other["error"].as_str().unwrap().contains("holds no browser channel"), "{other}");
    let taken = fx.call("open", json!({"tab": "1"}), who("mizar", "sess-b", "trusted")).await.unwrap();
    assert!(taken["error"].as_str().unwrap().contains("another session's group"), "{taken}");
    fx.call("post", json!({"name": name, "action": "navigate", "tab": opened["tab"], "url": "https://example.org"}), me()).await.unwrap();
    assert!(fx.ops().iter().any(|o| o.starts_with("send Page.navigate")));

    // A second open of the same browser draws one notice; the same open again goes through.
    let notice = fx.call("open", json!({}), me()).await.unwrap();
    assert_eq!(notice["name"], json!(name), "{notice}");
    assert!(notice["notice"].as_str().unwrap().contains("send the same open again"));
    let changed = fx.call("open", json!({"tab": "2"}), me()).await.unwrap();
    assert!(changed.get("notice").is_some(), "a changed open is a fresh one, with its own notice: {changed}");
    let second = fx.call("open", json!({"tab": "2"}), me()).await.unwrap();
    assert!(second["name"].as_str().unwrap() != name && second.get("notice").is_none(), "{second}");

    // An open with no tab opens one, and names Tony's open tabs in case he meant one.
    let fresh = fx.call("open", json!({}), who("mizar", "sess-c", "trusted")).await.unwrap();
    let listed = fresh["tonys_tabs"]["tabs"].as_array().unwrap();
    assert!(listed.iter().any(|t| t.as_str().unwrap().starts_with("3: ")) && !listed.iter().any(|t| t.as_str().unwrap().starts_with("1: ")), "only tabs no seat holds: {fresh}");

    // Publish hands a tab to Tony: out of the group, still open.
    let published = fx.call("post", json!({"name": name, "action": "publish", "tab": opened["tab"]}), me()).await.unwrap();
    assert_eq!(published["published"], opened["tab"]);
    let t = opened["tab"].as_str().unwrap().parse::<i64>().unwrap();
    assert!(fx.chrome.lock().unwrap().tabs.iter().any(|x| x.0 == t && x.2 == -1), "the published tab stays open, ungrouped");

    // A download is the gateway's pieced files reply: each piece names the arguments of the next.
    let mut args = json!({"name": name, "action": "download", "url": "https://cdn.example/Notre%20Dame.jpg"});
    let first = fx.call("get", args.clone(), me()).await.unwrap();
    assert_eq!((first["files"][0]["filename"].clone(), first["files"][0]["total"].clone()), (json!("Notre Dame.jpg"), json!(FILE.len())));
    let (mut got, mut piece) = (vec![], first["files"][0].clone());
    loop {
        got.extend(base64::engine::general_purpose::STANDARD.decode(piece["b64"].as_str().unwrap()).unwrap());
        let Some(more) = piece["more"].as_object() else { break };
        args.as_object_mut().unwrap().extend(more.clone());
        piece = fx.call("get", args.clone(), me()).await.unwrap()["files"][0].clone();
    }
    assert!(got == *FILE, "the pieces make the file");

    // list shows every group with its holder, or nobody.
    fx.chrome.lock().unwrap().titles.push((900, "Tony's".into()));
    fx.chrome.lock().unwrap().tabs.push((50, "https://tony.example/own".into(), 900, 1));
    let list = fx.call("list", json!({}), me()).await.unwrap();
    let groups = list["browsers"][0]["groups"].as_array().unwrap().clone();
    let holder = |g: &str| groups.iter().find(|x| x["group"] == g).map(|x| x["holder"].clone());
    assert_eq!(holder("Tony's"), Some(json!("nobody")), "{list}");
    assert_eq!(holder(seat["group"].as_str().unwrap()), Some(json!("sess-a-name@mizar")));
    assert!(fx.call("list", json!({}), who("mizar", "sess-u", "cooperative")).await.unwrap()["browsers"].as_array().unwrap().is_empty(), "a desktop is Tony's alone");

    // Close closes the group's tabs, a tab Tony handed over included.
    fx.chrome.lock().unwrap().ops.clear();
    fx.call("close", json!({"name": name}), me()).await.unwrap();
    assert!(fx.ops().contains(&"closed [1]".to_string()), "{:?}", fx.ops());
    assert!(fx.chrome.lock().unwrap().tabs.iter().any(|x| x.0 == 50), "a group nobody holds stays");

    // Joining a group nobody holds, on Tony's ask; it closes with the session.
    let joined = fx.call("open", json!({"group": "Tony's"}), who("mizar", "sess-d", "trusted")).await.unwrap();
    assert_eq!(joined["group"], "Tony's", "{joined}");
    let again = fx.call("open", json!({"group": "Tony's"}), who("mizar", "sess-e", "trusted")).await.unwrap();
    assert!(again["error"].as_str().unwrap().contains("another session's"), "{again}");
    let node = Caller { node: "mizar".into(), ..Caller::default() };
    let swept = fx.svc.call_from("reflection", "sessions_live", json!({"live": ["sess-a", "sess-c"]}), node, None).await.unwrap();
    assert_eq!(swept["closed"], json!([joined["name"]]), "only the seats of sessions the node no longer runs");
    assert!(!fx.chrome.lock().unwrap().tabs.iter().any(|x| x.0 == 50), "the joined group closed with its session");

    // Tony's cancel from Chrome's bar ends the seat, and its group shows as nobody's.
    fx.host.book.detached("lyra", fresh["tab"].as_str().unwrap().parse().unwrap(), "canceled_by_user").await;
    let after = fx.call("list", json!({}), me()).await.unwrap();
    let g = fresh["group"].as_str().unwrap();
    assert!(after["browsers"][0]["groups"].as_array().unwrap().iter().any(|x| x["group"] == g && x["holder"] == "nobody"), "{after}");
}

#[tokio::test]
async fn alcors_shared_chrome_serves_trusted_sessions_on_every_node_and_the_service_window() {
    let fx = Fx::new("alcor", true).await;
    let sock = std::env::temp_dir().join(format!("browser-test-{}-{}.sock", std::process::id(), uuid::Uuid::new_v4().simple()));
    fx.connect("alcor", Some(&sock)).await;
    let me = || who("mizar", "sess-a", "trusted");
    let seat = fx.call("open", json!({}), me()).await.unwrap();
    assert!(fx.ops().contains(&"window -1".to_string()), "a seat on the shared Chrome gets its own window: {:?}", fx.ops());
    let name = seat["name"].as_str().unwrap();
    let refused = fx.call("post", json!({"name": name, "action": "publish"}), me()).await.unwrap();
    assert!(refused["error"].as_str().unwrap().contains("not his desktop"), "{refused}");
    // Trust alone decides: a trusted session on any node, altair and shogun included, gets Tony's Chrome.
    for (node, tab) in [("altair", "1"), ("shogun", "2")] {
        let theirs = fx.call("open", json!({"tab": tab}), who(node, "sess-t", "trusted")).await.unwrap();
        assert_eq!((theirs["browser"].as_str(), theirs.get("error")), (Some("alcor"), None), "{node}: {theirs}");
    }
    let out = fx.call("open", json!({"tab": "2"}), who("mizar", "sess-d", "cooperative")).await.unwrap_err();
    assert!(out.message.contains("no open tab or group to join"), "a cooperative session gets only a fresh browser: {out:?}");
    let coop = fx.call("list", json!({}), who("mizar", "sess-d", "cooperative")).await.unwrap();
    assert_eq!(coop["browsers"][0]["groups"], json!([]), "a cooperative session sees none of Tony's groups: {coop}");
    assert!(coop["browsers"][0]["note"].as_str().unwrap().contains("blank"));

    let svc = |verb: &'static str, args: Value| {
        let c = Caller { node: "alcor".into(), lane: awm_plugin_sdk::Lane::Service, ..Caller::default() };
        fx.svc.call_from("social", verb, args, c, None)
    };
    svc("service_cdp", json!({"site": "teams", "method": "Runtime.evaluate", "params": {"expression": "1"}})).await.unwrap();
    svc("service_cdp", json!({"site": "teams", "method": "Runtime.evaluate", "params": {"expression": "2"}})).await.unwrap();
    let ops = fx.ops();
    assert_eq!(ops.iter().filter(|o| o.starts_with("window")).count(), 2, "one window for the seat, one for the service tabs: {ops:?}");
    let cookies = svc("service_cookies", json!({"site": "teams"})).await.unwrap();
    assert_eq!(cookies["frameId"], "f");
    assert!(fx.ops().iter().any(|o| o.contains("Network.getCookies") && o.contains("https://teams.example/")), "cookies come through the page's own DevTools");
    assert!(svc("service_cdp", json!({"site": "teams", "method": "Target.createTarget"})).await.unwrap()["error"].as_str().unwrap().contains("not open"));
    assert_eq!(svc("service_close", json!({"site": "teams"})).await.unwrap(), json!({"closed": true}));
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test]
async fn a_login_is_filled_in_a_tab_no_session_reaches_and_handed_over_clean() {
    let tmp = tempfile::tempdir().unwrap();
    let door = tmp.path().join("door.sock");
    let calls = fake_door(&door);
    let fx = Fx::with_door("alcor", true, Some(door)).await;
    fx.connect("alcor", Some(&tmp.path().join("link.sock"))).await;
    let me = || who("mizar", "sess-a", "trusted");
    let name = fx.call("open", json!({}), me()).await.unwrap()["name"].as_str().unwrap().to_string();
    let post = |mut args: Value| {
        args["name"] = json!(name);
        fx.call("post", args, me())
    };
    let show = |page: &str| {
        let mut c = fx.chrome.lock().unwrap();
        (c.page, c.enters) = (page.into(), 0);
    };
    let sealed = || {
        let c = fx.chrome.lock().unwrap();
        c.tabs.iter().filter(|t| c.titles.iter().any(|(g, title)| *g == t.2 && title == "awm sign-in")).map(|t| t.0).collect::<Vec<_>>()
    };
    let error = |v: Value| v["error"].as_str().unwrap_or_default().to_string();

    assert!(error(post(json!({"action": "login", "item": "bank"})).await.unwrap()).contains("https page"));
    post(json!({"action": "navigate", "url": "https://bank.example/login"})).await.unwrap();
    let wait = post(json!({"action": "login", "item": "slow"})).await.unwrap();
    assert_eq!((wait["wait"].clone(), sealed().len()), (json!("req1"), 0), "nothing opens before Tony approves: {wait}");
    assert_eq!(calls.lock().unwrap()[0], json!({"op": "take", "item": "slow", "host": "bank.example", "asker": {"session": "sess-a", "node": "mizar", "name": "sess-a-name"}}));

    // The tab that comes back replaces the old one, with its history and its debugger dropped.
    show("in");
    let old = fx.call("get", json!({"name": name, "action": "tabs"}), me()).await.unwrap()["tabs"][0]["tab"].clone();
    let done = post(json!({"action": "login", "item": "bank"})).await.unwrap();
    assert!(done["signed_in"] == json!(true) && done["tab"] != old, "{done}");
    let tabs = fx.call("get", json!({"name": name, "action": "tabs"}), me()).await.unwrap();
    assert_eq!(tabs["tabs"].as_array().unwrap().iter().map(|t| t["tab"].clone()).collect::<Vec<_>>(), [done["tab"].clone()]);
    let id = done["tab"].as_str().unwrap().to_string();
    let ops = fx.ops();
    let at = |what: String| ops.iter().position(|o| *o == what).unwrap_or_else(|| panic!("no {what}: {ops:?}"));
    assert!(at("send Page.resetNavigationHistory {}".into()) < at(format!("detach {id}")) && at(format!("detach {id}")) < at("join -1".into()));

    // A page that keeps the password goes, and the agent keeps its own tab.
    show("keeps");
    let kept = error(post(json!({"action": "login", "item": "bank"})).await.unwrap());
    assert!(kept.contains("still holds the password") && !kept.contains("hunter2"), "{kept}");
    assert!(sealed().is_empty());

    // While a code is due the tab stays sealed, to its own session too.
    show("code");
    let due = post(json!({"action": "login", "item": "bank"})).await.unwrap();
    assert_eq!((due["needs"].clone(), due["page"].clone()), (json!("code"), json!("We sent a code. …")), "{due}");
    let tab = sealed()[0].to_string();
    for (action, verb) in [("snapshot", "get"), ("screenshot", "get"), ("cdp", "post")] {
        let out = fx.call(verb, json!({"name": name, "action": action, "tab": tab, "method": "Runtime.evaluate"}), me()).await.unwrap();
        assert_eq!(out["error"], "that tab is not in this channel's group", "{action}");
    }
    let other = |args: Value| fx.call("open", args, who("mizar", "sess-b", "trusted"));
    assert!(error(other(json!({"tab": tab})).await.unwrap()).contains("sign-in under way"));
    assert!(error(other(json!({"group": "awm sign-in"})).await.unwrap()).contains("sign-in under way"));
    let list = fx.call("list", json!({}), me()).await.unwrap();
    assert!(!list.to_string().contains("awm sign-in"), "{list}");
    let done = post(json!({"action": "login", "item": "bank", "code": "123456"})).await.unwrap();
    assert_eq!(done["tab"], json!(tab), "{done}");

    // Tony's phone gives the code by itself, asked by the login's name.
    let asked = fake_phone(&tmp.path().join("codes.sock"));
    show("code");
    let done = post(json!({"action": "login", "item": "bank"})).await.unwrap();
    assert_eq!(done["signed_in"], json!(true), "{done}");
    assert_eq!(*asked.lock().unwrap(), [json!({"do": "request", "site": "bank"}), json!({"do": "result", "request": "r1", "wait_s": 55})]);
    std::fs::remove_file(tmp.path().join("codes.sock")).unwrap();

    // A refusal reaches the secrets plugin, and closing the channel closes a tab that waits.
    show("refuses");
    let refused = error(post(json!({"action": "login", "item": "bank"})).await.unwrap());
    assert!(refused.contains("Wrong password") && refused.contains("Tony was asked"), "{refused}");
    assert_eq!(calls.lock().unwrap().last().unwrap()["op"], "refused");
    show("code");
    post(json!({"action": "login", "item": "bank"})).await.unwrap();
    assert_eq!(sealed().len(), 1);
    fx.call("close", json!({"name": name}), me()).await.unwrap();
    assert!(sealed().is_empty());

    // A tab left by a restart is closed by the next sign-in.
    {
        let mut c = fx.chrome.lock().unwrap();
        c.tabs.push((900, "https://bank.example/in".into(), 77, 1));
        c.titles.push((77, "awm sign-in".into()));
    }
    let b = fx.call("open", json!({"tab": PAGE_URL}), me()).await.unwrap()["name"].clone();
    show("in");
    fx.call("post", json!({"name": b, "action": "login", "item": "bank"}), me()).await.unwrap();
    assert!(!fx.chrome.lock().unwrap().tabs.iter().any(|t| t.0 == 900));
}

#[tokio::test]
async fn an_order_goes_out_once_for_the_total_tony_approved() {
    let tmp = tempfile::tempdir().unwrap();
    let door = tmp.path().join("door.sock");
    let calls = fake_door(&door);
    let fx = Fx::with_door("alcor", true, Some(door)).await;
    fx.connect("alcor", Some(&tmp.path().join("link.sock"))).await;
    let me = || who("mizar", "sess-a", "trusted");
    let name = fx.call("open", json!({}), me()).await.unwrap()["name"].as_str().unwrap().to_string();
    fx.call("post", json!({"name": name, "action": "navigate", "url": "https://shop.example/pay"}), me()).await.unwrap();
    fx.chrome.lock().unwrap().page = "shop".into();
    let pay = |item: &str, amount: &str, items: &str| {
        let args = json!({"name": name, "action": "pay", "item": item, "purchase": {"amount": amount, "currency": "CAD", "items": items}});
        fx.call("post", args, me())
    };

    let wrong = pay("slow", "40.00", "1 kettle").await.unwrap();
    assert!(wrong["error"].as_str().unwrap().contains("asks for $45.20, not 40.00 CAD"), "{wrong}");
    assert!(calls.lock().unwrap().is_empty(), "no approval is asked for a wrong total");
    assert_eq!(pay("slow", "45.20", "1 kettle").await.unwrap()["wait"], "req1");
    assert_eq!(fx.chrome.lock().unwrap().enters, 0, "nothing is ordered before Tony approves");
    let done = pay("", "45.20", "1 kettle").await.unwrap();
    assert_eq!((&done["placed"], done["tab"].is_string(), fx.chrome.lock().unwrap().enters), (&json!(true), true, 1), "{done}");
}
