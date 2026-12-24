//! Small helpers that several modules share.

use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// `text` cut to `max` characters, with `…` where it was cut.
pub fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn now_s() -> i64 {
    now_ms() / 1000
}

/// The guard of `m`, whether or not a holder panicked: no state here is left half-written.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The string at `key`, trimmed, if it is not empty.
pub fn text(v: &serde_json::Value, key: &str) -> Option<String> {
    v.get(key).and_then(serde_json::Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string)
}

/// Not empty, within `max` bytes, and only letters, digits and the bytes of `extra`.
pub fn safe(text: &str, extra: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.bytes().all(|b| b.is_ascii_alphanumeric() || extra.as_bytes().contains(&b))
}

/// Why a callee refused: its own `reason` or `error`, else `otherwise`.
pub fn refusal(answer: &serde_json::Value, otherwise: &str) -> String {
    ["reason", "error"].iter().find_map(|k| answer.get(*k)?.as_str()).unwrap_or(otherwise).to_string()
}

/// What `save` wrote to `file`, or nothing yet.
pub fn kept<T: Default + serde::de::DeserializeOwned>(file: &std::path::Path) -> T {
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// A random id that starts with `kind`.
pub fn new_id(kind: char) -> String {
    format!("{kind}{}", hex::encode(rand::random::<[u8; 4]>()))
}

/// Write `value` as the whole of `file`, through a rename.
pub fn save(file: &std::path::Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(value)?).and_then(|_| std::fs::rename(&tmp, file))
}
