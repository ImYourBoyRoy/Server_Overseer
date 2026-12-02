//! The closed set of operations the root executor will perform, and the wire format around them.
//!
//! Everything a client can ask for is a variant of [`Operation`]. There is no command string anywhere:
//! names are validated newtypes, unknown operations and unknown fields are rejected at parse time, and
//! frames are bounded. The executor still re-validates against live system state; this crate only makes
//! malformed or hostile input unrepresentable.

pub mod approvals;
pub mod policy;
pub use policy::{BusyItem, BusyRules, Census, OnBusy, OnFailure, Policy, Task, TaskKind, busy_items};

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
    // Services and timers can be started, stopped, restarted, enabled and disabled through this interface.
    let stem = s.strip_suffix(".service").or_else(|| s.strip_suffix(".timer"));
    let ok_chars = s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '-' | '@' | '\\'));
    if s.len() > 256 || s.starts_with('-') || !ok_chars || stem.is_none_or(|t| t.is_empty()) {
        return err(format!("not a valid service or timer unit name: {s:?}"));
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
    /// A systemd `.service` or `.timer` unit name.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

impl ServiceAction {
    pub fn verb(self) -> &'static str {
        match self {
            ServiceAction::Start => "start",
            ServiceAction::Stop => "stop",
            ServiceAction::Restart => "restart",
            ServiceAction::Enable => "enable",
            ServiceAction::Disable => "disable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionLevel {
    /// Cannot be controlled from here at all.
    Blocked,
    /// Allowed, but the person must be told what it affects first.
    Warn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Protection {
    pub level: ProtectionLevel,
    pub text: &'static str,
}

const BLOCKED_EXACT: &[(&str, &str)] = &[
    ("overseer-exec.service", "This is Server Overseer itself."),
    ("overseerd.service", "This is Server Overseer itself."),
    ("ssh.service", "This is remote access to the host: stopping it would lock you out."),
    ("sshd.service", "This is remote access to the host: stopping it would lock you out."),
    ("ssh.socket", "This is remote access to the host: stopping it would lock you out."),
    ("tailscaled.service", "This is remote access over Tailscale."),
    ("dbus.service", "The system message bus: stopping it breaks the machine until a reboot."),
    ("dbus-broker.service", "The system message bus: stopping it breaks the machine until a reboot."),
    ("polkit.service", "Authorisation for system services."),
    ("NetworkManager.service", "Networking: stopping it can cut the host off."),
    ("networking.service", "Networking: stopping it can cut the host off."),
    ("wpa_supplicant.service", "Networking: stopping it can cut the host off."),
    ("libvirt-guests.service", "Stopping it shuts the virtual machines down. Use the VM shutdown tools instead."),
];

const BLOCKED_PREFIX: &[(&str, &str)] = &[
    ("systemd-", "A core systemd service: it is restarted only by a reboot."),
    ("user@", "A logged-in user's session manager."),
    ("user-runtime-dir@", "A logged-in user's session."),
    ("getty@", "A login console."),
    ("serial-getty@", "A login console."),
    ("console-getty", "A login console."),
    ("emergency", "Emergency mode."),
    ("rescue", "Rescue mode."),
];

const WARN_EXACT: &[(&str, &str)] = &[
    ("docker.service", "Stopping or restarting Docker stops every container on this host."),
    ("containerd.service", "Stopping or restarting containerd stops the containers it runs."),
    ("libvirtd.service", "Management of the virtual machines stops; running guests keep running."),
    ("smbd.service", "File shares disconnect for everyone using them."),
    ("nmbd.service", "File share name discovery stops."),
    ("ollama.service", "Models stop answering until it is started again."),
    ("ufw.service", "This is the firewall."),
    ("nvidia-persistenced.service", "GPU state is no longer kept loaded."),
];

/// Whether a unit may be controlled from here. The executor enforces this; the app shows the same answer.
pub fn protection(unit: &str) -> Option<Protection> {
    let pick = |table: &'static [(&'static str, &'static str)], level| {
        table.iter().find(|(n, _)| *n == unit).map(|(_, t)| Protection { level, text: t })
    };
    if let Some(p) = pick(BLOCKED_EXACT, ProtectionLevel::Blocked) {
        return Some(p);
    }
    // Any fan controller, whatever the vendor or project calls its unit: hardware cooling is managed separately.
    if unit.ends_with("fan-controller.service") {
        return Some(Protection {
            level: ProtectionLevel::Blocked,
            text: "The fan controller is managed separately and is out of scope here.",
        });
    }
    if let Some((_, t)) = BLOCKED_PREFIX.iter().find(|(p, _)| unit.starts_with(p)) {
        return Some(Protection { level: ProtectionLevel::Blocked, text: t });
    }
    pick(WARN_EXACT, ProtectionLevel::Warn)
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
}

/// Everything a client may ask for. Closed: there is no way to express another command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    /// Daemon and engine versions, whether the queue is held, the running job.
    Status {},
    /// Read-only simulation of an update run.
    Plan {},
    /// Read-only restart verdict with an id to confirm against.
    Verdict {},
    Apply {
        scope: ApplyScope,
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
    /// Start, stop, restart, enable or disable one service or timer. Units in the blocklist are refused.
    ServiceControl {
        unit: ControllableUnit,
        action: ServiceAction,
    },
    /// Read what a service or timer is: its unit file, drop-ins, state and this tool's override.
    ReadUnit {
        unit: ControllableUnit,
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
    /// What is running right now that a reboot or restart would interrupt, under the host's busy rules.
    Busy {},
}

impl Operation {
    /// Operations that change the machine or the queue.
    pub fn is_mutating(&self) -> bool {
        !matches!(
            self,
            Operation::Status {}
                | Operation::Plan {}
                | Operation::Verdict {}
                | Operation::ListJobs { .. }
                | Operation::JobLog { .. }
                | Operation::ReadUnit { .. }
                | Operation::GetPolicy {}
                | Operation::Busy {}
        )
    }

    /// One line for the audit log. Never contains anything but validated names.
    pub fn summary(&self) -> String {
        match self {
            Operation::Status {} => "status".into(),
            Operation::Plan {} => "plan".into(),
            Operation::Verdict {} => "verdict".into(),
            Operation::Apply { scope: ApplyScope::All {} } => "apply all".into(),
            Operation::Apply { scope: ApplyScope::Packages { names } } => {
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
            Operation::ServiceControl { unit, action } => format!("service {} {unit}", action.verb()),
            Operation::ReadUnit { unit } => format!("read unit {unit}"),
            Operation::SetOverride { unit, settings } => {
                format!(
                    "set override {unit} [{}]",
                    settings.iter().map(|s| format!("{}.{}={}", s.section.name(), s.key, s.value)).collect::<Vec<_>>().join("; ")
                )
            }
            Operation::RemoveOverride { unit } => format!("remove override {unit}"),
            Operation::GetPolicy {} => "read policy".into(),
            Operation::Busy {} => "read busy state".into(),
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
            Operation::Apply { scope: ApplyScope::Packages { names } } if names.is_empty() => {
                err("apply packages needs at least one package")
            }
            Operation::Apply { scope: ApplyScope::Packages { names } } if names.len() > MAX_NAMES => {
                err("too many packages in one request")
            }
            Operation::RestartServices { units } if units.len() > MAX_NAMES => err("too many units in one request"),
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusInfo {
    pub daemon_version: String,
    pub protocol: u32,
    pub host: String,
    pub engine: Option<String>,
    pub held: bool,
    pub running: Option<JobRecord>,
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
    Policy {
        revision: u64,
        policy: Policy,
        hooks: Vec<String>,
        problems: Vec<String>,
    },
    Busy {
        items: Vec<BusyItem>,
        blocking: bool,
        on_busy: OnBusy,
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
            request: Operation::Apply { scope: ApplyScope::Packages { names: vec![PackageName::new("libtiff6").unwrap()] } },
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
        assert_eq!(back.request, Operation::Apply { scope: ApplyScope::All {} });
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
            "sshd.service",
            "ssh.service",
            "tailscaled.service",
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
        for read in [Operation::Status {}, Operation::Plan {}, Operation::Verdict {}, Operation::ListJobs { limit: None }] {
            assert!(!read.is_mutating(), "{read:?}");
        }
        for write in [
            Operation::Hold {},
            Operation::Resume {},
            Operation::Interrupt {},
            Operation::Apply { scope: ApplyScope::All {} },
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
}
