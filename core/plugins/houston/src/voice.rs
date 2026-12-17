//! The WebSocket of `/api/voice`: a browser's microphone to `stt`, and its words back.
//!
//! It needs the sign-in and Houston's own origin, and no lock, because the text only fills the
//! message box. Houston passes frames both ways and bounds them: a frame is at most
//! [`FRAME_MAX`] bytes, and a recording at ten minutes of 16 kHz s16le.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;

use crate::fleet::{CallError, ToVoice};
use crate::http::App;

const FRAME_MAX: usize = 64 * 1024;
const BYTES_PER_SECOND: usize = 32_000;
const LONGEST: usize = 600 * BYTES_PER_SECOND;
const WRITE: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Op {
    Stop,
    Cancel,
}

pub async fn upgrade(State(app): State<Arc<App>>, mut parts: Parts) -> Response {
    if let Err(refusal) = app.gate.own_page(&parts.headers) {
        return app.refuse(refusal).into_response();
    }
    match WebSocketUpgrade::from_request_parts(&mut parts, &app).await {
        Ok(ws) => ws.max_message_size(FRAME_MAX).on_upgrade(move |socket| run(app, socket)),
        Err(rejection) => rejection.into_response(),
    }
}

fn error(code: &str, detail: &str) -> Message {
    Message::text(json!({"t": "error", "code": code, "detail": detail}).to_string())
}

async fn write(socket: &mut WebSocket, message: Message) -> bool {
    matches!(tokio::time::timeout(WRITE, socket.send(message)).await, Ok(Ok(())))
}

/// The audio a recording may still send.
struct Budget(usize);

impl Budget {
    fn take(&mut self, bytes: usize) -> bool {
        self.0 = match self.0.checked_sub(bytes) {
            Some(left) => left,
            None => return false,
        };
        true
    }
}

async fn run(app: Arc<App>, mut socket: WebSocket) {
    let mut voice = match app.fleet.open_voice().await {
        Ok(v) => v,
        Err(e) => {
            let detail = match e {
                CallError::Unsupported => "the dictation service is not installed".to_string(),
                CallError::Failed(why) => why,
            };
            write(&mut socket, error("failed", &detail)).await;
            return;
        }
    };
    let mut budget = Budget(LONGEST);
    loop {
        tokio::select! {
            msg = socket.next() => {
                let sent = match msg {
                    Some(Ok(Message::Binary(pcm))) if budget.take(pcm.len()) => voice.to.send(ToVoice::Audio(pcm.to_vec())).await.is_ok(),
                    Some(Ok(Message::Binary(_))) => {
                        let _ = voice.to.send(ToVoice::Op("cancel")).await;
                        write(&mut socket, error("too_long", "a recording is at most 10 minutes")).await;
                        return;
                    }
                    Some(Ok(Message::Text(text))) => match serde_json::from_str::<Op>(&text) {
                        Ok(Op::Stop) => voice.to.send(ToVoice::Op("stop")).await.is_ok(),
                        Ok(Op::Cancel) => {
                            let _ = voice.to.send(ToVoice::Op("cancel")).await;
                            return;
                        }
                        Err(_) => true,
                    },
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                        let _ = voice.to.send(ToVoice::Op("cancel")).await;
                        return;
                    }
                    Some(Ok(_)) => true,
                };
                if !sent {
                    write(&mut socket, error("failed", "the dictation ended")).await;
                    return;
                }
            }
            answer = voice.from.recv() => match answer {
                Some(v) => {
                    let last = matches!(v["t"].as_str(), Some("final" | "error"));
                    if !write(&mut socket, Message::text(v.to_string())).await || last {
                        return;
                    }
                }
                None => {
                    write(&mut socket, error("failed", "the dictation ended")).await;
                    return;
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::http::{header, HeaderValue, Method, Request};
    use futures_util::SinkExt;
    use serde_json::Value;
    use axum::body::Body;
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::Message as Wire;
    use tower::ServiceExt;

    use super::*;
    use crate::fleet::Voice;
    use crate::http::tests::site;

    fn fake_voice() -> (Voice, mpsc::Receiver<ToVoice>, mpsc::Sender<Value>) {
        let (to, heard) = mpsc::channel(64);
        let (said, from) = mpsc::channel(16);
        (Voice { to, from }, heard, said)
    }

    #[tokio::test]
    async fn the_socket_needs_the_sign_in_and_the_pages_own_origin() {
        let site = site();
        let upgrade = |headers: &axum::http::HeaderMap| {
            let mut request = Request::builder().method(Method::GET).uri("/api/voice").header(header::HOST, "houston.example.test").body(Body::empty()).unwrap();
            request.headers_mut().extend(headers.clone());
            site.router.clone().oneshot(request)
        };
        assert_eq!(upgrade(&axum::http::HeaderMap::new()).await.unwrap().status(), 401);
        let mut foreign = site.unlocked.clone();
        foreign.insert(header::ORIGIN, HeaderValue::from_static("https://elsewhere.example.test"));
        assert_eq!(upgrade(&foreign).await.unwrap().status(), 403);
        // Signed in from its own page, no lock needed: only the missing upgrade stops it.
        let mut locked = site.locked.clone();
        locked.remove(header::CONTENT_TYPE);
        assert_ne!(upgrade(&locked).await.unwrap().status(), 403);
    }

    #[tokio::test]
    async fn frames_pass_both_ways_until_the_final_text_and_the_socket_then_closes() {
        let site = site();
        let (voice, mut heard, said) = fake_voice();
        *site.fake.voice.lock().unwrap() = Some(voice);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let router = site.router.clone();
        tokio::spawn(async move { axum::serve(listener, router).await });
        let mut request = format!("ws://{addr}/api/voice").into_client_request().unwrap();
        request.headers_mut().extend(site.locked.clone());
        request.headers_mut().insert(header::HOST, HeaderValue::from_static("houston.example.test"));
        let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();

        ws.send(Wire::binary(vec![7u8; 3200])).await.unwrap();
        ws.send(Wire::text(r#"{"op":"stop"}"#)).await.unwrap();
        assert_eq!(heard.recv().await, Some(ToVoice::Audio(vec![7u8; 3200])));
        assert_eq!(heard.recv().await, Some(ToVoice::Op("stop")));
        for answer in [json!({"t": "ready"}), json!({"t": "partial", "text": "hi"}), json!({"t": "final", "text": "hi there"})] {
            said.send(answer).await.unwrap();
        }
        let mut got = vec![];
        while let Some(Ok(msg)) = ws.next().await {
            if let Wire::Text(t) = msg {
                got.push(serde_json::from_str::<Value>(&t).unwrap());
            }
        }
        assert_eq!(got, [json!({"t": "ready"}), json!({"t": "partial", "text": "hi"}), json!({"t": "final", "text": "hi there"})]);
    }

    #[tokio::test]
    async fn a_dictation_that_cannot_open_answers_an_error_and_a_closed_page_cancels() {
        let site = site();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = site.router.clone();
        tokio::spawn(async move { axum::serve(listener, router).await });
        let connect = || {
            let mut request = format!("ws://{addr}/api/voice").into_client_request().unwrap();
            request.headers_mut().extend(site.locked.clone());
            request.headers_mut().insert(header::HOST, HeaderValue::from_static("houston.example.test"));
            tokio_tungstenite::connect_async(request)
        };
        let (mut ws, _) = connect().await.unwrap();
        let Some(Ok(Wire::Text(t))) = ws.next().await else { panic!("no answer") };
        let said: Value = serde_json::from_str(&t).unwrap();
        assert_eq!((said["t"].as_str(), said["code"].as_str()), (Some("error"), Some("failed")));

        let (voice, mut heard, _said) = fake_voice();
        *site.fake.voice.lock().unwrap() = Some(voice);
        let (mut ws, _) = connect().await.unwrap();
        ws.send(Wire::binary(vec![1u8; 10])).await.unwrap();
        assert_eq!(heard.recv().await, Some(ToVoice::Audio(vec![1u8; 10])));
        drop(ws);
        assert_eq!(heard.recv().await, Some(ToVoice::Op("cancel")));
    }

    #[test]
    fn a_recording_is_bounded_at_ten_minutes_of_audio() {
        let mut budget = Budget(LONGEST);
        assert!(budget.take(LONGEST - 10));
        assert!(budget.take(10));
        assert!(!budget.take(1));
    }
}
