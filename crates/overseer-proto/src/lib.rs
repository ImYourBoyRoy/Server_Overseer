//! The closed set of operations the root executor will perform, and the wire format around them.
//!
//! Everything a client can ask for is a variant of [`Operation`]. There is no command string anywhere:
//! names are validated newtypes, unknown operations and unknown fields are rejected at parse time, and
//! frames are bounded. The executor still re-validates against live system state; this crate only makes
//! malformed or hostile input unrepresentable.

pub mod account;
pub mod approvals;
pub mod fsperm;
pub mod policy;
pub mod schedule;
pub mod services;
pub mod settings;
pub mod thermal;
pub use account::{AccountOrigin, AccountSpec};
pub use policy::{BusyItem, BusyRules, Census, OnBusy, OnFailure, Policy, ProtectRule, ServiceRules, Task, TaskKind, busy_items};
pub use services::{
    ActionKey, ActionState, FEATURES, Protection, ProtectionLevel, ProtectionNote, ReasonCode, UnitFilter, UnitKind, UnitRow, protection,
};
pub use settings::{CacheClean, FileRules, PackageLock, PackageState, SettingsInfo, UpdateSettings, UpgradeMode};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt;

pub const PROTOCOL_VERSION: u32 = 1;
/// One frame (one JSON line) may not exceed this many bytes, in either direction.
pub const MAX_FRAME_BYTES: usize = 1 << 20;
/// Most names (packages, units) one operation may carry.
pub const MAX_NAMES: usize = 256;
/// Most settings one unit override may carry.
pub const MAX_SETTINGS: usize = 24;
/// `systemctl cat` output larger than this is cut (the unit text of any real service is far smaller).
pub const MAX_UNIT_TEXT: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtoError(pub String);

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ProtoError {}

fn err<T>(msg: impl Into<String>) -> Result<T, ProtoError> {
    Err(ProtoError(msg.into()))
}

macro_rules! validated_name {
    ($(#[$doc:meta])* $name:ident, $validate:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, ProtoError> {
                let value = value.into();
                let check: fn(&str) -> Result<(), ProtoError> = $validate;
                check(&value)?;
                Ok(Self(value))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                Self::new(s).map_err(serde::de::Error::custom)
            }
        }
    };
}

fn check_package(s: &str) -> Result<(), ProtoError> {
    // Debian policy: lowercase letters, digits, '+', '-', '.', at least two characters, starts with a
    // letter or digit. An optional single ":arch" suffix is allowed because apt prints it.
    let (name, arch) = match s.split_once(':') {
        Some((n, a)) => (n, Some(a)),
        None => (s, None),
    };
    let first_ok = name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let body_ok = name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '.'));
    let arch_ok =
        arch.is_none_or(|a| !a.is_empty() && a.len() <= 16 && a.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
    if name.len() < 2 || s.len() > 128 || !first_ok || !body_ok || !arch_ok {
        return err(format!("not a valid package name: {s:?}"));
    }
    Ok(())
}

fn check_unit(s: &str) -> Result<(), ProtoError> {
    // Only systemd *service* units can be restarted through this interface.
    let stem = s.strip_suffix(".service");
    let ok_chars = s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '-' | '@' | '\\'));
    if s.len() > 256 || s.starts_with('-') || !ok_chars || stem.is_none_or(|t| t.is_empty()) {
        return err(format!("not a valid service unit name: {s:?}"));
    }
    Ok(())
}

fn check_controllable(s: &str) -> Result<(), ProtoError> {
    // Services, timers, sockets and paths can be started, stopped, restarted, enabled and disabled through this interface.
    let stem = [".service", ".timer", ".socket", ".path"].iter().find_map(|suffix| s.strip_suffix(suffix));
    let ok_chars = s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '-' | '@' | '\\'));
    if s.len() > 256 || s.starts_with('-') || !ok_chars || stem.is_none_or(|t| t.is_empty()) {
        return err(format!("not a valid service, timer, socket or path unit name: {s:?}"));
    }
    Ok(())
}

fn check_job_id(s: &str) -> Result<(), ProtoError> {
    if s.is_empty() || s.len() > 40 || !s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return err(format!("not a valid job id: {s:?}"));
    }
    Ok(())
}

validated_name!(
    /// A Debian package name (optionally with a `:arch` suffix).
    PackageName,
    check_package
);
validated_name!(
    /// A systemd `.service` unit name.
    UnitName,
    check_unit
);
validated_name!(
    /// A systemd `.service`, `.timer`, `.socket` or `.path` unit name.
    ControllableUnit,
    check_controllable
);
validated_name!(
    /// An executor-issued job identifier.
    JobId,
    check_job_id
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ApplyScope {
    /// The whole unattended update run (every stage the policy allows).
    All {},
    /// Only these packages, each of which must be in the current plan's upgrade list.
    Packages { names: Vec<PackageName> },
}

/// A stage of an update run that one run may leave out. Closed on purpose: the package-index refresh, the upgrade
/// itself and the cache clean always run (the clean's mode is [`RunOptions::autoclean`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkipStage {
    /// `apt-get autoremove --purge`.
    Autoremove,
    /// Purging residual `rc` configuration.
    RcPurge,
    /// `snap refresh`.
    SnapRefresh,
    /// Removing disabled old snap revisions.
    SnapPrune,
    /// Firmware (fwupd) handling.
    Firmware,
}

impl SkipStage {
    pub const ALL: [SkipStage; 5] =
        [SkipStage::Autoremove, SkipStage::RcPurge, SkipStage::SnapRefresh, SkipStage::SnapPrune, SkipStage::Firmware];

    /// The stage's name in the engine, the policy file and the plan document.
    pub fn name(self) -> &'static str {
        match self {
            SkipStage::Autoremove => "autoremove",
            SkipStage::RcPurge => "rc-purge",
            SkipStage::SnapRefresh => "snap-refresh",
            SkipStage::SnapPrune => "snap-prune",
            SkipStage::Firmware => "firmware",
        }
    }

    pub fn parse(name: &str) -> Option<SkipStage> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// How one run of the update differs from the default (a full-upgrade, every stage the policy allows, the whole
/// download cache cleared). The default serializes to nothing, so a request without options is unchanged and an
/// older client keeps working. These only choose among fixed behaviours: there is no free text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunOptions {
    /// `upgrade --with-new-pkgs` instead of `full-upgrade`: the upgrade stage then never removes a package.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub safe_upgrade: bool,
    /// Remove only obsolete download-cache files (`autoclean`) instead of the whole cache (`clean`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub autoclean: bool,
    /// Stages to leave out of this run, in addition to the ones the policy skips.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<SkipStage>,
}

impl RunOptions {
    pub fn is_default(&self) -> bool {
        *self == RunOptions::default()
    }

    /// The engine's names of the stages to skip, without repeats.
    pub fn skip_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for s in &self.skip {
            if !names.iter().any(|n| n == s.name()) {
                names.push(s.name().to_string());
            }
        }
        names
    }

    /// ` (safe upgrade, autoclean, skip snap-prune)`, or nothing for the defaults; for summaries the approver reads.
    pub fn describe(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.safe_upgrade {
            parts.push("safe upgrade".into());
        }
        if self.autoclean {
            parts.push("autoclean".into());
        }
        let skips = self.skip_names();
        if !skips.is_empty() {
            parts.push(format!("skip {}", skips.join(" ")));
        }
        if parts.is_empty() { String::new() } else { format!(" ({})", parts.join(", ")) }
    }
}

/// What a person can ask for on a unit. All nine are on the wire; `systemctl` verbs are literals from this table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Reload,
    ResetFailed,
    Enable,
    EnableNow,
    Disable,
    DisableNow,
}

impl ServiceAction {
    /// Every action: the one list the tests walk.
    pub const ALL: [ServiceAction; 9] = [
        ServiceAction::Start,
        ServiceAction::Stop,
        ServiceAction::Restart,
        ServiceAction::Reload,
        ServiceAction::ResetFailed,
        ServiceAction::Enable,
        ServiceAction::EnableNow,
        ServiceAction::Disable,
        ServiceAction::DisableNow,
    ];

    /// The `systemctl` verb (without `--now`).
    pub fn verb(self) -> &'static str {
        match self {
            ServiceAction::Start => "start",
            ServiceAction::Stop => "stop",
            ServiceAction::Restart => "restart",
            ServiceAction::Reload => "reload",
            ServiceAction::ResetFailed => "reset-failed",
            ServiceAction::Enable | ServiceAction::EnableNow => "enable",
            ServiceAction::Disable | ServiceAction::DisableNow => "disable",
        }
    }

    /// Whether the verb carries `--now`.
    pub fn now(self) -> bool {
        matches!(self, ServiceAction::EnableNow | ServiceAction::DisableNow)
    }

    /// The wire name (`enable_now`).
    pub fn wire(self) -> &'static str {
        match self {
            ServiceAction::Start => "start",
            ServiceAction::Stop => "stop",
            ServiceAction::Restart => "restart",
            ServiceAction::Reload => "reload",
            ServiceAction::ResetFailed => "reset_failed",
            ServiceAction::Enable => "enable",
            ServiceAction::EnableNow => "enable_now",
            ServiceAction::Disable => "disable",
            ServiceAction::DisableNow => "disable_now",
        }
    }

    /// The CLI and audit form (`enable --now`, `reset-failed`).
    pub fn cli(self) -> &'static str {
        services::action_words(self).cli
    }
}

// ---- unit overrides ----------------------------------------------------------------------------------
//
// Editing a unit never rewrites the vendor file. The executor writes one drop-in file
// (`/etc/systemd/system/<unit>.d/overseer.conf`) that holds only settings from the allow-list below, so a
// change is small, reviewable and undone by removing that one file. The allow-list deliberately has no
// `ExecStart`, `Environment` or anything else that could run a different program: this is a way to tune a
// service (when a timer fires, how it restarts, how much it may use), not a way to run commands.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SettingSection {
    Unit,
    Service,
    Timer,
}

impl SettingSection {
    pub fn name(self) -> &'static str {
        match self {
            SettingSection::Unit => "Unit",
            SettingSection::Service => "Service",
            SettingSection::Timer => "Timer",
        }
    }

    fn fits(self, unit: &str) -> bool {
        match self {
            SettingSection::Unit => true,
            SettingSection::Service => unit.ends_with(".service"),
            SettingSection::Timer => unit.ends_with(".timer"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Text,
    Time,
    Calendar,
    Bool,
    Number,
    Size,
    Percent,
    Restart,
}

impl Shape {
    fn kind(self) -> &'static str {
        match self {
            Shape::Text => "text",
            Shape::Time => "time",
            Shape::Calendar => "calendar",
            Shape::Bool => "bool",
            Shape::Number => "number",
            Shape::Size => "size",
            Shape::Percent => "percent",
            Shape::Restart => "choice",
        }
    }
}

struct Spec {
    section: SettingSection,
    key: &'static str,
    shape: Shape,
    /// systemd keeps a list for this key: an override must clear the vendor values first.
    list: bool,
    help: &'static str,
}

const U: SettingSection = SettingSection::Unit;
const S: SettingSection = SettingSection::Service;
const T: SettingSection = SettingSection::Timer;

const SPECS: &[Spec] = &[
    Spec {
        section: T,
        key: "OnCalendar",
        shape: Shape::Calendar,
        list: true,
        help: "When it fires, in systemd calendar form, for example *-*-* 06:00 or Mon *-*-* 03:30. Empty stops the schedule.",
    },
    Spec { section: T, key: "OnBootSec", shape: Shape::Time, list: true, help: "Fire this long after boot, for example 15min." },
    Spec { section: T, key: "OnStartupSec", shape: Shape::Time, list: true, help: "Fire this long after systemd started." },
    Spec {
        section: T,
        key: "OnUnitActiveSec",
        shape: Shape::Time,
        list: true,
        help: "Fire again this long after it last ran, for example 12h.",
    },
    Spec { section: T, key: "OnUnitInactiveSec", shape: Shape::Time, list: true, help: "Fire this long after it last finished." },
    Spec {
        section: T,
        key: "RandomizedDelaySec",
        shape: Shape::Time,
        list: false,
        help: "Add up to this much random delay, for example 30min.",
    },
    Spec { section: T, key: "AccuracySec", shape: Shape::Time, list: false, help: "How exactly it must fire, for example 1min." },
    Spec {
        section: T,
        key: "Persistent",
        shape: Shape::Bool,
        list: false,
        help: "yes: run once on boot if a scheduled run was missed while the machine was off.",
    },
    Spec {
        section: S,
        key: "Restart",
        shape: Shape::Restart,
        list: false,
        help: "When systemd restarts it: no, on-failure, always, and so on.",
    },
    Spec { section: S, key: "RestartSec", shape: Shape::Time, list: false, help: "Wait this long before a restart, for example 5s." },
    Spec {
        section: S,
        key: "TimeoutStartSec",
        shape: Shape::Time,
        list: false,
        help: "Give up if it has not started in this time, or infinity.",
    },
    Spec {
        section: S,
        key: "TimeoutStopSec",
        shape: Shape::Time,
        list: false,
        help: "Give up waiting for it to stop after this time, or infinity.",
    },
    Spec { section: S, key: "MemoryMax", shape: Shape::Size, list: false, help: "Hard memory limit, for example 2G or 50%." },
    Spec {
        section: S,
        key: "MemoryHigh",
        shape: Shape::Size,
        list: false,
        help: "Soft memory limit: it is slowed down above this, for example 1G.",
    },
    Spec { section: S, key: "CPUQuota", shape: Shape::Percent, list: false, help: "CPU limit, for example 50% (one core is 100%)." },
    Spec { section: S, key: "CPUWeight", shape: Shape::Number, list: false, help: "Relative CPU share, 1 to 10000 (default 100)." },
    Spec { section: S, key: "Nice", shape: Shape::Number, list: false, help: "Scheduling priority, -20 (most) to 19 (least)." },
    Spec {
        section: S,
        key: "OOMScoreAdjust",
        shape: Shape::Number,
        list: false,
        help: "How likely the kernel kills it when memory runs out, -1000 to 1000.",
    },
    Spec { section: S, key: "LimitNOFILE", shape: Shape::Number, list: false, help: "Most files it may hold open, or infinity." },
    Spec { section: U, key: "Description", shape: Shape::Text, list: false, help: "The one-line description shown in lists." },
    Spec { section: U, key: "StartLimitIntervalSec", shape: Shape::Time, list: false, help: "Window for counting rapid restarts." },
    Spec { section: U, key: "StartLimitBurst", shape: Shape::Number, list: false, help: "How many starts are allowed inside that window." },
];

fn spec_for(section: SettingSection, key: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.section == section && s.key == key)
}

/// What the app may offer for a unit: the allow-list entries that fit its type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingSpec {
    pub section: SettingSection,
    pub key: String,
    pub kind: String,
    pub list: bool,
    pub help: String,
}

pub fn allowed_settings(unit: &str) -> Vec<SettingSpec> {
    SPECS
        .iter()
        .filter(|s| s.section.fits(unit))
        .map(|s| SettingSpec { section: s.section, key: s.key.into(), kind: s.shape.kind().into(), list: s.list, help: s.help.into() })
        .collect()
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn valid_time(v: &str) -> bool {
    const UNITS: &[&str] = &[
        "", "us", "usec", "ms", "msec", "s", "sec", "second", "seconds", "m", "min", "minute", "minutes", "h", "hr", "hour", "hours", "d",
        "day", "days", "w", "week", "weeks", "M", "month", "months", "y", "year", "years",
    ];
    v.split_whitespace().all(|t| {
        if t == "infinity" {
            return true;
        }
        let split = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
        let (num, unit) = t.split_at(split);
        !num.is_empty() && num.matches('.').count() <= 1 && !num.starts_with('.') && !num.ends_with('.') && UNITS.contains(&unit)
    })
}

fn valid_value(shape: Shape, v: &str) -> bool {
    if v.is_empty() {
        return true; // an empty value resets the setting
    }
    if v.len() > 200 || v.chars().any(|c| c.is_control()) {
        return false;
    }
    match shape {
        Shape::Text => v.chars().all(|c| (' '..='~').contains(&c) && !matches!(c, '\\' | '$' | '"' | '`')),
        Shape::Time => valid_time(v),
        Shape::Calendar => {
            v.len() <= 100
                && !v.starts_with('-')
                && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '*' | ',' | '.' | ':' | '/' | '-' | '~'))
        }
        Shape::Bool => matches!(v, "yes" | "no" | "true" | "false" | "on" | "off" | "1" | "0"),
        Shape::Number => v == "infinity" || digits(v.strip_prefix('-').unwrap_or(v)),
        Shape::Size => {
            v == "infinity"
                || digits(v)
                || v.strip_suffix('%').is_some_and(digits)
                || v.strip_suffix(['K', 'M', 'G', 'T']).is_some_and(digits)
        }
        Shape::Percent => v.strip_suffix('%').is_some_and(digits),
        Shape::Restart => matches!(v, "no" | "on-success" | "on-failure" | "on-abnormal" | "on-watchdog" | "on-abort" | "always"),
    }
}

/// One setting of an override. Only allow-listed section and key pairs with well-formed values exist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnitSetting {
    pub section: SettingSection,
    pub key: String,
    pub value: String,
}

impl UnitSetting {
    pub fn new(section: SettingSection, key: impl Into<String>, value: impl Into<String>) -> Result<Self, ProtoError> {
        let (key, value) = (key.into(), value.into());
        let Some(spec) = spec_for(section, &key) else {
            return err(format!("{}.{key} is not a setting that can be changed here", section.name()));
        };
        if !valid_value(spec.shape, &value) {
            return err(format!("{key}: that value is not valid for this setting"));
        }
        Ok(Self { section, key, value })
    }

    pub fn is_list(&self) -> bool {
        spec_for(self.section, &self.key).is_some_and(|s| s.list)
    }
}

impl<'de> Deserialize<'de> for UnitSetting {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            section: SettingSection,
            key: String,
            value: String,
        }
        let r = Raw::deserialize(d)?;
        Self::new(r.section, r.key, r.value).map_err(serde::de::Error::custom)
    }
}

impl UnitSetting {
    /// Parse `Section.Key=Value` (the section's case does not matter; the key's and value's do), as the command line gives it.
    pub fn parse(text: &str) -> Result<Self, ProtoError> {
        let Some((left, value)) = text.split_once('=') else {
            return err(format!("{text:?} is not SECTION.KEY=VALUE, for example Service.Restart=on-failure"));
        };
        let Some((section, key)) = left.trim().split_once('.') else {
            return err(format!("{left:?} is not SECTION.KEY; the sections are Unit, Service and Timer"));
        };
        let section = match section.trim().to_ascii_lowercase().as_str() {
            "unit" => SettingSection::Unit,
            "service" => SettingSection::Service,
            "timer" => SettingSection::Timer,
            other => return err(format!("{other:?} is not a section; use Unit, Service or Timer")),
        };
        Self::new(section, key.trim(), value.trim())
    }

    /// Whether this setting lets a start or stop wait forever. Allowed for a person; an agent's request that carries one is
    /// refused (a hung start or stop that never times out can hold up every shutdown).
    pub fn waits_forever(&self) -> bool {
        matches!(self.key.as_str(), "TimeoutStartSec" | "TimeoutStopSec") && self.value.split_whitespace().any(|t| t == "infinity")
    }
}

/// Render settings as the contents of the drop-in file: grouped by section, with a reset line before each
/// list key so the override replaces the vendor values instead of adding to them.
/// First words of every override file this tool writes. A file without them was written by a person and is never replaced.
pub const OVERRIDE_MARK: &str = "# Written by Server Overseer.";

pub fn render_override(settings: &[UnitSetting]) -> String {
    let mut out = format!("{OVERRIDE_MARK} Delete this file (or use Remove override in the app) to go back to the packaged settings.\n");
    for section in [SettingSection::Unit, SettingSection::Service, SettingSection::Timer] {
        let mine: Vec<&UnitSetting> = settings.iter().filter(|s| s.section == section).collect();
        if mine.is_empty() {
            continue;
        }
        out.push_str(&format!("\n[{}]\n", section.name()));
        let mut reset: Vec<&str> = Vec::new();
        for s in mine {
            if s.is_list() && !reset.contains(&s.key.as_str()) {
                out.push_str(&format!("{}=\n", s.key));
                reset.push(&s.key);
            }
            if !(s.is_list() && s.value.is_empty()) {
                out.push_str(&format!("{}={}\n", s.key, s.value));
            }
        }
    }
    out
}

/// Read back a file written by [`render_override`]. Returns the settings and whether anything in the file
/// was not understood (so the app can say the override has hand-written parts it will not rewrite).
pub fn parse_override(text: &str) -> (Vec<UnitSetting>, bool) {
    let mut out: Vec<UnitSetting> = Vec::new();
    let mut section: Option<SettingSection> = None;
    let mut foreign = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(';')) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = match name {
                "Unit" => Some(SettingSection::Unit),
                "Service" => Some(SettingSection::Service),
                "Timer" => Some(SettingSection::Timer),
                _ => None,
            };
            foreign |= section.is_none();
            continue;
        }
        let (Some(sec), Some((k, v))) = (section, line.split_once('=')) else {
            foreign = true;
            continue;
        };
        match UnitSetting::new(sec, k.trim(), v.trim()) {
            // a bare `Key=` before values of a list key is the reset line this module writes
            Ok(s) if s.is_list() && s.value.is_empty() => {}
            Ok(s) => out.push(s),
            Err(_) => foreign = true,
        }
    }
    (out, foreign)
}

/// Everything the app shows about one unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitInfo {
    pub name: String,
    pub description: String,
    pub active: String,
    pub sub: String,
    pub enabled: String,
    /// The packaged unit file, or empty for a generated or transient unit.
    pub fragment_path: String,
    /// The package that owns the unit file (`dpkg -S`), or empty when none does. Defaulted so a
    /// daemon from before this field existed still answers the app's unit viewer.
    #[serde(default)]
    pub package: String,
    pub dropins: Vec<String>,
    pub documentation: Vec<String>,
    pub triggers: Vec<String>,
    pub triggered_by: Vec<String>,
    /// When it last became active, as systemd prints it.
    pub since: String,
    /// `systemctl cat`: the unit file followed by every drop-in, as the machine really reads them.
    pub text: String,
    pub text_clipped: bool,
    /// Where this tool's override lives, and what it currently sets.
    pub override_path: String,
    pub override_settings: Vec<UnitSetting>,
    /// The override file holds lines this tool did not write and will not understand.
    pub override_foreign: bool,
    pub editable: bool,
    /// Why it cannot be edited (empty when it can).
    pub edit_note: String,
    pub allowed: Vec<SettingSpec>,
    // Everything below arrived with `services/1`; an older daemon omits it, so each field defaults.
    #[serde(default)]
    pub kind: Option<UnitKind>,
    /// Unix seconds it last became active.
    #[serde(default)]
    pub since_unix: Option<u64>,
    #[serde(default)]
    pub main_pid: Option<u32>,
    #[serde(default)]
    pub memory_bytes: Option<u64>,
    #[serde(default)]
    pub cpu_secs: Option<u64>,
    #[serde(default)]
    pub n_restarts: Option<u32>,
    /// systemd's `Result` word (`success`, `exit-code`, ...).
    #[serde(default)]
    pub result: String,
    /// Every name of the unit (systemd `Names`).
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub required_by: Vec<String>,
    #[serde(default)]
    pub wanted_by: Vec<String>,
    #[serde(default)]
    pub need_daemon_reload: bool,
    #[serde(default)]
    pub can_reload: bool,
    #[serde(default)]
    pub template: bool,
    #[serde(default)]
    pub transient: bool,
    /// The restart verdict lists it; `None` when the verdict could not be read.
    #[serde(default)]
    pub needs_restart: Option<bool>,
    #[serde(default)]
    pub protection: Option<ProtectionNote>,
    /// This host's own rules for the unit (for example `required_service`).
    #[serde(default)]
    pub policy_notes: Vec<services::PolicyNote>,
    /// What may be done to it now, computed by the same function that enforces it.
    #[serde(default)]
    pub actions: Vec<ActionState>,
    /// systemd's `Type` (`simple`, `forking`, `oneshot`, ...), or empty when the host did not say. A start or restart that
    /// leaves the unit `inactive` with `Result=success` counts as done only for `oneshot` (or when this is empty).
    #[serde(default)]
    pub service_type: String,
}

/// One line of a unit's journal, built by the executor from the journal's own fields (never raw text from the wire).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalLine {
    /// Unix seconds.
    pub at: u64,
    /// Syslog priority, 0 (emergency) to 7 (debug).
    pub prio: u8,
    /// `identifier[pid]`, at most 48 characters.
    pub who: String,
    /// At most 500 characters, control characters removed. Untrusted text.
    pub text: String,
}

/// Everything a client may ask for. Closed: there is no way to express another command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    /// Daemon and engine versions, whether the queue is held, the running job.
    Status {},
    /// Read-only simulation of an update run, with the same options the run would use.
    Plan {
        #[serde(default, skip_serializing_if = "RunOptions::is_default")]
        options: RunOptions,
    },
    /// Read-only restart verdict with an id to confirm against.
    Verdict {},
    Apply {
        scope: ApplyScope,
        /// Only for the whole run (`all`); a package list takes no options.
        #[serde(default, skip_serializing_if = "RunOptions::is_default")]
        options: RunOptions,
    },
    /// Restart these services, each of which must be restartable in the current verdict. Empty means all
    /// restartable services.
    RestartServices {
        units: Vec<UnitName>,
    },
    /// Reboot, only if the current verdict still has this id, says reboot, and has no blockers.
    Reboot {
        verdict_id: String,
    },
    /// Power the machine off after the before-restart tasks. `host` must be this machine's own host name, so a
    /// request meant for one server cannot power off another. Nothing is forced: it is refused while the package
    /// manager is working, or while virtual machines run and no task shuts them down gracefully.
    Shutdown {
        host: String,
    },
    ListJobs {
        #[serde(default)]
        limit: Option<u32>,
    },
    JobLog {
        job_id: JobId,
        #[serde(default)]
        from: u64,
    },
    /// Refuse new jobs. A running job continues.
    Hold {},
    Resume {},
    /// Ask the running job to stop: SIGINT, then SIGTERM after a grace period. Never SIGKILL.
    Interrupt {},
    /// Start, stop, restart, reload, clear a failure of, enable or disable one unit. Protected units are refused.
    ServiceControl {
        unit: ControllableUnit,
        action: ServiceAction,
    },
    /// Read what a service, timer, socket or path unit is: its unit file, drop-ins, state and this tool's override.
    ReadUnit {
        unit: ControllableUnit,
    },
    /// Read-only: every unit of the four kinds with its state and what may be done to it, filtered. Not audited.
    ListUnits {
        #[serde(default)]
        filter: UnitFilter,
    },
    /// Read-only: the latest journal lines of one unit (1 to 200; 0 means 50), with likely secrets redacted. The only read
    /// that returns text a host process wrote, so it is audited (who read what, never the text).
    ReadJournal {
        unit: ControllableUnit,
        #[serde(default)]
        lines: u16,
        #[serde(default)]
        errors_only: bool,
    },
    /// Replace this tool's override of one unit with exactly these allow-listed settings.
    SetOverride {
        unit: ControllableUnit,
        settings: Vec<UnitSetting>,
    },
    /// Delete this tool's override of one unit, returning it to the packaged settings.
    RemoveOverride {
        unit: ControllableUnit,
    },
    /// The host's policy: busy rules and the tasks before and after a reboot, with the hooks installed.
    GetPolicy {},
    /// Replace the policy. `expect_revision` must be the revision you read, so two editors never overwrite each other.
    SetPolicy {
        expect_revision: u64,
        policy: Policy,
    },
    /// This device's update settings: how every run (an unattended one too) behaves, and which applications are locked
    /// at their installed version. Read-only.
    GetUpdateSettings {},
    /// Which of these packages are installed here, and at what version. Read-only; unknown names are reported as not
    /// installed. Lets a caller check a list of locks against this device before it writes anything.
    GetPackageStates {
        names: Vec<PackageName>,
    },
    /// Replace the settings this tool manages in the host's policy file. `expect_revision` must be the revision you
    /// read. A new lock holds the application at its installed version at once; a removed one releases it.
    SetUpdateSettings {
        expect_revision: String,
        settings: UpdateSettings,
    },
    /// What is running right now that a reboot or restart would interrupt, under the host's busy rules.
    Busy {},
    /// Replace who may call the daemon: these users and the members of these groups (root always may). Names must
    /// exist; no user or group is created or changed. Refused if it would remove the caller's own access.
    SetAccess {
        users: Vec<String>,
        groups: Vec<String>,
    },
    /// Change the account the daemon runs as. `existing` uses an account that is already there; `create` makes a
    /// dedicated system account and group, only because the caller asked. The old account is left in place. Refused
    /// while a job runs. The services restart a few seconds later and the change is undone if the daemon does not come back.
    SetAccount {
        account: AccountSpec,
    },
    /// Read-only: what a candidate schedule would do next. Changes nothing and keeps nothing. `count` is how many runs
    /// to list (1 to 20); `from` is unix seconds UTC (absent: now).
    ScheduleDryRun {
        target: schedule::ScheduleTarget,
        #[serde(default = "default_preview_count")]
        count: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<i64>,
    },
}

fn default_preview_count() -> u8 {
    schedule::consts::PREVIEW_COUNT_DEFAULT
}

impl Operation {
    /// Operations that change the machine or the queue.
    pub fn is_mutating(&self) -> bool {
        !matches!(
            self,
            Operation::Status {}
                | Operation::Plan { .. }
                | Operation::Verdict {}
                | Operation::ListJobs { .. }
                | Operation::JobLog { .. }
                | Operation::ReadUnit { .. }
                | Operation::ListUnits { .. }
                | Operation::ReadJournal { .. }
                | Operation::GetPolicy {}
                | Operation::GetUpdateSettings {}
                | Operation::GetPackageStates { .. }
                | Operation::Busy {}
                | Operation::ScheduleDryRun { .. }
        )
    }

    /// Reads that are audited all the same, because what they return can hold secrets: the journal.
    pub fn audits_read(&self) -> bool {
        matches!(self, Operation::ReadJournal { .. })
    }

    /// One line for the audit log. Never contains anything but validated names.
    pub fn summary(&self) -> String {
        match self {
            Operation::Status {} => "status".into(),
            Operation::Plan { options } => format!("plan{}", options.describe()),
            Operation::Verdict {} => "verdict".into(),
            Operation::Apply { scope: ApplyScope::All {}, options } => format!("apply all{}", options.describe()),
            Operation::Apply { scope: ApplyScope::Packages { names }, .. } => {
                format!("apply packages [{}]", names.iter().map(PackageName::as_str).collect::<Vec<_>>().join(" "))
            }
            Operation::RestartServices { units } if units.is_empty() => "restart all restartable services".into(),
            Operation::RestartServices { units } => {
                format!("restart services [{}]", units.iter().map(UnitName::as_str).collect::<Vec<_>>().join(" "))
            }
            Operation::Reboot { verdict_id } => format!("reboot (verdict {verdict_id})"),
            Operation::Shutdown { host } => format!("shut down {host}"),
            Operation::ListJobs { .. } => "list jobs".into(),
            Operation::JobLog { job_id, .. } => format!("job log {job_id}"),
            Operation::Hold {} => "hold".into(),
            Operation::Resume {} => "resume".into(),
            Operation::Interrupt {} => "interrupt".into(),
            Operation::ServiceControl { unit, action } => format!("service {} {unit}", action.cli()),
            Operation::ReadUnit { unit } => format!("read unit {unit}"),
            Operation::ListUnits { filter } => filter.describe(),
            Operation::ReadJournal { unit, lines, errors_only } => {
                let n = if *lines == 0 { services::JOURNAL_DEFAULT_LINES } else { *lines };
                format!("read journal {unit} ({n} lines{})", if *errors_only { ", errors only" } else { "" })
            }
            Operation::SetOverride { unit, settings } => {
                format!(
                    "set override {unit} [{}]",
                    settings.iter().map(|s| format!("{}.{}={}", s.section.name(), s.key, s.value)).collect::<Vec<_>>().join("; ")
                )
            }
            Operation::RemoveOverride { unit } => format!("remove override {unit}"),
            Operation::GetPolicy {} => "read policy".into(),
            Operation::GetUpdateSettings {} => "read update settings".into(),
            Operation::GetPackageStates { names } => format!("read package states ({})", names.len()),
            Operation::SetUpdateSettings { expect_revision, settings } => {
                format!("set update settings (from revision {expect_revision}): {}", settings.describe())
            }
            Operation::Busy {} => "read busy state".into(),
            // No user string at all (no id, title, note or reason): this function feeds every log line.
            Operation::ScheduleDryRun { target: schedule::ScheduleTarget::Candidate { schedule }, .. } => {
                format!("preview schedule ({} rule, {} steps)", schedule.rule_kind(), schedule.steps.len())
            }
            Operation::SetAccess { users, groups } => {
                format!("set who may call the daemon: users [{}] groups [{}]", users.join(" "), groups.join(" "))
            }
            Operation::SetAccount { account: AccountSpec::Existing { user } } => format!("run the daemon as the existing account {user}"),
            Operation::SetAccount { account: AccountSpec::Create { name } } => {
                format!("create the account {name} and run the daemon as it")
            }
            Operation::SetPolicy { expect_revision, policy } => {
                let ids = |l: &[Task]| l.iter().map(|t| t.id.as_str()).collect::<Vec<_>>().join(" ");
                format!(
                    "set policy (from revision {expect_revision}): before [{}] after [{}], on busy {:?}",
                    ids(&policy.before_reboot),
                    ids(&policy.after_reboot),
                    policy.busy.on_busy
                )
            }
        }
    }

    /// Reject a request that is well-formed JSON but asks for something unreasonable.
    pub fn check_limits(&self) -> Result<(), ProtoError> {
        match self {
            Operation::Apply { scope: ApplyScope::Packages { .. }, options } if !options.is_default() => {
                err("run options apply to the whole update run, not to a package list")
            }
            Operation::Apply { options, .. } | Operation::Plan { options } if options.skip.len() > SkipStage::ALL.len() => {
                err("too many stages to skip")
            }
            Operation::Apply { scope: ApplyScope::Packages { names }, .. } if names.is_empty() => {
                err("apply packages needs at least one package")
            }
            Operation::Apply { scope: ApplyScope::Packages { names }, .. } if names.len() > MAX_NAMES => {
                err("too many packages in one request")
            }
            Operation::RestartServices { units } if units.len() > MAX_NAMES => err("too many units in one request"),
            Operation::GetPackageStates { names } if names.is_empty() || names.len() > MAX_NAMES => {
                err(format!("ask about 1 to {MAX_NAMES} packages at a time"))
            }
            Operation::Reboot { verdict_id } if verdict_id.len() != 16 || !verdict_id.chars().all(|c| c.is_ascii_hexdigit()) => {
                err("verdict id must be 16 hex characters")
            }
            Operation::Shutdown { host }
                if host.is_empty()
                    || host.len() > 253
                    || !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) =>
            {
                err("host must be this machine's host name (letters, digits, dots and dashes)")
            }
            Operation::SetPolicy { policy, .. } => policy.validate(),
            Operation::ScheduleDryRun { target: schedule::ScheduleTarget::Candidate { schedule }, count, from } => {
                let (lo, hi) = schedule::consts::PREVIEW_COUNT;
                if !(lo..=hi).contains(count) {
                    return err(format!("the preview count must be {lo} to {hi}"));
                }
                if from.is_some_and(|f| !(schedule::consts::FROM_MIN..schedule::consts::FROM_MAX).contains(&f)) {
                    return err("the start time is outside 2000 to 2099");
                }
                schedule.check_bounds()
            }
            Operation::SetUpdateSettings { expect_revision, settings } => {
                if expect_revision.len() > 64 || !expect_revision.chars().all(|c| c.is_ascii_hexdigit()) {
                    return err("revision must be hexadecimal");
                }
                settings.validate().or_else(err)
            }
            Operation::SetAccess { users, groups } => {
                if users.len() > account::MAX_ACCESS || groups.len() > account::MAX_ACCESS {
                    return err("too many names in the access list");
                }
                match users.iter().chain(groups).find(|n| !account::valid_account_name(n)) {
                    Some(n) => err(format!("{n:?} is not a usable user or group name")),
                    None => Ok(()),
                }
            }
            Operation::SetAccount { account } if !account::valid_account_name(account.name()) || account.name() == "root" => {
                err(format!("{:?} is not a usable account name", account.name()))
            }
            Operation::ListUnits { filter } => {
                if usize::from(filter.limit) > services::LIST_MAX {
                    return err(format!("ask for at most {} units at a time", services::LIST_MAX));
                }
                if filter.query.len() > 64 || filter.query.chars().any(char::is_control) {
                    return err("the search text must be at most 64 plain characters");
                }
                if filter.kinds.len() > 4 || filter.kinds.iter().enumerate().any(|(i, k)| filter.kinds[..i].contains(k)) {
                    return err("kinds are listed once each");
                }
                Ok(())
            }
            Operation::ReadJournal { lines, .. } if *lines > services::JOURNAL_MAX_LINES => {
                err(format!("ask for at most {} journal lines", services::JOURNAL_MAX_LINES))
            }
            Operation::SetOverride { unit, settings } => {
                if settings.is_empty() {
                    return err("an override needs at least one setting; use remove override to clear it");
                }
                if settings.len() > MAX_SETTINGS {
                    return err("too many settings in one override");
                }
                for (i, s) in settings.iter().enumerate() {
                    if !s.section.fits(unit.as_str()) {
                        return err(format!("{}.{} does not apply to {unit}", s.section.name(), s.key));
                    }
                    if !s.is_list() && settings[..i].iter().any(|o| o.section == s.section && o.key == s.key) {
                        return err(format!("{} is given twice", s.key));
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub v: u32,
    pub id: u64,
    pub request: Operation,
}

/// What overseerd sends to the root executor: the same operation plus the caller overseerd authenticated.
/// Clients never send this; they cannot claim an identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecRequest {
    pub v: u32,
    pub id: u64,
    pub on_behalf_of: String,
    pub request: Operation,
}

fn check_caller_name(s: &str) -> Result<(), ProtoError> {
    if s.is_empty() || s.len() > 32 || !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return err("invalid caller name");
    }
    Ok(())
}

pub fn decode_exec_request(line: &[u8]) -> Result<ExecRequest, ProtoError> {
    if line.len() > MAX_FRAME_BYTES {
        return err("frame too large");
    }
    let req: ExecRequest = serde_json::from_slice(line).map_err(|e| ProtoError(format!("invalid request: {e}")))?;
    if req.v != PROTOCOL_VERSION {
        return err(format!("unsupported protocol version {}", req.v));
    }
    check_caller_name(&req.on_behalf_of)?;
    req.request.check_limits()?;
    Ok(req)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// A job is already running.
    Busy,
    /// The queue is held; resume it first.
    Held,
    /// The request is well-formed but not permitted (not in the plan, not restartable, blockers present).
    Refused,
    /// The verdict or plan changed since the client looked; look again.
    Stale,
    /// Malformed request, unknown operation, or invalid name.
    Invalid,
    /// The caller is not allowed to use this daemon.
    Unauthorized,
    /// A dependency (the update engine) is missing or failed to start.
    Unavailable,
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Running,
    Ok,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: JobId,
    pub summary: String,
    pub state: JobState,
    pub started: u64,
    pub ended: Option<u64>,
    pub exit: Option<i32>,
    pub requested_by: String,
    pub note: Option<String>,
}

/// How the account the daemon runs as came to exist, as the installer recorded it.
/// The account and group the daemon runs as, and who may call it. Reported so a person can always see which account
/// Overseer is using; Overseer never creates or changes accounts on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInfo {
    pub user: String,
    pub uid: u32,
    /// The account's primary group.
    pub group: String,
    /// Every group the account belongs to, primary first.
    pub groups: Vec<String>,
    pub origin: AccountOrigin,
    /// Users and groups the installer allowed to call the daemon (root always may).
    pub allowed_users: Vec<String>,
    pub allowed_groups: Vec<String>,
    /// The account before the last switch (it is left on the host; Overseer never removes an account on its own).
    #[serde(default)]
    pub previous: Option<PreviousAccount>,
    /// Something to know about the last change: for example that a switch failed and was rolled back.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviousAccount {
    pub user: String,
    pub origin: AccountOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusInfo {
    pub daemon_version: String,
    pub protocol: u32,
    pub host: String,
    pub held: bool,
    pub running: Option<JobRecord>,
    /// Absent from an older daemon.
    #[serde(default)]
    pub account: Option<Box<AccountInfo>>,
    /// Capabilities a newer client may rely on, such as `schedule-preview/1`. Absent from an older daemon.
    #[serde(default)]
    pub features: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobLogChunk {
    pub lines: Vec<String>,
    /// Pass this as `from` to continue.
    pub next: u64,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Status {
        status: StatusInfo,
    },
    /// The engine's `--plan --json` document, passed through unchanged.
    Plan {
        doc: Value,
        exit: i32,
    },
    Verdict {
        verdict_id: String,
        doc: Value,
    },
    Accepted {
        job_id: JobId,
    },
    Jobs {
        jobs: Vec<JobRecord>,
    },
    JobLog {
        chunk: JobLogChunk,
    },
    Unit {
        unit: Box<UnitInfo>,
    },
    /// The answer to `ListUnits`.
    Units {
        units: Vec<UnitRow>,
        /// How many units matched before the limit cut the list.
        total: u32,
        truncated: bool,
        /// Things to know about this list (for example that restart flags could not be read).
        #[serde(default)]
        notes: Vec<String>,
        taken_at: u64,
    },
    /// The answer to `ReadJournal`.
    Journal {
        unit: String,
        lines: Vec<JournalLine>,
        truncated: bool,
    },
    Policy {
        revision: u64,
        policy: Policy,
        hooks: Vec<String>,
        problems: Vec<String>,
    },
    /// The device's update settings.
    UpdateSettings {
        info: SettingsInfo,
    },
    /// The answer to `GetPackageStates`, in the order asked.
    PackageStates {
        states: Vec<PackageState>,
    },
    Busy {
        items: Vec<BusyItem>,
        blocking: bool,
        on_busy: OnBusy,
    },
    /// The account and access as they are now (the answer to a change of who may call the daemon).
    Account {
        account: Box<AccountInfo>,
    },
    /// The daemon will run as `user` after its services restart in `restart_in_secs`; reconnect then.
    Switching {
        user: String,
        restart_in_secs: u32,
    },
    /// The answer to `ScheduleDryRun`.
    SchedulePreview {
        preview: Box<schedule::SchedulePreview>,
    },
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum Frame {
    Reply { id: u64, reply: Reply },
    Error { id: u64, code: ErrorCode, message: String },
}

/// A short, stable identifier for a restart verdict: a client confirms a reboot against the id it saw.
/// Only the decision-relevant fields are hashed, so unrelated fields (timestamps) cannot change it.
pub fn verdict_id(restart_doc: &Value) -> String {
    let v = restart_doc.get("restart").unwrap_or(restart_doc);
    let pick = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
    let canonical = serde_json::json!([pick("action"), pick("reasons"), pick("services"), pick("unsafe_services"), pick("blockers")]);
    let digest = Sha256::digest(canonical.to_string().as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// Encode one frame or request as a single JSON line (with the trailing newline).
pub fn encode_line<T: Serialize>(value: &T) -> Result<Vec<u8>, ProtoError> {
    let mut bytes = serde_json::to_vec(value).map_err(|e| ProtoError(e.to_string()))?;
    if bytes.len() + 1 > MAX_FRAME_BYTES {
        return err("frame too large");
    }
    bytes.push(b'\n');
    Ok(bytes)
}

/// Parse a request line. Unknown fields, unknown operations and invalid names are all errors.
pub fn decode_request(line: &[u8]) -> Result<Request, ProtoError> {
    if line.len() > MAX_FRAME_BYTES {
        return err("frame too large");
    }
    let req: Request = serde_json::from_slice(line).map_err(|e| ProtoError(format!("invalid request: {e}")))?;
    if req.v != PROTOCOL_VERSION {
        return err(format!("unsupported protocol version {} (this daemon speaks {PROTOCOL_VERSION})", req.v));
    }
    req.request.check_limits()?;
    Ok(req)
}

pub fn decode_frame(line: &[u8]) -> Result<Frame, ProtoError> {
    if line.len() > MAX_FRAME_BYTES {
        return err("frame too large");
    }
    serde_json::from_slice(line).map_err(|e| ProtoError(format!("invalid frame: {e}")))
}

/// Read one newline-terminated frame, never buffering more than [`MAX_FRAME_BYTES`].
/// `Ok(None)` is a clean end of stream; an over-long line is an error.
pub async fn read_frame<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    use tokio::io::AsyncBufReadExt;
    let mut out: Vec<u8> = Vec::new();
    loop {
        let (done, used) = {
            let buf = reader.fill_buf().await?;
            if buf.is_empty() {
                return if out.is_empty() {
                    Ok(None)
                } else {
                    Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "stream ended mid-frame"))
                };
            }
            match buf.iter().position(|&b| b == b'\n') {
                Some(i) => {
                    out.extend_from_slice(&buf[..i]);
                    (true, i + 1)
                }
                None => {
                    out.extend_from_slice(buf);
                    (false, buf.len())
                }
            }
        };
        reader.consume(used);
        if out.len() > MAX_FRAME_BYTES {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
        }
        if done {
            return Ok(Some(out));
        }
    }
}

/// A transport-agnostic client: give it any async reader and writer (a unix socket, or the stdio of
/// `ssh host overseer bridge`) and call typed operations.
pub mod client {
    use super::*;
    use tokio::io::{AsyncBufRead, AsyncWrite, AsyncWriteExt};

    #[derive(Debug)]
    pub enum CallError {
        /// The daemon answered with an error.
        Remote {
            code: ErrorCode,
            message: String,
        },
        /// The daemon's answer did not make sense.
        Protocol(String),
        Io(std::io::Error),
    }

    impl fmt::Display for CallError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                CallError::Remote { code, message } => write!(f, "{message} ({code:?})"),
                CallError::Protocol(m) => write!(f, "protocol error: {m}"),
                CallError::Io(e) => write!(f, "connection error: {e}"),
            }
        }
    }
    impl std::error::Error for CallError {}

    pub struct Client<R, W> {
        reader: R,
        writer: W,
        next_id: u64,
    }

    impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Client<R, W> {
        pub fn new(reader: R, writer: W) -> Self {
            Self { reader, writer, next_id: 1 }
        }

        pub async fn call(&mut self, request: Operation) -> Result<Reply, CallError> {
            let id = self.next_id;
            self.next_id += 1;
            let bytes = encode_line(&Request { v: PROTOCOL_VERSION, id, request }).map_err(|e| CallError::Protocol(e.0))?;
            self.writer.write_all(&bytes).await.map_err(CallError::Io)?;
            self.writer.flush().await.map_err(CallError::Io)?;
            let line = read_frame(&mut self.reader).await.map_err(CallError::Io)?.ok_or_else(|| {
                CallError::Protocol("the connection closed before a reply (not authorized, or the daemon stopped)".into())
            })?;
            match decode_frame(&line).map_err(|e| CallError::Protocol(e.0))? {
                Frame::Reply { id: got, reply } if got == id => Ok(reply),
                Frame::Error { id: got, code, message } if got == id || got == 0 => Err(CallError::Remote { code, message }),
                _ => Err(CallError::Protocol("reply does not match the request".into())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(v: Value) -> Result<Request, ProtoError> {
        decode_request(v.to_string().as_bytes())
    }

    #[test]
    fn a_unit_reply_from_an_older_daemon_without_package_still_reads() {
        let old = json!({
            "name":"a.service","description":"","active":"active","sub":"running","enabled":"enabled",
            "fragment_path":"","dropins":[],"documentation":[],"triggers":[],"triggered_by":[],"since":"",
            "text":"","text_clipped":false,"override_path":"","override_settings":[],"override_foreign":false,
            "editable":false,"edit_note":"","allowed":[]
        });
        let info: UnitInfo = serde_json::from_value(old).expect("package is optional");
        assert_eq!(info.package, "");
    }

    #[test]
    fn accepts_real_debian_package_and_unit_names() {
        for ok in [
            "libtiff6",
            "python3-jwt",
            "libasound2t64",
            "g++",
            "libstdc++6",
            "linux-image-7.0.0-44-generic",
            "libc6:amd64",
            "nvidia-driver-580",
        ] {
            assert!(PackageName::new(ok).is_ok(), "{ok}");
        }
        for ok in ["smbd.service", "systemd-logind.service", "getty@tty1.service", "acme-fan-controller.service"] {
            assert!(UnitName::new(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn rejects_names_that_could_become_options_or_shell() {
        for bad in ["", "a", "-rf", "--yes", "Libtiff6", "a b", "a;b", "a$(b)", "a\nb", "a/b", "../x", "a:", ":amd64", "pkg:ARCH", "é"] {
            assert!(PackageName::new(bad).is_err(), "{bad:?}");
        }
        for bad in ["", ".service", "-x.service", "a b.service", "x.timer", "x", "../x.service", "a;b.service", "a/b.service"] {
            assert!(UnitName::new(bad).is_err(), "{bad:?}");
        }
        assert!(JobId::new("J-1").is_err());
        assert!(JobId::new("../etc").is_err());
    }

    #[test]
    fn requests_have_a_stable_wire_shape() {
        let req = Request {
            v: 1,
            id: 7,
            request: Operation::Apply {
                scope: ApplyScope::Packages { names: vec![PackageName::new("libtiff6").unwrap()] },
                options: RunOptions::default(),
            },
        };
        assert_eq!(
            serde_json::to_string(&req).unwrap(),
            r#"{"v":1,"id":7,"request":{"op":"apply","scope":{"kind":"packages","names":["libtiff6"]}}}"#
        );
        assert_eq!(
            serde_json::to_string(&Request { v: 1, id: 1, request: Operation::Hold {} }).unwrap(),
            r#"{"v":1,"id":1,"request":{"op":"hold"}}"#
        );
        let back = parse(json!({"v":1,"id":7,"request":{"op":"apply","scope":{"kind":"all"}}})).unwrap();
        assert_eq!(back.request, Operation::Apply { scope: ApplyScope::All {}, options: RunOptions::default() });
    }

    #[test]
    fn unknown_operations_fields_and_versions_are_rejected() {
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"run","command":"rm -rf /"}})).is_err());
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"plan","extra":1}})).is_err());
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"plan"},"sneaky":true})).is_err());
        assert!(parse(json!({"v":2,"id":1,"request":{"op":"plan"}})).is_err());
        assert!(parse(json!({"v":1,"id":1})).is_err());
        assert!(decode_request(b"not json").is_err());
    }

    #[test]
    fn invalid_names_fail_at_parse_time() {
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"apply","scope":{"kind":"packages","names":["--force-yes"]}}})).is_err());
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"restart_services","units":["x;reboot.service"]}})).is_err());
    }

    #[test]
    fn limits_are_enforced() {
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"apply","scope":{"kind":"packages","names":[]}}})).is_err());
        let many: Vec<String> = (0..300).map(|i| format!("pkg{i}")).collect();
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"apply","scope":{"kind":"packages","names":many}}})).is_err());
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"reboot","verdict_id":"xyz"}})).is_err());
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"reboot","verdict_id":"0123456789abcdef"}})).is_ok());
    }

    #[test]
    fn a_setting_is_parsed_from_the_command_line_form_and_infinity_timeouts_are_marked() {
        let ok = |t: &str| UnitSetting::parse(t).unwrap();
        assert_eq!(ok("service.Restart=on-failure"), set(SettingSection::Service, "Restart", "on-failure"));
        assert_eq!(ok(" Timer.OnCalendar = daily "), set(SettingSection::Timer, "OnCalendar", "daily"));
        assert_eq!(ok("Unit.Description="), set(SettingSection::Unit, "Description", ""));
        for bad in ["Restart=always", "Service.Restart", "Mount.Where=/x", "Service.ExecStart=/bin/true", "Service.Nice=x", "=x", ""] {
            assert!(UnitSetting::parse(bad).is_err(), "{bad:?}");
        }
        assert!(ok("Service.TimeoutStopSec=infinity").waits_forever());
        assert!(ok("Service.TimeoutStartSec=30s infinity").waits_forever());
        assert!(!ok("Service.TimeoutStopSec=30s").waits_forever());
        assert!(!ok("Service.MemoryMax=infinity").waits_forever(), "only start and stop timeouts can hang a shutdown");
    }

    #[test]
    fn service_control_takes_services_and_timers_only_and_is_mutating() {
        let op = |u: &str| serde_json::from_str::<Operation>(&format!(r#"{{"op":"service_control","unit":"{u}","action":"stop"}}"#));
        assert!(op("smbd.service").is_ok() && op("apt-daily.timer").is_ok() && op("getty@tty1.service").is_ok());
        for bad in ["smbd", "x.mount", "-x.service", "a b.service", ".timer", "../x.service", "a;b.service"] {
            assert!(op(bad).is_err(), "{bad}");
        }
        let stop = Operation::ServiceControl { unit: ControllableUnit::new("smbd.service").unwrap(), action: ServiceAction::Stop };
        assert!(stop.is_mutating());
        assert_eq!(stop.summary(), "service stop smbd.service");
        assert_eq!(serde_json::to_string(&stop).unwrap(), r#"{"op":"service_control","unit":"smbd.service","action":"stop"}"#);
        assert!(serde_json::from_str::<Operation>(r#"{"op":"service_control","unit":"a.service","action":"mask"}"#).is_err());
        assert!(serde_json::from_str::<Operation>(r#"{"op":"service_control","unit":"a.service","action":"stop","force":true}"#).is_err());
    }

    #[test]
    fn the_blocklist_protects_access_networking_the_fan_controller_and_overseer() {
        for blocked in [
            "ssh@x.service",
            "acme-fan-controller.service",
            "overseerd.service",
            "overseer-exec.service",
            "dbus.service",
            "NetworkManager.service",
            "systemd-logind.service",
            "systemd-networkd.service",
            "user@1000.service",
            "getty@tty1.service",
            "libvirt-guests.service",
        ] {
            let p = protection(blocked).unwrap_or_else(|| panic!("{blocked} must be protected"));
            assert_eq!(p.level, ProtectionLevel::Blocked, "{blocked}");
            assert!(!p.text.is_empty());
        }
        // The lifelines are guarded since the owner's decision of 2026-12-10: a restart with a preflight and a rescue timer, and
        // nothing else that could cut the host off (stop, disable, edits stay refused).
        for guarded in ["sshd.service", "ssh.service", "ssh.socket", "tailscaled.service"] {
            assert_eq!(protection(guarded).map(|p| p.level), Some(ProtectionLevel::Guarded), "{guarded}");
        }
        for warned in ["docker.service", "smbd.service", "libvirtd.service", "ollama.service"] {
            assert_eq!(protection(warned).map(|p| p.level), Some(ProtectionLevel::Warn), "{warned}");
        }
        for free in [
            "unattended-upgrades.service",
            "apt-daily.timer",
            "apt-daily-upgrade.timer",
            "cups.service",
            "apport.service",
            "bluetooth.service",
        ] {
            assert!(protection(free).is_none(), "{free} should be controllable");
        }
    }

    #[test]
    fn only_state_changing_operations_are_mutating() {
        for read in [
            Operation::Status {},
            Operation::Plan { options: RunOptions::default() },
            Operation::Verdict {},
            Operation::ListJobs { limit: None },
            Operation::ScheduleDryRun { target: candidate_target(), count: 5, from: None },
        ] {
            assert!(!read.is_mutating(), "{read:?}");
        }
        for write in [
            Operation::Hold {},
            Operation::Resume {},
            Operation::Interrupt {},
            Operation::Apply { scope: ApplyScope::All {}, options: RunOptions::default() },
            Operation::RestartServices { units: vec![] },
            Operation::Reboot { verdict_id: "0123456789abcdef".into() },
            Operation::Shutdown { host: "builder".into() },
        ] {
            assert!(write.is_mutating(), "{write:?}");
        }
    }

    #[test]
    fn shutdown_names_a_plain_host_and_nothing_else() {
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"shutdown","host":"builder"}})).is_ok());
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"shutdown","host":"a.b-c_1"}})).is_ok());
        for bad in ["", "a b", "x;poweroff", "$(id)", "../x"] {
            assert!(parse(json!({"v":1,"id":1,"request":{"op":"shutdown","host":bad}})).is_err(), "{bad:?}");
        }
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"shutdown","host":"a","force":true}})).is_err(), "no extra fields");
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"shutdown"}})).is_err(), "the host is required");
    }

    #[test]
    fn verdict_id_depends_on_the_decision_not_on_timestamps() {
        let a = json!({"restart":{"action":"reboot","reasons":["k"],"services":["a.service"],"unsafe_services":[],"blockers":[],"generated":"t1"}});
        let b = json!({"restart":{"action":"reboot","reasons":["k"],"services":["a.service"],"unsafe_services":[],"blockers":[],"generated":"t2"}});
        let c = json!({"restart":{"action":"reboot","reasons":["k"],"services":["a.service"],"unsafe_services":[],"blockers":["dkms"]}});
        assert_eq!(verdict_id(&a), verdict_id(&b));
        assert_ne!(verdict_id(&a), verdict_id(&c));
        assert_eq!(verdict_id(&a).len(), 16);
    }

    #[test]
    fn frames_roundtrip_and_oversize_is_refused() {
        let f = Frame::Error { id: 3, code: ErrorCode::Busy, message: "a job is running".into() };
        let line = encode_line(&f).unwrap();
        assert_eq!(*line.last().unwrap(), b'\n');
        assert_eq!(decode_frame(&line[..line.len() - 1]).unwrap(), f);
        let huge = Frame::Error { id: 1, code: ErrorCode::Internal, message: "x".repeat(MAX_FRAME_BYTES) };
        assert!(encode_line(&huge).is_err());
    }

    #[tokio::test]
    async fn read_frame_bounds_memory_and_detects_truncation() {
        let mut ok = tokio::io::BufReader::new(&b"{\"a\":1}\n{\"b\":2}\n"[..]);
        assert_eq!(read_frame(&mut ok).await.unwrap().unwrap(), b"{\"a\":1}");
        assert_eq!(read_frame(&mut ok).await.unwrap().unwrap(), b"{\"b\":2}");
        assert!(read_frame(&mut ok).await.unwrap().is_none());
        let mut cut = tokio::io::BufReader::new(&b"{\"a\":1"[..]);
        assert!(read_frame(&mut cut).await.is_err());
        let big = vec![b'x'; MAX_FRAME_BYTES + 10];
        let mut over = tokio::io::BufReader::new(&big[..]);
        assert!(read_frame(&mut over).await.is_err());
    }

    #[tokio::test]
    async fn client_matches_replies_to_requests_and_surfaces_remote_errors() {
        use client::{CallError, Client};
        use tokio::io::{AsyncWriteExt, duplex};
        let (a, b) = duplex(4096);
        let (cr, cw) = tokio::io::split(a);
        let (sr, mut sw) = tokio::io::split(b);
        tokio::spawn(async move {
            let mut sr = tokio::io::BufReader::new(sr);
            for n in 0..2 {
                let line = read_frame(&mut sr).await.unwrap().unwrap();
                let req = decode_request(&line).unwrap();
                let frame = if n == 0 {
                    Frame::Reply { id: req.id, reply: Reply::Done }
                } else {
                    Frame::Error { id: req.id, code: ErrorCode::Busy, message: "busy".into() }
                };
                sw.write_all(&encode_line(&frame).unwrap()).await.unwrap();
            }
        });
        let mut c = Client::new(tokio::io::BufReader::new(cr), cw);
        assert!(matches!(c.call(Operation::Hold {}).await.unwrap(), Reply::Done));
        match c.call(Operation::Resume {}).await {
            Err(CallError::Remote { code: ErrorCode::Busy, message }) => assert_eq!(message, "busy"),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn client_reports_a_closed_connection_as_a_protocol_error() {
        use client::{CallError, Client};
        use tokio::io::duplex;
        let (a, b) = duplex(4096);
        drop(b);
        let (cr, cw) = tokio::io::split(a);
        let mut c = Client::new(tokio::io::BufReader::new(cr), cw);
        assert!(matches!(c.call(Operation::Status {}).await, Err(CallError::Protocol(_)) | Err(CallError::Io(_))));
    }

    // ---- unit overrides ----

    fn set(section: SettingSection, key: &str, value: &str) -> UnitSetting {
        UnitSetting::new(section, key, value).unwrap()
    }

    #[test]
    fn only_allow_listed_settings_with_well_formed_values_exist() {
        assert!(UnitSetting::new(SettingSection::Timer, "OnCalendar", "*-*-* 06:00").is_ok());
        assert!(UnitSetting::new(SettingSection::Timer, "OnCalendar", "Mon,Fri *-*-* 03:30:00").is_ok());
        assert!(UnitSetting::new(SettingSection::Timer, "RandomizedDelaySec", "30min").is_ok());
        assert!(UnitSetting::new(SettingSection::Service, "MemoryMax", "2G").is_ok());
        assert!(UnitSetting::new(SettingSection::Service, "Restart", "on-failure").is_ok());
        assert!(UnitSetting::new(SettingSection::Service, "Nice", "-5").is_ok());
        // nothing that could run another program or change the environment is on the list
        for (sec, key) in [
            (SettingSection::Service, "ExecStart"),
            (SettingSection::Service, "ExecStartPre"),
            (SettingSection::Service, "Environment"),
            (SettingSection::Service, "User"),
            (SettingSection::Service, "WorkingDirectory"),
            (SettingSection::Unit, "Requires"),
            (SettingSection::Timer, "Unit"),
        ] {
            assert!(UnitSetting::new(sec, key, "x").is_err(), "{key}");
        }
        // values cannot smuggle a new line, a new key or a different shape
        for (key, bad) in [
            ("Restart", "always\nExecStart=/bin/sh"),
            ("Restart", "sometimes"),
            ("MemoryMax", "2 gigabytes"),
            ("CPUQuota", "50"),
            ("Nice", "1.5"),
        ] {
            let sec = if key == "Restart" || key == "MemoryMax" || key == "CPUQuota" || key == "Nice" {
                SettingSection::Service
            } else {
                SettingSection::Timer
            };
            assert!(UnitSetting::new(sec, key, bad).is_err(), "{key}={bad:?}");
        }
        assert!(UnitSetting::new(SettingSection::Timer, "OnCalendar", "daily\n[Service]").is_err());
        assert!(UnitSetting::new(SettingSection::Unit, "Description", "has $VAR").is_err());
        assert!(UnitSetting::new(SettingSection::Timer, "OnBootSec", "5 fortnights").is_err());
    }

    #[test]
    fn settings_arriving_as_json_are_validated_the_same_way() {
        let good: Result<Operation, _> = serde_json::from_str(
            r#"{"op":"set_override","unit":"apt-daily.timer","settings":[{"section":"Timer","key":"OnCalendar","value":"*-*-* 06:00"}]}"#,
        );
        assert!(good.is_ok());
        let bad: Result<Operation, _> = serde_json::from_str(
            r#"{"op":"set_override","unit":"x.service","settings":[{"section":"Service","key":"ExecStart","value":"/bin/true"}]}"#,
        );
        assert!(bad.is_err());
        let extra: Result<Operation, _> = serde_json::from_str(
            r#"{"op":"set_override","unit":"x.service","settings":[{"section":"Service","key":"Nice","value":"1","extra":1}]}"#,
        );
        assert!(extra.is_err());
    }

    #[test]
    fn an_override_must_fit_its_unit_and_not_repeat_a_scalar() {
        let unit = |n: &str| ControllableUnit::new(n).unwrap();
        let op = |u: &str, settings| Operation::SetOverride { unit: unit(u), settings };
        assert!(op("a.timer", vec![set(SettingSection::Timer, "OnCalendar", "daily")]).check_limits().is_ok());
        assert!(op("a.service", vec![set(SettingSection::Timer, "OnCalendar", "daily")]).check_limits().is_err());
        assert!(op("a.timer", vec![set(SettingSection::Service, "Nice", "1")]).check_limits().is_err());
        assert!(op("a.service", vec![]).check_limits().is_err());
        assert!(
            op("a.service", vec![set(SettingSection::Service, "Nice", "1"), set(SettingSection::Service, "Nice", "2")])
                .check_limits()
                .is_err()
        );
        // a list key may repeat: two calendars are two schedules
        assert!(
            op("a.timer", vec![set(SettingSection::Timer, "OnCalendar", "daily"), set(SettingSection::Timer, "OnCalendar", "Sun")])
                .check_limits()
                .is_ok()
        );
        let many: Vec<UnitSetting> = (0..=MAX_SETTINGS).map(|_| set(SettingSection::Timer, "OnCalendar", "daily")).collect();
        assert!(op("a.timer", many).check_limits().is_err());
    }

    #[test]
    fn overrides_render_with_a_reset_line_and_read_back_unchanged() {
        let settings = vec![
            set(SettingSection::Timer, "OnCalendar", "*-*-* 06:00"),
            set(SettingSection::Timer, "OnCalendar", "Sun *-*-* 03:00"),
            set(SettingSection::Timer, "Persistent", "yes"),
            set(SettingSection::Service, "Nice", "10"),
        ];
        let text = render_override(&settings);
        assert!(text.contains("[Service]\nNice=10\n"));
        assert!(text.contains("[Timer]\nOnCalendar=\nOnCalendar=*-*-* 06:00\nOnCalendar=Sun *-*-* 03:00\nPersistent=yes\n"), "{text}");
        let (back, foreign) = parse_override(&text);
        assert!(!foreign);
        let mut want = settings.clone();
        want.sort_by_key(|s| s.section as u8);
        let mut got = back;
        got.sort_by_key(|s| s.section as u8);
        assert_eq!(got.len(), want.len());
        for w in &want {
            assert!(got.contains(w), "{w:?}");
        }
        // clearing a schedule is a lone reset line
        let off = render_override(&[set(SettingSection::Timer, "OnCalendar", "")]);
        assert!(off.contains("[Timer]\nOnCalendar=\n") && !off.contains("OnCalendar=\nOnCalendar="), "{off}");
    }

    #[test]
    fn a_hand_edited_override_is_reported_as_not_fully_understood() {
        let (_, foreign) = parse_override("[Service]\nExecStart=/bin/true\n");
        assert!(foreign);
        let (_, foreign) = parse_override("[Service]\nNice=5\n");
        assert!(!foreign);
    }

    #[test]
    fn account_operations_are_mutations_with_checked_names_and_plain_audit_lines() {
        let set = Operation::SetAccess { users: vec!["alice".into()], groups: vec!["ops".into()] };
        assert!(set.is_mutating());
        assert!(set.check_limits().is_ok());
        assert_eq!(set.summary(), "set who may call the daemon: users [alice] groups [ops]");
        let sw = Operation::SetAccount { account: AccountSpec::Create { name: "overseer".into() } };
        assert!(sw.is_mutating() && sw.check_limits().is_ok());
        assert_eq!(sw.summary(), "create the account overseer and run the daemon as it");
        assert_eq!(
            Operation::SetAccount { account: AccountSpec::Existing { user: "svc".into() } }.summary(),
            "run the daemon as the existing account svc"
        );
        for bad in ["", "root", "a b", "-x", "$(id)", "1a"] {
            assert!(Operation::SetAccount { account: AccountSpec::Existing { user: bad.into() } }.check_limits().is_err(), "{bad:?}");
            assert!(Operation::SetAccess { users: vec![bad.into()], groups: vec![] }.check_limits().is_err() || bad == "root", "{bad:?}");
        }
        let many: Vec<String> = (0..65).map(|i| format!("u{i}")).collect();
        assert!(Operation::SetAccess { users: many, groups: vec![] }.check_limits().is_err());
        // The wire form is closed: an unknown field or mode does not parse.
        assert!(serde_json::from_str::<Operation>(r#"{"op":"set_account","account":{"mode":"adopt","user":"x"}}"#).is_err());
        let ok: Operation = serde_json::from_str(r#"{"op":"set_account","account":{"mode":"create","name":"overseer"}}"#).unwrap();
        assert_eq!(ok, sw);
    }

    #[test]
    fn unit_reads_are_not_mutations_but_overrides_are() {
        let u = ControllableUnit::new("a.timer").unwrap();
        assert!(!Operation::ReadUnit { unit: u.clone() }.is_mutating());
        assert!(Operation::SetOverride { unit: u.clone(), settings: vec![set(SettingSection::Timer, "Persistent", "yes")] }.is_mutating());
        assert!(Operation::RemoveOverride { unit: u.clone() }.is_mutating());
        assert_eq!(
            Operation::SetOverride { unit: u, settings: vec![set(SettingSection::Timer, "Persistent", "yes")] }.summary(),
            "set override a.timer [Timer.Persistent=yes]"
        );
    }

    #[test]
    fn the_app_is_offered_only_settings_that_fit_the_unit() {
        let timer: Vec<String> = allowed_settings("a.timer").into_iter().map(|s| s.key).collect();
        assert!(timer.contains(&"OnCalendar".to_string()) && !timer.contains(&"Nice".to_string()));
        let svc: Vec<String> = allowed_settings("a.service").into_iter().map(|s| s.key).collect();
        assert!(svc.contains(&"Nice".to_string()) && !svc.contains(&"OnCalendar".to_string()));
    }

    #[test]
    fn run_options_are_optional_typed_and_shown_to_the_approver() {
        // No options: the wire form is unchanged, so an older client and the frozen request shapes still work.
        let plain = Operation::Apply { scope: ApplyScope::All {}, options: RunOptions::default() };
        assert_eq!(serde_json::to_value(&plain).unwrap(), json!({"op":"apply","scope":{"kind":"all"}}));
        assert_eq!(serde_json::to_value(Operation::Plan { options: RunOptions::default() }).unwrap(), json!({"op":"plan"}));
        assert_eq!(plain.summary(), "apply all");

        let o =
            RunOptions { safe_upgrade: true, autoclean: true, skip: vec![SkipStage::SnapPrune, SkipStage::SnapPrune, SkipStage::RcPurge] };
        let apply = Operation::Apply { scope: ApplyScope::All {}, options: o.clone() };
        let wire = serde_json::to_value(&apply).unwrap();
        assert_eq!(wire["options"], json!({"safe_upgrade":true,"autoclean":true,"skip":["snap-prune","snap-prune","rc-purge"]}));
        assert_eq!(parse(json!({"v":1,"id":1,"request":wire})).unwrap().request, apply);
        // What the approver and the audit log read names every option, and a repeat is shown once.
        assert_eq!(apply.summary(), "apply all (safe upgrade, autoclean, skip snap-prune rc-purge)");
        assert_eq!(o.skip_names(), ["snap-prune", "rc-purge"]);
        assert_eq!(Operation::Plan { options: o }.summary(), "plan (safe upgrade, autoclean, skip snap-prune rc-purge)");
        // A partial object fills in the defaults.
        let r = parse(json!({"v":1,"id":1,"request":{"op":"plan","options":{"autoclean":true}}})).unwrap();
        assert_eq!(r.request, Operation::Plan { options: RunOptions { autoclean: true, ..RunOptions::default() } });
    }

    #[test]
    fn update_settings_are_typed_validated_and_not_something_an_agent_may_ask_for() {
        let s = UpdateSettings {
            upgrade_mode: UpgradeMode::Safe,
            cache_clean: CacheClean::Obsolete,
            skip: vec![SkipStage::SnapPrune],
            locks: vec![PackageLock { package: PackageName::new("libfoo").unwrap(), version: Some("1.2-3".into()), since: None }],
        };
        let op = Operation::SetUpdateSettings { expect_revision: "0123456789abcdef".into(), settings: s.clone() };
        let wire = serde_json::to_value(&op).unwrap();
        assert_eq!(
            wire["settings"],
            json!({"upgrade_mode":"safe","cache_clean":"obsolete","skip":["snap-prune"],"locks":[{"package":"libfoo","version":"1.2-3"}]})
        );
        assert_eq!(parse(json!({"v":1,"id":1,"request":wire})).unwrap().request, op);
        assert!(op.is_mutating() && !Operation::GetUpdateSettings {}.is_mutating());
        assert_eq!(
            op.summary(),
            "set update settings (from revision 0123456789abcdef): upgrade safe, cache obsolete, skip [snap-prune], locked [libfoo]"
        );
        // Settings are guards: an agent has no class to ask for them in, in any mode.
        assert_eq!(crate::approvals::class_of(&op), None);
        // A partial object takes the defaults.
        let r = parse(json!({"v":1,"id":1,"request":{"op":"set_update_settings","expect_revision":"ab","settings":{"skip":["firmware"]}}}))
            .unwrap();
        let Operation::SetUpdateSettings { settings, .. } = r.request else { panic!() };
        assert_eq!((settings.upgrade_mode, settings.cache_clean), (UpgradeMode::Full, CacheClean::All));
    }

    #[test]
    fn update_settings_refuse_what_cannot_be_applied() {
        let rev = "0123456789abcdef".to_string();
        let lock = |n: &str| PackageLock { package: PackageName::new(n).unwrap(), version: None, since: None };
        let bad = |s: UpdateSettings| Operation::SetUpdateSettings { expect_revision: rev.clone(), settings: s }.check_limits().is_err();
        assert!(bad(UpdateSettings { locks: vec![lock("aa"), lock("aa")], ..Default::default() }), "twice");
        assert!(bad(UpdateSettings {
            locks: vec![PackageLock { version: Some("1.0; reboot".into()), ..lock("aa") }],
            ..Default::default()
        }));
        assert!(bad(UpdateSettings { locks: vec![PackageLock { since: Some("yesterday".into()), ..lock("aa") }], ..Default::default() }));
        assert!(bad(UpdateSettings { locks: (0..300).map(|i| lock(&format!("pk{i}"))).collect(), ..Default::default() }));
        assert!(
            Operation::SetUpdateSettings { expect_revision: "nothex!".into(), settings: UpdateSettings::default() }.check_limits().is_err()
        );
        assert!(!bad(UpdateSettings { locks: vec![lock("aa"), lock("bb")], ..Default::default() }));
        // A glob or an option-looking name is not a package name at all.
        for name in ["lib*", "-y", "a b"] {
            assert!(serde_json::from_value::<PackageLock>(json!({"package": name})).is_err(), "{name}");
        }
        assert!(serde_json::from_value::<UpdateSettings>(json!({"upgrade_mode":"yolo"})).is_err());
        assert!(serde_json::from_value::<UpdateSettings>(json!({"command":"id"})).is_err());
    }

    #[test]
    fn run_options_refuse_unknown_stages_free_text_and_package_lists() {
        for options in [
            json!({"skip":["upgrade"]}),
            json!({"skip":["cache-clean"]}),
            json!({"skip":["snap-prune; reboot"]}),
            json!({"command":"id"}),
            json!({"safe_upgrade":"yes"}),
        ] {
            assert!(parse(json!({"v":1,"id":1,"request":{"op":"apply","scope":{"kind":"all"},"options":options}})).is_err(), "{options}");
        }
        let pkg = ApplyScope::Packages { names: vec![PackageName::new("libtiff6").unwrap()] };
        let with = Operation::Apply { scope: pkg.clone(), options: RunOptions { safe_upgrade: true, ..RunOptions::default() } };
        assert!(with.check_limits().is_err(), "options do not apply to a package list");
        assert!(Operation::Apply { scope: pkg, options: RunOptions::default() }.check_limits().is_ok());
        let many = RunOptions { skip: vec![SkipStage::Firmware; 6], ..RunOptions::default() };
        assert!(Operation::Plan { options: many }.check_limits().is_err());
        assert!(SkipStage::ALL.iter().all(|s| SkipStage::parse(s.name()) == Some(*s)));
    }

    // ---- schedule dry run -------------------------------------------------------------------------

    fn candidate_json() -> Value {
        json!({
            "id": "nightly-updates", "title": "Nightly updates",
            "when": { "tz": "America/Chicago", "rule": { "kind": "weekly", "on": ["tue", "thu"], "at": ["03:30"] } },
            "steps": [ { "kind": "plan" } ]
        })
    }

    fn candidate_target() -> schedule::ScheduleTarget {
        serde_json::from_value(json!({ "kind": "candidate", "schedule": candidate_json() })).unwrap()
    }

    fn dry_run(extra: Value) -> Result<Request, ProtoError> {
        let mut op = json!({ "op": "schedule_dry_run", "target": { "kind": "candidate", "schedule": candidate_json() } });
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            op[k] = v;
        }
        parse(json!({ "v": 1, "id": 1, "request": op }))
    }

    #[test]
    fn schedule_dry_run_round_trips_and_denies_unknown_fields() {
        let r = dry_run(json!({ "count": 3, "from": 1796385600 })).unwrap();
        let Operation::ScheduleDryRun { count, from, .. } = &r.request else { panic!("wrong operation") };
        assert_eq!((*count, *from), (3, Some(1_796_385_600)));
        let line = serde_json::to_string(&r).unwrap();
        assert_eq!(decode_request(line.as_bytes()).unwrap(), r);
        // The count defaults to five and `from` to nothing.
        let d = dry_run(json!({})).unwrap();
        let Operation::ScheduleDryRun { count, from, .. } = &d.request else { panic!() };
        assert_eq!((*count, *from), (5, None));
        // Unknown fields anywhere, a wrong kind, a missing target, a bad civil value: all refused at decode.
        assert!(dry_run(json!({ "force": true })).is_err());
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"schedule_dry_run","target":{"kind":"saved","id":"x"}}})).is_err());
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"schedule_dry_run"}})).is_err());
        let mut bad = candidate_json();
        bad["when"]["extra"] = json!(1);
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"schedule_dry_run","target":{"kind":"candidate","schedule":bad}}})).is_err());
        let mut bad = candidate_json();
        bad["when"]["rule"]["at"] = json!(["3:30"]);
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"schedule_dry_run","target":{"kind":"candidate","schedule":bad}}})).is_err());
        let mut bad = candidate_json();
        bad["steps"][0]["bogus"] = json!(true);
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"schedule_dry_run","target":{"kind":"candidate","schedule":bad}}})).is_err());
    }

    #[test]
    fn schedule_dry_run_is_a_read_with_no_approval_class_and_a_string_free_summary() {
        let hostile = json!({
            "id": "evil\u{7}id", "title": "SECRET-TITLE \n$(rm -rf /)", "note": "SECRET-NOTE",
            "when": { "tz": "Mars/SECRET-ZONE", "rule": { "kind": "daily", "at": ["03:30"] },
                      "blackouts": [ { "from": "2026-12-24", "to": "2026-12-26", "why": "SECRET-WHY" } ] },
            "steps": [ { "kind": "task", "id": "SECRET-TASK" }, { "kind": "plan" } ]
        });
        let op: Operation =
            serde_json::from_value(json!({ "op": "schedule_dry_run", "target": { "kind": "candidate", "schedule": hostile } })).unwrap();
        assert!(!op.is_mutating());
        assert!(approvals::class_of(&op).is_none(), "a preview needs no approval and cannot be requested");
        let line = op.summary();
        assert_eq!(line, "preview schedule (daily rule, 2 steps)");
        assert!(!line.contains("SECRET") && !line.contains('\u{7}'));
    }

    #[test]
    fn schedule_dry_run_limits_are_bounds_only() {
        // A draft full of mistakes is accepted: the mistakes are findings, not refusals.
        let mut draft = candidate_json();
        draft["id"] = json!("BAD ID");
        draft["when"]["rule"]["at"] = json!(["04:00", "03:30"]);
        draft["when"]["jitter_secs"] = json!(999_999);
        let ok = parse(json!({"v":1,"id":1,"request":{"op":"schedule_dry_run","target":{"kind":"candidate","schedule":draft}}}));
        assert!(ok.is_ok(), "{ok:?}");
        let count = |n: u64| dry_run(json!({ "count": n }));
        assert!(count(0).is_err() && count(21).is_err() && count(1).is_ok() && count(20).is_ok());
        assert_eq!(count(0).unwrap_err().0, "the preview count must be 1 to 20");
        assert_eq!(dry_run(json!({ "from": 915_148_800 })).unwrap_err().0, "the start time is outside 2000 to 2099");
        assert!(dry_run(json!({ "from": 4_102_444_800i64 })).is_err());
        assert!(dry_run(json!({ "from": 946_684_800 })).is_ok());
        let mut big = candidate_json();
        big["id"] = json!("x".repeat(200));
        let e = parse(json!({"v":1,"id":1,"request":{"op":"schedule_dry_run","target":{"kind":"candidate","schedule":big}}})).unwrap_err();
        assert_eq!(e.0, "the schedule document is too large (id)");
        let mut many = candidate_json();
        many["steps"] = json!((0..30).map(|_| json!({"kind":"plan"})).collect::<Vec<_>>());
        assert!(parse(json!({"v":1,"id":1,"request":{"op":"schedule_dry_run","target":{"kind":"candidate","schedule":many}}})).is_err());
    }

    #[test]
    fn status_features_are_optional_for_an_older_daemon() {
        let old = json!({"daemon_version":"0.1.0","protocol":1,"host":"builder","held":false,"running":null});
        let info: StatusInfo = serde_json::from_value(old).unwrap();
        assert!(info.features.is_empty());
        let reply = Reply::SchedulePreview {
            preview: Box::new(schedule::SchedulePreview {
                valid: true,
                computed_by: schedule::Computed::Host,
                now: 1,
                from: 1,
                zone: None,
                sentence: None,
                findings: vec![],
                items: vec![],
                runs: 0,
                more: false,
                never_fires: None,
                search: schedule::SearchStats { examined: 0, days: 0, stop: schedule::Stop::Count },
                content_hash: None,
            }),
        };
        let v = serde_json::to_value(&reply).unwrap();
        assert_eq!(v["kind"], "schedule_preview");
        assert_eq!(serde_json::from_value::<Reply>(v).unwrap(), reply);
    }
}
