//! The fork's RPC API on loopback: `POST /api/<method>` with `{type: "client-request", rpcId,
//! method, payload}`, answered `result: {ok, value | error{code, message}}`. A call passes from
//! loopback with a JSON content type, no cross-site Origin, and the token of [`token`].

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

/// The fork refused the call, or did not answer it.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct ForkError(pub String);

/// How long a call that runs to the end of a command may take: a compaction reads the whole
/// conversation.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(1800);

/// The header every call to the fork carries the token in.
pub const TOKEN_HEADER: &str = "x-awm-api-token";

/// The token in `file`, made on first use and readable by its owner alone. The fork reads the
/// file through `AWM_API_TOKEN_FILE`, and auth's front sends its contents with each request.
pub fn token(file: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(file) {
        Ok(t) if !t.trim().is_empty() => return Ok(t.trim().to_string()),
        Ok(_) => return Err(std::io::Error::other(format!("{} is empty", file.display()))),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    let t = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(file)?.write_all(t.as_bytes())?;
    Ok(t)
}

#[derive(Clone)]
pub struct Fork {
    client: reqwest::Client,
    pub port: u16,
    pub token: String,
}

fn py(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "None".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

impl Fork {
    pub fn new(port: u16, token: impl Into<String>) -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("an HTTP client builds");
        Self { client, port, token: token.into() }
    }

    pub async fn rpc(&self, method: &str, payload: Value) -> Result<Value, ForkError> {
        self.rpc_within(method, payload, None).await
    }

    async fn rpc_within(&self, method: &str, payload: Value, within: Option<Duration>) -> Result<Value, ForkError> {
        let body = json!({"type": "client-request", "rpcId": uuid::Uuid::new_v4().simple().to_string(),
                          "method": method, "payload": payload});
        let url = format!("http://127.0.0.1:{}/api/{method}", self.port);
        let down = |e: &dyn std::fmt::Display| ForkError(format!("the DeepSeek harness did not answer {method}: {e}"));
        let mut req = self.client.post(&url).header(TOKEN_HEADER, &self.token).json(&body);
        if let Some(t) = within {
            req = req.timeout(t);
        }
        let resp = req.send().await.map_err(|e| down(&e))?;
        let reply: Value = resp.json().await.map_err(|e| down(&e))?;
        let result = reply.get("result").filter(|r| !r.is_null()).cloned().unwrap_or_else(|| json!({}));
        if result.get("ok").and_then(Value::as_bool) != Some(true) {
            let err = result.get("error").cloned().unwrap_or_else(|| json!({}));
            return Err(ForkError(format!("{method}: {}: {}", py(err.get("code")), py(err.get("message")))));
        }
        Ok(result.get("value").cloned().unwrap_or(Value::Null))
    }

    /// Run a slash command and wait for it to end. The fork answers a command's own failure as a
    /// successful reply whose result has `kind: "error"`, and an unknown command as no value at
    /// all: both come back as an error here. The answer is the command's text.
    pub async fn command(&self, session: &str, line: &str) -> Result<String, ForkError> {
        let payload = json!({"args": {"agentId": session, "line": line, "images": []}});
        let value = self.rpc_within("commands/execute", payload, Some(COMMAND_TIMEOUT)).await?;
        let result = value.get("result").filter(|r| r.is_object());
        let Some(result) = result else {
            return Err(ForkError(format!("the DeepSeek harness has no command {line:?}")));
        };
        let text = result.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
        match result.get("kind").and_then(Value::as_str) {
            Some("error") => Err(ForkError(format!("{line}: {text}"))),
            _ => Ok(text),
        }
    }

    /// Answer a request the fork asked of its client, by the `rpcId` it came with. The fork
    /// answers with a receipt, and a request nobody waits on any more is `not-pending`.
    pub async fn respond(&self, rpc_id: &str, value: Value) -> Result<(), ForkError> {
        let body = json!({"type": "client-response", "rpcId": rpc_id, "result": {"ok": true, "value": value}});
        let url = format!("http://127.0.0.1:{}/api/respond", self.port);
        let down = |e: &dyn std::fmt::Display| ForkError(format!("the DeepSeek harness did not answer respond: {e}"));
        let resp = self.client.post(&url).header(TOKEN_HEADER, &self.token).json(&body).send().await.map_err(|e| down(&e))?;
        let receipt: Value = resp.json().await.map_err(|e| down(&e))?;
        match receipt.get("accepted").and_then(Value::as_bool) {
            Some(true) => Ok(()),
            _ => Err(ForkError(format!("the DeepSeek harness did not take the answer: {}", py(receipt.get("reason"))))),
        }
    }
}

/// An in-process stand-in for the fork's RPC API, for tests.
#[cfg(test)]
pub mod stub {
    use std::sync::{Arc, Mutex};

    use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
    use axum::extract::{Path, State};
    use axum::response::{IntoResponse, Response};
    use axum::Json;
    use serde_json::{json, Value};
    use tokio::sync::{mpsc, watch};

    #[derive(Default)]
    pub struct Inner {
        pub calls: Vec<(String, Value)>,
        pub items: Vec<Value>,
        /// The session's events as `session.history` entries, `{event, view?}`, oldest first.
        pub history: Vec<Value>,
        /// The `projections.values` the tail page carries.
        pub projections: Value,
        /// The `subagent.list` entries of every parent, and the events `subagent.history` serves.
        pub children: Vec<Value>,
        pub child_history: Vec<Value>,
        /// Methods the stub refuses, with `{code, message}`.
        pub refuse: Vec<String>,
        /// Methods the stub refuses with a code and message of their own.
        pub errors: Vec<(String, String, String)>,
        /// Like `errors`, but each entry refuses one call only.
        pub once: Vec<(String, String, String)>,
        /// One sender per open `events.mux` socket; `None` closes it.
        pub feeds: Vec<mpsc::UnboundedSender<Option<Value>>>,
        /// Set by [`Down::down`]: a call on a connection still open gets no answer.
        pub down: bool,
        /// A command's answer by its line. A line with no entry succeeds with no text.
        pub commands: Vec<(String, Value)>,
        /// The values of `session.*` calls that answer something other than `{accepted: true}`.
        pub values: Vec<(String, Value)>,
        /// Each body posted to `/api/respond`.
        pub responses: Vec<Value>,
        /// What `/api/respond` answers, `{accepted: true}` when unset.
        pub receipt: Option<Value>,
    }

    #[derive(Clone, Default)]
    pub struct Stub(pub Arc<Mutex<Inner>>);

    impl Stub {
        pub fn calls(&self) -> Vec<(String, Value)> {
            self.0.lock().unwrap().calls.clone()
        }

        pub fn methods(&self) -> Vec<String> {
            self.calls().into_iter().map(|(m, _)| m).collect()
        }

        pub fn last(&self) -> (String, Value) {
            self.calls().pop().expect("a call")
        }

        pub fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
            f(&mut self.0.lock().unwrap())
        }

        /// How many times `method` was called.
        pub fn count(&self, method: &str) -> usize {
            self.calls().iter().filter(|(m, _)| m == method).count()
        }

        /// How many `events.mux` sockets are open.
        pub fn sockets(&self) -> usize {
            self.with(|g| {
                g.feeds.retain(|f| !f.is_closed());
                g.feeds.len()
            })
        }

        /// Push `frame` on every open `events.mux` socket.
        pub fn push(&self, frame: Value) {
            self.with(|g| g.feeds.iter().for_each(|f| _ = f.send(Some(frame.clone()))));
        }

        /// Close every open `events.mux` socket; the fork stays up.
        pub fn hang_up(&self) {
            self.with(|g| g.feeds.drain(..).for_each(|f| _ = f.send(None)));
        }
    }

    async fn mux(State(stub): State<Stub>, ws: WebSocketUpgrade) -> Response {
        ws.on_upgrade(move |socket| feed(stub, socket))
    }

    async fn feed(stub: Stub, mut socket: WebSocket) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        stub.with(|g| g.feeds.push(tx));
        loop {
            tokio::select! {
                frame = rx.recv() => match frame {
                    Some(Some(v)) => if socket.send(Message::Text(v.to_string().into())).await.is_err() { break },
                    _ => break,
                },
                got = socket.recv() => if !matches!(got, Some(Ok(_))) { break },
            }
        }
        let _ = socket.send(Message::Close(None)).await;
    }

    async fn api(State(stub): State<Stub>, Path(method): Path<String>, Json(body): Json<Value>) -> Json<Value> {
        assert_eq!(body["type"], "client-request");
        assert_eq!(body["method"], method);
        let mut g = stub.0.lock().unwrap();
        g.calls.push((method.clone(), body["payload"].clone()));
        if g.down {
            return Json(json!({}));
        }
        if let Some(i) = g.once.iter().position(|(m, _, _)| *m == method) {
            let (_, code, message) = g.once.remove(i);
            return Json(json!({"result": {"ok": false, "error": {"code": code, "message": message}}}));
        }
        if let Some((_, code, message)) = g.errors.iter().find(|(m, _, _)| *m == method) {
            return Json(json!({"result": {"ok": false, "error": {"code": code, "message": message}}}));
        }
        if g.refuse.contains(&method) {
            return Json(json!({"result": {"ok": false, "error": {"code": "E_STUB", "message": "refused"}}}));
        }
        let given = g.values.iter().rev().find(|(m, _)| *m == method).map(|(_, v)| v.clone());
        let value = match (method.as_str(), given) {
            (_, Some(v)) => v,
            ("session.list", _) => json!({"items": g.items}),
            ("session.history", _) => history_page(&g.history, &g.projections, &body["payload"]),
            ("subagent.list", _) => json!({"entries": g.children, "parentAvailable": true}),
            ("subagent.history", _) => history_page(&g.child_history, &Value::Null, &body["payload"]),
            ("commands/execute", _) => {
                let line = body["payload"]["args"]["line"].as_str().unwrap_or_default();
                match g.commands.iter().rev().find(|(l, _)| l == line) {
                    Some((_, Value::Null)) => return Json(json!({"type": "server-response", "rpcId": body["rpcId"], "result": {"ok": true}})),
                    Some((_, v)) => v.clone(),
                    None => json!({"commandId": "cmd-stub-1", "result": {"kind": "success", "text": ""}}),
                }
            }
            _ => json!({"accepted": true}),
        };
        Json(json!({"type": "server-response", "rpcId": body["rpcId"], "result": {"ok": true, "value": value}}))
    }

    /// A `session.history` answer as the fork cuts it: the newest `maxMessages` append-origin
    /// messages below `beforeSeq`, with every raw event from the oldest one's first source on.
    fn history_page(history: &[Value], projections: &Value, payload: &Value) -> Value {
        let before = payload["beforeSeq"].as_i64();
        let window: Vec<&Value> = history.iter().filter(|e| before.is_none_or(|b| e["event"]["seq"].as_i64().unwrap_or(0) < b)).collect();
        let (mut count, mut cut) = (0, 0);
        for e in window.iter().rev() {
            let ev = &e["event"];
            if !matches!(ev["type"].as_str(), Some("user/message" | "assistant/message" | "tool/result")) || ev["surfaceOp"] != "append" {
                continue;
            }
            count += 1;
            let from = ev["sourceEventSeqs"].as_array().into_iter().flatten().filter_map(Value::as_i64).chain([ev["seq"].as_i64().unwrap()]).min().unwrap();
            if count >= payload["maxMessages"].as_i64().unwrap_or(i64::MAX) {
                cut = from;
                break;
            }
        }
        let events: Vec<&&Value> = window.iter().filter(|e| e["event"]["seq"].as_i64().unwrap_or(0) >= cut).collect();
        let mut out = json!({"events": events, "hasMore": cut > 0});
        if before.is_none() {
            let as_of = history.last().and_then(|e| e["event"]["seq"].as_i64()).unwrap_or(-1);
            out["projections"] = json!({"asOfSeq": as_of, "values": projections});
        }
        out
    }

    async fn respond(State(stub): State<Stub>, Json(body): Json<Value>) -> Json<Value> {
        let mut g = stub.0.lock().unwrap();
        // The fork's rule for a question that takes one label: a label or free text, never both.
        let answers = body.pointer("/result/value/answer/answers").and_then(Value::as_array);
        let both = answers.into_iter().flatten().any(|a| a.get("custom").is_some() && a["selected"] != json!([]));
        g.responses.push(body);
        Json(g.receipt.clone().unwrap_or_else(|| if both { json!({"accepted": false, "reason": "bad-response"}) } else { json!({"accepted": true}) }))
    }

    /// Serve the stub on an ephemeral loopback port and answer the port.
    pub async fn serve(stub: Stub) -> u16 {
        serve_until(stub).await.0
    }

    /// Takes the stub's fork down: the port stops listening and every socket closes.
    pub struct Down(watch::Sender<bool>, Stub);

    impl Down {
        pub fn down(&self) {
            self.1.with(|g| g.down = true);
            let _ = self.0.send(true);
            self.1.hang_up();
        }
    }

    /// The token the stub takes, as the fork takes its own.
    pub const TOKEN: &str = "stub-token";

    async fn require_token(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
        if req.headers().get(super::TOKEN_HEADER).and_then(|v| v.to_str().ok()) != Some(TOKEN) {
            return axum::http::StatusCode::FORBIDDEN.into_response();
        }
        next.run(req).await
    }

    /// [`serve`], with a handle that takes the fork down.
    pub async fn serve_until(stub: Stub) -> (u16, Down) {
        let app = axum::Router::new()
            .route("/api/events.mux", axum::routing::get(mux))
            .route("/api/respond", axum::routing::post(respond))
            .route("/api/{*method}", axum::routing::post(api))
            .layer(axum::middleware::from_fn(require_token))
            .with_state(stub.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, mut rx) = watch::channel(false);
        tokio::spawn(async move {
            let stop = async move {
                if rx.wait_for(|down| *down).await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            axum::serve(listener, app).with_graceful_shutdown(stop).await.unwrap()
        });
        (port, Down(tx, stub))
    }

    /// A loopback port nothing listens on.
    pub async fn dead_port() -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_call_carries_the_envelope_and_a_refusal_names_the_code() {
        let s = stub::Stub::default();
        let port = stub::serve(s.clone()).await;
        assert!(Fork::new(port, "wrong").rpc("session.cancel", json!({})).await.is_err(), "a call without the token");
        let fork = Fork::new(port, stub::TOKEN);
        assert_eq!(fork.rpc("session.cancel", json!({"sessionId": "x"})).await.unwrap(), json!({"accepted": true}));
        assert_eq!(s.last(), ("session.cancel".into(), json!({"sessionId": "x"})));
        s.with(|g| g.refuse.push("session.rename".into()));
        let e = fork.rpc("session.rename", json!({})).await.unwrap_err();
        assert_eq!(e.0, "session.rename: E_STUB: refused");
    }

}
