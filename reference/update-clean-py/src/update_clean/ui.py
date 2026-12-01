# SPDX-License-Identifier: Apache-2.0
"""Terminal presentation: colour, glyphs, tables, headings.

Everything here returns strings; nothing prints. A ``Ui`` is built once per run from the
output stream and the environment, and every screen element is derived from it, so the same
code renders a coloured Unicode view on a terminal, a plain one in a pipe, and an ASCII one on
a console that cannot draw box characters.

Colour honours ``NO_COLOR`` (https://no-color.org), ``--color``, and whether the stream is a
terminal. Only the 16 standard ANSI colours are used, so every terminal theme works.
"""

from __future__ import annotations

import os
import re
import shutil
import textwrap
from dataclasses import dataclass
from typing import IO, Dict, List, Mapping, Optional, Sequence

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")

_SGR: Dict[str, str] = {
    "bold": "1",
    "reverse": "7",
    "red": "31",
    "green": "32",
    "yellow": "33",
    "blue": "34",
    "magenta": "35",
    "cyan": "36",
    "muted": "90",
}

_KIND_COLOUR = {"ok": "green", "bad": "red", "warn": "yellow", "info": "cyan", "muted": "muted"}

_UNICODE: Dict[str, str] = {
    "ok": "✔",
    "bad": "✖",
    "warn": "▲",
    "info": "◆",
    "dot": "●",
    "arrow": "→",
    "rule": "─",
    "bar": "▌",
    "ellipsis": "…",
    "mid": "·",
    "ask": "?",
}
_ASCII: Dict[str, str] = {
    "ok": "+",
    "bad": "x",
    "warn": "!",
    "info": "~",
    "dot": "*",
    "arrow": "->",
    "rule": "-",
    "bar": "|",
    "ellipsis": "...",
    "mid": "-",
    "ask": "?",
}

MIN_WIDTH = 64
MAX_WIDTH = 110
SLACK = 3  # never hide fewer than this many rows: "and 2 more" costs as much as showing them


def _cap(items: Sequence, limit: Optional[int]) -> List:
    """The first ``limit`` items, unless hiding only a few would not save any space."""
    if limit is None or len(items) <= limit + SLACK:
        return list(items)
    return list(items[:limit])


def strip_ansi(text: str) -> str:
    return ANSI_RE.sub("", text)


def visible_len(text: str) -> int:
    return len(strip_ansi(text))


def format_duration(seconds: float) -> str:
    if seconds < 60:
        return "%.1fs" % seconds
    minutes, secs = divmod(int(round(seconds)), 60)
    if minutes < 60:
        return "%dm %02ds" % (minutes, secs)
    hours, minutes = divmod(minutes, 60)
    return "%dh %02dm" % (hours, minutes)


@dataclass
class Column:
    title: str
    align: str = "l"  # "l" or "r"
    style: Optional[str] = None
    flexible: bool = False  # may be shortened with an ellipsis when the table is too wide
    min_width: int = 12  # a flexible column is never shortened below this


@dataclass
class Row:
    cells: Sequence[str]
    style: Optional[str] = None  # overrides the column styles for the whole row
    note: Optional[str] = None  # an explanation printed on its own line under the row


class Ui:
    def __init__(self, color: bool = False, unicode: bool = True, width: int = 100):
        self.color = color
        self.unicode = unicode
        self.width = max(MIN_WIDTH, min(width, MAX_WIDTH))
        self._glyphs = _UNICODE if unicode else _ASCII

    # ------------------------------------------------------------------ construction

    @classmethod
    def plain(cls, width: int = 100) -> "Ui":
        return cls(color=False, unicode=True, width=width)

    @classmethod
    def for_stream(
        cls,
        stream: IO[str],
        color: str = "auto",
        ascii_only: bool = False,
        env: Optional[Mapping[str, str]] = None,
    ) -> "Ui":
        env = os.environ if env is None else env
        term = env.get("TERM", "")
        is_tty = bool(getattr(stream, "isatty", lambda: False)())
        if color == "always":
            use_color = True
        elif color == "never":
            use_color = False
        else:
            use_color = is_tty and term != "dumb" and not env.get("NO_COLOR")
        encoding = (getattr(stream, "encoding", None) or "").lower().replace("-", "")
        use_unicode = (
            not ascii_only
            and not env.get("UPDATE_CLEAN_ASCII")
            and encoding.startswith("utf")
            and term not in ("linux", "dumb")  # the Linux console lacks most of these glyphs
        )
        columns = int(env.get("COLUMNS", "0") or 0) or shutil.get_terminal_size((100, 24)).columns
        return cls(color=use_color, unicode=use_unicode, width=columns)

    # ------------------------------------------------------------------ styling

    def paint(self, text: str, *styles: str) -> str:
        if not self.color or not styles or not text:
            return text
        codes = ";".join(_SGR[s] for s in styles)
        return "\x1b[%sm%s\x1b[0m" % (codes, text)

    def bold(self, text: str) -> str:
        return self.paint(text, "bold")

    def muted(self, text: str) -> str:
        return self.paint(text, "muted")

    def kind(self, text: str, kind: str) -> str:
        return self.paint(text, _KIND_COLOUR[kind])

    def glyph(self, name: str) -> str:
        return self._glyphs[name]

    def icon(self, kind: str) -> str:
        """A coloured status glyph: ok, bad, warn, info or muted."""
        name = "mid" if kind == "muted" else kind
        return self.kind(self.glyph(name), kind)

    def badge(self, text: str, kind: str) -> str:
        """A solid label such as ``BLOCKED``; reverse video on colour, brackets without."""
        if self.color:
            return self.paint(" %s " % text, "bold", "reverse", _KIND_COLOUR[kind])
        return "[ %s ]" % text

    # ------------------------------------------------------------------ layout

    def pad(self, left: str, right: str, indent: int = 1) -> str:
        """``left`` flush left, ``right`` flush right, on one line of the full width."""
        if not right:
            return " " * indent + left
        gap = self.width - indent - visible_len(left) - visible_len(right) - 1
        if gap < 2:
            return " " * indent + left
        return " " * indent + left + " " * gap + right

    def rule(self, indent: int = 1) -> str:
        return " " * indent + self.muted(self.glyph("rule") * (self.width - indent * 2))

    def title_bar(self, title: str, subtitle: str, right: str) -> List[str]:
        left = self.bold(title) + (" " + self.muted(self.glyph("mid") + " ") + subtitle if subtitle else "")
        return [self.pad(left, self.muted(right)), self.rule()]

    def heading(self, title: str, count: Optional[object] = None) -> List[str]:
        label = self.bold(title.upper())
        right = self.muted(str(count)) if count is not None else ""
        return ["", self.pad(label, right), self.rule()]

    def step_heading(self, number: int, total: int, title: str) -> List[str]:
        bar = self.kind(self.glyph("bar"), "info")
        return ["", " %s %s  %s" % (bar, self.muted("%d/%d" % (number, total)), self.bold(title))]

    def line(self, kind: str, text: str, indent: int = 3) -> str:
        """An indented status line: ``   ✔ text``."""
        return " " * indent + self.icon(kind) + " " + text

    def kv(self, pairs: Sequence[Sequence[str]], indent: int = 3) -> List[str]:
        """Aligned ``key   value`` rows. A pair may carry a third item, a kind (ok/bad/warn/...):
        its value is wrapped and then coloured. Long plain values wrap under their own column
        with a hanging indent, so nothing runs past the screen width."""
        if not pairs:
            return []
        key_width = max(len(pair[0]) for pair in pairs)
        room = max(self.width - indent - key_width - 3 - 1, 20)
        lines: List[str] = []
        for pair in pairs:
            key, value = pair[0], pair[1]
            kind = pair[2] if len(pair) > 2 else None
            if "\x1b" in value or visible_len(value) <= room:
                chunks = [value]
            else:
                chunks = textwrap.wrap(value, room, break_long_words=True, break_on_hyphens=False) or [""]
            for index, chunk in enumerate(chunks):
                shown = self.kind(chunk, kind) if kind else chunk
                label = self.muted(key.ljust(key_width)) if index == 0 else " " * key_width
                lines.append(" " * indent + label + "   " + shown)
        return lines

    def stat(self, kind: str, count: int, label: str, note: str = "", indent: int = 3) -> str:
        text = " " * indent + self.icon(kind) + "  " + self.bold(str(count).rjust(4)) + "  " + label
        return text + ("   " + self.muted(note) if note else "")

    # ------------------------------------------------------------------ tables

    def clip(self, text: str, width: int) -> str:
        """Shorten plain ``text`` to ``width`` characters, ending in an ellipsis."""
        if len(text) <= width:
            return text
        return text[: max(width - len(self.glyph("ellipsis")), 1)] + self.glyph("ellipsis")

    _fit = clip

    def table(
        self,
        columns: Sequence[Column],
        rows: Sequence[Row],
        max_rows: Optional[int] = None,
        more_hint: str = "use --verbose for all",
        indent: int = 3,
    ) -> List[str]:
        shown = _cap(rows, max_rows)
        hidden = len(rows) - len(shown)
        widths = [
            max([len(col.title)] + [len(str(row.cells[i])) for row in shown])
            for i, col in enumerate(columns)
        ]
        gap = 2
        budget = self.width - indent - 1 - gap * (len(columns) - 1)
        overflow = sum(widths) - budget
        while overflow > 0:
            # Shorten the widest flexible column a character at a time, so several long columns
            # (a name and two versions) share the loss instead of one being cut to the bone.
            candidates = [i for i, col in enumerate(columns) if col.flexible and widths[i] > col.min_width]
            if not candidates:
                break
            widest = max(candidates, key=lambda i: widths[i])
            widths[widest] -= 1
            overflow -= 1

        last = len(columns) - 1

        def cell(index: int, text: str) -> str:
            col, width = columns[index], widths[index]
            text = self.clip(str(text), width)
            if col.align == "r":
                return text.rjust(width)
            return text if index == last else text.ljust(width)  # no padding after the last column

        def render(row_cells: Sequence[str], style: Optional[str], styles: Sequence[Optional[str]]) -> str:
            texts = [cell(i, text) for i, text in enumerate(row_cells)]
            while len(texts) > 1 and not texts[-1].strip():  # trailing empty cells print nothing
                texts.pop()
            texts[-1] = texts[-1].rstrip()  # and the last visible cell carries no padding
            parts = []
            for i, text in enumerate(texts):
                chosen = style or styles[i]
                parts.append(self.paint(text, *chosen.split()) if text and chosen else text)
            return " " * indent + (" " * gap).join(parts)

        none: List[Optional[str]] = [None] * len(columns)
        lines = [render([c.title.upper() for c in columns], "muted", none)]
        note_indent = indent + widths[0] + gap  # notes line up under the second column
        for row in shown:
            lines.append(render(row.cells, row.style, [col.style for col in columns]))
            if row.note:
                text = self.glyph("arrow") + " " + row.note
                lines.append(" " * note_indent + (self.paint(text, *row.style.split()) if row.style else text))
        if hidden > 0:
            lines.append(
                " " * indent
                + self.muted("%s and %d more (%s)" % (self.glyph("ellipsis"), hidden, more_hint))
            )
        return lines

    def columns(
        self,
        items: Sequence[str],
        max_items: Optional[int] = None,
        more_hint: str = "use --verbose for all",
        indent: int = 3,
        style: Optional[str] = None,
    ) -> List[str]:
        """Pack short items into as many aligned columns as fit the width."""
        shown = _cap(items, max_items)
        hidden = len(items) - len(shown)
        if not shown:
            return []
        cell = max(len(item) for item in shown) + 2
        per_row = max((self.width - indent - 1) // cell, 1)
        lines = []
        for start in range(0, len(shown), per_row):
            chunk = shown[start : start + per_row]
            text = "".join(item.ljust(cell) for item in chunk).rstrip()
            lines.append(" " * indent + (self.paint(text, *style.split()) if style else text))
        if hidden > 0:
            lines.append(
                " " * indent
                + self.muted("%s and %d more (%s)" % (self.glyph("ellipsis"), hidden, more_hint))
            )
        return lines
