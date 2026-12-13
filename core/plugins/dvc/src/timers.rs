//! dvc's own clock: one systemd user timer per enabled job, kept in step with the job's
//! `dvc_jobs` row. The timer's service runs the job's gateway verb with `trigger: timer`, and
//! [`fire_guard`] there refuses a slot already served and one older than the job's catch-up
//! window. `Persistent=true` lets a node that slept through a slot run it at wake, and the
//! guard bounds how late that may be.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::cron::{self, CronError};
use crate::jobs::{JobSpec, JOBS};
use crate::runs::Row;

pub const JITTER_S: i64 = 60;
/// The trigger a timer's call carries, and its run rows record.
pub const TIMER: &str = "timer";

/// `systemctl --user` with these arguments.
pub type Systemctl = fn(&[&str]) -> Result<(), String>;

pub fn live_systemctl(args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new("systemctl").arg("--user").args(args).output().map_err(|e| format!("systemctl: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!("systemctl --user {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
}

/// Where the user's systemd units live.
pub fn unit_dir() -> PathBuf {
    let home = || PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
    config.join("systemd").join("user")
}

/// The job's unit name, without its suffix.
pub fn unit(spec: &JobSpec) -> String {
    format!("awm-dvc-{}", spec.name.replace('_', "-"))
}

pub fn timer_text(spec: &JobSpec, on_calendar: &str) -> String {
    format!(
        "# Written by the dvc plugin from its dvc_jobs row. Change it with `awm gateway backup_schedule`.\n\
         [Unit]\nDescription=awm dvc {name}\n\n[Timer]\nOnCalendar={on_calendar}\nPersistent=true\nRandomizedDelaySec={JITTER_S}\n\n\
         [Install]\nWantedBy=timers.target\n",
        name = spec.name
    )
}

pub fn service_text(spec: &JobSpec) -> String {
    format!(
        "# Written by the dvc plugin.\n[Unit]\nDescription=awm dvc {name}: submit the job through the gateway\n\n\
         [Service]\nType=oneshot\nExecStart=/bin/bash -lc 'awm {call} --trigger {TIMER}'\n",
        name = spec.name,
        call = spec.timer_call
    )
}

/// Why a timer's fire of this job must not run now, or None when it should.
pub fn fire_guard(row: &Row, now: f64) -> Result<Option<String>, CronError> {
    let spec = row.get("cron").and_then(Value::as_str).unwrap_or("");
    let slot = cron::parse(spec)?.prev_due(now)?;
    let last = row.get("last_fire_at").and_then(Value::as_f64).unwrap_or(0.0);
    if last >= slot {
        return Ok(Some(format!("the {} slot already ran at {}", crate::iso(slot), crate::iso(last))));
    }
    let window = row.get("catchup_window_s").and_then(Value::as_i64).unwrap_or(0).max(JITTER_S) as f64;
    if now - slot > window {
        return Ok(Some(format!("the {} slot is past its {window:.0} s catch-up window; the next slot runs", crate::iso(slot))));
    }
    Ok(None)
}

/// Install each enabled job's timer and remove every other one. `unconfigured` is why this
/// node cannot run a backup, such as a missing dvc.toml: then no job gets a timer, since each
/// fire would fail and page. Returns one line per job.
pub fn sync_all(dir: &Path, rows: &[Row], unconfigured: Option<&str>, ctl: Systemctl) -> Value {
    let mut out = serde_json::Map::new();
    for spec in &JOBS {
        let row = rows.iter().find(|r| r.get("name").and_then(Value::as_str) == Some(spec.name)).cloned().unwrap_or_default();
        out.insert(spec.name.into(), sync_one(dir, spec, &row, unconfigured, ctl));
    }
    Value::Object(out)
}

pub fn sync_one(dir: &Path, spec: &JobSpec, row: &Row, unconfigured: Option<&str>, ctl: Systemctl) -> Value {
    let enabled = row.get("enabled").and_then(Value::as_i64).unwrap_or(0) != 0;
    let timer = dir.join(format!("{}.timer", unit(spec)));
    let service = dir.join(format!("{}.service", unit(spec)));
    if !enabled || unconfigured.is_some() {
        let mut v = match remove(spec, &timer, &service, ctl) {
            Ok(()) => json!({"installed": false}),
            Err(e) => json!({"installed": timer.exists(), "error": e}),
        };
        match unconfigured {
            Some(why) => v["unconfigured"] = json!(why),
            None => v["disabled"] = json!(true),
        }
        return v;
    }
    let on_calendar = match cron::to_on_calendar(row.get("cron").and_then(Value::as_str).unwrap_or(spec.cron)) {
        Ok(c) => c,
        Err(e) => return json!({"installed": timer.exists(), "error": e.0}),
    };
    match install(spec, dir, &timer, &service, &on_calendar, ctl) {
        Ok(()) => json!({"installed": true, "timer": on_calendar}),
        Err(e) => json!({"installed": false, "error": e}),
    }
}

fn install(spec: &JobSpec, dir: &Path, timer: &Path, service: &Path, on_calendar: &str, ctl: Systemctl) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (path, text) in [(service, service_text(spec)), (timer, timer_text(spec, on_calendar))] {
        if std::fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    ctl(&["daemon-reload"])?;
    ctl(&["enable", "--now", &format!("{}.timer", unit(spec))])
}

fn remove(spec: &JobSpec, timer: &Path, service: &Path, ctl: Systemctl) -> Result<(), String> {
    if !timer.exists() && !service.exists() {
        return Ok(());
    }
    ctl(&["disable", "--now", &format!("{}.timer", unit(spec))])?;
    for path in [timer, service] {
        if path.exists() {
            std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    ctl(&["daemon-reload"])
}

/// Which jobs hold an installed timer.
pub fn installed(dir: &Path) -> BTreeMap<&'static str, bool> {
    JOBS.iter().map(|s| (s.name, dir.join(format!("{}.timer", unit(s))).exists())).collect()
}

/// The page a timer run's `job.status` event calls for: a failure, an error or a stall.
pub fn alarm(event: &Value) -> Option<String> {
    let status = event.get("status").and_then(Value::as_str)?;
    if event.get("trigger").and_then(Value::as_str) != Some(TIMER) || !matches!(status, "failed" | "error" | "stalled") {
        return None;
    }
    let job = event.get("job").and_then(Value::as_str).unwrap_or("?");
    let message = event.get("message").and_then(Value::as_str).unwrap_or("");
    Some(format!("the scheduled dvc {job} run {status}: {message}. Read `awm gateway backups --job {job}` on this node."))
}
