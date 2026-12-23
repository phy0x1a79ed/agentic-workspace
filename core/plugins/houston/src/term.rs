//! The terminal WebSocket (docs/harness-chat/API.md): one tmux session per scope of a node, and one for the node itself.
//!
//! The socket lasts at most as long as the browser's sign-in.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use awm_plugin_sdk::WsMsg;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::body::Bytes;
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::fleet::TermSpec;
use crate::gate::Browser;
use crate::http::{json_body, ApiError, App};
use crate::live::write;
use crate::sessions::{RunState, Snapshot};

const IN_MAX: usize = 64 * 1024;
const PING: Duration = Duration::from_secs(25);
const CLOSING: Duration = Duration::from_secs(2);
const OPEN_MAX: usize = 8;
const SIZE_MAX: u64 = 500;
const PART_MAX: usize = 60;
const CALL: Duration = Duration::from_secs(10);
/// A harness that starts again lists nothing for a moment, so a scope is left only after this long without a session.
const LEFT_AFTER: Duration = Duration::from_secs(120);
/// The project that the page names for a session with none.
const LOBBY: &str = "lobby";
static OPEN: AtomicUsize = AtomicUsize::new(0);

#[derive(Deserialize)]
pub struct TermQuery {
    project: Option<String>,
    scope: Option<String>,
    cwd: Option<String>,
    cols: Option<u64>,
    rows: Option<u64>,
}

fn size(n: Option<u64>, default: u16) -> u16 {
    n.map(|n| n.clamp(1, SIZE_MAX) as u16).unwrap_or(default)
}

/// `houston-<project>-<scope>` with every sign that tmux could read as more than a name as `_`, or `houston` for the machine's own.
fn session_name(project: Option<&str>, scope: Option<&str>) -> String {
    let given = |part: Option<&str>| part.filter(|p| !p.is_empty()).map(|p| p.chars().take(PART_MAX).map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>());
    match (given(project), given(scope)) {
        (Some(project), Some(scope)) => format!("houston-{project}-{scope}"),
        (Some(project), None) => format!("houston-{project}"),
        (None, _) => "houston".into(),
    }
}

#[derive(Deserialize)]
pub struct ShellQuery {
    project: Option<String>,
    scope: Option<String>,
}

async fn shell(app: &App, node: &str, name: &str, end: bool) -> Result<Json<Value>, ApiError> {
    app.run("houston-node", "shell", json!({"name": name, "end": end}), node, CALL, "the node did not answer for its terminal").await.map(Json)
}

/// Whether the shell of a scope runs.
pub async fn running(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<ShellQuery>) -> Result<Json<Value>, ApiError> {
    app.reader(&headers)?;
    app.known_node(&node)?;
    shell(&app, &node, &session_name(q.project.as_deref(), q.scope.as_deref()), false).await
}

/// End the shell of a scope, with all that runs in it.
pub async fn end_shell(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<ShellQuery>, body: Bytes) -> Result<Json<Value>, ApiError> {
    app.own_page(&headers)?;
    json_body::<Value>(&headers, &body)?;
    app.known_node(&node)?;
    shell(&app, &node, &session_name(q.project.as_deref(), q.scope.as_deref()), true).await
}

/// Which sessions worked at each terminal's place, by node and terminal name, and since when all of them have ended.
/// A session that moved on still counts for the place it left.
#[derive(Default)]
pub struct Places(BTreeMap<(String, String), (BTreeSet<String>, Option<tokio::time::Instant>)>);

impl Places {
    /// The terminals whose last session has ended. A node that does not answer changes nothing.
    pub fn left(&mut self, now: &Snapshot) -> Vec<(String, String)> {
        let live: Vec<_> = now.sessions.iter().filter(|s| s.state != RunState::Stopped).collect();
        for s in &live {
            let name = session_name(s.project.as_deref().or(Some(LOBBY)), s.scope.as_deref());
            self.0.entry((s.node.clone(), name)).or_default().0.insert(s.id.clone());
        }
        let ids: BTreeSet<&String> = live.iter().map(|s| &s.id).collect();
        let mut left = vec![];
        self.0.retain(|place, (sessions, since)| {
            if sessions.iter().any(|s| ids.contains(s)) {
                *since = None;
            } else if now.nodes.iter().any(|n| n.node == place.0 && n.ok) && since.get_or_insert_with(tokio::time::Instant::now).elapsed() >= LEFT_AFTER {
                left.push(place.clone());
                return false;
            }
            true
        });
        left
    }
}

/// A terminal goes with the last session of its scope.
pub async fn discard(app: &App, left: Vec<(String, String)>) {
    for (node, name) in left {
        match shell(app, &node, &name, true).await {
            Ok(_) => tracing::info!("houston: the terminal {name} of {node} went with its last session"),
            Err(e) => tracing::warn!("houston: the terminal {name} of {node} was not ended: {e:?}"),
        }
    }
}

/// Counts a terminal as open until it is dropped.
struct Slot;

impl Slot {
    fn take() -> Option<Slot> {
        (OPEN.fetch_add(1, Ordering::SeqCst) < OPEN_MAX).then_some(Slot).or_else(|| {
            OPEN.fetch_sub(1, Ordering::SeqCst);
            None
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::SeqCst);
    }
}

pub async fn upgrade(State(app): State<Arc<App>>, headers: HeaderMap, Path(node): Path<String>, Query(q): Query<TermQuery>, ws: WebSocketUpgrade) -> Response {
    let browser = match app.own_page(&headers) {
        Ok(browser) => browser,
        Err(refusal) => return refusal.into_response(),
    };
    if !app.fleet.serving("houston-node").contains(&node) {
        return ApiError::new(404, "no_node", "that node has no terminal").into_response();
    }
    let Some(slot) = Slot::take() else { return ApiError::new(429, "busy", "too many terminals are open").into_response() };
    let spec = TermSpec {
        name: session_name(q.project.as_deref(), q.scope.as_deref()),
        cwd: q.cwd.filter(|c| !c.is_empty() && c.len() <= 4096 && !c.contains('\0')).unwrap_or_else(|| "~".into()),
        cols: size(q.cols, 80),
        rows: size(q.rows, 24),
    };
    ws.max_message_size(IN_MAX).on_upgrade(move |socket| run(app, browser, node, spec, socket, slot))
}

fn end(reason: &str) -> Message {
    Message::text(json!({"t": "end", "reason": reason}).to_string())
}

/// A resize frame as the node takes it, or None for anything else the page sent.
fn resize(text: &str) -> Option<WsMsg> {
    let frame: Value = serde_json::from_str(text).ok()?;
    (frame["op"] == "resize").then(|| WsMsg::Text(json!({"op": "resize", "cols": size(frame["cols"].as_u64(), 80), "rows": size(frame["rows"].as_u64(), 24)}).to_string()))
}

async fn run(app: Arc<App>, browser: Browser, node: String, spec: TermSpec, socket: WebSocket, _slot: Slot) {
    let (mut sink, mut incoming) = socket.split();
    let ended = app.gate.ended(&browser);
    tokio::pin!(ended);
    let opened = tokio::select! {
        biased;
        _ = &mut ended => return,
        link = app.fleet.terminal(&node, &spec) => link,
    };
    let mut link = match opened {
        Ok(link) => link,
        Err(e) => {
            let _ = write(&mut sink, end(&format!("no terminal: {e}"))).await;
            return;
        }
    };
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING, PING);
    let reason = loop {
        tokio::select! {
            biased;
            _ = &mut ended => break "signin",
            msg = incoming.next() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    // A full queue means the node cannot keep up, and the terminal ends instead of growing.
                    if link.input.try_send(WsMsg::Binary(bytes.to_vec())).is_err() {
                        break "overrun";
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    if let Some(frame) = resize(&text) {
                        let _ = link.input.try_send(frame);
                    }
                }
                Some(Ok(_)) => {}
                _ => return,
            },
            out = link.output.recv() => match out {
                Some(WsMsg::Binary(bytes)) => {
                    if !write(&mut sink, Message::Binary(bytes.into())).await {
                        return;
                    }
                }
                Some(WsMsg::Text(text)) => {
                    // The node's own end frame passes as it is.
                    close(&mut sink, &mut incoming, Message::text(text)).await;
                    return;
                }
                Some(WsMsg::Close(_)) | None => break "closed",
            },
            _ = ping.tick() => {
                if !write(&mut sink, Message::Ping(Default::default())).await {
                    return;
                }
            }
        }
    };
    close(&mut sink, &mut incoming, end(reason)).await;
}

/// Say why, close, and wait a moment for the browser's own close, so that it reads the reason before the connection goes.
async fn close(sink: &mut (impl SinkExt<Message> + Unpin), incoming: &mut (impl StreamExt<Item = Result<Message, axum::Error>> + Unpin), last: Message) {
    if write(sink, last).await && write(sink, Message::Close(None)).await {
        let _ = tokio::time::timeout(CLOSING, async { while incoming.next().await.is_some_and(|m| m.is_ok()) {} }).await;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::http::{header, HeaderValue, Method, StatusCode};
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::Message as Wire;

    use super::*;
    use crate::http::tests::{ask, json_headers, site, Site, HOST};

    /// The site on a real port, and the request a browser sends to open a terminal with these headers.
    async fn serve(site: &Site, headers: &HeaderMap, origin: &str) -> tokio_tungstenite::tungstenite::http::Request<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (port, router) = (listener.local_addr().unwrap().port(), site.router.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        let mut request = format!("ws://127.0.0.1:{port}/api/term/mizar?project=lab.x&scope=fix/a-b&cols=100&rows=30&cwd=~/w").into_client_request().unwrap();
        let h = request.headers_mut();
        h.insert(header::HOST, HeaderValue::from_static(HOST));
        for (name, value) in headers {
            h.insert(name.clone(), value.clone());
        }
        h.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
        request
    }

    fn own() -> String {
        format!("https://{HOST}")
    }

    #[test]
    fn a_request_with_no_project_gets_the_machines_own_terminal() {
        assert_eq!([session_name(None, Some("s")), session_name(Some(""), None), session_name(Some("p"), None)], ["houston", "houston", "houston-p"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_terminal_goes_with_the_last_session_of_its_scope() {
        use crate::sessions::{session_of, NodeStatus};
        let row = |n: u8, scope: &str, state: &str| session_of("mizar", &json!({"session_id": format!("cc{n:032x}"), "state": state, "project": "p", "scope": scope})).unwrap();
        let seen = |ok: bool, sessions| Snapshot { sessions, nodes: vec![NodeStatus { node: "mizar".into(), ok, error: None }] };
        let mut places = Places::default();
        assert!(places.left(&seen(true, vec![row(1, "a", "idle"), row(2, "a", "idle"), row(3, "b", "idle")])).is_empty());
        let one = || vec![row(1, "elsewhere", "idle"), row(3, "b", "stopped")];
        assert!(places.left(&seen(true, one())).is_empty(), "not at once");
        tokio::time::advance(LEFT_AFTER).await;
        assert!(places.left(&seen(false, one())).is_empty(), "a node that does not answer says nothing");
        assert_eq!(places.left(&seen(true, one())), [("mizar".to_string(), "houston-p-b".to_string())], "the session of a moved, and lives");
        assert!(places.left(&seen(true, one())).is_empty(), "once");
    }

    #[tokio::test]
    async fn only_our_own_page_ends_a_shell() {
        let site = site();
        site.fake.say("mizar", "shell", json!({"running": false}));
        let uri = "/api/term/mizar/shell?project=p&scope=s";
        assert_eq!(ask(&site, Method::GET, uri, &site.signed_in, HOST, "").await.2, json!({"running": false}));
        assert_eq!(ask(&site, Method::POST, uri, &HeaderMap::new(), HOST, "{}").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(ask(&site, Method::POST, uri, &json_headers(&site.signed_in), HOST, "{}").await.0, StatusCode::OK);
        let calls = site.fake.calls.lock().unwrap();
        let shells: Vec<_> = calls.iter().filter(|c| c.2 == "shell").map(|c| c.3.clone()).collect();
        assert_eq!(shells, [json!({"name": "houston-p-s", "end": false}), json!({"name": "houston-p-s", "end": true})]);
    }

    #[tokio::test]
    async fn the_socket_opens_only_for_a_signed_in_page_that_is_ours() {
        let site = site();
        let none = HeaderMap::new();
        for (headers, origin, want) in [(&none, own(), 401), (&site.signed_in, "https://evil.test".to_string(), 403)] {
            let request = serve(&site, headers, &origin).await;
            let err = tokio_tungstenite::connect_async(request).await.unwrap_err();
            let tokio_tungstenite::tungstenite::Error::Http(res) = err else { panic!("{err:?}") };
            assert_eq!(res.status().as_u16(), want, "{origin}");
        }
        assert!(site.fake.terminals.lock().unwrap().is_empty(), "no terminal was opened for any of them");
        let (status, ..) = ask(&site, Method::GET, "/api/term/elsewhere", &site.signed_in, HOST, "").await;
        assert_ne!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn bytes_go_both_ways_a_resize_passes_and_sign_out_ends_it() {
        let site = site();
        let (mut socket, _) = tokio_tungstenite::connect_async(serve(&site, &site.signed_in, &own()).await).await.unwrap();
        let (mut from_page, to_page) = loop {
            if let Some((who, from, to)) = site.fake.terminals.lock().unwrap().pop() {
                assert_eq!(who, "mizar:houston-lab_x-fix_a_b:~/w");
                break (from, to);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        socket.send(Wire::Binary(b"ls\r".to_vec().into())).await.unwrap();
        assert_eq!(from_page.recv().await, Some(WsMsg::Binary(b"ls\r".to_vec())));
        socket.send(Wire::text(r#"{"op":"resize","cols":9999,"rows":0}"#)).await.unwrap();
        let Some(WsMsg::Text(frame)) = from_page.recv().await else { panic!("no resize") };
        assert_eq!(serde_json::from_str::<Value>(&frame).unwrap(), json!({"op": "resize", "cols": 500, "rows": 1}));
        socket.send(Wire::text("not a frame")).await.unwrap();
        to_page.send(WsMsg::Binary(b"total 0".to_vec())).await.unwrap();
        assert_eq!(socket.next().await.unwrap().unwrap(), Wire::Binary(b"total 0".to_vec().into()));

        let (status, ..) = ask(&site, Method::POST, "/api/signout", &json_headers(&site.signed_in), HOST, "{}").await;
        assert_eq!(status, StatusCode::OK);
        let said = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match socket.next().await {
                    Some(Ok(Wire::Text(t))) => return t.to_string(),
                    Some(Ok(_)) => {}
                    other => panic!("{other:?}"),
                }
            }
        })
        .await
        .expect("signing out ends the terminal");
        assert_eq!(serde_json::from_str::<Value>(&said).unwrap(), json!({"t": "end", "reason": "signin"}));
    }

    #[tokio::test]
    async fn the_node_ending_its_terminal_ends_the_socket_with_its_reason() {
        let site = site();
        let (mut socket, _) = tokio_tungstenite::connect_async(serve(&site, &site.signed_in, &own()).await).await.unwrap();
        let to_page = loop {
            if let Some((_, _from, to)) = site.fake.terminals.lock().unwrap().pop() {
                break to;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        to_page.send(WsMsg::Text(r#"{"t":"end","reason":"exit"}"#.into())).await.unwrap();
        let Some(Ok(Wire::Text(t))) = socket.next().await else { panic!("no end frame") };
        assert_eq!(t.as_str(), r#"{"t":"end","reason":"exit"}"#);
        assert!(matches!(socket.next().await, None | Some(Ok(Wire::Close(_))) | Some(Err(_))));
    }
}
