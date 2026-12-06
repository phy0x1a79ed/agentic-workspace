//! The service against a fake extension over the real socket: origin, trust, group confinement,
//! detach-only close and the retired-session detach.

use super::*;
use std::sync::Mutex;

use base64::Engine as _;

use awm_plugin_sdk::{Caller, Env};
use awm_trust::session_grant::testing::FakeApprover;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

#[derive(Default)]
struct Chrome {
    /// Tab id, URL and group (-1 for none).
    tabs: Vec<(i64, String, i64)>,
    titles: Vec<(i64, String)>,
    next: i64,
    ops: Vec<String>,
}

impl Chrome {
    fn run(&mut self, op: &str, a: &Value) -> Value {
        let id = a["tabId"].as_i64().unwrap_or(-1);
        self.ops.push(format!("{op} {id}"));
        let rows = |tabs: &[(i64, String, i64)], g: Option<i64>| {
            json!(tabs.iter().filter(|t| g.is_none_or(|g| t.2 == g)).map(|t| json!({"id": t.0, "url": t.1, "groupId": t.2, "title": "", "active": false})).collect::<Vec<_>>())
        };
        match op {
            "tabs" => rows(&self.tabs, a["groupId"].as_i64()),
            "groups" => json!(self.titles.iter().map(|(id, title)| json!({"id": id, "title": title})).collect::<Vec<_>>()),
            "create" => {
                self.next += 1;
                self.tabs.push((self.next, a["url"].as_str().unwrap().into(), a["groupId"].as_i64().unwrap_or(-1)));
                json!({"id": self.next})
            }
            "group" => {
                self.ops.push(format!("color {}", a["color"].as_str().unwrap_or("")));
                let g = a["groupId"].as_i64().unwrap_or(500 + self.next);
                self.titles.push((g, a["title"].as_str().unwrap_or("").into()));
                for t in self.tabs.iter_mut().filter(|t| a["tabIds"].as_array().unwrap().contains(&json!(t.0))) {
                    t.2 = g;
                }
                json!(g)
            }
            "close" => {
                self.tabs.retain(|t| t.0 != id);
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
            "send" => json!({"frameId": "f"}),
            _ => json!(true),
        }
    }
}

const PAGE_URL: &str = "https://tony.example/inbox";
/// A download a little over two pieces long.
static FILE: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| (0..(2 * PIECE + 7)).map(|i| i as u8).collect());

async fn extension(port: u16, origin: &str, chrome: Arc<Mutex<Chrome>>) -> anyhow::Result<()> {
    let mut req = format!("ws://127.0.0.1:{port}").into_client_request()?;
    req.headers_mut().insert("origin", origin.parse()?);
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await?;
    ws.send(Message::text(json!({"hello": link::EXTENSION_ID, "version": extension_version()}).to_string())).await?;
    tokio::spawn(async move {
        while let Some(Ok(Message::Text(t))) = ws.next().await {
            let m: Value = serde_json::from_str(&t).unwrap();
            let result = chrome.lock().unwrap().run(m["op"].as_str().unwrap(), &m["args"]);
            let _ = ws.send(Message::text(json!({"id": m["id"], "result": result}).to_string())).await;
        }
    });
    Ok(())
}

fn who(node: &str, session: &str, trust: &str) -> Caller {
    Caller { node: node.into(), session: Some(session.into()), trust: Some(trust.into()), ..Caller::default() }
}

#[tokio::test]
async fn a_seat_is_a_group_that_only_its_session_drives_and_closing_it_only_detaches() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let link = Arc::new(Link::new(&extension_version(), absent("lyra")));
    let settings = Arc::new(Settings::new(std::env::temp_dir().join(format!("browser-desktop-settings-{}.json", std::process::id()))));
    let book: Book = Arc::new(SeatBook::new(link.clone(), "lyra", settings.clone()));
    let env = Env { hub_url: "http://127.0.0.1:1".into(), service: TOOL.into(), plugin: TOOL.into(), node: "lyra".into(), awm_dir: "/nonexistent".into(), token_file: None };
    let approver = Arc::new(FakeApprover::default());
    let svc = service(Service::new(env), book.clone(), Arc::new(grants(approver.clone(), None)), settings.clone()).into_test().await.unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(link.clone().serve(listener, tx));
    let call = |verb: &'static str, mut args: Value, c: Caller| {
        args["_caller_trust"] = json!(c.trust.clone());
        let svc = &svc;
        async move { svc.call_as(verb, args, c, None).await }
    };
    let me = || who("mizar", "sess-a", "trusted");

    let absent = call("seat_open", json!({}), me()).await.unwrap_err();
    assert!(absent.message.contains("Load unpacked"), "{absent:?}");

    let chrome = Arc::new(Mutex::new(Chrome { tabs: vec![(1, PAGE_URL.into(), -1), (2, "https://tony.example/bank".into(), -1), (3, "chrome://newtab/".into(), -1), (4, "chrome://settings/".into(), -1)], next: 10, ..Chrome::default() }));
    assert!(extension(port, "https://evil.example", chrome.clone()).await.is_err(), "only the extension's origin connects");
    extension(port, &format!("chrome-extension://{}", link::EXTENSION_ID), chrome.clone()).await.unwrap();
    while link.generation().is_none() {
        tokio::task::yield_now().await;
    }

    let refused = call("seat_open", json!({"tab": PAGE_URL}), who("mizar", "sess-u", "untrusted")).await.unwrap();
    assert!(refused["error"].as_str().unwrap().contains("untrusted"), "{refused}");
    let pending = call("seat_open", json!({"tab": PAGE_URL}), who("mizar", "sess-c", "cooperative")).await.unwrap();
    assert_eq!(pending["pending"], true, "{pending}");
    assert_eq!(approver.requests.lock().unwrap()[0].1["payload"]["gate"], GATE);

    let seat = call("seat_open", json!({"tab": PAGE_URL}), me()).await.unwrap();
    let id = seat["seat"].as_str().unwrap().to_string();
    assert!(id.starts_with("lyra:"), "{seat}");
    assert!(words::WORDS.contains(&seat["name"].as_str().unwrap()), "a seat is named with one word: {seat}");
    assert!(chrome.lock().unwrap().ops.contains(&"color red".to_string()), "red until the settings say otherwise");
    let opened = call("tab_open", json!({"seat": id, "url": "https://example.com"}), me()).await.unwrap();
    let tabs = call("tab_list", json!({"seat": id}), me()).await.unwrap();
    assert_eq!(tabs.as_array().unwrap().iter().map(|t| t["tab"].clone()).collect::<Vec<_>>(), [json!("1"), opened["tab"].clone()]);
    let outside = call("tab_activate", json!({"seat": id, "tab": "2"}), me()).await.unwrap();
    assert_eq!(outside["error"], "that tab is not in this seat's group");
    let other = call("tab_list", json!({"seat": id}), who("capella", "sess-a", "trusted")).await.unwrap();
    assert_eq!(other["error"], "no such seat for this session");
    let taken = call("seat_open", json!({"tab": "1"}), who("mizar", "sess-b", "trusted")).await.unwrap();
    assert!(taken["error"].as_str().unwrap().contains("another agent's seat"), "{taken}");
    call("navigate", json!({"seat": id, "tab": opened["tab"], "url": "https://example.org"}), me()).await.unwrap();

    // A download is the gateway's pieced files reply: each piece names the arguments of the next.
    let mut args = json!({"seat": id, "tab": "1", "url": "https://cdn.example/Notre%20Dame.jpg"});
    let first = call("download", args.clone(), me()).await.unwrap();
    assert_eq!(first["files"][0]["filename"], "Notre Dame.jpg");
    assert_eq!(first["files"][0]["total"], FILE.len());
    let (mut got, mut piece) = (vec![], first["files"][0].clone());
    loop {
        got.extend(base64::engine::general_purpose::STANDARD.decode(piece["b64"].as_str().unwrap()).unwrap());
        let Some(more) = piece["more"].as_object() else { break };
        args.as_object_mut().unwrap().extend(more.clone());
        piece = call("download", args.clone(), me()).await.unwrap()["files"][0].clone();
    }
    assert!(got == *FILE, "the pieces make the file");

    chrome.lock().unwrap().ops.clear();
    call("seat_close", json!({"seat": id}), me()).await.unwrap();
    let mut ops = chrome.lock().unwrap().ops.clone();
    ops.sort();
    assert_eq!(ops, ["detach 1".to_string(), format!("detach {}", opened["tab"].as_str().unwrap())], "close only detaches");
    assert_eq!(chrome.lock().unwrap().tabs.len(), 5, "the group and its tabs stay");

    let back = call("seat_open", json!({"tab": "1"}), me()).await.unwrap();
    assert_eq!((&back["group"], &back["name"]), (&seat["group"], &seat["name"]), "a closed seat's group reconnects: {back}");
    call("seat_close", json!({"seat": back["seat"]}), me()).await.unwrap();

    let refused = call("seat_open", json!({"tab": "4"}), me()).await.unwrap();
    assert!(refused["error"].as_str().unwrap().contains("chrome://settings"), "{refused}");
    svc.call_as("config_set", json!({"values": {"group_color": "blue"}}), me(), None).await.unwrap();
    let new_tab = call("seat_open", json!({"tab": "3"}), me()).await.unwrap();
    let ops = chrome.lock().unwrap().ops.clone();
    assert!(ops.contains(&"blank 3".to_string()) && ops.contains(&"color blue".to_string()), "a New Tab starts blank, in the set colour: {ops:?}");
    call("seat_close", json!({"seat": new_tab["seat"]}), me()).await.unwrap();

    let again = call("seat_open", json!({"tab": "2"}), me()).await.unwrap();
    let node = Caller { node: "mizar".into(), ..Caller::default() };
    let swept = svc.call_as("sessions_live", json!({"live": ["sess-z"]}), node, None).await.unwrap();
    assert_eq!(swept["closed"], json!([again["seat"]]));
    assert!(chrome.lock().unwrap().ops.contains(&"detach 2".to_string()));
}
