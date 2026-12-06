//! The reply to a schedule dry run: every field is an integer, a string or a closed enum, so the reply is `Eq` and
//! stays small. It echoes only validated names (zone, task ids, slot keys, fixed phrases), never the document's
//! `title`, `note` or blackout `why`.

use super::Schedule;
use super::civil::Weekday;
use super::findings::Finding;
use serde::{Deserialize, Serialize};

/// What a dry run evaluates. Only a candidate document exists until the schedule store does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScheduleTarget {
    Candidate { schedule: Box<Schedule> },
}

/// Who did the calendar maths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Computed {
    /// The server's own tz data and zone (the daemon's executor).
    Host,
    /// The computer asking, with its own tz data: not authoritative for the server.
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneSourceKind {
    System,
    Bundled,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneReport {
    /// The zone the schedule uses (for `host`, the zone it stands for). Empty when it could not be resolved.
    pub name: String,
    /// The zone the evaluating computer reports as its own, when it can be read.
    pub host_zone: Option<String>,
    pub source: ZoneSourceKind,
    pub tzdata_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunNote {
    /// The wall-clock time does not exist that day (clocks go forward); the run is at the first instant after the gap.
    Gap { asked: String },
    /// The wall-clock time happens twice (clocks go back); the run is at the first one.
    Fold,
    /// Other slots that fall on the same instant; they run once, under this slot's key.
    Merged { with: Vec<String> },
    /// The random delay was capped.
    JitterClipped { cap_secs: u32, by: ClipReason },
    /// A clock change left the window empty that day.
    EmptyWindowDay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipReason {
    Window,
    NextRun,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewRun {
    /// `2026-12-08T03:30`, or for an interval `anchor+17`.
    pub slot: String,
    /// Of the nominal local date.
    pub weekday: Weekday,
    /// `due` shown in the zone, `2026-12-08T03:30:00`.
    pub local_due: String,
    /// `latest` shown in the zone.
    pub local_latest: String,
    /// Unix seconds UTC; the earliest the run can start.
    pub due: i64,
    /// Unix seconds UTC; the latest it can start (`due` plus the random delay's cap).
    pub latest: i64,
    /// The zone's offset at `due`.
    pub utc_offset_secs: i32,
    pub zone_abbrev: Option<String>,
    pub notes: Vec<RunNote>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    Blackout,
    Window,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewSkip {
    pub reason: SkipReason,
    pub first_slot: String,
    pub last_slot: String,
    pub count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<RunNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviewItem {
    Run(PreviewRun),
    Skipped(PreviewSkip),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeverReason {
    RuleEnded,
    Blackouts,
    Window,
    SearchLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeverFires {
    pub reason: NeverReason,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    /// Found as many runs as asked for.
    Count,
    /// A finite rule has nothing after this.
    NoMoreSlots,
    /// The date range (3660 days, or the year 2099) ran out.
    Horizon,
    /// The candidate budget (50,000) ran out.
    Candidates,
    /// The reply's item limit was reached.
    Items,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchStats {
    pub examined: u32,
    pub days: u32,
    pub stop: Stop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchedulePreview {
    /// No finding of severity `error`.
    pub valid: bool,
    pub computed_by: Computed,
    /// Unix seconds UTC.
    pub now: i64,
    pub from: i64,
    pub zone: Option<ZoneReport>,
    /// Present when the document has no error finding.
    pub sentence: Option<String>,
    pub findings: Vec<Finding>,
    /// Runs and folded skipped periods, in time order.
    pub items: Vec<PreviewItem>,
    /// How many of `items` are runs.
    pub runs: u32,
    /// The search stopped because it found as many runs as asked for; more follow.
    pub more: bool,
    pub never_fires: Option<NeverFires>,
    pub search: SearchStats,
    pub content_hash: Option<String>,
}
