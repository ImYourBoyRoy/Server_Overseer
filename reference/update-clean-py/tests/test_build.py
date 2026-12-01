# SPDX-License-Identifier: Apache-2.0
import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def load_builder():
    spec = importlib.util.spec_from_file_location("build_pyz", ROOT / "scripts" / "build_pyz.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class ExitCodeTests(unittest.TestCase):
    """The exit code is the tool's public contract; every way of running it must keep it."""

    def run_it(self, *command):
        env = dict(os.environ, PYTHONPATH=str(ROOT / "src"))
        return subprocess.run(list(command), capture_output=True, text=True, cwd=str(ROOT), env=env)

    def test_module_entry_point_propagates_exit_code(self):
        done = self.run_it(sys.executable, "-m", "update_clean", "--json")
        self.assertEqual(done.returncode, 2)  # usage error: --json without --plan
        self.assertIn("--plan", done.stderr)

    def test_zipapp_propagates_exit_code(self):
        # Regression: zipapp's generated __main__ dropped main()'s return value (always 0).
        with tempfile.TemporaryDirectory() as tmp:
            pyz = Path(tmp) / "update-clean"
            load_builder().build(pyz)
            done = self.run_it(sys.executable, str(pyz), "--json")
            self.assertEqual(done.returncode, 2)
            version = self.run_it(sys.executable, str(pyz), "--version")
            self.assertEqual(version.returncode, 0)
            self.assertTrue(version.stdout.startswith("update-clean "))

    def test_zipapp_build_is_reproducible(self):
        builder = load_builder()
        with tempfile.TemporaryDirectory() as tmp:
            first = builder.build(Path(tmp) / "one")
            second = builder.build(Path(tmp) / "two")
            self.assertEqual(first, second)


if __name__ == "__main__":
    unittest.main()
