# SPDX-License-Identifier: Apache-2.0
"""Run log (tee to terminal + file) and log rotation."""

from __future__ import annotations

import json
import os
import re
import sys
import time
from datetime import datetime
from pathlib import Path
from typing import IO, List, Optional

from update_clean.ui import strip_ansi

DEFAULT_KEEP = 30
DEFAULT_MAX_AGE_DAYS = 90
ENV_LOG_DIR = "UPDATE_CLEAN_LOG_DIR"

# Matches this tool's names and the v2 Bash names (YYYYmmdd-HHMMSS[.xxxxxx|-pid].log),
# so rotation never touches a file that is not ours.
LOG_NAME_RE = re.compile(r"^\d{8}-\d{6}([.-][A-Za-z0-9_]+)?\.log$")


SUMMARY_LATEST = "last-run.json"


def _write_private(path: Path, text: str) -> None:
    """Write ``text`` to ``path`` atomically with mode 0600."""
    tmp = path.with_name("." + path.name + ".tmp")
    fd = os.open(str(tmp), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as handle:
        handle.write(text)
    os.replace(str(tmp), str(path))


def write_summary(log_path: Path, data: dict, latest: str = SUMMARY_LATEST) -> Path:
    """Write the run summary next to its log, and refresh ``latest`` (``last-run.json`` by default)
    beside both. That file is the stable path a monitoring agent can poll."""
    text = json.dumps(data, indent=2, sort_keys=True) + "\n"
    sibling = log_path.with_suffix(".json")
    _write_private(sibling, text)
    _write_private(log_path.parent / latest, text)
    return sibling


def default_log_dir(euid: Optional[int] = None, env: Optional[dict] = None) -> Path:
    env = os.environ if env is None else env
    if env.get(ENV_LOG_DIR):
        return Path(env[ENV_LOG_DIR])
    euid = os.geteuid() if euid is None else euid
    if euid == 0:
        return Path("/var/log/update-clean")
    base = env.get("XDG_STATE_HOME") or os.path.join(os.path.expanduser("~"), ".local", "state")
    return Path(base) / "update-clean"


class Logger:
    """Writes to a stream and, when a path is given, to a private log file."""

    def __init__(self, path: Optional[Path] = None, stream: Optional[IO[str]] = None):
        self.path = path
        self.stream = stream if stream is not None else sys.stdout
        self._fh: Optional[IO[str]] = None
        if path is not None:
            fd = os.open(str(path), os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
            self._fh = os.fdopen(fd, "a", encoding="utf-8", errors="replace")

    def write(self, text: str, record: Optional[str] = None) -> None:
        """To the screen as given (styled) and to the log file with styling removed.

        ``record`` replaces the text written to the file when the screen shows a shortened
        form of something the log should keep in full."""
        self.stream.write(text)
        self.stream.flush()
        self.record(text if record is None else record)

    def record(self, text: str) -> None:
        """To the log file only: raw detail that would only clutter the screen."""
        if self._fh is not None:
            self._fh.write(strip_ansi(text))
            self._fh.flush()

    def info(self, text: str = "") -> None:
        self.write(text + "\n")

    def warn(self, text: str) -> None:
        self.info("WARNING: " + text)

    def close(self) -> None:
        if self._fh is not None:
            self._fh.close()
            self._fh = None


def new_log_path(directory: Path, now: Optional[datetime] = None) -> Path:
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    stamp = (now or datetime.now()).strftime("%Y%m%d-%H%M%S")
    return directory / ("%s-%d.log" % (stamp, os.getpid()))


def rotate_logs(
    directory: Path,
    keep: Optional[int],
    max_age_days: Optional[int],
    now: Optional[float] = None,
    current: Optional[Path] = None,
) -> List[Path]:
    """Delete the oldest logs beyond ``keep`` (the current log counts toward it) and
    any older than ``max_age_days``. Returns the files removed."""
    now = time.time() if now is None else now
    try:
        entries = [
            (p.stat().st_mtime, p)
            for p in directory.iterdir()
            if p.is_file() and LOG_NAME_RE.match(p.name) and p != current
        ]
    except FileNotFoundError:
        return []
    entries.sort(key=lambda item: item[0], reverse=True)  # newest first
    allowed_others = None if keep is None else max(keep - (1 if current else 0), 0)
    removed: List[Path] = []
    for index, (mtime, path) in enumerate(entries):
        too_many = allowed_others is not None and index >= allowed_others
        too_old = max_age_days is not None and (now - mtime) > max_age_days * 86400
        if too_many or too_old:
            try:
                path.unlink()
                removed.append(path)
            except OSError:
                continue
            try:
                path.with_suffix(".json").unlink()  # its summary goes with it
            except OSError:
                pass
    return removed
