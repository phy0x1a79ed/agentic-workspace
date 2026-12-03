//! What every kind of browser seat shares: the endpoint trait and the refusal a verb answers.

use std::future::Future;
use std::pin::Pin;

use awm_plugin_sdk::{Call, VerbError};
use serde_json::{json, Value};

use crate::CdpError;

pub type CdpFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, CdpError>> + Send + 'a>>;

/// A DevTools endpoint: a Chrome's browser-level connection.
pub trait Cdp: Send + Sync {
    fn send<'a>(&'a self, method: &'a str, params: Value, session: Option<&'a str>) -> CdpFuture<'a>;
    /// Changes each time the endpoint is dialled again: flat session ids die with it.
    fn generation(&self) -> u64 {
        0
    }
}

impl Cdp for crate::Browser {
    fn send<'a>(&'a self, method: &'a str, params: Value, session: Option<&'a str>) -> CdpFuture<'a> {
        Box::pin(crate::Browser::send(self, method, params, session))
    }
    fn generation(&self) -> u64 {
        crate::Browser::generation(self)
    }
}

/// A seat verb's failure. A `Seat` refusal answers as `{"error": ...}`, so the agent reads it.
#[derive(Debug)]
pub enum BookError {
    Seat(String),
    Usage(String),
    Cdp(CdpError),
    Other(anyhow::Error),
}

impl From<CdpError> for BookError {
    fn from(e: CdpError) -> Self {
        BookError::Cdp(e)
    }
}

impl From<anyhow::Error> for BookError {
    fn from(e: anyhow::Error) -> Self {
        BookError::Other(e)
    }
}

pub fn answer(r: Result<Value, BookError>) -> Result<Value, VerbError> {
    match r {
        Ok(v) => Ok(v),
        Err(BookError::Seat(msg)) => Ok(json!({"error": msg})),
        Err(BookError::Usage(msg)) => Err(VerbError::value(msg)),
        Err(BookError::Cdp(e)) => Err(VerbError::runtime(e.to_string())),
        Err(BookError::Other(e)) => Err(VerbError::from_anyhow(e)),
    }
}

/// The calling session as `<node>/<session>`, and its level. A seat is keyed on both, so a
/// caller that is no session, such as a shell on this node, gets an empty key and no seat.
pub fn owner(call: &Call) -> (String, String) {
    let c = &call.caller;
    let claim = call.caller_claim();
    let from_claim = |k: &str| claim.and_then(|v| v.get(k)).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let session = c.session.clone().filter(|s| !s.is_empty()).or_else(|| from_claim("session_id")).or_else(|| from_claim("name"));
    let key = session.map(|s| format!("{}/{s}", c.node)).unwrap_or_default();
    (key, call.caller_trust().unwrap_or("untrusted").to_string())
}

/// The node a node-level call speaks for: a caller that is no session and did not hop.
pub fn node_service(call: &Call) -> Result<String, BookError> {
    let c = &call.caller;
    if c.session.is_none() && c.origin.is_none() && !c.node.is_empty() {
        return Ok(c.node.clone());
    }
    Err(BookError::Seat("only a node's own service names its live sessions".into()))
}

/// The session ids of a `sessions_live` call.
pub fn live_sessions(call: &Call) -> Result<std::collections::HashSet<String>, BookError> {
    let live = call.args.get("live").and_then(Value::as_array).ok_or_else(|| BookError::Usage("live must be a list of session ids".into()))?;
    Ok(live.iter().filter_map(Value::as_str).map(str::to_string).collect())
}
