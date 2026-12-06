//! The only module that names the time-zone library (`jiff`). Zone data comes from the computer's own tz directory
//! first and the bundled copy only when that directory has none; one source is chosen when the value is built, so every
//! answer of one `JiffZones` comes from the same data and says which.

use crate::zone::{Epoch, OffsetInfo, Resolution, UtcZone, ZoneError, ZoneRules, ZoneSource, ZoneSourceReport};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{AmbiguousOffset, TimeZone, TimeZoneDatabase};
use overseer_proto::schedule::LocalDateTime;
use overseer_proto::schedule::findings::tz_name_ok;
use overseer_proto::schedule::preview::ZoneSourceKind;
use std::path::Path;
use std::sync::Arc;

struct JiffZone {
    name: String,
    tz: TimeZone,
}

fn ts(secs: Epoch) -> Option<Timestamp> {
    Timestamp::from_second(secs).ok()
}

impl ZoneRules for JiffZone {
    fn name(&self) -> &str {
        &self.name
    }

    fn resolve(&self, local: LocalDateTime) -> Resolution {
        let d = local.date;
        let dt = DateTime::new(d.year(), d.month() as i8, d.day() as i8, local.time.hour() as i8, local.time.minute() as i8, 0, 0);
        // Every date this crate holds is a valid calendar date in 2000 to 2099, so building the value cannot fail; a
        // failure would be this crate's own bug, answered with the local time read as UTC rather than a panic.
        let Ok(dt) = dt else { return Resolution::Unique(crate::zone::local_epoch(local)) };
        let amb = self.tz.to_ambiguous_timestamp(dt);
        let secs = |r: Result<Timestamp, jiff::Error>| r.map(|t| t.as_second()).unwrap_or_else(|_| crate::zone::local_epoch(local));
        match amb.offset() {
            AmbiguousOffset::Unambiguous { .. } => Resolution::Unique(secs(amb.unambiguous())),
            AmbiguousOffset::Fold { .. } => Resolution::Fold { first: secs(amb.earlier()), second: secs(amb.later()) },
            AmbiguousOffset::Gap { .. } => {
                // `earlier` reads the time with the offset that applies after the jump: the last instant before the
                // gap's end, so the first transition after it is the gap's own boundary.
                let early = secs(amb.earlier());
                let late = secs(amb.later());
                let boundary = ts(early).and_then(|t| self.tz.following(t).next()).map(|tr| tr.timestamp().as_second());
                match boundary {
                    Some(t) if early < t && t <= late => Resolution::Gap { transition: t },
                    _ => Resolution::Gap { transition: late },
                }
            }
        }
    }

    fn offset_at(&self, at: Epoch) -> OffsetInfo {
        match ts(at) {
            Some(t) => {
                let info = self.tz.to_offset_info(t);
                OffsetInfo { offset_secs: info.offset().seconds(), abbrev: Some(info.abbreviation().to_string()) }
            }
            None => OffsetInfo { offset_secs: 0, abbrev: None },
        }
    }
}

/// Whether a name that looks like a zone is one of the directory's non-place entries (case-insensitive: the data's own
/// spelling is checked afterwards, so `LocalTime` must not slip past either).
pub(crate) fn not_a_place(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(lower.as_str(), "etc/unknown" | "localtime" | "posixrules" | "factory")
        || lower.starts_with("right/")
        || lower.starts_with("posix/")
}

enum Data {
    Db(TimeZoneDatabase),
    /// No data at all: only `UTC` resolves (when the bundled copy is compiled out and the computer has none).
    #[cfg_attr(feature = "bundled-tzdb", allow(dead_code))]
    None,
}

pub struct JiffZones {
    data: Data,
    kind: ZoneSourceKind,
    version: Option<String>,
    /// `Some(name)` pins the host zone (tests, the executor's configuration); `None` asks the computer.
    host: Option<String>,
}

/// `# version 2026f` from the first line of a directory's `tzdata.zi`.
fn dir_version(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("tzdata.zi")).ok()?;
    let first = text.lines().next()?;
    let v = first.trim_start_matches('#').trim().strip_prefix("version")?.trim();
    (!v.is_empty() && v.len() <= 16 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')).then(|| v.to_string())
}

#[cfg(feature = "bundled-tzdb")]
fn bundled() -> (Data, ZoneSourceKind, Option<String>) {
    (Data::Db(TimeZoneDatabase::bundled()), ZoneSourceKind::Bundled, Some(jiff_tzdb::VERSION.to_string()))
}

#[cfg(not(feature = "bundled-tzdb"))]
fn bundled() -> (Data, ZoneSourceKind, Option<String>) {
    (Data::None, ZoneSourceKind::None, None)
}

impl JiffZones {
    /// The root executor: a fixed directory, never an environment variable; the bundled data when it has none.
    pub fn system_then_bundled(dir: &Path) -> JiffZones {
        match TimeZoneDatabase::from_dir(dir) {
            Ok(db) if !db.is_definitively_empty() => {
                JiffZones { data: Data::Db(db), kind: ZoneSourceKind::System, version: dir_version(dir), host: None }
            }
            _ => Self::fallback(),
        }
    }

    fn fallback() -> JiffZones {
        let (data, kind, version) = bundled();
        JiffZones { data, kind, version, host: None }
    }

    /// The CLI and the app: the computer's own data (honouring `TZDIR`), else the bundled copy.
    pub fn from_env() -> JiffZones {
        let db = TimeZoneDatabase::from_env();
        if db.is_definitively_empty() {
            return Self::fallback();
        }
        let dir = std::env::var_os("TZDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "/usr/share/zoneinfo".into());
        JiffZones { data: Data::Db(db), kind: ZoneSourceKind::System, version: dir_version(&dir), host: None }
    }

    /// Hermetic tests: the bundled copy only.
    pub fn bundled_only() -> JiffZones {
        Self::fallback()
    }

    /// `Some(name)` fixes the host zone; `None` (the default) asks the computer.
    pub fn with_host_zone(mut self, name: Option<String>) -> JiffZones {
        self.host = name;
        self
    }
}

impl ZoneSource for JiffZones {
    fn zone(&self, name: &str) -> Result<Arc<dyn ZoneRules>, ZoneError> {
        if name == "UTC" {
            return Ok(Arc::new(UtcZone));
        }
        if !tz_name_ok(name) {
            return Err(ZoneError::BadName { name: name.into() });
        }
        let Data::Db(db) = &self.data else { return Err(ZoneError::NoData) };
        // Names a zoneinfo directory may hold that are not places: the library's "no zone" value, a link to whatever this
        // computer's own zone is (which would make the document mean different things on different machines and
        // bypass `host`), a legacy rules file, a placeholder, and the leap-second and duplicate trees. The bundled data has
        // none of them, so a document means the same with either source.
        if not_a_place(name) {
            return Err(ZoneError::Unknown { name: name.into() });
        }
        let tz = db.get(name).map_err(|_| ZoneError::Unknown { name: name.into() })?;
        let canonical = tz.iana_name().map(str::to_string).unwrap_or_else(|| name.to_string());
        if canonical != name {
            return Err(ZoneError::WrongCase { given: name.into(), canonical });
        }
        Ok(Arc::new(JiffZone { name: canonical, tz }))
    }

    fn host_zone(&self) -> Result<String, ZoneError> {
        if let Some(name) = &self.host {
            return Ok(name.clone());
        }
        match TimeZone::try_system() {
            Ok(tz) => match tz.iana_name() {
                Some(n) if n != "Etc/Unknown" && tz_name_ok(n) => Ok(n.to_string()),
                _ => Err(ZoneError::HostUnknown),
            },
            Err(_) => Err(ZoneError::HostUnknown),
        }
    }

    fn report(&self) -> ZoneSourceReport {
        ZoneSourceReport { kind: self.kind, version: self.version.clone() }
    }
}
