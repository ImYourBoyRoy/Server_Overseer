# SPDX-License-Identifier: Apache-2.0
"""The policy file: what update-clean must never touch, and what it must refuse.

One rule per line, ``#`` starts a comment, tokens are shell-quoted. A rule may start
with ``@hostglob[,hostglob...]`` to apply only on matching hosts, so one file can be
shared by a whole fleet. See docs/POLICY.md for the full reference.
"""

from __future__ import annotations

import fnmatch
import os
import re
import shlex
import socket
from dataclasses import dataclass, field
from pathlib import Path
from typing import Dict, Iterable, List, Optional, Sequence, Set

from update_clean.errors import PolicyError

STAGES = (
    "upgrade",
    "autoremove",
    "rc-purge",
    "cache-clean",
    "snap-refresh",
    "snap-prune",
    "firmware",
)

# Policy comparison symbols -> dpkg --compare-versions operators. The bare "<" and
# ">" of control-file syntax mean "or equal" in dpkg, so we map them to strict lt/gt.
OPERATORS: Dict[str, str] = {
    "<": "lt",
    "<<": "lt",
    "<=": "le",
    "=": "eq",
    "==": "eq",
    ">=": "ge",
    ">": "gt",
    ">>": "gt",
    "!=": "ne",
}
_OPERATOR_RE = re.compile(r"^(<<|<=|>=|>>|==|!=|<|>|=)\s*(\S+)$")

NEEDRESTART_MODES = ("list", "auto")
GRACEFUL_HANDLERS = ("libvirt", "docker")
FIRMWARE_MODES = ("report", "auto", "off")
SYSTEM_POLICY = Path("/etc/update-clean/policy.conf")
SIBLING_POLICY_NAME = "update-clean.policy"
ENV_POLICY = "UPDATE_CLEAN_POLICY"


@dataclass(frozen=True)
class Limit:
    pattern: str
    operator: str  # a dpkg operator name: lt, le, eq, ge, gt, ne
    symbol: str  # as written in the policy file
    version: str
    where: str  # "file:line" for messages


@dataclass
class Policy:
    source: Optional[str] = None
    hold: List[str] = field(default_factory=list)
    protect: List[str] = field(default_factory=list)
    forbid: List[str] = field(default_factory=list)
    limits: List[Limit] = field(default_factory=list)
    snap_skip: List[str] = field(default_factory=list)
    skip_stages: Set[str] = field(default_factory=set)
    block_unattended_full_pci: List[str] = field(default_factory=list)
    log_keep: Optional[int] = None
    log_max_age_days: Optional[int] = None
    needrestart: Optional[str] = None  # "list" (default) or "auto"
    firmware: Optional[str] = None  # "report" (default), "auto" or "off"
    require_services: List[str] = field(default_factory=list)
    lock_wait: Optional[int] = None  # minutes to wait for another package manager (default 10)
    graceful: List[str] = field(default_factory=list)  # built-in graceful stop handlers to run
    graceful_timeout: Optional[int] = None  # minutes to wait for guests/containers (default 5)
    restart_notes: List[str] = field(default_factory=list)  # shown to whoever must restart
    never_restart: List[str] = field(default_factory=list)  # extra units only a reboot may fix

    @property
    def graceful_timeout_minutes(self) -> int:
        return 5 if self.graceful_timeout is None else self.graceful_timeout

    def is_never_restart(self, unit: str) -> bool:
        return _matches(unit, self.never_restart)

    @property
    def lock_wait_minutes(self) -> int:
        return 10 if self.lock_wait is None else self.lock_wait

    @property
    def needrestart_mode(self) -> str:
        return self.needrestart or "list"

    @property
    def firmware_mode(self) -> str:
        return self.firmware or "report"

    def is_held(self, package: str) -> bool:
        return _matches(package, self.hold)

    def is_protected(self, package: str) -> bool:
        return _matches(package, self.protect)

    def is_forbidden(self, package: str) -> bool:
        return _matches(package, self.forbid)

    def limits_for(self, package: str) -> List[Limit]:
        return [lim for lim in self.limits if _matches(package, [lim.pattern])]

    def is_snap_skipped(self, name: str) -> bool:
        return _matches(name, self.snap_skip)

    def summary(self) -> List[str]:
        lines: List[str] = []
        if self.hold:
            lines.append("hold: " + " ".join(self.hold))
        if self.protect:
            lines.append("protect: " + " ".join(self.protect))
        if self.forbid:
            lines.append("forbid: " + " ".join(self.forbid))
        for lim in self.limits:
            lines.append("limit: %s %s %s" % (lim.pattern, lim.symbol, lim.version))
        if self.snap_skip:
            lines.append("snap-skip: " + " ".join(self.snap_skip))
        if self.skip_stages:
            lines.append("skip-stage: " + " ".join(sorted(self.skip_stages)))
        for rx in self.block_unattended_full_pci:
            lines.append("block-unattended-full-if-pci: " + rx)
        if self.require_services:
            lines.append("require-service: " + " ".join(self.require_services))
        if self.graceful:
            lines.append("graceful: " + " ".join(self.graceful))
        if self.graceful_timeout is not None:
            lines.append("graceful-timeout: %d minutes" % self.graceful_timeout)
        if self.never_restart:
            lines.append("never-restart: " + " ".join(self.never_restart))
        for note in self.restart_notes:
            lines.append("restart-note: " + note)
        if self.lock_wait is not None:
            lines.append("lock-wait: %d minutes" % self.lock_wait)
        if self.needrestart:
            lines.append("needrestart: " + self.needrestart)
        if self.firmware:
            lines.append("firmware: " + self.firmware)
        if self.log_keep is not None:
            lines.append("log-keep: %d" % self.log_keep)
        if self.log_max_age_days is not None:
            lines.append("log-max-age-days: %d" % self.log_max_age_days)
        return lines


def _matches(name: str, patterns: Iterable[str]) -> bool:
    # Multiarch packages print as "name:arch"; rules match the bare name too.
    bare = name.split(":", 1)[0]
    return any(
        fnmatch.fnmatchcase(name, pat) or fnmatch.fnmatchcase(bare, pat) for pat in patterns
    )


def _host_applies(token: str, hostname: str) -> bool:
    short = hostname.split(".", 1)[0]
    for glob in token[1:].split(","):
        glob = glob.strip().lower()
        if glob and (
            fnmatch.fnmatchcase(hostname.lower(), glob)
            or fnmatch.fnmatchcase(short.lower(), glob)
        ):
            return True
    return False


def _int_arg(args: Sequence[str], where: str, directive: str) -> int:
    if len(args) != 1 or not args[0].isdigit() or int(args[0]) < 1:
        raise PolicyError("%s: %s needs one positive integer" % (where, directive))
    return int(args[0])


def parse_policy(text: str, source: str, hostname: Optional[str] = None) -> Policy:
    hostname = hostname if hostname is not None else socket.gethostname()
    policy = Policy(source=source)
    for number, raw in enumerate(text.splitlines(), start=1):
        where = "%s:%d" % (source, number)
        try:
            tokens = shlex.split(raw, comments=True)
        except ValueError as exc:
            raise PolicyError("%s: %s" % (where, exc)) from exc
        if not tokens:
            continue
        applies = True
        if tokens[0].startswith("@"):
            if len(tokens) == 1:  # checked on every host so a shared file fails everywhere
                raise PolicyError("%s: host prefix without a rule" % where)
            applies = _host_applies(tokens[0], hostname)
            tokens = tokens[1:]
        directive, args = tokens[0], tokens[1:]
        # Rules for other hosts are still validated, just not kept.
        target = policy if applies else Policy()

        if directive in ("hold", "protect", "forbid", "snap-skip"):
            if not args:
                raise PolicyError("%s: %s needs at least one name or glob" % (where, directive))
            {
                "hold": target.hold,
                "protect": target.protect,
                "forbid": target.forbid,
                "snap-skip": target.snap_skip,
            }[directive].extend(args)
        elif directive == "limit":
            if len(args) < 2:
                raise PolicyError("%s: limit needs PACKAGE OPERATOR VERSION" % where)
            match = _OPERATOR_RE.match("".join(args[1:]))
            if match is None:
                raise PolicyError(
                    "%s: cannot read the version constraint %r (use e.g. '< 7.1')"
                    % (where, " ".join(args[1:]))
                )
            symbol, version = match.group(1), match.group(2)
            target.limits.append(Limit(args[0], OPERATORS[symbol], symbol, version, where))
        elif directive == "skip-stage":
            if not args:
                raise PolicyError("%s: skip-stage needs at least one stage" % where)
            for stage in args:
                if stage not in STAGES:
                    raise PolicyError(
                        "%s: unknown stage %r (valid: %s)" % (where, stage, ", ".join(STAGES))
                    )
                target.skip_stages.add(stage)
        elif directive == "block-unattended-full-if-pci":
            if len(args) != 1:
                raise PolicyError("%s: block-unattended-full-if-pci needs one regex" % where)
            try:
                re.compile(args[0])
            except re.error as exc:
                raise PolicyError("%s: invalid regex: %s" % (where, exc)) from exc
            target.block_unattended_full_pci.append(args[0])
        elif directive == "needrestart":
            if len(args) != 1 or args[0] not in NEEDRESTART_MODES:
                raise PolicyError("%s: needrestart must be one of: %s" % (where, ", ".join(NEEDRESTART_MODES)))
            target.needrestart = args[0]
        elif directive == "firmware":
            if len(args) != 1 or args[0] not in FIRMWARE_MODES:
                raise PolicyError("%s: firmware must be one of: %s" % (where, ", ".join(FIRMWARE_MODES)))
            target.firmware = args[0]
        elif directive == "graceful":
            bad = [name for name in args if name not in GRACEFUL_HANDLERS]
            if not args or bad:
                raise PolicyError(
                    "%s: graceful takes one or more of: %s" % (where, ", ".join(GRACEFUL_HANDLERS))
                )
            target.graceful.extend(name for name in args if name not in target.graceful)
        elif directive == "graceful-timeout":
            target.graceful_timeout = _int_arg(args, where, directive)
        elif directive == "restart-note":
            if not args:
                raise PolicyError("%s: restart-note needs some text" % where)
            target.restart_notes.append(" ".join(args))
        elif directive == "never-restart":
            if not args:
                raise PolicyError("%s: never-restart needs at least one unit" % where)
            target.never_restart.extend(args)
        elif directive == "lock-wait":
            if len(args) != 1 or not args[0].isdigit():
                raise PolicyError("%s: lock-wait needs a number of minutes (0 = do not wait)" % where)
            target.lock_wait = int(args[0])
        elif directive == "require-service":
            if not args:
                raise PolicyError("%s: require-service needs at least one unit name" % where)
            target.require_services.extend(args)
        elif directive == "log-keep":
            target.log_keep = _int_arg(args, where, directive)
        elif directive == "log-max-age-days":
            target.log_max_age_days = _int_arg(args, where, directive)
        else:
            raise PolicyError("%s: unknown directive %r" % (where, directive))
    return policy


def insecure_reason(path: str, euid: Optional[int] = None) -> Optional[str]:
    """Why a policy file should not be trusted by a root run, or None if it looks fine.

    Every rule only restricts what update-clean does, so a tampered file cannot run
    code, but it can switch the guards off. Warn when someone other than root or the
    running user owns it, or when anyone at all can write to it."""
    try:
        info = os.stat(path)
    except OSError:
        return None
    euid = os.geteuid() if euid is None else euid
    if info.st_uid not in (0, euid):
        return "it is owned by uid %d" % info.st_uid
    if info.st_mode & 0o002:
        return "it is writable by everyone"
    return None


def candidate_paths(
    explicit: Optional[str], executable_dir: Optional[Path], env: Optional[Dict[str, str]] = None
) -> List[Path]:
    env = os.environ if env is None else env
    paths: List[Path] = []
    if explicit:
        paths.append(Path(explicit))
    elif env.get(ENV_POLICY):
        paths.append(Path(env[ENV_POLICY]))
    else:
        paths.append(SYSTEM_POLICY)
        if executable_dir is not None:
            paths.append(executable_dir / SIBLING_POLICY_NAME)
    return paths


def load_policy(
    explicit: Optional[str] = None,
    executable_dir: Optional[Path] = None,
    env: Optional[Dict[str, str]] = None,
    hostname: Optional[str] = None,
) -> Policy:
    """First existing file wins: --policy, $UPDATE_CLEAN_POLICY, the system file,
    then ``update-clean.policy`` next to the executable. An explicitly named file
    that is missing is an error; the implicit locations are optional."""
    explicit_requested = bool(explicit) or bool((os.environ if env is None else env).get(ENV_POLICY))
    for path in candidate_paths(explicit, executable_dir, env):
        try:
            text = path.read_text(encoding="utf-8")
        except FileNotFoundError:
            if explicit_requested:
                raise PolicyError("policy file not found: %s" % path) from None
            continue
        except OSError as exc:
            raise PolicyError("cannot read policy file %s: %s" % (path, exc)) from exc
        return parse_policy(text, str(path), hostname)
    return Policy()
