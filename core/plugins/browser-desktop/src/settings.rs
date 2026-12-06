//! The settings page's contract for desktop seats: the colour of each new seat's tab group, and
//! of the frame and boxes Tony sees while an agent works.
//!
//! Chrome names a group's colour from a fixed set. The cues take any CSS colour.

use std::path::PathBuf;
use std::sync::Mutex;

use awm_plugin_sdk::{Call, Service, VerbError};
use serde_json::{json, Value};

const COLORS: [&str; 9] = ["grey", "blue", "red", "yellow", "green", "pink", "purple", "cyan", "orange"];
const DEFAULT_COLOR: &str = "red";
const DEFAULT_CUE: &str = "#EF553B";

fn hex(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|d| d.is_ascii_hexdigit())
}

#[derive(Clone)]
struct Values {
    group_color: String,
    cue_color: String,
}

impl Values {
    /// The stored values, each that is missing or invalid at its default.
    fn read(stored: &Value) -> Self {
        let group = stored["group_color"].as_str().filter(|c| COLORS.contains(c)).unwrap_or(DEFAULT_COLOR);
        let cue = stored["cue_color"].as_str().filter(|c| hex(c)).unwrap_or(DEFAULT_CUE);
        Values { group_color: group.into(), cue_color: cue.into() }
    }

    fn json(&self) -> Value {
        json!({"group_color": self.group_color, "cue_color": self.cue_color})
    }
}

pub struct Settings {
    path: PathBuf,
    values: Mutex<Values>,
}

impl Settings {
    pub fn new(path: PathBuf) -> Self {
        let stored: Value = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Settings { path, values: Mutex::new(Values::read(&stored)) }
    }

    fn values(&self) -> Values {
        self.values.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn color(&self) -> String {
        self.values().group_color
    }

    pub fn cue_color(&self) -> String {
        self.values().cue_color
    }

    /// The ready api's `config` block: the settings page's title and schema.
    pub fn fragment(&self) -> Value {
        json!({"title": "Desktop seats", "schema": {"type": "object", "properties": {
            "group_color": {"title": "Group colour", "type": "string", "enum": COLORS, "default": DEFAULT_COLOR,
                "description": "The colour of each new seat's tab group in Chrome. Chrome offers only these."},
            "cue_color": {"title": "Activity colour", "type": "string", "default": DEFAULT_CUE,
                "description": "The colour of the frame and target boxes on a page an agent is working, as #rrggbb."}}}})
    }

    fn get(&self) -> Value {
        let mut answer = self.fragment();
        answer["values"] = self.values().json();
        answer
    }

    fn set(&self, patch: &Value) -> Result<Value, VerbError> {
        if patch.get("group_color").is_some_and(|c| !c.as_str().is_some_and(|c| COLORS.contains(&c))) {
            return Err(VerbError::value(format!("group_color is one of {}", COLORS.join(", "))));
        }
        if patch.get("cue_color").is_some_and(|c| !c.as_str().is_some_and(hex)) {
            return Err(VerbError::value("cue_color is a colour as #rrggbb"));
        }
        let mut merged = self.values().json();
        merged.as_object_mut().expect("an object").extend(patch.as_object().cloned().unwrap_or_default());
        let values = Values::read(&merged);
        std::fs::write(&self.path, values.json().to_string()).map_err(|e| VerbError::runtime(e.to_string()))?;
        *self.values.lock().unwrap_or_else(|p| p.into_inner()) = values;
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
