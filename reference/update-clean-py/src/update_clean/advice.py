# SPDX-License-Identifier: Apache-2.0
"""The restart verdict: does this machine need nothing, a service restart, or a reboot?

update-clean never restarts anything on its own. It reports a verdict, with the reasons and the
exact next command, to whoever ran it: a person reading the screen, or an agent reading the
JSON summary or the final ``update-clean-restart:`` line. Acting on the verdict is a separate,
explicit step (``update-clean --restart``, see restart.py).
"""

from __future__ import annotations

import fnmatch
import socket
from dataclasses import dataclass, field
from typing import List, Optional, Sequence

from update_clean.context import Context
from update_clean.errors import EXIT_OK, EXIT_REBOOT, EXIT_RESTART_SERVICES
from update_clean.health import (
    KernelState,
    dkms_check,
    gpu_findings,
    gpu_state,
    kernel_state,
    needrestart_report,
)
from update_clean.probes import pretty_os_name, reboot_state
from update_clean.ui import Ui

ACTION_NONE = "none"
ACTION_SERVICES = "restart-services"
ACTION_REBOOT = "reboot"

# Restarting these while the system runs drops sessions, the network or the display. A stale one
# is fixed by a reboot, so it turns a "restart services" verdict into "reboot".
UNSAFE_UNITS = (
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
)


def is_unsafe_to_restart(unit: str, extra: Sequence[str] = ()) -> bool:
    return any(fnmatch.fnmatchcase(unit, pattern) for pattern in (*UNSAFE_UNITS, *extra))


@dataclass
class RestartAdvice:
    action: str = ACTION_NONE
    reasons: List[str] = field(default_factory=list)  # why a reboot is needed
    services: List[str] = field(default_factory=list)  # units still running old code
    unsafe_services: List[str] = field(default_factory=list)  # of those: reboot-only
    blockers: List[str] = field(default_factory=list)  # why a reboot is NOT safe right now
    guests: List[str] = field(default_factory=list)  # running guests/containers a reboot stops
    notes: List[str] = field(default_factory=list)  # policy restart-note texts
    packages: List[str] = field(default_factory=list)  # packages that asked for a reboot
    kernel: Optional[KernelState] = None
    services_known: bool = True  # False: needrestart could not be consulted (not root / absent)

    @property
    def restartable_services(self) -> List[str]:
        return [unit for unit in self.services if unit not in self.unsafe_services]

    @property
    def exit_code(self) -> int:
        return {ACTION_REBOOT: EXIT_REBOOT, ACTION_SERVICES: EXIT_RESTART_SERVICES}.get(self.action, EXIT_OK)

    @property
    def headline(self) -> str:
        if self.action == ACTION_REBOOT:
            extra = len(self.reasons) - 1
            return "reboot recommended: %s%s" % (self.reasons[0], " (+%d more)" % extra if extra > 0 else "")
        if self.action == ACTION_SERVICES:
            count = len(self.services)
            return "%d service%s still run%s old code; restart %s" % (
                count, "" if count == 1 else "s", "s" if count == 1 else "", "it" if count == 1 else "them")
        return "no restart needed"

    @property
    def short_headline(self) -> str:
        """Fits beside the badge on one line; the reasons follow in the rows below."""
        if self.action == ACTION_REBOOT:
            return "%d reason%s below" % (len(self.reasons), "" if len(self.reasons) == 1 else "s")
        if self.action == ACTION_SERVICES:
            return "%d service%s to restart" % (len(self.services), "" if len(self.services) == 1 else "s")
        return "nothing to restart"

    @property
    def next_steps(self) -> List[str]:
        if self.action == ACTION_REBOOT:
            return ["sudo update-clean --restart reboot"]
        if self.action == ACTION_SERVICES:
            return ["sudo update-clean --restart services"]
        return []

    def verdict_line(self) -> str:
        """One plain line, never coloured, for a script or agent to find at the end of the output."""
        return "update-clean-restart: action=%s services=%s reasons=%d blockers=%d" % (
            self.action, ",".join(self.services) or "-", len(self.reasons), len(self.blockers))

    def as_dict(self) -> dict:
        return {
            "action": self.action,
            "headline": self.headline,
            "reasons": self.reasons,
            "services": self.services,
            "unsafe_services": self.unsafe_services,
            "services_known": self.services_known,
            "blockers": self.blockers,
            "reboot_safe": not self.blockers,
            "guests_stopped_first": self.guests,
            "notes": self.notes,
            "packages": self.packages,
            "kernel": self.kernel.as_dict() if self.kernel else None,
            "next_steps": self.next_steps,
        }


def running_guests(ctx: Context) -> List[str]:
    """Libvirt guests and Docker containers a reboot would stop. Informational; needs root."""
    guests: List[str] = []
    if not ctx.is_root():
        return guests
    if ctx.which("virsh"):
        result = ctx.runner.capture(["virsh", "-c", "qemu:///system", "list", "--name"])
        if result.returncode == 0:
            guests += ["libvirt:" + line.strip() for line in result.stdout.splitlines() if line.strip()]
    if ctx.which("docker"):
        result = ctx.runner.capture(["docker", "ps", "--format", "{{.Names}}"])
        if result.returncode == 0:
            guests += ["docker:" + line.strip() for line in result.stdout.splitlines() if line.strip()]
    return guests


def collect_advice(ctx: Context, extra_reasons: Sequence[str] = (), check_gpu: bool = True) -> RestartAdvice:
    """Work out the verdict from the machine's current state (read-only)."""
    reasons: List[str] = list(extra_reasons)
    flagged, packages = reboot_state(ctx)
    if flagged:
        reasons.append("a package asked for a reboot" + (" (%s)" % ", ".join(packages) if packages else ""))
    kernel = ctx.kernel or kernel_state(ctx)
    ctx.kernel = kernel
    report = needrestart_report(ctx)
    if kernel.reboot_needed:
        reasons.append("running kernel %s, newest installed %s" % (kernel.running, kernel.newest))
    elif report is not None and report.kernel_pending:
        reasons.append("needrestart reports a pending kernel update")
    if check_gpu:
        count, error = gpu_state(ctx)
        reasons += gpu_findings(None, count, error)[1]

    services = list(report.services) if report is not None else []
    unsafe = [unit for unit in services if is_unsafe_to_restart(unit, ctx.policy.never_restart)]
    for unit in unsafe:
        reasons.append("%s cannot be restarted safely while the system runs" % unit)
    reasons = list(dict.fromkeys(reasons))

    problems, _ = dkms_check(ctx, kernel.newest)
    blockers = [
        "DKMS: %s; a reboot would leave the device without its driver" % problem for problem in problems
    ]

    notes = list(ctx.policy.restart_notes)
    if report is None and ctx.which("needrestart") and not ctx.is_root():
        notes.append("run as root for the list of services that need a restart")

    action = ACTION_REBOOT if reasons else (ACTION_SERVICES if services else ACTION_NONE)
    return RestartAdvice(
        action=action,
        reasons=reasons,
        services=services,
        unsafe_services=unsafe,
        blockers=blockers,
        guests=running_guests(ctx),
        notes=notes,
        packages=packages,
        kernel=kernel,
        services_known=report is not None,
    )


def advice_lines(ui: Ui, advice: RestartAdvice, host: str = "", os_name: str = "") -> List[str]:
    """The full restart report screen."""
    out: List[str] = [""]
    if host:
        out += ui.title_bar("update-clean", "restart report", "%s %s %s" % (host, ui.glyph("mid"), os_name))
        out.append("")
    kinds = {ACTION_REBOOT: ("REBOOT RECOMMENDED", "warn"), ACTION_SERVICES: ("RESTART SERVICES", "warn"),
             ACTION_NONE: ("NO RESTART NEEDED", "ok")}
    label, kind = kinds[advice.action]
    left = "%s  %s" % (ui.badge(label, kind), advice.short_headline)
    out += [ui.pad(left, ui.muted("exit %d" % advice.exit_code)), ""]

    pairs: List[Sequence[str]] = []
    if advice.kernel:
        kernel = "running %s" % advice.kernel.running
        if advice.kernel.reboot_needed:
            kernel += " %s %s installed" % (ui.glyph("mid"), advice.kernel.newest)
        pairs.append(("Kernel", kernel))
    for index, reason in enumerate(advice.reasons):
        pairs.append(("Why" if index == 0 else "", reason))
    if advice.services:
        label_services = ", ".join(
            unit + (" (reboot only)" if unit in advice.unsafe_services else "") for unit in advice.services[:8]
        )
        if len(advice.services) > 8:
            label_services += " +%d more" % (len(advice.services) - 8)
        pairs.append(("Services", label_services))
    elif not advice.services_known:
        pairs.append(("Services", ui.muted("unknown: needrestart needs root")))
    if advice.guests and advice.action == ACTION_REBOOT:
        more = " +%d more" % (len(advice.guests) - 8) if len(advice.guests) > 8 else ""
        pairs.append(("Stops first", ", ".join(advice.guests[:8]) + more))
    for index, blocker in enumerate(advice.blockers):
        pairs.append(("Not safe" if index == 0 else "", blocker, "bad"))
    pairs += [("Note", note) for note in advice.notes]
    if advice.next_steps:
        pairs += [("Next" if i == 0 else "", ui.bold(step)) for i, step in enumerate(advice.next_steps)]
    out += ui.kv(pairs) + [""]
    return out


def report_header_info(ctx: Context) -> tuple:
    return socket.gethostname(), pretty_os_name(ctx)
