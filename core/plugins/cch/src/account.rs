//! Whether Claude Code is signed in on this node, from its own `auth status`.

use std::path::Path;
use std::time::Duration;

use chrono::DateTime;
use serde_json::Value;

const STATUS_TIMEOUT: Duration = Duration::from_secs(20);
const SIGNED_OUT: &str = "Claude Code is not signed in on this node: run `claude auth login` there";

/// The sign-in without the account it is of: neither a name nor an address passes through here.
#[derive(Debug, Default, PartialEq)]
pub struct SignIn {
    pub signed_in: Option<bool>,
    /// Epoch ms.
    pub expires_at: Option<i64>,
    pub detail: Option<&'static str>,
}

fn read(status: &Value, now_ms: i64) -> SignIn {
    let expires_at = status["loginExpiresAt"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp_millis());
    match status["loggedIn"].as_bool() {
        Some(true) if expires_at.is_some_and(|t| t <= now_ms) => {
            SignIn { signed_in: Some(false), expires_at, detail: Some("The Claude login on this node has ended: run `claude auth login` there") }
        }
        Some(true) => SignIn { signed_in: Some(true), expires_at, detail: None },
        Some(false) => SignIn { signed_in: Some(false), expires_at: None, detail: Some(SIGNED_OUT) },
        None => SignIn { detail: Some("Claude Code did not say whether it is signed in"), ..SignIn::default() },
    }
}

/// Ask `claude`, which exits non-zero when it is signed out but still answers.
pub async fn sign_in(claude: &Path, cwd: &Path) -> SignIn {
    let mut run = tokio::process::Command::new(claude);
    run.args(["auth", "status", "--json"]).current_dir(cwd).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(STATUS_TIMEOUT, run.output()).await;
    let status = out.ok().and_then(Result::ok).and_then(|out| serde_json::from_slice(&out.stdout).ok()).unwrap_or(Value::Null);
    read(&status, chrono::Utc::now().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_sign_in_gives_its_end_and_never_whose_it_is() {
        let status = json!({"loggedIn": true, "loginExpiresAt": "2027-01-01T00:00:00.500Z", "email": "someone@example.org", "orgName": "Someone"});
        let end = 1_798_761_600_500;
        assert_eq!(read(&status, end - 1), SignIn { signed_in: Some(true), expires_at: Some(end), detail: None });
        assert_eq!(read(&status, end).signed_in, Some(false));
        assert_eq!(read(&json!({"loggedIn": false}), 0).signed_in, Some(false));
        assert_eq!(read(&Value::Null, 0).signed_in, None);
    }

    /// The real sign-in of this node, read only: `cargo test -p awm-plugin-cch -- --ignored real_sign_in --nocapture`.
    #[tokio::test]
    #[ignore = "reads this node's own Claude login"]
    async fn real_sign_in() {
        let paths = crate::paths::Paths::from_env();
        println!("{:?}", sign_in(&paths.claude_bin, &paths.home.root).await);
        println!("{:?}", crate::settings_guard::default(&paths.home.settings()).await);
    }
}
