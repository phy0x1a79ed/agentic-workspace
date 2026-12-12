//! One JSON line each way.
//!
//! A stream opens with a request named [`WS_OPEN`] with `{path}`. The far side answers with
//! responses marked `more` (each `result` a `WsMsg`) and a last one without. The near side
//! sends into the stream with [`WS_SEND`] under the stream's id, and ends it with [`WS_CLOSE`].

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const WS_OPEN: &str = "_ws";
pub const WS_SEND: &str = "_ws_send";
pub const WS_CLOSE: &str = "_ws_close";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub args: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// A stream message: more follow under this id.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}
