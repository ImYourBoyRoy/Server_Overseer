//! One test case per finding code with its exact path and text, the order and validity rules, and the canonical hash.

mod common;
use common::*;
use overseer_proto::schedule::{Finding, Schedule, Severity};
use serde_json::{Value, json};

fn base() -> Value {
    let mut d = doc(json!({"kind":"weekly","on":["tue","thu"],"at":["03:30"]}));
    d["steps"] = json!([{"kind":"apply"},{"kind":"restart_services","on_refused":"continue"},{"kind":"reboot"}]);
    set_when(&mut d, "window", json!({"from":"02:00","to":"05:00"}));
    d["limits"] = json!({"max_reboots_per_7d":1});
    d
}

fn findings(d: &Value) -> Vec<Finding> {
    run_preview(&bundled(), d, NOW, None, 3).findings.into_iter().filter(|f| f.severity != Severity::Info).collect()
}

fn only(d: &Value) -> (String, String, String) {
    let f = findings(d);
    assert_eq!(f.len(), 1, "{f:?}");
    (serde_json::to_value(f[0].code).unwrap().as_str().unwrap().to_string(), f[0].path.clone(), f[0].message.clone())
}

fn case(mutate: impl FnOnce(&mut Value), code: &str, path: &str, message: &str) {
    let mut d = base();
    mutate(&mut d);
    let got = only(&d);
    assert_eq!((got.0.as_str(), got.1.as_str(), got.2.as_str()), (code, path, message), "document: {d}");
}

#[test]
fn the_base_document_is_valid() {
    let p = run_preview(&bundled(), &base(), NOW, None, 3);
    assert!(p.valid, "{:?}", p.findings);
    assert!(p.sentence.is_some() && p.content_hash.is_some());
}

#[test]
fn identity_rules() {
    case(
        |d| d["id"] = json!("Bad_ID"),
        "id_invalid",
        "/id",
        "\"Bad_ID\" is not a valid schedule id (lowercase letters, digits and - only, up to 40, starting with a letter or digit)",
    );
    case(
        |d| d["id"] = json!("-x"),
        "id_invalid",
        "/id",
        "\"-x\" is not a valid schedule id (lowercase letters, digits and - only, up to 40, starting with a letter or digit)",
    );
    case(|d| d["title"] = json!(""), "title_length", "/title", "the title must be 1 to 80 plain characters");
    case(|d| d["title"] = json!("x".repeat(81)), "title_length", "/title", "the title must be 1 to 80 plain characters");
    case(|d| d["title"] = json!("bad\u{7}"), "title_length", "/title", "the title must be 1 to 80 plain characters");
    case(
        |d| d["note"] = json!("x".repeat(501)),
        "note_invalid",
        "/note",
        "the note must be at most 500 characters with no control characters except line breaks",
    );
    case(
        |d| d["note"] = json!("bad\u{7}"),
        "note_invalid",
        "/note",
        "the note must be at most 500 characters with no control characters except line breaks",
    );
    let mut ok = base();
    ok["note"] = json!("line one\nline two");
    assert!(findings(&ok).is_empty());
}

#[test]
fn rule_rules() {
    case(|d| d["when"]["rule"]["at"] = json!([]), "at_count", "/when/rule/at", "a rule needs 1 to 4 times of day");
    case(
        |d| d["when"]["rule"]["at"] = json!(["02:10", "02:20", "02:30", "02:40", "02:50"]),
        "at_count",
        "/when/rule/at",
        "a rule needs 1 to 4 times of day",
    );
    case(
        |d| d["when"]["rule"]["at"] = json!(["04:00", "03:30"]),
        "at_order",
        "/when/rule/at/1",
        "times of day must be in increasing order without repeats (03:30 does not come after 04:00)",
    );
    case(
        |d| d["when"]["rule"]["at"] = json!(["03:30", "03:30"]),
        "at_order",
        "/when/rule/at/1",
        "times of day must be in increasing order without repeats (03:30 does not come after 03:30)",
    );
    let weekly = "choose 1 to 7 different weekdays, in the order mon, tue, wed, thu, fri, sat, sun";
    case(|d| d["when"]["rule"]["on"] = json!([]), "weekly_on", "/when/rule/on", weekly);
    case(|d| d["when"]["rule"]["on"] = json!(["thu", "tue"]), "weekly_on", "/when/rule/on", weekly);
    case(|d| d["when"]["rule"]["on"] = json!(["tue", "tue"]), "weekly_on", "/when/rule/on", weekly);
    let shape = "a monthly rule needs either days, or nth together with weekday";
    case(|d| d["when"]["rule"] = json!({"kind":"monthly","at":["03:30"]}), "monthly_shape", "/when/rule", shape);
    case(
        |d| d["when"]["rule"] = json!({"kind":"monthly","days":[1],"nth":1,"weekday":"sun","at":["03:30"]}),
        "monthly_shape",
        "/when/rule",
        shape,
    );
    case(|d| d["when"]["rule"] = json!({"kind":"monthly","nth":1,"at":["03:30"]}), "monthly_shape", "/when/rule", shape);
    case(
        |d| d["when"]["rule"] = json!({"kind":"monthly","days":[],"at":["03:30"]}),
        "monthly_days_count",
        "/when/rule/days",
        "choose 1 to 29 different days of the month",
    );
    case(
        |d| d["when"]["rule"] = json!({"kind":"monthly","days":[5,3],"at":["03:30"]}),
        "monthly_days_order",
        "/when/rule/days/1",
        "days must be in increasing order without repeats, with \"last\" at the end",
    );
    case(
        |d| d["when"]["rule"] = json!({"kind":"monthly","days":[1,"last","last"],"at":["03:30"]}),
        "monthly_days_order",
        "/when/rule/days/2",
        "days must be in increasing order without repeats, with \"last\" at the end",
    );
    case(
        |d| d["when"]["rule"] = json!({"kind":"monthly","days":[40],"at":["03:30"]}),
        "monthly_day_range",
        "/when/rule/days/0",
        "40 is not a day of the month",
    );
    case(
        |d| d["when"]["rule"] = json!({"kind":"monthly","nth":5,"weekday":"sun","at":["03:30"]}),
        "monthly_nth",
        "/when/rule/nth",
        "nth must be 1, 2, 3, 4 or \"last\"",
    );
    case(
        |d| d["when"]["rule"] = json!({"kind":"monthly","nth":0,"weekday":"sun","at":["03:30"]}),
        "monthly_nth",
        "/when/rule/nth",
        "nth must be 1, 2, 3, 4 or \"last\"",
    );
    let every = "the interval must be between 60 and 10080 minutes (1 hour to 7 days)";
    case(
        |d| d["when"]["rule"] = json!({"kind":"interval","every_minutes":30,"anchor":"2026-12-05T03:30"}),
        "interval_every",
        "/when/rule/every_minutes",
        every,
    );
    case(
        |d| d["when"]["rule"] = json!({"kind":"interval","every_minutes":20000,"anchor":"2026-12-05T03:30"}),
        "interval_every",
        "/when/rule/every_minutes",
        every,
    );
    let ok = |m: u32| {
        let mut d = base();
        d["when"]["rule"] = json!({"kind":"interval","every_minutes":m,"anchor":"2026-12-05T03:30"});
        d["when"]["window"] = Value::Null;
        d["steps"] = json!([{"kind":"plan"}]);
        findings(&d)
    };
    assert!(ok(60).is_empty() && ok(10_080).is_empty());
}

#[test]
fn jitter_and_window_rules() {
    case(
        |d| d["when"]["jitter_secs"] = json!(21_601),
        "jitter_range",
        "/when/jitter_secs",
        "the random delay must be between 0 and 21600 seconds (6 hours)",
    );
    case(
        |d| {
            d["when"]["rule"] = json!({"kind":"interval","every_minutes":60,"anchor":"2026-12-05T03:30"});
            d["when"]["window"] = Value::Null;
            d["steps"] = json!([{"kind":"plan"}]);
            d["when"]["jitter_secs"] = json!(3600);
        },
        "jitter_spacing",
        "/when/jitter_secs",
        "the random delay (1 hour) must be shorter than the time between runs (1 hour)",
    );
    case(
        |d| {
            d["when"]["rule"]["at"] = json!(["03:00", "03:30"]);
            d["when"]["jitter_secs"] = json!(1800);
        },
        "jitter_spacing",
        "/when/jitter_secs",
        "the random delay (30 minutes) must be shorter than the time between runs (30 minutes)",
    );
    case(
        |d| d["when"]["window"] = json!({"from":"03:00","to":"03:00"}),
        "window_equal",
        "/when/window",
        "the window must start and end at different times",
    );
    case(
        |d| {
            d["when"]["rule"]["at"] = json!(["03:10"]);
            d["when"]["window"] = json!({"from":"03:00","to":"03:20"});
        },
        "window_short",
        "/when/window",
        "a window that allows changes must be at least 30 minutes long",
    );
    case(
        |d| d["when"]["window"] = json!({"from":"04:00","to":"06:00"}),
        "window_at",
        "/when/rule/at/0",
        "03:30 is outside the window 04:00 to 06:00; every run time must be inside it",
    );
    // A short window is fine when nothing changes the server.
    let mut plan_only = base();
    plan_only["steps"] = json!([{"kind":"plan"}]);
    plan_only["limits"] = Value::Null;
    plan_only.as_object_mut().unwrap().remove("limits");
    plan_only["when"]["rule"]["at"] = json!(["03:10"]);
    plan_only["when"]["window"] = json!({"from":"03:00","to":"03:20"});
    assert!(findings(&plan_only).is_empty(), "{:?}", findings(&plan_only));
    // A window that crosses midnight is measured across it.
    let mut across = base();
    across["when"]["rule"]["at"] = json!(["23:50"]);
    across["when"]["window"] = json!({"from":"23:40","to":"00:20"});
    assert!(findings(&across).is_empty(), "{:?}", findings(&across));
}

#[test]
fn blackout_rules() {
    let b = |from: &str, to: &str| json!({"from":from,"to":to,"why":""});
    case(
        |d| {
            d["when"]["blackouts"] = json!(
                (0..51)
                    .map(|i| b(&format!("2027-{:02}-{:02}", i / 28 + 1, i % 28 + 1), &format!("2027-{:02}-{:02}", i / 28 + 1, i % 28 + 1)))
                    .collect::<Vec<_>>()
            )
        },
        "blackout_count",
        "/when/blackouts",
        "at most 50 blackout periods",
    );
    case(
        |d| d["when"]["blackouts"] = json!([b("2027-01-05", "2027-01-01")]),
        "blackout_reversed",
        "/when/blackouts/0",
        "the blackout 2027-01-05 to 2027-01-01 ends before it starts",
    );
    case(
        |d| d["when"]["blackouts"] = json!([b("2027-01-01", "2028-01-02")]),
        "blackout_long",
        "/when/blackouts/0",
        "a blackout may last at most 366 days",
    );
    let mut ok = base();
    ok["when"]["blackouts"] = json!([b("2027-01-01", "2028-01-01")]);
    assert!(findings(&ok).is_empty(), "366 days inclusive is allowed (2027 has 365, so this is 366 days)");
    let order = "blackouts must be in date order and must not overlap";
    case(
        |d| d["when"]["blackouts"] = json!([b("2027-02-01", "2027-02-02"), b("2027-01-01", "2027-01-02")]),
        "blackout_order",
        "/when/blackouts/1",
        order,
    );
    case(
        |d| d["when"]["blackouts"] = json!([b("2027-01-01", "2027-01-05"), b("2027-01-05", "2027-01-06")]),
        "blackout_order",
        "/when/blackouts/1",
        order,
    );
    case(
        |d| d["when"]["blackouts"] = json!([{"from":"2027-01-01","to":"2027-01-02","why":"x".repeat(81)}]),
        "blackout_why",
        "/when/blackouts/0/why",
        "the reason must be at most 80 plain characters",
    );
}

#[test]
fn step_rules() {
    case(|d| d["steps"] = json!([]), "steps_count", "/steps", "a schedule needs 1 to 6 steps");
    case(
        |d| d["steps"] = json!([{"kind":"plan"},{"kind":"apply"},{"kind":"task","id":"a1"},{"kind":"task","id":"a2"},{"kind":"restart_services"},{"kind":"task","id":"a3"},{"kind":"reboot"}]),
        "steps_count",
        "/steps",
        "a schedule needs 1 to 6 steps",
    );
    case(|d| d["steps"] = json!([{"kind":"apply"},{"kind":"apply"}]), "step_duplicate", "/steps/1", "apply can appear only once");
    case(
        |d| d["steps"] = json!([{"kind":"apply"},{"kind":"task","id":"a1"},{"kind":"task","id":"a1"}]),
        "step_duplicate",
        "/steps/2",
        "the task \"a1\" appears twice",
    );
    case(|d| d["steps"] = json!([{"kind":"apply"},{"kind":"plan"}]), "step_plan_first", "/steps/1", "the check step must come first");
    case(
        |d| d["steps"] = json!([{"kind":"reboot"},{"kind":"apply"}]),
        "step_reboot_last",
        "/steps/0",
        "the reboot step must be the last step",
    );
    case(
        |d| d["steps"] = json!([{"kind":"apply"},{"kind":"task","id":"Bad Id"}]),
        "task_id_invalid",
        "/steps/1/id",
        "\"Bad Id\" is not a valid task id",
    );
    case(|d| d["when"]["window"] = Value::Null, "reboot_needs_window", "/when/window", "a reboot step requires a window");
    case(
        |d| d["limits"] = json!({}),
        "reboot_needs_budget",
        "/limits/max_reboots_per_7d",
        "a reboot step requires a limit on reboots per 7 days (1 to 7)",
    );
}

#[test]
fn limit_missed_and_retry_rules() {
    case(
        |d| d["limits"]["max_start_delay_minutes"] = json!(4),
        "limit_range",
        "/limits/max_start_delay_minutes",
        "the longest start delay (minutes) must be between 5 and 1440",
    );
    case(
        |d| d["limits"]["max_runtime_minutes"] = json!(29),
        "limit_range",
        "/limits/max_runtime_minutes",
        "the longest run time (minutes) must be between 30 and 1440",
    );
    case(
        |d| d["limits"]["max_reboots_per_7d"] = json!(8),
        "limit_range",
        "/limits/max_reboots_per_7d",
        "the reboots per 7 days must be between 1 and 7",
    );
    case(
        |d| d["limits"]["min_gap_minutes"] = json!(4),
        "limit_range",
        "/limits/min_gap_minutes",
        "the minimum gap (minutes) must be between 5 and 10080",
    );
    case(
        |d| d["limits"]["pause_after_failures"] = json!(11),
        "limit_range",
        "/limits/pause_after_failures",
        "the failures before pausing must be between 0 and 10",
    );
    case(
        |d| d["missed"] = json!({"grace_minutes":14}),
        "missed_range",
        "/missed/grace_minutes",
        "the catch-up grace must be between 15 and 1440 minutes",
    );
    case(
        |d| d["missed"] = json!({"mode":"run_once"}),
        "missed_run_once_reboot",
        "/missed/mode",
        "\"run once whenever\" cannot be used with a reboot step; choose \"skip\" or \"run once if still in the window\"",
    );
    case(
        |d| d["retry"] = json!({"every_minutes":0,"for_minutes":30}),
        "retry_range",
        "/retry/every_minutes",
        "the retry interval (minutes) must be between 1 and 120",
    );
    case(
        |d| d["retry"] = json!({"every_minutes":10,"for_minutes":2000}),
        "retry_range",
        "/retry/for_minutes",
        "the retry period (minutes) must be between 1 and 1440",
    );
    case(
        |d| {
            d["limits"]["max_start_delay_minutes"] = json!(90);
            d["retry"] = json!({"every_minutes":10,"for_minutes":100});
        },
        "retry_too_long",
        "/retry/for_minutes",
        "retrying for 100 minutes cannot be longer than the longest start delay (90 minutes)",
    );
    // Omitted retry follows the delay; null means none; an explicit equal value is fine.
    let mut omitted = base();
    omitted["limits"]["max_start_delay_minutes"] = json!(60);
    assert!(findings(&omitted).is_empty());
    assert_eq!(parse(&omitted).effective_retry().map(|r| (r.every_minutes, r.for_minutes)), Some((10, 60)));
    let mut null = omitted.clone();
    null["retry"] = Value::Null;
    assert!(findings(&null).is_empty());
    assert_eq!(parse(&null).effective_retry(), None);
    let mut explicit = base();
    explicit["limits"]["max_start_delay_minutes"] = json!(90);
    explicit["retry"] = json!({"every_minutes":10,"for_minutes":90});
    assert!(findings(&explicit).is_empty());
}

#[test]
fn errors_block_the_sentence_and_validity_is_exactly_no_error() {
    let mut d = base();
    d["id"] = json!("BAD");
    d["title"] = json!("");
    d["when"]["jitter_secs"] = json!(99_999);
    d["steps"] = json!([{"kind":"reboot"},{"kind":"apply"}]);
    d["missed"] = json!({"grace_minutes":1});
    let p = run_preview(&bundled(), &d, NOW, None, 3);
    assert!(!p.valid && p.sentence.is_none() && p.items.is_empty() && p.content_hash.is_none());
    let codes: Vec<String> = codes(&p);
    assert_eq!(
        codes[..5],
        ["id_invalid", "title_length", "jitter_range", "step_reboot_last", "missed_range"],
        "catalogue order: {codes:?}"
    );

    // A document with only warnings and notes is valid.
    let mut w = doc(json!({"kind":"once","on":"2027-01-10","at":["03:30"]}));
    set_when(&mut w, "blackouts", json!([{"from":"2027-01-01","to":"2027-01-31"}]));
    let p = run_preview(&bundled(), &w, NOW, None, 3);
    assert!(p.valid && p.sentence.is_some());
    assert!(p.findings.iter().all(|f| f.severity != Severity::Error) && !p.findings.is_empty());
}

#[test]
fn findings_are_capped_but_keep_the_errors() {
    // 51 blackouts, each reversed: more errors than the reply may carry.
    let mut d = base();
    d["when"]["blackouts"] = json!(
        (0..50).map(|i| json!({"from":format!("2027-{:02}-{:02}", i / 28 + 2, i % 28 + 1),"to":"2027-01-01","why":""})).collect::<Vec<_>>()
    );
    let many: Vec<Value> = (0..50)
        .map(|i| json!({"from":format!("2027-{:02}-{:02}", i / 28 + 2, i % 28 + 1),"to":"2027-01-01","why":"y".repeat(81)}))
        .collect();
    d["when"]["blackouts"] = Value::Array(many);
    let p = run_preview(&bundled(), &d, NOW, None, 3);
    assert_eq!(p.findings.len(), 60);
    assert!(p.findings.iter().all(|f| f.severity == Severity::Error));
}

// ------------------------------------------------------------------------------------------ hash and canonical form

fn full() -> Value {
    json!({
        "id": "nightly-updates", "title": "Nightly updates", "note": "", "enabled": true,
        "when": {"tz":"America/Chicago","rule":{"kind":"weekly","on":["tue","thu"],"at":["03:30"]},"jitter_secs":1200,
                 "window":{"from":"02:00","to":"05:00"},"blackouts":[{"from":"2026-12-24","to":"2026-12-26","why":"holiday freeze"}]},
        "steps":[{"kind":"apply","options":{"safe_upgrade":false,"autoclean":false,"skip":[]},"on_refused":"stop"},
                 {"kind":"restart_services","on_refused":"continue"},{"kind":"reboot","on_refused":"stop"}],
        "limits":{"max_start_delay_minutes":180,"max_runtime_minutes":240,"max_reboots_per_7d":1,"min_gap_minutes":60,"pause_after_failures":3},
        "missed":{"mode":"run_once_in_window","grace_minutes":180},
        "retry":{"every_minutes":10,"for_minutes":90}
    })
}

fn minimal() -> Value {
    json!({
        "id": "nightly-updates", "title": "Nightly updates",
        "when": {"tz":"America/Chicago","rule":{"kind":"weekly","on":["tue","thu"],"at":["03:30"]},"jitter_secs":1200,
                 "window":{"from":"02:00","to":"05:00"},"blackouts":[{"from":"2026-12-24","to":"2026-12-26","why":"holiday freeze"}]},
        "steps":[{"kind":"apply"},{"kind":"restart_services","on_refused":"continue"},{"kind":"reboot"}],
        "limits":{"max_reboots_per_7d":1}
    })
}

#[test]
fn the_hash_ignores_how_a_document_is_written() {
    let h = |v: &Value| parse(v).content_hash();
    let reference = h(&minimal());
    assert!(reference.starts_with("sha256:") && reference.len() == 7 + 64);
    assert_eq!(h(&full()), reference, "defaults written or omitted");
    // Different key order in the text.
    let reordered: Schedule = serde_json::from_str(
        r#"{"steps":[{"on_refused":"stop","kind":"apply"},{"kind":"restart_services","on_refused":"continue"},{"kind":"reboot"}],
            "limits":{"max_reboots_per_7d":1},"title":"Nightly updates","id":"nightly-updates",
            "when":{"blackouts":[{"why":"holiday freeze","to":"2026-12-26","from":"2026-12-24"}],"window":{"to":"05:00","from":"02:00"},
                    "jitter_secs":1200,"rule":{"at":["03:30"],"on":["tue","thu"],"kind":"weekly"},"tz":"America/Chicago"}}"#,
    )
    .unwrap();
    assert_eq!(reordered.content_hash(), reference);
    // Daemon fields and origin are not content.
    let mut with_daemon = full();
    with_daemon["origin"] = json!({"template":"fleet-nightly","template_revision":3});
    with_daemon["revision"] = json!(7);
    with_daemon["hash"] = json!("sha256:zzz");
    with_daemon["edited_by"] = json!("alice");
    with_daemon["edited_at"] = json!(1_796_400_000u64);
    assert_eq!(h(&with_daemon), reference);
    // Set-like lists are normalised.
    let mut shuffled = minimal();
    shuffled["when"]["rule"]["on"] = json!(["thu", "tue", "thu"]);
    assert_eq!(h(&shuffled), reference);
    // Content changes the hash.
    let mut off = minimal();
    off["enabled"] = json!(false);
    assert_ne!(h(&off), reference);
    let mut other = minimal();
    other["when"]["jitter_secs"] = json!(1201);
    assert_ne!(h(&other), reference);
    let mut noretry = minimal();
    noretry["retry"] = Value::Null;
    assert_ne!(h(&noretry), reference);
}

#[test]
fn the_canonical_form_is_pinned() {
    let s = parse(&minimal());
    // Sorted keys, no whitespace, every default written, content only. The hash below was also computed outside
    // this crate (Python `hashlib` over this exact text), so the two agree on the bytes.
    assert_eq!(
        s.canonical_json(),
        r#"{"enabled":true,"id":"nightly-updates","limits":{"max_reboots_per_7d":1,"max_runtime_minutes":240,"max_start_delay_minutes":180,"min_gap_minutes":60,"pause_after_failures":3},"missed":{"grace_minutes":180,"mode":"run_once_in_window"},"note":"","retry":{"every_minutes":10,"for_minutes":90},"steps":[{"kind":"apply","on_refused":"stop","options":{"autoclean":false,"safe_upgrade":false,"skip":[]}},{"kind":"restart_services","on_refused":"continue"},{"kind":"reboot","on_refused":"stop"}],"title":"Nightly updates","when":{"blackouts":[{"from":"2026-12-24","to":"2026-12-26","why":"holiday freeze"}],"jitter_secs":1200,"rule":{"at":["03:30"],"kind":"weekly","on":["tue","thu"]},"tz":"America/Chicago","window":{"from":"02:00","to":"05:00"}}}"#
    );
    assert_eq!(s.content_hash(), "sha256:562d16a4b4bee8afd6ab1fff26ee26812851983f3868d7ff6410c28b718fb2df");
}
