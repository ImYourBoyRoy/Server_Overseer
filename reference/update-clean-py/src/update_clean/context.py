# SPDX-License-Identifier: Apache-2.0
"""Run configuration and the context every stage receives."""

from __future__ import annotations

import os
import platform
import shutil
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, Callable, Dict, List, Optional, Set, Tuple

from update_clean.logs import Logger
from update_clean.policy import Policy
from update_clean.runner import Runner
from update_clean.ui import Ui, format_duration

if TYPE_CHECKING:  # these import this module; the annotations need no runtime import
    from update_clean.advice import RestartAdvice
    from update_clean.health import KernelState

APT = "apt-get"
APT_YES_OPTIONS = [
    "-y",
    "-o",
    "Dpkg::Options::=--force-confdef",
    "-o",
    "Dpkg::Options::=--force-confold",
]
DPKG_YES_OPTIONS = ["--force-confdef", "--force-confold"]

LOCK_FILES = [
    "/var/lib/dpkg/lock-frontend",
    "/var/lib/dpkg/lock",
    "/var/cache/apt/archives/lock",
    "/var/lib/apt/lists/lock",
]

DEFAULT_PATHS: Dict[str, str] = {
    "os_release": "/etc/os-release",
    "reboot_required": "/var/run/reboot-required",
    "reboot_pkgs": "/var/run/reboot-required.pkgs",
    "apt_stamp": "/var/lib/apt/periodic/update-success-stamp",
    "apt_lists": "/var/lib/apt/lists",
    "snapd_dir": "/var/lib/snapd",
}


@dataclass
class Options:
    yes: bool = False
    full: bool = True
    clean_all_cache: bool = True
    skip: Set[str] = field(default_factory=set)  # stages skipped by command-line flags
    verbose: bool = False  # show every row instead of the first few


class Context:
    def __init__(
        self,
        runner: Runner,
        log: Logger,
        policy: Policy,
        options: Options,
        which: Callable[[str], Optional[str]] = shutil.which,
        ask: Callable[[str], str] = input,
        paths: Optional[Dict[str, str]] = None,
        ui: Optional[Ui] = None,
        log_path: Optional[Path] = None,
        sleep: Callable[[float], None] = time.sleep,
        is_root: Callable[[], bool] = lambda: os.geteuid() == 0,
        running_kernel: Optional[Callable[[], str]] = None,
    ):
        self.runner = runner
        self.log = log
        self.policy = policy
        self.options = options
        self.which = which
        self.ask = ask
        self.paths = dict(DEFAULT_PATHS, **(paths or {}))
        self.ui = ui or Ui.plain()
        self.log_path = log_path
        self.sleep = sleep
        self.is_root = is_root
        self.running_kernel = running_kernel or platform.release
        self.problems: List[str] = []
        self.changes: Dict[str, int] = {}  # what the run changed, for the summary
        self.reboot_required = False
        self.reboot_packages: List[str] = []
        self.preflight: List[Tuple[str, str]] = []  # (kind, text) shown under the banner
        self.reboot_reasons: List[str] = []
        self.restart_services: List[str] = []  # services still running old code (needrestart)
        self.firmware_pending: List[str] = []  # firmware updates found but not applied
        self.services_before: Dict[str, str] = {}  # state of require-service units before the run
        self.gpus_before: Optional[int] = None
        self.kernel: Optional["KernelState"] = None
        self.restart_advice: Optional["RestartAdvice"] = None
        self._step = 0
        self._steps_total = 0
        self._step_started: Optional[float] = None

    @property
    def row_cap(self) -> Optional[int]:
        """How many rows of a long table to show on screen (the log and JSON keep them all)."""
        return None if self.options.verbose else 20

    @property
    def apt_env(self) -> Dict[str, str]:
        """Environment for apt/dpkg. Unattended, every known source of a dialog is switched off."""
        if not self.options.yes:
            return {"DEBIAN_FRONTEND": "readline", "NEEDRESTART_MODE": "l"}
        env = {
            "DEBIAN_FRONTEND": "noninteractive",  # debconf never asks
            "APT_LISTCHANGES_FRONTEND": "none",  # no changelog pager
            "APT_LISTBUGS_FRONTEND": "none",
            "UCF_FORCE_CONFFOLD": "1",  # ucf keeps the existing config file
        }
        if self.policy.needrestart_mode == "auto":
            env["NEEDRESTART_MODE"] = "a"  # the apt hook restarts services itself
        else:
            # Suspend the hook entirely: no dialog and no surprise restart of docker or libvirt
            # in the middle of a run. The restart check at the end reports what needs it.
            env["NEEDRESTART_MODE"] = "l"
            env["NEEDRESTART_SUSPEND"] = "1"
        return env

    @property
    def apt_yes(self) -> List[str]:
        return list(APT_YES_OPTIONS) if self.options.yes else []

    @property
    def dpkg_options(self) -> List[str]:
        return list(DPKG_YES_OPTIONS) if self.options.yes else []

    def skipped(self, stage: str) -> bool:
        return stage in self.options.skip or stage in self.policy.skip_stages

    # ---- presentation: every message the run prints goes through these

    def ok(self, text: str) -> None:
        self.log.info(self.ui.line("ok", text))

    def note(self, text: str) -> None:
        self.log.info(self.ui.line("muted", self.ui.muted(text)))

    def warn(self, text: str) -> None:
        self.log.info(self.ui.line("warn", text))

    def fail(self, text: str) -> None:
        self.log.info(self.ui.line("bad", text))

    def show(self, lines: List[str]) -> None:
        for line in lines:
            self.log.info(line)

    def confirm(self, prompt: str) -> bool:
        asked = "   %s %s [y/N] " % (self.ui.kind(self.ui.glyph("ask"), "info"), self.ui.bold(prompt))
        if self.options.yes:
            self.log.info(asked + self.ui.muted("y (auto --yes)"))
            return True
        self.log.write(asked)
        try:
            reply = self.ask("")
        except EOFError:
            reply = ""
        return reply.strip().lower() in ("y", "yes")

    def begin_steps(self, total: int) -> None:
        self._step, self._steps_total = 0, total

    def _close_step(self) -> None:
        if self._step_started is not None:
            elapsed = time.monotonic() - self._step_started
            if elapsed >= 1.0:  # sub-second steps need no timing noise
                self.log.info(self.ui.line("ok", self.ui.muted(format_duration(elapsed))))
            self._step_started = None

    def step(self, title: str) -> None:
        self._close_step()
        self._step += 1
        self.show(self.ui.step_heading(self._step, self._steps_total, title))
        self._step_started = time.monotonic()

    def finish_steps(self) -> None:
        self._close_step()
