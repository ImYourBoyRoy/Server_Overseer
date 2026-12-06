//! Defects found by the 2026-12-06 audit of the schedule slice, each pinned: the end of the supported calendar, absurd
//! `from` values, and zone names that are directory entries rather than places.

mod common;
use common::*;
use overseer_proto::schedule::findings::FindingCode;
use overseer_schedule::zone::{FixtureZone, FixtureZones, Transition};
use serde_json::json;

/// A run that starts on the last evening of 2099 can finish (its random delay) in 2100, a year no calendar type holds.
/// The reply must still carry readable local texts, because every reader (the CLI, the app) slices them.
#[test]
fn a_run_that_finishes_in_the_year_2100_still_has_date_and_time_texts() {
    let mut d = doc(json!({"kind":"daily","at":["23:00"]}));
    set_when(&mut d, "jitter_secs", json!(7200));
    let p = run_preview(&bundled(), &d, NOW, Some("2099-12-30T00:00:00Z"), 3);
    assert!(p.valid, "{:?}", p.findings);
    let last = runs(&p).into_iter().last().expect("a run");
    assert_eq!(last.local_due, "2099-12-31T23:00:00");
    assert_eq!(last.local_latest, "2100-01-01T01:00:00", "a date and time, not a bare number");
    for r in runs(&p) {
        assert!(r.local_due.len() >= 19 && r.local_latest.len() >= 19, "{r:?}");
    }
}

/// A gap that ends after midnight on the last day of 2099 puts the run itself in 2100.
#[test]
fn a_gap_slot_resolved_into_the_year_2100_does_not_panic_the_notes() {
    // 2099-12-31: the local clock jumps from 23:00 straight to 01:00 the next day (an offset change of +2 hours).
    let jump = Date::new(2099, 12, 31).unwrap().days_since_epoch() * 86_400 + 23 * 3600;
    let zone = FixtureZone::explicit("Test/Late", 0, "A", vec![Transition { at: jump, offset_secs: 2 * 3600, abbrev: "B".into() }]);
    let zones = FixtureZones::new().with_zone(zone);
    let mut d = doc(json!({"kind":"daily","at":["23:30"]}));
    d["when"]["tz"] = json!("Test/Late");
    let p = run_preview(&zones, &d, NOW, Some("2099-12-30T00:00:00Z"), 3);
    assert!(p.valid, "{:?}", p.findings);
    let last = runs(&p).into_iter().last().expect("a run");
    assert!(last.local_due.starts_with("2100-01-01T01:00"), "{last:?}");
    let note = p.findings.iter().find(|f| f.code == FindingCode::GapSlot).expect("the gap is explained");
    assert!(note.message.contains("2099-12-31 23:30 does not exist") && note.message.contains("2100-01-01 01:00"), "{}", note.message);
}

use overseer_proto::schedule::Date;

/// Whatever `from` is, a preview answers (never panics, never loops): the daemon refuses values outside 2000 to 2099,
/// but `overseer schedule preview --local` and the app accept any whole number of seconds.
#[test]
fn absurd_from_values_give_an_answer() {
    for rule in [
        json!({"kind":"daily","at":["01:00","23:59"]}),
        json!({"kind":"weekly","on":["mon"],"at":["12:00"]}),
        json!({"kind":"monthly","days":["last"],"at":["12:00"]}),
        json!({"kind":"monthly","nth":"last","weekday":"sun","at":["12:00"]}),
        json!({"kind":"once","on":"2099-12-31","at":["23:59"]}),
        json!({"kind":"interval","every_minutes":60,"anchor":"2000-01-01T00:00"}),
    ] {
        let mut d = doc(rule);
        set_when(&mut d, "jitter_secs", json!(21_600));
        for from in [i64::MIN, i64::MIN + 1, -1, 0, 946_684_799, 4_102_444_799, 4_102_444_800, i64::MAX - 1, i64::MAX] {
            let s = parse(&d);
            let p = overseer_schedule::preview(
                &bundled(),
                &overseer_schedule::PreviewRequest {
                    schedule: &s,
                    count: 20,
                    from: Some(from),
                    now: at(NOW),
                    computed_by: overseer_proto::schedule::preview::Computed::Local,
                    extra_findings: &[],
                },
            );
            assert!(p.search.examined <= 50_000 && p.items.len() <= 100, "{from}: {:?}", p.search);
            for r in runs(&p) {
                assert!(r.local_due.len() >= 19 && r.local_latest.len() >= 19, "{from}: {r:?}");
            }
        }
    }
}

/// A zoneinfo directory holds entries that are not places. `localtime` is the machine's own zone under another name,
/// which would let a document mean different things on different machines and sidestep `host`.
#[test]
fn directory_entries_that_are_not_places_are_not_zones() {
    for (label, zones) in sources() {
        for name in ["localtime", "posixrules", "Factory", "Etc/Unknown", "right/America/Chicago", "posix/America/Chicago", "LocalTime"] {
            let mut d = doc(json!({"kind":"daily","at":["01:00"]}));
            d["when"]["tz"] = json!(name);
            let p = run_preview(zones.as_ref(), &d, NOW, None, 3);
            assert!(!p.valid, "{label}: {name} must not be accepted as a zone");
            assert!(runs(&p).is_empty(), "{label}: {name}");
            let code = p.findings.iter().find(|f| f.severity == overseer_proto::schedule::Severity::Error).map(|f| f.code);
            assert!(matches!(code, Some(FindingCode::TzUnknown | FindingCode::TzCase)), "{label}: {name}: {:?}", p.findings);
        }
        let mut ok = doc(json!({"kind":"daily","at":["01:00"]}));
        ok["when"]["tz"] = json!("America/Chicago");
        assert!(run_preview(zones.as_ref(), &ok, NOW, None, 3).valid, "{label}: a real zone still works");
    }
}
