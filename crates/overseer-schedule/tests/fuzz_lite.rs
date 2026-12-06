//! The stable-Rust fuzz harness (owner decision 2026-12-06: this is the fuzz evidence; no nightly toolchain, no
//! cargo-fuzz). Random bytes, mutated valid documents and token soup go through the same entry points a hostile client
//! reaches: `decode_request` (the daemon's parser, with `check_limits`) and `serde_json` into a `Schedule` followed by a
//! full `preview`. Nothing may panic, and what parses must keep the invariants of the property tests.
//!
//! `OVERSEER_FUZZ_CASES` sets the count (default 20,000); the ignored test runs 2,000,000:
//! `cargo test -p overseer-schedule --test fuzz_lite --release -- --ignored`.

mod common;
use common::*;
use overseer_proto::schedule::preview::Computed;
use overseer_proto::schedule::{Schedule, Severity};
use overseer_proto::{Operation, decode_request};
use overseer_schedule::{PreviewRequest, preview};

const TOKENS: [&str; 30] = [
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"id\"",
    "\"title\"",
    "\"when\"",
    "\"tz\"",
    "\"rule\"",
    "\"kind\"",
    "\"daily\"",
    "\"weekly\"",
    "\"monthly\"",
    "\"once\"",
    "\"interval\"",
    "\"at\"",
    "\"03:30\"",
    "\"2026-12-24\"",
    "\"last\"",
    "null",
    "true",
    "-1",
    "99999999999",
    "\"UTC\"",
    "\"steps\"",
    "\"plan\"",
    "\"on\"",
    "\"anchor\"",
];

fn one(bytes: &[u8], zones: &dyn overseer_schedule::ZoneSource, rng: &mut Rng) {
    // The daemon's parser, wrapped as an operation.
    let wrapped =
        [br#"{"v":1,"id":1,"request":{"op":"schedule_dry_run","target":{"kind":"candidate","schedule":"#.as_slice(), bytes, b"}}}"]
            .concat();
    if let Ok(req) = decode_request(&wrapped)
        && let Operation::ScheduleDryRun { .. } = &req.request
    {
        let _ = req.request.check_limits();
        let _ = req.request.summary();
    }
    let Ok(s) = serde_json::from_slice::<Schedule>(bytes) else { return };
    let from = random_from(rng);
    let count = rng.range(1, 20) as u8;
    let p = preview(
        zones,
        &PreviewRequest { schedule: &s, count, from: Some(from), now: from, computed_by: Computed::Host, extra_findings: &[] },
    );
    assert_eq!(p.valid, !p.findings.iter().any(|f| f.severity == Severity::Error));
    assert!(p.search.examined <= 50_000 && p.search.days <= 3660);
    let r = runs(&p);
    assert!(r.len() <= count as usize);
    assert!(r.windows(2).all(|w| w[0].due < w[1].due && w[0].latest < w[1].due));
    if !p.valid {
        assert!(p.items.is_empty());
    }
}

fn mutate(text: &str, rng: &mut Rng) -> Vec<u8> {
    let mut b = text.as_bytes().to_vec();
    for _ in 0..rng.range(1, 3) {
        if b.is_empty() {
            break;
        }
        let i = rng.below(b.len() as u64) as usize;
        match rng.below(4) {
            0 => b[i] = rng.below(256) as u8,
            1 => {
                b.remove(i);
            }
            2 => b.insert(i, *rng.pick(b"{}[],:\"0123456789-ZT ")),
            _ => {
                let j = rng.below(b.len() as u64) as usize;
                b.swap(i, j);
            }
        }
    }
    b
}

/// Replace a few leaves of a valid document with values of the wrong type or range: still parses far more often than
/// a byte flip does, so the code behind the parser is reached.
fn junk_leaves(rng: &mut Rng) -> Vec<u8> {
    let numbers = [0u64, 1, 5, 29, 31, 60, 1440, 10_080, 21_600, 21_601, 86_400, 4_000_000_000];
    let strings = [
        "00:00",
        "23:59",
        "12:00",
        "2000-01-01",
        "2099-12-31",
        "2026-12-24",
        "2026-02-29",
        "last",
        "UTC",
        "host",
        "Pacific/Apia",
        "Mars/Base",
        "x",
        "",
        "mon",
        "sun",
        "daily",
        "once",
        "apply",
        "reboot",
        "plan",
        "stop",
        "continue",
        "skip",
        "run_once",
        "2026-03-08T02:30",
    ];
    let mut d = random_doc(rng);
    for _ in 0..rng.range(1, 4) {
        let mut paths = Vec::new();
        leaves(&d, String::new(), &mut paths);
        let at = rng.pick(&paths).clone();
        if let Some(slot) = d.pointer_mut(&at) {
            // Same JSON type, different value (and now and then null), so most of these still parse.
            *slot = match slot {
                serde_json::Value::Number(_) => serde_json::json!(*rng.pick(&numbers)),
                serde_json::Value::String(_) if rng.chance(90) => serde_json::json!(*rng.pick(&strings)),
                _ => serde_json::Value::Null,
            };
        }
    }
    d.to_string().into_bytes()
}

fn leaves(v: &serde_json::Value, path: String, out: &mut Vec<String>) {
    match v {
        serde_json::Value::Object(m) => m.iter().for_each(|(k, x)| leaves(x, format!("{path}/{k}"), out)),
        serde_json::Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| leaves(x, format!("{path}/{i}"), out)),
        _ => out.push(path),
    }
}

fn campaign(total: u64) {
    let zones = bundled();
    let mut parsed = 0u64;
    for seed in 0..total {
        let mut rng = Rng(seed.wrapping_mul(0x1234_5678_9ABC_DEF1) ^ 0xF0F0);
        let bytes: Vec<u8> = match seed % 4 {
            0 => (0..rng.range(0, 300)).map(|_| rng.below(256) as u8).collect(),
            1 => mutate(&random_doc(&mut rng).to_string(), &mut rng),
            2 => (0..rng.range(1, 60)).map(|_| *rng.pick(&TOKENS)).collect::<Vec<_>>().join("").into_bytes(),
            _ => junk_leaves(&mut rng),
        };
        if serde_json::from_slice::<Schedule>(&bytes).is_ok() {
            parsed += 1;
        }
        one(&bytes, &zones, &mut rng);
    }
    // The harness must reach the code behind the parser, not only bounce off it.
    assert!(parsed * 20 >= total || total < 1000, "only {parsed} of {total} inputs parsed as schedules");
}

#[test]
fn random_inputs_never_panic_and_keep_the_invariants() {
    campaign(cases(20_000, "OVERSEER_FUZZ_CASES"));
}

#[test]
#[ignore = "two million cases; run with --release"]
fn two_million_random_inputs() {
    campaign(2_000_000);
}
