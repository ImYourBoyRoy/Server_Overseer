# SPDX-License-Identifier: Apache-2.0
"""Parsers for ``snap refresh --list`` and ``snap list --all``."""

from __future__ import annotations

from dataclasses import dataclass
from typing import List


@dataclass(frozen=True)
class SnapRefresh:
    name: str
    version: str

    def as_dict(self) -> dict:
        return {"name": self.name, "version": self.version}


@dataclass(frozen=True)
class SnapRevision:
    name: str
    revision: str

    def as_dict(self) -> dict:
        return {"name": self.name, "revision": self.revision}


def parse_refresh_list(text: str) -> List[SnapRefresh]:
    """Rows of ``snap refresh --list``. "All snaps up to date." and headers yield nothing."""
    rows: List[SnapRefresh] = []
    for line in text.splitlines():
        fields = line.split()
        if len(fields) < 2 or fields[0] in ("Name", "All", "No"):
            continue
        rows.append(SnapRefresh(fields[0], fields[1]))
    return rows


def parse_disabled_revisions(text: str) -> List[SnapRevision]:
    """Disabled (superseded, not running) revisions from ``snap list --all``.

    snapd marks only inactive revisions "disabled" in the Notes column (the last
    field, comma-separated, e.g. "disabled,classic"), so the active revision is
    never returned."""
    rows: List[SnapRevision] = []
    for index, line in enumerate(text.splitlines()):
        fields = line.split()
        if index == 0 or len(fields) < 4:
            continue
        if "disabled" in fields[-1].split(","):
            rows.append(SnapRevision(fields[0], fields[2]))
    return rows
