//! The jobs' cron, parsed as Python's `awm.config.cron` did, and dvc's timers built from a
//! job row.

use std::collections::BTreeSet;

use awm_plugin_dvc::timers;

use crate::common;
use awm_plugin_dvc::cron::{parse, to_on_calendar};
use awm_plugin_dvc::jobs::{spec_for, CACHE_SYNC, JOBS, WORKSPACE_BACKUP};
use awm_plugin_dvc::runs::Row;
use chrono::{Local, TimeZone};
use serde_json::{json, Value};

fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> f64 {
    Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp() as f64
}

fn set(v: &[u32]) -> BTreeSet<u32> {
    v.iter().copied().collect()
}

// -- parsing --------------------------------------------------------------------------------

#[test]
fn steps_ranges_and_lists_expand_to_value_sets() {
    let c = parse("*/15 9-11 1,15,31 10-12/2 1-5").unwrap();
    assert_eq!(c.sets[0], set(&[0, 15, 30, 45]));
    assert_eq!(c.sets[1], set(&[9, 10, 11]));
    assert_eq!(c.sets[2], set(&[1, 15, 31]));
    assert_eq!(c.sets[3], set(&[10, 12]));
    assert_eq!(c.sets[4], set(&[1, 2, 3, 4, 5]));
    let star = parse("* * * * *").unwrap();
    assert_eq!((star.sets[0].len(), star.sets[1].len()), (60, 24));
    assert_eq!(star.sets[2], (1..=31).collect());
    assert_eq!(star.sets[4], (0..=6).collect());
    assert_eq!(parse("0-10/5,30,50-52 * * * *").unwrap().sets[0], set(&[0, 5, 10, 30, 50, 51, 52]));
    for j in &JOBS {
        parse(j.cron).unwrap();
        to_on_calendar(j.cron).unwrap();
    }
}

#[test]
fn a_malformed_spec_raises_rather_than_being_quietly_ignored() {
    for spec in ["", "   ", "0 4 * *", "0 4 * * * *", "nonsense", "60 4 * * *", "@every 0m", "@every 5d", "@every 5m"] {
        assert!(parse(spec).is_err(), "{spec:?} parsed");
    }
    for spec in ["0 24 * * *", "0 0 0 * *", "0 0 32 * *", "0 0 * 13 *", "0 0 * * 7", "0-60 * * * *"] {
        assert!(parse(spec).unwrap_err().0.contains("out of"), "{spec:?}");
    }
    for (spec, why) in [("*/0 * * * *", "bad step"), ("1-x * * * *", "bad range"), ("5-1 * * * *", "out of"), ("mon * * * *", "unrecognised"), ("1,,2 * * * *", "empty")] {
        assert!(parse(spec).unwrap_err().0.contains(why), "{spec:?}");
    }
    assert!(parse("0 0 31 2 *").unwrap_err().0.contains("within a year"), "an unsatisfiable cron errors rather than looping");
}

// -- next_due -------------------------------------------------------------------------------

#[test]
fn a_daily_cron_lands_on_the_next_occurrence() {
    assert_eq!(parse("0 4 * * *").unwrap().next_due(at(2026, 8, 13, 5, 0)).unwrap(), at(2026, 8, 14, 4, 0));
    assert_eq!(parse("30 5 * * *").unwrap().next_due(at(2026, 8, 13, 4, 15)).unwrap(), at(2026, 8, 13, 5, 30));
    let now = at(2026, 8, 13, 4, 0);
    assert!(parse("0 4 * * *").unwrap().next_due(now).unwrap() > now, "a fire cannot refire itself");
}

#[test]
fn day_of_month_and_day_of_week_are_ored_when_both_are_restricted() {
    // Saturday 2026-11-07. The 10th is a Tuesday; the next Monday is the 9th.
    let sat = at(2026, 11, 7, 0, 0);
    let c = parse("0 0 10 * 1").unwrap();
    let first = c.next_due(sat).unwrap();
    assert_eq!(first, at(2026, 11, 9, 0, 0));
    let second = c.next_due(first).unwrap();
    assert_eq!(second, at(2026, 11, 10, 0, 0));
    assert_eq!(c.next_due(second).unwrap(), at(2026, 11, 16, 0, 0));
    assert_eq!(parse("0 0 10 * *").unwrap().next_due(sat).unwrap(), at(2026, 11, 10, 0, 0));
    assert_eq!(parse("0 0 * * 1").unwrap().next_due(sat).unwrap(), at(2026, 11, 9, 0, 0));
    // `*/1` is not the literal `*`, so the day field counts as restricted, as Python reads it.
    assert_eq!(parse("0 3 */1 * 0").unwrap().next_due(sat).unwrap(), at(2026, 11, 7, 3, 0));
}

// -- the timers: dvc's systemd units from a job row ----------------------------------------

fn row(v: Value) -> Row {
    v.as_object().unwrap().clone()
}

#[test]
fn a_timer_fire_runs_once_per_slot_and_only_inside_its_catch_up_window() {
    let r = |last: f64| row(json!({"name": CACHE_SYNC, "cron": "0 4 * * *", "enabled": 1, "catchup_window_s": 72000, "last_fire_at": last}));
    let slot = at(2026, 12, 13, 4, 0);
    assert_eq!(parse("0 4 * * *").unwrap().prev_due(slot + 59.0).unwrap(), slot);

    assert_eq!(timers::fire_guard(&r(at(2026, 12, 12, 4, 0) + 41.0), slot + 30.0).unwrap(), None, "the jittered fire of a new slot runs");
    assert!(timers::fire_guard(&r(slot + 30.0), slot + 45.0).unwrap().unwrap().contains("already ran"), "a second fire of one slot");
    assert_eq!(timers::fire_guard(&r(0.0), slot + 19.0 * 3600.0).unwrap(), None, "a node that slept runs the slot at wake");
    assert!(timers::fire_guard(&r(0.0), slot + 21.0 * 3600.0).unwrap().unwrap().contains("catch-up window"), "but not past the window");
    assert!(timers::fire_guard(&row(json!({"cron": "not a cron"})), slot).is_err());
}

#[test]
fn an_enabled_row_gets_a_timer_and_a_disabled_or_unconfigured_one_loses_it() {
    let (_t, dir) = common::tempdir();
    static LOG: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> = std::sync::OnceLock::new();
    fn ctl(args: &[&str]) -> Result<(), String> {
        LOG.get_or_init(Default::default).lock().unwrap().push(args.join(" "));
        Ok(())
    }
    let spec = spec_for(CACHE_SYNC).unwrap();
    let on = row(json!({"name": CACHE_SYNC, "cron": "15 2 * * *", "enabled": 1, "catchup_window_s": 72000}));

    assert_eq!(timers::sync_one(&dir, spec, &on, None, ctl), json!({"installed": true, "timer": "*-*-* 02:15:00"}));
    let timer = std::fs::read_to_string(dir.join("awm-dvc-cache-sync.timer")).unwrap();
    assert!(timer.contains("OnCalendar=*-*-* 02:15:00\nPersistent=true\nRandomizedDelaySec=60\n"), "{timer}");
    let service = std::fs::read_to_string(dir.join("awm-dvc-cache-sync.service")).unwrap();
    assert!(service.contains("ExecStart=/bin/bash -lc 'awm gateway sync --trigger timer'"), "{service}");
    let backup = timers::service_text(spec_for(WORKSPACE_BACKUP).unwrap());
    assert!(backup.contains("'awm gateway backup_run --job workspace_backup --trigger timer'"), "{backup}");
    assert_eq!(timers::installed(&dir)[CACHE_SYNC], true);

    let off = row(json!({"name": CACHE_SYNC, "cron": "15 2 * * *", "enabled": 0}));
    assert_eq!(timers::sync_one(&dir, spec, &off, None, ctl), json!({"installed": false, "disabled": true}));
    assert!(!dir.join("awm-dvc-cache-sync.timer").exists() && !dir.join("awm-dvc-cache-sync.service").exists());
    timers::sync_one(&dir, spec, &on, None, ctl);
    assert_eq!(timers::sync_one(&dir, spec, &on, Some("no dvc.toml"), ctl), json!({"installed": false, "unconfigured": "no dvc.toml"}));
    assert_eq!(timers::installed(&dir)[CACHE_SYNC], false);
    assert_eq!(
        LOG.get().unwrap().lock().unwrap().clone(),
        [
            "daemon-reload", "enable --now awm-dvc-cache-sync.timer",
            "disable --now awm-dvc-cache-sync.timer", "daemon-reload",
            "daemon-reload", "enable --now awm-dvc-cache-sync.timer",
            "disable --now awm-dvc-cache-sync.timer", "daemon-reload",
        ]
    );
    assert!(timers::sync_one(&dir, spec, &row(json!({"name": CACHE_SYNC, "cron": "0 4 1 * 1", "enabled": 1})), None, ctl)["error"].as_str().unwrap().contains("both"));
}

#[test]
fn only_a_timer_run_that_goes_wrong_pages() {
    let ev = |trigger: &str, status: &str| json!({"job": CACHE_SYNC, "trigger": trigger, "status": status, "message": "boom"});
    for status in ["failed", "error", "stalled"] {
        assert!(timers::alarm(&ev("timer", status)).unwrap().contains(status));
    }
    assert_eq!(timers::alarm(&ev("timer", "succeeded")), None);
    assert_eq!(timers::alarm(&ev("manual", "failed")), None);
}
