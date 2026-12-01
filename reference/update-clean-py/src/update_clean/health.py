# SPDX-License-Identifier: Apache-2.0
"""Is the system healthy after an upgrade? Kernel, DKMS modules, services, GPUs, firmware.

Unattended upgrades are only trustworthy if something checks the result. Everything here is a
read-only probe (``capture`` only) with a parser that is tested against sample output.
"""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from typing import Dict, List, Optional, Sequence, Tuple

from update_clean.context import Context

SERVICE_SETTLE_SECONDS = 30  # a restarted service may need a moment before it reports active
SERVICE_POLL_SECONDS = 2

# --------------------------------------------------------------------------------- kernel

KERNEL_QUERY = ["dpkg-query", "-W", r"-f=${Package}\t${db:Status-Abbrev}\n", "linux-image-[0-9]*"]
_KERNEL_PKG = re.compile(r"^linux-image-(?:unsigned-)?(\d[\w.+~-]*)$")
_KERNEL_VERSION = re.compile(r"^(\d+)\.(\d+)(?:\.(\d+))?-(\d+)")
_KERNEL_FLAVOUR = re.compile(r"^[\d.]+-\d+-(.+)$")


def kernel_key(release: str) -> Tuple[int, ...]:
    """Sortable form of ``7.0.0-44-generic``; unparsable releases sort first."""
    match = _KERNEL_VERSION.match(release)
    if not match:
        return (0,)
    return tuple(int(part or 0) for part in match.groups())


@dataclass
class KernelState:
    running: str
    newest: Optional[str]  # newest installed kernel image of the running flavour
    installed: List[str] = field(default_factory=list)

    @property
    def reboot_needed(self) -> bool:
        return bool(self.newest) and kernel_key(self.newest or "") > kernel_key(self.running)

    def as_dict(self) -> dict:
        return {"running": self.running, "newest_installed": self.newest, "reboot_needed": self.reboot_needed}


def parse_installed_kernels(text: str) -> List[str]:
    versions = []
    for line in text.splitlines():
        package, _, status = line.partition("\t")
        match = _KERNEL_PKG.match(package.strip())
        if match and status.strip() == "ii":
            versions.append(match.group(1))
    return versions


def newest_kernel(installed: Sequence[str], running: str) -> Optional[str]:
    """The newest installed kernel, preferring the running kernel's flavour (generic, lowlatency...)."""
    flavour = _KERNEL_FLAVOUR.match(running)
    pool = [k for k in installed if flavour and k.endswith("-" + flavour.group(1))] or list(installed)
    return max(pool, key=kernel_key) if pool else None


def kernel_state(ctx: Context) -> KernelState:
    installed = parse_installed_kernels(ctx.runner.capture(KERNEL_QUERY).stdout)
    running = ctx.running_kernel()
    return KernelState(running, newest_kernel(installed, running), installed)


# ----------------------------------------------------------------------------------- DKMS

_DKMS_LINE = re.compile(
    r"^(?P<module>[^/,\s]+)[/,]\s*(?P<version>[^,\s]+),\s*(?P<kernel>[^,\s:]+)"
    r"(?:,\s*(?P<arch>[^:\s]+))?:\s*(?P<state>.*)$"
)


@dataclass(frozen=True)
class DkmsEntry:
    module: str
    version: str
    kernel: str
    state: str  # e.g. "installed", "built", "added", "installed (WARNING! ...)"

    @property
    def installed(self) -> bool:
        return self.state.startswith("installed")


def parse_dkms_status(text: str) -> List[DkmsEntry]:
    """``dkms status`` lines in both the old ("nvidia, 535.1, 6.8-generic, x86_64: installed")
    and the new ("nvidia/535.1, 6.8-generic, x86_64: installed") layout."""
    entries = []
    for line in text.splitlines():
        match = _DKMS_LINE.match(line.strip())
        if match:
            entries.append(DkmsEntry(match["module"], match["version"], match["kernel"], match["state"].strip()))
    return entries


def dkms_problems(entries: Sequence[DkmsEntry], kernel: str) -> Tuple[List[str], List[str]]:
    """(problems, modules checked). A module that is installed for any kernel must also be
    installed for ``kernel``, or the device it drives disappears at the next reboot."""
    modules = sorted({e.module for e in entries if e.installed})
    problems = []
    for module in modules:
        mine = [e for e in entries if e.module == module and e.kernel == kernel]
        if any(e.installed for e in mine):
            continue
        detail = mine[0].state if mine else "not built"
        problems.append("%s is not installed for kernel %s (%s)" % (module, kernel, detail))
    return problems, modules


def dkms_check(ctx: Context, kernel: Optional[str]) -> Tuple[List[str], List[str]]:
    if not kernel or not ctx.which("dkms"):
        return [], []
    result = ctx.runner.capture(["dkms", "status"])
    if result.returncode != 0:
        return [], []
    return dkms_problems(parse_dkms_status(result.stdout), kernel)


# -------------------------------------------------------------------------------- services


def service_states(ctx: Context, units: Sequence[str]) -> Dict[str, str]:
    """``systemctl is-active`` for each unit (it prints one state per line, in order)."""
    if not units:
        return {}
    result = ctx.runner.capture(["systemctl", "is-active", *units])
    states = dict(zip(units, result.stdout.split()))
    return {unit: states.get(unit, "unknown") for unit in units}


def services_that_regressed(ctx: Context) -> List[str]:
    """Units that were active before the run and are not now (after a settling period)."""
    wanted = [unit for unit, state in ctx.services_before.items() if state == "active"]
    waited = 0
    while True:
        now = service_states(ctx, wanted)
        broken = [unit for unit in wanted if now[unit] != "active"]
        if not broken or waited >= SERVICE_SETTLE_SECONDS:
            return ["%s was running before the upgrade and is now %s" % (unit, now[unit]) for unit in broken]
        ctx.sleep(SERVICE_POLL_SECONDS)
        waited += SERVICE_POLL_SECONDS


# ------------------------------------------------------------------------------------ GPUs

_MISMATCH = "version mismatch"  # nvidia-smi: "Failed to initialize NVML: Driver/library version mismatch"


def gpu_state(ctx: Context) -> Tuple[Optional[int], str]:
    """(GPU count, "") when ``nvidia-smi -L`` works, else (None, its error text)."""
    if not ctx.which("nvidia-smi"):
        return None, ""
    result = ctx.runner.capture(["nvidia-smi", "-L"])
    if result.returncode == 0:
        return sum(1 for line in result.stdout.splitlines() if line.startswith("GPU ")), ""
    return None, (result.stdout + result.stderr).strip()


def gpu_findings(before: Optional[int], after: Optional[int], error: str) -> Tuple[List[str], List[str]]:
    """(problems, reboot reasons). A driver userspace newer than the loaded kernel module is not a
    failure: it is the normal state after a driver upgrade, and a reboot fixes it."""
    if after is not None:
        if before is not None and after < before:
            return ["GPU count dropped from %d to %d after the upgrade" % (before, after)], []
        return [], []
    if not error:
        return [], []  # no nvidia-smi on this host
    if _MISMATCH in error.lower():
        return [], ["NVIDIA driver libraries are newer than the loaded kernel module"]
    if before is not None:
        return ["nvidia-smi worked before the upgrade and fails now: %s" % error.splitlines()[0]], []
    return [], []


# ------------------------------------------------------------------------------ needrestart


@dataclass
class RestartReport:
    kernel_status: int = 0  # 0 unknown, 1 current, 2 ABI-compatible upgrade pending, 3 upgrade pending
    kernel_current: str = ""
    kernel_expected: str = ""
    services: List[str] = field(default_factory=list)

    @property
    def kernel_pending(self) -> bool:
        return self.kernel_status in (2, 3)


def parse_needrestart_batch(text: str) -> RestartReport:
    report = RestartReport()
    for line in text.splitlines():
        key, _, value = line.partition(":")
        value = value.strip()
        if key == "NEEDRESTART-KSTA" and value.isdigit():
            report.kernel_status = int(value)
        elif key == "NEEDRESTART-KCUR":
            report.kernel_current = value
        elif key == "NEEDRESTART-KEXP":
            report.kernel_expected = value
        elif key == "NEEDRESTART-SVC" and value:
            report.services.append(value)
    return report


def needrestart_report(ctx: Context) -> Optional[RestartReport]:
    """What still runs old code. ``-r l`` lists and never restarts; needs root."""
    if not ctx.which("needrestart") or not ctx.is_root():
        return None
    result = ctx.runner.capture(["needrestart", "-b", "-r", "l"])
    return parse_needrestart_batch(result.stdout) if result.returncode == 0 else None


# ------------------------------------------------------------------------------- firmware


@dataclass(frozen=True)
class FirmwareUpdate:
    device: str
    current: str
    available: str

    def as_dict(self) -> dict:
        return {"device": self.device, "current": self.current, "available": self.available}


@dataclass
class FirmwareState:
    available: bool = False  # fwupdmgr is installed
    updates: List[FirmwareUpdate] = field(default_factory=list)
    error: Optional[str] = None


def parse_fwupd_updates(text: str) -> List[FirmwareUpdate]:
    """``fwupdmgr get-updates --json``: devices that have at least one release."""
    data = json.loads(text)
    updates = []
    for device in data.get("Devices") or []:
        releases = device.get("Releases") or []
        if releases:
            updates.append(
                FirmwareUpdate(
                    str(device.get("Name", "device")),
                    str(device.get("Version", "?")),
                    str(releases[0].get("Version", "?")),
                )
            )
    return updates


def firmware_state(ctx: Context) -> FirmwareState:
    if not ctx.which("fwupdmgr"):
        return FirmwareState()
    result = ctx.runner.capture(["fwupdmgr", "get-updates", "--json"])
    state = FirmwareState(available=True)
    if result.returncode == 2:  # fwupd's "nothing to do": no updatable devices, or no updates
        return state
    if result.returncode != 0:
        text = (result.stderr or result.stdout).strip()
        state.error = text.splitlines()[0][:120] if text else "fwupdmgr failed (exit %d)" % result.returncode
        return state
    try:
        state.updates = parse_fwupd_updates(result.stdout)
    except (ValueError, AttributeError):
        state.error = "could not read fwupdmgr's JSON output"
    return state
