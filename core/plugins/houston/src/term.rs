//! The terminal WebSocket (docs/harness-chat/API.md): the tmux session `houston` of one node.
//!
//! A shell on a node is the most that Houston gives, so the socket opens only with the lock, ends when the lock
//! or the sign-in does, and counts what the browser types as acts that keep the lock open.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use awm_plugin_sdk::WsMsg;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::gate::Browser;
use crate::http::{ApiError, App};
use crate::live::{next_end, write};

const IN_MAX: usize = 64 * 1024;
const PING: Duration = Duration::from_secs(25);
/// Typing moves the lock's end at most this often.
const TOUCH: Duration = Duration::from_secs(30);
const CLOSING: Duration = Duration::from_secs(2);
const OPEN_MAX: usize = 8;
const SIZE_MAX: u64 = 500;
static OPEN: AtomicUsize = AtomicUsize::new(0);

#[derive(Deserialize)]
pub struct TermQuery {
    cwd: Option<String>,
    cols: Option<u64>,
    rows: Option<u64>,
}

fn size(n: Option<u64>, default: u16) -> u16 {
    n.map(|n| n.clamp(1, SIZE_MAX) as u16).unwrap_or(default)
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
    let browser = match app.actor(&headers) {
        Ok(browser) => browser,
        Err(refusal) => return refusal.into_response(),
    };
    if !app.fleet.serving("houston-node").contains(&node) {
        return ApiError::new(404, "no_node", "that node has no terminal").into_response();
    }
    let Some(slot) = Slot::take() else { return ApiError::new(429, "busy", "too many terminals are open").into_response() };
    let (cwd, cols, rows) = (q.cwd.filter(|c| !c.is_empty() && c.len() <= 4096 && !c.contains('\0')).unwrap_or_else(|| "~".into()), size(q.cols, 80), size(q.rows, 24));
    ws.max_message_size(IN_MAX).on_upgrade(move |socket| run(app, browser, headers, node, (cwd, cols, rows), socket, slot))
}

fn end(reason: &str) -> Message {
    Message::text(json!({"t": "end", "reason": reason}).to_string())
}

/// A resize frame as the node takes it, or None for anything else the page sent.
fn resize(text: &str) -> Option<WsMsg> {
    let frame: Value = serde_json::from_str(text).ok()?;
    (frame["op"] == "resize").then(|| WsMsg::Text(json!({"op": "resize", "cols": size(frame["cols"].as_u64(), 80), "rows": size(frame["rows"].as_u64(), 24)}).to_string()))
}

async fn run(app: Arc<App>, browser: Browser, headers: HeaderMap, node: String, (cwd, cols, rows): (String, u16, u16), socket: WebSocket, _slot: Slot) {
    let (mut sink, mut incoming) = socket.split();
    let mut link = match app.fleet.terminal(&node, &cwd, cols, rows).await {
        Ok(link) => link,
        Err(e) => {
            let _ = write(&mut sink, end(&format!("no terminal: {e}"))).await;
            return;
        }
    };
    let (mut locks, mut ping, mut touched) = (app.live.lock_news(), tokio::time::interval_at(tokio::time::Instant::now() + PING, PING), Instant::now());
    let reason = loop {
        let deadline = next_end(&app, &browser);
        tokio::select! {
            msg = incoming.next() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    if touched.elapsed() >= TOUCH {
                        if !app.gate.touch(&browser) {
                            break "locked";
                        }
                        app.live.locks_changed();
                        touched = Instant::now();
                    }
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
            _ = locks.recv() => {
                if !app.gate.lock_of(&browser).open {
                    break "locked";
                }
            }
            _ = tokio::time::sleep(deadline) => {
                if !app.gate.lock_of(&browser).open || app.gate.may_read(&headers).is_err() {
                    break "locked";
                }
            }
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
        let mut request = format!("ws://127.0.0.1:{port}/api/term/mizar?cols=100&rows=30&cwd=~/w").into_client_request().unwrap();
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

    #[tokio::test]
    async fn the_socket_opens_only_for_a_locked_in_page_that_is_ours() {
        let site = site();
        let none = HeaderMap::new();
        for (headers, origin, want) in [(&none, own(), 401), (&site.locked, own(), 423), (&site.unlocked, "https://evil.test".to_string(), 403)] {
            let request = serve(&site, headers, &origin).await;
            let err = tokio_tungstenite::connect_async(request).await.unwrap_err();
            let tokio_tungstenite::tungstenite::Error::Http(res) = err else { panic!("{err:?}") };
            assert_eq!(res.status().as_u16(), want, "{origin}");
        }
        assert!(site.fake.terminals.lock().unwrap().is_empty(), "no terminal was opened for any of them");
        let (status, ..) = ask(&site, Method::GET, "/api/term/elsewhere", &site.unlocked, HOST, "").await;
        assert_ne!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn bytes_go_both_ways_a_resize_passes_and_the_lock_ends_it() {
        let site = site();
        let (mut socket, _) = tokio_tungstenite::connect_async(serve(&site, &site.unlocked, &own()).await).await.unwrap();
        let (mut from_page, to_page) = loop {
            if let Some((who, from, to)) = site.fake.terminals.lock().unwrap().pop() {
                assert_eq!(who, "mizar:~/w");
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

        let (status, ..) = ask(&site, Method::POST, "/api/lock", &json_headers(&site.unlocked), HOST, "{}").await;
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
        .expect("closing the lock ends the terminal");
        assert_eq!(serde_json::from_str::<Value>(&said).unwrap(), json!({"t": "end", "reason": "locked"}));
    }

    #[tokio::test]
    async fn the_node_ending_its_terminal_ends_the_socket_with_its_reason() {
        let site = site();
        let (mut socket, _) = tokio_tungstenite::connect_async(serve(&site, &site.unlocked, &own()).await).await.unwrap();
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
