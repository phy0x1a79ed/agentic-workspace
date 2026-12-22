//! Weekly subscription usage shared by every node signed in to the same provider.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
const FRESH: i64 = HOUR / 2;
const PAST_WEEKS: usize = 6;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct History(Vec<Limit>);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Limit {
    service: String,
    label: String,
    weeks: Vec<Week>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Week {
    reset: i64,
    samples: Vec<(i64, f64)>,
}

impl History {
    /// The allowance has no account ID. All nodes report the same cumulative counter per service and label.
    pub(crate) fn record(&mut self, rows: &[Value], now: i64) {
        self.0.retain(|l| l.weeks.last().is_some_and(|w| w.reset >= now - PAST_WEEKS as i64 * WEEK));
        for a in rows.iter().flat_map(|h| h["allowance"].as_array()).flatten() {
            let (Some(service), Some(at)) = (a["service"].as_str(), a["at_ms"].as_i64()) else { continue };
            if !a["error"].is_null() || !(now - FRESH..=now).contains(&at) {
                continue;
            }
            for window in a["windows"].as_array().into_iter().flatten() {
                let (Some(label), Some(reset), Some(used)) = (
                    window["label"].as_str(), window["resets_at_ms"].as_i64(), window["used_percent"].as_f64(),
                ) else { continue };
                let weekly = match service {
                    "claude" => label.starts_with("Current week"),
                    "chatgpt" => label.ends_with(" 7-day"),
                    _ => false,
                };
                if !weekly || !(0.0..=100.0).contains(&used) || reset <= now || reset > at + WEEK {
                    continue;
                }
                let limit = match self.0.iter_mut().find(|l| l.service == service && l.label == label) {
                    Some(limit) => limit,
                    None => {
                        self.0.push(Limit { service: service.into(), label: label.into(), weeks: vec![] });
                        self.0.last_mut().unwrap()
                    }
                };
                limit.add(reset, at, used);
            }
        }
    }

    /// Omit expired limits and stale readings so an outage cannot recommend more work.
    pub(crate) fn summary(&self, now: i64) -> Value {
        Value::Array(self.0.iter().filter_map(|l| l.summary(now)).collect())
    }
}

impl Week {
    // Match the same point in a past week. Never interpolate over a missing stretch or
    // assume a partially observed week ended at 100%.
    fn usage(&self, at: i64) -> Option<f64> {
        if at <= self.reset - WEEK && self.reset - WEEK - at <= FRESH {
            return Some(0.0);
        }
        let i = self.samples.partition_point(|&(t, _)| t <= at);
        let before = i.checked_sub(1).map(|n| self.samples[n]);
        let after = self.samples.get(i).copied();
        if let (Some((t, used)), Some((next, value))) = (before, after) {
            if next - t <= 2 * HOUR {
                return Some(used + (value - used) * (at - t) as f64 / (next - t) as f64);
            }
        }
        before.into_iter().chain(after).find(|(t, _)| (at - t).abs() <= FRESH).map(|(_, u)| u)
    }
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.len() < 2 {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    Some((values[n / 2] + values[(n - 1) / 2]) / 2.0)
}

impl Limit {
    fn add(&mut self, reset: i64, at: i64, used: f64) {
        if let Some(last) = self.weeks.last_mut() {
            let &(t, _) = last.samples.last().unwrap();
            if at <= t {
                return;
            }
            if (last.reset - reset).abs() <= FRESH {
                last.reset = reset;
                // Keep the first reading of the week and the latest in each hour. The roster is
                // rewritten for every session event, including those unrelated to usage.
                if last.samples.len() > 1 && at / HOUR == t / HOUR {
                    last.samples.pop();
                }
                last.samples.push((at, used));
                return;
            }
            if reset < last.reset || at < last.reset - FRESH {
                return;
            }
        }
        self.weeks.retain(|w| w.reset >= reset - PAST_WEEKS as i64 * WEEK - FRESH);
        if self.weeks.len() > PAST_WEEKS {
            self.weeks.remove(0);
        }
        self.weeks.push(Week { reset, samples: vec![(at, used)] });
    }

    fn summary(&self, now: i64) -> Option<Value> {
        let (current, past) = self.weeks.split_last()?;
        let &(at, used) = current.samples.last()?;
        if now >= current.reset || now - at > FRESH {
            return None;
        }
        let start = current.reset - WEEK;
        let left = current.reset - at;
        let horizon = left.min(DAY);
        let rate = |days: i64| -> Option<f64> {
            let since = at - days * DAY;
            let delta = if since >= start {
                used - current.usage(since)?
            } else {
                let prev = past.last().filter(|w| (w.reset - start).abs() <= FRESH)?;
                prev.usage(prev.reset)? - prev.usage(since)? + used
            };
            (delta >= 0.0).then(|| delta / days as f64)
        };
        let day = rate(1);
        let week = rate(7);
        let mut typical = vec![];
        let mut shares = vec![];
        for w in past {
            let then = w.reset - left;
            let Some(before) = w.usage(then) else { continue };
            typical.push(before);
            if let (Some(after), Some(end)) = (w.usage(then + horizon), w.usage(w.reset)) {
                if end > before && (before..=end).contains(&after) {
                    shares.push((after - before) / (end - before));
                }
            }
        }
        let typical = median(typical);
        // Weight by the fraction of remaining work done in this interval. A heavy
        // week counts just as much as a light one, even if neither hit its limit.
        let pattern = median(shares);
        let budget = (100.0 - used) * pattern.unwrap_or(horizon as f64 / left as f64);
        let (basis, pace) = if let Some(pace) = day {
            ("24h", Some(pace))
        } else if let Some(pace) = week {
            ("7d", Some(pace))
        } else {
            ("since_reset", (at - start >= HOUR).then(|| used * DAY as f64 / (at - start) as f64))
        };
        Some(json!({
            "service": self.service, "label": self.label, "at_ms": at, "resets_at_ms": current.reset,
            "used_percent": used, "rate_24h": day, "rate_7d": week,
            "typical_percent": typical, "difference_points": typical.map(|u| used - u),
            "adaptive": pattern.is_some(), "budget_points": budget, "budget_until_ms": at + horizon,
            "pace_basis": basis, "pace_points_per_day": pace,
            "projected_percent": pace.map(|p| used + p * left as f64 / DAY as f64),
            "pace_multiplier": pace.filter(|p| *p > 0.0).map(|p| budget * DAY as f64 / horizon as f64 / p),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit() -> Limit {
        Limit { service: "chatgpt".into(), label: "Codex 7-day".into(), weeks: vec![] }
    }

    #[test]
    fn rates_count_only_consumption_across_a_reset() {
        let mut l = limit();
        l.add(WEEK, 12 * HOUR, 5.0);
        l.add(WEEK, WEEK - 12 * HOUR, 65.0);
        l.add(WEEK, WEEK - 1, 75.0);
        let now = WEEK + 12 * HOUR;
        l.add(2 * WEEK + 60_000, now, 7.0);
        let q = l.summary(now).unwrap();
        assert_eq!(q["rate_24h"], 17.0);
        assert_eq!(q["rate_7d"], 11.0);
        assert!((q["projected_percent"].as_f64().unwrap() - 117.5).abs() < 0.02);
        assert_eq!(q["adaptive"], false);
        assert!(q["typical_percent"].is_null());
        assert!((q["budget_points"].as_f64().unwrap() - 93.0 / 6.5).abs() < 0.01);
        assert!(l.summary(now + FRESH + 1).is_none());
    }

    #[test]
    fn busier_days_get_a_larger_share_and_the_final_budget_stops_at_reset() {
        let mut l = limit();
        for (i, before) in [10.0, 20.0, 70.0].into_iter().enumerate() {
            let start = i as i64 * WEEK;
            l.add(start + WEEK, start + DAY, before);
            l.add(start + WEEK, start + 2 * DAY, before + 20.0);
            l.add(start + WEEK, start + WEEK - 1, 100.0);
        }
        let now = 3 * WEEK + DAY;
        l.add(4 * WEEK, now, 12.0);
        let q = l.summary(now).unwrap();
        assert_eq!(q["typical_percent"], 20.0);
        assert_eq!(q["difference_points"], -8.0);
        assert_eq!(q["adaptive"], true);
        assert_eq!(q["budget_points"], 22.0);
        assert_eq!(q["pace_multiplier"], 22.0 / 12.0);
        l.add(4 * WEEK, 4 * WEEK - HOUR, 95.0);
        let end = l.summary(4 * WEEK - HOUR).unwrap();
        assert_eq!(end["budget_points"], 5.0);
        assert_eq!(end["budget_until_ms"], 4 * WEEK);
        assert!(end["rate_24h"].is_null(), "no measurement a day ago");
        assert!(l.summary(4 * WEEK).is_none());
    }
}
