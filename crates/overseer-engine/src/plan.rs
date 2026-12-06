//! The read-only plan: everything a run would do, computed without changing anything (port of `plan.py`).

use crate::apt::{AptAction, changes_system};
use crate::guard::{Violation, check_plan};
use crate::health::{FirmwareState, KernelState, dkms_check, firmware_state, kernel_state, needrestart_report, service_states};
use crate::policy::{Policy, STAGES};
use crate::probe::{self, SnapState};
use crate::{ENGINE_VERSION, EXIT_OK, EXIT_PENDING, EXIT_POLICY, EngineError, Host, PlanOptions, apt, utc_timestamp};
use serde_json::{Value, json};

/// A violation in one of these stages stops the whole run.
pub const BLOCKING_STAGES: [&str; 2] = ["fix-broken", "upgrade"];

#[derive(Debug, Clone)]
pub struct PlanReport {
    pub host: String,
    pub generated: String,
    pub policy_source: Option<String>,
    pub policy_rules: Vec<String>,
    pub skipped_stages: Vec<String>,
    pub full_upgrade: bool,
    pub index_age_hours: Option<f64>,
    pub os_name: String,
    pub holds_missing: Vec<String>,
    pub fix_broken: Vec<AptAction>,
    pub upgrade: Vec<AptAction>,
    pub autoremove: Vec<AptAction>,
    pub rc_eligible: Vec<String>,
    pub rc_protected: Vec<String>,
    pub snap: SnapState,
    pub violations: Vec<Violation>,
    pub unattended_full_blocked_by: Option<String>,
    pub reboot_required: bool,
    pub reboot_packages: Vec<String>,
    pub notes: Vec<String>,
    pub kernel: Option<KernelState>,
    pub dkms_problems: Vec<String>,
    /// require-service units not running now.
    pub services_down: Vec<String>,
    /// `None`: needrestart missing or not root.
    pub restart_services: Option<Vec<String>>,
    pub firmware: FirmwareState,
    pub firmware_mode: String,
}

impl PlanReport {
    pub fn blocking_violations(&self) -> Vec<&Violation> {
        self.violations.iter().filter(|v| BLOCKING_STAGES.contains(&v.stage.as_str())).collect()
    }

    pub fn pending(&self) -> bool {
        !self.holds_missing.is_empty()
            || changes_system(&self.fix_broken)
            || changes_system(&self.upgrade)
            || changes_system(&self.autoremove)
            || !self.rc_eligible.is_empty()
            || !self.snap.refresh.is_empty()
            || !self.snap.prune.is_empty()
            || (self.firmware_mode == "auto" && !self.firmware.updates.is_empty())
    }

    pub fn exit_code(&self) -> i32 {
        if !self.blocking_violations().is_empty() {
            EXIT_POLICY
        } else if self.pending() {
            EXIT_PENDING
        } else {
            EXIT_OK
        }
    }

    pub fn to_json(&self) -> Value {
        let actions = |l: &[AptAction]| Value::Array(l.iter().map(AptAction::to_json).collect());
        json!({
            "schema_version": 1,
            "tool": "overseer-engine",
            "version": ENGINE_VERSION,
            "host": self.host,
            "os": self.os_name,
            "generated": self.generated,
            "mode": "plan",
            "pending": self.pending(),
            "exit_code": self.exit_code(),
            "policy": {
                "source": self.policy_source,
                "rules": self.policy_rules,
                "skipped_stages": self.skipped_stages,
                "unattended_full_blocked_by": self.unattended_full_blocked_by,
            },
            "apt": {
                "full_upgrade": self.full_upgrade,
                "index_age_hours": self.index_age_hours,
                "holds_missing": self.holds_missing,
                "fix_broken": actions(&self.fix_broken),
                "upgrade": actions(&self.upgrade),
                "autoremove": actions(&self.autoremove),
                "rc_purge": {"eligible": self.rc_eligible, "protected": self.rc_protected},
            },
            "snap": self.snap.to_json(),
            "violations": self.violations.iter().map(Violation::to_json).collect::<Vec<_>>(),
            "system": {
                "kernel": self.kernel.as_ref().map(KernelState::to_json),
                "dkms_problems": self.dkms_problems,
                "required_services_down": self.services_down,
                "restart_services": self.restart_services,
                "firmware": {
                    "mode": self.firmware_mode,
                    "available": self.firmware.available,
                    "error": self.firmware.error,
                    "updates": self.firmware.updates.iter().map(|u| u.to_json()).collect::<Vec<_>>(),
                },
            },
            "reboot": {"required": self.reboot_required, "packages": self.reboot_packages},
            "notes": self.notes,
        })
    }
}

/// Everything a run would do, computed without changing the system.
pub fn build_plan(host: &dyn Host, policy: &Policy, opts: &PlanOptions) -> Result<PlanReport, EngineError> {
    let skipped = |stage: &str| opts.skip.iter().any(|s| s == stage) || policy.skip_stages.contains(stage);
    let mut skipped_stages: Vec<String> = STAGES.iter().filter(|s| skipped(s)).map(|s| s.to_string()).collect();
    skipped_stages.sort();

    let mut report = PlanReport {
        host: host.hostname(),
        generated: utc_timestamp(host.now()),
        policy_source: policy.source.clone(),
        policy_rules: policy.summary(),
        skipped_stages,
        full_upgrade: opts.full,
        index_age_hours: probe::index_age_hours(host),
        os_name: probe::pretty_os_name(host),
        holds_missing: vec![],
        fix_broken: vec![],
        upgrade: vec![],
        autoremove: vec![],
        rc_eligible: vec![],
        rc_protected: vec![],
        snap: SnapState::default(),
        violations: vec![],
        unattended_full_blocked_by: None,
        reboot_required: false,
        reboot_packages: vec![],
        notes: vec![],
        kernel: None,
        dkms_problems: vec![],
        services_down: vec![],
        restart_services: None,
        firmware: FirmwareState::default(),
        firmware_mode: policy.firmware_mode().to_string(),
    };
    match report.index_age_hours {
        Some(age) if age > 48.0 => report.notes.push(format!("package indexes are {age:.0} hours old; this plan reflects cached state")),
        Some(_) => {}
        None => report.notes.push("could not determine package index age".into()),
    }

    // One read of the package database serves both the hold check and the residual-config list.
    let rows = if !policy.hold.is_empty() || !skipped("rc-purge") { apt::installed_packages(host) } else { vec![] };
    report.holds_missing = probe::missing_holds(host, policy, &rows);

    report.fix_broken = probe::simulate(host, &["--fix-broken", "install"])?;
    report.violations.extend(check_plan(policy, "fix-broken", &report.fix_broken, host));

    if !skipped("upgrade") {
        report.upgrade = probe::simulate(host, &probe::upgrade_args(opts))?;
        report.violations.extend(check_plan(policy, "upgrade", &report.upgrade, host));
    }

    if !skipped("autoremove") {
        report.autoremove = probe::simulate(host, &["autoremove", "--purge"])?;
        report.violations.extend(check_plan(policy, "autoremove", &report.autoremove, host));
        if report.violations.iter().any(|v| v.stage == "autoremove") {
            report.notes.push("autoremove would be skipped: its plan removes a protected package".into());
        }
    }

    if !skipped("rc-purge") {
        let (eligible, boot, policy_protected) = probe::rc_candidates(policy, &rows);
        report.rc_eligible = eligible;
        report.rc_protected = boot.into_iter().chain(policy_protected).collect();
    }

    report.snap = probe::snap_state(host, policy, !skipped("snap-refresh"), !skipped("snap-prune"));

    let kernel = kernel_state(host);
    report.dkms_problems = dkms_check(host, kernel.newest.as_deref()).0;
    report.kernel = Some(kernel);
    if report.firmware_mode != "off" && !skipped("firmware") {
        report.firmware = firmware_state(host);
    }
    report.restart_services = needrestart_report(host).map(|r| r.services);
    report.services_down =
        service_states(host, &policy.require_services).into_iter().filter(|(_, s)| s != "active").map(|(u, _)| u).collect();

    report.unattended_full_blocked_by = probe::unattended_full_block(host, policy);
    (report.reboot_required, report.reboot_packages) = probe::reboot_state(host);
    Ok(report)
}
