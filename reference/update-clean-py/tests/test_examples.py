# SPDX-License-Identifier: Apache-2.0
import os
import stat
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HOOKS = sorted((ROOT / "examples" / "hooks").glob("*/*"))


class ExampleHookTests(unittest.TestCase):
    def test_examples_exist(self):
        self.assertTrue(HOOKS)

    def test_every_example_hook_is_executable_has_a_shebang_and_parses(self):
        for hook in HOOKS:
            with self.subTest(hook=str(hook.relative_to(ROOT))):
                self.assertTrue(os.stat(hook).st_mode & stat.S_IXUSR)
                self.assertTrue(hook.read_text().startswith("#!/bin/sh\n"))
                self.assertEqual(subprocess.run(["sh", "-n", str(hook)]).returncode, 0)

    def test_the_example_hooks_run_cleanly_with_the_documented_environment(self):
        env = dict(os.environ, UPDATE_CLEAN_ACTION="services", UPDATE_CLEAN_PHASE="pre",
                   UPDATE_CLEAN_SERVICES="ssh.service", UPDATE_CLEAN_TIMEOUT="60", UPDATE_CLEAN_HOST="h")
        for hook in HOOKS:
            with self.subTest(hook=str(hook.relative_to(ROOT))):
                done = subprocess.run([str(hook)], env=env, capture_output=True, text=True)
                self.assertEqual(done.returncode, 0, done.stderr)

    def test_the_documented_environment_variables_are_the_ones_the_program_sets(self):
        source = (ROOT / "src" / "update_clean" / "restart.py").read_text()
        doc = (ROOT / "docs" / "RESTARTS.md").read_text()
        for name in ("UPDATE_CLEAN_ACTION", "UPDATE_CLEAN_PHASE", "UPDATE_CLEAN_SERVICES",
                     "UPDATE_CLEAN_TIMEOUT", "UPDATE_CLEAN_HOST"):
            self.assertIn(name, source)
            self.assertIn(name, doc)


if __name__ == "__main__":
    unittest.main()
