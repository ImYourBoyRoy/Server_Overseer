//! Read-only inspections of the host, shared by the plan and the verdict (port of `probes.py`).

use crate::apt::{AptAction, held_packages, parse_simulation, residual_config_packages, split_boot_protected};
use crate::guard::matching_pci_rule;
use crate::host::Host;
use crate::policy::Policy;
use crate::snap::{SnapRefresh, SnapRevision, parse_disabled_revisions, parse_refresh_list};
use crate::{EngineError, PlanOptions, pyutil};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};

pub const OS_RELEASE: &str = "/etc/os-release";
pub const REBOOT_REQUIRED: &str = "/var/run/reboot-required";
pub const REBOOT_PKGS: &str = "/var/run/reboot-required.pkgs";
pub const APT_STAMP: &str = "/var/lib/apt/periodic/update-success-stamp";
pub const APT_LISTS: &str = "/var/lib/apt/lists";

/// The environment apt runs in. Nothing here can open a dialog, and the needrestart apt hook is suspended so a
/// read-only plan can never restart a service.
const APT_ENV: [(&str, &str); 4] =
    [("DEBIAN_FRONTEND", "noninteractive"), ("NEEDRESTART_MODE", "l"), ("NEEDRESTART_SUSPEND", "1"), ("APT_LISTCHANGES_FRONTEND", "none")];

pub fn upgrade_args(opts: &PlanOptions) -> Vec<&'static str> {
    if opts.full { vec!["full-upgrade"] } else { vec!["upgrade", "--with-new-pkgs"] }
}

/// `apt-get --simulate <args>`. A failed simulation is an error: a plan built on it would be a guess.
pub fn simulate(host: &dyn Host, apt_args: &[&str]) -> Result<Vec<AptAction>, EngineError> {
    simulate_text(host, apt_args).map(|(_, actions)| actions)
}

/// [`simulate`], and the raw text apt printed (a run keeps it in its log).
pub fn simulate_text(host: &dyn Host, apt_args: &[&str]) -> Result<(String, Vec<AptAction>), EngineError> {
    let mut args = vec!["apt-get", "--simulate"];
    args.extend_from_slice(apt_args);
    let r = host.run(&args, &APT_ENV);
    if r.code != 0 {
        let detail = if r.stderr.is_empty() { &r.stdout } else { &r.stderr }.trim();
        return Err(EngineError::Stage(format!("apt-get --simulate {} failed:\n{detail}", apt_args.join(" "))));
    }
    let actions = parse_simulation(&r.stdout);
    Ok((r.stdout, actions))
}

/// Installed packages matching a policy `hold` rule that are not yet held.
pub fn missing_holds(host: &dyn Host, policy: &Policy, rows: &[(String, String)]) -> Vec<String> {
    if policy.hold.is_empty() {
        return vec![];
    }
    let already: HashSet<String> = held_packages(host).into_iter().collect();
    missing_holds_given(policy, &already, rows)
}

/// The same, when the caller has already asked which packages are held.
pub fn missing_holds_given(policy: &Policy, already: &HashSet<String>, rows: &[(String, String)]) -> Vec<String> {
    let wanted: BTreeSet<&String> = rows
        .iter()
        .filter(|(status, package)| {
            status.chars().nth(1) == Some('i')
                && policy.is_held(package)
                && !already.contains(package)
                && !already.contains(package.split(':').next().unwrap_or(package))
        })
        .map(|(_, package)| package)
        .collect();
    wanted.into_iter().cloned().collect()
}

/// `(eligible, bootloader-protected, policy-protected)` residual-config packages.
pub fn rc_candidates(policy: &Policy, rows: &[(String, String)]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (eligible, boot) = split_boot_protected(&residual_config_packages(rows));
    let (protected, eligible): (Vec<String>, Vec<String>) = eligible.into_iter().partition(|p| policy.is_protected(p));
    (eligible, boot, protected)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapState {
    pub available: bool,
    /// snapd itself is unusable: nothing else was inspected.
    pub error: Option<String>,
    /// The store check failed (often: offline); prune still works.
    pub refresh_error: Option<String>,
    pub refresh: Vec<SnapRefresh>,
    pub refresh_skipped: Vec<SnapRefresh>,
    pub prune: Vec<SnapRevision>,
    pub prune_skipped: Vec<SnapRevision>,
}

impl SnapState {
    pub fn to_json(&self) -> Value {
        let list = |v: Vec<Value>| Value::Array(v);
        json!({
            "available": self.available,
            "error": self.error,
            "refresh_error": self.refresh_error,
            "refresh": list(self.refresh.iter().map(SnapRefresh::to_json).collect()),
            "refresh_skipped": list(self.refresh_skipped.iter().map(SnapRefresh::to_json).collect()),
            "prune": list(self.prune.iter().map(SnapRevision::to_json).collect()),
            "prune_skipped": list(self.prune_skipped.iter().map(SnapRevision::to_json).collect()),
        })
    }
}

pub fn snap_state(host: &dyn Host, policy: &Policy, want_refresh: bool, want_prune: bool) -> SnapState {
    let mut state = SnapState::default();
    if !host.has_tool("snap") {
        return state;
    }
    state.available = true;
    if host.run(&["snap", "list"], &[]).code != 0 {
        state.error = Some("the snap command is installed, but snapd did not answer".into());
        return state;
    }
    if want_refresh {
        let r = host.run(&["snap", "refresh", "--list"], &[]);
        if r.code != 0 {
            state.refresh_error = Some(format!("could not check for Snap refreshes: {}", r.stderr.trim()));
        } else {
            for item in parse_refresh_list(&r.stdout) {
                if policy.is_snap_skipped(&item.name) { state.refresh_skipped.push(item) } else { state.refresh.push(item) }
            }
        }
    }
    if want_prune {
        let r = host.run(&["snap", "list", "--all"], &[]);
        if r.code != 0 {
            state.error = Some(format!("could not list Snap revisions: {}", r.stderr.trim()));
            return state;
        }
        for rev in parse_disabled_revisions(&r.stdout) {
            if policy.is_snap_skipped(&rev.name) { state.prune_skipped.push(rev) } else { state.prune.push(rev) }
        }
    }
    state
}

pub fn pretty_os_name(host: &dyn Host) -> String {
    if let Ok(text) = host.read_file(OS_RELEASE) {
        for line in pyutil::splitlines(&text) {
            if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
                return rest.trim().trim_matches('"').to_string();
            }
        }
    }
    "unknown OS".into()
}

/// What `lspci` and `nvidia-smi` say about the hardware, for the `block-unattended-full-if-pci` rule.
pub fn hardware_text(host: &dyn Host) -> String {
    let mut parts = Vec::new();
    for args in [&["lspci", "-nn"][..], &["nvidia-smi", "--query-gpu=name", "--format=csv,noheader"][..]] {
        let r = host.run(args, &[]);
        if r.code == 0 {
            parts.push(r.stdout);
        }
    }
    parts.join("\n")
}

/// The policy rule that forbids an unattended full-upgrade here, if any.
pub fn unattended_full_block(host: &dyn Host, policy: &Policy) -> Option<String> {
    if policy.block_unattended_full_pci.is_empty() {
        return None;
    }
    matching_pci_rule(policy, &hardware_text(host))
}

/// `(a package asked for a reboot, the packages that did)`. The host's own file repeats a package once per
/// trigger; each is shown once, in order.
pub fn reboot_state(host: &dyn Host) -> (bool, Vec<String>) {
    let required = host.exists(REBOOT_REQUIRED);
    let mut packages: Vec<String> = Vec::new();
    if required && let Ok(text) = host.read_file(REBOOT_PKGS) {
        for p in text.split_whitespace() {
            if !packages.iter().any(|q| q == p) {
                packages.push(p.to_string());
            }
        }
    }
    (required, packages)
}

/// Hours since the package indexes were refreshed, to one decimal; `None` when neither marker exists.
pub fn index_age_hours(host: &dyn Host) -> Option<f64> {
    let now = host.now();
    for path in [APT_STAMP, APT_LISTS] {
        if let Ok(mtime) = host.modified(path) {
            let secs = match now.duration_since(mtime) {
                Ok(d) => d.as_secs_f64(),
                Err(e) => -e.duration().as_secs_f64(),
            };
            return Some(pyutil::round1(secs / 3600.0));
        }
    }
    None
}
