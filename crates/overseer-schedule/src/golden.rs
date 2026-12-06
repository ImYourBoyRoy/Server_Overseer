//! The golden schedule vectors (`tests/golden/schedule_vectors.json`) and how to compare a preview with one. The same
//! file is run through this crate, the CLI (`schedule preview --local`), the app's backend and the executor, which is
//! how "the preview in the app equals the CLI" is checked. Expected values were taken from `zdump` and from calendar
//! arithmetic done outside this crate, never from this crate's own output.

use crate::time::parse_instant;
use crate::zone::Epoch;
use overseer_proto::schedule::preview::{NeverReason, PreviewItem, SchedulePreview, SkipReason};
use overseer_proto::schedule::{FindingCode, Schedule};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Expect {
    pub valid: bool,
    /// `run:<due as RFC 3339 UTC>` and `skip:<reason>:<first slot>:<last slot>:<count>`, in time order.
    #[serde(default)]
    pub items: Vec<String>,
    /// Finding codes in catalogue order, leaving out the two that depend on the machine's own data and zone
    /// (`zone_data`, `host_zone_is_local`).
    #[serde(default)]
    pub codes: Vec<String>,
    #[serde(default)]
    pub never_fires: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Vector {
    pub name: String,
    pub row: String,
    #[serde(default)]
    pub note: String,
    pub schedule: Schedule,
    pub now: String,
    #[serde(default)]
    pub from: Option<String>,
    pub count: u8,
    /// The result depends on the clock reading (`once` in the past), so a daemon that reads the real clock cannot
    /// reproduce it.
    #[serde(default)]
    pub needs_now: bool,
    pub expect: Expect,
}

impl Vector {
    pub fn now_epoch(&self) -> Epoch {
        parse_instant(&self.now).expect("a vector's now is a valid time")
    }

    /// The search start: the vector's `from`, else its `now`.
    pub fn from_epoch(&self) -> Epoch {
        self.from.as_deref().map_or_else(|| self.now_epoch(), |f| parse_instant(f).expect("a vector's from is a valid time"))
    }

    /// `Ok` when the preview matches this vector, else what differs.
    pub fn check(&self, p: &SchedulePreview) -> Result<(), String> {
        let (items, codes) = signature(p);
        let never = p.never_fires.as_ref().map(|n| match n.reason {
            NeverReason::RuleEnded => "rule_ended",
            NeverReason::Blackouts => "blackouts",
            NeverReason::Window => "window",
            NeverReason::SearchLimit => "search_limit",
        });
        let mut problems = Vec::new();
        if p.valid != self.expect.valid {
            problems.push(format!("valid: got {}, want {}", p.valid, self.expect.valid));
        }
        if items != self.expect.items {
            problems.push(format!("items: got {items:?}, want {:?}", self.expect.items));
        }
        if codes != self.expect.codes {
            problems.push(format!("codes: got {codes:?}, want {:?}", self.expect.codes));
        }
        if never != self.expect.never_fires.as_deref() {
            problems.push(format!("never_fires: got {never:?}, want {:?}", self.expect.never_fires));
        }
        if problems.is_empty() { Ok(()) } else { Err(format!("vector {}: {}", self.name, problems.join("; "))) }
    }
}

pub fn load(text: &str) -> Vec<Vector> {
    serde_json::from_str(text).expect("the golden vectors parse")
}

/// The comparable part of a preview: its items as strings, and its finding codes.
pub fn signature(p: &SchedulePreview) -> (Vec<String>, Vec<String>) {
    let items = p
        .items
        .iter()
        .map(|i| match i {
            PreviewItem::Run(r) => format!("run:{}", crate::time::format_utc(r.due)),
            PreviewItem::Skipped(s) => {
                let why = match s.reason {
                    SkipReason::Blackout => "blackout",
                    SkipReason::Window => "window",
                };
                format!("skip:{why}:{}:{}:{}", s.first_slot, s.last_slot, s.count)
            }
        })
        .collect();
    let codes = p
        .findings
        .iter()
        .filter(|f| !matches!(f.code, FindingCode::ZoneData | FindingCode::HostZoneIsLocal))
        .map(|f| serde_json::to_value(f.code).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default())
        .collect();
    (items, codes)
}
