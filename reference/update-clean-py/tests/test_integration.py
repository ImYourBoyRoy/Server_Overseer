# SPDX-License-Identifier: Apache-2.0
"""End to end: the real CLI against stub executables on PATH."""

import contextlib
import io
import json
import os
import signal
import stat
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

import support  # noqa: F401
from stubhost import env_for, have_real_dpkg, healthy_host
from update_clean import cli
from update_clean.lock import exclusive_lock

SNAP_ALL = (
    "Name Version Rev Tracking Publisher Notes\n"
    "firefox 150 9229 latest/stable mozilla** disabled\n"
    "firefox 151 9300 latest/stable mozilla** -\n"
    "core22 20 2987 latest/stable canonical** base,disabled\n"
    "core22 21 3000 latest/stable canonical** base\n"
)
UPGRADE = "Inst foo [1.0] (2.0 repo [amd64])\n"


@unittest.skipUnless(have_real_dpkg(), "needs a real dpkg for version comparison")
class IntegrationCase(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.logs = self.root / "logs"
        old_handler = signal.getsignal(signal.SIGTERM)
        self.addCleanup(signal.signal, signal.SIGTERM, old_handler)

    def run_cli(self, host, *argv, root=True):
        host.install()
        out, err = io.StringIO(), io.StringIO()
        env = env_for(host, self.root)
        with mock.patch.dict(os.environ, env, clear=True), mock.patch(
            "os.geteuid", return_value=0 if root else 1000
        ), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = cli.main(list(argv))
        return code, out.getvalue(), err.getvalue()

    def apply(self, host, *extra, **kw):
        return self.run_cli(host, "--yes", "--log-dir", str(self.logs), *extra, **kw)


class ApplyEndToEnd(IntegrationCase):
    def test_a_full_run_streams_logs_summarises_and_releases_the_lock(self):
        host = healthy_host(self.root, upgrade=UPGRADE, snap_all=SNAP_ALL)
        code, out, _ = self.apply(host)
        self.assertEqual(code, 0, out)

        calls = host.calls()
        order = [
            next(i for i, c in enumerate(calls) if needle in c)
            for needle in (
                "dpkg --force-confdef --force-confold --configure -a",
                "--error-on=any update",
                "full-upgrade",
                "apt-get clean",
                "snap remove firefox --revision=9229",
                "apt-get check",
            )
        ]
        self.assertEqual(order, sorted(order), "stages ran out of order: %s" % calls)
        self.assertIn("snap remove core22 --revision=2987", calls)
        self.assertFalse(any("9300" in c or "3000" in c for c in calls))  # active revisions kept

        (log,) = self.logs.glob("*.log")
        text = log.read_text()
        self.assertIn("Unpacking foo (2.0)", text)  # child output was streamed into the log
        self.assertIn("$ apt-get", text)  # and each command is echoed
        self.assertIn("maintenance completed successfully", text)
        self.assertEqual(stat.S_IMODE(log.stat().st_mode), 0o600)

        summary = json.loads((self.logs / "last-run.json").read_text())
        self.assertEqual(json.loads(log.with_suffix(".json").read_text()), summary)
        self.assertTrue(summary["ok"])
        self.assertEqual(summary["exit_code"], 0)
        self.assertEqual(summary["mode"], "apply")
        self.assertEqual(summary["changes"], {"snap_prune": 2, "upgrade": 1})

        with exclusive_lock(self.root / "run.lock"):  # released after the run
            pass

    def test_a_failing_command_exits_1_and_the_summary_says_why(self):
        host = healthy_host(self.root)
        yes = "-y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold"
        host.reply("apt-get", "%s --error-on=any update" % yes, "E: repository unreachable\n", rc=100)
        code, out, _ = self.apply(host, "--no-snap")
        self.assertEqual(code, 1)
        self.assertIn("E: repository unreachable", out)
        summary = json.loads((self.logs / "last-run.json").read_text())
        self.assertFalse(summary["ok"])
        self.assertIn("command failed (exit 100)", summary["error"])
        self.assertFalse(any("full-upgrade" in c and "--simulate" not in c for c in host.calls()))

    def test_a_held_lock_exits_75_and_creates_no_log(self):
        host = healthy_host(self.root)
        host.install()
        with exclusive_lock(self.root / "run.lock"):
            code, _, err = self.apply(host)
        self.assertEqual(code, 75)
        self.assertIn("another update-clean run holds", err)
        self.assertFalse(self.logs.exists())

    def test_limit_violation_exits_3_and_applies_nothing(self):
        host = healthy_host(self.root, upgrade="Inst foo [1.0] (9.0 repo [amd64])\n")
        policy = self.root / "p.policy"
        policy.write_text("limit foo < 2\n")
        policy.chmod(0o644)
        code, out, _ = self.apply(host, "--no-snap", "--policy", str(policy))
        self.assertEqual(code, 3)
        self.assertIn("add the rule: hold foo", out)  # the hint names the fix
        self.assertFalse(any("full-upgrade" in c and "--simulate" not in c for c in host.calls()))
        self.assertEqual(json.loads((self.logs / "last-run.json").read_text())["exit_code"], 3)

    def test_maintenance_refuses_to_run_without_root(self):
        if os.geteuid() == 0:
            self.skipTest("running as root")
        code, _, err = self.apply(healthy_host(self.root), root=False)
        self.assertEqual(code, 2)
        self.assertIn("needs root", err)

    def test_old_logs_and_their_summaries_are_rotated(self):
        host = healthy_host(self.root)
        self.logs.mkdir()
        for index in range(5):
            stale = self.logs / ("2025010%d-000000-1.log" % (index + 1))
            stale.write_text("old")
            stale.with_suffix(".json").write_text("{}")
            recent = time.time() - 86400 * (10 - index)  # newer than the 90-day age limit
            os.utime(stale, (recent, recent))
        code, _, _ = self.apply(host, "--no-snap", "--log-keep", "3")
        self.assertEqual(code, 0)
        self.assertEqual(len(list(self.logs.glob("*.log"))), 3)  # this run + the 2 newest
        self.assertEqual(len(list(self.logs.glob("2025*.json"))), 2)  # summaries followed their logs


class PlanEndToEnd(IntegrationCase):
    def test_plan_json_changes_nothing_and_needs_no_root(self):
        host = healthy_host(self.root, upgrade=UPGRADE, snap_all=SNAP_ALL)
        code, out, _ = self.run_cli(host, "--plan", "--json", root=False)
        self.assertEqual(code, 10)
        report = json.loads(out)
        self.assertEqual(report["apt"]["upgrade"][0]["package"], "foo")
        self.assertEqual(len(report["snap"]["prune"]), 2)

        for call in host.calls():
            if call.startswith("apt-get"):
                self.assertIn("--simulate", call)
            self.assertFalse(call.startswith(("snap remove", "apt-mark hold")))
            if call.startswith("snap refresh"):
                self.assertEqual(call, "snap refresh --list")  # inspecting, never refreshing
            self.assertNotIn("--configure", call)
        self.assertFalse(self.logs.exists())  # plan writes no log
        self.assertFalse((self.root / "run.lock").exists())  # and takes no lock

    def test_refresh_indexes_runs_apt_update_and_keeps_json_clean(self):
        host = healthy_host(self.root, upgrade=UPGRADE)
        host.reply("apt-get", "--error-on=any update", "Hit:1 http://archive.ubuntu.com noble InRelease\n")
        code, out, _ = self.run_cli(host, "--plan", "--json", "--refresh-indexes", "--no-snap")
        self.assertEqual(code, 10)
        json.loads(out)  # apt's chatter must not leak into the report
        updates = [c for c in host.calls() if c.endswith("--error-on=any update")]
        self.assertEqual(len(updates), 1)
        self.assertLess(host.calls().index(updates[0]), next(
            i for i, c in enumerate(host.calls()) if "--simulate" in c))  # refreshed first

    def test_refresh_indexes_needs_root_and_plan(self):
        host = healthy_host(self.root)
        code, _, err = self.run_cli(host, "--plan", "--refresh-indexes", root=False)
        self.assertEqual(code, 2)
        self.assertIn("needs root", err)
        code, _, err = self.run_cli(host, "--refresh-indexes")
        self.assertEqual(code, 2)
        self.assertIn("only valid with --plan", err)
        self.assertFalse(any(c.endswith("update") for c in host.calls()))

    def test_a_failed_index_refresh_stops_the_plan(self):
        host = healthy_host(self.root)
        host.reply("apt-get", "--error-on=any update", "E: bad mirror\n", rc=100)
        code, _, err = self.run_cli(host, "--plan", "--refresh-indexes", "--no-snap")
        self.assertEqual(code, 1)
        self.assertIn("apt-get update failed", err)

    def test_plan_with_nothing_pending_exits_0(self):
        code, out, _ = self.run_cli(healthy_host(self.root), "--plan", "--no-snap", root=False)
        self.assertEqual(code, 0)
        self.assertIn("UP TO DATE", out)


if __name__ == "__main__":
    unittest.main()
