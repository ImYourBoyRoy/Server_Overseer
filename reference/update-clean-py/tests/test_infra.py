# SPDX-License-Identifier: Apache-2.0
import io
import os
import stat
import tempfile
import time
import unittest
from datetime import datetime
from pathlib import Path

import support  # noqa: F401
from update_clean.apt import parse_simulation
from update_clean.errors import LockHeld
from update_clean.guards import check_plan
from update_clean.lock import exclusive_lock
from update_clean.logs import Logger, default_log_dir, new_log_path, rotate_logs
from update_clean.policy import parse_policy
from support import FakeRunner, HAS_DPKG


@unittest.skipUnless(HAS_DPKG, "dpkg is required for version comparison")
class GuardTests(unittest.TestCase):
    def violations(self, policy_text, simulation):
        policy = parse_policy(policy_text, "t", "h")
        return check_plan(policy, "upgrade", parse_simulation(simulation), FakeRunner())

    def test_limit_blocks_a_version_outside_the_range(self):
        found = self.violations(
            "limit linux-image-generic < 7.1",
            "Inst linux-image-generic [7.0.0.1] (7.2.0.1 repo [amd64])\n",
        )
        self.assertEqual([v.kind for v in found], ["limit"])
        self.assertIn("7.2.0.1", found[0].detail)

    def test_limit_allows_a_version_inside_the_range(self):
        self.assertEqual(
            self.violations("limit foo < 2.0", "Inst foo [1.0] (1.9 repo [amd64])\n"), []
        )

    def test_limit_uses_debian_ordering_not_string_ordering(self):
        # As strings "9" > "10"; as Debian versions 9 < 10.
        self.assertEqual(self.violations("limit foo < 10", "Inst foo [8] (9 repo [amd64])\n"), [])

    def test_glob_limit_applies_to_new_installs_too(self):
        found = self.violations(
            "limit nvidia-driver-* >= 580", "Inst nvidia-driver-535 (535.1 repo [amd64])\n"
        )
        self.assertEqual(len(found), 1)

    def test_protected_package_removal_is_a_violation(self):
        found = self.violations("protect linux-image-*", "Remv linux-image-6.8 [6.8]\n")
        self.assertEqual([v.kind for v in found], ["protected-removal"])

    def test_a_limit_hint_for_a_new_install_does_not_talk_about_a_current_version(self):
        new = self.violations("limit nvidia-driver-* < 581", "Inst nvidia-driver-590-server (590.1 repo [amd64])\n")[0]
        self.assertTrue(new.new_install)
        self.assertIn("what pulls it in", new.hint())
        self.assertIn("rdepends nvidia-driver-590-server", new.hint())
        self.assertNotIn("current version", new.hint())
        upgrade = self.violations(
            "limit nvidia-driver-* < 581", "Inst nvidia-driver-580-server [580.1] (590.1 repo [amd64])\n")[0]
        self.assertFalse(upgrade.new_install)
        self.assertIn("add the rule: hold nvidia-driver-580-server", upgrade.hint())

    def test_forbid_blocks_a_new_install_but_not_an_upgrade_of_an_installed_package(self):
        policy_text = "forbid nvidia-*-open"
        blocked = self.violations(policy_text, "Inst nvidia-driver-580-open (580.1 repo [amd64])\n")
        self.assertEqual([v.kind for v in blocked], ["forbidden-install"])
        self.assertIn("rdepends", blocked[0].hint())
        self.assertEqual(
            self.violations(policy_text, "Inst nvidia-driver-580-open [580.0] (580.1 repo [amd64])\n"), []
        )

    def test_forbid_globs_do_not_catch_the_opencl_packages(self):
        policy_text = "forbid nvidia-open nvidia-*-open nvidia-*-open-*"
        for name in ("nvidia-opencl-icd-580-server", "nvidia-driver-580-server", "nvidia-utils-580"):
            with self.subTest(package=name):
                self.assertEqual(self.violations(policy_text, "Inst %s (1 r)\n" % name), [])

    def test_unrelated_packages_are_ignored(self):
        self.assertEqual(
            self.violations("limit foo < 1\nprotect bar", "Inst baz [1] (9 repo)\nRemv qux [1]\n"), []
        )


class LogTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = Path(self._tmp.name)

    def make(self, name, age_days=0.0):
        path = self.dir / name
        path.write_text("x")
        mtime = time.time() - age_days * 86400
        os.utime(path, (mtime, mtime))
        return path

    def test_keep_counts_the_current_log(self):
        current = self.make("20260101-000000-1.log")
        old = [self.make("20250101-00000%d-1.log" % i, age_days=10 + i) for i in range(5)]
        removed = rotate_logs(self.dir, keep=3, max_age_days=None, current=current)
        self.assertEqual(len(removed), 3)
        self.assertTrue(current.exists())
        self.assertTrue(old[0].exists() and old[1].exists())  # the two newest others survive

    def test_age_limit(self):
        current = self.make("20260101-000000-1.log")
        stale = self.make("20240101-000000.abc123.log", age_days=100)
        fresh = self.make("20260101-000001.abc123.log", age_days=1)
        rotate_logs(self.dir, keep=None, max_age_days=90, current=current)
        self.assertFalse(stale.exists())
        self.assertTrue(fresh.exists() and current.exists())

    def test_foreign_files_are_never_touched(self):
        current = self.make("20260101-000000-1.log")
        foreign = [self.make("notes.log", 500), self.make("keep.txt", 500), self.make("2026.log", 500)]
        rotate_logs(self.dir, keep=1, max_age_days=1, current=current)
        self.assertTrue(all(p.exists() for p in foreign))

    def test_missing_directory_is_fine(self):
        self.assertEqual(rotate_logs(self.dir / "absent", 5, 5), [])

    def test_log_file_is_private_and_tees(self):
        path = new_log_path(self.dir / "logs", datetime(2026, 1, 2, 3, 4, 5))
        stream = io.StringIO()
        log = Logger(path, stream=stream)
        log.info("hello")
        log.close()
        self.assertEqual(path.read_text(), "hello\n")
        self.assertEqual(stream.getvalue(), "hello\n")
        self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
        self.assertTrue(path.name.startswith("20260102-030405-"))

    def test_default_log_dir(self):
        self.assertEqual(default_log_dir(0, {}), Path("/var/log/update-clean"))
        self.assertEqual(
            default_log_dir(1000, {"XDG_STATE_HOME": "/s"}), Path("/s/update-clean")
        )
        self.assertEqual(default_log_dir(0, {"UPDATE_CLEAN_LOG_DIR": "/x"}), Path("/x"))


class LockTests(unittest.TestCase):
    def test_second_holder_is_refused_then_allowed_after_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "lock"
            with exclusive_lock(path):
                self.assertEqual(path.read_text().strip(), str(os.getpid()))
                with self.assertRaises(LockHeld) as ctx:
                    with exclusive_lock(path):
                        self.fail("second lock must not be granted")
                self.assertIn(str(os.getpid()), str(ctx.exception))
            with exclusive_lock(path):
                pass  # released: acquirable again


if __name__ == "__main__":
    unittest.main()
