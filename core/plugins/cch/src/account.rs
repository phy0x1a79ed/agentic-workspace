//! Whether Claude Code is signed in on this node, from its own `auth status`, and the renewal of
//! that sign-in, from its own `auth login`: a person approves the page and brings back its code.

use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use awm_harness::claude::ClaudeHome;
use chrono::DateTime;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

const STATUS_TIMEOUT: Duration = Duration::from_secs(20);
const PAGE_TIMEOUT: Duration = Duration::from_secs(25);
const CODE_TIMEOUT: Duration = Duration::from_secs(60);
const CREDENTIALS: &str = ".credentials.json";
/// The credentials file's own sign-in. Its other keys are MCP servers' logins.
const LOGIN: &str = "claudeAiOauth";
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

/// A renewal that waits for the code. It signs in to a folder of its own, so the node's sign-in
/// stays as it is until the new one proves to be the same account's.
pub struct Renewal {
    login: Child,
    dir: PathBuf,
}

/// The account and organization a config file names.
fn owner(config: &Path) -> Option<(String, String)> {
    let config: Value = serde_json::from_slice(&std::fs::read(config).ok()?).ok()?;
    let id = |k: &str| config["oauthAccount"][k].as_str().map(str::to_string);
    Some((id("accountUuid")?, id("organizationUuid")?))
}

impl Renewal {
    /// Start a sign-in, and give the page to approve.
    pub async fn begin(claude: &Path, home: &ClaudeHome, dir: PathBuf) -> Result<(Renewal, String), String> {
        if owner(&home.trust_file).is_none() {
            return Err("no account signed in on this node before, so there is none to renew: run `claude auth login` there".into());
        }
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut login = Command::new(claude)
            .args(["auth", "login"])
            .env("CLAUDE_CONFIG_DIR", &dir)
            .env("BROWSER", "true")
            .env_remove("DISPLAY")
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("claude did not start: {e}"))?;
        let mut lines = BufReader::new(login.stdout.as_mut().expect("piped")).lines();
        let page = async {
            while let Ok(Some(line)) = lines.next_line().await {
                if line.trim().starts_with("https://") {
                    return Some(line.trim().to_string());
                }
            }
            None
        };
        let page = tokio::time::timeout(PAGE_TIMEOUT, page).await.ok().flatten();
        let page = page.ok_or("`claude auth login` gave no page to approve")?;
        Ok((Renewal { login, dir }, page))
    }

    /// Finish with the page's code, and move the new sign-in into place.
    pub async fn finish(self, home: &ClaudeHome, code: &str) -> Result<(), String> {
        let done = Renewal::exchange(self.login, &self.dir, home, code).await;
        let _ = std::fs::remove_dir_all(&self.dir);
        done
    }

    async fn exchange(mut login: Child, dir: &Path, home: &ClaudeHome, code: &str) -> Result<(), String> {
        let mut stdin = login.stdin.take().expect("piped");
        stdin.write_all(format!("{code}\n").as_bytes()).await.map_err(|_| "the sign-in ended before its code came: start again")?;
        drop(stdin);
        let ended = tokio::time::timeout(CODE_TIMEOUT, login.wait_with_output()).await;
        ended.map_err(|_| "Claude Code did not finish the sign-in: start again")?.map_err(|e| e.to_string())?;
        let read = |p: &Path| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let new = read(&dir.join(CREDENTIALS)).map(|c| c[LOGIN].clone()).filter(Value::is_object);
        let new = new.ok_or("Claude Code refused that code: start again")?;
        if owner(&dir.join(".claude.json")) != owner(&home.trust_file) {
            return Err("that page was approved with another account, so the old sign-in stays".into());
        }
        let (file, tmp) = (home.root.join(CREDENTIALS), home.root.join(".credentials.json.awm-new"));
        let mut all = read(&file).filter(Value::is_object).unwrap_or(json!({}));
        all[LOGIN] = new;
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)
            .and_then(|mut f| std::io::Write::write_all(&mut f, all.to_string().as_bytes()))
            .and_then(|()| std::fs::rename(&tmp, &file))
            .map_err(|e| format!("the new sign-in was not saved: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for `claude auth login`: it signs in as the account its code names.
    const CLAUDE: &str = r##"#!/bin/sh
echo "Opening browser"
echo "https://claude.ai/oauth/authorize?x=1"
read code
[ "$code" = bad ] && exit 1
printf '{"claudeAiOauth":{"accessToken":"%s"}}' "$code" > "$CLAUDE_CONFIG_DIR/.credentials.json"
printf '{"oauthAccount":{"accountUuid":"%s","organizationUuid":"o"}}' "$code" > "$CLAUDE_CONFIG_DIR/.claude.json"
"##;

    #[tokio::test]
    async fn a_renewal_replaces_the_sign_in_only_with_one_of_the_same_account() {
        let t = tempfile::tempdir().unwrap();
        let (claude, dir) = (t.path().join("claude"), t.path().join("sign-in"));
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o700).open(&claude).unwrap();
        std::io::Write::write_all(&mut f, CLAUDE.as_bytes()).unwrap();
        drop(f);
        let home = ClaudeHome { root: t.path().to_path_buf(), trust_file: t.path().join("claude.json") };
        let saved = t.path().join(CREDENTIALS);
        assert!(Renewal::begin(&claude, &home, dir.clone()).await.is_err(), "no earlier account");
        std::fs::write(&home.trust_file, r#"{"oauthAccount":{"accountUuid":"tony","organizationUuid":"o"}}"#).unwrap();
        std::fs::write(&saved, r#"{"claudeAiOauth":{"accessToken":"old"},"mcpOAuth":{"kept":1}}"#).unwrap();
        for (code, token) in [("bad", "old"), ("someone", "old"), ("tony", "tony")] {
            let (renewal, page) = Renewal::begin(&claude, &home, dir.clone()).await.unwrap();
            assert_eq!(page, "https://claude.ai/oauth/authorize?x=1");
            assert_eq!(renewal.finish(&home, code).await.is_ok(), token == "tony", "{code}");
            let now: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
            assert_eq!((&now[LOGIN]["accessToken"], &now["mcpOAuth"]["kept"]), (&json!(token), &json!(1)), "{code}");
            assert!(!dir.exists(), "no copy of a sign-in is left");
        }
    }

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
