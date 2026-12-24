//! The machine history: each node's coarse sample every [`EVERY`], watched or not, and the last
//! hour of them on alcor. A machine that stopped keeps the hour before it did.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use awm_harness::claude::ClaudeHome;
use awm_procs::{Proc, Scanner, Work};
use awm_plugin_sdk::{Call, VerbError};
use serde_json::{json, Map, Value};

use crate::metrics::{self, Ring};

/// How often a node takes a coarse sample.
pub const EVERY: Duration = Duration::from_secs(30);
/// An hour of samples: what a node keeps to send, and what alcor keeps of each node.
pub const KEEP: usize = 120;
/// How many processes a sample names.
const TOP: usize = 8;
/// How far ahead of alcor's a node's clock may be before its samples are refused. A sample from
/// the future would hold back every true one after it.
const SKEW_MS: u64 = 60_000;

pub fn at(sample: &Value) -> u64 {
    sample["at"].as_u64().unwrap_or(0)
}

/// The samples of `ring` after `after`, in epoch ms.
pub fn since(ring: &VecDeque<Value>, after: u64) -> Vec<Value> {
    ring.iter().filter(|s| at(s) > after).cloned().collect()
}

// -- the node side ---------------------------------------------------------------------------------

/// Fold the live samples of each [`EVERY`] and the biggest processes into one coarse sample.
pub async fn sample_loop(live: Ring, coarse: Ring) {
    let mut scanner = Scanner::new(ClaudeHome::from_env());
    let mut every = tokio::time::interval(EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut from = f64::MAX;
    loop {
        every.tick().await;
        let Ok((back, procs)) = tokio::task::spawn_blocking(move || {
            let procs = scanner.scan();
            (scanner, procs)
        })
        .await
        else {
            return tracing::error!("the process scan panicked: no more machine history from this node");
        };
        scanner = back;
        let window = metrics::after(&metrics::lock(&live), from);
        let now = metrics::now();
        // The first scan has no CPU load yet, and no window before it.
        if std::mem::replace(&mut from, now) == f64::MAX {
            continue;
        }
        let mut ring = metrics::lock(&coarse);
        if ring.len() == KEEP {
            ring.pop_front();
        }
        let work = work(&procs);
        let mut sample = fold(&window, top(procs), (now * 1000.0) as u64);
        sample["work"] = work;
        ring.push_back(sample);
    }
}

/// One coarse sample: the mean of each load and rate in `window`, and the last of everything else.
fn fold(window: &[Value], top: Vec<Value>, at: u64) -> Value {
    let Some(last) = window.last() else { return json!({"at": at, "top": top}) };
    let mean = |f: &dyn Fn(&Value) -> Option<f64>| {
        let v: Vec<f64> = window.iter().filter_map(f).collect();
        (!v.is_empty()).then(|| (v.iter().sum::<f64>() / v.len() as f64 * 10.0).round() / 10.0)
    };
    let rows = |list: &str, means: &[&str]| -> Vec<Value> {
        let mut rows = last[list].as_array().cloned().unwrap_or_default();
        for (i, row) in rows.iter_mut().enumerate() {
            let name = row["name"].clone();
            for key in means {
                row[*key] = json!(mean(&|s| s[list].get(i).filter(|r| r["name"] == name)?[*key].as_f64()));
            }
        }
        rows
    };
    let mut out = json!({
        "at": at, "cpu": mean(&|s| s["cpu"].as_f64()), "cpu_temp": last["cpu_temp"], "mem": last["mem"],
        "net": {"down": mean(&|s| s["net"]["down"].as_f64()), "up": mean(&|s| s["net"]["up"].as_f64())},
        "drives": rows("drives", &["read", "write"]), "gpus": rows("gpus", &["util"]), "top": top,
    });
    drop_nulls(&mut out);
    out
}

/// A value that the machine does not give is left out.
fn drop_nulls(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|_, v| !v.is_null());
            m.values_mut().for_each(drop_nulls);
        }
        Value::Array(a) => a.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

/// The CPU load of outsourced jobs and of agents with awm itself, in percent of the machine. The rest of its load is nobody's here.
fn work(procs: &[Proc]) -> Value {
    let of = |work| (procs.iter().filter(|p| p.work == Some(work)).map(|p| p.cpu).sum::<f64>() * 10.0).round() / 10.0;
    json!({"jobs": of(Work::Job), "agents": of(Work::Agent)})
}

/// The biggest processes, half of them by CPU and the rest by memory. The parts of one session are
/// one row, named after its busiest program.
fn top(procs: Vec<Proc>) -> Vec<Value> {
    struct Row {
        lead: Proc,
        cpu: f64,
        rss: u64,
    }
    let mut rows: Vec<Row> = vec![];
    let mut sessions: HashMap<String, usize> = HashMap::new();
    for p in procs {
        let session = p.owner.as_ref().and_then(|o| o.session.clone());
        let new = rows.len();
        let i = session.map_or(new, |id| *sessions.entry(id).or_insert(new));
        if i == new {
            rows.push(Row { cpu: p.cpu, rss: p.rss, lead: p });
            continue;
        }
        let row = &mut rows[i];
        (row.cpu, row.rss) = (row.cpu + p.cpu, row.rss + p.rss);
        if (p.cpu, p.rss) > (row.lead.cpu, row.lead.rss) {
            row.lead = p;
        }
    }
    rows.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
    let busy = rows.iter().take(TOP / 2).filter(|r| r.cpu >= 0.1).count();
    rows[busy..].sort_by_key(|r| std::cmp::Reverse(r.rss));
    rows.into_iter()
        .take(TOP)
        .map(|r| {
            let mut v = json!({"name": r.lead.name, "cpu": (r.cpu * 10.0).round() / 10.0, "mem": r.rss});
            if let Some(o) = r.lead.owner {
                v["platform"] = json!(o.platform.code());
                v["session"] = json!(o.session);
            }
            drop_nulls(&mut v);
            v
        })
        .collect()
}

// -- the alcor side ---------------------------------------------------------------------------------

/// The last hour of every node, in memory and in `<dir>/<node>.jsonl`. Each sample is one appended
/// line. A file that holds an hour becomes `<node>.old.jsonl` in place of the one before.
pub struct Store {
    dir: PathBuf,
    nodes: Mutex<BTreeMap<String, Past>>,
}

#[derive(Default)]
struct Past {
    /// Each sample's time and its line. Parsed samples take several times the memory, and
    /// telemetry runs under a tight cap.
    samples: VecDeque<(u64, Box<str>)>,
    /// The lines of the file that is appended to.
    lines: usize,
}

impl Past {
    fn push(&mut self, at: u64, line: &str) {
        self.samples.push_back((at, line.into()));
        let hour = at.saturating_sub(EVERY.as_millis() as u64 * KEEP as u64);
        while self.samples.len() > KEEP || self.samples[0].0 <= hour {
            self.samples.pop_front();
        }
    }

    fn have(&self) -> u64 {
        self.samples.back().map_or(0, |s| s.0)
    }

    fn after(&self, after: u64) -> Vec<Value> {
        self.samples.iter().filter(|s| s.0 > after).filter_map(|s| serde_json::from_str(&s.1).ok()).collect()
    }
}

impl Store {
    pub fn load(dir: PathBuf) -> Self {
        let mut nodes: BTreeMap<String, Past> = BTreeMap::new();
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            let Some(node) = file.strip_suffix(".jsonl").map(|n| n.trim_end_matches(".old").to_string()) else { continue };
            if nodes.contains_key(&node) {
                continue;
            }
            let past = nodes.entry(node.clone()).or_default();
            for path in [Self::old(&dir, &node), Self::file(&dir, &node)] {
                let text = std::fs::read_to_string(path).unwrap_or_default();
                past.lines = text.lines().count();
                // A crash can cut the last line short. That sample is lost alone.
                text.lines().filter_map(|l| Some((at(&serde_json::from_str(l).ok()?), l))).for_each(|(at, l)| past.push(at, l));
            }
        }
        Self { dir, nodes: Mutex::new(nodes) }
    }

    fn file(dir: &Path, node: &str) -> PathBuf {
        dir.join(format!("{node}.jsonl"))
    }

    fn old(dir: &Path, node: &str) -> PathBuf {
        dir.join(format!("{node}.old.jsonl"))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Past>> {
        self.nodes.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Keep the samples of `node` that are new, and return the time of its last one.
    pub fn add(&self, node: &str, samples: Vec<Value>, now: u64) -> u64 {
        let mut nodes = self.lock();
        let have = nodes.get(node).map_or(0, Past::have);
        let new: Vec<(u64, String)> = samples.iter().filter(|s| (have + 1..=now + SKEW_MS).contains(&at(s))).map(|s| (at(s), s.to_string())).collect();
        // The name becomes a file's.
        let named = !node.is_empty() && node.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if new.is_empty() || !named {
            return have;
        }
        let past = nodes.entry(node.into()).or_default();
        if let Err(e) = self.append(node, past, &new) {
            tracing::error!("could not keep {node}'s machine history in {}: {e}", self.dir.display());
        }
        new.iter().for_each(|(at, line)| past.push(*at, line));
        past.have()
    }

    fn append(&self, node: &str, past: &mut Past, new: &[(u64, String)]) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let file = Self::file(&self.dir, node);
        if past.lines >= KEEP {
            std::fs::rename(&file, Self::old(&self.dir, node))?;
            past.lines = 0;
        }
        let text: String = new.iter().map(|(_, line)| format!("{line}\n")).collect();
        std::fs::OpenOptions::new().create(true).append(true).open(file)?.write_all(text.as_bytes())?;
        past.lines += new.len();
        Ok(())
    }

    /// Every node's samples after `after`, each node with the time of its last sample.
    pub fn view(&self, after: u64, now: u64) -> Value {
        let nodes: Map<String, Value> =
            self.lock().iter().map(|(node, past)| (node.clone(), json!({"samples": past.after(after), "seen": past.have()}))).collect();
        json!({"at": now, "step_s": EVERY.as_secs(), "nodes": nodes})
    }
}

/// The `history` verb, for the same callers as `metrics`.
pub fn verb(store: &Store, c: &Call) -> Result<Value, VerbError> {
    if !metrics::serves_pages(c) {
        return Err(VerbError::permission("history answers this node's own plugins and houston only"));
    }
    Ok(store.view(c.arg::<f64>("after")?.unwrap_or(0.0) as u64, (metrics::now() * 1000.0) as u64))
}

/// A ring that holds `KEEP` coarse samples for the sync to send.
pub fn ring() -> Ring {
    Arc::new(Mutex::new(VecDeque::with_capacity(KEEP)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use awm_plugin_sdk::ids::Platform;
    use awm_procs::Owner;

    #[test]
    fn the_last_hour_of_each_node_survives_a_restart_and_the_files_stay_small() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("history");
        let store = Store::load(dir.clone());
        let step = EVERY.as_millis() as u64;
        let t = |i: u64| 1_800_000_000_000 + i * step;
        let s = |i: u64| json!({"at": t(i), "cpu": 1.0});
        store.add("oak", vec![s(1), s(2)], t(2));
        let n = 2 * KEEP as u64 + 10;
        for i in 1..=n {
            // Each sync sends the sample before again.
            assert_eq!(store.add("fern", vec![s(i.max(2) - 1), s(i)], t(i)), t(i));
        }
        assert_eq!(store.add("fern", vec![s(n + 100)], t(n)), t(n), "a clock far ahead is refused");
        store.add("../fern", vec![s(1)], t(1));
        std::fs::OpenOptions::new().append(true).open(dir.join("fern.jsonl")).unwrap().write_all(b"{\"at\": 18").unwrap();

        let store = Store::load(dir.clone());
        let v = store.view(0, t(n));
        assert_eq!((v["at"].clone(), v["step_s"].clone()), (json!(t(n)), json!(30)));
        let fern = v["nodes"]["fern"]["samples"].as_array().unwrap();
        assert_eq!((fern.len(), at(&fern[0]), at(&fern[KEEP - 1])), (KEEP, t(n + 1 - KEEP as u64), t(n)));
        assert_eq!(v["nodes"]["oak"], json!({"samples": [s(1), s(2)], "seen": t(2)}), "a machine that stopped keeps its hour");
        assert_eq!(v["nodes"].as_object().unwrap().len(), 2);
        assert_eq!(store.view(t(n), t(n))["nodes"]["fern"], json!({"samples": [], "seen": t(n)}));
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        files.sort();
        assert_eq!(files, ["fern.jsonl", "fern.old.jsonl", "oak.jsonl"]);
        assert_eq!(std::fs::read_to_string(dir.join("fern.old.jsonl")).unwrap().lines().count(), KEEP);
    }

    #[test]
    fn a_coarse_sample_is_the_mean_load_with_each_session_as_one_process() {
        let live = |cpu: f64, read: Option<f64>| json!({"ts": 1.0, "cpu": cpu, "mem": {"used": 5, "total": 9}, "net": {"iface": "eth0", "ip": "10.0.0.2", "down": 4.0},
            "drives": [{"name": "sda", "label": "1 TB SSD", "size": 10, "used": 3, "read": read, "write": 2.0}], "gpus": [{"name": "GPU", "util": 50.0, "temp": null}]});
        let proc = |pid, name: &str, cpu, rss, session: Option<&str>| {
            let owner = session.map(|s| Owner { platform: Platform::Claude, session: Some(s.into()), name: Some("private title".into()) });
            Proc { pid, name: name.into(), rss, cpu, owner, work: None }
        };
        let mut procs = vec![proc(1, "claude", 1.0, 500, Some("cc01")), proc(2, "cargo", 20.0, 300, Some("cc01")), proc(3, "postgres", 0.0, 900, None)];
        procs.extend((10..30).map(|i| proc(i, "sh", 0.0, 1, None)));
        let procs = top(procs);
        assert_eq!(procs.len(), TOP);
        let s = fold(&[live(10.0, None), live(20.0, Some(6.0))], procs[..2].to_vec(), 7);
        assert_eq!(s, json!({"at": 7, "cpu": 15.0, "mem": {"used": 5, "total": 9}, "net": {"down": 4.0},
            "drives": [{"name": "sda", "label": "1 TB SSD", "size": 10, "used": 3, "read": 6.0, "write": 2.0}], "gpus": [{"name": "GPU", "util": 50.0}],
            "top": [{"name": "cargo", "cpu": 21.0, "mem": 800, "platform": "cc", "session": "cc01"}, {"name": "postgres", "cpu": 0.0, "mem": 900}]}));
    }
}
