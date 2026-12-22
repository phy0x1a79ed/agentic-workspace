//! A machine's speed profile, relative to mizar: one core alone, each core with all cores busy,
//! memory bandwidth and disk throughput. `bench` measures it once; `speed.json` keeps it.

use outsource_proto::Axis;
use serde::{Deserialize, Serialize};
use std::hint::black_box;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// Each timed loop runs this long and counts only its second half, after a laptop chip has
/// stopped boosting.
const LOOP: Duration = Duration::from_secs(4);
const BUF_MB: usize = 256;
/// What `bench` measured on mizar: compute loops per second on one core, bytes per second
/// copied in memory, and bytes per second written, synced and read back.
const MIZAR: Raw = Raw { core: 4.5e7, parallel: 2.7e7, cores: 4, memory: 7.6e9, disk: 6.3e8 };

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub core: f64,
    /// Per core, with `cores` of them busy.
    pub parallel: f64,
    pub cores: u32,
    pub memory: f64,
    pub disk: f64,
}

impl Default for Profile {
    fn default() -> Self {
        Profile { core: 1.0, parallel: 1.0, cores: 1, memory: 1.0, disk: 1.0 }
    }
}

impl Profile {
    /// Work per core per second, as a multiple of one mizar core alone, for a job bottlenecked
    /// by `axes` (none means cpu) when `busy` cores are in use with it: the geometric mean of the
    /// axes, with cpu read off the line from one core alone to all cores busy.
    pub fn speed(&self, axes: &[Axis], busy: u64) -> f64 {
        let axes = if axes.is_empty() { &[Axis::Cpu][..] } else { axes };
        let along = match self.cores {
            0 | 1 => 0.0,
            n => ((busy.max(1) - 1) as f64 / (n - 1) as f64).min(1.0),
        };
        let of = |a: &Axis| match a {
            Axis::Cpu => self.core + (self.parallel - self.core) * along,
            Axis::Memory => self.memory,
            Axis::Disk => self.disk,
        };
        axes.iter().map(|a| of(a).max(1e-6)).product::<f64>().powf(1.0 / axes.len() as f64)
    }

    /// The profile kept at `path`, if one is.
    pub fn load(path: &Path) -> Option<Profile> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }
}

/// What `bench` measures, in its own units.
#[derive(Debug, Serialize)]
pub struct Raw {
    core: f64,
    parallel: f64,
    #[serde(skip)]
    cores: u32,
    memory: f64,
    disk: f64,
}

/// Iterations of a fixed integer and float mix per second, over the second half of `LOOP`.
fn compute_rate() -> f64 {
    let (start, mut x, mut f, mut n, mut counted) = (Instant::now(), 0x9e3779b97f4a7c15u64, 1.0f64, 0u64, None);
    loop {
        for _ in 0..1000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            f = f.mul_add(1.000001, (x & 0xff) as f64 * 1e-9);
        }
        n += 1;
        let t = start.elapsed();
        match counted {
            None if t >= LOOP / 2 => counted = Some((n, t)),
            Some((n0, t0)) if t >= LOOP => {
                black_box((x, f));
                return (n - n0) as f64 * 1000.0 / (t - t0).as_secs_f64();
            }
            _ => {}
        }
    }
}

fn memory_rate() -> f64 {
    let (src, mut dst) = (vec![1u8; BUF_MB << 20], vec![0u8; BUF_MB << 20]);
    let (start, mut n, mut counted) = (Instant::now(), 0u64, None);
    loop {
        dst.copy_from_slice(black_box(&src));
        black_box(&dst);
        n += 1;
        let t = start.elapsed();
        match counted {
            None if t >= LOOP / 2 => counted = Some((n, t)),
            Some((n0, t0)) if t >= LOOP => return ((n - n0) as usize * (BUF_MB << 20)) as f64 / (t - t0).as_secs_f64(),
            _ => {}
        }
    }
}

fn disk_rate(dir: &Path) -> std::io::Result<f64> {
    let path = dir.join(".outsource-bench");
    let chunk = vec![7u8; 4 << 20];
    let start = Instant::now();
    let mut f = std::fs::File::create(&path)?;
    for _ in 0..BUF_MB / 4 {
        f.write_all(&chunk)?;
    }
    f.sync_all()?;
    let mut back = Vec::with_capacity(BUF_MB << 20);
    std::fs::File::open(&path)?.read_to_end(&mut back)?;
    let secs = start.elapsed().as_secs_f64();
    std::fs::remove_file(&path)?;
    Ok(2.0 * back.len() as f64 / secs)
}

/// Measures this machine, with its disk at `dir`. Takes about 15 seconds.
pub fn measure(dir: &Path) -> std::io::Result<Raw> {
    let core = compute_rate();
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let parallel = std::thread::scope(|s| {
        let all: Vec<_> = (0..cores).map(|_| s.spawn(compute_rate)).collect();
        all.into_iter().map(|h| h.join().unwrap_or(0.0)).sum::<f64>() / cores as f64
    });
    Ok(Raw { core, parallel, cores: cores as u32, memory: memory_rate(), disk: disk_rate(dir)? })
}

impl From<&Raw> for Profile {
    fn from(r: &Raw) -> Profile {
        Profile { core: r.core / MIZAR.core, parallel: r.parallel / MIZAR.core, cores: r.cores, memory: r.memory / MIZAR.memory, disk: r.disk / MIZAR.disk }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_speed_runs_from_one_core_alone_to_all_cores_busy_and_axes_average_geometrically() {
        let p = Profile { core: 2.0, parallel: 1.0, cores: 5, memory: 4.0, disk: 0.25 };
        assert_eq!(p.speed(&[], 1), 2.0);
        assert_eq!(p.speed(&[Axis::Cpu], 3), 1.5);
        assert_eq!(p.speed(&[Axis::Cpu], 9), 1.0);
        assert!((p.speed(&[Axis::Memory, Axis::Disk], 1) - 1.0).abs() < 1e-9);
        assert_eq!(Profile::default().speed(&[Axis::Cpu, Axis::Disk], 4), 1.0);
    }
}
