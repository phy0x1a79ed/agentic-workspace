//! Machine figures for the Fleet status page (fleet.md R147): each node samples itself once a
//! second into a ring, and sends the ring to alcor only while someone looks at the page.
//!
//! alcor cannot call most nodes (its one edge is to mizar), so the node holds the line open: a
//! `metrics_sync` call through the telemetry door waits on alcor until a viewer asks for that
//! node. alcor then answers at once, the node sends what alcor lacks, and repeats every
//! [`PUSH_EVERY`] while the viewer stays. With no viewer the call carries no sample. Sampling is
//! the one timer here: CPU load has no event to wait on.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;

use awm_plugin_sdk::{Call, CallOpts, Hub, VerbError};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Notify;

/// How much each side keeps: five minutes at one sample a second.
pub const RING: usize = 300;
/// How often a watched node sends its new samples.
pub const PUSH_EVERY: Duration = Duration::from_secs(2);
/// How long alcor holds a node's sync with no viewer, under the door's 130 s cap.
pub const HOLD: Duration = Duration::from_secs(50);
/// How long a viewer's ask keeps a node watched after the ask returns.
pub const WATCH_FOR: Duration = Duration::from_secs(10);
/// How often a watched node reads its SSH connections.
const SSH_EVERY: Duration = Duration::from_secs(10);

type Ring = Arc<Mutex<VecDeque<Value>>>;

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn ts(v: &Value) -> f64 {
    v["ts"].as_f64().unwrap_or(0.0)
}

fn after(ring: &VecDeque<Value>, t: f64) -> Vec<Value> {
    ring.iter().filter(|s| ts(s) > t).cloned().collect()
}

// -- the node side ---------------------------------------------------------------------------------

/// The latest figures of the probes that run as children, which the sampler folds in.
#[derive(Default)]
struct Children {
    gpus: Option<Value>,
    windows: Option<Value>,
}

/// Start sampling and the sync with alcor. Each task lives as long as the service.
pub fn start(hub: Hub, node: String, swarm: String) {
    let ring: Ring = Arc::new(Mutex::new(VecDeque::with_capacity(RING)));
    let children = Arc::new(Mutex::new(Children::default()));
    tokio::spawn(gpu_child(children.clone()));
    if is_wsl() {
        tokio::spawn(windows_child(children.clone()));
    }
    let sampled = ring.clone();
    std::thread::Builder::new()
        .name("metrics-sampler".into())
        .spawn(move || sample_loop(sampled, children))
        .expect("the sampler thread starts");
    tokio::spawn(sync_loop(hub, node, swarm, ring));
}

/// Reads /proc, /sys and statvfs, which block, so it runs on its own thread, once a second.
fn sample_loop(ring: Ring, children: Arc<Mutex<Children>>) {
    let mut probe = Probe::default();
    loop {
        let tick = std::time::Instant::now();
        let (gpus, windows) = {
            let c = children.lock().unwrap_or_else(|p| p.into_inner());
            (c.gpus.clone(), c.windows.clone())
        };
        let sample = probe.sample(now(), gpus, windows.as_ref());
        let mut r = ring.lock().unwrap_or_else(|p| p.into_inner());
        if r.len() == RING {
            r.pop_front();
        }
        r.push_back(sample);
        drop(r);
        std::thread::sleep(Duration::from_secs(1).saturating_sub(tick.elapsed()));
    }
}

async fn sync_loop(hub: Hub, node: String, swarm: String, ring: Ring) {
    let opts = CallOpts { timeout: HOLD + Duration::from_secs(20), ..CallOpts::default() };
    let (mut want, mut fresh, mut failed, mut have) = (false, false, false, 0.0);
    let mut ssh_at: Option<Instant> = None;
    loop {
        let mut args = json!({"swarm": swarm, "node": node, "samples": []});
        if want {
            args["samples"] = json!(after(&ring.lock().unwrap_or_else(|p| p.into_inner()), have));
            if !fresh && ssh_at.is_none_or(|t| t.elapsed() >= SSH_EVERY) {
                ssh_at = Some(Instant::now());
                if let Ok(out) = hub.call_with("ssh", "status", json!({}), &CallOpts { timeout: Duration::from_secs(5), ..CallOpts::default() }).await {
                    args["ssh"] = out["connections"].clone();
                }
            }
        }
        match hub.call_with(crate::verbs::TOOL, "metrics_sync", args, &opts).await {
            Ok(out) => {
                let was = want;
                want = out["want"] == true;
                fresh = want && !was;
                failed = false;
                have = out["have"].as_f64().unwrap_or(have);
                if want && was {
                    tokio::time::sleep(PUSH_EVERY).await;
                } else if !want {
                    ssh_at = None;
                }
            }
            Err(e) => {
                tracing::debug!("metrics_sync: {e}");
                want = false;
                if std::mem::replace(&mut failed, true) {
                    tokio::time::sleep(Duration::from_secs(15)).await;
                }
            }
        }
    }
}

fn is_wsl() -> bool {
    std::fs::read_to_string("/proc/version").is_ok_and(|v| v.to_lowercase().contains("microsoft"))
}

/// What the sampler remembers between samples, to turn counters into rates.
#[derive(Default)]
struct Probe {
    cpu: Option<(u64, u64)>,
    disks: HashMap<String, (u64, u64)>,
    net: Option<(String, u64, u64)>,
    ip: Option<(Instant, String)>,
    at: Option<f64>,
}

impl Probe {
    fn sample(&mut self, t: f64, gpus: Option<Value>, windows: Option<&Value>) -> Value {
        let dt = self.at.map(|a| (t - a).max(0.001));
        self.at = Some(t);
        let mut s = json!({"ts": (t * 10.0).round() / 10.0});
        if let Some(cpu) = self.cpu_pct() {
            s["cpu"] = json!(cpu);
        }
        if let Some(c) = cpu_temp() {
            s["cpu_temp"] = json!(c);
        }
        if let Some((used, total)) = memory() {
            s["mem"] = json!({"used": used, "total": total});
        }
        s["disks"] = json!(self.disks(dt));
        if let Some(net) = self.net(dt) {
            s["net"] = net;
        }
        if let Some(g) = gpus {
            s["gpus"] = g;
        }
        if let Some(w) = windows {
            windows_into(&mut s, w);
        }
        s
    }

    fn cpu_pct(&mut self) -> Option<f64> {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        let f: Vec<u64> = stat.lines().next()?.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        let idle = f.get(3)? + f.get(4).unwrap_or(&0);
        let total: u64 = f.iter().take(8).sum();
        let pct = self.cpu.map(|(i0, t0)| {
            let dt = total.saturating_sub(t0).max(1) as f64;
            (100.0 * (1.0 - idle.saturating_sub(i0) as f64 / dt)).clamp(0.0, 100.0)
        });
        self.cpu = Some((idle, total));
        pct.map(|p| (p * 10.0).round() / 10.0)
    }

    fn disks(&mut self, dt: Option<f64>) -> Vec<Value> {
        let io = diskstats();
        let mut out = vec![];
        for (dev, mount) in mounts() {
            let Some((used, total)) = statvfs(&mount) else { continue };
            let mut d = json!({"mount": mount, "used": used, "total": total});
            let name = dev.trim_start_matches("/dev/").to_string();
            if let Some(&(r, w)) = io.get(&name) {
                if let (Some(dt), Some(&(r0, w0))) = (dt, self.disks.get(&name)) {
                    d["read"] = json!((r.saturating_sub(r0) as f64 / dt).round());
                    d["write"] = json!((w.saturating_sub(w0) as f64 / dt).round());
                }
                self.disks.insert(name, (r, w));
            }
            out.push(d);
        }
        out
    }

    fn net(&mut self, dt: Option<f64>) -> Option<Value> {
        let iface = default_iface()?;
        let (rx, tx) = netdev(&iface)?;
        let mut n = json!({"iface": iface});
        if let (Some(dt), Some((i0, r0, t0))) = (dt, &self.net) {
            if *i0 == iface {
                n["down"] = json!((rx.saturating_sub(*r0) as f64 / dt).round());
                n["up"] = json!((tx.saturating_sub(*t0) as f64 / dt).round());
            }
        }
        if self.ip.as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(60)) {
            self.ip = local_ip().map(|ip| (Instant::now(), ip));
        }
        if let Some((_, ip)) = &self.ip {
            n["ip"] = json!(ip);
        }
        self.net = Some((iface, rx, tx));
        Some(n)
    }
}

fn memory() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = |key: &str| text.lines().find(|l| l.starts_with(key))?.split_whitespace().nth(1)?.parse::<u64>().ok();
    let total = kb("MemTotal:")?;
    Some(((total - kb("MemAvailable:")?) * 1024, total * 1024))
}

/// The hottest sensor of the CPU's hwmon chip, in degrees.
fn cpu_temp() -> Option<f64> {
    let chips = ["k10temp", "coretemp", "zenpower", "cpu_thermal"];
    for entry in std::fs::read_dir("/sys/class/hwmon").ok()?.flatten() {
        let dir = entry.path();
        let name = std::fs::read_to_string(dir.join("name")).unwrap_or_default();
        if !chips.contains(&name.trim()) {
            continue;
        }
        let hottest = std::fs::read_dir(&dir).ok()?.flatten()
            .filter(|f| f.file_name().to_string_lossy().ends_with("_input") && f.file_name().to_string_lossy().starts_with("temp"))
            .filter_map(|f| std::fs::read_to_string(f.path()).ok()?.trim().parse::<f64>().ok())
            .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v))));
        if let Some(t) = hottest {
            return Some((t / 100.0).round() / 10.0);
        }
    }
    None
}

/// The real filesystems, one per device: no pseudo, loop, snap or container mounts.
fn mounts() -> Vec<(String, String)> {
    let kinds = ["ext4", "ext3", "xfs", "btrfs", "zfs", "f2fs", "ntfs", "ntfs3", "vfat", "exfat", "9p", "drvfs"];
    let text = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (dev, mount, kind) = (*f.first()?, f.get(1)?.replace("\\040", " "), *f.get(2)?);
            let skip = mount.starts_with("/snap") || mount.starts_with("/var/lib/docker") || mount.starts_with("/boot")
                || mount.starts_with("/usr/lib/wsl") || mount.contains("/.cache") || dev.starts_with("/dev/loop");
            (kinds.contains(&kind) && !skip && seen.insert(dev.to_string())).then(|| (dev.to_string(), mount))
        })
        .take(8)
        .collect()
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

fn default_iface() -> Option<String> {
    let text = std::fs::read_to_string("/proc/net/route").ok()?;
    text.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1) == Some(&"00000000")).then(|| f[0].to_string())
    })
}

fn netdev(iface: &str) -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/net/dev").ok()?;
    let line = text.lines().find(|l| l.trim_start().starts_with(&format!("{iface}:")))?;
    let f: Vec<u64> = line.split(':').nth(1)?.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    Some((*f.first()?, *f.get(8)?))
}

/// The address the default route leaves from. Connecting a UDP socket sends nothing.
fn local_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("1.1.1.1:80").ok()?;
    Some(s.local_addr().ok()?.ip().to_string())
}

/// One long-lived `nvidia-smi` that prints every GPU each second. None on a node without one.
async fn gpu_child(children: Arc<Mutex<Children>>) {
    let bin = ["nvidia-smi", "/usr/lib/wsl/lib/nvidia-smi"].into_iter().find(|b| which(b));
    let Some(bin) = bin else { return };
    let child = Command::new(bin)
        .args(["--query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu", "--format=csv,noheader,nounits", "-lms", "1000"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn();
    let Ok(mut child) = child else { return };
    let Some(out) = child.stdout.take() else { return };
    let mut lines = BufReader::new(out).lines();
    // Each second prints one line per GPU from index 0: a new index 0 closes the last second.
    let mut batch: Vec<Value> = vec![];
    while let Ok(Some(line)) = lines.next_line().await {
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        let num = |i: usize| f.get(i).and_then(|x| x.parse::<f64>().ok());
        if f.first() == Some(&"0") && !batch.is_empty() {
            children.lock().unwrap_or_else(|p| p.into_inner()).gpus = Some(json!(std::mem::take(&mut batch)));
        }
        batch.push(json!({"name": f.get(1).copied().unwrap_or(""), "util": num(2), "mem_used": num(3).map(|m| m * 1048576.0),
                          "mem_total": num(4).map(|m| m * 1048576.0), "temp": num(5)}));
    }
}

fn which(bin: &str) -> bool {
    if bin.contains('/') {
        return Path::new(bin).exists();
    }
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// The counters a WSL node reads from Windows, which its own /proc does not see. Temperatures
/// come from LibreHardwareMonitor when install-windows-sensors.ps1 has put it on the host.
const WINDOWS_COUNTERS: &str = r#"Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class Dxgi {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  public struct Desc1 { [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Description; public uint VendorId, DeviceId, SubSysId, Revision; public UIntPtr Dedicated, DedicatedSystem, Shared; public uint LuidLow; public int LuidHigh; public uint Flags; }
  [ComImport, Guid("770aae78-f26f-4dba-a829-253c83d1b387"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IFactory1 { void A(); void B(); void C(); void D(); void E(); void F(); void G(); void H(); void I(); [PreserveSig] int EnumAdapters1(uint i, out IAdapter1 a); }
  [ComImport, Guid("29038f61-3839-4626-91fd-086879011a05"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IAdapter1 { void A(); void B(); void C(); void D(); void E(); void F(); void G(); [PreserveSig] int GetDesc1(out Desc1 d); }
  [DllImport("dxgi.dll")] static extern int CreateDXGIFactory1(ref Guid g, out IFactory1 f);
  public static Desc1[] List() {
    var g = typeof(IFactory1).GUID; IFactory1 f; var l = new List<Desc1>();
    if (CreateDXGIFactory1(ref g, out f) != 0) return l.ToArray();
    IAdapter1 a;
    for (uint i = 0; f.EnumAdapters1(i, out a) == 0; i++) { Desc1 d; if (a.GetDesc1(out d) == 0 && (d.Flags & 2) == 0) l.Add(d); }
    return l.ToArray();
  }
}
"@
$adapters = foreach ($d in [Dxgi]::List()) {
  $shared = $d.Dedicated.ToUInt64() -lt 1GB
  @{ name = $d.Description; luid = ('luid_0x{0:x8}_0x{1:x8}' -f $d.LuidHigh, $d.LuidLow); shared = $shared
     total = $(if ($shared) { $d.Shared.ToUInt64() } else { $d.Dedicated.ToUInt64() }) }
}
$c = '\Processor(_Total)\% Processor Time','\Memory\Available Bytes','\LogicalDisk(*)\Disk Read Bytes/sec','\LogicalDisk(*)\Disk Write Bytes/sec','\Network Interface(*)\Bytes Received/sec','\Network Interface(*)\Bytes Sent/sec','\GPU Engine(*engtype_3D)\Utilization Percentage','\GPU Adapter Memory(*)\Dedicated Usage','\GPU Adapter Memory(*)\Shared Usage'
$total = (Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory
try {
  Add-Type -Path "$env:ProgramData\awm\lhm\LibreHardwareMonitorLib.dll"
  $lhm = New-Object LibreHardwareMonitor.Hardware.Computer -Property @{ IsCpuEnabled = $true; IsGpuEnabled = $true }
  $lhm.Open()
  $probes = @(foreach ($h in $lhm.Hardware) { if ($h.HardwareType -ne 'GpuNvidia') {
    $h.Update()
    $t = @($h.Sensors | Where-Object { $_.SensorType -eq 'Temperature' -and $_.Name -match 'Tctl|Package|^GPU Core$' })
    if ($t) { @{ hw = $h; sensors = $t; cpu = $h.HardwareType -eq 'Cpu' } }
  } })
} catch { $probes = @() }
Get-Counter -Counter $c -Continuous -SampleInterval 1 -ErrorAction SilentlyContinue | ForEach-Object {
  $s = @{ 'mem_total' = $total }
  $gpu = @{}
  $temps = @{}
  try { foreach ($p in $probes) {
    $p.hw.Update()
    $t = ($p.sensors.Value | Measure-Object -Maximum).Maximum
    if ($t) { if ($p.cpu) { $s['cpu_temp'] = $t } else { $temps[$p.hw.Name] = $t } }
  } } catch {}
  foreach ($x in $_.CounterSamples) {
    $p = $x.Path.ToLower()
    if ($p -match '\\gpu (engine|adapter memory)\(.*(luid_0x[0-9a-f]+_0x[0-9a-f]+)') {
      $k = $Matches[2] + $(if ($p.EndsWith('dedicated usage')) { 'd' } elseif ($p.EndsWith('shared usage')) { 's' } else { 'u' })
      $gpu[$k] = $gpu[$k] + $x.CookedValue
    } else { $s[$x.Path] = $x.CookedValue }
  }
  $s['gpus'] = @(foreach ($a in $adapters) {
    $row = @{ name = $a.name; util = [math]::Min(100, [double]$gpu[$a.luid + 'u']); mem_total = $a.total
              mem_used = [double]$gpu[$a.luid + $(if ($a.shared) { 's' } else { 'd' })] }
    if ($temps.Contains($a.name)) { $row.temp = $temps[$a.name] }
    $row
  })
  [Console]::Out.WriteLine(($s | ConvertTo-Json -Compress)); [Console]::Out.Flush()
}"#;

/// One long-lived powershell.exe that prints the Windows counters each second. It dies with
/// the service.
async fn windows_child(children: Arc<Mutex<Children>>) {
    let bin = ["powershell.exe", "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe"].into_iter().find(|b| which(b));
    let Some(bin) = bin else { return };
    let child = Command::new(bin)
        .args(["-NoProfile", "-NonInteractive", "-Command", WINDOWS_COUNTERS])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn();
    let Ok(mut child) = child else { return };
    let Some(out) = child.stdout.take() else { return };
    let mut lines = BufReader::new(out).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            children.lock().unwrap_or_else(|p| p.into_inner()).windows = Some(v);
        }
    }
}

/// Fold one line of Windows counters into a sample: the whole machine's CPU, memory and network,
/// each drive's rates on its /mnt mount, the CPU temperature, and every display adapter. nvidia-smi's row stands for an
/// NVIDIA adapter of the same name, because it carries the temperature.
fn windows_into(s: &mut Value, w: &Value) {
    let Some(map) = w.as_object() else { return };
    let mut net = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for (path, v) in map {
        let Some(v) = v.as_f64() else { continue };
        let p = path.to_lowercase();
        let instance = p.split('(').nth(1).and_then(|x| x.split(')').next()).unwrap_or("");
        if p == "cpu_temp" {
            s["cpu_temp"] = json!((v * 10.0).round() / 10.0);
        } else if p.ends_with("\\% processor time") {
            s["cpu"] = json!((v * 10.0).round() / 10.0);
        } else if p.ends_with("\\available bytes") {
            if let Some(total) = map.get("mem_total").and_then(Value::as_f64) {
                s["mem"] = json!({"used": (total - v).max(0.0), "total": total});
            }
        } else if p.contains("\\logicaldisk(") && instance.len() == 2 && instance.ends_with(':') {
            let mount = format!("/mnt/{}", &instance[..1]);
            let key = if p.ends_with("read bytes/sec") { "read" } else { "write" };
            if let Some(d) = s["disks"].as_array_mut().and_then(|ds| ds.iter_mut().find(|d| d["mount"] == mount.as_str())) {
                d[key] = json!(v.round());
            }
        } else if p.contains("\\network interface(") {
            if p.ends_with("received/sec") { net.0 = net.0.max(v); net.2 += v } else { net.1 = net.1.max(v); net.3 += v }
        }
    }
    if net.2 + net.3 > 0.0 {
        let n = &mut s["net"];
        if !n.is_object() {
            *n = json!({});
        }
        n["down"] = json!(net.0.round());
        n["up"] = json!(net.1.round());
    }
    if let Some(adapters) = w["gpus"].as_array().filter(|a| !a.is_empty()) {
        let nvidia = s["gpus"].as_array().cloned().unwrap_or_default();
        let rows: Vec<Value> = adapters
            .iter()
            .map(|a| nvidia.iter().find(|n| n["name"] == a["name"]).cloned().unwrap_or_else(|| {
                let mut a = a.clone();
                a["util"] = json!((a["util"].as_f64().unwrap_or(0.0) * 10.0).round() / 10.0);
                a
            }))
            .collect();
        s["gpus"] = json!(rows);
    }
}

// -- the alcor side ---------------------------------------------------------------------------------

#[derive(Default)]
struct Watched {
    ring: VecDeque<Value>,
    ssh: Option<Value>,
    viewers: usize,
    asked: Option<Instant>,
}

impl Watched {
    fn wanted(&self) -> bool {
        self.viewers > 0 || self.asked.is_some_and(|a| a.elapsed() < WATCH_FOR)
    }

    fn have(&self) -> f64 {
        self.ring.back().map(ts).unwrap_or(0.0)
    }
}

/// alcor's side: each node's last samples, who watches it, and the waits on both.
#[derive(Default)]
pub struct Desk {
    nodes: Mutex<HashMap<String, Watched>>,
    asked: Notify,
    arrived: Notify,
}

impl Desk {
    fn with<R>(&self, node: &str, f: impl FnOnce(&mut Watched) -> R) -> R {
        let mut nodes = self.nodes.lock().unwrap_or_else(|p| p.into_inner());
        f(nodes.entry(node.to_string()).or_default())
    }

    /// Every node's held samples at once, for a page coming on screen. Each node counts as asked,
    /// so its held sync returns and it starts sending.
    pub fn ask_all(&self) -> Value {
        let nodes: Map<String, Value> = {
            let mut nodes = self.nodes.lock().unwrap_or_else(|p| p.into_inner());
            nodes
                .iter_mut()
                .map(|(name, w)| {
                    w.asked = Some(Instant::now());
                    (name.clone(), json!({"samples": w.ring, "ssh": w.ssh}))
                })
                .collect()
        };
        self.asked.notify_waiters();
        json!({"nodes": nodes})
    }

    /// A node's sync: keep its new samples, then answer once someone watches it, or after [`HOLD`].
    pub async fn sync(&self, node: &str, samples: Vec<Value>, ssh: Option<Value>, hold: Duration) -> Value {
        let added = self.with(node, |w| {
            let have = w.have();
            let mut added = false;
            for s in samples.into_iter().filter(|s| ts(s) > have) {
                if w.ring.len() == RING {
                    w.ring.pop_front();
                }
                w.ring.push_back(s);
                added = true;
            }
            if ssh.is_some() {
                w.ssh = ssh;
            }
            added
        });
        if added {
            self.arrived.notify_waiters();
        }
        let deadline = tokio::time::Instant::now() + hold;
        loop {
            let asked = self.asked.notified();
            tokio::pin!(asked);
            asked.as_mut().enable();
            let (want, have) = self.with(node, |w| (w.wanted(), w.have()));
            if want || tokio::time::Instant::now() >= deadline {
                return json!({"want": want, "have": have});
            }
            if tokio::time::timeout_at(deadline, asked).await.is_err() {
                return json!({"want": false, "have": have});
            }
        }
    }

    /// A viewer's ask: the node's samples after `after`, waiting up to `wait` for the first one.
    pub async fn ask(&self, node: &str, after: f64, wait: Duration) -> Value {
        self.with(node, |w| {
            w.viewers += 1;
            w.asked = Some(Instant::now());
        });
        self.asked.notify_waiters();
        let deadline = tokio::time::Instant::now() + wait;
        let out = loop {
            let arrived = self.arrived.notified();
            tokio::pin!(arrived);
            arrived.as_mut().enable();
            let got = self.with(node, |w| (self::after(&w.ring, after), w.ssh.clone()));
            if !got.0.is_empty() || tokio::time::timeout_at(deadline, arrived).await.is_err() {
                break got;
            }
        };
        self.with(node, |w| {
            w.viewers -= 1;
            w.asked = Some(Instant::now());
        });
        json!({"node": node, "samples": out.0, "ssh": out.1})
    }
}

/// The `metrics_sync` verb: only the node itself syncs, as only it reports.
pub async fn sync_verb(desk: &Desk, swarm: Option<&str>, c: &Call) -> Result<Value, VerbError> {
    let theirs: String = c.req("swarm")?;
    if swarm != Some(theirs.as_str()) {
        return Err(VerbError::permission(format!("swarm {theirs:?} is not this roster's swarm")));
    }
    let node = awm_plugin_sdk::config::label(&c.req::<String>("node")?);
    let from = awm_plugin_sdk::config::label(c.caller.origin.as_deref().unwrap_or(&c.caller.node));
    if !from.is_empty() && from != node {
        return Err(VerbError::permission(format!("metrics for {node} must come from {node}, not {from}")));
    }
    let samples: Vec<Value> = c.arg("samples")?.unwrap_or_default();
    Ok(desk.sync(&node, samples.into_iter().take(RING).collect(), c.arg("ssh")?, HOLD).await)
}

/// Whether a call may read the page's figures: a plugin of this node, or Houston's plugin from another.
/// The verbs that serve a page are public in the manifest, so this is the whole gate.
/// A plugin of this node, or Houston from another node: never an agent.
pub fn serves_pages(c: &Call) -> bool {
    match c.caller_plugin() {
        Some("houston") if c.remote() => c.caller.session.is_none(),
        Some(_) => !c.remote() && c.caller.node == c.ctx.env().node,
        None => false,
    }
}

/// The `metrics` verb: for a plugin on this node, as operations serves the page, and for Houston.
pub async fn ask_verb(desk: &Desk, c: &Call) -> Result<Value, VerbError> {
    if !serves_pages(c) {
        return Err(VerbError::permission("metrics answers this node's own plugins and houston only"));
    }
    let Some(node) = c.arg::<String>("node")? else { return Ok(desk.ask_all()) };
    let node = awm_plugin_sdk::config::label(&node);
    let after = c.arg::<f64>("after")?.unwrap_or(0.0);
    let wait = c.arg::<f64>("wait_s")?.unwrap_or(0.0).clamp(0.0, 25.0);
    Ok(desk.ask(&node, after, Duration::from_secs_f64(wait)).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: f64) -> Value {
        json!({"ts": t, "cpu": 1.0})
    }

    #[tokio::test(start_paused = true)]
    async fn a_node_sends_samples_only_while_someone_watches() {
        let desk = Arc::new(Desk::default());
        let idle = desk.sync("lyra", vec![], None, HOLD).await;
        assert_eq!(idle, json!({"want": false, "have": 0.0}), "no viewer: the hold runs out");

        let d = desk.clone();
        let held = tokio::spawn(async move { d.sync("lyra", vec![], None, HOLD).await });
        tokio::task::yield_now().await;
        let d = desk.clone();
        let viewer = tokio::spawn(async move { d.ask("lyra", 0.0, Duration::from_secs(25)).await });
        assert_eq!(held.await.unwrap()["want"], true, "an ask releases the node's held sync at once");
        let got = desk.sync("lyra", vec![s(1.0), s(2.0)], Some(json!({"fir": {"status": "connected"}})), HOLD).await;
        assert_eq!(got, json!({"want": true, "have": 2.0}));
        let seen = viewer.await.unwrap();
        assert_eq!(seen["samples"].as_array().unwrap().len(), 2);
        assert_eq!(seen["ssh"]["fir"]["status"], "connected");

        let again = desk.ask("lyra", 2.0, Duration::ZERO).await;
        assert!(again["samples"].as_array().unwrap().is_empty(), "the next ask starts after the last sample it saw");
        desk.sync("lyra", vec![s(2.0), s(3.0)], None, Duration::ZERO).await;
        assert_eq!(desk.ask("lyra", 2.0, Duration::ZERO).await["samples"], json!([s(3.0)]), "a sample already held is not kept twice");
        tokio::time::advance(WATCH_FOR + Duration::from_secs(1)).await;
        assert_eq!(desk.sync("lyra", vec![], None, Duration::ZERO).await["want"], false, "the viewer left");

        let d = desk.clone();
        let held = tokio::spawn(async move { d.sync("lyra", vec![], None, HOLD).await });
        tokio::task::yield_now().await;
        assert_eq!(desk.ask_all()["nodes"]["lyra"]["samples"], json!([s(1.0), s(2.0), s(3.0)]), "a page coming on screen gets every node's held samples in one answer");
        assert_eq!(held.await.unwrap()["want"], true, "and the node starts sending");
    }

    #[test]
    fn windows_counters_fill_the_whole_machine_and_each_drive() {
        let mut s = json!({"ts": 1.0, "cpu": 3.0, "disks": [{"mount": "/mnt/c", "used": 1, "total": 2}], "net": {"iface": "eth0"}});
        let w = json!({"mem_total": 1000.0, "cpu_temp": 57.75, "\\\\capella\\processor(_total)\\% processor time": 42.04,
                       "\\\\capella\\memory\\available bytes": 400.0,
                       "\\\\capella\\logicaldisk(c:)\\disk read bytes/sec": 10.4, "\\\\capella\\logicaldisk(_total)\\disk read bytes/sec": 99.0,
                       "\\\\capella\\network interface(wi-fi)\\bytes received/sec": 7.0,
                       "gpus": [{"name": "NVIDIA GeForce RTX 3060 Ti", "util": 1.0, "mem_used": 1.0, "mem_total": 8.0},
                                {"name": "AMD Radeon RX 6900 XT", "util": 42.54, "mem_used": 3.0, "mem_total": 16.0, "temp": 52.0}]});
        s["gpus"] = json!([{"name": "NVIDIA GeForce RTX 3060 Ti", "util": 5.0, "temp": 38.0}]);
        windows_into(&mut s, &w);
        assert_eq!((s["cpu"].clone(), s["mem"]["used"].clone(), s["cpu_temp"].clone()), (json!(42.0), json!(600.0), json!(57.8)));
        assert_eq!((s["disks"][0]["read"].clone(), s["net"]["down"].clone()), (json!(10.0), json!(7.0)));
        assert_eq!(s["gpus"][0]["temp"], 38.0, "nvidia-smi's row stands for its adapter");
        assert_eq!((s["gpus"][1]["util"].clone(), s["gpus"][1]["mem_total"].clone()), (json!(42.5), json!(16.0)), "an adapter nvidia-smi misses still shows");
        assert_eq!(s["gpus"][1]["temp"], 52.0, "with the temperature the Windows probe read");
    }

    #[test]
    fn a_sample_reads_this_machine() {
        let mut p = Probe::default();
        p.sample(1.0, None, None);
        let s = p.sample(2.0, None, None);
        assert!(s["mem"]["total"].as_u64().unwrap() > 0 && s["cpu"].is_number() && s["disks"].is_array(), "{s}");
    }
}
