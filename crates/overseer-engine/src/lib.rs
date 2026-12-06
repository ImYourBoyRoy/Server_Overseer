//! The read-only update engine: the plan and the restart verdict, computed in Rust.
//!
//! This is stage E1 of `docs/ENGINE_PORT.md`. It produces the plan and restart-verdict JSON documents the app and the daemon read, in the shape the former Python reference
//! printed (kept by the frozen golden vectors in `tests/golden/`). Nothing here changes a machine: every probe goes
//! through [`Host::run`], which only captures output, and no command ever comes from a client.

pub mod apply;
pub mod apt;
pub mod fnmatch;
pub mod guard;
pub mod health;
pub mod host;
pub mod lock;
pub mod logs;
pub mod plan;
pub mod policy;
pub mod probe;
pub mod pyutil;
pub mod settings;
pub mod snap;
pub mod verdict;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use apply::{ApplyOptions, ApplyOutcome};
pub use host::{ApplyHost, Control, Host, NoControl, Output, SystemHost};
pub use plan::{PlanReport, build_plan};
pub use policy::{Policy, PolicyError};
pub use verdict::{RestartAdvice, collect_advice, collect_advice_with};

use serde_json::Value;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The engine's own version, reported in the documents it writes.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Exit codes of the reference, kept because the daemon and the app read them.
pub const EXIT_OK: i32 = 0;
pub const EXIT_POLICY: i32 = 3;
pub const EXIT_PENDING: i32 = 10;
pub const EXIT_RESTART_SERVICES: i32 = 11;
pub const EXIT_REBOOT: i32 = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// The policy file could not be read or parsed.
    Policy(String),
    /// A probe the document depends on failed (for example `apt-get --simulate`).
    Stage(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::Policy(m) | EngineError::Stage(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<PolicyError> for EngineError {
    fn from(e: PolicyError) -> Self {
        EngineError::Policy(e.0)
    }
}

/// What a plan covers. The defaults are what `update-clean --plan` does: a full-upgrade, every stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanOptions {
    /// `full-upgrade` (true) or `upgrade --with-new-pkgs` (false).
    pub full: bool,
    /// Stages to leave out, besides the ones the policy skips.
    pub skip: Vec<String>,
}

impl Default for PlanOptions {
    fn default() -> Self {
        Self { full: true, skip: vec![] }
    }
}

/// The engine: a host to read, the policy file that applies to it, and (when the host allows it) the ability to run
/// the maintenance itself.
#[derive(Clone, Debug)]
pub struct Engine {
    host: Arc<dyn Host>,
    /// The same machine, when it may also be changed. Only [`Engine::apply`] uses it.
    exec: Option<Arc<dyn ApplyHost>>,
    policy_path: PathBuf,
    /// The run lock, and the directory of the private run log (`None`: no file log).
    run_lock: PathBuf,
    run_log_dir: Option<PathBuf>,
}

impl Engine {
    /// An engine that can only read: the plan and the verdict.
    pub fn new(host: Arc<dyn Host>, policy_path: impl Into<PathBuf>) -> Self {
        Self::build(host, None, policy_path.into())
    }

    /// An engine that can also run the maintenance on `host`.
    pub fn with_executor(host: Arc<dyn ApplyHost>, policy_path: impl Into<PathBuf>) -> Self {
        Self::build(host.clone(), Some(host), policy_path.into())
    }

    fn build(host: Arc<dyn Host>, exec: Option<Arc<dyn ApplyHost>>, policy_path: PathBuf) -> Self {
        Self {
            host,
            exec,
            policy_path,
            run_lock: PathBuf::from(lock::DEFAULT_LOCK),
            run_log_dir: Some(PathBuf::from(logs::DEFAULT_LOG_DIR)),
        }
    }

    /// Where a run takes its lock and keeps its private log. The defaults are the reference's (`/run/update-clean.lock`
    /// and `/var/log/update-clean`), so a scheduled `update-clean` and a run by this engine exclude each other and
    /// share `last-run.json`.
    pub fn with_run_paths(mut self, lock: impl Into<PathBuf>, log_dir: Option<PathBuf>) -> Self {
        self.run_lock = lock.into();
        self.run_log_dir = log_dir;
        self
    }

    /// The lock a maintenance run (an update, a service restart, a reboot) holds while it works.
    pub fn run_lock_path(&self) -> &Path {
        &self.run_lock
    }

    /// The options of an unattended run on this engine: a full-upgrade, every stage, at this engine's lock and log paths.
    pub fn apply_options(&self) -> ApplyOptions {
        ApplyOptions { lock_path: self.run_lock.clone(), log_dir: self.run_log_dir.clone(), ..ApplyOptions::default() }
    }

    /// The real machine, with the policy at its system location.
    pub fn system() -> Self {
        Self::with_executor(Arc::new(SystemHost::new()), policy::SYSTEM_POLICY)
    }

    /// Can this engine change the machine (run [`Engine::apply`])?
    pub fn can_apply(&self) -> bool {
        self.exec.is_some()
    }

    pub fn host(&self) -> &Arc<dyn Host> {
        &self.host
    }

    /// The policy for this host. A missing file means no restrictions; an unreadable or invalid one is an error,
    /// because running without the guards the owner wrote would be the wrong way to fail.
    pub fn load_policy(&self) -> Result<Policy, EngineError> {
        load_policy(self.host.as_ref(), &self.policy_path)
    }

    /// The plan document and its exit code (0 nothing to do, 3 the policy blocks a change, 10 changes pending).
    pub fn plan(&self, opts: &PlanOptions) -> Result<(Value, i32), EngineError> {
        let policy = self.load_policy()?;
        // A policy that requires the safe upgrade is a floor: no request can ask for the full one.
        let opts = PlanOptions { full: opts.full && !policy.safe_upgrade(), skip: opts.skip.clone() };
        let report = build_plan(self.host.as_ref(), &policy, &opts)?;
        Ok((report.to_json(), report.exit_code()))
    }

    /// Run the maintenance (the staged update) on this machine, unattended, streaming its log to `sink` line by line.
    /// Needs root. Never reboots or restarts anything. `Err` means it could not even start: the policy file is
    /// unusable, or this engine was built read-only. Every other way it can stop is an [`ApplyOutcome`].
    pub fn apply(&self, opts: &ApplyOptions, ctl: &dyn Control, sink: &mut dyn FnMut(&str)) -> Result<ApplyOutcome, EngineError> {
        let policy = self.load_policy()?;
        let host =
            self.exec.as_deref().ok_or_else(|| EngineError::Stage("this engine was built without the ability to run an update".into()))?;
        // The policy's upgrade and cache settings are floors for every run, an unattended one included.
        let mut opts = opts.clone();
        opts.full &= !policy.safe_upgrade();
        opts.clean_all_cache &= !policy.autoclean();
        Ok(apply::run_apply(apply::ApplyInput { host, policy: &policy, opts: &opts, ctl }, sink))
    }

    /// The restart-report document and its exit code (0 nothing, 11 restart services, 12 reboot).
    pub fn verdict(&self) -> Result<(Value, i32), EngineError> {
        let policy = self.load_policy()?;
        let advice = collect_advice(self.host.as_ref(), &policy, &[]);
        let doc = verdict::report_json(self.host.as_ref(), &advice);
        Ok((doc, advice.exit_code()))
    }
}

pub fn load_policy(host: &dyn Host, path: &Path) -> Result<Policy, EngineError> {
    let path_text = path.to_string_lossy();
    match host.read_file(&path_text) {
        Ok(text) => Ok(policy::parse_policy(&text, &path_text, &host.hostname())?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Policy::default()),
        Err(e) => Err(EngineError::Policy(format!("cannot read policy file {path_text}: {e}"))),
    }
}

/// `2026-12-02T09:30:00Z`, from a point in time (no time-zone database needed: always UTC).
pub fn utc_timestamp(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn timestamps_are_utc_and_correct_around_leap_days() {
        let at = |s: u64| utc_timestamp(UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(at(1_709_251_199), "2024-02-29T23:59:59Z");
        assert_eq!(at(1_709_251_200), "2024-03-01T00:00:00Z");
        assert_eq!(at(1_796_203_800), "2026-12-02T09:30:00Z");
    }
}
