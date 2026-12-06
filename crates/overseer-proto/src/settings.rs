//! Per-device update settings: how an update runs by default (including unattended and scheduled runs) and which
//! applications are locked at their installed version. They live in the host's fleet policy file, in a block this
//! tool owns; everything outside the block stays the owner's, untouched.

use crate::{PackageName, SkipStage};
use serde::{Deserialize, Serialize};

/// The most locks and skipped stages one device keeps in its managed block.
pub const MAX_LOCKS: usize = 256;

/// `full-upgrade`, or `upgrade --with-new-pkgs` (which never removes an installed package).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpgradeMode {
    #[default]
    Full,
    Safe,
}

impl UpgradeMode {
    pub fn name(self) -> &'static str {
        match self {
            UpgradeMode::Full => "full",
            UpgradeMode::Safe => "safe",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "full" => Some(UpgradeMode::Full),
            "safe" => Some(UpgradeMode::Safe),
            _ => None,
        }
    }
}

/// `apt-get clean` (the whole download cache) or `autoclean` (only obsolete files).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CacheClean {
    #[default]
    All,
    Obsolete,
}

impl CacheClean {
    pub fn name(self) -> &'static str {
        match self {
            CacheClean::All => "all",
            CacheClean::Obsolete => "obsolete",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "all" => Some(CacheClean::All),
            "obsolete" => Some(CacheClean::Obsolete),
            _ => None,
        }
    }
}

/// An application held at the version installed when it was locked (`apt-mark hold`). `version` and `since` are
/// information for people: the daemon fills them in from the machine when a lock is added without them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageLock {
    pub package: PackageName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// `YYYY-MM-DD`, UTC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

pub fn valid_lock_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 80 && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '~' | ':' | '-' | '_'))
}

pub fn valid_lock_date(d: &str) -> bool {
    let b = d.as_bytes();
    b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

/// What the tool manages on one device. The defaults are the plain behaviour, written as an empty block.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdateSettings {
    pub upgrade_mode: UpgradeMode,
    pub cache_clean: CacheClean,
    /// Stages every run on this device leaves out (an unattended one too), besides the ones the file's own rules skip.
    pub skip: Vec<SkipStage>,
    pub locks: Vec<PackageLock>,
}

impl UpdateSettings {
    /// A problem with the request itself (the host also refuses what its policy parser or `apt-mark` refuses).
    pub fn validate(&self) -> Result<(), String> {
        if self.skip.len() > SkipStage::ALL.len() {
            return Err("too many stages to skip".into());
        }
        if self.locks.len() > MAX_LOCKS {
            return Err("too many locked applications".into());
        }
        for (i, l) in self.locks.iter().enumerate() {
            if self.locks[..i].iter().any(|o| o.package == l.package) {
                return Err(format!("{} is locked twice", l.package));
            }
            if l.version.as_deref().is_some_and(|v| !valid_lock_version(v)) {
                return Err(format!("{} has a version that is not a version", l.package));
            }
            if l.since.as_deref().is_some_and(|d| !valid_lock_date(d)) {
                return Err(format!("{} has a date that is not YYYY-MM-DD", l.package));
            }
        }
        Ok(())
    }

    /// One line for the audit log and the approver: names only, validated.
    pub fn describe(&self) -> String {
        let skips: Vec<&str> = self.skip.iter().map(|s| s.name()).collect();
        let locks: Vec<&str> = self.locks.iter().map(|l| l.package.as_str()).collect();
        format!(
            "upgrade {}, cache {}, skip [{}], locked [{}]",
            self.upgrade_mode.name(),
            self.cache_clean.name(),
            skips.join(" "),
            locks.join(" ")
        )
    }
}

/// What the file's own (hand-written) rules set. Shown, never edited here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRules {
    pub hold: Vec<String>,
    pub skip: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_mode: Option<UpgradeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_clean: Option<CacheClean>,
}

/// Whether one package is installed on a device, and at which version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageState {
    pub package: PackageName,
    /// The installed version, or `None` when the package is not installed (never installed, removed, or only its
    /// configuration files are left).
    pub installed: Option<String>,
}

/// A device's settings as the host holds them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsInfo {
    /// Identifies the file's content; a change must quote the one it read.
    pub revision: String,
    pub path: String,
    pub exists: bool,
    pub managed: UpdateSettings,
    pub file: FileRules,
    /// Of the managed locks, the ones the package manager holds right now.
    pub locks_applied: Vec<String>,
    /// Whether this daemon can change the file, and if not, why not.
    pub writable: bool,
    pub note: String,
}

/// A short fingerprint of a file's text: what a change must quote to prove it read the current content.
pub fn text_revision(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}
