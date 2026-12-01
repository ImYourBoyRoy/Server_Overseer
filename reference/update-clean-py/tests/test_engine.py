# SPDX-License-Identifier: Apache-2.0
import contextlib
import io
import json
import unittest

import support  # noqa: F401
from support import ContextCase, FakeRunner, make_fake, DPKG_QUERY, HAS_DPKG
from update_clean import cli
from update_clean.apply import run_apply
from update_clean.context import Options
from update_clean.plan import build_plan
from update_clean.render import render_plan
from update_clean.ui import Ui
from update_clean.errors import (
    EXIT_OK,
    EXIT_PENDING,
    EXIT_POLICY,
    EXIT_STAGE,
    PolicyBlocked,
    StageFailed,
)
from update_clean.policy import parse_policy
from update_clean.runner import MutationInPlanMode

UPGRADE = "Inst foo [1.0] (2.0 repo [amd64])\n"
SNAP_ALL = (
    "Name Version Rev Tracking Publisher Notes\n"
    "firefox 150 9229 latest/stable mozilla** disabled\n"
    "firefox 151 9300 latest/stable mozilla** -\n"
    "core22 20 2987 latest/stable canonical** base,disabled\n"
    "core22 21 3000 latest/stable canonical** base\n"
)
SNAP_REFRESH = "Name Version Rev Size Publisher Notes\nfirefox 152 9400 280MB mozilla** -\n"


def policy(text):
    return parse_policy(text, "test.policy", "testhost")


class PlanTests(ContextCase):
    def test_nothing_pending(self):
        fake = make_fake(plan_only=True)
        report = build_plan(self.context(fake))
        self.assertFalse(report.pending)
        self.assertEqual(report.exit_code, EXIT_OK)
        self.assertEqual(fake.mutations, [])

    def test_pending_upgrade_exits_10(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate full-upgrade", UPGRADE)
        report = build_plan(self.context(fake))
        self.assertEqual(report.exit_code, EXIT_PENDING)
        self.assertEqual([a.package for a in report.upgrade], ["foo"])

    def test_pending_disabled_snap_revisions_exit_10(self):
        fake = make_fake(plan_only=True)
        fake.on("snap list --all", SNAP_ALL)
        report = build_plan(self.context(fake))
        self.assertEqual([(r.name, r.revision) for r in report.snap.prune],
                         [("firefox", "9229"), ("core22", "2987")])
        self.assertEqual(report.exit_code, EXIT_PENDING)

    @unittest.skipUnless(HAS_DPKG, "dpkg required")
    def test_limit_violation_blocks_with_exit_3(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate full-upgrade", "Inst foo [1.0] (9.0 repo [amd64])\n")
        report = build_plan(self.context(fake, policy("limit foo < 2")))
        self.assertEqual(report.exit_code, EXIT_POLICY)
        self.assertEqual(report.blocking_violations[0].package, "foo")

    def test_autoremove_violation_skips_that_stage_but_does_not_block(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate autoremove --purge", "Remv linux-image-old [1]\n")
        report = build_plan(self.context(fake, policy("protect linux-image-*")))
        self.assertEqual(report.blocking_violations, [])
        self.assertEqual(report.exit_code, EXIT_PENDING)
        self.assertTrue(any("autoremove would be skipped" in n for n in report.notes))

    def test_skipped_stages_are_not_inspected(self):
        fake = make_fake(plan_only=True)
        options = Options(skip={"snap-refresh", "snap-prune", "rc-purge"})
        build_plan(self.context(fake, options=options))
        self.assertNotIn("snap refresh --list", fake.captured)
        self.assertNotIn("snap list --all", fake.captured)

    def test_policy_skip_stage_applies_to_plan(self):
        fake = make_fake(plan_only=True)
        build_plan(self.context(fake, policy("skip-stage upgrade autoremove")))
        self.assertNotIn("apt-get --simulate full-upgrade", fake.captured)
        self.assertNotIn("apt-get --simulate autoremove --purge", fake.captured)

    def test_snap_skip_moves_entries_out_of_the_plan(self):
        fake = make_fake(plan_only=True)
        fake.on("snap list --all", SNAP_ALL)
        fake.on("snap refresh --list", SNAP_REFRESH)
        report = build_plan(self.context(fake, policy("snap-skip firefox")))
        self.assertEqual([r.name for r in report.snap.prune], ["core22"])
        self.assertEqual([r.name for r in report.snap.prune_skipped], ["firefox"])
        self.assertEqual(report.snap.refresh, [])
        self.assertEqual([r.name for r in report.snap.refresh_skipped], ["firefox"])

    def test_missing_holds_are_reported(self):
        fake = make_fake(plan_only=True)
        fake.on(DPKG_QUERY, "ii \tnvidia-driver-535\nii \tbash\nrc \tnvidia-old\n")
        report = build_plan(self.context(fake, policy("hold nvidia-*")))
        self.assertEqual(report.holds_missing, ["nvidia-driver-535"])
        fake.on("apt-mark showhold", "nvidia-driver-535\n")
        self.assertEqual(build_plan(self.context(fake, policy("hold nvidia-*"))).holds_missing, [])

    def test_pci_rule_is_reported(self):
        fake = make_fake(plan_only=True)
        fake.on("lspci -nn", "01:00.0 3D controller: NVIDIA Corporation GP102GL [Tesla P40]\n")
        fake.on("nvidia-smi --query-gpu=name --format=csv,noheader", rc=127)
        report = build_plan(self.context(fake, policy('block-unattended-full-if-pci "tesla p40"')))
        self.assertEqual(report.unattended_full_blocked_by, "tesla p40")

    def test_json_is_serialisable_and_stable(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate full-upgrade", UPGRADE)
        data = json.loads(json.dumps(build_plan(self.context(fake)).as_dict()))
        self.assertEqual(data["schema_version"], 1)
        self.assertEqual(data["mode"], "plan")
        self.assertEqual(data["apt"]["upgrade"][0],
                         {"kind": "Inst", "package": "foo", "old": "1.0", "new": "2.0"})
        self.assertEqual(data["exit_code"], EXIT_PENDING)

    def test_text_rendering(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate full-upgrade", UPGRADE)
        text = render_plan(build_plan(self.context(fake)), Ui.plain())
        self.assertIn("nothing was changed", text)
        self.assertIn("foo", text)
        self.assertIn("CHANGES PENDING", text)

    def test_runner_refuses_mutation_in_plan_mode(self):
        with self.assertRaises(MutationInPlanMode):
            FakeRunner(plan_only=True).mutate(["apt-get", "update"])


class ApplyTests(ContextCase):
    def run_it(self, fake, pol=None, options=None, **kw):
        ctx = self.context(fake, pol, options or Options(yes=True), **kw)
        code = run_apply(ctx)
        return code, ctx

    def test_happy_path_prunes_disabled_snap_revisions(self):
        fake = make_fake()
        fake.on("snap list --all", SNAP_ALL)
        code, ctx = self.run_it(fake)
        self.assertEqual(code, EXIT_OK)
        self.assertIn("snap remove firefox --revision=9229", fake.mutations)
        self.assertIn("snap remove core22 --revision=2987", fake.mutations)
        self.assertFalse(any("9300" in m or "3000" in m for m in fake.mutations))  # active kept
        self.assertEqual(fake.mutations[-1], "apt-get check")

    def test_upgrade_is_applied_when_the_plan_is_clean(self):
        fake = make_fake()
        fake.on("apt-get --simulate full-upgrade", UPGRADE)
        code, _ = self.run_it(fake)
        self.assertEqual(code, EXIT_OK)
        self.assertTrue(any(m.endswith("full-upgrade") for m in fake.mutations))

    def test_pending_snap_refresh_is_a_problem_but_audit_still_runs(self):
        # Regression: v2 died here and skipped the apt audit and reboot check.
        fake = make_fake()
        fake.on("snap refresh --list", SNAP_REFRESH)  # still pending after the refresh
        fake.on("snap list --all", SNAP_ALL)
        code, ctx = self.run_it(fake)
        self.assertEqual(code, EXIT_STAGE)
        self.assertIn("snap refresh firefox", fake.mutations)
        self.assertIn("apt-get check", fake.mutations)  # the audit step ran
        self.assertIn("snap remove firefox --revision=9229", fake.mutations)  # so did pruning
        self.assertTrue(any("remain pending" in p for p in ctx.problems))

    def test_failed_snap_removal_is_a_problem_and_later_removals_still_run(self):
        fake = make_fake()
        fake.on("snap list --all", SNAP_ALL)
        fake.mutate_rc["snap remove firefox --revision=9229"] = 1
        code, ctx = self.run_it(fake)
        self.assertEqual(code, EXIT_STAGE)
        self.assertIn("snap remove core22 --revision=2987", fake.mutations)
        self.assertTrue(any("could not be removed" in p for p in ctx.problems))

    @unittest.skipUnless(HAS_DPKG, "dpkg required")
    def test_limit_violation_aborts_before_anything_is_upgraded(self):
        fake = make_fake()
        fake.on("apt-get --simulate full-upgrade", "Inst foo [1.0] (9.0 repo [amd64])\n")
        with self.assertRaises(PolicyBlocked):
            self.run_it(fake, policy("limit foo < 2"))
        self.assertFalse(any(m.endswith("full-upgrade") for m in fake.mutations))

    def test_policy_hold_is_enforced_with_apt_mark(self):
        fake = make_fake()
        fake.on(DPKG_QUERY, "ii \tnvidia-driver-535\nii \tbash\n")
        self.run_it(fake, policy("hold nvidia-*"))
        self.assertIn("apt-mark hold nvidia-driver-535", fake.mutations)

    def test_already_held_packages_are_not_held_again(self):
        fake = make_fake()
        fake.on(DPKG_QUERY, "hi \tnvidia-driver-535\n")
        fake.on("apt-mark showhold", "nvidia-driver-535\n")
        self.run_it(fake, policy("hold nvidia-*"))
        self.assertFalse(any(m.startswith("apt-mark") for m in fake.mutations))

    def test_rc_purge_excludes_bootloader_and_protected_packages(self):
        fake = make_fake()
        fake.on(DPKG_QUERY, "rc \told-a\nrc \tgrub-pc\nrc \tkeep-me\nii \tbash\n")
        fake.on("apt-get --simulate purge old-a", "Purg old-a [1]\n")
        self.run_it(fake, policy("protect keep-me"))
        purge = [m for m in fake.mutations if " purge " in m]
        self.assertEqual(len(purge), 1)
        self.assertTrue(purge[0].endswith("purge old-a"))

    def test_protected_autoremove_is_skipped_not_fatal(self):
        fake = make_fake()
        fake.on("apt-get --simulate autoremove --purge", "Remv linux-image-old [1]\n")
        code, _ = self.run_it(fake, policy("protect linux-image-*"))
        self.assertEqual(code, EXIT_OK)
        self.assertFalse(any("autoremove" in m for m in fake.mutations))

    def test_skip_stage_snap_prune(self):
        fake = make_fake()
        fake.on("snap list --all", SNAP_ALL)
        self.run_it(fake, policy("skip-stage snap-prune"))
        self.assertFalse(any(m.startswith("snap remove") for m in fake.mutations))

    def test_snap_skip_keeps_that_snaps_old_revisions(self):
        fake = make_fake()
        fake.on("snap list --all", SNAP_ALL)
        self.run_it(fake, policy("snap-skip firefox"))
        self.assertNotIn("snap remove firefox --revision=9229", fake.mutations)
        self.assertIn("snap remove core22 --revision=2987", fake.mutations)

    def test_no_snap_option_skips_both_snap_stages(self):
        fake = make_fake(snap=False)  # any snap command would be unscripted and fail
        options = Options(yes=True, skip={"snap-refresh", "snap-prune"})
        code, _ = self.run_it(fake, options=options, snap=False)
        self.assertEqual(code, EXIT_OK)

    def test_unattended_full_upgrade_is_refused_on_a_matching_host(self):
        fake = make_fake()
        fake.on("lspci -nn", "01:00.0 3D controller: NVIDIA Corporation GP102GL [Tesla P40]\n")
        fake.on("nvidia-smi --query-gpu=name --format=csv,noheader", rc=127)
        with self.assertRaises(PolicyBlocked):
            self.run_it(fake, policy('block-unattended-full-if-pci "Tesla P40"'))
        self.assertEqual(fake.mutations, [])

    def test_safe_upgrade_is_allowed_on_a_matching_host(self):
        fake = make_fake()  # lspci is unscripted: it must not even be consulted
        code, _ = self.run_it(
            fake, policy('block-unattended-full-if-pci "Tesla P40"'), Options(yes=True, full=False)
        )
        self.assertEqual(code, EXIT_OK)

    def test_declining_the_upgrade_stops_the_run(self):
        fake = make_fake()
        fake.on("apt-get --simulate full-upgrade", UPGRADE)
        with self.assertRaises(StageFailed):
            self.run_it(fake, options=Options(yes=False), answers=["n"])
        self.assertFalse(any(m.endswith("full-upgrade") for m in fake.mutations))

    def test_reboot_flag_is_reported(self):
        (self.tmp / "reboot-required").write_text("")
        (self.tmp / "reboot-required.pkgs").write_text("linux-image-7.0\n")
        code, _ = self.run_it(make_fake())
        self.assertEqual(code, EXIT_OK)
        self.assertIn("REQUIRED", self.out.getvalue())
        self.assertIn("linux-image-7.0", self.out.getvalue())


class CliTests(unittest.TestCase):
    def run_cli(self, *argv):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            code = cli.main(list(argv))
        return code, err.getvalue()

    def test_json_requires_plan(self):
        code, err = self.run_cli("--json")
        self.assertEqual(code, 2)
        self.assertIn("--plan", err)

    def test_missing_explicit_policy_is_a_usage_error(self):
        code, err = self.run_cli("--plan", "--policy", "/nonexistent/x.policy")
        self.assertEqual(code, 2)
        self.assertIn("not found", err)

    def test_invalid_policy_reports_file_and_line(self):
        import tempfile

        with tempfile.NamedTemporaryFile("w", suffix=".policy") as handle:
            handle.write("hold ok\nbogus rule\n")
            handle.flush()
            code, err = self.run_cli("--plan", "--policy", handle.name)
        self.assertEqual(code, 2)
        self.assertIn(":2:", err)


if __name__ == "__main__":
    unittest.main()
