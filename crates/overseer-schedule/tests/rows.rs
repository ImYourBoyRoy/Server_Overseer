//! The named rows of the design's reference table (`docs/SCHEDULES.md` 8.1), beyond what the golden vectors compare:
//! notes, jitter, search statistics and the exact finding texts. Every test runs with every zone source.

mod common;
use common::*;
use overseer_proto::schedule::preview::{ClipReason, NeverReason, PreviewItem, RunNote, SchedulePreview, Stop};
use overseer_proto::schedule::{FindingCode, Severity};
use overseer_schedule::{Salt, jitter_delay};
use serde_json::{Value, json};

fn each(f: impl Fn(&str, &dyn overseer_schedule::ZoneSource)) {
    for (name, z) in sources() {
        f(name, z.as_ref());
    }
}

fn with_tz(mut d: Value, tz: &str) -> Value {
    set_when(&mut d, "tz", json!(tz));
    d
}

fn finding(p: &SchedulePreview, code: FindingCode) -> &overseer_proto::schedule::Finding {
    p.findings.iter().find(|f| f.code == code).unwrap_or_else(|| panic!("no {code:?} in {:?}", p.findings))
}

#[test]
fn row01_daily_utc() {
    each(|_, z| {
        let p = run_preview(z, &doc(json!({"kind":"daily","at":["03:30"]})), NOW, None, 3);
        assert_eq!(runs(&p).iter().map(|r| r.due).collect::<Vec<_>>(), [1_796_441_400, 1_796_527_800, 1_796_614_200]);
        assert!(p.valid && p.more && p.never_fires.is_none());
        assert_eq!(p.search.stop, Stop::Count);
    });
}

#[test]
fn row02_weekly_tue_thu_utc() {
    each(|_, z| {
        let p = run_preview(z, &doc(json!({"kind":"weekly","on":["tue","thu"],"at":["03:30"]})), NOW, None, 3);
        assert_eq!(runs(&p).iter().map(|r| r.due).collect::<Vec<_>>(), [1_796_700_600, 1_796_873_400, 1_797_305_400]);
    });
}

#[test]
fn row03_sunday_on_the_dst_day_chicago() {
    each(|_, z| {
        let d = with_tz(doc(json!({"kind":"weekly","on":["sun"],"at":["03:30"]})), "America/Chicago");
        let p = run_preview(z, &d, NOW, Some("2026-03-07T00:00:00Z"), 2);
        let r = runs(&p);
        assert_eq!(r.iter().map(|r| r.due).collect::<Vec<_>>(), [1_772_958_600, 1_773_563_400]);
        assert!(r.iter().all(|r| r.notes.is_empty()), "03:30 exists on the DST day: {:?}", r[0].notes);
        assert_eq!(r[0].local_due, "2026-03-08T03:30:00");
        assert_eq!(r[0].zone_abbrev.as_deref(), Some("CDT"));
        assert_eq!(r[0].utc_offset_secs, -5 * 3600);
    });
}

#[test]
fn row04_spring_gap_chicago() {
    each(|_, z| {
        let d = with_tz(doc(json!({"kind":"daily","at":["02:30"]})), "America/Chicago");
        let p = run_preview(z, &d, NOW, Some("2026-03-07T12:00:00Z"), 2);
        let r = runs(&p);
        assert_eq!(r[0].due, 1_772_956_800);
        assert_eq!(r[0].notes, [RunNote::Gap { asked: "02:30".into() }]);
        assert_eq!(r[0].slot, "2026-03-08T02:30");
        assert_eq!(r[1].due, 1_773_041_400);
        assert!(r[1].notes.is_empty());
        assert_eq!(
            finding(&p, FindingCode::GapSlot).message,
            "2026-03-08 02:30 does not exist in America/Chicago (clocks go forward); it runs at 03:00 instead"
        );
    });
}

#[test]
fn row05_fall_overlap_chicago() {
    each(|_, z| {
        let d = with_tz(doc(json!({"kind":"daily","at":["01:30"]})), "America/Chicago");
        let p = run_preview(z, &d, NOW, Some("2026-10-31T12:00:00Z"), 3);
        let r = runs(&p);
        assert_eq!(r.iter().map(|r| r.due).collect::<Vec<_>>(), [1_793_514_600, 1_793_604_600, 1_793_691_000]);
        assert_eq!(r[0].notes, [RunNote::Fold]);
        assert!(r.iter().all(|r| r.due != at("2026-11-01T07:30:00Z")), "the second 01:30 is not a run");
        assert_eq!(
            finding(&p, FindingCode::FoldSlot).message,
            "2026-11-01 01:30 happens twice in America/Chicago (clocks go back); it runs once, at the first one"
        );
    });
}

#[test]
fn row06_and_row07_london() {
    each(|_, z| {
        let d = with_tz(doc(json!({"kind":"daily","at":["01:30"]})), "Europe/London");
        let spring = run_preview(z, &d, NOW, Some("2026-03-28T12:00:00Z"), 2);
        assert_eq!(runs(&spring).iter().map(|r| r.due).collect::<Vec<_>>(), [1_774_746_000, at("2026-03-30T00:30:00Z")]);
        assert_eq!(runs(&spring)[0].notes, [RunNote::Gap { asked: "01:30".into() }]);
        let autumn = run_preview(z, &d, NOW, Some("2026-10-24T12:00:00Z"), 2);
        assert_eq!(runs(&autumn).iter().map(|r| r.due).collect::<Vec<_>>(), [1_792_888_200, at("2026-10-26T01:30:00Z")]);
        assert_eq!(runs(&autumn)[0].notes, [RunNote::Fold]);
        assert!(runs(&autumn).iter().all(|r| r.due != at("2026-10-25T01:30:00Z")));
    });
}

#[test]
fn row08_two_times_collapse_chicago() {
    each(|_, z| {
        let d = with_tz(doc(json!({"kind":"daily","at":["02:15","02:45"]})), "America/Chicago");
        let p = run_preview(z, &d, NOW, Some("2026-03-07T12:00:00Z"), 3);
        let r = runs(&p);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].due, at("2026-03-08T08:00:00Z"));
        assert_eq!(r[0].slot, "2026-03-08T02:15");
        assert!(r[0].notes.contains(&RunNote::Merged { with: vec!["2026-03-08T02:45".into()] }));
        assert_eq!((r[1].due, r[2].due), (at("2026-03-09T07:15:00Z"), at("2026-03-09T07:45:00Z")));
        assert_eq!(finding(&p, FindingCode::MergedSlots).message, "02:15 and 02:45 fall on the same moment on 2026-03-08; they run once");
    });
}

#[test]
fn rows_09_to_11_monthly_rules() {
    each(|_, z| {
        let last = run_preview(z, &doc(json!({"kind":"monthly","days":["last"],"at":["23:30"]})), NOW, Some("2028-01-31T23:31:00Z"), 3);
        assert_eq!(due_times(&last), ["2028-02-29T23:30:00Z", "2028-03-31T23:30:00Z", "2028-04-30T23:30:00Z"]);
        let both = run_preview(z, &doc(json!({"kind":"monthly","days":[1,15],"at":["04:00"]})), NOW, None, 3);
        assert_eq!(due_times(&both), ["2026-12-15T04:00:00Z", "2027-01-01T04:00:00Z", "2027-01-15T04:00:00Z"]);
        let nth = run_preview(z, &doc(json!({"kind":"monthly","nth":1,"weekday":"sun","at":["05:00"]})), NOW, None, 3);
        assert_eq!(due_times(&nth), ["2026-12-06T05:00:00Z", "2027-01-03T05:00:00Z", "2027-02-07T05:00:00Z"]);
        // The last Friday and 'last day' in a month whose 28th is a Monday.
        let last_fri = run_preview(z, &doc(json!({"kind":"monthly","nth":"last","weekday":"fri","at":["05:00"]})), NOW, None, 3);
        assert_eq!(due_times(&last_fri), ["2026-12-25T05:00:00Z", "2027-01-29T05:00:00Z", "2027-02-26T05:00:00Z"]);
        // [28, "last"] in February is one date, so one run.
        let feb = run_preview(z, &doc(json!({"kind":"monthly","days":[28,"last"],"at":["05:00"]})), NOW, Some("2027-02-01T00:00:00Z"), 3);
        assert_eq!(due_times(&feb), ["2027-02-28T05:00:00Z", "2027-03-28T05:00:00Z", "2027-03-31T05:00:00Z"]);
    });
}

#[test]
fn row12_once_then_nothing() {
    each(|_, z| {
        let d = doc(json!({"kind":"once","on":"2026-12-24","at":["22:00"]}));
        let p = run_preview(z, &d, NOW, None, 3);
        assert_eq!(due_times(&p), ["2026-12-24T22:00:00Z"]);
        assert!(!p.more && p.never_fires.is_none());
        assert_eq!(p.search.stop, Stop::NoMoreSlots);
        let after = run_preview(z, &d, NOW, Some("2026-12-25T00:00:00Z"), 3);
        assert_eq!(after.runs, 0);
        assert_eq!(after.never_fires.as_ref().map(|n| n.reason), Some(NeverReason::RuleEnded));
        assert_eq!(after.never_fires.unwrap().message, "this schedule has no run after 2026-12-25T00:00:00Z");
    });
}

#[test]
fn row13_interval_counts_elapsed_time() {
    each(|_, z| {
        let d = with_tz(doc(json!({"kind":"interval","every_minutes":360,"anchor":"2026-03-07T22:00"})), "America/Chicago");
        let p = run_preview(z, &d, NOW, Some("2026-03-08T07:00:00Z"), 4);
        let r = runs(&p);
        assert_eq!(r.iter().map(|r| r.due).collect::<Vec<_>>(), [1_772_964_000, 1_772_985_600, 1_773_007_200, 1_773_028_800]);
        assert!(r.windows(2).all(|w| w[1].due - w[0].due == 21_600));
        assert_eq!(
            r.iter().map(|r| r.local_due.as_str()).collect::<Vec<_>>(),
            ["2026-03-08T05:00:00", "2026-03-08T11:00:00", "2026-03-08T17:00:00", "2026-03-08T23:00:00"]
        );
        assert_eq!(r[0].slot, "anchor+1");
    });
}

#[test]
fn row13b_far_anchor_is_computed_not_walked() {
    each(|_, z| {
        let d = doc(json!({"kind":"interval","every_minutes":60,"anchor":"2000-01-01T00:00"}));
        let p = run_preview(z, &d, NOW, None, 3);
        assert_eq!(due_times(&p)[0], "2026-12-04T13:00:00Z");
        assert!(p.search.examined <= 5, "examined {}", p.search.examined);
    });
}

#[test]
fn row14_blackout_folded_and_skipped() {
    each(|_, z| {
        let mut d = doc(json!({"kind":"daily","at":["03:30"]}));
        set_when(&mut d, "blackouts", json!([{"from":"2026-12-24","to":"2026-12-26","why":"holiday freeze"}]));
        let p = run_preview(z, &d, NOW, Some("2026-12-23T12:00:00Z"), 2);
        assert_eq!(p.items.len(), 3);
        let PreviewItem::Skipped(s) = &p.items[0] else { panic!("first item is the skipped period") };
        assert_eq!((s.first_slot.as_str(), s.last_slot.as_str(), s.count), ("2026-12-24T03:30", "2026-12-26T03:30", 3));
        assert_eq!(due_times(&p), ["2026-12-27T03:30:00Z", "2026-12-28T03:30:00Z"]);
    });
}

fn windowed_jitter() -> Value {
    let mut d = doc(json!({"kind":"daily","at":["03:30"]}));
    set_when(&mut d, "jitter_secs", json!(7200));
    set_when(&mut d, "window", json!({"from":"03:00","to":"05:00"}));
    d
}

#[test]
fn row15_jitter_is_capped_by_the_window() {
    each(|_, z| {
        let p = run_preview(z, &windowed_jitter(), NOW, None, 5);
        assert!(p.valid, "{:?}", p.findings);
        for r in runs(&p) {
            assert_eq!(r.latest - r.due, 5399, "the cap leaves the window's closing instant out");
            assert!(r.notes.contains(&RunNote::JitterClipped { cap_secs: 5399, by: ClipReason::Window }));
            assert_eq!(r.local_due.get(11..), Some("03:30:00"));
            assert_eq!(r.local_latest.get(11..), Some("04:59:59"));
        }
    });
    let salt = Salt(std::array::from_fn(|i| i as u8));
    let slot = |d: &str| format!("{d}T03:30");
    assert_eq!(jitter_delay(&salt, "nightly-updates", &slot("2026-12-08"), 5399), 2375);
    assert_eq!(jitter_delay(&salt, "nightly-updates", &slot("2026-12-10"), 5399), 5323);
    assert_eq!(jitter_delay(&salt, "nightly-updates", &slot("2026-12-15"), 5399), 999);
    for day in 1..=28 {
        let d = jitter_delay(&salt, "nightly-updates", &slot(&format!("2026-12-{day:02}")), 5399);
        assert!(d <= 5399, "every fire is inside [03:30:00, 04:59:59]");
    }
}

#[test]
fn row15b_jitter_golden_without_window() {
    let salt = Salt(std::array::from_fn(|i| i as u8));
    let got: Vec<u32> = ["2026-12-08", "2026-12-10", "2026-12-15"]
        .iter()
        .map(|d| jitter_delay(&salt, "nightly-updates", &format!("{d}T03:30"), 1200))
        .collect();
    assert_eq!(got, [222, 463, 871]);
    assert_eq!(jitter_delay(&Salt([0xFF; 16]), "nightly-updates", "2026-12-08T03:30", 1200), 386);
}

#[test]
fn row15c_jitter_is_deterministic_and_salted() {
    let (a, b) = (Salt([1; 16]), Salt([2; 16]));
    let mut differ = 0;
    for i in 0..1000u32 {
        let key = format!("2026-{:02}-{:02}T03:30", i % 12 + 1, i % 28 + 1) + &i.to_string();
        let x = jitter_delay(&a, "nightly-updates", &key, 21_600);
        assert_eq!(x, jitter_delay(&a, "nightly-updates", &key, 21_600));
        assert!(x <= 21_600);
        differ += (x != jitter_delay(&b, "nightly-updates", &key, 21_600)) as u32;
    }
    assert!(differ >= 990, "only {differ} of 1000 differ between salts");
    // The separators matter: moving a character from the id to the slot key changes the result.
    assert_ne!(jitter_delay(&a, "ab", "c", 21_600), jitter_delay(&a, "a", "bc", 21_600));
}

#[test]
fn row16_at_outside_window_is_rejected() {
    each(|_, z| {
        let mut d = doc(json!({"kind":"daily","at":["03:30"]}));
        set_when(&mut d, "window", json!({"from":"04:00","to":"06:00"}));
        let p = run_preview(z, &d, NOW, None, 5);
        assert!(!p.valid && p.sentence.is_none() && p.items.is_empty());
        let f = finding(&p, FindingCode::WindowAt);
        assert_eq!(f.path, "/when/rule/at/0");
        assert_eq!(f.message, "03:30 is outside the window 04:00 to 06:00; every run time must be inside it");
        assert_eq!(f.severity, Severity::Error);
        // A window across midnight.
        set_when(&mut d, "window", json!({"from":"22:00","to":"02:00"}));
        for (t, ok) in [("23:30", true), ("01:00", true), ("03:30", false)] {
            d["when"]["rule"]["at"] = json!([t]);
            let p = run_preview(z, &d, NOW, None, 1);
            assert_eq!(p.valid, ok, "{t}: {:?}", p.findings);
        }
        set_when(&mut d, "window", json!({"from":"04:00","to":"04:00"}));
        assert!(codes(&run_preview(z, &d, NOW, None, 1)).contains(&"window_equal".to_string()));
    });
}

#[test]
fn row17_monthly_day_30_is_rejected() {
    each(|_, z| {
        for day in [29, 30, 31] {
            let p = run_preview(z, &doc(json!({"kind":"monthly","days":[day],"at":["03:30"]})), NOW, None, 1);
            let f = finding(&p, FindingCode::MonthlyDayRange);
            assert_eq!(f.path, "/when/rule/days/0");
            assert_eq!(
                f.message,
                "days 29 to 31 are not allowed because some months are shorter; use \"last\" for the last day of the month"
            );
            assert!(!p.valid);
        }
        let zero = run_preview(z, &doc(json!({"kind":"monthly","days":[0],"at":["03:30"]})), NOW, None, 1);
        assert_eq!(finding(&zero, FindingCode::MonthlyDayRange).message, "0 is not a day of the month");
        let order = run_preview(z, &doc(json!({"kind":"monthly","days":["last",1],"at":["03:30"]})), NOW, None, 1);
        assert_eq!(codes(&order), ["monthly_days_order"]);
    });
}

#[test]
fn row23_once_in_the_past_is_rejected() {
    each(|_, z| {
        let once = |on: &str, at: &str| doc(json!({"kind":"once","on":on,"at":[at]}));
        for (on, t) in [("2026-12-01", "03:30"), ("2026-12-04", "03:30"), ("2026-12-04", "12:00")] {
            let p = run_preview(z, &once(on, t), NOW, None, 1);
            let f = finding(&p, FindingCode::OncePast);
            assert_eq!(f.message, format!("{on} {t} has already passed in UTC; choose a time in the future"));
            assert_eq!(f.path, "/when/rule/on");
        }
        assert!(run_preview(z, &once("2026-12-04", "23:00"), NOW, None, 1).valid);
        // Judged in the schedule's zone: 22:00 Chicago on 12-04 is 04:00Z on 12-05, still ahead of `now`.
        let chicago = with_tz(once("2026-12-04", "22:00"), "America/Chicago");
        assert!(run_preview(z, &chicago, NOW, None, 1).valid);
        // With two times, only the latest decides: one earlier time today does not make the schedule invalid.
        let two = doc(json!({"kind":"once","on":"2026-12-04","at":["03:30","23:00"]}));
        assert!(run_preview(z, &two, NOW, None, 1).valid);
    });
}

#[test]
fn row24_never_fires_cases() {
    each(|_, z| {
        // (a) a once inside a blackout.
        let mut a = doc(json!({"kind":"once","on":"2027-01-10","at":["03:30"]}));
        set_when(&mut a, "blackouts", json!([{"from":"2027-01-01","to":"2027-01-31"}]));
        let pa = run_preview(z, &a, NOW, None, 3);
        assert!(pa.valid && pa.runs == 0);
        assert_eq!(pa.never_fires.as_ref().map(|n| n.reason), Some(NeverReason::Blackouts));
        assert_eq!(pa.items.len(), 1);
        assert_eq!(pa.never_fires.as_ref().unwrap().message, "every run in the next 3660 days falls in a blackout period");

        // (b) eleven consecutive 366-day blackouts cover the whole horizon. They start on 2026-12-05, the first date
        // after `now`: the plan's text started them on 12-07, which leaves the slots of 12-05 and 12-06 as runs.
        let mut b = doc(json!({"kind":"daily","at":["03:30"]}));
        let mut start = overseer_proto::schedule::Date::new(2026, 12, 5).unwrap();
        let mut list = Vec::new();
        for _ in 0..11 {
            let end = start.add_days(365).unwrap();
            list.push(json!({"from": start.to_string(), "to": end.to_string()}));
            start = end.add_days(1).unwrap();
        }
        set_when(&mut b, "blackouts", Value::Array(list));
        let t = std::time::Instant::now();
        let pb = run_preview(z, &b, NOW, None, 5);
        assert!(t.elapsed().as_secs() < 2);
        assert!(pb.valid, "{:?}", pb.findings);
        assert_eq!(pb.runs, 0);
        assert_eq!(pb.never_fires.as_ref().map(|n| n.reason), Some(NeverReason::Blackouts));
        assert_eq!(pb.search.stop, Stop::Horizon);
        assert!(pb.search.days <= 3660);

        // (c) hourly slots fall on :30, the window is 03:00 to 03:30, so none is inside it.
        let mut c = doc(json!({"kind":"interval","every_minutes":60,"anchor":"2026-12-05T00:30"}));
        set_when(&mut c, "window", json!({"from":"03:00","to":"03:30"}));
        let pc = run_preview(z, &c, NOW, None, 5);
        assert!(pc.valid && pc.runs == 0, "{:?}", pc.findings);
        assert_eq!(pc.never_fires.as_ref().map(|n| n.reason), Some(NeverReason::Window));
        assert!(matches!(pc.search.stop, Stop::Candidates | Stop::Horizon));
        assert!(pc.search.examined <= 50_000);
        assert!(codes(&pc).contains(&"window_interval".to_string()));
    });
}
