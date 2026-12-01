# SPDX-License-Identifier: Apache-2.0
"""The read-only plan: everything a run would do, computed without changing anything."""

from __future__ import annotations

import socket
from dataclasses import dataclass, field
from datetime import datetime, timezone
from typing import List, Optional

from update_clean import __version__
from update_clean.apt import AptAction, changes_system
from update_clean.context import Context
from update_clean.errors import EXIT_OK, EXIT_PENDING, EXIT_POLICY
from update_clean.guards import Violation, check_plan
from update_clean.health import (
    FirmwareState,
    KernelState,
    dkms_check,
    firmware_state,
    kernel_state,
    needrestart_report,
    service_states,
)
from update_clean.policy import STAGES
from update_clean.render import BLOCKING_STAGES
from update_clean.probes import (
    SnapState,
    index_age_hours,
    missing_holds,
    pretty_os_name,
    rc_candidates,
    reboot_state,
    simulate,
    snap_state,
    unattended_full_block,
    upgrade_args,
)



@dataclass
class PlanReport:
    version: str
    host: str
    generated: str
    policy_source: Optional[str]
    policy_rules: List[str]
    skipped_stages: List[str]
    full_upgrade: bool
    index_age_hours: Optional[float]
    os_name: str = "unknown OS"
    indexes_refreshed: bool = False
    holds_missing: List[str] = field(default_factory=list)
    fix_broken: List[AptAction] = field(default_factory=list)
    upgrade: List[AptAction] = field(default_factory=list)
    autoremove: List[AptAction] = field(default_factory=list)
    rc_eligible: List[str] = field(default_factory=list)
    rc_protected: List[str] = field(default_factory=list)
    snap: SnapState = field(default_factory=SnapState)
    violations: List[Violation] = field(default_factory=list)
    unattended_full_blocked_by: Optional[str] = None
    reboot_required: bool = False
    reboot_packages: List[str] = field(default_factory=list)
    notes: List[str] = field(default_factory=list)
    kernel: Optional[KernelState] = None
    dkms_problems: List[str] = field(default_factory=list)
    services_down: List[str] = field(default_factory=list)  # require-service units not running now
    restart_services: Optional[List[str]] = None  # None: needrestart missing or not root
    firmware: FirmwareState = field(default_factory=FirmwareState)
    firmware_mode: str = "report"

    @property
    def blocking_violations(self) -> List[Violation]:
        return [v for v in self.violations if v.stage in BLOCKING_STAGES]

    @property
    def pending(self) -> bool:
        return bool(
            self.holds_missing
            or changes_system(self.fix_broken)
            or changes_system(self.upgrade)
            or changes_system(self.autoremove)
            or self.rc_eligible
            or self.snap.refresh
            or self.snap.prune
            or (self.firmware_mode == "auto" and self.firmware.updates)
        )

    @property
    def exit_code(self) -> int:
        if self.blocking_violations:
            return EXIT_POLICY
        return EXIT_PENDING if self.pending else EXIT_OK

    def as_dict(self) -> dict:
        return {
            "schema_version": 1,
            "tool": "update-clean",
            "version": self.version,
            "host": self.host,
            "os": self.os_name,
            "generated": self.generated,
            "mode": "plan",
            "pending": self.pending,
            "exit_code": self.exit_code,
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
                "fix_broken": [a.as_dict() for a in self.fix_broken],
                "upgrade": [a.as_dict() for a in self.upgrade],
                "autoremove": [a.as_dict() for a in self.autoremove],
                "rc_purge": {"eligible": self.rc_eligible, "protected": self.rc_protected},
            },
            "snap": {
                "available": self.snap.available,
                "error": self.snap.error,
                "refresh_error": self.snap.refresh_error,
                "refresh": [s.as_dict() for s in self.snap.refresh],
                "refresh_skipped": [s.as_dict() for s in self.snap.refresh_skipped],
                "prune": [s.as_dict() for s in self.snap.prune],
                "prune_skipped": [s.as_dict() for s in self.snap.prune_skipped],
            },
            "violations": [v.as_dict() for v in self.violations],
            "system": {
                "kernel": self.kernel.as_dict() if self.kernel else None,
                "dkms_problems": self.dkms_problems,
                "required_services_down": self.services_down,
                "restart_services": self.restart_services,
                "firmware": {
                    "mode": self.firmware_mode,
                    "available": self.firmware.available,
                    "error": self.firmware.error,
                    "updates": [u.as_dict() for u in self.firmware.updates],
                },
            },
            "reboot": {"required": self.reboot_required, "packages": self.reboot_packages},
            "notes": self.notes,
        }


def build_plan(ctx: Context) -> PlanReport:
    """Everything a run would do, computed without changing the system."""
    policy = ctx.policy
    report = PlanReport(
        version=__version__,
        host=socket.gethostname(),
        generated=datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        policy_source=policy.source,
        policy_rules=policy.summary(),
        skipped_stages=sorted(s for s in STAGES if ctx.skipped(s)),
        full_upgrade=ctx.options.full,
        index_age_hours=index_age_hours(ctx),
        os_name=pretty_os_name(ctx),
    )
    if report.index_age_hours is not None and report.index_age_hours > 48:
        report.notes.append(
            "package indexes are %.0f hours old; this plan reflects cached state" % report.index_age_hours
        )
    if report.index_age_hours is None:
        report.notes.append("could not determine package index age")

    report.holds_missing = missing_holds(ctx)

    _, report.fix_broken = simulate(ctx, "--fix-broken", "install")
    report.violations += check_plan(policy, "fix-broken", report.fix_broken, ctx.runner)

    if not ctx.skipped("upgrade"):
        _, report.upgrade = simulate(ctx, *upgrade_args(ctx))
        report.violations += check_plan(policy, "upgrade", report.upgrade, ctx.runner)

    if not ctx.skipped("autoremove"):
        _, report.autoremove = simulate(ctx, "autoremove", "--purge")
        report.violations += check_plan(policy, "autoremove", report.autoremove, ctx.runner)
        if any(v.stage == "autoremove" for v in report.violations):
            report.notes.append("autoremove would be skipped: its plan removes a protected package")

    if not ctx.skipped("rc-purge"):
        eligible, boot, policy_protected = rc_candidates(ctx)
        report.rc_eligible, report.rc_protected = eligible, boot + policy_protected

    report.snap = snap_state(
        ctx, want_refresh=not ctx.skipped("snap-refresh"), want_prune=not ctx.skipped("snap-prune")
    )

    report.kernel = kernel_state(ctx)
    report.dkms_problems, _ = dkms_check(ctx, report.kernel.newest)
    report.firmware_mode = ctx.policy.firmware_mode
    if report.firmware_mode != "off" and not ctx.skipped("firmware"):
        report.firmware = firmware_state(ctx)
    restart = needrestart_report(ctx)
    report.restart_services = restart.services if restart is not None else None
    states = service_states(ctx, ctx.policy.require_services)
    report.services_down = [unit for unit, state in states.items() if state != "active"]

    report.unattended_full_blocked_by = unattended_full_block(ctx)
    report.reboot_required, report.reboot_packages = reboot_state(ctx)
    return report
