//! The values that an exhibit's page keeps, which Tony changes in the page and an agent reads and changes with the tool
//! (docs/harness-chat/API.md § The state of a page), and the windows that Tony has open around the exhibit. One file per exhibit.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::util::{cut, kept, lock, now_ms, save};

const SIZE_MAX: usize = 256 << 10;
const KEYS_MAX: usize = 200;
const KEY_MAX: usize = 100;
const CHANGES_MAX: usize = 50;
const WINDOWS_MAX: usize = 200;
/// A longer value stands in the list of changes as cut text.
const SHOWN_MAX: usize = 300;
/// Changes of one value by one hand this close together are one change, as when a slider moves.
const ONE_MOVE_MS: i64 = 5000;

#[derive(Clone, Serialize, Deserialize)]
pub struct Changed {
    pub at: i64,
    /// `tony`, or the session of an agent.
    pub by: String,
    pub key: String,
    pub was: Value,
    pub now: Value,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Page {
    pub values: BTreeMap<String, Value>,
    /// The newest first.
    pub changes: VecDeque<Changed>,
    #[serde(default)]
    pub space: Vec<Window>,
}

/// A window that a link of the exhibit, or of another window, opened.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Window {
    pub id: u32,
    /// The window its link is in. 0 is the exhibit itself.
    pub from: u32,
    /// The link's target, its place among the links there to the same target, and its spot when a script opened it.
    pub link: Value,
    pub exhibit: String,
    pub part: Option<String>,
    pub whole: bool,
    pub side: i8,
    /// Where Tony dragged it.
    pub spot: Option<[f64; 2]>,
}

pub struct PageStates {
    dir: PathBuf,
    turn: Mutex<()>,
}

fn shown(value: &Value) -> Value {
    let text = value.to_string();
    if text.len() > SHOWN_MAX { cut(&text, SHOWN_MAX).into() } else { value.clone() }
}

impl PageStates {
    pub fn new(state: &Path) -> PageStates {
        PageStates { dir: state.join("page-state"), turn: Mutex::new(()) }
    }

    fn file(&self, of: [&str; 3]) -> PathBuf {
        self.dir.join(hex::encode(Sha256::digest(of.join("\0")))).with_extension("json")
    }

    /// The state of the exhibit `of`: its node, its project and its id.
    pub fn read(&self, of: [&str; 3]) -> Page {
        kept(&self.file(of))
    }

    fn keep(&self, of: [&str; 3], page: &Page) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).and_then(|_| save(&self.file(of), page)).map_err(|_| "Houston could not keep that".into())
    }

    pub fn set_space(&self, of: [&str; 3], space: Vec<Window>) -> Result<(), String> {
        if space.len() > WINDOWS_MAX || serde_json::to_string(&space).map_or(0, |t| t.len()) > SIZE_MAX {
            return Err(format!("Houston remembers at most {WINDOWS_MAX} windows"));
        }
        let _turn = lock(&self.turn);
        self.keep(of, &Page { space, ..self.read(of) })
    }

    /// Sets each key of `set`. Null takes the key away.
    pub fn set(&self, of: [&str; 3], by: &str, set: &Map<String, Value>) -> Result<Page, String> {
        if let Some(key) = set.keys().find(|k| k.is_empty() || k.len() > KEY_MAX) {
            return Err(format!("a key has 1 to {KEY_MAX} bytes, and {:?} does not", cut(key, 40)));
        }
        let _turn = lock(&self.turn);
        let (mut page, at) = (self.read(of), now_ms());
        for (key, now) in set {
            let was = if now.is_null() { page.values.remove(key) } else { page.values.insert(key.clone(), now.clone()) }.unwrap_or_default();
            if was == *now {
                continue;
            }
            let last = page.changes.iter().position(|c| c.key == *key);
            let was = match last.filter(|i| page.changes[*i].by == by && at - page.changes[*i].at < ONE_MOVE_MS).and_then(|i| page.changes.remove(i)) {
                Some(move_) => move_.was,
                None => shown(&was),
            };
            page.changes.push_front(Changed { at, by: by.into(), key: key.clone(), was, now: shown(now) });
        }
        page.changes.truncate(CHANGES_MAX);
        let size = serde_json::to_string(&page.values).map_or(0, |t| t.len());
        if page.values.len() > KEYS_MAX || size > SIZE_MAX {
            return Err(format!("a page keeps at most {KEYS_MAX} values and {} KB in all", SIZE_MAX >> 10));
        }
        self.keep(of, &page)?;
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_page_keeps_what_was_set_and_who_set_it() {
        let dir = tempfile::tempdir().unwrap();
        let (states, x) = (PageStates::new(dir.path()), ["mizar", "p", "x1"]);
        let set = |by: &str, v: Value| states.set(x, by, v.as_object().unwrap());
        set("agent", json!({"cut": 0.2, "beds": [1, 2]})).unwrap();
        for cut in [0.25, 0.3, 0.4] {
            set("tony", json!({"cut": cut})).unwrap();
        }
        let page = PageStates::new(dir.path()).read(x);
        assert_eq!(page.values["cut"], json!(0.4));
        let first = &page.changes[0];
        assert_eq!((page.changes.len(), &*first.by, &first.was, &first.now), (3, "tony", &json!(0.2), &json!(0.4)), "a move of a slider is one change");
        assert_eq!(set("tony", json!({"cut": null, "beds": [1, 2]})).unwrap().values.len(), 1);
        assert!(set("tony", json!({"big": "a".repeat(SIZE_MAX)})).is_err() && set("tony", json!({"": 1})).is_err());
        assert_eq!(states.read(x).values.len(), 1, "a refusal keeps what there was");
        assert!(states.read(["mizar", "q", "x1"]).values.is_empty());
        let window = Window { id: 2, from: 0, link: json!({"ref": "Figures/One#a", "n": 0}), exhibit: "x2".into(), part: Some("a".into()), whole: false, side: 1, spot: None };
        states.set_space(x, vec![window.clone()]).unwrap();
        let page = set("agent", json!({"beds": [3]})).unwrap();
        assert_eq!((page.space, page.values["beds"].clone()), (vec![window], json!([3])), "the windows and the values do not touch each other");
    }
}
