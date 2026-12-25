//! Tony's warning before a machine's Claude or Codex sign-in ends. Houston raises it, because a
//! sign-in that ends stops the agents that could have told him.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::events::{APPROVER_NODE, CALL_TIMEOUT};
use crate::fleet::Fleet;

const AHEAD_MS: i64 = 14 * 24 * 3600 * 1000;

/// The last warning about each sign-in seen, by `<node>/<platform>`, in a file that outlives a
/// restart. A machine nobody signed in on has no entry.
pub struct Expiry {
    file: PathBuf,
    warned: tokio::sync::Mutex<BTreeMap<String, Option<String>>>,
}

/// The stage a sign-in is at and what Tony reads about it, or None while it is good.
fn due(row: &Value, now_ms: i64) -> Option<(&'static str, String)> {
    let (node, claude) = (row["node"].as_str().unwrap_or_default(), row["platform"] == "cc");
    let (who, fix) = if claude { ("Claude", "Ask the secretary for the link that renews it.") } else { ("Codex", "Run `codex login` there.") };
    let fix = format!("{fix} Agents on it stop without it.");
    if row["signed_in"] == json!(false) {
        return Some(("ended", format!("{who}'s sign-in on {node} has ended. {fix}")));
    }
    let ends = row["expires_at"].as_i64().filter(|t| t - now_ms <= AHEAD_MS)?;
    let local = chrono::DateTime::from_timestamp_millis(ends)?.with_timezone(&chrono::FixedOffset::west_opt(7 * 3600)?);
    Some(("soon", format!("{who}'s sign-in on {node} ends on {}. {fix}", local.format("%A %-d %B at %-H:%M"))))
}

impl Expiry {
    pub fn open(file: PathBuf) -> Expiry {
        let warned = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Expiry { file, warned: tokio::sync::Mutex::new(warned) }
    }

    /// Tell Tony once when a sign-in ends soon, and once when it has ended. A row that says
    /// nothing, as of a machine that is away, changes nothing.
    pub async fn watch(&self, fleet: &dyn Fleet, accounts: &Value, now_ms: i64) {
        let mut warned = self.warned.lock().await;
        let before = warned.clone();
        for row in accounts["accounts"].as_array().into_iter().flatten().filter(|r| r["signed_in"].is_boolean() && (r["platform"] == "cc" || r["platform"] == "cx")) {
            let key = format!("{}/{}", row["node"].as_str().unwrap_or_default(), row["platform"].as_str().unwrap_or_default());
            if row["signed_in"] == json!(true) {
                warned.entry(key.clone()).or_default();
            }
            let Some(last) = warned.get_mut(&key) else { continue };
            match due(row, now_ms) {
                None => *last = None,
                Some((stage, _)) if last.as_deref() == Some(stage) => {}
                Some((stage, reason)) => match fleet.call("operations", "approval_request", json!({"type": "ask", "reason": reason}), APPROVER_NODE, CALL_TIMEOUT).await {
                    Ok(out) if out["request_id"].is_string() => *last = Some(stage.into()),
                    other => tracing::warn!("houston: Tony was not told that a sign-in ends ({key}): {other:?}"),
                },
            }
        }
        if *warned != before {
            if let Err(e) = crate::util::save(&self.file, &*warned) {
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
    async fn tony_is_told_once_two_weeks_before_a_sign_in_ends_and_once_when_it_has() {
        const DAY: i64 = 24 * 3600 * 1000;
        // 17 January 2027, 09:55 in British Columbia.
        let ends = 1_800_204_900_000;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sign-ins-seen.json");
        let fake = Fake::new(&[("mizar", true)]);
        fake.say("alcor", "approval_request", json!({"ok": true, "request_id": "q1"}));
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
        let got = asked();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1["reason"], "Claude's sign-in on mizar ends on Sunday 17 January at 9:55. Ask the secretary for the link that renews it. Agents on it stop without it.");
        for now in [ends + DAY, ends + 2 * DAY] {
            watch(row(json!(false), Value::Null), now).await;
        }
        let got = asked();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1["reason"], "Claude's sign-in on mizar has ended. Ask the secretary for the link that renews it. Agents on it stop without it.");
        watch(row(json!(true), json!(ends + 60 * DAY)), ends + 3 * DAY).await;
        assert!(asked().is_empty(), "a renewed sign-in says nothing");
        watch(row(json!(true), json!(ends + 60 * DAY)), ends + 50 * DAY).await;
        assert_eq!(asked().len(), 1, "and its own end is warned about anew");
    }
}
