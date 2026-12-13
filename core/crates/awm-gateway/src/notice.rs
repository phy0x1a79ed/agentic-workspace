//! The experimental notice: the first call a session makes to a tool whose chain ran an
//! experimental build carries it, on MCP, the CLI and HTTP alike. A call from no session
//! carries it every time, since nothing remembers that caller.

use std::collections::HashSet;
use std::sync::Mutex;

/// The notice, as DECISIONS § sdk-cutover words it.
pub const NOTICE: &str = "this was ran on latest experimental. if suspicious of correctness, call again using the stable flag";

/// How many (session, tool) pairs are remembered. Past it the set starts again, so a long-lived
/// gateway holds no ended session for ever, at the cost of one repeated notice.
const KEEP: usize = 4096;

#[derive(Default)]
pub struct Notices {
    shown: Mutex<HashSet<(String, String)>>,
}

impl Notices {
    /// The notice for an experimental call to `tool` from `session`, unless that session saw it.
    pub fn first(&self, session: Option<&str>, tool: &str) -> Option<&'static str> {
        if let Some(session) = session {
            let mut shown = self.shown.lock().unwrap_or_else(|p| p.into_inner());
            if shown.len() >= KEEP {
                shown.clear();
            }
            if !shown.insert((session.to_string(), tool.to_string())) {
                return None;
            }
        }
        Some(NOTICE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_sees_the_notice_once_per_tool() {
        let n = Notices::default();
        assert_eq!(n.first(Some("s1"), "journal"), Some(NOTICE));
        assert!(n.first(Some("s1"), "journal").is_none());
        assert!(n.first(Some("s1"), "search").is_some());
        assert!(n.first(Some("s2"), "journal").is_some());
        assert!(n.first(None, "journal").is_some() && n.first(None, "journal").is_some(), "no session, no memory");
    }

    #[test]
    fn the_set_stays_bounded() {
        let n = Notices::default();
        for i in 0..KEEP + 1 {
            n.first(Some(&format!("s{i}")), "t");
        }
        assert!(n.shown.lock().unwrap().len() <= KEEP);
    }
}
