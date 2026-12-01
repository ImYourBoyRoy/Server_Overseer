# SPDX-License-Identifier: Apache-2.0
"""Read-only inspections of the host, shared by the plan and the apply run."""

from __future__ import annotations

import os
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import List, Optional, Tuple

from update_clean.apt import (
    AptAction,
    held_packages,
    installed_packages,
    parse_simulation,
    residual_config_packages,
    split_boot_protected,
)
from update_clean.context import APT, Context
from update_clean.errors import StageFailed
from update_clean.guards import matching_pci_rule
from update_clean.snapctl import (
    SnapRefresh,
    SnapRevision,
    parse_disabled_revisions,
    parse_refresh_list,
)


def upgrade_args(ctx: Context) -> List[str]:
    return ["full-upgrade"] if ctx.options.full else ["upgrade", "--with-new-pkgs"]


def simulate(ctx: Context, *apt_args: str) -> Tuple[str, List[AptAction]]:
    result = ctx.runner.capture([APT, "--simulate", *apt_args], env=ctx.apt_env)
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip()
        raise StageFailed("apt-get --simulate %s failed:\n%s" % (" ".join(apt_args), detail))
    return result.stdout, parse_simulation(result.stdout)


def missing_holds(ctx: Context) -> List[str]:
    """Installed packages matching a policy ``hold`` rule that are not yet held."""
    if not ctx.policy.hold:
        return []
    already = set(held_packages(ctx.runner))
    wanted = []
    for status, package in installed_packages(ctx.runner):
        if len(status) >= 2 and status[1] == "i" and ctx.policy.is_held(package):
            if package not in already and package.split(":", 1)[0] not in already:
                wanted.append(package)
    return sorted(set(wanted))


def rc_candidates(ctx: Context) -> Tuple[List[str], List[str], List[str]]:
    """(eligible, bootloader-protected, policy-protected) residual-config packages."""
    rows = installed_packages(ctx.runner)
    eligible, boot = split_boot_protected(residual_config_packages(rows))
    policy_protected = [p for p in eligible if ctx.policy.is_protected(p)]
    eligible = [p for p in eligible if not ctx.policy.is_protected(p)]
    return eligible, boot, policy_protected


@dataclass
class SnapState:
    available: bool = False
    error: Optional[str] = None  # snapd itself is unusable: nothing else was inspected
    refresh_error: Optional[str] = None  # the store check failed (often: offline); prune still works
    refresh: List[SnapRefresh] = field(default_factory=list)
    refresh_skipped: List[SnapRefresh] = field(default_factory=list)
    prune: List[SnapRevision] = field(default_factory=list)
    prune_skipped: List[SnapRevision] = field(default_factory=list)


def snap_state(ctx: Context, want_refresh: bool, want_prune: bool) -> SnapState:
    state = SnapState()
    if not ctx.which("snap"):
        return state
    state.available = True
    if ctx.runner.capture(["snap", "list"]).returncode != 0:
        state.error = "the snap command is installed, but snapd did not answer"
        return state
    if want_refresh:
        result = ctx.runner.capture(["snap", "refresh", "--list"])
        if result.returncode != 0:
            state.refresh_error = "could not check for Snap refreshes: " + result.stderr.strip()
        else:
            for item in parse_refresh_list(result.stdout):
                skipped = ctx.policy.is_snap_skipped(item.name)
                (state.refresh_skipped if skipped else state.refresh).append(item)
    if want_prune:
        result = ctx.runner.capture(["snap", "list", "--all"])
        if result.returncode != 0:
            state.error = "could not list Snap revisions: " + result.stderr.strip()
            return state
        for rev in parse_disabled_revisions(result.stdout):
            (state.prune_skipped if ctx.policy.is_snap_skipped(rev.name) else state.prune).append(
                rev
            )
    return state


def pretty_os_name(ctx: Context) -> str:
    try:
        for line in Path(ctx.paths["os_release"]).read_text().splitlines():
            if line.startswith("PRETTY_NAME="):
                return line.split("=", 1)[1].strip().strip('"')
    except OSError:
        pass
    return "unknown OS"


def hardware_text(ctx: Context) -> str:
    parts: List[str] = []
    for args in (["lspci", "-nn"], ["nvidia-smi", "--query-gpu=name", "--format=csv,noheader"]):
        result = ctx.runner.capture(args)
        if result.returncode == 0:
            parts.append(result.stdout)
    return "\n".join(parts)


def unattended_full_block(ctx: Context) -> Optional[str]:
    """The policy rule that forbids an unattended full-upgrade here, if any."""
    if not ctx.policy.block_unattended_full_pci:
        return None
    return matching_pci_rule(ctx.policy, hardware_text(ctx))


def reboot_state(ctx: Context) -> Tuple[bool, List[str]]:
    required = Path(ctx.paths["reboot_required"]).exists()
    packages: List[str] = []
    if required:
        try:
            # the host's own file repeats a package once per trigger; show each once, in order
            packages = list(dict.fromkeys(Path(ctx.paths["reboot_pkgs"]).read_text().split()))
        except OSError:
            pass
    return required, packages


def index_age_hours(ctx: Context) -> Optional[float]:
    for key in ("apt_stamp", "apt_lists"):
        try:
            return round((time.time() - os.stat(ctx.paths[key]).st_mtime) / 3600, 1)
        except OSError:
            continue
    return None
