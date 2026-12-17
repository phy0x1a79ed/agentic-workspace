//! The fork's OpenRouter route runs through this loopback proxy, which pins every chat request to
//! DeepSeek's own endpoint with fallbacks off. The fork's settings cannot say that: they refuse
//! OpenRouter's routing switch. Other providers serve the model at reduced precision, so a lost
//! pin would change quality with no sign, and the proxy keeps the provider that answered each
//! request for `status`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderName, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use serde_json::{json, Value};

/// The loopback port the fork's OpenRouter route points at.
pub const PORT: u16 = 12312;
const KEEP: usize = 20;
const BODY_LIMIT: usize = 64 * 1024 * 1024;
const FORWARDED: [HeaderName; 4] = [header::AUTHORIZATION, header::CONTENT_TYPE, header::ACCEPT, header::USER_AGENT];
/// How far into a response the provider's name is looked for.
const SCAN: usize = 16 * 1024;

pub struct Pin {
    client: reqwest::Client,
    upstream: String,
    provider: String,
    seen: Mutex<VecDeque<String>>,
}

/// The `base URL` the fork's route names.
#[cfg(test)]
pub fn base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/api/v1")
}

/// `body` with the routing pin set, or unchanged when it is not a chat request.
pub fn pinned(body: &[u8], provider: &str) -> Vec<u8> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(mut chat)) => {
            chat.insert("provider".into(), json!({"order": [provider], "allow_fallbacks": false}));
            serde_json::to_vec(&chat).unwrap_or_else(|_| body.to_vec())
        }
        _ => body.to_vec(),
    }
}

/// The provider an answer names: OpenRouter puts `"provider":"<name>"` in the body, or in each
/// chunk of a stream.
pub fn provider_in(text: &str) -> Option<String> {
    let at = text.find("\"provider\":")? + "\"provider\":".len();
    let rest = text[at..].trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

impl Pin {
    /// A pin to OpenRouter's `provider`, which `DSH_OPENROUTER_PROVIDER` sets and `deepseek` is
    /// by default. An account whose data policy excludes that endpoint gets a 404 from OpenRouter,
    /// never another provider.
    pub fn new(upstream: String, provider: String) -> Arc<Self> {
        let client = reqwest::Client::builder().no_proxy().build().expect("an HTTP client builds");
        Arc::new(Self { client, upstream, provider, seen: Mutex::default() })
    }

    /// The providers that answered the last requests, newest last.
    pub fn answered(&self) -> Vec<String> {
        self.seen.lock().unwrap().iter().cloned().collect()
    }

    fn note(&self, provider: String) {
        let mut seen = self.seen.lock().unwrap();
        seen.push_back(provider);
        if seen.len() > KEEP {
            seen.pop_front();
        }
    }
}

fn refuse(why: String) -> Response {
    Response::builder().status(StatusCode::BAD_GATEWAY).body(Body::from(why)).expect("a static response builds")
}

async fn forward(State(pin): State<Arc<Pin>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(body) = axum::body::to_bytes(body, BODY_LIMIT).await else { return refuse("the request body was too large".into()) };
    let chat = parts.uri.path().ends_with("/chat/completions");
    let body = if chat { pinned(&body, &pin.provider) } else { body.to_vec() };
    let path = parts.uri.path_and_query().map_or("/", |p| p.as_str());
    let mut ask = pin.client.request(parts.method.clone(), format!("{}{path}", pin.upstream.trim_end_matches('/'))).body(body);
    for name in FORWARDED {
        if let Some(v) = parts.headers.get(&name) {
            ask = ask.header(name, v);
        }
    }
    let answer = match ask.send().await {
        Ok(a) => a,
        Err(e) => return refuse(format!("OpenRouter did not answer: {e}")),
    };
    let mut out = Response::builder().status(answer.status());
    if let Some(t) = answer.headers().get(header::CONTENT_TYPE) {
        out = out.header(header::CONTENT_TYPE, t);
    }
    let (mut scanned, mut head) = (!chat, String::new());
    let stream = answer.bytes_stream().map(move |chunk| {
        if let Ok(bytes) = &chunk {
            if !scanned {
                head.push_str(&String::from_utf8_lossy(bytes));
                if let Some(p) = provider_in(&head) {
                    pin.note(p);
                    scanned = true;
                } else if head.len() > SCAN {
                    scanned = true;
                }
            }
        }
        chunk.map(Bytes::from)
    });
    out.body(Body::from_stream(stream)).unwrap_or_else(|e| refuse(e.to_string()))
}

/// Serve the proxy on `listener` until the process ends.
pub async fn serve(listener: tokio::net::TcpListener, pin: Arc<Pin>) {
    let app = axum::Router::new().fallback(forward).with_state(pin);
    if let Err(e) = axum::serve(listener, app).await {
        tracing::error!("dsh: the OpenRouter pin stopped: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;

    #[test]
    fn a_chat_body_is_pinned_and_the_answering_provider_is_read() {
        let out: Value = serde_json::from_slice(&pinned(br#"{"model":"m","provider":{"order":["x"]},"stream":true}"#, "deepseek")).unwrap();
        assert_eq!(out["provider"], json!({"order": ["deepseek"], "allow_fallbacks": false}));
        assert_eq!(out["model"], "m");
        assert_eq!(provider_in("data: {\"id\":\"g\",\"provider\":\"DeepSeek\",\"choices\":[]}"), Some("DeepSeek".into()));
        assert_eq!(provider_in("data: {\"choices\":[]}"), None);
    }

    #[tokio::test]
    async fn a_request_goes_to_openrouter_pinned_and_the_provider_is_kept() {
        let got = Arc::new(Mutex::new(vec![]));
        let seen = got.clone();
        let upstream = axum::Router::new().route(
            "/api/v1/chat/completions",
            post(move |headers: axum::http::HeaderMap, body: Bytes| {
                let seen = seen.clone();
                async move {
                    seen.lock().unwrap().push((headers[header::AUTHORIZATION].to_str().unwrap().to_string(), body.to_vec()));
                    "data: {\"provider\":\"DeepSeek\",\"choices\":[]}\n\n"
                }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, upstream).await.unwrap() });
        let pin = Pin::new(up, "deepseek".into());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ours = format!("http://{}/api/v1/chat/completions", l.local_addr().unwrap());
        tokio::spawn(serve(l, pin.clone()));
        let answer = reqwest::Client::new().post(ours).bearer_auth("sk-test").body(r#"{"model":"m"}"#).send().await.unwrap();
        assert!(answer.text().await.unwrap().contains("DeepSeek"));
        let (auth, body) = got.lock().unwrap()[0].clone();
        assert_eq!(auth, "Bearer sk-test");
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["provider"]["allow_fallbacks"], false);
        assert_eq!(pin.answered(), ["DeepSeek"]);
    }
}
