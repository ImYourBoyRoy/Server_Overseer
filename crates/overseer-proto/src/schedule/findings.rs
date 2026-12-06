//! Findings: every rule of the schedule design that needs neither a time zone nor a clock, each with a stable code,
//! a JSON-pointer path and one exact sentence. The zone- and clock-dependent rules are added by `overseer-schedule`.

use super::civil::{DayOfMonth, Nth, TimeOfDay, Weekday};
use super::consts::*;
use super::{MissedMode, RetrySetting, Rule, Schedule, Step, jitter_phrase};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// The closed list of finding codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingCode {
    IdInvalid,
    TitleLength,
    NoteInvalid,
    TzInvalid,
    TzUnknown,
    TzCase,
    TzUnavailable,
    HostZoneUnknown,
    AtCount,
    AtOrder,
    WeeklyOn,
    MonthlyShape,
    MonthlyDaysCount,
    MonthlyDayRange,
    MonthlyDaysOrder,
    MonthlyNth,
    OncePast,
    IntervalEvery,
    JitterRange,
    JitterSpacing,
    WindowEqual,
    WindowAt,
    WindowShort,
    BlackoutCount,
    BlackoutReversed,
    BlackoutLong,
    BlackoutOrder,
    BlackoutWhy,
    StepsCount,
    StepDuplicate,
    StepPlanFirst,
    StepRebootLast,
    TaskIdInvalid,
    RebootNeedsWindow,
    RebootNeedsBudget,
    LimitRange,
    MissedRange,
    MissedRunOnceReboot,
    RetryRange,
    RetryTooLong,
    GapSlot,
    FoldSlot,
    MergedSlots,
    WindowEmptyDay,
    NeverFires,
    ZoneData,
    HostZoneIsLocal,
    WindowInterval,
    /// Server side only: the policy has no such task.
    TaskMissing,
    TaskDisabled,
    TaskKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    pub code: FindingCode,
    /// A JSON pointer into the document, `/when/rule/at/0`.
    pub path: String,
    pub message: String,
}

impl Finding {
    pub fn new(severity: Severity, code: FindingCode, path: impl Into<String>, message: impl Into<String>) -> Finding {
        Finding { severity, code, path: path.into(), message: message.into() }
    }
    pub fn error(code: FindingCode, path: impl Into<String>, message: impl Into<String>) -> Finding {
        Finding::new(Severity::Error, code, path, message)
    }
    pub fn warning(code: FindingCode, path: impl Into<String>, message: impl Into<String>) -> Finding {
        Finding::new(Severity::Warning, code, path, message)
    }
    pub fn info(code: FindingCode, path: impl Into<String>, message: impl Into<String>) -> Finding {
        Finding::new(Severity::Info, code, path, message)
    }
}

/// A user string inside a message: Debug-quoted (control characters shown escaped) and cut to 40 characters.
pub fn quoted(s: &str) -> String {
    let cut: String = s.chars().take(40).collect();
    format!("{cut:?}")
}

/// A lowercase slug: letters, digits and `-`, the first a letter or digit, at most `max` bytes.
pub fn slug_ok(s: &str, max: usize) -> bool {
    let first = s.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    !s.is_empty() && s.len() <= max && first && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A usable zone *name*: `UTC`, `host`, or letters, digits, `_ + -` and `/`, at most 64, no empty segment.
pub fn tz_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= TZ_MAX
        && s.split('/').all(|seg| !seg.is_empty())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-' | '/'))
}

fn plain(s: &str, allow_newline: bool) -> bool {
    s.chars().all(|c| !c.is_control() || (allow_newline && c == '\n'))
}

fn limit_text(label: &str, lo: u32, hi: u32) -> String {
    format!("{label} must be between {lo} and {hi}")
}

impl Schedule {
    /// Every zone-free, clock-free rule, in the order: identity, zone name, rule, jitter, window, blackouts, steps,
    /// limits. A rule that depends on another is checked only when its inputs are valid, so one mistake does not cascade.
    pub fn static_findings(&self) -> Vec<Finding> {
        let mut out = Vec::new();
        self.identity_findings(&mut out);
        if !(self.when.tz == "host" || tz_name_ok(&self.when.tz)) {
            out.push(Finding::error(
                FindingCode::TzInvalid,
                "/when/tz",
                format!(
                    "{} is not a usable time zone name (use UTC, host, or a name like America/Chicago; letters, digits, _ + - and / only, up to 64)",
                    quoted(&self.when.tz)
                ),
            ));
        }
        let at_ok = self.rule_findings(&mut out);
        self.jitter_findings(&mut out);
        self.window_findings(at_ok, &mut out);
        self.blackout_findings(&mut out);
        self.step_findings(&mut out);
        self.limit_findings(&mut out);
        out
    }

    fn identity_findings(&self, out: &mut Vec<Finding>) {
        if !slug_ok(&self.id, ID_MAX) {
            out.push(Finding::error(
                FindingCode::IdInvalid,
                "/id",
                format!(
                    "{} is not a valid schedule id (lowercase letters, digits and - only, up to {ID_MAX}, starting with a letter or digit)",
                    quoted(&self.id)
                ),
            ));
        }
        let n = self.title.chars().count();
        if self.title.trim().is_empty() || n > TITLE_MAX || !plain(&self.title, false) {
            out.push(Finding::error(FindingCode::TitleLength, "/title", format!("the title must be 1 to {TITLE_MAX} plain characters")));
        }
        if self.note.chars().count() > NOTE_MAX || !plain(&self.note, true) {
            out.push(Finding::error(
                FindingCode::NoteInvalid,
                "/note",
                format!("the note must be at most {NOTE_MAX} characters with no control characters except line breaks"),
            ));
        }
    }

    /// Returns whether the times of day (when the rule has them) are valid and in order.
    fn rule_findings(&self, out: &mut Vec<Finding>) -> bool {
        let mut at_ok = true;
        let mut check_at = |at: &[TimeOfDay], out: &mut Vec<Finding>| {
            if at.is_empty() || at.len() > AT_MAX {
                out.push(Finding::error(FindingCode::AtCount, "/when/rule/at", format!("a rule needs 1 to {AT_MAX} times of day")));
                at_ok = false;
            }
            for (i, w) in at.windows(2).enumerate() {
                if w[1] <= w[0] {
                    out.push(Finding::error(
                        FindingCode::AtOrder,
                        format!("/when/rule/at/{}", i + 1),
                        format!("times of day must be in increasing order without repeats ({} does not come after {})", w[1], w[0]),
                    ));
                    at_ok = false;
                }
            }
        };
        match &self.when.rule {
            Rule::Daily { at } | Rule::Once { at, .. } => check_at(at, out),
            Rule::Weekly { on, at } => {
                check_at(at, out);
                if on.is_empty() || on.len() > 7 || on.windows(2).any(|w| w[1] <= w[0]) {
                    out.push(Finding::error(
                        FindingCode::WeeklyOn,
                        "/when/rule/on",
                        "choose 1 to 7 different weekdays, in the order mon, tue, wed, thu, fri, sat, sun",
                    ));
                }
            }
            Rule::Monthly { days, nth, weekday, at } => {
                check_at(at, out);
                monthly_findings(days.as_deref(), *nth, *weekday, out);
            }
            Rule::Interval { every_minutes, .. } => {
                if !(INTERVAL_MIN_MINUTES..=INTERVAL_MAX_MINUTES).contains(every_minutes) {
                    out.push(Finding::error(
                        FindingCode::IntervalEvery,
                        "/when/rule/every_minutes",
                        format!(
                            "the interval must be between {INTERVAL_MIN_MINUTES} and {INTERVAL_MAX_MINUTES} minutes (1 hour to 7 days)"
                        ),
                    ));
                }
            }
        }
        at_ok
    }

    fn jitter_findings(&self, out: &mut Vec<Finding>) {
        let j = self.when.jitter_secs;
        if j > JITTER_MAX_SECS {
            out.push(Finding::error(
                FindingCode::JitterRange,
                "/when/jitter_secs",
                format!("the random delay must be between 0 and {JITTER_MAX_SECS} seconds (6 hours)"),
            ));
            return;
        }
        let spacing_ok = match &self.when.rule {
            Rule::Interval { every_minutes, .. } => (INTERVAL_MIN_MINUTES..=INTERVAL_MAX_MINUTES).contains(every_minutes),
            Rule::Daily { at } | Rule::Weekly { at, .. } | Rule::Monthly { at, .. } | Rule::Once { at, .. } => {
                !at.is_empty() && at.len() <= AT_MAX && at.windows(2).all(|w| w[1] > w[0])
            }
        };
        if j > 0
            && spacing_ok
            && let Some(s) = self.nominal_spacing_secs()
            && j as u64 >= s
        {
            out.push(Finding::error(
                FindingCode::JitterSpacing,
                "/when/jitter_secs",
                format!("the random delay ({}) must be shorter than the time between runs ({})", jitter_phrase(j as u64), jitter_phrase(s)),
            ));
        }
    }

    fn window_findings(&self, at_ok: bool, out: &mut Vec<Finding>) {
        let Some(w) = &self.when.window else { return };
        if w.from == w.to {
            out.push(Finding::error(FindingCode::WindowEqual, "/when/window", "the window must start and end at different times"));
            return;
        }
        if at_ok {
            match &self.when.rule {
                Rule::Daily { at } | Rule::Weekly { at, .. } | Rule::Monthly { at, .. } | Rule::Once { at, .. } => {
                    for (i, t) in at.iter().enumerate() {
                        if !w.contains_clock(*t) {
                            out.push(Finding::error(
                                FindingCode::WindowAt,
                                format!("/when/rule/at/{i}"),
                                format!("{t} is outside the window {} to {}; every run time must be inside it", w.from, w.to),
                            ));
                        }
                    }
                }
                Rule::Interval { .. } => {}
            }
        }
        if self.changes_server() && w.nominal_minutes() < WINDOW_MIN_MINUTES_WHEN_MUTATING {
            out.push(Finding::error(
                FindingCode::WindowShort,
                "/when/window",
                format!("a window that allows changes must be at least {WINDOW_MIN_MINUTES_WHEN_MUTATING} minutes long"),
            ));
        }
    }

    fn blackout_findings(&self, out: &mut Vec<Finding>) {
        let list = &self.when.blackouts;
        if list.len() > BLACKOUTS_MAX {
            out.push(Finding::error(FindingCode::BlackoutCount, "/when/blackouts", format!("at most {BLACKOUTS_MAX} blackout periods")));
        }
        for (i, b) in list.iter().enumerate() {
            let path = format!("/when/blackouts/{i}");
            if b.to < b.from {
                out.push(Finding::error(
                    FindingCode::BlackoutReversed,
                    &path,
                    format!("the blackout {} to {} ends before it starts", b.from, b.to),
                ));
            } else if b.to.days_since_epoch() - b.from.days_since_epoch() + 1 > BLACKOUT_MAX_DAYS {
                out.push(Finding::error(FindingCode::BlackoutLong, &path, format!("a blackout may last at most {BLACKOUT_MAX_DAYS} days")));
            }
            if i > 0 && b.from <= list[i - 1].to {
                out.push(Finding::error(FindingCode::BlackoutOrder, &path, "blackouts must be in date order and must not overlap"));
            }
            if b.why.chars().count() > WHY_MAX || !plain(&b.why, false) {
                out.push(Finding::error(
                    FindingCode::BlackoutWhy,
                    format!("{path}/why"),
                    format!("the reason must be at most {WHY_MAX} plain characters"),
                ));
            }
        }
    }

    fn step_findings(&self, out: &mut Vec<Finding>) {
        let steps = &self.steps;
        if steps.is_empty() || steps.len() > STEPS_MAX {
            out.push(Finding::error(FindingCode::StepsCount, "/steps", format!("a schedule needs 1 to {STEPS_MAX} steps")));
        }
        for (i, step) in steps.iter().enumerate() {
            let path = format!("/steps/{i}");
            match step {
                Step::Task { id, .. } => {
                    if !slug_ok(id, ID_MAX) {
                        out.push(Finding::error(
                            FindingCode::TaskIdInvalid,
                            format!("{path}/id"),
                            format!("{} is not a valid task id", quoted(id)),
                        ));
                    }
                    if steps[..i].iter().any(|o| matches!(o, Step::Task { id: other, .. } if other == id)) {
                        out.push(Finding::error(FindingCode::StepDuplicate, &path, format!("the task {} appears twice", quoted(id))));
                    }
                }
                other => {
                    if steps[..i].iter().any(|o| o.kind() == other.kind()) {
                        out.push(Finding::error(FindingCode::StepDuplicate, &path, format!("{} can appear only once", other.kind())));
                    }
                }
            }
            if i > 0 && matches!(step, Step::Plan { .. }) {
                out.push(Finding::error(FindingCode::StepPlanFirst, &path, "the check step must come first"));
            }
            if i + 1 < steps.len() && matches!(step, Step::Reboot { .. }) {
                out.push(Finding::error(FindingCode::StepRebootLast, &path, "the reboot step must be the last step"));
            }
        }
        if self.has_reboot() {
            if self.when.window.is_none() {
                out.push(Finding::error(FindingCode::RebootNeedsWindow, "/when/window", "a reboot step requires a window"));
            }
            if self.limits.max_reboots_per_7d.is_none() {
                out.push(Finding::error(
                    FindingCode::RebootNeedsBudget,
                    "/limits/max_reboots_per_7d",
                    "a reboot step requires a limit on reboots per 7 days (1 to 7)",
                ));
            }
        }
    }

    fn limit_findings(&self, out: &mut Vec<Finding>) {
        let l = &self.limits;
        let mut range = |value: u32, (lo, hi): (u32, u32), field: &str, label: &str| {
            if !(lo..=hi).contains(&value) {
                out.push(Finding::error(FindingCode::LimitRange, format!("/limits/{field}"), limit_text(label, lo, hi)));
            }
        };
        range(l.max_start_delay_minutes, MAX_START_DELAY, "max_start_delay_minutes", "the longest start delay (minutes)");
        range(l.max_runtime_minutes, MAX_RUNTIME, "max_runtime_minutes", "the longest run time (minutes)");
        if let Some(n) = l.max_reboots_per_7d {
            range(n, (MAX_REBOOTS_PER_7D.0 as u32, MAX_REBOOTS_PER_7D.1 as u32), "max_reboots_per_7d", "the reboots per 7 days");
        }
        range(l.min_gap_minutes, MIN_GAP, "min_gap_minutes", "the minimum gap (minutes)");
        range(
            l.pause_after_failures,
            (PAUSE_AFTER_FAILURES.0 as u32, PAUSE_AFTER_FAILURES.1 as u32),
            "pause_after_failures",
            "the failures before pausing",
        );
        if !(GRACE.0..=GRACE.1).contains(&self.missed.grace_minutes) {
            out.push(Finding::error(
                FindingCode::MissedRange,
                "/missed/grace_minutes",
                format!("the catch-up grace must be between {} and {} minutes", GRACE.0, GRACE.1),
            ));
        }
        if self.missed.mode == MissedMode::RunOnce && self.has_reboot() {
            out.push(Finding::error(
                FindingCode::MissedRunOnceReboot,
                "/missed/mode",
                "\"run once whenever\" cannot be used with a reboot step; choose \"skip\" or \"run once if still in the window\"",
            ));
        }
        if let RetrySetting::Explicit(r) = self.retry {
            let mut ok = true;
            for (value, (lo, hi), field, label) in [
                (r.every_minutes, RETRY_EVERY, "every_minutes", "the retry interval (minutes)"),
                (r.for_minutes, RETRY_FOR, "for_minutes", "the retry period (minutes)"),
            ] {
                if !(lo..=hi).contains(&value) {
                    ok = false;
                    out.push(Finding::error(FindingCode::RetryRange, format!("/retry/{field}"), limit_text(label, lo, hi)));
                }
            }
            let d = l.max_start_delay_minutes;
            if ok && (MAX_START_DELAY.0..=MAX_START_DELAY.1).contains(&d) && r.for_minutes > d {
                out.push(Finding::error(
                    FindingCode::RetryTooLong,
                    "/retry/for_minutes",
                    format!("retrying for {} minutes cannot be longer than the longest start delay ({d} minutes)", r.for_minutes),
                ));
            }
        }
    }
}

fn monthly_findings(days: Option<&[DayOfMonth]>, nth: Option<Nth>, weekday: Option<Weekday>, out: &mut Vec<Finding>) {
    let by_days = days.is_some() && nth.is_none() && weekday.is_none();
    let by_nth = days.is_none() && nth.is_some() && weekday.is_some();
    if !(by_days || by_nth) {
        out.push(Finding::error(FindingCode::MonthlyShape, "/when/rule", "a monthly rule needs either days, or nth together with weekday"));
        return;
    }
    if let Some(days) = days {
        if days.is_empty() || days.len() > DAYS_MAX {
            out.push(Finding::error(
                FindingCode::MonthlyDaysCount,
                "/when/rule/days",
                format!("choose 1 to {DAYS_MAX} different days of the month"),
            ));
        }
        for (i, d) in days.iter().enumerate() {
            let path = format!("/when/rule/days/{i}");
            if let DayOfMonth::Day(n) = d {
                match n {
                    29..=31 => out.push(Finding::error(
                        FindingCode::MonthlyDayRange,
                        &path,
                        "days 29 to 31 are not allowed because some months are shorter; use \"last\" for the last day of the month",
                    )),
                    1..=28 => {}
                    _ => out.push(Finding::error(FindingCode::MonthlyDayRange, &path, format!("{n} is not a day of the month"))),
                }
            }
            if i > 0 && *d <= days[i - 1] {
                out.push(Finding::error(
                    FindingCode::MonthlyDaysOrder,
                    &path,
                    "days must be in increasing order without repeats, with \"last\" at the end",
                ));
            }
        }
    }
    if let Some(n) = nth
        && !matches!(n, Nth::N(1..=4) | Nth::Last)
    {
        out.push(Finding::error(FindingCode::MonthlyNth, "/when/rule/nth", "nth must be 1, 2, 3, 4 or \"last\""));
    }
}
