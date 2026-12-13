//! Bid scoring and the track record it reads. Every axis sits on log₂ units: log₂ seconds for
//! time, log₂ odds for the 0–1 axes. A bid's cost is the weighted sum, and the lowest cost wins.
//! The track record persists: reliability counts per provider, and per provider and leg the
//! bias and spread of log₂(measured ÷ bid), which correct the next bids.

use outsource_proto::scoring::{RELIABILITY, TIME, TIME_SPREAD, UTILIZATION};
use outsource_proto::ProviderId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The prior every provider starts from: 19 of 20 handed-over jobs reported back.
const PRIOR: (f64, f64) = (19.0, 20.0);
/// Keeps log₂ odds finite: a 0–1 value is read inside [ODDS_CLAMP, 1 - ODDS_CLAMP].
const ODDS_CLAMP: f64 = 0.01;
/// One measurement moves a bias at most this many doublings.
const ERR_CLAMP: f64 = 4.0;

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
    /// Keyed by `provider/axis`, with `/contract` after the exec leg.
    pub errors: BTreeMap<String, Errors>,
    #[serde(skip)]
    file: Option<PathBuf>,
}

pub fn err_key(provider: &str, axis: &str, contract: Option<&str>) -> String {
    match contract {
        Some(c) => format!("{provider}/{axis}/{c}"),
        None => format!("{provider}/{axis}"),
    }
}

impl Ledger {
    /// Loads `file` when it exists, and saves every later change there.
    pub fn kept(file: PathBuf) -> std::io::Result<Ledger> {
        let mut l: Ledger = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ledger::default(),
            Err(e) => return Err(e),
        };
        l.file = Some(file);
        Ok(l)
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
