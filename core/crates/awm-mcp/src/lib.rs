//! `awm mcp`: a stdio MCP server for one session. Each `tools/list` reads the session's list from
//! the gateway: `gateway`, `tools`, the node's pick, and the tools this session loaded, which
//! only the proxy holds, so they end with it. Each `tools/call` posts to `/invoke`, so the
//! gateway can restart under it. Once the client has listed the tools, the proxy rereads the
//! list every `POLL` and sends `notifications/tools/list_changed` when it differs, so a hot
//! reload (R144) or a new daily pick reaches the session without a restart. A `tools load` or
//! `unload` sends it at once. A call's `stable` argument rides beside the call rather than in its
//! arguments, and the gateway's experimental notice follows the result.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use awm_proto::native;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

const PROTOCOL: &str = "2025-06-18";
const POLL: Duration = Duration::from_secs(15);
const LIST_CHANGED: &str = "notifications/tools/list_changed";
const CANCELLED: &str = "notifications/cancelled";
/// How long a load's answer waits for the client to list again.
const RELIST_WAIT: Duration = Duration::from_secs(2);

pub struct Proxy {
    url: String,
    client: reqwest::Client,
    /// A digest of the tool list the client last got. `None` until it lists them.
    listed: std::sync::Mutex<Option<u64>>,
    /// Wakes a load's answer once the client has listed again.
    relisted: tokio::sync::Notify,
    /// The tools this session loaded, and the picked tools it unloaded.
    loaded: std::sync::Mutex<(BTreeSet<String>, BTreeSet<String>)>,
}

fn digest(tools: &Value) -> u64 {
    let mut h = DefaultHasher::new();
    tools.to_string().hash(&mut h);
    h.finish()
}

impl Proxy {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into().trim_end_matches('/').to_string(),
            client: reqwest::Client::new(),
            listed: std::sync::Mutex::new(None),
            relisted: tokio::sync::Notify::new(),
            loaded: Default::default(),
        }
    }

    /// Whether the catalog differs from the list the client last got. A gateway that does not
    /// answer is no change: the client keeps its list until the gateway is back.
    pub async fn list_changed(&self) -> bool {
        let Some(seen) = *self.listed.lock().unwrap_or_else(|p| p.into_inner()) else { return false };
        match self.fetch().await {
            Ok(tools) => digest(&tools) != seen,
            Err(_) => false,
        }
    }

    /// Answer one JSON-RPC message. A notification gets no answer. `out` carries the
    /// notification a load sends before its answer.
    pub async fn handle(&self, msg: &Value, out: &mpsc::UnboundedSender<Value>) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = id?;
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL),
                "capabilities": {"tools": {"listChanged": true}},
                "serverInfo": {"name": "awm", "version": env!("CARGO_PKG_VERSION")},
            })),
            "ping" => Ok(json!({})),
            "tools/list" => self.list().await,
            "tools/call" => Ok(self.call(msg.get("params").unwrap_or(&Value::Null), out).await),
            other => Err((-32601, format!("method {other:?} not found"))),
        };
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        })
    }

    async fn list(&self) -> Result<Value, (i64, String)> {
        let tools = self.fetch().await?;
        *self.listed.lock().unwrap_or_else(|p| p.into_inner()) = Some(digest(&tools));
        self.relisted.notify_waiters();
        Ok(json!({"tools": tools}))
    }

    async fn fetch(&self) -> Result<Value, (i64, String)> {
        let (load, hide) = {
            let loaded = self.loaded.lock().unwrap_or_else(|p| p.into_inner());
            (loaded.0.iter().cloned().collect::<Vec<_>>().join(","), loaded.1.iter().cloned().collect::<Vec<_>>().join(","))
        };
        let resp = self
            .client
            .get(format!("{}/tools", self.url))
            .query(&[("view", "session"), ("load", &load), ("hide", &hide)])
            .send()
            .await
            .map_err(|e| (-32000, format!("awm gateway unreachable at {}: {e}", self.url)))?;
        let body: Value = resp.json().await.map_err(|e| (-32000, e.to_string()))?;
        Ok(body.get("tools").cloned().unwrap_or(json!([])))
    }

    async fn call(&self, params: &Value, out: &mpsc::UnboundedSender<Value>) -> Value {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let mut args = params.get("arguments").cloned().unwrap_or(json!({}));
        let stable = args.as_object_mut().and_then(|a| a.remove("stable")).and_then(|s| s.as_bool()).unwrap_or(false);
        let load = (name == native::TOOLS).then(|| args["verb"].as_str()).flatten().filter(|v| [native::LOAD, native::UNLOAD].contains(v)).map(|v| v == native::LOAD);
        let key = params.get("_meta").and_then(|m| m.get(native::SESSION_KEY_META)).and_then(Value::as_str).map(str::to_string);
        let mut request = self
            .client
            .post(format!("{}/invoke", self.url))
            .header("X-Awm-Surface", "mcp")
            .header(native::SESSION_PID_HEADER, session_pid().to_string());
        if let Some(key) = key.or_else(native::session_key) {
            request = request.header(native::SESSION_KEY_HEADER, key);
        }
        let sent = request
            .json(&json!({"name": name, "args": args, "stable": stable}))
            .send()
            .await;
        let mut notice = None;
        let (text, is_error) = match sent {
            Err(e) => (format!("awm gateway unreachable at {}: {e}", self.url), true),
            Ok(resp) => {
                let ok = resp.status().is_success();
                let status = resp.status().as_u16();
                let body: Value = resp.json().await.unwrap_or(Value::Null);
                notice = body.get("notice").and_then(Value::as_str).map(str::to_string);
                if ok {
                    (body.get("result").and_then(Value::as_str).unwrap_or_default().to_string(), false)
                } else {
                    let detail = body.get("detail").cloned().unwrap_or(body);
                    let text = match detail {
                        Value::String(s) => s,
                        other => other.to_string(),
                    };
                    (format!("Error {status}: {text}"), true)
                }
            }
        };
        if let (Some(load), false, Some(tool)) = (load, is_error, args.pointer("/args/name").and_then(Value::as_str)) {
            {
                let mut guard = self.loaded.lock().unwrap_or_else(|p| p.into_inner());
                let (shown, hidden) = &mut *guard;
                let (add, drop) = if load { (shown, hidden) } else { (hidden, shown) };
                add.insert(tool.to_string());
                drop.remove(tool);
            }
            self.relist(out).await;
        }
        let content: Vec<Value> = std::iter::once(text).chain(notice).map(|t| json!({"type": "text", "text": t})).collect();
        json!({"content": content, "isError": is_error})
    }

    /// Tell the client its list changed, and hold the answer until it lists again, so the client
    /// does not call the tool before it is listed.
    async fn relist(&self, out: &mpsc::UnboundedSender<Value>) {
        let relisted = self.relisted.notified();
        *self.listed.lock().unwrap_or_else(|p| p.into_inner()) = None;
        if out.send(json!({"jsonrpc": "2.0", "method": LIST_CHANGED})).is_ok() {
            let _ = tokio::time::timeout(RELIST_WAIT, relisted).await;
        }
    }
}

/// The session this proxy serves, by the pid of the harness that started it.
fn session_pid() -> i32 {
    // SAFETY: getppid has no preconditions.
    unsafe { libc::getppid() }
}

/// Serve MCP over stdin and stdout, one JSON message per line.
pub async fn run_stdio(url: &str) -> anyhow::Result<()> {
    serve(url, tokio::io::stdin(), tokio::io::stdout()).await
}

/// Each request runs as its own task, and `notifications/cancelled` aborts it. The gateway
/// takes the closed request as a cancel of the call.
async fn serve(url: &str, input: impl AsyncRead + Unpin, mut output: impl AsyncWrite + Unpin) -> anyhow::Result<()> {
    let proxy = Arc::new(Proxy::new(url));
    let (out, mut outbox) = mpsc::unbounded_channel::<Value>();
    let watcher = tokio::spawn({
        let (proxy, out) = (proxy.clone(), out.clone());
        async move {
            loop {
                tokio::time::sleep(POLL).await;
                if proxy.list_changed().await {
                    // The client lists again on the notification; until then it is not told twice.
                    *proxy.listed.lock().unwrap_or_else(|p| p.into_inner()) = None;
                    if out.send(json!({"jsonrpc": "2.0", "method": LIST_CHANGED})).is_err() {
                        return;
                    }
                }
            }
        }
    });
    let read = async move {
        let mut lines = BufReader::new(input).lines();
        let mut running: HashMap<String, AbortHandle> = HashMap::new();
        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            let msg = match serde_json::from_str::<Value>(&line) {
                Ok(msg) => msg,
                Err(e) => {
                    out.send(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}}))?;
                    continue;
                }
            };
            if msg["method"] == CANCELLED {
                if let Some(call) = running.remove(&msg["params"]["requestId"].to_string()) {
                    call.abort();
                }
                continue;
            }
            running.retain(|_, call| !call.is_finished());
            let id = msg["id"].to_string();
            let (proxy, out) = (proxy.clone(), out.clone());
            let call = tokio::spawn(async move {
                if let Some(reply) = proxy.handle(&msg, &out).await {
                    let _ = out.send(reply);
                }
            });
            running.insert(id, call.abort_handle());
        }
        watcher.abort();
        anyhow::Ok(())
    };
    // The outbox closes once the input has ended, the watcher is gone and every running call
    // has answered.
    let write = async {
        while let Some(msg) = outbox.recv().await {
            output.write_all(format!("{msg}\n").as_bytes()).await?;
            output.flush().await?;
        }
        anyhow::Ok(())
    };
    tokio::try_join!(read, write)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn no_change_before_the_client_lists() {
        // Nothing listens on port 9, and no list was handed out yet.
        let p = Proxy::new("http://127.0.0.1:9");
        assert!(!p.list_changed().await);
        *p.listed.lock().unwrap() = Some(digest(&json!([])));
        assert!(!p.list_changed().await, "an unreachable gateway is no change");
    }

    #[test]
    fn the_digest_follows_the_list() {
        assert_eq!(digest(&json!([{"name": "a"}])), digest(&json!([{"name": "a"}])));
        assert_ne!(digest(&json!([{"name": "a"}])), digest(&json!([{"name": "b"}])));
    }

    /// A gateway that reports each call as it arrives. `hang` never answers and reports its
    /// closed connection, `late` answers once released, and any other call answers at once.
    async fn gateway(events: mpsc::UnboundedSender<&'static str>, release: Arc<tokio::sync::Notify>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut conn, _) = listener.accept().await.unwrap();
                let (events, release) = (events.clone(), release.clone());
                tokio::spawn(async move {
                    let mut seen = String::new();
                    while !seen.ends_with('}') {
                        let mut buf = [0; 4096];
                        let n = conn.read(&mut buf).await.unwrap();
                        seen.push_str(std::str::from_utf8(&buf[..n]).unwrap());
                    }
                    if seen.contains("hang") {
                        events.send("hang arrived").unwrap();
                        assert_eq!(conn.read(&mut [0; 16]).await.unwrap_or(0), 0);
                        events.send("hang closed").unwrap();
                        return;
                    }
                    if seen.contains("late") {
                        events.send("late arrived").unwrap();
                        release.notified().await;
                    }
                    let call: Value = seen.split("\r\n\r\n").nth(1).and_then(|b| serde_json::from_str(b).ok()).unwrap_or_default();
                    let body = if call["name"] == "fresh" {
                        json!({"result": format!("stable={} args={}", call["stable"], call["args"]), "notice": "experimental"}).to_string()
                    } else {
                        r#"{"result":"done"}"#.to_string()
                    };
                    let head = format!("HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n", body.len());
                    conn.write_all((head + &body).as_bytes()).await.unwrap();
                });
            }
        });
        url
    }

    #[tokio::test]
    async fn a_hanging_call_blocks_no_other_and_stops_when_cancelled() {
        let (events, mut event) = mpsc::unbounded_channel();
        let release = Arc::new(tokio::sync::Notify::new());
        let url = gateway(events, release.clone()).await;
        let (mut input, server_in) = tokio::io::duplex(4096);
        let (server_out, output) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move { serve(&url, server_in, server_out).await });
        let mut replies = BufReader::new(output).lines();
        let call = |id: u64, name: &str| {
            format!("{}\n", json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name}}))
        };

        input.write_all(call(1, "hang").as_bytes()).await.unwrap();
        assert_eq!(event.recv().await, Some("hang arrived"));
        input.write_all(call(2, "quick").as_bytes()).await.unwrap();
        let reply: Value = serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!((&reply["id"], &reply["result"]["content"][0]["text"]), (&json!(2), &json!("done")));

        let cancel = json!({"jsonrpc": "2.0", "method": CANCELLED, "params": {"requestId": 1}});
        input.write_all(format!("{cancel}\n").as_bytes()).await.unwrap();
        assert_eq!(event.recv().await, Some("hang closed"));

        // `stable` leaves the arguments for the call itself, and the gateway's notice follows the result.
        let fresh = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "fresh", "arguments": {"verb": "v", "stable": true}}});
        input.write_all(format!("{fresh}\n").as_bytes()).await.unwrap();
        let reply: Value = serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(reply["result"]["content"], json!([{"type": "text", "text": "stable=true args={\"verb\":\"v\"}"}, {"type": "text", "text": "experimental"}]));

        input.write_all(call(3, "late").as_bytes()).await.unwrap();
        assert_eq!(event.recv().await, Some("late arrived"));
        drop(input);
        release.notify_one();
        let reply: Value = serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(reply["id"], 3, "a running call answers after the input ends, and the cancelled one never does");
        assert!(replies.next_line().await.unwrap().is_none());
        server.await.unwrap().unwrap();
    }
}
