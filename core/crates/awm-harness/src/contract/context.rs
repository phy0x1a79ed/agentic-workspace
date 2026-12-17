//! `loadout`'s `context` call: the text a session needs beyond the shared instruction files, for
//! its harness and its model. A harness plugin asks at a start, after a compact, and on the next
//! prompt after the model changes.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextAsk {
    /// The platform code: `cc`, `cx` or `ds`.
    pub harness: String,
    /// The model's id in the harness's catalogue, or None when the harness has not said yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// `start`, `compact` or `model`. A model change needs the model section alone.
    #[serde(default)]
    pub event: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Context {
    /// What the session reads: the sections joined, or empty when there are none.
    pub text: String,
    #[serde(default)]
    pub sections: Vec<Section>,
}

/// One tracked file behind the text, so a check can compare what each harness loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    /// `harness` or `model`.
    pub layer: String,
    pub name: String,
    pub sha256: String,
}
