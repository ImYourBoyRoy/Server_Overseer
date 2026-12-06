//! Daylight-saving behaviour in a northern, a southern and some unusual zones; zone names; the host zone; and that the
//! system tz data and the bundled copy agree.

mod common;
use common::*;
use overseer_proto::schedule::preview::{Computed, PreviewItem, RunNote};
use overseer_proto::schedule::{FindingCode, Schedule};
use overseer_schedule::zone::{FixtureZones, ZoneSource};
use overseer_schedule::{JiffZones, PreviewRequest, preview};
use serde_json::{Value, json};

fn zoned(rule: Value, tz: &str) -> Value {
    let mut d = doc(rule);
    set_when(&mut d, "tz", json!(tz));
    d
}

#[test]
fn weekly_across_both_chicago_transitions() {
    for (source, z) in sources() {
        // The preview lists at most 20 runs, so two searches cover both clock changes of 2026.
        for (from, count) in [("2026-03-01T00:00:00Z", 20u8), ("2026-10-18T00:00:00Z", 6)] {
            let p = run_preview(
                z.as_ref(),
                &zoned(json!({"kind":"weekly","on":["sun"],"at":["03:30"]}), "America/Chicago"),
                NOW,
                Some(from),
                count,
            );
            let r = runs(&p);
            assert_eq!(r.len(), count as usize, "{source}");
            assert!(r.windows(2).all(|w| w[0].due < w[1].due), "strictly increasing");
            for run in &r {
                assert_eq!(run.local_due.get(11..), Some("03:30:00"), "{source}: every run is at 03:30 local");
            }
            for run in &r {
                let expect_utc = if run.local_due.as_str() < "2026-03-08T03:30:00" || run.local_due.as_str() >= "2026-11-01T00:00:00" {
                    "09:30:00Z"
                } else {
                    "08:30:00Z"
                };
                assert!(
                    overseer_schedule::format_utc(run.due).ends_with(expect_utc),
                    "{source}: {} {}",
                    run.local_due,
                    overseer_schedule::format_utc(run.due)
                );
            }
        }
    }
}

#[test]
fn sydney_and_apia_notes() {
    for (_, z) in sources() {
        let gap = run_preview(
            z.as_ref(),
            &zoned(json!({"kind":"daily","at":["02:30"]}), "Australia/Sydney"),
            NOW,
            Some("2026-10-03T00:00:00Z"),
            2,
        );
        assert_eq!(runs(&gap)[0].due, 1_791_043_200);
        assert_eq!(runs(&gap)[0].notes, [RunNote::Gap { asked: "02:30".into() }]);
        assert!(runs(&gap)[1].notes.is_empty());
        let fold = run_preview(
            z.as_ref(),
            &zoned(json!({"kind":"daily","at":["02:30"]}), "Australia/Sydney"),
            NOW,
            Some("2026-04-04T00:00:00Z"),
            3,
        );
        assert_eq!(runs(&fold).iter().map(|r| r.due).collect::<Vec<_>>(), [1_775_316_600, 1_775_406_600, 1_775_493_000]);
        assert!(runs(&fold).iter().all(|r| r.due != at("2026-04-04T16:30:00Z")), "the second 02:30 is not a run");
        let apia = run_preview(
            z.as_ref(),
            &zoned(json!({"kind":"daily","at":["03:30"]}), "Pacific/Apia"),
            "2011-12-01T00:00:00Z",
            Some("2011-12-29T12:00:00Z"),
            3,
        );
        assert_eq!(runs(&apia).iter().map(|r| r.due).collect::<Vec<_>>(), [1_325_165_400, 1_325_239_200, 1_325_251_800]);
        assert_eq!(runs(&apia)[1].slot, "2011-12-30T03:30");
        assert_eq!(runs(&apia)[1].local_due, "2011-12-31T00:00:00");
        let msg = apia.findings.iter().find(|f| f.code == FindingCode::GapSlot).unwrap();
        assert_eq!(msg.message, "2011-12-30 03:30 does not exist in Pacific/Apia (clocks go forward); it runs at 2011-12-31 00:00 instead");
    }
}

#[test]
fn window_on_the_spring_day_and_when_the_clock_empties_it() {
    for (_, z) in sources() {
        let mut d = zoned(json!({"kind":"daily","at":["02:30"]}), "America/Chicago");
        set_when(&mut d, "window", json!({"from":"02:00","to":"05:00"}));
        let p = run_preview(z.as_ref(), &d, NOW, Some("2026-03-07T12:00:00Z"), 2);
        assert_eq!(due_times(&p), ["2026-03-08T08:00:00Z", "2026-03-09T07:30:00Z"]);
        set_when(&mut d, "window", json!({"from":"02:00","to":"03:00"}));
        let p = run_preview(z.as_ref(), &d, NOW, Some("2026-03-07T12:00:00Z"), 1);
        let PreviewItem::Skipped(s) = &p.items[0] else { panic!("the spring day's slot is skipped") };
        assert_eq!(s.notes, [RunNote::EmptyWindowDay]);
        assert_eq!(due_times(&p), ["2026-03-09T07:30:00Z"]);
        let f = p.findings.iter().find(|f| f.code == FindingCode::WindowEmptyDay).unwrap();
        assert_eq!(f.message, "on 2026-03-08 the clock change leaves the window empty; that run is skipped");
    }
}

#[test]
fn a_window_that_crosses_midnight_owns_its_early_morning() {
    for (_, z) in sources() {
        let mut d = zoned(json!({"kind":"daily","at":["23:30","01:00"]}), "UTC");
        // Not in order, so refused first.
        assert!(!run_preview(z.as_ref(), &d, NOW, None, 3).valid);
        d["when"]["rule"]["at"] = json!(["01:00", "23:30"]);
        set_when(&mut d, "window", json!({"from":"22:00","to":"02:00"}));
        let p = run_preview(z.as_ref(), &d, NOW, None, 4);
        assert!(p.valid, "{:?}", p.findings);
        assert_eq!(due_times(&p), ["2026-12-04T23:30:00Z", "2026-12-05T01:00:00Z", "2026-12-05T23:30:00Z", "2026-12-06T01:00:00Z"]);
        // A blackout judges the slot's own date: 12-05 01:00 is on 12-05 even though its window began on 12-04.
        set_when(&mut d, "blackouts", json!([{"from":"2026-12-05","to":"2026-12-05"}]));
        let p = run_preview(z.as_ref(), &d, NOW, None, 3);
        assert_eq!(due_times(&p), ["2026-12-04T23:30:00Z", "2026-12-06T01:00:00Z", "2026-12-06T23:30:00Z"]);
    }
}

#[test]
fn unknown_and_misspelt_zones() {
    for (source, z) in sources() {
        let cases = [
            ("Mars/Base", "tz_unknown"),
            ("america/chicago", "tz_case"),
            ("../etc/passwd", "tz_invalid"),
            ("/etc/x", "tz_invalid"),
            ("America//Chicago", "tz_invalid"),
            ("America/Chicago/", "tz_invalid"),
            ("", "tz_invalid"),
        ];
        for (tz, code) in cases {
            let p = run_preview(z.as_ref(), &zoned(json!({"kind":"daily","at":["03:30"]}), tz), NOW, None, 1);
            let f = p.findings.iter().find(|f| f.path == "/when/tz").unwrap_or_else(|| panic!("{source} {tz:?}: {:?}", p.findings));
            assert_eq!(serde_json::to_value(f.code).unwrap(), code, "{source} {tz:?}");
            assert!(!p.valid);
        }
        let p = run_preview(z.as_ref(), &zoned(json!({"kind":"daily","at":["03:30"]}), "america/chicago"), NOW, None, 1);
        assert_eq!(
            p.findings.iter().find(|f| f.code == FindingCode::TzCase).unwrap().message,
            "write the time zone as America/Chicago, not america/chicago"
        );
        let p = run_preview(z.as_ref(), &zoned(json!({"kind":"daily","at":["03:30"]}), "Mars/Base"), NOW, None, 1);
        assert_eq!(p.findings[0].message, "this server has no time zone named \"Mars/Base\"");
        // `utc` is not `UTC`.
        let p = run_preview(z.as_ref(), &zoned(json!({"kind":"daily","at":["03:30"]}), "utc"), NOW, None, 1);
        assert_eq!(p.findings[0].message, "write the time zone as UTC, not utc");
    }
    // UTC needs no data at all.
    let empty = FixtureZones::new();
    let p = run_preview(&empty, &doc(json!({"kind":"daily","at":["03:30"]})), NOW, None, 1);
    assert!(p.valid);
    assert_eq!(due_times(&p), ["2026-12-05T03:30:00Z"]);
}

#[test]
fn host_zone() {
    let london = JiffZones::bundled_only().with_host_zone(Some("Europe/London".into()));
    let p = run_preview(&london, &zoned(json!({"kind":"daily","at":["03:30"]}), "host"), NOW, None, 1);
    assert!(p.valid, "{:?}", p.findings);
    assert!(p.sentence.as_deref().unwrap().contains("this server's time zone (Europe/London)"), "{:?}", p.sentence);
    let z = p.zone.as_ref().unwrap();
    assert_eq!((z.name.as_str(), z.host_zone.as_deref()), ("Europe/London", Some("Europe/London")));
    // Nothing to read the host zone from.
    let none = FixtureZones::new();
    let p = run_preview(&none, &zoned(json!({"kind":"daily","at":["03:30"]}), "host"), NOW, None, 1);
    assert_eq!(p.findings[0].code, FindingCode::HostZoneUnknown);
    assert_eq!(p.findings[0].message, "this server's time zone could not be read; choose a zone by name");
    // Computed on the asking computer, the note says so.
    let s: Schedule = parse(&zoned(json!({"kind":"daily","at":["03:30"]}), "host"));
    let p = preview(
        &london,
        &PreviewRequest { schedule: &s, count: 1, from: None, now: at(NOW), computed_by: Computed::Local, extra_findings: &[] },
    );
    assert!(p.findings.iter().any(|f| f.code == FindingCode::HostZoneIsLocal));
}

#[test]
fn with_no_data_only_utc_works() {
    let none = FixtureZones::new();
    let p = run_preview(&none, &zoned(json!({"kind":"daily","at":["03:30"]}), "America/Chicago"), NOW, None, 1);
    assert_eq!(p.findings[0].code, FindingCode::TzUnknown, "a fixture source simply lacks the name");
}

#[test]
fn the_zone_report_names_the_source() {
    let z = JiffZones::bundled_only();
    let p = run_preview(&z, &zoned(json!({"kind":"daily","at":["03:30"]}), "America/Chicago"), NOW, None, 1);
    let zr = p.zone.unwrap();
    assert_eq!(zr.source, overseer_proto::schedule::preview::ZoneSourceKind::Bundled);
    assert!(zr.tzdata_version.as_deref().is_some_and(|v| v.starts_with("20")), "{:?}", zr.tzdata_version);
    assert!(p.findings.iter().any(|f| f.code == FindingCode::ZoneData && f.message.starts_with("time zone data: bundled 20")));
    // A missing system directory falls back to the bundle.
    let missing = JiffZones::system_then_bundled(std::path::Path::new("/nonexistent/zoneinfo"));
    assert_eq!(missing.report().kind, overseer_proto::schedule::preview::ZoneSourceKind::Bundled);
}

#[test]
fn system_data_and_bundled_data_agree() {
    let srcs = sources();
    if srcs.len() < 2 {
        return;
    }
    let cases = [
        ("America/Chicago", json!({"kind":"daily","at":["01:30","02:30"]}), "2026-03-01T00:00:00Z"),
        ("America/Chicago", json!({"kind":"daily","at":["01:30"]}), "2026-10-28T00:00:00Z"),
        ("Europe/London", json!({"kind":"daily","at":["01:30"]}), "2026-03-26T00:00:00Z"),
        ("Europe/London", json!({"kind":"daily","at":["01:30"]}), "2026-10-23T00:00:00Z"),
        ("Australia/Sydney", json!({"kind":"daily","at":["02:30"]}), "2026-10-01T00:00:00Z"),
        ("Australia/Sydney", json!({"kind":"daily","at":["02:30"]}), "2027-04-02T00:00:00Z"),
        ("Australia/Lord_Howe", json!({"kind":"daily","at":["02:15"]}), "2026-10-01T00:00:00Z"),
        ("Pacific/Apia", json!({"kind":"daily","at":["03:30"]}), "2011-12-28T00:00:00Z"),
        ("Asia/Kolkata", json!({"kind":"daily","at":["03:30"]}), "2026-12-04T00:00:00Z"),
        ("Asia/Kathmandu", json!({"kind":"daily","at":["03:30"]}), "2026-12-04T00:00:00Z"),
        ("America/St_Johns", json!({"kind":"daily","at":["02:30"]}), "2026-03-07T00:00:00Z"),
        ("Africa/Casablanca", json!({"kind":"daily","at":["02:30"]}), "2027-03-12T00:00:00Z"),
    ];
    for (tz, rule, from) in cases {
        let d = zoned(rule, tz);
        let a = run_preview(srcs[0].1.as_ref(), &d, "2011-12-01T00:00:00Z", Some(from), 20);
        let b = run_preview(srcs[1].1.as_ref(), &d, "2011-12-01T00:00:00Z", Some(from), 20);
        assert_eq!(a.items, b.items, "{tz} from {from}: {} and {} disagree", srcs[0].0, srcs[1].0);
        assert!(a.runs >= 1, "{tz}");
    }
}

#[test]
fn the_fixture_oracle_agrees_with_the_library_on_chicago() {
    // The US rule, written without the library, against the library for every minute of the two transition days.
    let oracle = FixtureZones::us();
    let lib = JiffZones::bundled_only();
    let (a, b) = (oracle.zone("America/Chicago").unwrap(), lib.zone("America/Chicago").unwrap());
    use overseer_proto::schedule::{Date, LocalDateTime, TimeOfDay};
    for year in 2026..=2030i16 {
        for (month, day_of_first_sunday_search) in [(3u8, 8u8), (11, 1)] {
            for d in 0..8 {
                let date = Date::new(year, month, day_of_first_sunday_search).unwrap().add_days(d).unwrap();
                for m in (0..1440).step_by(15) {
                    let local = LocalDateTime { date, time: TimeOfDay::from_minutes(m).unwrap() };
                    assert_eq!(a.resolve(local), b.resolve(local), "{local}");
                }
            }
        }
    }
}
