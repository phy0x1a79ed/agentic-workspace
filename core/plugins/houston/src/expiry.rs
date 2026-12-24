//! Tony's warning before a machine's Claude or Codex sign-in ends. Houston raises it, because a
//! sign-in that ends stops the agents that could have told him.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::fleet::Fleet;

const APPROVER_NODE: &str = "alcor";
const TIMEOUT: Duration = Duration::from_secs(20);
const AHEAD_MS: i64 = 14 * 24 * 3600 * 1000;

/// What is known of one machine's sign-in. A machine nobody signed in on has none.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Known {
    /// The open ask about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<String>,
}

/// The sign-ins seen, by `<node>/<platform>`, in a file that outlives a restart.
pub struct Expiry {
    file: PathBuf,
    known: tokio::sync::Mutex<BTreeMap<String, Known>>,
}

/// Why this sign-in needs Tony, or None while it is good.
fn due(row: &Value, now_ms: i64) -> Option<String> {
    let (node, claude) = (row["node"].as_str().unwrap_or_default(), row["platform"] == "cc");
    let (who, login) = if claude { ("Claude", "claude auth login") } else { ("Codex", "codex login") };
    let fix = format!("Run `{login}` there. Agents on it stop without it.");
    if row["signed_in"] == json!(false) {
        return Some(format!("{who}'s sign-in on {node} has ended. {fix}"));
    }
    let ends = row["expires_at"].as_i64().filter(|t| t - now_ms <= AHEAD_MS)?;
    let local = chrono::DateTime::from_timestamp_millis(ends)?.with_timezone(&chrono::FixedOffset::west_opt(7 * 3600)?);
    Some(format!("{who}'s sign-in on {node} ends on {}. {fix}", local.format("%A %-d %B at %-H:%M")))
}

impl Expiry {
    pub fn open(file: PathBuf) -> Expiry {
        let known = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Expiry { file, known: tokio::sync::Mutex::new(known) }
    }

    /// Ask Tony once about each sign-in that ends soon or has ended, and withdraw the ask once
    /// it is good again. A row that says nothing, as of a machine that is away, changes nothing.
    pub async fn watch(&self, fleet: &dyn Fleet, accounts: &Value, now_ms: i64) {
        let mut known = self.known.lock().await;
        let before = known.clone();
        for row in accounts["accounts"].as_array().into_iter().flatten().filter(|r| r["signed_in"].is_boolean() && (r["platform"] == "cc" || r["platform"] == "cx")) {
            let key = format!("{}/{}", row["node"].as_str().unwrap_or_default(), row["platform"].as_str().unwrap_or_default());
            if row["signed_in"] == json!(true) {
                known.entry(key.clone()).or_default();
            }
            let Some(k) = known.get_mut(&key) else { continue };
            match (due(row, now_ms), k.asked.clone()) {
                (Some(reason), None) => match fleet.call("operations", "approval_request", json!({"type": "ask", "reason": reason}), APPROVER_NODE, TIMEOUT).await {
                    Ok(out) if out["request_id"].is_string() => k.asked = out["request_id"].as_str().map(str::to_string),
                    other => tracing::warn!("houston: Tony was not told that a sign-in ends ({key}): {other:?}"),
                },
                (None, Some(id)) => {
                    k.asked = None;
                    if let Err(e) = fleet.call("operations", "approval_cancel", json!({"request_id": id}), APPROVER_NODE, TIMEOUT).await {
                        tracing::info!("houston: the ask about {key} stays open: {e}");
                    }
                }
                _ => {}
            }
        }
        if *known != before {
            if let Err(e) = crate::util::save(&self.file, &*known) {
                tracing::warn!("houston: could not keep the sign-ins seen: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::tests::Fake;

    #[tokio::test]
    async fn tony_is_asked_once_two_weeks_before_a_sign_in_ends_and_the_ask_goes_when_he_renews() {
        const DAY: i64 = 24 * 3600 * 1000;
        // 17 January 2027, 09:55 in British Columbia.
        let ends = 1_800_204_900_000;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sign-ins-seen.json");
        let fake = Fake::new(&[("mizar", true)]);
        fake.say("alcor", "approval_request", json!({"ok": true, "request_id": "q1"}));
        fake.say("alcor", "approval_cancel", json!({"ok": true}));
        let row = |signed_in: Value, expires_at: Value| json!({"accounts": [
            {"node": "mizar", "platform": "cc", "signed_in": signed_in, "expires_at": expires_at},
            {"node": "deneb", "platform": "cc", "signed_in": false, "expires_at": null},
            {"node": "altair", "platform": "cx", "signed_in": true, "expires_at": null}]});
        let asked = || std::mem::take(&mut *fake.calls.lock().unwrap()).into_iter().map(|c| (c.2, c.3)).collect::<Vec<_>>();

        let watch = |accounts: Value, now: i64| {
            let (e, fake) = (Expiry::open(file.clone()), fake.clone());
            async move { e.watch(fake.as_ref(), &accounts, now).await }
        };
        watch(row(json!(true), json!(ends)), ends - 15 * DAY).await;
        assert!(asked().is_empty(), "neither too early nor for a machine nobody signed in on");
        for now in [ends - 13 * DAY, ends - 12 * DAY] {
            watch(row(json!(true), json!(ends)), now).await;
        }
        watch(row(Value::Null, Value::Null), ends - 11 * DAY).await;
        watch(row(json!(false), Value::Null), ends + DAY).await;
        let got = asked();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1["reason"], "Claude's sign-in on mizar ends on Sunday 17 January at 9:55. Run `claude auth login` there. Agents on it stop without it.");
        watch(row(json!(true), json!(ends + 60 * DAY)), ends + DAY).await;
        assert_eq!(asked(), [("approval_cancel".to_string(), json!({"request_id": "q1"}))]);
        watch(row(json!(false), Value::Null), ends + 2 * DAY).await;
        assert_eq!(asked()[0].1["reason"], "Claude's sign-in on mizar has ended. Run `claude auth login` there. Agents on it stop without it.");
    }
}
