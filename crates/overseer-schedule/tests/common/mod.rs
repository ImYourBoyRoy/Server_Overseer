#![allow(dead_code)]
//! Shared helpers for the schedule tests: zone sources (bundled, and the system directory when the machine has one),
//! a minimal document builder, and one call that previews a document.

use overseer_proto::schedule::Schedule;
use overseer_proto::schedule::preview::{Computed, PreviewItem, PreviewRun, SchedulePreview};
use overseer_schedule::zone::ZoneSource;
use overseer_schedule::{JiffZones, PreviewRequest, parse_instant, preview};
use serde_json::{Value, json};
use std::path::Path;

pub const NOW: &str = "2026-12-04T12:00:00Z";

/// Every zone source the test machine can offer: the bundled data always, the system directory when present.
pub fn sources() -> Vec<(&'static str, Box<dyn ZoneSource>)> {
    let mut v: Vec<(&'static str, Box<dyn ZoneSource>)> = vec![("bundled", Box::new(JiffZones::bundled_only()))];
    if Path::new("/usr/share/zoneinfo/America/Chicago").exists() {
        v.push(("system", Box::new(JiffZones::system_then_bundled(Path::new("/usr/share/zoneinfo")))));
    } else {
        eprintln!("note: no /usr/share/zoneinfo here; the system-data half of this test is skipped");
    }
    v
}

pub fn bundled() -> JiffZones {
    JiffZones::bundled_only()
}

/// A valid plan-only document around a rule (and optional extras merged into the `when` object).
pub fn doc(rule: Value) -> Value {
    json!({
        "id": "nightly-updates",
        "title": "Nightly updates",
        "when": { "tz": "UTC", "rule": rule },
        "steps": [ { "kind": "plan" } ]
    })
}

pub fn set_when(d: &mut Value, key: &str, value: Value) {
    d["when"][key] = value;
}

pub fn parse(d: &Value) -> Schedule {
    serde_json::from_value(d.clone()).unwrap_or_else(|e| panic!("document does not parse: {e}\n{d}"))
}

pub fn at(t: &str) -> i64 {
    parse_instant(t).unwrap_or_else(|e| panic!("{e}"))
}

pub fn run_preview(zones: &dyn ZoneSource, d: &Value, now: &str, from: Option<&str>, count: u8) -> SchedulePreview {
    let s = parse(d);
    preview(
        zones,
        &PreviewRequest { schedule: &s, count, from: from.map(at), now: at(now), computed_by: Computed::Host, extra_findings: &[] },
    )
}

pub fn runs(p: &SchedulePreview) -> Vec<&PreviewRun> {
    p.items.iter().filter_map(|i| if let PreviewItem::Run(r) = i { Some(r) } else { None }).collect()
}

pub fn due_times(p: &SchedulePreview) -> Vec<String> {
    runs(p).iter().map(|r| overseer_schedule::format_utc(r.due)).collect()
}

pub fn codes(p: &SchedulePreview) -> Vec<String> {
    p.findings.iter().map(|f| serde_json::to_value(f.code).unwrap().as_str().unwrap().to_string()).collect()
}

// ------------------------------------------------------------------------------------------ seeded randomness

/// SplitMix64: a tiny seeded generator, so the property tests need no new dependency and a failing seed reproduces.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0..n
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

pub fn cases(default: u64, var: &str) -> u64 {
    std::env::var(var).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

pub const ZONES: [&str; 11] = [
    "UTC",
    "America/Chicago",
    "Europe/London",
    "Australia/Sydney",
    "Australia/Lord_Howe",
    "Pacific/Apia",
    "Asia/Kolkata",
    "Asia/Kathmandu",
    "America/St_Johns",
    "Antarctica/Troll",
    "Africa/Casablanca",
];

pub fn hhmm(minutes: u64) -> String {
    format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60)
}

/// A random document, mostly valid: every rule kind, a window around the times, blackouts, jitter below the spacing.
pub fn random_doc(rng: &mut Rng) -> Value {
    let mut times: Vec<u64> = (0..rng.range(1, 4)).map(|_| rng.below(1440)).collect();
    times.sort_unstable();
    times.dedup();
    let at: Vec<String> = times.iter().map(|m| hhmm(*m)).collect();
    let rule = match rng.below(5) {
        0 => json!({"kind":"daily","at":at}),
        1 => {
            let mut on: Vec<&str> = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"].into_iter().filter(|_| rng.chance(40)).collect();
            if on.is_empty() {
                on.push("wed");
            }
            json!({"kind":"weekly","on":on,"at":at})
        }
        2 if rng.chance(50) => {
            let mut days: Vec<Value> = (1..=28u64).filter(|_| rng.chance(12)).map(|d| json!(d)).collect();
            if days.is_empty() || rng.chance(30) {
                days.push(json!("last"));
            }
            json!({"kind":"monthly","days":days,"at":at})
        }
        2 => {
            let nth = if rng.chance(25) { json!("last") } else { json!(rng.range(1, 4)) };
            json!({"kind":"monthly","nth":nth,"weekday":rng.pick(&["mon","tue","wed","thu","fri","sat","sun"]),"at":at})
        }
        3 => {
            let y = rng.range(2000, 2099);
            json!({"kind":"once","on":format!("{y}-{:02}-{:02}", rng.range(1, 12), rng.range(1, 28)),"at":at})
        }
        _ => {
            let odd = rng.range(60, 10_080);
            let every = *rng.pick(&[60u64, 90, 120, 360, 720, 1440, 2880, 10_080, odd]);
            let y = rng.range(2000, 2099);
            json!({"kind":"interval","every_minutes":every,"anchor":format!("{y}-{:02}-{:02}T{}", rng.range(1, 12), rng.range(1, 28), hhmm(rng.below(1440)))})
        }
    };
    let mut d = doc(rule);
    d["when"]["tz"] = json!(*rng.pick(&ZONES));
    if rng.chance(60) {
        let spacing = match d["when"]["rule"]["kind"].as_str() {
            Some("interval") => d["when"]["rule"]["every_minutes"].as_u64().unwrap_or(60) * 60,
            _ => times.windows(2).map(|w| (w[1] - w[0]) * 60).min().unwrap_or(86_400).min(86_400),
        };
        d["when"]["jitter_secs"] = json!(rng.below(spacing.min(21_601)));
    }
    if rng.chance(50) {
        let (lo, hi) = (times[0], times[times.len() - 1]);
        let from = (lo + 1440 - rng.below(180)) % 1440;
        let to = (hi + 1 + rng.below(180)) % 1440;
        d["when"]["window"] = json!({"from":hhmm(from),"to":hhmm(to)});
    }
    if rng.chance(40) {
        let mut start = rng.range(0, 3000);
        let mut list = Vec::new();
        for _ in 0..rng.range(1, 3) {
            let len = rng.range(0, 40);
            let from = overseer_proto::schedule::Date::from_days(10_957 + 9_500 + start as i64).unwrap();
            let to = from.add_days(len as i64).unwrap();
            list.push(json!({"from":from.to_string(),"to":to.to_string(),"why":"x"}));
            start += len + rng.range(2, 200);
        }
        d["when"]["blackouts"] = Value::Array(list);
    }
    if rng.chance(30) {
        d["steps"] = json!([{"kind":"apply"}]);
    }
    d
}

pub fn random_from(rng: &mut Rng) -> i64 {
    rng.range(946_684_800, 4_102_444_800 - 1) as i64
}
