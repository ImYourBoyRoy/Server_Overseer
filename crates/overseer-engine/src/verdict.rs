//! The restart verdict: does this machine need nothing, a service restart, or a reboot? (port of `advice.py`)
//!
//! The engine never restarts anything here. It reports a verdict with the reasons and the next step; acting on
//! it is a separate, explicit operation.

use crate::fnmatch::fnmatchcase;
use crate::health::{KernelState, dkms_check, gpu_findings, gpu_state, kernel_state, needrestart_report};
use crate::policy::Policy;
use crate::probe::reboot_state;
use crate::{ENGINE_VERSION, EXIT_OK, EXIT_REBOOT, EXIT_RESTART_SERVICES, Host, utc_timestamp};
use serde_json::{Value, json};

pub const ACTION_NONE: &str = "none";
pub const ACTION_SERVICES: &str = "restart-services";
pub const ACTION_REBOOT: &str = "reboot";

/// Restarting these while the system runs drops sessions, the network or the display. A stale one is fixed by a
/// reboot, so it turns a "restart services" verdict into "reboot".
pub const UNSAFE_UNITS: [&str; 13] = [
    "dbus.service",
    "dbus-broker.service",
    "systemd-*.service",
    "user@*.service",
    "user-runtime-dir@*.service",
    "getty@*.service",
    "serial-getty@*.service",
    "NetworkManager.service",
    "networking.service",
    "display-manager.service",
    "gdm*.service",
    "lightdm*.service",
    "sddm*.service",
];

pub fn is_unsafe_to_restart(unit: &str, extra: &[String]) -> bool {
    UNSAFE_UNITS.iter().any(|p| fnmatchcase(unit, p)) || extra.iter().any(|p| fnmatchcase(unit, p))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartAdvice {
    pub action: &'static str,
    /// Why a reboot is needed.
    pub reasons: Vec<String>,
    /// Units still running old code.
    pub services: Vec<String>,
    /// Of those: reboot-only.
    pub unsafe_services: Vec<String>,
    /// Why a reboot is NOT safe right now.
    pub blockers: Vec<String>,
    /// Running guests and containers a reboot stops.
    pub guests: Vec<String>,
    /// Policy `restart-note` texts.
    pub notes: Vec<String>,
    /// Packages that asked for a reboot.
    pub packages: Vec<String>,
    pub kernel: KernelState,
    /// False: needrestart could not be consulted (not root, or absent).
    pub services_known: bool,
}

impl RestartAdvice {
    pub fn restartable_services(&self) -> Vec<&String> {
        self.services.iter().filter(|u| !self.unsafe_services.contains(u)).collect()
    }

    pub fn exit_code(&self) -> i32 {
        match self.action {
            ACTION_REBOOT => EXIT_REBOOT,
            ACTION_SERVICES => EXIT_RESTART_SERVICES,
            _ => EXIT_OK,
        }
    }

    pub fn headline(&self) -> String {
        match self.action {
            ACTION_REBOOT => {
                let extra = self.reasons.len() - 1;
                format!("reboot recommended: {}{}", self.reasons[0], if extra > 0 { format!(" (+{extra} more)") } else { String::new() })
            }
            ACTION_SERVICES => {
                let n = self.services.len();
                format!(
                    "{n} service{} still run{} old code; restart {}",
                    if n == 1 { "" } else { "s" },
                    if n == 1 { "s" } else { "" },
                    if n == 1 { "it" } else { "them" }
                )
            }
            _ => "no restart needed".into(),
        }
    }

    pub fn next_steps(&self) -> Vec<&'static str> {
        match self.action {
            ACTION_REBOOT => vec!["overseer reboot --verdict-id ID (the id comes from `overseer verdict`)"],
            ACTION_SERVICES => vec!["overseer restart"],
            _ => vec![],
        }
    }

    /// One plain line for a script to find, in the reference's format.
    pub fn verdict_line(&self) -> String {
        format!(
            "update-clean-restart: action={} services={} reasons={} blockers={}",
            self.action,
            if self.services.is_empty() { "-".to_string() } else { self.services.join(",") },
            self.reasons.len(),
            self.blockers.len()
        )
    }

    pub fn to_json(&self) -> Value {
        json!({
            "action": self.action,
            "headline": self.headline(),
            "reasons": self.reasons,
            "services": self.services,
            "unsafe_services": self.unsafe_services,
            "services_known": self.services_known,
            "blockers": self.blockers,
            "reboot_safe": self.blockers.is_empty(),
            "guests_stopped_first": self.guests,
            "notes": self.notes,
            "packages": self.packages,
            "kernel": self.kernel.to_json(),
            "next_steps": self.next_steps(),
        })
    }
}

/// Libvirt guests and Docker containers a reboot would stop. Informational; needs root.
pub fn running_guests(host: &dyn Host) -> Vec<String> {
    let mut guests = Vec::new();
    if !host.is_root() {
        return guests;
    }
    let names = |text: &str| -> Vec<String> {
        crate::pyutil::splitlines(text).into_iter().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
    };
    if host.has_tool("virsh") {
        let r = host.run(&["virsh", "-c", "qemu:///system", "list", "--name"], &[]);
        if r.code == 0 {
            guests.extend(names(&r.stdout).into_iter().map(|n| format!("libvirt:{n}")));
        }
    }
    if host.has_tool("docker") {
        let r = host.run(&["docker", "ps", "--format", "{{.Names}}"], &[]);
        if r.code == 0 {
            guests.extend(names(&r.stdout).into_iter().map(|n| format!("docker:{n}")));
        }
    }
    guests
}

/// Work out the verdict from the machine's current state (read-only).
pub fn collect_advice(host: &dyn Host, policy: &Policy, extra_reasons: &[String]) -> RestartAdvice {
    collect_advice_with(host, policy, extra_reasons, true, None)
}

/// [`collect_advice`] for the end of a run: `kernel` is the state the run already read (it is not read again), and
/// `check_gpu` is false because the run checked the GPUs itself.
pub fn collect_advice_with(
    host: &dyn Host,
    policy: &Policy,
    extra_reasons: &[String],
    check_gpu: bool,
    kernel: Option<KernelState>,
) -> RestartAdvice {
    let mut reasons: Vec<String> = extra_reasons.to_vec();
    let (flagged, packages) = reboot_state(host);
    if flagged {
        reasons.push(format!(
            "a package asked for a reboot{}",
            if packages.is_empty() { String::new() } else { format!(" ({})", packages.join(", ")) }
        ));
    }
    let kernel = kernel.unwrap_or_else(|| kernel_state(host));
    let report = needrestart_report(host);
    if kernel.reboot_needed() {
        reasons.push(format!("running kernel {}, newest installed {}", kernel.running, kernel.newest.as_deref().unwrap_or("")));
    } else if report.as_ref().is_some_and(|r| r.kernel_pending()) {
        reasons.push("needrestart reports a pending kernel update".into());
    }
    if check_gpu {
        let (count, error) = gpu_state(host);
        reasons.extend(gpu_findings(None, count, &error).1);
    }

    let services: Vec<String> = report.as_ref().map(|r| r.services.clone()).unwrap_or_default();
    let unsafe_services: Vec<String> = services.iter().filter(|u| is_unsafe_to_restart(u, &policy.never_restart)).cloned().collect();
    for unit in &unsafe_services {
        reasons.push(format!("{unit} cannot be restarted safely while the system runs"));
    }
    let mut seen = std::collections::HashSet::new();
    reasons.retain(|r| seen.insert(r.clone()));

    let (problems, _) = dkms_check(host, kernel.newest.as_deref());
    let mut blockers: Vec<String> =
        problems.into_iter().map(|p| format!("DKMS: {p}; a reboot would leave the device without its driver")).collect();
    blockers.extend(thermal_blocker(host));

    let mut notes = policy.restart_notes.clone();
    if report.is_none() && host.has_tool("needrestart") && !host.is_root() {
        notes.push("run as root for the list of services that need a restart".into());
    }

    let action = if !reasons.is_empty() {
        ACTION_REBOOT
    } else if !services.is_empty() {
        ACTION_SERVICES
    } else {
        ACTION_NONE
    };
    RestartAdvice {
        action,
        reasons,
        services,
        unsafe_services,
        blockers,
        guests: running_guests(host),
        notes,
        packages,
        kernel,
        services_known: report.is_some(),
    }
}

/// A reboot is refused while the host's fan controller reports a fresh critical (thermal alarm) state. The controller's
/// status file is read, nothing else: a host without a controller, or with one that is stopped or stale, adds no blocker
/// here (the app warns about those, since refusing every reboot because a monitor is down would be wrong). This is a
/// deliberate addition to the reference, which knows nothing about fans.
pub fn thermal_blocker(host: &dyn Host) -> Option<String> {
    let text = host.read_file(overseer_proto::thermal::STATUS_PATH).ok()?;
    let now = host.now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_secs()).ok())?;
    overseer_proto::thermal::reading_from_status(&text, now).reboot_blocker()
}

/// The document `update-clean --restart-report --json` prints.
pub fn report_json(host: &dyn Host, advice: &RestartAdvice) -> Value {
    json!({
        "schema_version": 1,
        "tool": "overseer-engine",
        "version": ENGINE_VERSION,
        "host": host.hostname(),
        "mode": "restart-report",
        "generated": utc_timestamp(host.now()),
        "exit_code": advice.exit_code(),
        "restart": advice.to_json(),
    })
}
