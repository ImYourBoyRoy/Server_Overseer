# SPDX-License-Identifier: Apache-2.0
import io
import unittest

import support  # noqa: F401
from update_clean.ui import Column, Row, Ui, format_duration, strip_ansi, visible_len


class FakeStream(io.StringIO):
    def __init__(self, tty=False, encoding="utf-8"):
        super().__init__()
        self._tty = tty
        self._encoding = encoding

    def isatty(self):
        return self._tty

    @property
    def encoding(self):
        return self._encoding


class StreamDetectionTests(unittest.TestCase):
    def ui(self, tty=True, encoding="utf-8", color="auto", ascii_only=False, **env):
        env.setdefault("TERM", "xterm-256color")
        return Ui.for_stream(FakeStream(tty, encoding), color, ascii_only, env)

    def test_colour_on_for_a_terminal(self):
        self.assertTrue(self.ui().color)

    def test_colour_off_when_piped(self):
        self.assertFalse(self.ui(tty=False).color)

    def test_no_color_environment_variable_wins_over_auto(self):
        self.assertFalse(self.ui(NO_COLOR="1").color)

    def test_empty_no_color_is_ignored_per_the_spec(self):
        self.assertTrue(self.ui(NO_COLOR="").color)

    def test_dumb_terminal_gets_no_colour(self):
        self.assertFalse(self.ui(TERM="dumb").color)

    def test_color_always_and_never_override_detection(self):
        self.assertTrue(self.ui(tty=False, color="always").color)
        self.assertFalse(self.ui(color="never").color)

    def test_unicode_needs_a_utf8_stream_and_a_capable_terminal(self):
        self.assertTrue(self.ui().unicode)
        self.assertFalse(self.ui(encoding="ascii").unicode)
        self.assertFalse(self.ui(TERM="linux").unicode)
        self.assertFalse(self.ui(ascii_only=True).unicode)
        self.assertFalse(self.ui(UPDATE_CLEAN_ASCII="1").unicode)

    def test_width_comes_from_columns_and_is_clamped(self):
        self.assertEqual(self.ui(COLUMNS="90").width, 90)
        self.assertEqual(self.ui(COLUMNS="300").width, 110)
        self.assertEqual(self.ui(COLUMNS="20").width, 64)


class StylingTests(unittest.TestCase):
    def test_plain_ui_adds_no_escape_codes(self):
        ui = Ui.plain()
        self.assertEqual(ui.bold("x"), "x")
        self.assertEqual(ui.icon("ok"), "✔")
        self.assertEqual(ui.badge("BLOCKED", "bad"), "[ BLOCKED ]")

    def test_colour_ui_wraps_and_strip_ansi_removes_it(self):
        ui = Ui(color=True)
        painted = ui.kind("done", "ok")
        self.assertEqual(painted, "\x1b[32mdone\x1b[0m")
        self.assertEqual(strip_ansi(painted), "done")
        self.assertEqual(visible_len(painted), 4)
        self.assertIn("\x1b[1;7;31m BLOCKED \x1b[0m", ui.badge("BLOCKED", "bad"))

    def test_ascii_fallback_uses_only_ascii(self):
        ui = Ui(color=False, unicode=False, width=80)
        text = "\n".join(
            ui.title_bar("update-clean", "plan", "host")
            + ui.heading("Overview", 3)
            + ui.step_heading(1, 3, "Step")
            + [ui.line("ok", "fine"), ui.stat("warn", 3, "things"), ui.rule()]
        )
        text.encode("ascii")  # raises if any glyph leaked through

    def test_format_duration(self):
        self.assertEqual(format_duration(0.04), "0.0s")
        self.assertEqual(format_duration(12.34), "12.3s")
        self.assertEqual(format_duration(282), "4m 42s")
        self.assertEqual(format_duration(3 * 3600 + 120), "3h 02m")


class LayoutTests(unittest.TestCase):
    def test_pad_without_right_text_leaves_no_trailing_spaces(self):
        self.assertEqual(Ui.plain().pad("left", ""), " left")
        self.assertEqual(Ui.plain().heading("Overview")[1], " OVERVIEW")

    def test_pad_puts_the_right_text_flush_with_the_rule(self):
        ui = Ui.plain(width=80)
        line = ui.pad("left", "right")
        self.assertEqual(len(line), 79)  # one space of margin on each side
        self.assertTrue(line.startswith(" left"))
        self.assertTrue(line.endswith("right"))

    def test_pad_alignment_ignores_colour_codes(self):
        plain, colour = Ui.plain(width=80), Ui(color=True, width=80)
        self.assertEqual(
            visible_len(colour.pad(colour.bold("left"), colour.muted("right"))),
            visible_len(plain.pad("left", "right")),
        )

    def test_title_bar_is_two_lines_and_rule_matches_width(self):
        ui = Ui.plain(width=80)
        bar, rule = ui.title_bar("update-clean 3.0", "plan", "gpu-01")
        self.assertIn("update-clean 3.0", bar)
        self.assertEqual(len(rule), 79)

    def test_heading_shows_count_flush_right(self):
        lines = Ui.plain(width=80).heading("Package changes", 12)
        self.assertEqual(lines[0], "")
        self.assertIn("PACKAGE CHANGES", lines[1])
        self.assertTrue(lines[1].endswith("12"))

    def test_kv_aligns_values(self):
        lines = Ui.plain().kv([("Policy", "/etc/p"), ("Mode", "plan")])
        self.assertEqual(lines[0].index("/etc/p"), lines[1].index("plan"))

    def test_long_values_wrap_under_their_own_column(self):
        ui = Ui.plain(width=64)
        text = "word " * 30
        lines = ui.kv([("Note", text.strip()), ("Short", "x")])
        self.assertTrue(all(len(line) <= 64 for line in lines), [len(l) for l in lines])
        self.assertGreater(len(lines), 3)
        first, second = lines[0], lines[1]
        self.assertEqual(second.index("word"), first.index("word"))  # hanging indent lines up
        self.assertTrue(second.lstrip().startswith("word"))  # the key is not repeated

    def test_a_third_item_colours_each_wrapped_line(self):
        ui = Ui(color=True, width=64)
        lines = ui.kv([("Not safe", "a long blocker " * 8, "bad")])
        self.assertGreater(len(lines), 1)
        self.assertTrue(all("\x1b[31m" in line for line in lines))
        self.assertTrue(all(visible_len(line) <= 64 for line in lines))

    def test_stat_right_aligns_counts(self):
        ui = Ui.plain()
        self.assertEqual(ui.stat("ok", 0, "a").index("a"), ui.stat("warn", 123, "b").index("b"))


class TableTests(unittest.TestCase):
    COLS = [Column("package", flexible=True), Column("from"), Column("to")]

    def test_columns_are_aligned_and_header_is_uppercase(self):
        ui = Ui.plain()
        lines = ui.table(self.COLS, [Row(["a", "1.0", "2.0"]), Row(["longer-name", "10.0", "11.0"])])
        self.assertIn("PACKAGE", lines[0])
        self.assertEqual(lines[1].index("1.0"), lines[2].index("10.0"))

    def test_rows_beyond_the_cap_are_summarised(self):
        ui = Ui.plain()
        rows = [Row(["p%d" % i, "1", "2"]) for i in range(30)]
        lines = ui.table(self.COLS, rows, max_rows=5)
        self.assertEqual(len(lines), 1 + 5 + 1)
        self.assertIn("and 25 more", lines[-1])
        self.assertEqual(len(ui.table(self.COLS, rows)), 31)  # no cap, no summary

    def test_hiding_only_a_few_rows_is_pointless_so_they_are_shown(self):
        ui = Ui.plain()
        rows = [Row(["p%d" % i, "1", "2"]) for i in range(8)]
        lines = ui.table(self.COLS, rows, max_rows=5)  # 3 would be hidden: not worth a summary line
        self.assertEqual(len(lines), 1 + 8)
        self.assertNotIn("more", lines[-1])

    def test_a_flexible_column_is_shortened_to_fit_the_width(self):
        ui = Ui.plain(width=64)
        rows = [Row(["x" * 80, "1.0", "2.0"])]
        lines = ui.table(self.COLS, rows)
        self.assertTrue(all(len(line) <= 64 for line in lines), lines)
        self.assertIn("…", lines[1])

    def test_several_long_columns_share_the_shortening(self):
        ui = Ui.plain(width=80)
        cols = [Column("name", flexible=True, min_width=10), Column("one", flexible=True, min_width=10),
                Column("two", flexible=True, min_width=10)]
        lines = ui.table(cols, [Row(["n" * 40, "a" * 40, "b" * 40])])
        self.assertTrue(all(len(line) <= 80 for line in lines), lines)
        cells = lines[1].split()
        self.assertEqual(len(cells), 3)
        # none is cut to its minimum while the others stay whole: the loss is spread
        self.assertTrue(all(len(c) > 14 for c in cells), cells)
        self.assertLess(max(map(len, cells)) - min(map(len, cells)), 3)

    def test_a_flexible_column_never_goes_below_its_minimum(self):
        ui = Ui.plain(width=64)
        cols = [Column("a", flexible=True, min_width=30), Column("b", flexible=True, min_width=30)]
        lines = ui.table(cols, [Row(["x" * 50, "y" * 50])])
        self.assertTrue(all(len(c) >= 30 for c in lines[1].split()), lines[1])

    def test_row_style_applies_to_the_whole_row(self):
        ui = Ui(color=True)
        lines = ui.table(self.COLS, [Row(["a", "1", "2"], style="red")])
        self.assertTrue(lines[1].lstrip().startswith("\x1b[31m"))

    def test_right_aligned_column(self):
        ui = Ui.plain()
        lines = ui.table([Column("n", align="r")], [Row(["1"]), Row(["100"])])
        self.assertTrue(lines[1].endswith("  1"))


class ColumnPackingTests(unittest.TestCase):
    def test_items_are_packed_across_the_width(self):
        ui = Ui.plain(width=64)
        lines = ui.columns(["core20 r2922", "core22 r2987", "firefox r9229", "snapd r28254"] * 3)
        self.assertGreater(len(lines), 1)
        self.assertLess(len(lines), 12)  # packed, not one per line
        self.assertTrue(all(len(line) <= 64 for line in lines))

    def test_cap_and_empty(self):
        ui = Ui.plain()
        self.assertEqual(ui.columns([]), [])
        lines = ui.columns(["item%d" % i for i in range(100)], max_items=10)
        self.assertIn("and 90 more", lines[-1])


if __name__ == "__main__":
    unittest.main()
