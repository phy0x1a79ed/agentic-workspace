//! Usage per plugin (R132): one JSONL file per day under `<state>/usage/`, tallied on read.
//!
//! Identical successful repeats of a call collapse: the first call of a kind, every failure and
//! the first success after a failure write a line at once. Later repeats are counted in memory
//! and carried as `n` on the kind's next line, at most an hour later, or on `flush`. An event that
//! arrives with `n`, an SDK's count of its own calls, stands for that many.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use awm_proto::{Surface, UsageEvent};
use chrono::{DateTime, Utc};
use serde::Serialize;

pub const WINDOW_DAYS: i64 = 60;
const CARRY: chrono::Duration = chrono::Duration::hours(1);

type Kind = (String, Surface, Option<String>, Option<String>, Option<String>, Option<String>);

/// One kind's state since its last written line.
struct Run {
    written: DateTime<Utc>,
    pending: u64,
    last: UsageEvent,
}

impl Run {
    fn take_pending(&mut self) -> Option<UsageEvent> {
        let n = std::mem::take(&mut self.pending);
        (n > 0).then(|| UsageEvent { n: Some(n), ..self.last.clone() })
    }
}

pub struct UsageStore {
    dir: PathBuf,
    runs: Mutex<HashMap<Kind, Run>>,
}

#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct Tally {
    pub days: i64,
    /// plugin → surface → count.
    pub plugins: BTreeMap<String, BTreeMap<Surface, u64>>,
    /// plugin → `tool verb` or page/job name → count.
    pub detail: BTreeMap<String, BTreeMap<String, u64>>,
    /// calling plugin → `tool verb` → count, for the calls one plugin made to another.
    pub calls: BTreeMap<String, BTreeMap<String, u64>>,
}

impl UsageStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, runs: Mutex::new(HashMap::new()) }
    }

    /// Count `event`, writing a line when it is news. Returns the event with `v` and `ts` filled.
    pub fn record(&self, event: UsageEvent) -> UsageEvent {
        let event = event.stamped();
        let at = DateTime::parse_from_rfc3339(&event.ts).map(|t| t.with_timezone(&Utc)).unwrap_or_else(|_| Utc::now());
        let failed = event.ok == Some(false);
        let weight = event.n.unwrap_or(1).max(1);
        let kind = (event.plugin.clone(), event.surface, event.tool.clone(), event.verb.clone(), event.name.clone(), event.session.clone());
        let mut runs = self.runs.lock().unwrap_or_else(|p| p.into_inner());
        let mut n = (weight > 1).then_some(weight);
        if let Some(run) = runs.get_mut(&kind) {
            if !failed && run.last.ok != Some(false) && at - run.written < CARRY {
                run.pending += weight;
                run.last = event.clone();
                return event;
            }
            if failed {
                if let Some(line) = run.take_pending() {
                    self.append(&line);
                }
            } else if run.pending > 0 {
                n = Some(run.pending + weight);
            }
        }
        self.append(&UsageEvent { n, ..event.clone() });
        runs.insert(kind, Run { written: at, pending: 0, last: event.clone() });
        event
    }

    /// Write one line for every kind with counted repeats. Call on a graceful stop.
    pub fn flush(&self) {
        let mut runs = self.runs.lock().unwrap_or_else(|p| p.into_inner());
        for line in runs.values_mut().filter_map(Run::take_pending) {
            self.append(&line);
        }
    }

    fn append(&self, event: &UsageEvent) {
        let path = self.dir.join(format!("{}.jsonl", event.day()));
        let result = serde_json::to_string(event).map_err(std::io::Error::other).and_then(|line| {
            std::fs::create_dir_all(&self.dir)?;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
            writeln!(f, "{line}")
        });
        if let Err(e) = result {
            tracing::warn!("usage event not written to {}: {e}", path.display());
        }
    }

    /// Count the last `days` days of events. Files past the 60-day window are deleted.
    pub fn tally(&self, days: i64) -> Tally {
        let mut tally = Tally { days, ..Tally::default() };
        let expired = chrono::Utc::now().date_naive() - chrono::Duration::days(WINDOW_DAYS);
        for (day, path) in self.day_files() {
            if day < expired {
                let _ = std::fs::remove_file(&path);
            }
        }
        for (_, ev) in self.events(days) {
            let n = ev.n.unwrap_or(1);
            *tally.plugins.entry(ev.plugin.clone()).or_default().entry(ev.surface).or_default() += n;
            let key = match (&ev.tool, &ev.verb, &ev.name) {
                (Some(t), Some(v), _) => format!("{} {t} {v}", ev.surface.as_str()),
                (_, _, Some(n)) => format!("{} {n}", ev.surface.as_str()),
                _ => ev.surface.as_str().to_string(),
            };
            if let (Surface::Plugin, Some(caller), Some(t), Some(v)) = (ev.surface, &ev.name, &ev.tool, &ev.verb) {
                *tally.calls.entry(caller.clone()).or_default().entry(format!("{t} {v}")).or_default() += n;
            }
            *tally.detail.entry(ev.plugin).or_default().entry(key).or_default() += n;
        }
        tally
    }

    /// Every event of the last `days` days, today included, with its day. It changes nothing.
    pub fn events(&self, days: i64) -> Vec<(chrono::NaiveDate, UsageEvent)> {
        let first = chrono::Utc::now().date_naive() - chrono::Duration::days(days.clamp(1, WINDOW_DAYS) - 1);
        let mut out = Vec::new();
        for (day, path) in self.day_files().into_iter().filter(|(d, _)| *d >= first) {
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            out.extend(text.lines().filter_map(|l| serde_json::from_str::<UsageEvent>(l).ok()).map(|ev| (day, ev)));
        }
        out
    }

    fn day_files(&self) -> Vec<(chrono::NaiveDate, PathBuf)> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return vec![] };
        entries
            .flatten()
            .map(|e| e.path())
            .filter_map(|path| {
                let day = path.file_name()?.to_str()?.strip_suffix(".jsonl")?;
                Some((chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?, path))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(min: i64, ok: bool) -> UsageEvent {
        let ts = Utc::now() - chrono::Duration::minutes(200 - min);
        UsageEvent {
            ts: ts.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            tool: Some("seats".into()),
            verb: Some("list_other".into()),
            ok: Some(ok),
            ..UsageEvent::new("seats", Surface::Plugin)
        }
    }

    fn lines(dir: &std::path::Path) -> Vec<(Option<bool>, Option<u64>)> {
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        files
            .iter()
            .flat_map(|p| std::fs::read_to_string(p).unwrap().lines().map(String::from).collect::<Vec<_>>())
            .map(|l| serde_json::from_str::<UsageEvent>(&l).unwrap())
            .map(|e| (e.ok, e.n))
            .collect()
    }

    #[test]
    fn repeats_collapse_into_counted_lines() {
        let dir = tempfile::tempdir().unwrap();
        let store = UsageStore::new(dir.path().to_path_buf());
        let seq = [(0, true), (1, true), (2, true), (3, false), (4, false), (5, true), (6, true), (7, true), (70, true), (71, true)];
        for (min, ok) in seq {
            store.record(call(min, ok));
        }
        let before_flush = lines(dir.path());
        store.flush();
        let after = lines(dir.path());
        let t = |b, n| (Some(b), n);
        // first; two repeats before the failure; failure; failure; recovery; past the hour carries 2+1.
        let expect = [t(true, None), t(true, Some(2)), t(false, None), t(false, None), t(true, None), t(true, Some(3))];
        assert_eq!(before_flush, expect);
        assert_eq!(after[expect.len()..], [t(true, Some(1))]);
        assert_eq!(store.tally(2).plugins["seats"][&Surface::Plugin], seq.len() as u64);
    }

    #[test]
    fn an_sdk_count_stands_for_its_calls_under_its_caller() {
        let dir = tempfile::tempdir().unwrap();
        let store = UsageStore::new(dir.path().to_path_buf());
        let counted = |n| UsageEvent { n: Some(n), name: Some("channel".into()), ..call(0, true) };
        store.record(counted(5));
        store.record(counted(2));
        assert_eq!(lines(dir.path()), [(Some(true), Some(5))], "the second count waits to be carried");
        store.flush();
        let tally = store.tally(2);
        assert_eq!(tally.plugins["seats"][&Surface::Plugin], 7);
        assert_eq!(tally.calls["channel"]["seats list_other"], 7);
    }
}
