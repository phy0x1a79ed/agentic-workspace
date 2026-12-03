//! The settings page's contract for desktop seats: the colour of each new seat's tab group, and
//! of the frame and boxes Tony sees while an agent works.
//!
//! Chrome names a group's colour from a fixed set. The cues take any CSS colour.

use std::path::PathBuf;

use awm_plugin_sdk::{Call, Service, VerbError};
use serde_json::{json, Map, Value};

const COLORS: [&str; 9] = ["grey", "blue", "red", "yellow", "green", "pink", "purple", "cyan", "orange"];
const DEFAULT_COLOR: &str = "red";
const DEFAULT_CUE: &str = "#EF553B";

fn hex(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|d| d.is_ascii_hexdigit())
}

pub struct Settings {
    path: PathBuf,
}

impl Settings {
    pub fn new(path: PathBuf) -> Self {
        Settings { path }
    }

    fn schema() -> Value {
        json!({"type": "object", "properties": {"group_color": {
            "title": "Group colour", "type": "string", "enum": COLORS, "default": DEFAULT_COLOR,
            "description": "The colour of each new seat's tab group in Chrome. Chrome offers only these."},
            "cue_color": {"title": "Activity colour", "type": "string", "default": DEFAULT_CUE,
            "description": "The colour of the frame and target boxes on a page an agent is working, as #rrggbb."}}})
    }

    /// The ready api's `config` block.
    pub fn fragment(&self) -> Value {
        json!({"title": "Desktop seats", "schema": Self::schema()})
    }

    fn values(&self) -> Map<String, Value> {
        let stored: Value = std::fs::read(&self.path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let color = stored["group_color"].as_str().filter(|c| COLORS.contains(c)).unwrap_or(DEFAULT_COLOR);
        let cue = stored["cue_color"].as_str().filter(|c| hex(c)).unwrap_or(DEFAULT_CUE);
        Map::from_iter([("group_color".to_string(), json!(color)), ("cue_color".to_string(), json!(cue))])
    }

    pub fn color(&self) -> String {
        self.values()["group_color"].as_str().unwrap_or(DEFAULT_COLOR).to_string()
    }

    pub fn cue_color(&self) -> String {
        self.values()["cue_color"].as_str().unwrap_or(DEFAULT_CUE).to_string()
    }

    fn get(&self) -> Value {
        json!({"title": "Desktop seats", "schema": Self::schema(), "values": self.values()})
    }

    fn set(&self, patch: &Value) -> Result<Value, VerbError> {
        let mut values = self.values();
        if let Some(c) = patch.get("group_color") {
            let c = c.as_str().filter(|c| COLORS.contains(c)).ok_or_else(|| VerbError::value(format!("group_color is one of {}", COLORS.join(", "))))?;
            values.insert("group_color".into(), json!(c));
        }
        if let Some(c) = patch.get("cue_color") {
            let c = c.as_str().filter(|c| hex(c)).ok_or_else(|| VerbError::value("cue_color is a colour as #rrggbb"))?;
            values.insert("cue_color".into(), json!(c));
        }
        std::fs::write(&self.path, Value::Object(values).to_string()).map_err(|e| VerbError::runtime(e.to_string()))?;
        Ok(self.get())
    }

    /// `config_get` and `config_set`, which the gateway calls for the settings page.
    pub fn verbs(self: &std::sync::Arc<Self>, svc: Service) -> Service {
        let (a, b) = (self.clone(), self.clone());
        svc.verb(super::TOOL, "config_get", "The settings contract and its live values.", json!([]), move |_c: Call| {
            let s = a.clone();
            async move { Ok::<_, VerbError>(s.get()) }
        })
        .hidden()
        .verb(super::TOOL, "config_set", "Merge values into the settings and answer as config_get.", json!([{"name": "values", "type": "object"}]), move |c: Call| {
            let s = b.clone();
            async move { s.set(c.args.get("values").unwrap_or(&Value::Null)) }
        })
        .hidden()
    }
}
