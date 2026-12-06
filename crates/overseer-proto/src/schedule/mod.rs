//! The schedule document: what a person (or the app's builder) writes, and everything about it that needs no clock and
//! no time zone. Types, bounds, the canonical form and hash, and the zone-free validation rules (in [`findings`]).
//!
//! Time-zone and calendar-search work lives in the `overseer-schedule` crate, which depends on this one: the `apply` step
//! embeds [`crate::RunOptions`], and the daemon's `Operation` embeds this document, so the document has to live here.
//!
//! Strictness: every struct refuses unknown fields and a malformed civil value (`HH:MM`, a date) fails at decode with
//! serde's own message. Every other mistake is a [`findings::Finding`], so a draft can be explained instead of refused.

pub mod civil;
pub mod consts;
pub mod findings;
pub mod preview;

pub use civil::{Date, DayOfMonth, LocalDateTime, Nth, TimeOfDay, Weekday, display_date_from_days};
pub use findings::{Finding, FindingCode, Severity};
pub use preview::{
    ClipReason, Computed, NeverFires, NeverReason, PreviewItem, PreviewRun, PreviewSkip, RunNote, SchedulePreview, ScheduleTarget,
    SearchStats, SkipReason, Stop, ZoneReport, ZoneSourceKind,
};

use crate::{ProtoError, RunOptions, err};
use consts::*;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub when: When,
    pub steps: Vec<Step>,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub missed: Missed,
    /// Omitted: the default retry; `null`: no retry; an object: exactly that.
    #[serde(default, skip_serializing_if = "RetrySetting::is_default")]
    pub retry: RetrySetting,
    /// Where a pushed copy came from. Informational; not content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// Daemon fields: accepted so a read-back document parses, ignored by a dry run, never content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct When {
    /// `"UTC"`, `"host"` or an IANA zone name.
    pub tz: String,
    pub rule: Rule,
    #[serde(default)]
    pub jitter_secs: u32,
    #[serde(default)]
    pub window: Option<Window>,
    #[serde(default)]
    pub blackouts: Vec<Blackout>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    Daily {
        at: Vec<TimeOfDay>,
    },
    Weekly {
        on: Vec<Weekday>,
        at: Vec<TimeOfDay>,
    },
    Monthly {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        days: Option<Vec<DayOfMonth>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nth: Option<Nth>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weekday: Option<Weekday>,
        at: Vec<TimeOfDay>,
    },
    Once {
        on: Date,
        at: Vec<TimeOfDay>,
    },
    Interval {
        every_minutes: u32,
        anchor: LocalDateTime,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub from: TimeOfDay,
    pub to: TimeOfDay,
}

impl Window {
    /// Whether the window runs past midnight (`from` later than `to`).
    pub fn crosses_midnight(&self) -> bool {
        self.from > self.to
    }

    /// Length in minutes by the clock face (not by the instants, which a clock change can lengthen or shorten).
    pub fn nominal_minutes(&self) -> u32 {
        let (f, t) = (self.from.minutes() as u32, self.to.minutes() as u32);
        if t > f { t - f } else { t + 1440 - f }
    }

    /// A pure clock-time test (zone free): is `t` in `[from, to)`, reading a crossing window circularly.
    pub fn contains_clock(&self, t: TimeOfDay) -> bool {
        if self.from < self.to { self.from <= t && t < self.to } else { t >= self.from || t < self.to }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blackout {
    pub from: Date,
    pub to: Date,
    #[serde(default)]
    pub why: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnRefused {
    #[default]
    Stop,
    Continue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Plan {
        #[serde(default)]
        on_refused: OnRefused,
    },
    Apply {
        /// Per-run options. The device's saved update settings are floors: a schedule can only tighten them.
        #[serde(default, skip_serializing_if = "RunOptions::is_default")]
        options: RunOptions,
        #[serde(default)]
        on_refused: OnRefused,
    },
    RestartServices {
        #[serde(default)]
        on_refused: OnRefused,
    },
    Reboot {
        #[serde(default)]
        on_refused: OnRefused,
    },
    Task {
        id: String,
        #[serde(default)]
        on_refused: OnRefused,
    },
}

impl Step {
    pub fn kind(&self) -> &'static str {
        match self {
            Step::Plan { .. } => "plan",
            Step::Apply { .. } => "apply",
            Step::RestartServices { .. } => "restart_services",
            Step::Reboot { .. } => "reboot",
            Step::Task { .. } => "task",
        }
    }

    pub fn on_refused(&self) -> OnRefused {
        match self {
            Step::Plan { on_refused }
            | Step::Apply { on_refused, .. }
            | Step::RestartServices { on_refused }
            | Step::Reboot { on_refused }
            | Step::Task { on_refused, .. } => *on_refused,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub max_start_delay_minutes: u32,
    pub max_runtime_minutes: u32,
    pub max_reboots_per_7d: Option<u32>,
    pub min_gap_minutes: u32,
    pub pause_after_failures: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_start_delay_minutes: MAX_START_DELAY_DEFAULT,
            max_runtime_minutes: MAX_RUNTIME_DEFAULT,
            max_reboots_per_7d: None,
            min_gap_minutes: MIN_GAP_DEFAULT,
            pause_after_failures: PAUSE_AFTER_FAILURES_DEFAULT as u32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedMode {
    Skip,
    #[default]
    RunOnceInWindow,
    RunOnce,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Missed {
    pub mode: MissedMode,
    pub grace_minutes: u32,
}

impl Default for Missed {
    fn default() -> Self {
        Missed { mode: MissedMode::default(), grace_minutes: GRACE_DEFAULT }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retry {
    pub every_minutes: u32,
    pub for_minutes: u32,
}

/// Three states, because "omitted" and "written as the default" differ once the longest start delay is lowered:
/// omitted follows `max_start_delay_minutes` (never longer), an explicit value is checked strictly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RetrySetting {
    #[default]
    Default,
    Off,
    Explicit(Retry),
}

impl RetrySetting {
    pub fn is_default(&self) -> bool {
        matches!(self, RetrySetting::Default)
    }
}

impl Serialize for RetrySetting {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            RetrySetting::Off => s.serialize_none(),
            RetrySetting::Explicit(r) => r.serialize(s),
            // Never written by `Schedule` (it skips the default); the nominal default for a stand-alone use.
            RetrySetting::Default => Retry { every_minutes: RETRY_EVERY_DEFAULT, for_minutes: RETRY_FOR_DEFAULT }.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for RetrySetting {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Option::<Retry>::deserialize(d)? {
            None => RetrySetting::Off,
            Some(r) => RetrySetting::Explicit(r),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub template: String,
    pub template_revision: u64,
}

impl Schedule {
    /// Sizes only, so an oversized request is refused cheaply. Every rule of the design is a finding instead.
    pub fn check_bounds(&self) -> Result<(), ProtoError> {
        let big = |field: &str| err::<()>(format!("the schedule document is too large ({field})"));
        let f = BOUND_FACTOR;
        if self.id.len() > ID_MAX * f {
            return big("id");
        }
        if self.title.chars().count() > TITLE_MAX * f {
            return big("title");
        }
        if self.note.chars().count() > NOTE_MAX * f {
            return big("note");
        }
        if self.when.tz.len() > TZ_MAX * f {
            return big("tz");
        }
        if self.steps.len() > STEPS_MAX * f {
            return big("steps");
        }
        match &self.when.rule {
            Rule::Daily { at } | Rule::Once { at, .. } if at.len() > AT_MAX * f => return big("at"),
            Rule::Weekly { on, at } if at.len() > AT_MAX * f || on.len() > 7 * f => return big("on or at"),
            Rule::Monthly { days, at, .. } if at.len() > AT_MAX * f || days.as_ref().is_some_and(|d| d.len() > DAYS_MAX * f) => {
                return big("days or at");
            }
            _ => {}
        }
        if self.when.blackouts.len() > BLACKOUTS_MAX * f {
            return big("blackouts");
        }
        if self.when.blackouts.iter().any(|b| b.why.chars().count() > WHY_MAX * f) {
            return big("blackout reason");
        }
        for s in &self.steps {
            match s {
                Step::Task { id, .. } if id.len() > ID_MAX * f => return big("task id"),
                Step::Apply { options, .. } if options.skip.len() > crate::SkipStage::ALL.len() => return big("skip list"),
                _ => {}
            }
        }
        Ok(())
    }

    /// Sort and deduplicate the set-like lists (`at`, `on`, `days`, `skip`) and order the blackouts. The builder
    /// and the canonical form use it; validation refuses a document that is not already in this form.
    pub fn normalized(mut self) -> Schedule {
        match &mut self.when.rule {
            Rule::Daily { at } | Rule::Once { at, .. } => {
                at.sort();
                at.dedup();
            }
            Rule::Weekly { on, at } => {
                on.sort();
                on.dedup();
                at.sort();
                at.dedup();
            }
            Rule::Monthly { days, at, .. } => {
                at.sort();
                at.dedup();
                if let Some(d) = days {
                    d.sort();
                    d.dedup();
                }
            }
            Rule::Interval { .. } => {}
        }
        self.when.blackouts.sort_by_key(|b| (b.from, b.to));
        for step in &mut self.steps {
            if let Step::Apply { options, .. } = step {
                options.skip = crate::SkipStage::ALL.into_iter().filter(|s| options.skip.contains(s)).collect();
            }
        }
        self
    }

    /// The document with every default written and the daemon fields and `origin` removed, as a JSON value.
    fn canonical_value(&self) -> Value {
        let s = self.clone().normalized();
        let retry = match s.effective_retry() {
            Some(r) => json!({ "every_minutes": r.every_minutes, "for_minutes": r.for_minutes }),
            None => Value::Null,
        };
        let mut when = serde_json::to_value(&s.when).unwrap_or(Value::Null);
        if let Some(rule) = when.get_mut("rule").and_then(Value::as_object_mut)
            && rule.get("kind").and_then(Value::as_str) == Some("monthly")
        {
            for key in ["days", "nth", "weekday"] {
                rule.entry(key).or_insert(Value::Null);
            }
        }
        let steps: Vec<Value> = s
            .steps
            .iter()
            .map(|step| {
                let mut v = serde_json::to_value(step).unwrap_or(Value::Null);
                if let (Step::Apply { options, .. }, Some(obj)) = (step, v.as_object_mut()) {
                    obj.insert(
                        "options".into(),
                        json!({ "safe_upgrade": options.safe_upgrade, "autoclean": options.autoclean, "skip": options.skip_names() }),
                    );
                }
                v
            })
            .collect();
        json!({
            "id": s.id,
            "title": s.title,
            "note": s.note,
            "enabled": s.enabled,
            "when": when,
            "steps": steps,
            "limits": serde_json::to_value(&s.limits).unwrap_or(Value::Null),
            "missed": serde_json::to_value(&s.missed).unwrap_or(Value::Null),
            "retry": retry,
        })
    }

    /// Sorted keys, no whitespace, integers only, every default written, content fields only. The text is written
    /// here, not by `serde_json`, so a change of the map type elsewhere in a dependency tree cannot change a hash.
    pub fn canonical_json(&self) -> String {
        let mut out = String::new();
        write_canonical(&self.canonical_value(), &mut out);
        out
    }

    /// `"sha256:"` and 64 lowercase hex digits over [`Schedule::canonical_json`].
    pub fn content_hash(&self) -> String {
        let digest = Sha256::digest(self.canonical_json().as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        format!("sha256:{hex}")
    }

    /// What the retry setting means for this document: omitted follows the longest start delay, `null` is none.
    pub fn effective_retry(&self) -> Option<Retry> {
        match self.retry {
            RetrySetting::Off => None,
            RetrySetting::Explicit(r) => Some(r),
            RetrySetting::Default => {
                Some(Retry { every_minutes: RETRY_EVERY_DEFAULT, for_minutes: RETRY_FOR_DEFAULT.min(self.limits.max_start_delay_minutes) })
            }
        }
    }

    /// How late a catch-up may be: the smaller of the grace and the longest start delay; `None` when nothing catches up.
    pub fn effective_catch_up_minutes(&self) -> Option<u32> {
        match self.missed.mode {
            MissedMode::Skip => None,
            _ => Some(self.missed.grace_minutes.min(self.limits.max_start_delay_minutes)),
        }
    }

    /// Whether a step changes the server (everything but `plan`).
    pub fn changes_server(&self) -> bool {
        self.steps.iter().any(|s| !matches!(s, Step::Plan { .. }))
    }

    pub fn has_reboot(&self) -> bool {
        self.steps.iter().any(|s| matches!(s, Step::Reboot { .. }))
    }

    pub fn rule_kind(&self) -> &'static str {
        match self.when.rule {
            Rule::Daily { .. } => "daily",
            Rule::Weekly { .. } => "weekly",
            Rule::Monthly { .. } => "monthly",
            Rule::Once { .. } => "once",
            Rule::Interval { .. } => "interval",
        }
    }

    /// The nominal time between two runs in seconds where one exists: the interval, or the smallest gap between the
    /// times of day (a daily rule also counts the wrap to the next day). `None` for a single time on a longer cycle.
    pub fn nominal_spacing_secs(&self) -> Option<u64> {
        let gaps = |at: &[TimeOfDay], wrap: bool| -> Option<u64> {
            let mut best: Option<u64> = None;
            let mut note = |m: u64| best = Some(best.map_or(m, |b| b.min(m)));
            for w in at.windows(2) {
                if w[1] > w[0] {
                    note((w[1].minutes() - w[0].minutes()) as u64);
                }
            }
            if wrap && let (Some(first), Some(last)) = (at.first(), at.last()) {
                note(1440 - (last.minutes() as u64).saturating_sub(first.minutes() as u64));
            }
            best.map(|m| m * 60)
        };
        match &self.when.rule {
            Rule::Interval { every_minutes, .. } => Some(*every_minutes as u64 * 60),
            Rule::Daily { at } => gaps(at, true),
            Rule::Weekly { at, .. } | Rule::Monthly { at, .. } | Rule::Once { at, .. } => gaps(at, false),
        }
    }
}

fn write_canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push(':');
                write_canonical(&map[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&serde_json::to_string(other).unwrap_or_default()),
    }
}

fn plural(n: u64, unit: &str) -> String {
    if n == 1 { format!("{n} {unit}") } else { format!("{n} {unit}s") }
}

/// `6 hours`, `1 hour`, `90 minutes`, `20 minutes`, `45 seconds`: whole hours, else whole minutes, else seconds.
pub fn jitter_phrase(secs: u64) -> String {
    if secs >= 3600 && secs.is_multiple_of(3600) {
        plural(secs / 3600, "hour")
    } else if secs >= 60 && secs.is_multiple_of(60) {
        plural(secs / 60, "minute")
    } else {
        plural(secs, "second")
    }
}

/// `2 hours`, `90 minutes`: whole hours, else minutes.
pub fn minutes_phrase(minutes: u32) -> String {
    if minutes >= 60 && minutes.is_multiple_of(60) { plural(minutes as u64 / 60, "hour") } else { plural(minutes as u64, "minute") }
}
