//! Bid scoring and the track record it reads. Every axis sits on log₂ units: log₂ seconds for
//! time, log₂ odds for the 0–1 axes. A bid's cost is the weighted sum, and the lowest cost wins.
//! The track record persists: reliability counts per provider; per provider and staging or
//! return leg the bias and spread of log₂(measured ÷ bid), which correct the next bids; and per
//! provider and speed axis a factor on its run time, learned from batches that ran on several
//! providers.

use outsource_proto::scoring::{RELIABILITY, TIME, TIME_SPREAD, UTILIZATION};
use outsource_proto::{Axis, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The prior every provider starts from: 19 of 20 handed-over jobs reported back.
const PRIOR: (f64, f64) = (19.0, 20.0);
/// Keeps log₂ odds finite: a 0–1 value is read inside [ODDS_CLAMP, 1 - ODDS_CLAMP].
const ODDS_CLAMP: f64 = 0.01;
/// One measurement moves a bias at most this many doublings.
const ERR_CLAMP: f64 = 4.0;
/// The share of the way one batch moves a speed factor toward what it showed.
const SPEED_STEP: f64 = 0.25;

fn log2_odds(p: f64) -> f64 {
    let p = p.clamp(ODDS_CLAMP, 1.0 - ODDS_CLAMP);
    (p / (1.0 - p)).log2()
}

/// One bid as the market scores it: corrected seconds, their spread in doublings, and 0–1 values.
pub struct View {
    pub time: f64,
    pub spread: f64,
    pub reliability: f64,
    pub utilization: f64,
}

pub fn cost(weights: &BTreeMap<String, f64>, v: &View) -> f64 {
    let w = |axis: &str| weights.get(axis).copied().unwrap_or(0.0);
    w(TIME) * v.time.max(1.0).log2() - w(RELIABILITY) * log2_odds(v.reliability) - w(UTILIZATION) * log2_odds(v.utilization)
        + w(TIME_SPREAD) * v.spread
}

/// Index of the lowest cost; the first wins a tie.
pub fn pick(costs: &[f64]) -> usize {
    (0..costs.len()).fold(0, |best, i| if costs[i] < costs[best] { i } else { best })
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct Tally {
    pub handed: u64,
    pub reported: u64,
}

/// Running sums of log₂(measured ÷ bid).
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct Errors {
    pub n: u64,
    pub sum: f64,
    pub sumsq: f64,
}

impl Errors {
    /// The mean, shrunk toward 0 by one phantom unbiased sample.
    fn bias(&self) -> f64 {
        self.sum / (self.n as f64 + 1.0)
    }

    fn spread(&self) -> f64 {
        let n = self.n as f64 + 1.0;
        (self.sumsq / n - self.bias().powi(2)).max(0.0).sqrt()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ledger {
    pub reliability: BTreeMap<ProviderId, Tally>,
    /// Keyed by `provider/leg`, for the staging and return legs and reviewed axes.
    pub errors: BTreeMap<String, Errors>,
    /// log₂ of how much longer than its profile says a provider runs, keyed by `provider/axis`;
    /// the mean over providers of each axis stays 0.
    pub speed: BTreeMap<String, f64>,
    #[serde(skip)]
    file: Option<PathBuf>,
}

pub fn err_key(provider: &str, axis: &str) -> String {
    format!("{provider}/{axis}")
}

fn axis_key(provider: &str, axis: Axis) -> String {
    format!("{provider}/{}", serde_json::to_value(axis).expect("axis serializes").as_str().expect("a name"))
}

/// One settled job of a batch: where it ran, its `est`, its CPU seconds, and the speed per core
/// its bid was priced at.
pub struct Ran<'a> {
    pub provider: &'a str,
    pub est: f64,
    pub cpu_s: f64,
    pub speed: f64,
}

fn mean(xs: impl Iterator<Item = f64>) -> f64 {
    let (n, sum) = xs.fold((0.0, 0.0), |(n, s), x| (n + 1.0, s + x));
    sum / n
}

impl Ledger {
    /// Loads `file` when it exists, and saves every later change there.
    pub fn kept(file: PathBuf) -> std::io::Result<Ledger> {
        let mut l: Ledger = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ledger::default(),
            Err(e) => return Err(e),
        };
        l.errors.retain(|k, _| !k.contains("/exec"));
        l.file = Some(file);
        Ok(l)
    }

    /// How many times longer than its bid says `provider` runs a job bottlenecked by `axes`.
    pub fn slowdown(&self, provider: &str, axes: &[Axis]) -> f64 {
        let axes = if axes.is_empty() { &[Axis::Cpu][..] } else { axes };
        mean(axes.iter().map(|a| self.speed.get(&axis_key(provider, *a)).copied().unwrap_or(0.0))).exp2()
    }

    /// Learns relative speed from one batch bottlenecked by `axes`. The caller's estimate errs the
    /// same way for every job of a batch, so only each provider's log₂(CPU seconds ÷ est) against
    /// the batch's mean says anything, set against what its bids already predicted. A batch on
    /// one provider teaches nothing.
    pub fn learn_batch(&mut self, axes: &[Axis], ran: &[Ran]) {
        let axes = if axes.is_empty() { &[Axis::Cpu][..] } else { axes };
        let mut providers: Vec<&str> = ran.iter().map(|r| r.provider).collect();
        providers.sort();
        providers.dedup();
        if providers.len() < 2 {
            return;
        }
        // Per provider: what it showed, and what its bids and factor predicted.
        let per: Vec<(&str, f64, f64)> = providers
            .iter()
            .map(|p| {
                let mine = || ran.iter().filter(|r| r.provider == *p);
                let shown = mean(mine().map(|r| (r.cpu_s.max(1e-3) / r.est.max(1e-3)).log2()));
                let predicted = mean(mine().map(|r| -r.speed.max(1e-6).log2())) + self.slowdown(p, axes).log2();
                (*p, shown, predicted)
            })
            .collect();
        let (shown, predicted) = (mean(per.iter().map(|x| x.1)), mean(per.iter().map(|x| x.2)));
        for (p, s, pr) in &per {
            let step = SPEED_STEP * ((s - shown) - (pr - predicted));
            for a in axes {
                *self.speed.entry(axis_key(p, *a)).or_default() += step;
            }
        }
        for a in axes {
            let suffix = axis_key("", *a);
            let keys: Vec<String> = self.speed.keys().filter(|k| k.ends_with(&suffix)).cloned().collect();
            let m = mean(keys.iter().map(|k| self.speed[k]));
            for k in keys {
                *self.speed.get_mut(&k).unwrap() -= m;
            }
        }
    }

    pub fn reliability(&self, provider: &str) -> f64 {
        let t = self.reliability.get(provider).copied().unwrap_or_default();
        (t.reported as f64 + PRIOR.0) / (t.handed as f64 + PRIOR.1)
    }

    pub fn count(&mut self, provider: &str, reported: bool) {
        let t = self.reliability.entry(provider.into()).or_default();
        t.handed += 1;
        t.reported += u64::from(reported);
    }

    /// Learns from one measurement against its bid; sub-second values read as one second.
    pub fn learn(&mut self, key: String, measured: f64, bid: f64) {
        let e = (measured.max(1.0) / bid.max(1.0)).log2().clamp(-ERR_CLAMP, ERR_CLAMP);
        let errs = self.errors.entry(key).or_default();
        errs.n += 1;
        errs.sum += e;
        errs.sumsq += e * e;
    }

    /// `bid` corrected by its key's bias, and the key's spread.
    pub fn correct(&self, key: &str, bid: f64) -> (f64, f64) {
        self.errors.get(key).map_or((bid, 0.0), |e| (bid * e.bias().exp2(), e.spread()))
    }

    pub fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Err(e) = write(file, &serde_json::to_vec_pretty(self).expect("ledger serializes")) {
            tracing::error!("saving {}: {e}", file.display());
        }
    }
}

fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}
