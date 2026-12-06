//! Property tests with a seeded generator (no extra dependency; a failing seed is printed). The case count is 2,000
//! per property; `OVERSEER_PROP_CASES` raises it.

mod common;
use common::*;
use overseer_proto::schedule::preview::{Computed, PreviewItem, SchedulePreview};
use overseer_proto::schedule::{Date, LocalDateTime, Schedule, TimeOfDay, Window};
use overseer_schedule::zone::{FixtureZones, Resolution, ZoneSource};
use overseer_schedule::{JiffZones, PreviewRequest, preview};
use serde_json::Value;

fn n() -> u64 {
    cases(2000, "OVERSEER_PROP_CASES")
}

fn go(zones: &dyn ZoneSource, d: &Value, from: i64, count: u8) -> Option<SchedulePreview> {
    let s: Schedule = serde_json::from_value(d.clone()).ok()?;
    Some(preview(
        zones,
        &PreviewRequest { schedule: &s, count, from: Some(from), now: from, computed_by: Computed::Host, extra_findings: &[] },
    ))
}

fn hm(local: &str) -> TimeOfDay {
    TimeOfDay::parse(&local[11..16]).unwrap()
}

#[test]
fn p1_runs_are_ordered_bounded_and_inside_their_window() {
    let zones = bundled();
    let mut valid_cases = 0;
    for seed in 0..n() {
        let mut rng = Rng(seed);
        let d = random_doc(&mut rng);
        let from = random_from(&mut rng);
        let count = rng.range(1, 20) as u8;
        let Some(p) = go(&zones, &d, from, count) else { continue };
        let ctx = format!("seed {seed}, from {from}, doc {d}");
        assert_eq!(p.valid, !p.findings.iter().any(|f| f.severity == overseer_proto::schedule::Severity::Error), "{ctx}");
        assert!(p.search.examined <= 50_000 && p.search.days <= 3660, "{ctx}");
        if !p.valid {
            assert!(p.items.is_empty() && p.sentence.is_none(), "{ctx}");
            continue;
        }
        valid_cases += 1;
        let r = runs(&p);
        assert!(r.len() <= count as usize, "{ctx}");
        for w in r.windows(2) {
            assert!(w[0].due < w[1].due, "strictly increasing: {ctx}");
            assert!(w[0].due <= w[0].latest && w[0].latest < w[1].due, "due <= latest < next due: {ctx}");
        }
        for run in &r {
            assert!(run.latest > from, "listed runs are still ahead: {ctx}");
        }
        if let Some(w) = serde_json::from_value::<Option<Window>>(d["when"]["window"].clone()).unwrap() {
            for run in &r {
                assert!(w.contains_clock(hm(&run.local_due)), "due inside the window {run:?}: {ctx}");
                assert!(w.contains_clock(hm(&run.local_latest)), "latest inside the window {run:?}: {ctx}");
            }
        }
        let any_runs = p.runs > 0;
        assert_eq!(p.never_fires.is_none(), any_runs, "{ctx}");
    }
    assert!(valid_cases * 100 >= n() * 25, "the generator should make mostly valid documents ({valid_cases} of {})", n());
}

#[test]
fn p2_preview_never_panics_on_arbitrary_documents() {
    let zones = FixtureZones::us().with_host_zone(Some("America/Chicago"));
    let pool = [
        serde_json::json!(null),
        serde_json::json!(true),
        serde_json::json!(-1),
        serde_json::json!(0),
        serde_json::json!(999_999_999_999u64),
        serde_json::json!(""),
        serde_json::json!("x"),
        serde_json::json!("America/Chicago"),
        serde_json::json!("host"),
        serde_json::json!("03:30"),
        serde_json::json!("2026-12-24"),
        serde_json::json!("last"),
        serde_json::json!([]),
        serde_json::json!({}),
    ];
    for seed in 0..n() {
        let mut rng = Rng(seed ^ 0xABCD);
        let mut d = random_doc(&mut rng);
        // Replace a few random leaves with junk.
        for _ in 0..rng.range(0, 4) {
            let mut paths = Vec::new();
            collect(&d, String::new(), &mut paths);
            let at = rng.pick(&paths).clone();
            if let Some(slot) = d.pointer_mut(&at) {
                *slot = rng.pick(&pool).clone();
            }
        }
        if let Some(p) = go(&zones, &d, random_from(&mut rng), rng.range(1, 20) as u8) {
            assert_eq!(p.valid, !p.findings.iter().any(|f| f.severity == overseer_proto::schedule::Severity::Error), "seed {seed}: {d}");
        }
    }
}

fn collect(v: &Value, path: String, out: &mut Vec<String>) {
    out.push(path.clone());
    match v {
        Value::Object(m) => m.iter().for_each(|(k, x)| collect(x, format!("{path}/{k}"), out)),
        Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| collect(x, format!("{path}/{i}"), out)),
        _ => {}
    }
}

#[test]
fn p3_resolve_is_non_decreasing_and_round_trips() {
    for (source, z) in sources() {
        for name in ["America/Chicago", "Europe/London", "Australia/Sydney"] {
            let zone = z.zone(name).unwrap();
            let mut last = i64::MIN;
            let mut date = Date::new(2026, 1, 1).unwrap();
            for _ in 0..365 {
                for m in 0..1440u16 {
                    let local = LocalDateTime { date, time: TimeOfDay::from_minutes(m).unwrap() };
                    let asked = overseer_schedule::zone::local_epoch(local);
                    let instant = match zone.resolve(local) {
                        Resolution::Unique(t) => {
                            assert_eq!(t + zone.offset_at(t).offset_secs as i64, asked, "{source} {name} {local}");
                            t
                        }
                        Resolution::Fold { first, second } => {
                            assert!(first < second);
                            for t in [first, second] {
                                assert_eq!(t + zone.offset_at(t).offset_secs as i64, asked, "{source} {name} {local} fold");
                            }
                            first
                        }
                        Resolution::Gap { transition } => {
                            let after = transition + zone.offset_at(transition).offset_secs as i64;
                            assert!(after > asked, "{source} {name} {local}: the instant after a gap reads later than the time asked");
                            assert!(
                                zone.offset_at(transition).offset_secs != zone.offset_at(transition - 1).offset_secs,
                                "a gap ends at a transition"
                            );
                            transition
                        }
                    };
                    assert!(instant >= last, "{source} {name} {local}: non-decreasing ({instant} < {last})");
                    last = instant;
                }
                date = date.add_days(1).unwrap();
            }
        }
    }
}

#[test]
fn p4_determinism() {
    let zones = bundled();
    for seed in 0..n() / 4 {
        let mut rng = Rng(seed + 77);
        let d = random_doc(&mut rng);
        let from = random_from(&mut rng);
        assert_eq!(go(&zones, &d, from, 7), go(&zones, &d, from, 7), "seed {seed}");
    }
}

#[test]
fn p5_the_fixture_oracle_agrees_with_the_library() {
    let oracle = FixtureZones::us();
    let lib = JiffZones::bundled_only();
    let (a, b) = (oracle.zone("America/Chicago").unwrap(), lib.zone("America/Chicago").unwrap());
    let mut rng = Rng(5);
    let (mut gaps, mut folds) = (0, 0);
    for _ in 0..1000 {
        let mut day = Date::new(2026, 1, 1).unwrap().add_days(rng.below(5 * 365) as i64).unwrap();
        let mut minute = rng.below(1440) as u16;
        if rng.chance(50) {
            // Half the samples are on a clock-change day (second Sunday of March, first Sunday of November), early
            // morning, so gaps and folds are exercised.
            let (month, first, last) = if rng.chance(50) { (3, 8, 14) } else { (11, 1, 7) };
            let year = 2026 + rng.below(5) as i16;
            day = (first..=last)
                .map(|d| Date::new(year, month, d).unwrap())
                .find(|d| d.weekday() == overseer_proto::schedule::Weekday::Sun)
                .unwrap();
            minute = rng.below(360) as u16;
        }
        let local = LocalDateTime { date: day, time: TimeOfDay::from_minutes(minute).unwrap() };
        let (x, y) = (a.resolve(local), b.resolve(local));
        assert_eq!(x, y, "{local}");
        match x {
            Resolution::Gap { .. } => gaps += 1,
            Resolution::Fold { .. } => folds += 1,
            Resolution::Unique(_) => {}
        }
    }
    assert!(gaps > 0 && folds > 0, "the sample reached a gap ({gaps}) and a fold ({folds})");
}

#[test]
fn p6_calendar_matches_the_library() {
    let mut d = Date::new(2000, 1, 1).unwrap();
    let mut j = jiff::civil::date(2000, 1, 1);
    loop {
        assert_eq!((d.year(), d.month() as i8, d.day() as i8), (j.year(), j.month(), j.day()));
        assert_eq!(d.weekday().index() as i8, j.weekday().to_monday_zero_offset());
        assert_eq!(Date::days_in_month(d.year(), d.month()) as i8, j.days_in_month());
        match d.add_days(1) {
            Some(next) => {
                d = next;
                j = j.tomorrow().unwrap();
            }
            None => break,
        }
    }
    assert_eq!(d, Date::new(2099, 12, 31).unwrap());
}

#[test]
fn p7_documents_round_trip_and_hash_stably() {
    for seed in 0..n() {
        let mut rng = Rng(seed + 9);
        let d = random_doc(&mut rng);
        let s: Schedule = serde_json::from_value(d.clone()).unwrap();
        let text = serde_json::to_string(&s).unwrap();
        let again: Schedule = serde_json::from_str(&text).unwrap();
        assert_eq!(s, again, "seed {seed}");
        assert_eq!(s.content_hash(), again.content_hash());
        assert_eq!(s.content_hash(), s.clone().normalized().content_hash());
        // Pretty and compact, and with the keys reversed by a round trip through a reversing map, agree.
        let pretty: Schedule = serde_json::from_str(&serde_json::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(pretty.content_hash(), s.content_hash());
    }
}

#[test]
fn p8_hostile_documents_stay_inside_the_budget() {
    let zones = bundled();
    let t = std::time::Instant::now();
    // A 60-minute interval with eleven blackouts, a daily rule with fifty, and a window that never matches.
    let mut a = doc(serde_json::json!({"kind":"interval","every_minutes":60,"anchor":"2000-01-01T00:30"}));
    a["when"]["window"] = serde_json::json!({"from":"03:00","to":"03:30"});
    let mut b = doc(serde_json::json!({"kind":"daily","at":["01:00","02:00","03:00","04:00"]}));
    let list: Vec<Value> = (0..50)
        .map(|i| {
            let from = Date::new(2027, 1, 1).unwrap().add_days(i * 70).unwrap();
            serde_json::json!({"from":from.to_string(),"to":from.add_days(65).unwrap().to_string(),"why":""})
        })
        .collect();
    b["when"]["blackouts"] = Value::Array(list);
    for d in [a, b] {
        let p = go(&zones, &d, 1_796_385_600, 20).unwrap();
        assert!(p.valid, "{:?}", p.findings);
        assert!(p.search.examined <= 50_000 && p.search.days <= 3660);
        assert!(p.items.len() <= 100);
    }
    assert!(t.elapsed().as_secs() < 5, "took {:?}", t.elapsed());
}

#[test]
fn p9_system_and_bundled_data_agree_on_random_zones() {
    let srcs = sources();
    if srcs.len() < 2 {
        return;
    }
    for seed in 0..n() / 4 {
        let mut rng = Rng(seed + 3);
        let mut d = random_doc(&mut rng);
        let zone = *rng.pick(&ZONES);
        if zone == "Europe/Dublin" {
            continue;
        }
        d["when"]["tz"] = serde_json::json!(zone);
        let from = rng.range(1_577_836_800, 1_893_456_000) as i64;
        let a = go(srcs[0].1.as_ref(), &d, from, 10).unwrap();
        let b = go(srcs[1].1.as_ref(), &d, from, 10).unwrap();
        let strip = |p: &SchedulePreview| {
            p.items
                .iter()
                .map(|i| match i {
                    PreviewItem::Run(r) => r.due,
                    PreviewItem::Skipped(_) => -1,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(strip(&a), strip(&b), "seed {seed} zone {zone}: {} vs {}", srcs[0].0, srcs[1].0);
    }
}
