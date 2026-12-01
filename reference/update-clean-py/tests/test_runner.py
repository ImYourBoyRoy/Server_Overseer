# SPDX-License-Identifier: Apache-2.0
import io
import unittest

import support  # noqa: F401
from update_clean.errors import StageFailed
from update_clean.logs import Logger
from update_clean.runner import MutationInPlanMode, Runner


class RunnerTests(unittest.TestCase):
    def setUp(self):
        self.out = io.StringIO()
        self.runner = Runner(Logger(None, stream=self.out))

    def test_capture_returns_stdout_stderr_and_code(self):
        result = self.runner.capture(["sh", "-c", "echo out; echo err >&2; exit 3"])
        self.assertEqual((result.stdout, result.stderr, result.returncode), ("out\n", "err\n", 3))

    def test_capture_of_a_missing_command_is_127_not_an_exception(self):
        result = self.runner.capture(["definitely-not-a-command-xyz"])
        self.assertEqual(result.returncode, 127)

    def test_capture_forces_the_c_locale(self):
        self.assertEqual(self.runner.capture(["sh", "-c", "printf %s \"$LC_ALL\""]).stdout, "C")

    def test_mutate_streams_output_including_unterminated_prompts(self):
        # dpkg/apt prompts end without a newline; they must reach the log immediately.
        self.runner.mutate(["sh", "-c", "printf 'Continue? [y/N] '"])
        self.assertIn("$ sh -c", self.out.getvalue())  # the command is echoed
        self.assertIn("Continue? [y/N] ", self.out.getvalue())

    def test_mutate_merges_stderr_into_the_stream(self):
        self.runner.mutate(["sh", "-c", "echo to-stderr >&2"])
        self.assertIn("to-stderr", self.out.getvalue())

    def test_mutate_raises_on_failure_unless_check_is_false(self):
        with self.assertRaises(StageFailed):
            self.runner.mutate(["sh", "-c", "exit 5"])
        self.assertEqual(self.runner.mutate(["sh", "-c", "exit 5"], check=False), 5)

    def test_mutate_of_a_missing_command_fails_cleanly(self):
        with self.assertRaises(StageFailed):
            self.runner.mutate(["definitely-not-a-command-xyz"])

    def test_plan_mode_refuses_mutation_before_running_anything(self):
        runner = Runner(Logger(None, stream=self.out), plan_only=True)
        with self.assertRaises(MutationInPlanMode):
            runner.mutate(["sh", "-c", "echo should-not-run"])
        self.assertNotIn("should-not-run", self.out.getvalue())
        self.assertEqual(runner.capture(["sh", "-c", "echo fine"]).stdout, "fine\n")  # reads still work


if __name__ == "__main__":
    unittest.main()
