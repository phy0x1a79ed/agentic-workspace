//! The physical drives behind this machine's mounts, each with its use and its rates.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// What a drive's counters were at the last read, to turn them into rates.
#[derive(Default)]
pub struct Drives {
    io: HashMap<String, (u64, u64)>,
}

impl Drives {
    /// One row per drive with a real filesystem on it, whatever its partitions. A WSL machine sees
    /// only a virtual disk that lives on a Windows drive, so there the rows are the Windows drives.
    pub fn read(&mut self, dt: Option<f64>) -> Vec<Value> {
        let windows: Vec<Value> = mounts().into_iter().filter_map(|m| {
            let letter = windows_letter(&m)?;
            let (used, size) = statvfs(&m.at)?;
            Some(json!({"name": letter, "label": label(size, "drive"), "size": size, "used": used}))
        }).collect();
        if !windows.is_empty() {
            return windows;
        }
        let mut used: BTreeMap<String, u64> = BTreeMap::new();
        for m in mounts() {
            let Some((bytes, _)) = statvfs(&m.at) else { continue };
            let below = physical(Path::new("/sys"), &m.dev);
            for drive in &below {
                *used.entry(drive.clone()).or_default() += bytes / below.len() as u64;
            }
        }
        let now = diskstats();
        let rows = used
            .into_iter()
            .map(|(name, used)| {
                let (size, kind) = size_and_kind(Path::new("/sys"), &name);
                let mut row = json!({"name": name, "label": label(size, kind), "size": size, "used": used});
                if let (Some(dt), Some((r0, w0)), Some((r, w))) = (dt, self.io.get(&name), now.get(&name)) {
                    row["read"] = json!((r.saturating_sub(*r0) as f64 / dt).round());
                    row["write"] = json!((w.saturating_sub(*w0) as f64 / dt).round());
                }
                row
            })
            .collect();
        self.io = now;
        rows
    }
}

struct Mount {
    dev: String,
    at: String,
    kind: String,
}

/// `C:` for a mount of the Windows drive C.
fn windows_letter(m: &Mount) -> Option<String> {
    let letter = m.at.strip_prefix("/mnt/").filter(|l| l.len() == 1)?;
    ["9p", "drvfs", "virtiofs"].contains(&m.kind.as_str()).then(|| format!("{}:", letter.to_uppercase()))
}

/// The real filesystems, one mount per device: no pseudo, loop, snap or container mounts.
fn mounts() -> Vec<Mount> {
    let kinds = ["ext4", "ext3", "xfs", "btrfs", "zfs", "f2fs", "ntfs", "ntfs3", "vfat", "exfat", "9p", "drvfs", "virtiofs"];
    let text = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut seen = HashSet::new();
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (dev, at, kind) = (f.next()?, f.next()?.replace("\\040", " "), f.next()?);
            let skip = at.starts_with("/snap") || at.starts_with("/var/lib/docker") || at.starts_with("/usr/lib/wsl") || at.contains("/.cache") || dev.starts_with("/dev/loop");
            (kinds.contains(&kind) && !skip && seen.insert(dev.to_string())).then(|| Mount { dev: dev.into(), at, kind: kind.into() })
        })
        .collect()
}

/// The physical drives under the block device `dev`: a partition's parent, and what an encrypted,
/// LVM or RAID device is made of. None for a mount with no block device.
fn physical(sys: &Path, dev: &str) -> Vec<String> {
    // /dev/mapper/<name> links to the kernel's own dm-<n>.
    let path = std::fs::canonicalize(dev).unwrap_or_else(|_| PathBuf::from(dev));
    let mut found = vec![];
    if let Some(name) = path.strip_prefix("/dev").ok().and_then(Path::to_str) {
        descend(sys, name, 0, &mut found);
    }
    found
}

fn descend(sys: &Path, name: &str, depth: u32, found: &mut Vec<String>) {
    let Ok(dir) = std::fs::canonicalize(sys.join("class/block").join(name)) else { return };
    let slaves: Vec<String> = std::fs::read_dir(dir.join("slaves")).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    if !slaves.is_empty() && depth < 8 {
        return slaves.iter().for_each(|s| descend(sys, s, depth + 1, found));
    }
    let drive = if dir.join("partition").exists() { dir.parent() } else { Some(dir.as_path()) };
    if let Some(drive) = drive.and_then(Path::file_name).and_then(|n| n.to_str()).filter(|d| !found.iter().any(|f| f == d)) {
        found.push(drive.into());
    }
}

/// The size in bytes, and what the kernel can say of the kind. A virtual drive calls itself a
/// spinning one, so its kind stays open.
fn size_and_kind(sys: &Path, name: &str) -> (u64, &'static str) {
    let dir = sys.join("class/block").join(name);
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default().trim().to_string();
    let kind = match (name, read("queue/rotational").as_str()) {
        (n, _) if n.starts_with("vd") || n.starts_with("xvd") => "disk",
        (n, _) if n.starts_with("nvme") => "NVMe",
        (_, "0") => "SSD",
        (_, "1") => "HDD",
        _ => "disk",
    };
    (read("size").parse::<u64>().unwrap_or(0) * 512, kind)
}

/// `1 TB SSD`: the size as the box says it.
fn label(size: u64, kind: &str) -> String {
    let gb = size as f64 / 1e9;
    if gb >= 999.5 { format!("{} TB {kind}", (gb / 100.0).round() / 10.0) } else { format!("{} GB {kind}", gb.round()) }
}

fn statvfs(mount: &str) -> Option<(u64, u64)> {
    let path = std::ffi::CString::new(mount).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and a zeroed out-struct, as statvfs(3) takes them.
    if unsafe { libc::statvfs(path.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let unit = s.f_frsize as u64;
    let total = s.f_blocks as u64 * unit;
    (total > 0).then(|| (total - s.f_bavail as u64 * unit, total))
}

/// Bytes read and written per block device, from /proc/diskstats.
fn diskstats() -> HashMap<String, (u64, u64)> {
    let text = std::fs::read_to_string("/proc/diskstats").unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let sectors = |i: usize| f.get(i)?.parse::<u64>().ok().map(|s| s * 512);
            Some((f.get(2)?.to_string(), (sectors(5)?, sectors(9)?)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mapped_device_and_a_partition_are_their_physical_drive() {
        let tmp = tempfile::tempdir().unwrap();
        let sys = tmp.path();
        let dir = |p: &str| std::fs::create_dir_all(sys.join(p)).unwrap();
        for d in ["devices/nvme0n1/nvme0n1p3", "devices/nvme0n1/queue", "devices/dm-0/slaves/nvme0n1p3", "devices/dm-1/slaves/dm-0", "class/block"] {
            dir(d);
        }
        std::fs::write(sys.join("devices/nvme0n1/nvme0n1p3/partition"), "3").unwrap();
        std::fs::write(sys.join("devices/nvme0n1/size"), "1953525168\n").unwrap();
        for (name, to) in [("nvme0n1", "nvme0n1"), ("nvme0n1p3", "nvme0n1/nvme0n1p3"), ("dm-0", "dm-0"), ("dm-1", "dm-1")] {
            std::os::unix::fs::symlink(sys.join("devices").join(to), sys.join("class/block").join(name)).unwrap();
        }
        for dev in ["/dev/nvme0n1", "/dev/nvme0n1p3", "/dev/dm-0", "/dev/dm-1"] {
            assert_eq!(physical(sys, dev), ["nvme0n1"], "{dev}: LVM on dm-crypt on a partition");
        }
        assert!(physical(sys, "tank/home").is_empty());
        let (size, kind) = size_and_kind(sys, "nvme0n1");
        assert_eq!(label(size, kind), "1 TB NVMe");
        assert_eq!(label(238 * 1024 * 1024 * 1024, "SSD"), "256 GB SSD");
        let c = Mount { dev: "C:\\134".into(), at: "/mnt/c".into(), kind: "9p".into() };
        assert_eq!(windows_letter(&c).as_deref(), Some("C:"));
    }
}
