# SPDX-License-Identifier: Apache-2.0
import io
import json
import re
import tempfile
import unittest
from pathlib import Path

import support  # noqa: F401
from support import ContextCase, make_fake
from test_integration import SNAP_ALL, UPGRADE, IntegrationCase
from stubhost import healthy_host
from update_clean.apply import run_apply
from update_clean.context import APT_YES_OPTIONS
from update_clean.logs import Logger
from update_clean.plan import build_plan
from update_clean.policy import parse_policy
from update_clean.render import failure_lines, render_plan, result_lines
from update_clean.runner import APT_YES_BOILERPLATE, Runner
from update_clean.ui import Ui, strip_ansi

ANSI = re.compile(r"\x1b\[")
VIOLATING = "Inst linux-image-generic [6.8.0.51] (6.11.0.25 repo [amd64])\nRemv old-kernel [1.0]\nInst curl [1] (2 r)\n"


class RunnerOutputTests(unittest.TestCase):
    def runner(self, ui=None):
        out = io.StringIO()
        return Runner(Logger(None, stream=out), ui=ui), out

    def test_child_output_is_indented_and_prompts_appear_without_a_newline(self):
        runner, out = self.runner()
        runner.mutate(["sh", "-c", "printf 'one\\ntwo\\nContinue? [y/N] '"])
        lines = out.getvalue().splitlines()
        self.assertIn("     one", lines)
        self.assertIn("     two", lines)
        self.assertTrue(out.getvalue().endswith("     Continue? [y/N] "))  # shown at once, indented

    def test_a_carriage_return_progress_line_is_indented_each_time(self):
        runner, out = self.runner()
        runner.mutate(["sh", "-c", "printf 'a 10%%\\ra 90%%\\n'"])
        self.assertEqual(out.getvalue().count("     a "), 2)

    def test_multibyte_characters_split_across_reads_survive(self):
        runner, out = self.runner()
        runner.mutate(["sh", "-c", "printf '\\342\\234'; sleep 0.2; printf '\\224 done\\n'"])
        self.assertIn("✔ done", out.getvalue())

    def test_the_command_echo_compacts_apt_boilerplate_on_screen_but_not_in_the_log(self):
        with tempfile.TemporaryDirectory() as tmp:
            log_path = Path(tmp) / "x.log"
            out = io.StringIO()
            runner = Runner(Logger(log_path, stream=out))
            runner.mutate(["sh", "-c", "exit 0", "-y", "-o", "Dpkg::Options::=--force-confdef",
                           "-o", "Dpkg::Options::=--force-confold"])
            self.assertIn("-y …", out.getvalue())
            self.assertNotIn("force-confdef", out.getvalue())
            self.assertIn("--force-confdef", log_path.read_text())

    def test_the_compacted_boilerplate_matches_the_real_apt_options(self):
        self.assertEqual(APT_YES_BOILERPLATE, " ".join(APT_YES_OPTIONS))

    def test_echo_false_keeps_the_command_in_the_log_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            log_path = Path(tmp) / "x.log"
            out = io.StringIO()
            Runner(Logger(log_path, stream=out)).mutate(["true"], echo=False)
            self.assertEqual(out.getvalue(), "")
            self.assertIn("$ true", log_path.read_text())

    def test_a_long_command_is_clipped_to_the_screen_width(self):
        runner, out = self.runner(Ui.plain(width=64))
        runner.mutate(["true"] + ["x" * 20] * 10)
        shown = out.getvalue().splitlines()[0]
        self.assertLessEqual(len(shown), 64)
        self.assertTrue(shown.endswith("…"))


class PlanScreenTests(ContextCase):
    def render(self, fake, policy_text="", ui=None, verbose=False, **kw):
        policy = parse_policy(policy_text, "t", "h") if policy_text else None
        report = build_plan(self.context(fake, policy, **kw))
        return render_plan(report, ui or Ui.plain(), verbose)

    def test_a_clean_host_says_up_to_date_and_hides_empty_sections(self):
        text = self.render(make_fake(plan_only=True))
        self.assertIn("UP TO DATE", text)
        self.assertIn("exit 0", text)
        self.assertNotIn("PACKAGE CHANGES", text)  # no empty "none" sections
        self.assertIn("OVERVIEW", text)

    def test_violations_are_listed_with_the_fix_and_the_offender_leads_the_table(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate full-upgrade", VIOLATING)
        text = self.render(fake, "limit linux-image-generic < 6.9")
        self.assertIn("BLOCKED", text)
        self.assertIn("POLICY VIOLATIONS", text)
        self.assertIn("add the rule: hold linux-image-generic", text)
        rows = [line for line in text.splitlines() if line.strip().startswith(("upgrade", "remove"))]
        self.assertIn("linux-image-generic", rows[0])  # worst news first
        self.assertIn("remove", rows[1])  # then removals
        self.assertIn("outside limit < 6.9", text)

    def test_ascii_mode_is_pure_ascii(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate full-upgrade", VIOLATING)
        self.render(fake, "limit linux-image-generic < 6.9", Ui(color=False, unicode=False, width=100)).encode("ascii")

    def test_colour_output_has_codes_and_strips_back_to_the_plain_text(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate full-upgrade", VIOLATING)
        plain = self.render(fake, "limit linux-image-generic < 6.9")
        fake2 = make_fake(plan_only=True)
        fake2.on("apt-get --simulate full-upgrade", VIOLATING)
        colour = self.render(fake2, "limit linux-image-generic < 6.9", Ui(color=True, unicode=True, width=100))
        self.assertTrue(ANSI.search(colour))

        def squash(text):  # plain mode brackets the badge, colour mode pads it: compare the words
            return re.sub(r"\s+", " ", text.replace("[ BLOCKED ]", "BLOCKED").strip())

        self.assertEqual(squash(strip_ansi(colour).replace(" BLOCKED ", "BLOCKED")), squash(plain))

    def test_long_lists_are_capped_unless_verbose(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate full-upgrade", "".join("Inst p%d [1] (2 r)\n" % i for i in range(60)))
        capped = self.render(fake)
        self.assertIn("and 40 more", capped)
        self.assertIn("--verbose", capped)
        self.assertNotIn("and 40 more", self.render(fake, verbose=True))

    def test_no_line_exceeds_the_width(self):
        fake = make_fake(plan_only=True)
        fake.on("apt-get --simulate full-upgrade", "Inst " + "p" * 60 + " [1.0] (2.0 r)\n" * 3)
        for width in (64, 80, 100):
            text = self.render(fake, ui=Ui.plain(width=width))
            self.assertTrue(all(len(line) <= width for line in text.splitlines()), width)


class ResultScreenTests(ContextCase):
    def test_success_block(self):
        fake = make_fake()
        fake.on("snap list --all", SNAP_ALL)
        ctx = self.context(fake)
        ctx.log_path = Path("/var/log/update-clean/x.log")
        run_apply(ctx)
        text = self.out.getvalue()
        self.assertIn("DONE", text)
        self.assertIn("maintenance completed successfully", text)
        self.assertRegex(text, r"Problems\s+none")
        self.assertRegex(text, r"Reboot\s+not required")
        self.assertIn("/var/log/update-clean/x.log", text)

    def test_problems_are_listed_one_per_line(self):
        ctx = self.context(make_fake())
        ctx.problems += ["first problem", "second problem"]
        text = "\n".join(result_lines(ctx.ui, ctx, 4, 12.0))
        self.assertIn("FINISHED WITH PROBLEMS", text)
        self.assertIn("2 problems", text)
        self.assertRegex(text, r"Problems\s+first problem\n\s+second problem")

    def test_failure_block_names_the_kind_of_stop(self):
        ui = Ui.plain()
        self.assertIn("BLOCKED", "\n".join(failure_lines(ui, "nope", 3, Path("/l"))))
        self.assertIn("BUSY", "\n".join(failure_lines(ui, "nope", 75, None)))
        failed = "\n".join(failure_lines(ui, "boom\nmore detail", 1, Path("/l")))
        self.assertIn("FAILED", failed)
        self.assertIn("boom", failed)
        self.assertIn("more detail", failed)
        self.assertIn("exit 1", failed)

    def test_a_long_reason_wraps_and_keeps_the_exit_code_on_the_badge_line(self):
        ui = Ui.plain(width=80)
        lines = failure_lines(ui, "word " * 60, 3, Path("/var/log/x.log"))
        self.assertTrue(all(len(line) <= 80 for line in lines), [len(line) for line in lines])
        badge_line = next(line for line in lines if "BLOCKED" in line)
        self.assertTrue(badge_line.endswith("exit 3"))


class EndToEndDisplayTests(IntegrationCase):
    def test_the_log_file_never_contains_colour_codes_even_when_the_screen_does(self):
        host = healthy_host(self.root, upgrade=UPGRADE, snap_all=SNAP_ALL)
        code, out, _ = self.apply(host, "--color", "always")
        self.assertEqual(code, 0, out)
        self.assertTrue(ANSI.search(out), "the screen should be coloured")
        (log,) = self.logs.glob("*.log")
        self.assertFalse(ANSI.search(log.read_text()), "the log must stay plain text")
        self.assertIn("DONE", log.read_text())

    def test_colour_never_and_ascii_produce_clean_plain_output(self):
        host = healthy_host(self.root, upgrade=UPGRADE, snap_all=SNAP_ALL)
        code, out, _ = self.apply(host, "--color", "never", "--ascii")
        self.assertEqual(code, 0, out)
        self.assertFalse(ANSI.search(out))
        out.encode("ascii")  # nothing outside ASCII

    def test_piped_output_is_plain_by_default(self):
        host = healthy_host(self.root, upgrade=UPGRADE, snap_all=SNAP_ALL)
        code, out, _ = self.run_cli(host, "--plan", root=False)  # StringIO is not a terminal
        self.assertEqual(code, 10)
        self.assertFalse(ANSI.search(out))

    def test_json_is_never_styled(self):
        host = healthy_host(self.root, upgrade=UPGRADE, snap_all=SNAP_ALL)
        code, out, _ = self.run_cli(host, "--plan", "--json", "--color", "always", root=False)
        self.assertEqual(code, 10)
        json.loads(out)

    def test_a_blocked_run_shows_the_blocked_block_and_the_hint(self):
        host = healthy_host(self.root, upgrade="Inst foo [1.0] (9.0 repo [amd64])\n")
        policy = self.root / "p.policy"
        policy.write_text("limit foo < 2\n")
        policy.chmod(0o644)
        code, out, _ = self.apply(host, "--no-snap", "--policy", str(policy))
        self.assertEqual(code, 3)
        self.assertIn("BLOCKED", out)
        self.assertIn("exit 3", out)
        self.assertIn("add the rule: hold foo", out)


if __name__ == "__main__":
    unittest.main()
