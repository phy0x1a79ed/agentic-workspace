//! Codex's `models` and `allowance` answers, from `model/list`, `account/read` and
//! `account/rateLimits/read`.

use awm_harness::contract::catalogue::{Allowance, Model, Window};
use serde_json::Value;

pub const SIGNED_OUT: &str = "Codex is not signed in on this node: run `codex login --device-auth` there";

/// The models a session can start on. A model the account may not use never appears in
/// `model/list`, but with no account Codex lists its built-in models, and none of them can run.
pub fn models(list: &Value, account: &Value) -> Vec<Model> {
    let signed_out = account["account"].is_null() && account["requiresOpenaiAuth"] == true;
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    list["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["hidden"] != true)
        .filter_map(|m| {
            let id = text(m, "id")?;
            Some(Model {
                label: text(m, "displayName").unwrap_or_else(|| id.clone()),
                efforts: m["supportedReasoningEfforts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| text(e, "reasoningEffort"))
                    .collect(),
                default_effort: text(m, "defaultReasoningEffort"),
                available: !signed_out,
                reason: signed_out.then(|| SIGNED_OUT.to_string()),
                named_only: false,
                id,
            })
        })
        .collect()
}

/// `300` as `5-hour`, `10080` as `7-day`.
fn span(mins: i64) -> String {
    match mins {
        m if m % 1440 == 0 => format!("{}-day", m / 1440),
        m if m % 60 == 0 => format!("{}-hour", m / 60),
        m => format!("{m}-minute"),
    }
}

/// What is left of the ChatGPT plan, one window per limit `account/rateLimits/read` reports, or the
/// reason there are none.
pub fn allowance(read: Result<Value, String>, now_ms: i64) -> Allowance {
    let mut out = Allowance { service: "chatgpt".into(), label: "ChatGPT".into(), at_ms: now_ms, ..Allowance::default() };
    let read = match read {
        Ok(read) => read,
        Err(why) => return Allowance { error: Some(why), ..out },
    };
    let by_id = read["rateLimitsByLimitId"].as_object().filter(|m| !m.is_empty());
    let limits: Vec<(&str, &Value)> = match by_id {
        Some(m) => m.iter().map(|(k, v)| (k.as_str(), v)).collect(),
        None => vec![("codex", &read["rateLimits"])],
    };
    for (id, limit) in limits {
        let name = limit["limitName"].as_str().unwrap_or(id);
        for slot in ["primary", "secondary"] {
            let w = &limit[slot];
            let (Some(used), Some(mins)) = (w["usedPercent"].as_f64(), w["windowDurationMins"].as_i64()) else { continue };
            let label = if id == "codex" { format!("Codex {}", span(mins)) } else { format!("{name} {}", span(mins)) };
            out.windows.push(Window { label, used_percent: used, resets_at_ms: w["resetsAt"].as_i64().map(|s| s * 1000) });
        }
    }
    if out.windows.is_empty() {
        out.error = Some("Codex reported no usage limit for this account".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CATALOGUE: &str = include_str!("../../../../docs/cxh/probes/codex/s0-catalogue.jsonl");

    fn result(id: u64) -> Value {
        CATALOGUE
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|d| d["dir"] == "<" && d["msg"]["id"] == id)
            .map(|d| d["msg"]["result"].clone())
            .unwrap()
    }

    #[test]
    fn the_free_plan_offers_two_luna_models_and_one_thirty_day_window() {
        let signed_in = json!({"account": {"type": "chatgpt", "planType": "free"}, "requiresOpenaiAuth": true});
        let got = models(&result(2), &signed_in);
        assert_eq!(got.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["gpt-6-luna", "gpt-5.6-luna"]);
        assert_eq!(got[0].efforts, ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(got[0].default_effort.as_deref(), Some("medium"));
        assert!(got.iter().all(|m| m.available && !m.named_only));
        let out = models(&result(2), &json!({"account": null, "requiresOpenaiAuth": true}));
        assert!(out.iter().all(|m| !m.available && m.reason.as_deref() == Some(SIGNED_OUT)));
        let a = allowance(Ok(result(3)), 5);
        assert_eq!((a.service.as_str(), a.windows.len(), a.error), ("chatgpt", 1, None));
        assert_eq!((a.windows[0].label.as_str(), a.windows[0].resets_at_ms), ("Codex 30-day", Some(1800092987000)));
        assert!(allowance(Ok(json!({})), 5).error.is_some(), "no figure says why");
        assert_eq!(allowance(Err("not signed in".into()), 5).error.as_deref(), Some("not signed in"));
    }
}
