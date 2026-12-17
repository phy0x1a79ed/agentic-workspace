//! A hook's way to the gateway: one blocking call, since a hook is a short process of its own.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use awm_proto::native;
use serde_json::{json, Value};

const WHOAMI_TIMEOUT: Duration = Duration::from_millis(3000);

/// Why a gateway call gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostError {
    /// The call ran out of time: it may still be running on the server.
    Timeout,
    /// The gateway answered with this non-2xx status.
    Status(u16),
    /// Nothing reached the gateway, or its answer was not JSON.
    Failed(String),
}

impl std::fmt::Display for PostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => f.write_str("timed out"),
            Self::Status(code) => write!(f, "HTTP {code}"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

/// The gateway's flat `/invoke` surface. The CLI sends no headers, so the gateway would strip
/// `_caller_pid` and every caller-scoped call would refuse.
pub trait Hub {
    /// POSTs `{name, args}` with `X-Awm-Caller-Pid: caller_pid`, and answers the response body.
    fn invoke(&self, name: &str, args: &Value, caller_pid: u32, timeout: Duration) -> Result<Value, PostError>;

    /// Calls `tool`'s `verb` as the hook's plugin over the mesh, and answers the verb's result: the
    /// route to a verb that faces plugins, such as operations' hooks.
    fn call_as_plugin(&self, tool: &str, verb: &str, args: &Value, timeout: Duration) -> Result<Value, PostError>;
}

/// [`Hub`] over a raw HTTP/1.1 POST on a blocking `TcpStream`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpHub {
    base: String,
    plugin: String,
}

impl HttpHub {
    /// The hub at `url`, a plain `http://` URL, for the hooks of `plugin`.
    pub fn new(url: &str, plugin: &str) -> Self {
        Self { base: url.trim_end_matches('/').to_string(), plugin: plugin.into() }
    }

    /// This node's hub, for the hooks of `plugin`.
    pub fn here(plugin: &str) -> Self {
        Self::new(&awm_plugin_sdk::config::hub_url(), plugin)
    }
}

fn io_error(e: io::Error) -> PostError {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => PostError::Timeout,
        _ => PostError::Failed(e.to_string()),
    }
}

fn remaining(deadline: Instant) -> Result<Duration, PostError> {
    deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or(PostError::Timeout)
}

fn connect(authority: &str, deadline: Instant) -> Result<TcpStream, PostError> {
    let has_port = match authority.rfind(']') {
        Some(end) => authority[end..].contains(':'),
        None => authority.contains(':'),
    };
    let target = if has_port { authority.to_string() } else { format!("{authority}:80") };
    let addrs = target.to_socket_addrs().map_err(|e| PostError::Failed(e.to_string()))?;
    let mut last = PostError::Failed(format!("{authority} resolves to no address"));
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, remaining(deadline)?) {
            Ok(stream) => return Ok(stream),
            Err(e) => last = io_error(e),
        }
    }
    Err(last)
}

fn dechunk(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let end = body.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&body[..end]).ok()?.split(';').next()?.trim();
        let size = usize::from_str_radix(size, 16).ok()?;
        body = &body[end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(body.get(..size)?);
        body = body.get(size + 2..)?;
    }
}

fn parse_response(raw: &[u8]) -> Result<Value, PostError> {
    let bad = || PostError::Failed("the gateway's answer is not HTTP".into());
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(bad)?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| bad())?;
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).ok_or_else(bad)?;
    if !(200..300).contains(&status) {
        return Err(PostError::Status(status));
    }
    let chunked = lines.any(|l| {
        l.split_once(':')
            .is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked"))
    });
    let body = &raw[split + 4..];
    let body = if chunked { dechunk(body).ok_or_else(bad)? } else { body.to_vec() };
    let text = String::from_utf8(body).map_err(|e| PostError::Failed(e.to_string()))?;
    let text = if text.is_empty() { "{}" } else { text.as_str() };
    serde_json::from_str(text).map_err(|e| PostError::Failed(e.to_string()))
}

impl Hub for HttpHub {
    fn invoke(&self, name: &str, args: &Value, caller_pid: u32, timeout: Duration) -> Result<Value, PostError> {
        let deadline = Instant::now() + timeout;
        let rest = self
            .base
            .strip_prefix("http://")
            .ok_or_else(|| PostError::Failed(format!("{} is not an http:// URL", self.base)))?;
        let (authority, prefix) = match rest.split_once('/') {
            Some((a, p)) => (a, format!("/{p}")),
            None => (rest, String::new()),
        };
        let mut stream = connect(authority, deadline)?;
        let body = json!({"name": name, "args": args}).to_string();
        let key = native::session_key().filter(|k| !k.contains(char::is_control));
        let key = key.map(|k| format!("{}: {k}\r\n", native::SESSION_KEY_HEADER)).unwrap_or_default();
        let request = format!(
            "POST {prefix}/invoke HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nX-Awm-Caller-Pid: {caller_pid}\r\n{key}Connection: close\r\n\r\n{body}",
            body.len()
        );
        stream.set_write_timeout(Some(remaining(deadline)?)).map_err(io_error)?;
        stream.write_all(request.as_bytes()).map_err(io_error)?;
        let mut raw = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            stream.set_read_timeout(Some(remaining(deadline)?)).map_err(io_error)?;
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(io_error(e)),
            }
        }
        parse_response(&raw)
    }

    fn call_as_plugin(&self, tool: &str, verb: &str, args: &Value, timeout: Duration) -> Result<Value, PostError> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(io_error)?;
        let opts = awm_plugin_sdk::CallOpts { timeout, ..awm_plugin_sdk::CallOpts::default() };
        runtime.block_on(mesh(&self.plugin).call_with(tool, verb, args.clone(), &opts)).map_err(|e| PostError::Failed(e.to_string()))
    }
}

/// `plugin` on this node's mesh, signing with its own key.
fn mesh(plugin: &str) -> awm_plugin_sdk::Hub {
    let awm_dir = awm_plugin_sdk::config::awm_dir();
    let key = awm_proto::mesh::Paths::new(&awm_dir).plugin_key(plugin);
    awm_plugin_sdk::Hub::new(awm_dir, &awm_plugin_sdk::config::node_name(), plugin, key)
}

/// The `result` of an `/invoke` answer, parsed once more when the gateway sent it as a string.
pub fn result_of(payload: &Value) -> Option<Value> {
    match payload.get("result")? {
        Value::String(s) => serde_json::from_str(s).ok(),
        other => Some(other.clone()),
    }
}

/// Python's truthiness of a JSON value.
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// The process that ran this hook.
pub fn parent_pid() -> u32 {
    std::os::unix::process::parent_id()
}

/// The calling session's trust level, or untrusted when reflection cannot say (fleet.md R103
/// item 2).
pub fn level(hub: &dyn Hub) -> String {
    let who = hub.invoke("reflection_whoami", &json!({}), parent_pid(), WHOAMI_TIMEOUT).ok().and_then(|p| result_of(&p));
    match who.as_ref().and_then(|w| w.get("trust")).and_then(Value::as_str) {
        Some(t @ ("trusted" | "cooperative" | "untrusted")) => t.to_string(),
        _ => "untrusted".to_string(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::net::TcpListener;

    type Answer = Box<dyn Fn(&str, &Value) -> Result<Value, PostError>>;

    /// A [`Hub`] that records each call and answers from `answer`.
    pub struct FakeHub {
        pub calls: RefCell<Vec<(String, Value, u32, Duration)>>,
        answer: Answer,
    }

    impl FakeHub {
        pub fn new(answer: impl Fn(&str, &Value) -> Result<Value, PostError> + 'static) -> Self {
            Self { calls: RefCell::new(Vec::new()), answer: Box::new(answer) }
        }
    }

    impl Hub for FakeHub {
        fn invoke(&self, name: &str, args: &Value, caller_pid: u32, timeout: Duration) -> Result<Value, PostError> {
            self.calls.borrow_mut().push((name.into(), args.clone(), caller_pid, timeout));
            (self.answer)(name, args)
        }

        /// Recorded as `tool.verb`, apart from the agent route's `tool_verb`.
        fn call_as_plugin(&self, tool: &str, verb: &str, args: &Value, timeout: Duration) -> Result<Value, PostError> {
            let name = format!("{tool}.{verb}");
            self.calls.borrow_mut().push((name.clone(), args.clone(), 0, timeout));
            (self.answer)(&name, args)
        }
    }

    /// A gateway on a local port that answers one request with `response` and hands back what it got.
    fn serve_once(response: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).into_owned();
                if let Some(split) = text.find("\r\n\r\n") {
                    let length = text[..split]
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                        .unwrap_or(0);
                    if got.len() >= split + 4 + length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let body = response.to_string();
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            stream.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&got).into_owned()
        });
        (url, handle)
    }

    #[test]
    fn a_call_carries_the_callers_pid() {
        let (url, got) = serve_once(r#"{"result": {"ok": true}}"#);
        let answer = HttpHub::new(&url, "plug").invoke("reflection_mode", &json!({"a": 1}), 77, Duration::from_secs(5)).unwrap();
        assert_eq!(result_of(&answer), Some(json!({"ok": true})));
        let request = got.join().unwrap();
        assert!(request.starts_with("POST /invoke HTTP/1.1\r\n"), "{request}");
        // Without the header the gateway strips `_caller_pid` and the call refuses.
        assert!(request.contains("\r\nX-Awm-Caller-Pid: 77\r\n"), "{request}");
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body, json!({"name": "reflection_mode", "args": {"a": 1}}));
    }

    #[test]
    fn an_unreachable_gateway_reads_as_untrusted() {
        assert_eq!(level(&HttpHub::new("http://127.0.0.1:9", "plug")), "untrusted");
    }
}
