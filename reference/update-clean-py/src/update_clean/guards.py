# SPDX-License-Identifier: Apache-2.0
"""Check an apt plan against the policy before anything is applied."""

from __future__ import annotations

import re
from dataclasses import dataclass
from typing import List, Optional

from update_clean.apt import AptAction, dpkg_compare
from update_clean.policy import Policy
from update_clean.runner import Runner


@dataclass(frozen=True)
class Violation:
    stage: str
    kind: str  # "limit" or "protected-removal"
    package: str
    detail: str
    rule: str
    new_install: bool = False  # the package is not installed now: the plan would add it

    def as_dict(self) -> dict:
        return {
            "stage": self.stage,
            "kind": self.kind,
            "package": self.package,
            "detail": self.detail,
            "rule": self.rule,
            "hint": self.hint(),
        }

    def hint(self) -> str:
        if self.kind == "limit" and self.new_install:
            return "find out what pulls it in (apt-cache rdepends %s), or relax the limit" % (
                self.package.split(":", 1)[0]
            )
        if self.kind == "limit":
            return "to keep %s at its current version, add the rule: hold %s" % (
                self.package,
                self.package.split(":", 1)[0],
            )
        if self.kind == "forbidden-install":
            return "find out what pulls it in (apt-cache rdepends), or drop the forbid rule if intended"
        return "remove the protect rule, or find out why APT wants to remove it"

    def line(self) -> str:
        return "%s: %s (%s; rule %s)" % (self.package, self.detail, self.stage, self.rule)


def check_plan(
    policy: Policy, stage: str, actions: List[AptAction], runner: Runner
) -> List[Violation]:
    found: List[Violation] = []
    for action in actions:
        if action.kind == "Inst" and action.new:
            for limit in policy.limits_for(action.package):
                if not dpkg_compare(runner, action.new, limit.operator, limit.version):
                    found.append(
                        Violation(
                            stage,
                            "limit",
                            action.package,
                            "would install %s, outside limit %s %s"
                            % (action.new, limit.symbol, limit.version),
                            limit.where,
                            new_install=not action.old,
                        )
                    )
        if action.kind == "Inst" and not action.old and policy.is_forbidden(action.package):
            found.append(
                Violation(
                    stage,
                    "forbidden-install",
                    action.package,
                    "would be newly installed but is forbidden",
                    policy.source or "policy",
                )
            )
        if action.kind in ("Remv", "Purg") and policy.is_protected(action.package):
            found.append(
                Violation(
                    stage,
                    "protected-removal",
                    action.package,
                    "would be removed but is protected",
                    policy.source or "policy",
                )
            )
    return found


def matching_pci_rule(policy: Policy, hardware_text: str) -> Optional[str]:
    for pattern in policy.block_unattended_full_pci:
        if re.search(pattern, hardware_text, re.IGNORECASE):
            return pattern
    return None
