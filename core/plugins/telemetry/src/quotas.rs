//! Weekly subscription usage shared by every node signed in to the same provider.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
const FRESH: i64 = HOUR / 2;
const PAST_WEEKS: usize = 6;
/// A week that will end below this leaves enough unused to say so.
const UNDER: f64 = 90.0;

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
    values.sort_by(f64::total_cmp);
    let n = values.len();
    Some((values.get(n / 2)? + values[n.div_ceil(2) - 1]) / 2.0)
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

    /// The points used in the `span` that ends at `at` in the week `i`, counted across its start.
    fn spent(&self, i: usize, at: i64, span: i64) -> Option<f64> {
        let week = &self.weeks[i];
        let (since, start) = (at - span, week.reset - WEEK);
        let before = if since >= start {
            week.usage(since)?
        } else {
            let prev = self.weeks[..i].last().filter(|w| (w.reset - start).abs() <= FRESH)?;
            prev.usage(since)? - prev.usage(prev.reset)?
        };
        Some(week.usage(at)? - before).filter(|d| *d >= 0.0)
    }

    /// Tony's rule: the last 24 hours against the same 24 hours of past weeks says how busy this
    /// week is, and the usual rest of the week is scaled by that.
    fn summary(&self, now: i64) -> Option<Value> {
        let (current, past) = self.weeks.split_last()?;
        let &(at, used) = current.samples.last()?;
        if now >= current.reset || now - at > FRESH {
            return None;
        }
        let left = current.reset - at;
        let day = self.spent(past.len(), at, DAY);
        let (mut typical, mut days, mut rests) = (vec![], vec![], vec![]);
        for (i, w) in past.iter().enumerate() {
            let then = w.reset - left;
            let Some(before) = w.usage(then) else { continue };
            typical.push(before);
            if let (Some(day), Some(end)) = (self.spent(i, then, DAY), w.usage(w.reset).filter(|end| *end >= before)) {
                days.push(day);
                rests.push(end - before);
            }
        }
        // A usual day of nothing gives no ratio, unless today is one too.
        let ratio = day.zip(median(days)).and_then(|(day, usual)| if usual > 0.0 { Some(day / usual) } else { (day == 0.0).then_some(1.0) });
        let since_reset = at - (current.reset - WEEK);
        let rest = match ratio {
            Some(r) => median(rests).map(|rest| rest * r),
            None => day.or_else(|| (since_reset >= HOUR).then(|| used * DAY as f64 / since_reset as f64)).map(|pace| pace * left as f64 / DAY as f64),
        };
        let projected = rest.map(|rest| used + rest);
        Some(json!({
            "service": self.service, "label": self.label, "at_ms": at, "resets_at_ms": current.reset,
            "used_percent": used, "rate_24h": day, "rate_7d": self.spent(past.len(), at, WEEK).map(|d| d / 7.0),
            "typical_percent": median(typical), "projected_percent": projected, "ratio": ratio,
            "basis": if ratio.is_some() { "weeks" } else { "pace" },
            "advice": match projected {
                Some(p) if p > 100.0 => "slower",
                Some(p) if p < UNDER => "faster",
                _ => "steady",
            },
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
    fn rates_count_only_consumption_across_a_reset_and_a_short_history_goes_on_at_its_pace() {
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
        assert_eq!((q["basis"].as_str(), q["ratio"].is_null(), q["advice"].as_str()), (Some("pace"), true, Some("slower")), "the past week has no day before this point");
        assert!(l.summary(now + FRESH + 1).is_none());

        let mut new = limit();
        new.add(WEEK, 2 * DAY, 10.0);
        let q = new.summary(2 * DAY).unwrap();
        assert!(q["rate_24h"].is_null(), "no measurement a day ago");
        assert_eq!((q["projected_percent"].as_f64(), q["advice"].as_str()), (Some(35.0), Some("faster")), "the pace since the reset");
        assert!(new.summary(WEEK).is_none());
    }

    #[test]
    fn a_quiet_day_that_is_always_quiet_does_not_read_as_a_slow_week() {
        let mut l = limit();
        // Three weeks that rest on their third day: 20, 20, 2, then 50 more by the end.
        for i in 0..3 {
            let start = i * WEEK;
            for (day, used) in [(1, 20.0), (2, 40.0), (3, 42.0)] {
                l.add(start + WEEK, start + day * DAY, used);
            }
            l.add(start + WEEK, start + WEEK - 1, 92.0);
        }
        let start = 3 * WEEK;
        l.add(4 * WEEK, start + 2 * DAY, 44.0);
        let now = start + 3 * DAY;
        l.add(4 * WEEK, now, 46.0);
        let q = l.summary(now).unwrap();
        assert_eq!((q["ratio"].as_f64(), q["basis"].as_str()), (Some(1.0), Some("weeks")));
        assert_eq!((q["projected_percent"].as_f64(), q["advice"].as_str()), (Some(96.0), Some("steady")));
        assert_eq!(q["typical_percent"], 42.0);
        l.add(4 * WEEK, now + 1, 47.0);
        let busier = l.summary(now + 1).unwrap();
        assert!((busier["ratio"].as_f64().unwrap() - 1.5).abs() < 0.01 && (busier["projected_percent"].as_f64().unwrap() - 122.0).abs() < 0.1, "{busier}");
        assert_eq!(busier["advice"], "slower");
    }
}
