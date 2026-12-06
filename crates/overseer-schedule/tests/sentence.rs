//! The plain-language sentence, as exact strings.

mod common;
use common::*;
use overseer_schedule::sentence::{jitter_phrase, minutes_phrase, sentence, zone_label};
use serde_json::{Value, json};

fn s(d: &Value, label: &str) -> String {
    sentence(&parse(d), label)
}

fn plain(rule: Value) -> Value {
    doc(rule)
}

const PLAN_ONLY: &str = "It only checks for updates and changes nothing.";
const MISSED_DEFAULT: &str = "If the server was off, it catches up once, within 3 hours, whenever that is.";

#[test]
fn when_part_for_every_rule() {
    let tail = |d: &Value| {
        s(d, "UTC")
            .replace(PLAN_ONLY, "")
            .replace("If the server was off, it catches up once, inside the window, within 3 hours.", "")
            .replace("If the server was off, it catches up once, within 3 hours.", "")
            .trim()
            .to_string()
    };
    assert_eq!(tail(&plain(json!({"kind":"daily","at":["03:30"]}))), "Every day at 03:30, UTC.");
    assert_eq!(tail(&plain(json!({"kind":"daily","at":["03:30","15:30"]}))), "Every day at 03:30 and 15:30, UTC.");
    assert_eq!(tail(&plain(json!({"kind":"daily","at":["03:30","11:30","19:30"]}))), "Every day at 03:30, 11:30 and 19:30, UTC.");
    assert_eq!(tail(&plain(json!({"kind":"weekly","on":["tue","thu"],"at":["03:30"]}))), "Every Tuesday and Thursday at 03:30, UTC.");
    assert_eq!(
        tail(&plain(json!({"kind":"weekly","on":["mon","wed","fri"],"at":["03:30"]}))),
        "Every Monday, Wednesday and Friday at 03:30, UTC."
    );
    assert_eq!(
        tail(&plain(json!({"kind":"weekly","on":["mon","tue","wed","thu","fri","sat","sun"],"at":["03:30"]}))),
        "Every day at 03:30, UTC."
    );
    assert_eq!(
        tail(&plain(json!({"kind":"monthly","days":[1,15,"last"],"at":["04:00"]}))),
        "On the 1st, 15th and last day of every month at 04:00, UTC."
    );
    assert_eq!(
        tail(&plain(json!({"kind":"monthly","days":[2,3,21,22],"at":["04:00"]}))),
        "On the 2nd, 3rd, 21st and 22nd of every month at 04:00, UTC."
    );
    assert_eq!(tail(&plain(json!({"kind":"monthly","days":["last"],"at":["04:00"]}))), "On the last day of every month at 04:00, UTC.");
    assert_eq!(
        tail(&plain(json!({"kind":"monthly","nth":1,"weekday":"sun","at":["05:00"]}))),
        "On the first Sunday of every month at 05:00, UTC."
    );
    assert_eq!(
        tail(&plain(json!({"kind":"monthly","nth":"last","weekday":"fri","at":["05:00"]}))),
        "On the last Friday of every month at 05:00, UTC."
    );
    assert_eq!(
        tail(&plain(json!({"kind":"monthly","nth":3,"weekday":"wed","at":["05:00"]}))),
        "On the third Wednesday of every month at 05:00, UTC."
    );
    assert_eq!(
        tail(&plain(json!({"kind":"once","on":"2026-12-24","at":["22:00"]}))),
        "One time only, on Thursday 24 December 2026 at 22:00, UTC."
    );
}

#[test]
fn interval_wording_and_jitter() {
    let mut d = plain(json!({"kind":"interval","every_minutes":360,"anchor":"2026-03-07T22:00"}));
    set_when(&mut d, "tz", json!("America/Chicago"));
    set_when(&mut d, "jitter_secs", json!(600));
    assert!(
        s(&d, "America/Chicago")
            .starts_with("Every 6 hours, starting 7 March 2026 at 22:00 (each run up to 10 minutes later), America/Chicago.")
    );
    for (m, want) in [
        (60, "Every hour"),
        (1440, "Every day"),
        (10_080, "Every week"),
        (90, "Every 90 minutes"),
        (2880, "Every 2 days"),
        (120, "Every 2 hours"),
    ] {
        let d = plain(json!({"kind":"interval","every_minutes":m,"anchor":"2026-03-07T22:00"}));
        assert!(s(&d, "UTC").starts_with(&format!("{want}, starting 7 March 2026 at 22:00, UTC.")), "{m}: {}", s(&d, "UTC"));
    }
}

#[test]
fn jitter_phrases() {
    for (secs, want) in [
        (45, "45 seconds"),
        (1, "1 second"),
        (1200, "20 minutes"),
        (3600, "1 hour"),
        (21_600, "6 hours"),
        (5400, "90 minutes"),
        (60, "1 minute"),
    ] {
        assert_eq!(jitter_phrase(secs), want);
    }
    assert_eq!(minutes_phrase(120), "2 hours");
    assert_eq!(minutes_phrase(180), "3 hours");
    assert_eq!(minutes_phrase(90), "90 minutes");
    assert_eq!(minutes_phrase(60), "1 hour");
    assert_eq!(minutes_phrase(15), "15 minutes");
}

#[test]
fn what_runs() {
    let with = |steps: Value, extra: Value| {
        let mut d = plain(json!({"kind":"daily","at":["03:30"]}));
        d["steps"] = steps;
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            d[k] = v;
        }
        set_when(&mut d, "window", json!({"from":"02:00","to":"05:00"}));
        s(&d, "UTC")
    };
    assert!(with(json!([{"kind":"plan"}]), json!({})).contains(PLAN_ONLY));
    assert!(with(json!([{"kind":"apply"}]), json!({})).contains(" It installs updates. "));
    assert!(
        with(json!([{"kind":"apply","options":{"safe_upgrade":true,"skip":["snap-prune"]}}]), json!({}))
            .contains(" It installs updates (safe upgrade, skip snap-prune). ")
    );
    assert!(with(json!([{"kind":"apply","options":{"autoclean":true}}]), json!({})).contains(" It installs updates (autoclean). "));
    assert!(
        with(json!([{"kind":"plan"},{"kind":"apply"}]), json!({})).contains(" It checks for updates (read-only) and installs updates. ")
    );
    for (n, phrase) in [(1, "at most once a week"), (2, "at most twice a week"), (3, "at most 3 times a week")] {
        let t = with(json!([{"kind":"apply"},{"kind":"restart_services"},{"kind":"reboot"}]), json!({"limits":{"max_reboots_per_7d":n}}));
        assert!(
            t.contains(&format!(" It installs updates, restarts services that run old code, and reboots only if a reboot is advised and nothing is busy, {phrase}. ")),
            "{t}"
        );
    }
    assert!(with(json!([{"kind":"task","id":"start-vms"}]), json!({})).contains(" It runs the saved task start-vms. "));
}

#[test]
fn missed_part() {
    let mk = |mode: &str, window: bool, delay: u32| {
        let mut d = plain(json!({"kind":"daily","at":["03:30"]}));
        d["missed"] = json!({"mode": mode});
        d["limits"] = json!({"max_start_delay_minutes": delay});
        if window {
            set_when(&mut d, "window", json!({"from":"02:00","to":"05:00"}));
        }
        s(&d, "UTC")
    };
    assert!(mk("skip", true, 180).contains("If the server was off, it does not catch up."));
    assert!(mk("run_once_in_window", true, 180).contains("If the server was off, it catches up once, inside the window, within 3 hours."));
    assert!(mk("run_once_in_window", false, 180).contains("If the server was off, it catches up once, within 3 hours."));
    assert!(mk("run_once", false, 180).contains(MISSED_DEFAULT));
    // The effective catch-up is the smaller of the grace (180) and the longest start delay.
    assert!(mk("run_once_in_window", true, 120).contains("within 2 hours."));
    assert!(mk("run_once_in_window", true, 90).contains("within 90 minutes."));
}

#[test]
fn blackout_ranges() {
    let with = |list: Value| {
        let mut d = plain(json!({"kind":"daily","at":["03:30"]}));
        set_when(&mut d, "blackouts", list);
        s(&d, "UTC")
    };
    let b = |f: &str, t: &str| json!({"from":f,"to":t});
    assert!(with(json!([b("2026-12-24", "2026-12-26")])).ends_with(" Skips 24 to 26 December."));
    assert!(with(json!([b("2026-12-24", "2026-12-24")])).ends_with(" Skips 24 December."));
    assert!(with(json!([b("2026-12-30", "2027-01-02")])).ends_with(" Skips 30 December 2026 to 2 January 2027."));
    assert!(with(json!([b("2026-11-30", "2026-12-02")])).ends_with(" Skips 30 November to 2 December."));
    assert!(
        with(json!([b("2026-12-24", "2026-12-26"), b("2027-01-05", "2027-01-05")])).ends_with(" Skips 24 to 26 December and 5 January.")
    );
    let many: Vec<Value> = (1..=6).map(|i| b(&format!("2027-0{i}-10"), &format!("2027-0{i}-11"))).collect();
    assert!(with(Value::Array(many)).ends_with(" Skips 6 date ranges."));
    let five: Vec<Value> = (1..=5).map(|i| b(&format!("2027-0{i}-10"), &format!("2027-0{i}-11"))).collect();
    assert!(
        with(Value::Array(five)).ends_with(" Skips 10 to 11 January, 10 to 11 February, 10 to 11 March, 10 to 11 April and 10 to 11 May.")
    );
    assert!(!with(json!([])).contains("Skips"));
}

fn design_example(delay: u32) -> Value {
    let mut d = doc(json!({"kind":"weekly","on":["tue","thu"],"at":["03:30"]}));
    set_when(&mut d, "tz", json!("America/Chicago"));
    set_when(&mut d, "jitter_secs", json!(1200));
    set_when(&mut d, "window", json!({"from":"02:00","to":"05:00"}));
    set_when(&mut d, "blackouts", json!([{"from":"2026-12-24","to":"2026-12-26","why":"holiday freeze"}]));
    d["steps"] = json!([{"kind":"apply"},{"kind":"restart_services","on_refused":"continue"},{"kind":"reboot"}]);
    d["limits"] = json!({"max_start_delay_minutes": delay, "max_reboots_per_7d": 1});
    d
}

#[test]
fn the_design_example_as_one_golden_string() {
    let head = "Every Tuesday and Thursday around 03:30 (up to 20 minutes later), America/Chicago, only between 02:00 and 05:00. It installs updates, restarts services that run old code, and reboots only if a reboot is advised and nothing is busy, at most once a week. If the server was off, it catches up once, inside the window, within";
    assert_eq!(s(&design_example(120), "America/Chicago"), format!("{head} 2 hours. Skips 24 to 26 December."));
    // With the default longest start delay (180, owner decision 2026-12-06) the design's "3 hours" holds.
    assert_eq!(s(&design_example(180), "America/Chicago"), format!("{head} 3 hours. Skips 24 to 26 December."));
    let p = run_preview(&bundled(), &design_example(180), NOW, None, 3);
    assert_eq!(p.sentence.as_deref(), Some(format!("{head} 3 hours. Skips 24 to 26 December.").as_str()));
}

#[test]
fn the_host_zone_label() {
    assert_eq!(zone_label("host", Some("Europe/London")), "this server's time zone (Europe/London)");
    assert_eq!(zone_label("host", None), "this server's time zone");
    assert_eq!(zone_label("America/Chicago", Some("America/Chicago")), "America/Chicago");
    assert_eq!(zone_label("UTC", Some("UTC")), "UTC");
}
