//! The experimental notice: the first call a session makes to a tool whose chain ran an
//! experimental build carries it, on MCP, the CLI and HTTP alike. A call from no session
//! carries it every time, since nothing remembers that caller.

use std::collections::HashSet;
use std::sync::Mutex;

#[derive(Default)]
pub struct Notices {
    shown: Mutex<HashSet<(String, String)>>,
}

impl Notices {
    /// The notice for an experimental call to `tool` from `session`, unless that session saw it.
    pub fn first(&self, session: Option<&str>, tool: &str) -> Option<String> {
        if let Some(session) = session {
            if !self.shown.lock().unwrap_or_else(|p| p.into_inner()).insert((session.to_string(), tool.to_string())) {
                return None;
            }
        }
        Some(format!("{tool} ran on an experimental build, here or further along its call. Pass `stable` to run only stable builds. This notice shows once per tool in a session."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_sees_the_notice_once_per_tool() {
        let n = Notices::default();
        assert!(n.first(Some("s1"), "journal").is_some());
        assert!(n.first(Some("s1"), "journal").is_none());
        assert!(n.first(Some("s1"), "search").is_some());
        assert!(n.first(Some("s2"), "journal").is_some());
        assert!(n.first(None, "journal").is_some() && n.first(None, "journal").is_some(), "no session, no memory");
    }
}
