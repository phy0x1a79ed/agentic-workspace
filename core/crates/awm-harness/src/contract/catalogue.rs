//! What a harness offers: its models (`models`), what is left of each paid allowance
//! (`allowance`), and how a person opens one of its sessions (`open` on a `start`, `status` or
//! `list` row). The board, the status reports and `start_other` read these shapes.

use serde::{Deserialize, Serialize};

/// One model a harness can start a session on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// What `start` and `set` take as `model`.
    pub id: String,
    /// A short name for a chip.
    pub label: String,
    /// The effort levels the model takes, lowest first. Empty when it has none.
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    /// Whether a session can start on it now.
    pub available: bool,
    /// Why not, for a person to read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Only Tony naming the model selects it: no default, fallback or automatic start does.
    #[serde(default)]
    pub named_only: bool,
}

/// What is left of one paid service.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Allowance {
    /// `claude`, `chatgpt` or `openrouter`.
    pub service: String,
    pub label: String,
    #[serde(default)]
    pub windows: Vec<Window>,
    /// Why there is no figure, for a person to read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// When the figures were read, in epoch milliseconds.
    pub at_ms: i64,
}

/// One limit of an allowance: a rolling window, or a credit balance, which has no reset.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub label: String,
    /// 0 to 100.
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<i64>,
}

/// How a person opens a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum Open {
    Url(String),
    /// A command to run in a terminal on the session's node.
    Command(String),
}
