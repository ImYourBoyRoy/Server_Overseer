# SPDX-License-Identifier: Apache-2.0
"""Parsers for apt-get --simulate, dpkg-query and apt-mark output."""

from __future__ import annotations

import re
from dataclasses import dataclass
from typing import List, Optional, Tuple

from update_clean.runner import Runner

# Inst base-files [13ubuntu10] (13ubuntu10.1 Ubuntu:24.04/noble-updates [amd64])
# Inst newpkg (1.0 Ubuntu:24.04/noble [amd64])
# Remv linux-image-6.8.0-31 [6.8.0-31.31]
_ACTION_RE = re.compile(r"^(Inst|Remv|Purg|Conf)\s+(\S+)(?:\s+\[([^\]]*)\])?(?:\s+\((\S+))?")

# Bootloader residuals are never purged automatically (matches update-clean 2.x).
_BOOT_RE = re.compile(r"^(grub|grub-.*|grub2.*|shim|shim-.*|systemd-boot.*|lilo|elilo)$")


@dataclass(frozen=True)
class AptAction:
    kind: str  # Inst, Remv, Purg, Conf
    package: str
    old: Optional[str]
    new: Optional[str]

    def as_dict(self) -> dict:
        return {"kind": self.kind, "package": self.package, "old": self.old, "new": self.new}


def parse_simulation(text: str) -> List[AptAction]:
    actions: List[AptAction] = []
    for line in text.splitlines():
        match = _ACTION_RE.match(line)
        if match:
            kind, package, old, new = match.groups()
            actions.append(AptAction(kind, package, old, new))
    return actions


def changes_system(actions: List[AptAction]) -> bool:
    """True when the plan installs, removes or purges something (Conf lines alone do not)."""
    return any(a.kind in ("Inst", "Remv", "Purg") for a in actions)


def parse_dpkg_status(text: str) -> List[Tuple[str, str]]:
    """Parse ``dpkg-query -W -f='${db:Status-Abbrev}\\t${binary:Package}\\n'``."""
    rows: List[Tuple[str, str]] = []
    for line in text.splitlines():
        status, _, package = line.partition("\t")
        if package:
            rows.append((status.strip(), package.strip()))
    return rows


DPKG_QUERY_ARGS = ["dpkg-query", "-W", r"-f=${db:Status-Abbrev}\t${binary:Package}\n"]


def installed_packages(runner: Runner) -> List[Tuple[str, str]]:
    return parse_dpkg_status(runner.capture(DPKG_QUERY_ARGS).stdout)


def residual_config_packages(rows: List[Tuple[str, str]]) -> List[str]:
    return [package for status, package in rows if status == "rc"]


def split_boot_protected(packages: List[str]) -> Tuple[List[str], List[str]]:
    eligible = [p for p in packages if not _BOOT_RE.match(p)]
    protected = [p for p in packages if _BOOT_RE.match(p)]
    return eligible, protected


def held_packages(runner: Runner) -> List[str]:
    return [p for p in runner.capture(["apt-mark", "showhold"]).stdout.split() if p]


def dpkg_compare(runner: Runner, left: str, operator: str, right: str) -> bool:
    """Debian version comparison, delegated to dpkg itself (the reference implementation)."""
    return runner.capture(["dpkg", "--compare-versions", left, operator, right]).returncode == 0
