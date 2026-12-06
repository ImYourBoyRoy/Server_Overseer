//! The time-zone seam: what the calendar code needs from a zone, as two small traits, plus a zone that needs no data
//! (`UTC`) and an independent rule-based fixture used as a test oracle. Only `zone_jiff.rs` names a tz library.

use overseer_proto::schedule::preview::ZoneSourceKind;
use overseer_proto::schedule::{Date, LocalDateTime};
use std::fmt;
use std::sync::Arc;

/// Unix seconds, UTC.
pub type Epoch = i64;

/// What a wall-clock time (at second 0) means in a zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Unique(Epoch),
    /// The time does not exist (clocks go forward); `transition` is the first instant after the gap.
    Gap {
        transition: Epoch,
    },
    /// The time happens twice (clocks go back).
    Fold {
        first: Epoch,
        second: Epoch,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetInfo {
    pub offset_secs: i32,
    pub abbrev: Option<String>,
}

/// How a local time became an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Plain,
    Gap,
    Fold,
}

pub trait ZoneRules: Send + Sync {
    fn name(&self) -> &str;
    fn resolve(&self, local: LocalDateTime) -> Resolution;
    fn offset_at(&self, at: Epoch) -> OffsetInfo;
}

/// The one function every local time goes through (slots, interval anchors, window edges): a unique time is itself, a
/// gap gives the first instant after it, a fold gives the first occurrence. Non-decreasing in the local time.
pub fn instant_of(zone: &dyn ZoneRules, local: LocalDateTime) -> (Epoch, SlotKind) {
    match zone.resolve(local) {
        Resolution::Unique(t) => (t, SlotKind::Plain),
        Resolution::Gap { transition } => (transition, SlotKind::Gap),
        Resolution::Fold { first, .. } => (first, SlotKind::Fold),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneError {
    /// Not a usable name (see `tz_name_ok`).
    BadName {
        name: String,
    },
    Unknown {
        name: String,
    },
    /// Found, but the data spells it differently.
    WrongCase {
        given: String,
        canonical: String,
    },
    /// No time-zone data at all (only UTC works).
    NoData,
    /// The evaluating computer's own zone could not be read.
    HostUnknown,
}

impl fmt::Display for ZoneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ZoneError::BadName { name } => write!(f, "{name:?} is not a usable time zone name"),
            ZoneError::Unknown { name } => write!(f, "no time zone named {name:?}"),
            ZoneError::WrongCase { given, canonical } => write!(f, "write the time zone as {canonical}, not {given}"),
            ZoneError::NoData => f.write_str("no time zone data was found"),
            ZoneError::HostUnknown => f.write_str("the computer's time zone could not be read"),
        }
    }
}

impl std::error::Error for ZoneError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneSourceReport {
    pub kind: ZoneSourceKind,
    pub version: Option<String>,
}

pub trait ZoneSource: Send + Sync {
    /// `UTC` never needs data.
    fn zone(&self, name: &str) -> Result<Arc<dyn ZoneRules>, ZoneError>;
    /// The evaluating computer's own zone as a name `zone` accepts.
    fn host_zone(&self) -> Result<String, ZoneError>;
    fn report(&self) -> ZoneSourceReport;
}

/// A local time read as if it were UTC, in seconds.
pub fn local_epoch(local: LocalDateTime) -> Epoch {
    local.date.days_since_epoch() * 86_400 + local.time.minutes() as i64 * 60
}

/// `UTC`: no data, no transitions.
#[derive(Debug, Clone, Copy, Default)]
pub struct UtcZone;

impl ZoneRules for UtcZone {
    fn name(&self) -> &str {
        "UTC"
    }
    fn resolve(&self, local: LocalDateTime) -> Resolution {
        Resolution::Unique(local_epoch(local))
    }
    fn offset_at(&self, _at: Epoch) -> OffsetInfo {
        OffsetInfo { offset_secs: 0, abbrev: Some("UTC".into()) }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The test oracle: a zone built from an explicit list of transitions, written without any tz library.

/// One transition: from `at` on, the offset is `offset_secs` and the abbreviation `abbrev`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub at: Epoch,
    pub offset_secs: i32,
    pub abbrev: String,
}

/// A zone defined by an initial offset and a sorted list of transitions. `us_rule` builds the United States rule
/// (second Sunday of March at 02:00 standard time forward, first Sunday of November at 02:00 daylight time back) for
/// 2000 to 2099 from this crate's own calendar arithmetic, so it agrees with a library only if both are right.
#[derive(Debug, Clone)]
pub struct FixtureZone {
    name: String,
    initial: (i32, String),
    transitions: Vec<Transition>,
}

impl FixtureZone {
    pub fn explicit(name: &str, initial_offset_secs: i32, initial_abbrev: &str, transitions: Vec<Transition>) -> FixtureZone {
        FixtureZone { name: name.into(), initial: (initial_offset_secs, initial_abbrev.into()), transitions }
    }

    pub fn fixed(name: &str, offset_secs: i32, abbrev: &str) -> FixtureZone {
        FixtureZone::explicit(name, offset_secs, abbrev, Vec::new())
    }

    pub fn us_rule(name: &str, std_secs: i32, dst_secs: i32, std_abbrev: &str, dst_abbrev: &str) -> FixtureZone {
        let mut transitions = Vec::new();
        for year in 2000..=2099i16 {
            let nth_sunday = |month: u8, n: u8| -> Date {
                let first = Date::new(year, month, 1).expect("valid");
                let offset = (7 - first.weekday().index() as i64 + 6) % 7; // days to the first Sunday
                first.add_days(offset + 7 * (n as i64 - 1)).expect("in range")
            };
            let spring = nth_sunday(3, 2).days_since_epoch() * 86_400 + 2 * 3600 - std_secs as i64;
            let autumn = nth_sunday(11, 1).days_since_epoch() * 86_400 + 2 * 3600 - dst_secs as i64;
            transitions.push(Transition { at: spring, offset_secs: dst_secs, abbrev: dst_abbrev.into() });
            transitions.push(Transition { at: autumn, offset_secs: std_secs, abbrev: std_abbrev.into() });
        }
        FixtureZone::explicit(name, std_secs, std_abbrev, transitions)
    }

    fn info_at(&self, at: Epoch) -> (i32, &str) {
        let n = self.transitions.partition_point(|t| t.at <= at);
        match n.checked_sub(1) {
            Some(i) => (self.transitions[i].offset_secs, &self.transitions[i].abbrev),
            None => (self.initial.0, &self.initial.1),
        }
    }
}

impl ZoneRules for FixtureZone {
    fn name(&self) -> &str {
        &self.name
    }

    fn resolve(&self, local: LocalDateTime) -> Resolution {
        let l = local_epoch(local);
        let mut offsets: Vec<i32> = vec![self.initial.0];
        offsets.extend(self.transitions.iter().map(|t| t.offset_secs));
        offsets.sort_unstable();
        offsets.dedup();
        let mut valid: Vec<Epoch> = offsets.iter().map(|o| l - *o as i64).filter(|t| self.info_at(*t).0 as i64 == l - *t).collect();
        valid.sort_unstable();
        valid.dedup();
        match valid.as_slice() {
            [t] => Resolution::Unique(*t),
            [first, second, ..] => Resolution::Fold { first: *first, second: *second },
            [] => {
                let hi = *offsets.last().unwrap_or(&0) as i64;
                let early = l - hi;
                let n = self.transitions.partition_point(|t| t.at <= early);
                let transition = self.transitions.get(n).map_or(early, |t| t.at);
                Resolution::Gap { transition }
            }
        }
    }

    fn offset_at(&self, at: Epoch) -> OffsetInfo {
        let (offset_secs, abbrev) = self.info_at(at);
        OffsetInfo { offset_secs, abbrev: Some(abbrev.to_string()) }
    }
}

/// Named fixture zones plus `UTC`; no file access. `host` is the name given to `with_host_zone`.
#[derive(Default)]
pub struct FixtureZones {
    zones: Vec<(String, Arc<dyn ZoneRules>)>,
    host: Option<String>,
}

impl FixtureZones {
    pub fn new() -> FixtureZones {
        FixtureZones::default()
    }
    pub fn with_zone(mut self, zone: FixtureZone) -> FixtureZones {
        self.zones.push((zone.name().to_string(), Arc::new(zone)));
        self
    }
    pub fn with_host_zone(mut self, name: Option<&str>) -> FixtureZones {
        self.host = name.map(str::to_string);
        self
    }
    /// The United States fixture used by the oracle tests.
    pub fn us() -> FixtureZones {
        FixtureZones::new().with_zone(FixtureZone::us_rule("America/Chicago", -6 * 3600, -5 * 3600, "CST", "CDT"))
    }
}

impl ZoneSource for FixtureZones {
    fn zone(&self, name: &str) -> Result<Arc<dyn ZoneRules>, ZoneError> {
        if name == "UTC" {
            return Ok(Arc::new(UtcZone));
        }
        self.zones.iter().find(|(n, _)| n == name).map(|(_, z)| z.clone()).ok_or_else(|| ZoneError::Unknown { name: name.into() })
    }
    fn host_zone(&self) -> Result<String, ZoneError> {
        self.host.clone().ok_or(ZoneError::HostUnknown)
    }
    fn report(&self) -> ZoneSourceReport {
        ZoneSourceReport { kind: ZoneSourceKind::None, version: None }
    }
}
