# SPDX-License-Identifier: Apache-2.0
"""Test doubles: a strict scripted runner and a context factory."""

from __future__ import annotations

import io
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Dict, List, Optional

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from update_clean.apt import DPKG_QUERY_ARGS  # noqa: E402
from update_clean.health import KERNEL_QUERY  # noqa: E402
from update_clean.context import Context, Options  # noqa: E402
from update_clean.errors import StageFailed  # noqa: E402
from update_clean.logs import Logger  # noqa: E402
from update_clean.policy import Policy  # noqa: E402
from update_clean.runner import MutationInPlanMode, Result  # noqa: E402

HAS_DPKG = shutil.which("dpkg") is not None
DPKG_QUERY = " ".join(DPKG_QUERY_ARGS)
KERNEL_QUERY_KEY = " ".join(KERNEL_QUERY)


class FakeRunner:
    """Answers captures from a script and records mutations. Any unscripted capture
    fails the test, so a code path cannot quietly run a command nobody expected."""

    def __init__(self, plan_only: bool = False):
        self.plan_only = plan_only
        self.queues: Dict[str, List[Result]] = {}
        self.captured: List[str] = []
        self.mutations: List[str] = []
        self.mutate_rc: Dict[str, int] = {}

    def on(self, command: str, stdout: str = "", rc: int = 0, stderr: str = "") -> None:
        self.queues[command] = [Result(command.split(), rc, stdout, stderr)]

    def on_sequence(self, command: str, replies: List[Result]) -> None:
        self.queues[command] = list(replies)

    def capture(self, args, env=None) -> Result:
        key = " ".join(args)
        self.captured.append(key)
        if list(args[:2]) == ["dpkg", "--compare-versions"]:
            if not HAS_DPKG:
                raise unittest.SkipTest("dpkg is required for version comparison")
            code = subprocess.run(list(args)).returncode
            return Result(args, code)
        if key not in self.queues:
            raise AssertionError("unscripted capture: %s" % key)
        queue = self.queues[key]
        return queue.pop(0) if len(queue) > 1 else queue[0]

    def refresh_indexes(self, env=None) -> None:
        self.index_refreshes = getattr(self, "index_refreshes", 0) + 1

    def mutate(self, args, env=None, check: bool = True, echo: bool = True, timeout=None) -> int:
        self.timeouts = getattr(self, "timeouts", {})
        self.timeouts[" ".join(args)] = timeout
        self.envs = getattr(self, "envs", {})
        self.envs[" ".join(args)] = env
        key = " ".join(args)
        if self.plan_only:
            raise MutationInPlanMode(key)
        self.mutations.append(key)
        code = self.mutate_rc.get(key, 0)
        if check and code != 0:
            raise StageFailed("command failed (exit %d): %s" % (code, key))
        return code


def make_fake(plan_only: bool = False, *, snap: bool = True) -> FakeRunner:
    """A runner scripted for a healthy host with nothing pending."""
    fake = FakeRunner(plan_only=plan_only)
    fake.on("apt-get --simulate --fix-broken install")
    fake.on("apt-get --simulate full-upgrade")
    fake.on("apt-get --simulate upgrade --with-new-pkgs")
    fake.on("apt-get --simulate autoremove --purge")
    fake.on(DPKG_QUERY, "")
    fake.on("apt-mark showhold", "")
    fake.on("dpkg --audit")
    fake.on(KERNEL_QUERY_KEY, "")
    fake.on(
        "df -hT / /boot /boot/efi",
        "Filesystem Type Size Used Avail Use% Mounted on\n/dev/sda2 ext4 100G 50G 50G 50% /\n",
    )
    if snap:
        fake.on("snap list", "Name Version Rev Tracking Publisher Notes\n")
        fake.on("snap refresh --list", "", stderr="All snaps up to date.")
        fake.on("snap list --all", "Name Version Rev Tracking Publisher Notes\n")
        fake.on("du -sh /var/lib/snapd", "1.0G\t/var/lib/snapd\n")
    return fake


class ContextCase(unittest.TestCase):
    """Base class: temp dir for fake /var paths and a context factory."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.tmp = Path(self._tmp.name)
        self.out = io.StringIO()
        self.slept: List[float] = []

    def context(
        self,
        fake: FakeRunner,
        policy: Optional[Policy] = None,
        options: Optional[Options] = None,
        snap: bool = True,
        answers: Optional[List[str]] = None,
    ) -> Context:
        replies = list(answers or [])

        def ask(_prompt: str) -> str:
            return replies.pop(0) if replies else "n"

        return Context(
            fake,  # type: ignore[arg-type]
            Logger(None, stream=self.out),
            policy or Policy(),
            options or Options(yes=True),
            which=lambda name: ("/usr/bin/" + name) if (name == "snap" and snap) else None,
            ask=ask,
            sleep=lambda seconds: self.slept.append(seconds),  # never really sleep in tests
            is_root=lambda: False,
            running_kernel=lambda: "7.0.0-43-generic",
            paths={
                "reboot_required": str(self.tmp / "reboot-required"),
                "reboot_pkgs": str(self.tmp / "reboot-required.pkgs"),
                "apt_stamp": str(self.tmp / "stamp"),
                "apt_lists": str(self.tmp / "lists"),
            },
        )
