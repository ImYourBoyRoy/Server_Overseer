# SPDX-License-Identifier: Apache-2.0
import contextlib
import io
import json
import stat
import tempfile
import unittest
from pathlib import Path

import support  # noqa: F401
from support import ContextCase, make_fake
from update_clean import cli
from update_clean.apply import package_lock_holder, run_apply
from update_clean.apt import parse_simulation
from update_clean.context import LOCK_FILES, Options
from update_clean.errors import EXIT_OK, EXIT_STAGE, LockHeld
from update_clean.guards import Violation
from update_clean.logs import Logger, write_summary
from update_clean.plan import build_plan
from update_clean.policy import parse_policy
from update_clean.runner import Runner

FUSER = "fuser -v " + " ".join(LOCK_FILES)
SNAP_ALL = (
    "Name Version Rev Tracking Publisher Notes\n"
    "firefox 150 9229 latest/stable mozilla** disabled\n"
    "firefox 151 9300 latest/stable mozilla** -\n"
)
SNAP_REFRESH = "Name Version Rev Size Publisher Notes\nfirefox 152 9400 280MB mozilla** -\n"

# Captured from a real host running apt 3.2.1 (Ubuntu 26.04) with `apt-get --simulate`.
REAL_APT_3_2_1 = """\
Inst cowsay (3.03+dfsg2-8build1 Ubuntu:26.04/resolute [all])
Conf cowsay (3.03+dfsg2-8build1 Ubuntu:26.04/resolute [all])
Remv htop [3.4.1-5build2]
Purg htop [3.4.1-5build2]
"""


class RealAptOutputTests(unittest.TestCase):
    def test_lines_from_a_real_apt_are_parsed(self):
        actions = parse_simulation(REAL_APT_3_2_1)
        self.assertEqual(
            [(a.kind, a.package, a.old, a.new) for a in actions],
            [
                ("Inst", "cowsay", None, "3.03+dfsg2-8build1"),
                ("Conf", "cowsay", None, "3.03+dfsg2-8build1"),
                ("Remv", "htop", "3.4.1-5build2", None),
                ("Purg", "htop", "3.4.1-5build2", None),
            ],
        )


class RunnerTimeoutTests(unittest.TestCase):
    def test_a_hung_command_times_out_instead_of_stalling_the_run(self):
        runner = Runner(Logger(None, stream=io.StringIO()))
        result = runner.capture(["sleep", "5"], timeout=0.2)
        self.assertEqual(result.returncode, 124)
        self.assertIn("timed out", result.stderr)


class LockPrecheckTests(ContextCase):
    def ctx_with_fuser(self, fake):
        ctx = self.context(fake)
        ctx.which = lambda name: "/usr/bin/fuser" if name == "fuser" else None
        return ctx

    def test_a_held_apt_lock_is_reported_and_nothing_runs(self):
        fake = make_fake(snap=False)
        fake.on(FUSER, rc=0, stderr="root 123 F.... unattended-upgr\n")
        with self.assertRaises(LockHeld) as caught:
            run_apply(self.ctx_with_fuser(fake))
        self.assertIn("unattended-upgr", str(caught.exception))
        self.assertEqual(fake.mutations, [])

    def test_no_holder_means_the_run_proceeds(self):
        fake = make_fake(snap=False)
        fake.on(FUSER, rc=1)
        self.assertIsNone(package_lock_holder(self.ctx_with_fuser(fake)))

    def test_without_fuser_installed_the_check_is_skipped(self):
        self.assertIsNone(package_lock_holder(self.context(make_fake(snap=False))))


class BannerTests(ContextCase):
    def test_banner_shows_disk_headroom_once_per_mount_and_held_packages(self):
        fake = make_fake(snap=False)
        fake.on(
            "df -hT / /boot /boot/efi",
            "Filesystem Type Size Used Avail Use% Mounted on\n"
            "/dev/sda2 ext4 100G 50G 50G 50% /\n"
            "/dev/sda2 ext4 100G 50G 50G 50% /\n",
        )
        fake.on("apt-mark showhold", "nvidia-driver-535\n")
        run_apply(self.context(fake, options=Options(yes=True, skip={"snap-refresh", "snap-prune"})))
        text = self.out.getvalue()
        self.assertEqual(text.count("50% used"), 1)  # the duplicated mount is shown once
        self.assertRegex(text, r"Held\s+nvidia-driver-535")
        self.assertIn("kernel ", text)


class SnapSoftFailureTests(ContextCase):
    def test_a_failing_snap_refresh_is_a_problem_not_an_abort(self):
        fake = make_fake()
        fake.on("snap refresh --list", SNAP_REFRESH)
        fake.on("snap list --all", SNAP_ALL)
        fake.mutate_rc["snap refresh firefox"] = 1
        ctx = self.context(fake)
        self.assertEqual(run_apply(ctx), EXIT_STAGE)
        self.assertTrue(any("exited with status 1" in p for p in ctx.problems))
        self.assertIn("apt-get check", fake.mutations)  # the audit still ran
        self.assertIn("snap remove firefox --revision=9229", fake.mutations)  # and so did pruning

    def test_an_offline_refresh_check_does_not_hide_the_prune_list(self):
        fake = make_fake()
        fake.on("snap refresh --list", rc=1, stderr="cannot reach the store")
        fake.on("snap list --all", SNAP_ALL)
        report = build_plan(self.context(fake))
        self.assertIn("cannot reach the store", report.snap.refresh_error)
        self.assertEqual([r.revision for r in report.snap.prune], ["9229"])

        ctx = self.context(fake)
        self.assertEqual(run_apply(ctx), EXIT_STAGE)
        self.assertIn("snap remove firefox --revision=9229", fake.mutations)
        self.assertTrue(any("cannot reach the store" in p for p in ctx.problems))


class ApplyRecordTests(ContextCase):
    def test_changes_are_recorded_for_the_summary(self):
        fake = make_fake()
        fake.on("apt-get --simulate full-upgrade", "Inst a [1] (2 r)\nInst b [1] (2 r)\n")
        fake.on("snap list --all", SNAP_ALL)
        ctx = self.context(fake)
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertEqual(ctx.changes, {"upgrade": 2, "snap_prune": 1})


class ViolationTests(unittest.TestCase):
    def test_limit_hint_names_the_hold_rule_to_add(self):
        v = Violation("upgrade", "limit", "nvidia-driver-535:amd64", "too new", "p:3")
        self.assertEqual(
            v.hint(), "to keep nvidia-driver-535:amd64 at its current version, add the rule: hold nvidia-driver-535"
        )
        self.assertEqual(v.as_dict()["hint"], v.hint())

    def test_protected_removal_hint(self):
        v = Violation("upgrade", "protected-removal", "x", "gone", "p:1")
        self.assertIn("protect rule", v.hint())


class SummaryFileTests(unittest.TestCase):
    def test_summary_is_written_privately_beside_the_log_and_as_last_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "20260102-030405-9.log"
            log.write_text("x")
            written = write_summary(log, {"ok": True, "exit_code": 0})
            self.assertEqual(written, Path(tmp) / "20260102-030405-9.json")
            latest = Path(tmp) / "last-run.json"
            self.assertEqual(json.loads(latest.read_text()), {"exit_code": 0, "ok": True})
            self.assertEqual(stat.S_IMODE(latest.stat().st_mode), 0o600)
            self.assertEqual([p.name for p in Path(tmp).glob(".*")], [])  # no temp file left behind


class ShowPolicyTests(unittest.TestCase):
    FLEET = "log-keep 60\n@gpu-* hold nvidia-*\n@gpu-* block-unattended-full-if-pci 'Tesla P40'\n"

    def run_cli(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = cli.main(list(argv))
        return code, out.getvalue(), err.getvalue()

    def policy_file(self, tmp, text=None):
        path = Path(tmp) / "fleet.policy"
        path.write_text(self.FLEET if text is None else text)
        path.chmod(0o644)
        return str(path)

    def test_host_option_evaluates_the_rules_for_that_host(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = self.policy_file(tmp)
            code, out, _ = self.run_cli("--show-policy", "--policy", path, "--host", "gpu-01")
            self.assertEqual(code, 0)
            self.assertIn("hold: nvidia-*", out)
            self.assertIn("block-unattended-full-if-pci: Tesla P40", out)
            code, out, _ = self.run_cli("--show-policy", "--policy", path, "--host", "laptop")
            self.assertNotIn("nvidia", out)
            self.assertIn("log-keep: 60", out)

    def test_host_requires_show_policy(self):
        code, _, err = self.run_cli("--host", "gpu-01")
        self.assertEqual(code, 2)
        self.assertIn("--show-policy", err)

    def test_show_policy_reports_a_broken_file_with_its_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = self.policy_file(tmp, "hold ok\nnonsense\n")
            code, _, err = self.run_cli("--show-policy", "--policy", path)
            self.assertEqual(code, 2)
            self.assertIn(":2:", err)

    def test_policy_summary_includes_log_settings(self):
        policy = parse_policy("log-keep 5\nlog-max-age-days 7\n", "t", "h")
        self.assertEqual(policy.summary(), ["log-keep: 5", "log-max-age-days: 7"])


if __name__ == "__main__":
    unittest.main()
