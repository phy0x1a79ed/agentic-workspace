//! Tony's own accounts, drives and calendars in `social.toml`: each gmail account, each Slack
//! account that is not a bot, each `[bucket.<name>]` and each `[calendar.<name>]`.
//!
//! A table that does not parse is skipped with a note, so a bad entry never stops the bots.
//! Who may use an account is the caller's trust (`own::admit`). The one key that widens it is a
//! drive's `cooperative`, so a table that fails to parse is dropped whole, never half-read.

use std::path::Path;

use awm_chat::config::{err, opt_bool, opt_str, secret, tables, R};
use toml::{Table, Value};

use crate::own::google::Credentials;

/// The chat sites read through alcor's browser. An account may not take one of these names.
pub const SITES: [&str; 3] = ["slack", "teams", "discord"];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccountConfig {
    pub name: String,
    /// `gmail` or `slack`.
    pub platform: String,
    pub token: String,
    pub cookie: Option<String>,
    pub creds_cmd: Option<String>,
    pub display_name: Option<String>,
    /// The mailbox of a gmail account.
    pub address: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BucketConfig {
    pub name: String,
    pub kind: String,
    pub root: String,
    /// A onedrive bucket's site in the browser config, `onedrive` unless named.
    pub site: String,
    /// A google_drive bucket's sign-in.
    pub google: Credentials,
    /// A lab drive: a cooperative session reads and adds to it with no grant.
    pub cooperative: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CalendarConfig {
    pub name: String,
    pub google: Credentials,
}

#[derive(Debug, Clone, Default)]
pub struct Loaded {
    pub accounts: Vec<AccountConfig>,
    pub buckets: Vec<BucketConfig>,
    pub calendars: Vec<CalendarConfig>,
}

/// Whether `[account.<name>]` is one of Tony's own: a gmail account, or a Slack one with no bot token.
pub fn is_own(platform: &str, token: &str) -> bool {
    platform == "gmail" || (platform == "slack" && !token.starts_with("xoxb-"))
}

/// Tony's accounts, drives and calendars from the parsed file, and one note per table skipped.
pub fn load(data: &Table, cfg: &Path) -> (Loaded, Vec<String>) {
    let mut out = Loaded::default();
    let mut notes = vec![];
    match tables(data, "account", cfg, "accounts") {
        Ok(ts) => {
            for (name, s) in ts {
                let platform = s.get("platform").and_then(Value::as_str).unwrap_or("");
                let token = secret(s, "token", cfg, name, false).ok().flatten().unwrap_or_default();
                if s.get("source").is_some() || !is_own(platform, &token) {
                    continue;
                }
                match account(name, s, cfg) {
                    Ok(a) => out.accounts.push(a),
                    Err(e) => notes.push(format!("[account.{name}] skipped: {e}")),
                }
            }
        }
        Err(e) => notes.push(e.0),
    }
    match tables(data, "bucket", cfg, "buckets") {
        Ok(ts) => {
            for (name, s) in ts {
                match bucket(name, s, cfg) {
                    Ok(b) => out.buckets.push(b),
                    Err(e) => notes.push(format!("[bucket.{name}] skipped: {e}")),
                }
            }
        }
        Err(e) => notes.push(e.0),
    }
    match tables(data, "calendar", cfg, "calendars") {
        Ok(ts) => {
            for (name, s) in ts {
                match google(s, cfg, &format!("[calendar.{name}]"), false) {
                    Ok(google) => out.calendars.push(CalendarConfig { name: name.trim().to_string(), google }),
                    Err(e) => notes.push(format!("[calendar.{name}] skipped: {e}")),
                }
            }
        }
        Err(e) => notes.push(e.0),
    }
    (out, notes)
}

fn account(name: &str, s: &Table, cfg: &Path) -> R<AccountConfig> {
    let label = format!("[account.{name}]");
    let name = name.trim().to_string();
    if SITES.contains(&name.as_str()) {
        return err(format!("{label}: {name:?} names a chat site read through the browser; rename the account"));
    }
    let platform = s.get("platform").and_then(Value::as_str).unwrap_or("").to_string();
    let creds_cmd = match s.get("creds_cmd") {
        None => None,
        Some(Value::String(c)) if !c.trim().is_empty() => Some(c.trim().to_string()),
        Some(_) => return err(format!("{label}.creds_cmd must be a non-empty string")),
    };
    let token = secret(s, "token", cfg, &format!("{label}.token"), creds_cmd.is_none())?.unwrap_or_default();
    let cookie = secret(s, "cookie", cfg, &format!("{label}.cookie"), false)?;
    if platform == "slack" && creds_cmd.is_none() && token.starts_with("xoxc-") && cookie.is_none() {
        return err(format!("{label}: an xoxc- session token requires a paired cookie (or cookie_file), or use creds_cmd"));
    }
    let address = opt_str(s, "address", cfg, &label)?.filter(|a| !a.is_empty());
    if platform == "gmail" && address.is_none() {
        return err(format!("{label}.address (the mailbox email) is required for gmail accounts"));
    }
    Ok(AccountConfig {
        name,
        platform,
        token,
        cookie,
        creds_cmd,
        display_name: opt_str(s, "display_name", cfg, &label)?.filter(|d| !d.is_empty()),
        address,
        enabled: opt_bool(s, "enabled", true, cfg, &label)?,
    })
}

fn bucket(name: &str, s: &Table, cfg: &Path) -> R<BucketConfig> {
    let label = format!("[bucket.{name}]");
    let name = name.trim().to_string();
    let root = opt_str(s, "root", cfg, &label)?.unwrap_or_default();
    let cooperative = opt_bool(s, "cooperative", false, cfg, &label)?;
    match s.get("kind").and_then(Value::as_str).unwrap_or("") {
        "google_drive" => {}
        "onedrive" => {
            let site = opt_str(s, "site", cfg, &label)?.unwrap_or_default();
            return Ok(BucketConfig { name, kind: "onedrive".into(), root, site, cooperative, ..Default::default() });
        }
        _ => return err(format!("{label}.kind must be google_drive or onedrive")),
    }
    Ok(BucketConfig { name, kind: "google_drive".into(), root, site: String::new(), google: google(s, cfg, &label, true)?, cooperative })
}

/// A Google sign-in. Unless `signed_in` is required, its token file may be missing until the first one.
fn google(s: &Table, cfg: &Path, label: &str, signed_in: bool) -> R<Credentials> {
    let client_id = match s.get("client_id").and_then(Value::as_str).map(str::trim) {
        Some(c) if !c.is_empty() => c.to_string(),
        _ => return err(format!("{label}.client_id is required for a Google sign-in")),
    };
    let token_file = opt_str(s, "refresh_token_file", cfg, label)?.filter(|_| !s.contains_key("refresh_token")).map(|f| cfg.parent().unwrap_or(Path::new(".")).join(f));
    let refresh_token = match &token_file {
        Some(f) if !signed_in && !f.exists() => String::new(),
        _ => secret(s, "refresh_token", cfg, &format!("{label}.refresh_token"), true)?.unwrap_or_default(),
    };
    Ok(Credentials { client_id, client_secret: secret(s, "client_secret", cfg, &format!("{label}.client_secret"), true)?.unwrap_or_default(), refresh_token, token_file })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tonys_accounts_and_buckets_load_and_a_bad_table_is_skipped_with_a_note() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("pw"), " app pw \n").unwrap();
        std::fs::write(tmp.path().join("bot"), "xoxb-1\n").unwrap();
        let p = tmp.path().join("social.toml");
        std::fs::write(
            &p,
            r#"
[account.gmail]
platform = "gmail"
address = "me@example.com"
token_file = "pw"
[account.tony-slack]
platform = "slack"
token = "xoxc-1"
cookie = "xoxd-1"
[account.bot]
platform = "slack"
token_file = "bot"
[account.discord-bot]
platform = "discord"
token = "d"
[account.nomail]
platform = "gmail"
token = "x"
[account.teams]
platform = "slack"
token = "xoxp-1"
[bucket.drive]
kind = "google_drive"
client_id = "id"
client_secret = "s"
refresh_token = "r"
[bucket.lab]
kind = "onedrive"
site = "sharepoint"
root = "/sites/lab"
cooperative = true
[bucket.bad]
kind = "dropbox"
[bucket.unsigned]
kind = "google_drive"
client_id = "id"
client_secret = "s"
refresh_token_file = "none-yet"
[calendar.tony]
client_id = "id"
client_secret = "s"
refresh_token_file = "none-yet"
[calendar.nowhere]
client_id = "id"
client_secret = "s"
"#,
        )
        .unwrap();
        let data: Table = std::fs::read_to_string(&p).unwrap().parse().unwrap();
        let (got, notes) = load(&data, &p);
        assert_eq!(got.accounts.iter().map(|a| (a.name.as_str(), a.token.as_str())).collect::<Vec<_>>(), [("gmail", "apppw"), ("tony-slack", "xoxc-1")]);
        assert_eq!(got.buckets.iter().map(|b| (b.name.as_str(), b.kind.as_str(), b.site.as_str(), b.cooperative)).collect::<Vec<_>>(), [("drive", "google_drive", "", false), ("lab", "onedrive", "sharepoint", true)]);
        assert_eq!(got.calendars.iter().map(|c| (c.name.as_str(), c.google.refresh_token.as_str(), c.google.token_file.clone())).collect::<Vec<_>>(), [("tony", "", Some(tmp.path().join("none-yet")))], "a calendar loads before its first sign-in");
        assert_eq!(notes.len(), 5, "nomail, teams, bad, unsigned and nowhere are skipped: {notes:?}");
    }
}
