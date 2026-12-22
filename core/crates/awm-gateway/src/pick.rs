//! The node's pick: the tools every MCP session lists beside `gateway`, `tools` and `basic`, chosen
//! daily from what this node's agents call (DECISIONS § surface-model/threshold).
//!
//! A tool's day score saturates at [`BOUND`], so one burst cannot rank it, and each day's score
//! halves every [`HALF_LIFE_DAYS`]. A picked tool stays until it ranks below [`KEEP_RANK`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use awm_proto::{native, Surface, UsageEvent};
use chrono::{DateTime, Local, NaiveDate};
use serde::{Deserialize, Serialize};

pub const SIZE: usize = 10;
pub const KEEP_RANK: usize = 12;
pub const LOG_DAYS: i64 = 31;
/// Houston's tool for agents. Every session lists it, and it takes no place in the pick.
pub const BASIC: &str = "basic";
const BOUND: f64 = 150.0;
const HALF_LIFE_DAYS: f64 = 7.0;
pub const FILE: &str = "pick.json";
/// The local hour the pick turns over at, while the node's agents are least likely to be at work.
const TURNOVER_HOUR: u32 = 3;

/// The stored pick, which survives a gateway restart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    /// The pick day it was made for: see [`pick_day`].
    pub day: String,
    pub tools: Vec<String>,
    /// The first day the log marks each session's call. A day before it has no marks, so its
    /// MCP calls count as agent calls.
    pub marked_since: Option<NaiveDate>,
}

impl Pick {
    pub fn path(state: &Path) -> PathBuf {
        state.join(FILE)
    }

    pub fn load(state: &Path) -> Option<Pick> {
        serde_json::from_str(&std::fs::read_to_string(Self::path(state)).ok()?).ok()
    }

    pub fn save(&self, state: &Path) -> std::io::Result<()> {
        let path = Self::path(state);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }
}

/// The pick day `now` falls in. A pick day runs from one local 03:00 to the next.
pub fn pick_day(now: DateTime<Local>) -> NaiveDate {
    (now - chrono::Duration::hours(TURNOVER_HOUR.into())).date_naive()
}

/// When the pick day after `now`'s starts.
pub fn next_turnover(now: DateTime<Local>) -> Option<DateTime<Local>> {
    pick_day(now).succ_opt()?.and_hms_opt(TURNOVER_HOUR, 0, 5)?.and_local_timezone(Local).earliest()
}

/// Today's ranking and pick from the usage log, the stored pick and the tools this node has. It
/// stores nothing: the gateway saves the pick, and `awm pick` only prints it.
pub fn today(state: &Path, candidates: &BTreeSet<String>) -> (Vec<(String, f64)>, Pick) {
    let today = chrono::Utc::now().date_naive();
    let stored = Pick::load(state);
    // A gateway's first pick marks sessions from tomorrow: today's log holds lines it did not write.
    let marked_since = stored.as_ref().and_then(|p| p.marked_since).or_else(|| today.succ_opt());
    let events = crate::usage::UsageStore::new(state.join("usage")).events(LOG_DAYS);
    let ranked = rank(&scores(&events, today, marked_since), candidates);
    let tools = choose(&ranked, &stored.map(|p| p.tools).unwrap_or_default());
    (ranked, Pick { day: pick_day(Local::now()).to_string(), tools, marked_since })
}

pub fn day_score(calls: u64) -> f64 {
    BOUND * (1.0 - (-(calls as f64) / BOUND).exp())
}

pub fn weight(age_days: i64) -> f64 {
    0.5f64.powf(age_days as f64 / HALF_LIFE_DAYS)
}

/// Whether a logged call is an agent's: an MCP or CLI call a session made. A day before
/// `marked_since` carries no session marks, so an MCP call then counts as a session's.
fn agent_call(day: NaiveDate, ev: &UsageEvent, marked_since: Option<NaiveDate>) -> bool {
    let agent_surface = matches!(ev.surface, Surface::Mcp | Surface::Cli);
    let unmarked_day = marked_since.is_none_or(|m| day < m);
    agent_surface && (ev.session.is_some() || (unmarked_day && ev.surface == Surface::Mcp))
}

/// Each tool's score on `today` from the logged events.
pub fn scores(events: &[(NaiveDate, UsageEvent)], today: NaiveDate, marked_since: Option<NaiveDate>) -> BTreeMap<String, f64> {
    let mut calls: BTreeMap<(&str, NaiveDate), u64> = BTreeMap::new();
    for (day, ev) in events {
        let Some(tool) = ev.tool.as_deref() else { continue };
        if [native::GATEWAY, native::TOOLS, BASIC].contains(&tool) || !agent_call(*day, ev, marked_since) {
            continue;
        }
        *calls.entry((tool, *day)).or_default() += ev.n.unwrap_or(1);
    }
    let mut out: BTreeMap<String, f64> = BTreeMap::new();
    for ((tool, day), n) in calls {
        let age = (today - day).num_days();
        if (0..LOG_DAYS).contains(&age) {
            *out.entry(tool.to_string()).or_default() += day_score(n) * weight(age);
        }
    }
    out
}

/// The scored tools among `candidates`, best first; equal scores rank by name.
pub fn rank(scores: &BTreeMap<String, f64>, candidates: &BTreeSet<String>) -> Vec<(String, f64)> {
    let mut ranked: Vec<(String, f64)> =
        scores.iter().filter(|(t, s)| **s > 0.0 && candidates.contains(*t)).map(|(t, s)| (t.clone(), *s)).collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked
}

/// The pick from a ranking: each previous pick still ranked [`KEEP_RANK`] or better stays, and
/// the best of the rest fill the list up to [`SIZE`]. Fewer than [`SIZE`] when fewer are used.
pub fn choose(ranked: &[(String, f64)], previous: &[String]) -> Vec<String> {
    let mut pick: Vec<String> =
        ranked.iter().take(KEEP_RANK).filter(|(t, _)| previous.contains(t)).map(|(t, _)| t.clone()).collect();
    for (t, _) in ranked {
        if pick.len() >= SIZE {
            break;
        }
        if !pick.contains(t) {
            pick.push(t.clone());
        }
    }
    pick.sort();
    pick
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn ev(tool: &str, surface: Surface, n: u64, session: bool) -> UsageEvent {
        UsageEvent {
            tool: Some(tool.into()),
            verb: Some("v".into()),
            n: Some(n),
            session: session.then(|| "cc1".into()),
            ..UsageEvent::new(tool, surface)
        }
    }

    #[test]
    fn the_pick_turns_over_at_local_three() {
        use chrono::TimeZone;
        let at = |h| Local.with_ymd_and_hms(2026, 12, 12, h, 0, 0).unwrap();
        assert_eq!(pick_day(at(2)), day("2026-12-11"), "before 03:00 is still the night before");
        assert_eq!(pick_day(at(4)), day("2026-12-12"));
        assert_eq!(next_turnover(at(2)), Some(Local.with_ymd_and_hms(2026, 12, 12, 3, 0, 5).unwrap()));
        assert_eq!(next_turnover(at(4)), Some(Local.with_ymd_and_hms(2026, 12, 13, 3, 0, 5).unwrap()));
    }

    #[test]
    fn a_day_saturates_and_halves_each_week() {
        assert!(day_score(1000) < BOUND && day_score(1000) > 149.0);
        assert!((weight(7) - 0.5).abs() < 1e-9);
        let today = day("2026-12-20");
        let marked = Some(day("2026-01-01"));
        let s = scores(&[(day("2026-12-20"), ev("a", Surface::Mcp, 10, true)), (day("2026-12-13"), ev("b", Surface::Mcp, 10, true))], today, marked);
        assert!((s["b"] / s["a"] - 0.5).abs() < 1e-9, "{s:?}");
        let old = scores(&[(day("2026-11-19"), ev("a", Surface::Mcp, 10, true))], today, marked);
        assert!(old.is_empty(), "a day past the 31-day log counts: {old:?}");
    }

    #[test]
    fn only_a_sessions_calls_count() {
        let (today, marked) = (day("2026-12-20"), Some(day("2026-12-15")));
        let rows = [
            (day("2026-12-20"), ev("cli-script", Surface::Cli, 50, false)),
            (day("2026-12-20"), ev("cli-agent", Surface::Cli, 50, true)),
            (day("2026-12-20"), ev("plugin", Surface::Plugin, 50, true)),
            (day("2026-12-20"), ev("mcp-unmarked", Surface::Mcp, 50, false)),
            (day("2026-12-10"), ev("mcp-before-marks", Surface::Mcp, 50, false)),
            (day("2026-12-10"), ev("cli-before-marks", Surface::Cli, 50, false)),
            (day("2026-12-20"), ev("gateway", Surface::Mcp, 50, true)),
            (day("2026-12-20"), ev("basic", Surface::Mcp, 50, true)),
        ];
        let s = scores(&rows, today, marked);
        assert_eq!(s.keys().collect::<Vec<_>>(), ["cli-agent", "mcp-before-marks"]);
    }

    #[test]
    fn a_pick_leaves_only_below_twelfth() {
        let ranked: Vec<(String, f64)> = (0..14).map(|i| (format!("t{i:02}"), 100.0 - i as f64)).collect();
        let candidates: BTreeSet<String> = ranked.iter().map(|(t, _)| t.clone()).collect();
        assert_eq!(rank(&ranked.iter().cloned().collect(), &candidates), ranked);
        let first = choose(&ranked, &[]);
        assert_eq!(first, (0..10).map(|i| format!("t{i:02}")).collect::<Vec<_>>());
        // t11 ranks 12th and stays, t12 ranks 13th and leaves, and t08 fills the slot.
        let previous: Vec<String> = ["t00", "t01", "t02", "t03", "t04", "t05", "t06", "t07", "t11", "t12"].map(String::from).to_vec();
        let next = choose(&ranked, &previous);
        assert!(next.contains(&"t11".to_string()) && !next.contains(&"t12".to_string()) && next.contains(&"t08".to_string()), "{next:?}");
        assert_eq!(next.len(), SIZE);
        assert_eq!(choose(&ranked[..3], &[]).len(), 3, "fewer used tools list fewer");
    }

    #[test]
    fn a_tool_not_on_this_node_is_not_ranked() {
        let scores: BTreeMap<String, f64> = [("gone".to_string(), 50.0), ("here".to_string(), 1.0), ("idle".to_string(), 0.0)].into();
        let candidates: BTreeSet<String> = ["here", "idle"].map(String::from).into();
        assert_eq!(rank(&scores, &candidates), [("here".to_string(), 1.0)]);
    }
}
