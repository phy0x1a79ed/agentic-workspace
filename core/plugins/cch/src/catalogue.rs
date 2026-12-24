//! Claude Code's `models` and `allowance` answers. Claude Code has no command that lists its
//! models, so the aliases stand here. It prints its own usage for `/usage`, at no cost.

use std::path::PathBuf;
use std::time::Duration;

use awm_harness::contract::catalogue::{Allowance, Model, Window};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use regex::Regex;
use serde_json::Value;

use crate::lifecycle::{EFFORTS, OVER_CEILING};
use crate::paths::Paths;

/// The alias and its label. Each takes every effort level, and only Tony may start one above high. Fable runs only when a person names it.
const MODELS: [(&str, &str); 4] = [("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku"), ("fable", "Fable")];
const NAMED_ONLY: &str = "fable";
const USAGE_TIMEOUT: Duration = Duration::from_secs(25);
/// Each read starts a `claude` process, so one answer serves this long.
const USAGE_TTL_MS: i64 = 5 * 60 * 1000;

pub fn models() -> Vec<Model> {
    let row = |(id, label): (&str, &str)| Model {
        id: id.into(),
        label: label.into(),
        efforts: EFFORTS.iter().chain(&OVER_CEILING).map(|e| e.to_string()).collect(),
        default_effort: Some("medium".into()),
        available: true,
        reason: None,
        named_only: id == NAMED_ONLY,
    };
    MODELS.map(row).to_vec()
}

fn at(day: NaiveDate, time: NaiveTime) -> Option<i64> {
    Local.from_local_datetime(&NaiveDateTime::new(day, time)).earliest().map(|t| t.timestamp_millis())
}

/// `Dec 19, 3pm` or `4:59pm`, in this node's time zone, as the next such moment after `now_ms`.
fn resets(text: &str, now_ms: i64) -> Option<i64> {
    let (day, clock) = match text.rsplit_once(", ") {
        Some((day, clock)) => (Some(day), clock),
        None => (None, text),
    };
    let half = clock.get(clock.len().checked_sub(2)?..)?;
    let clock = clock[..clock.len() - 2].trim();
    let clock = if clock.contains(':') { clock.to_string() } else { format!("{clock}:00") };
    let time = NaiveTime::parse_from_str(&format!("{clock} {half}"), "%I:%M %p").ok()?;
    let today = Local.timestamp_millis_opt(now_ms).single()?.date_naive();
    match day {
        Some(day) => [today.year(), today.year() + 1]
            .into_iter()
            .filter_map(|y| NaiveDate::parse_from_str(&format!("{day} {y}"), "%b %d %Y").ok())
            .filter_map(|d| at(d, time))
            .find(|t| *t >= now_ms),
        None => [today, today.succ_opt()?].into_iter().filter_map(|d| at(d, time)).find(|t| *t >= now_ms),
    }
}

/// The windows in what `/usage` prints, one per `<label>: <n>% used … resets <when>` line.
fn windows(text: &str, now_ms: i64) -> Vec<Window> {
    let line = Regex::new(r"(?m)^\s*([^:\n]+): (\d+(?:\.\d+)?)% used(?:.*?resets ([^(\n]+))?").expect("a fixed pattern compiles");
    line.captures_iter(text)
        .filter_map(|c| {
            Some(Window {
                label: c[1].trim().to_string(),
                used_percent: c[2].parse().ok()?,
                resets_at_ms: c.get(3).and_then(|r| resets(r.as_str().trim(), now_ms)),
            })
        })
        .collect()
}

async fn usage(claude: PathBuf, cwd: PathBuf) -> Result<String, String> {
    let mut run = tokio::process::Command::new(&claude);
    run.args(["-p", "/usage", "--output-format", "json", "--no-session-persistence", "--strict-mcp-config"])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(USAGE_TIMEOUT, run.output())
        .await
        .map_err(|_| "Claude Code did not answer /usage in time".to_string())?
        .map_err(|e| format!("{}: {e}", claude.display()))?;
    let answer: Value = serde_json::from_slice(&out.stdout).map_err(|_| format!("Claude Code answered /usage with no JSON ({})", out.status))?;
    answer["result"].as_str().map(str::to_string).ok_or_else(|| "Claude Code's /usage answer has no text".into())
}

#[derive(Default)]
pub struct Usage(tokio::sync::Mutex<Option<Allowance>>);

impl Usage {
    /// What is left of the Claude plan. A failed read is not kept, so the next call tries again.
    pub async fn read(&self, paths: &Paths) -> Allowance {
        let mut held = self.0.lock().await;
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Some(a) = held.as_ref().filter(|a| now_ms - a.at_ms < USAGE_TTL_MS) {
            return a.clone();
        }
        let mut out = Allowance { service: "claude".into(), label: "Claude".into(), at_ms: now_ms, ..Allowance::default() };
        match usage(paths.claude_bin.clone(), paths.home.root.clone()).await {
            Ok(text) => {
                out.windows = windows(&text, now_ms);
                if out.windows.is_empty() {
                    out.error = Some("Claude Code's /usage printed no limit".into());
                }
            }
            Err(why) => out.error = Some(why),
        }
        *held = out.error.is_none().then(|| out.clone());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usage_text_gives_each_limit_and_its_reset() {
        let now = at(NaiveDate::from_ymd_opt(2026, 12, 17).unwrap(), NaiveTime::from_hms_opt(3, 0, 0).unwrap()).unwrap();
        let text = "You are currently using your subscription to power your Claude Code usage\n\n\
                    Current session: 12% used · resets 4:59am (America/Vancouver)\n\
                    Current week (all models): 53% used · day 5 of 7 · resets Dec 19, 3pm (America/Vancouver)\n\
                    Current week (Fable): 9% used\n\nLast 24h · 1880 requests · 10 sessions\n  61%  Start fresh";
        let got = windows(text, now);
        let hours = |w: &Window| w.resets_at_ms.map(|t| (t - now) as f64 / 3.6e6);
        assert_eq!(got.iter().map(|w| (w.label.as_str(), w.used_percent)).collect::<Vec<_>>(),
                   [("Current session", 12.0), ("Current week (all models)", 53.0), ("Current week (Fable)", 9.0)]);
        assert_eq!((hours(&got[1]), hours(&got[2])), (Some(60.0), None));
        assert!((hours(&got[0]).unwrap() - 1.983).abs() < 0.01);
    }
}
