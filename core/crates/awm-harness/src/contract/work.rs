//! What the `work`, `work_output` and `work_stop` verbs of every harness answer the same way.

use serde_json::{json, Value};

use super::read::first_line;

/// The characters of a work row's title or detail.
const CUT_AT: usize = 300;

/// One background command or subagent of a session, as `work` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkRow {
    pub id: String,
    /// `task` or `agent`.
    pub kind: &'static str,
    pub title: String,
    pub detail: String,
    /// `running`, `done`, `failed` or `stopped`.
    pub state: &'static str,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub can_stop: bool,
}

impl WorkRow {
    /// The first line of `text`, cut to what a title or a detail holds.
    pub fn cut(text: &str) -> String {
        first_line(text, CUT_AT)
    }

    pub fn json(&self) -> Value {
        json!({"id": self.id, "kind": self.kind, "title": self.title, "detail": self.detail, "state": self.state,
               "started_at": self.started_at, "ended_at": self.ended_at, "can_stop": self.can_stop})
    }

    /// The state a harness's own status word means; a word that says nothing of an end is `running`.
    pub fn state_from(status: &str) -> &'static str {
        match status {
            "completed" => "done",
            "failed" | "error" => "failed",
            "killed" | "stopped" => "stopped",
            _ => "running",
        }
    }
}

/// One page of a command's output, cut at whole characters: the text, where it ends, and whether
/// the output before it was skipped.
///
/// `bytes` is the output from the offset `base`; for the tail it reaches the end of the output.
/// `after` is the offset a reader has reached, or None for the tail. A page holds at most `cap`
/// bytes. None when `after` is past what `bytes` holds.
pub fn output_page(bytes: &[u8], base: u64, after: Option<u64>, cap: usize) -> Option<(String, u64, bool)> {
    let size = base + bytes.len() as u64;
    let want = match after {
        Some(a) if a > size => return None,
        Some(a) => a,
        None => size.saturating_sub(cap as u64),
    };
    let from = want.max(base);
    let skipped = if after.is_some() { want < base } else { from > 0 };
    let window = &bytes[(from - base) as usize..];
    let window = &window[..window.len().min(cap)];
    let lead = window.iter().take(3).take_while(|b| (**b & 0xC0) == 0x80).count();
    let window = &window[lead..];
    let valid = match std::str::from_utf8(window) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => window.len(),
    };
    Some((String::from_utf8_lossy(&window[..valid]).into_owned(), from + (lead + valid) as u64, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_pages_end_on_a_whole_character_and_a_stale_cursor_has_none() {
        let out = "tick 1\nüber\n".as_bytes();
        assert_eq!(output_page(out, 0, None, 64), Some(("tick 1\nüber\n".into(), 13, false)));
        assert_eq!(output_page(out, 0, Some(7), 64), Some(("über\n".into(), 13, false)));
        assert_eq!(output_page(out, 0, Some(99), 64), None);
        // The tail starts inside "ü", and a page that stops inside one waits for the rest.
        assert_eq!(output_page(out, 0, None, 5), Some(("ber\n".into(), 13, true)));
        assert_eq!(output_page(out, 0, Some(7), 2), Some(("ü".into(), 9, false)));
        assert_eq!(output_page(out, 0, Some(7), 1), Some((String::new(), 7, false)));
        // Output cut from the front: a reader behind the cut skips what was lost.
        assert_eq!(output_page(b"xyz", 10, Some(4), 64), Some(("xyz".into(), 13, true)));
        assert_eq!(output_page(b"xyz", 10, None, 64), Some(("xyz".into(), 13, true)));
    }

    #[test]
    fn a_status_word_gives_the_state_of_a_row() {
        let got: Vec<_> = ["completed", "error", "killed", "running", "x"].map(WorkRow::state_from).into();
        assert_eq!(got, ["done", "failed", "stopped", "running", "running"]);
    }
}
