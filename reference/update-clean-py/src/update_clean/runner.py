# SPDX-License-Identifier: Apache-2.0
"""Subprocess access. Two verbs, so read-only and state-changing calls never mix.

``capture`` is for inspection only. ``mutate`` is for anything that changes the
system and is refused outright in plan mode, which makes "--plan changes nothing"
a structural guarantee rather than a convention.
"""

from __future__ import annotations

import codecs
import os
import select
import subprocess
import time
from dataclasses import dataclass
from typing import Dict, Mapping, Optional, Sequence

from update_clean.errors import StageFailed
from update_clean.logs import Logger
from update_clean.ui import Ui


@dataclass
class Result:
    args: Sequence[str]
    returncode: int
    stdout: str = ""
    stderr: str = ""


CAPTURE_TIMEOUT = 180  # seconds; a hung snapd or apt must not stall a run forever
INDEX_REFRESH_TIMEOUT = 900  # `apt-get update` legitimately takes longer on slow links

# Shown as "-y ..." on screen: the unattended-mode options are identical on every apt call.
APT_YES_BOILERPLATE = "-y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold"


class MutationInPlanMode(RuntimeError):
    """A code path tried to change the system while planning. Always a bug."""


class Runner:
    def __init__(
        self,
        log: Logger,
        plan_only: bool = False,
        base_env: Optional[Mapping[str, str]] = None,
        ui: Optional[Ui] = None,
        unattended: bool = False,
    ):
        self.log = log
        self.unattended = unattended  # no terminal input for children: a prompt gets EOF, never a hang
        self.ui = ui or Ui.plain()
        self.plan_only = plan_only
        self._env: Dict[str, str] = dict(os.environ if base_env is None else base_env)
        self._env["LC_ALL"] = "C"

    def _merged_env(self, extra: Optional[Mapping[str, str]]) -> Dict[str, str]:
        env = dict(self._env)
        env.update(extra or {})
        return env

    def capture(
        self,
        args: Sequence[str],
        env: Optional[Mapping[str, str]] = None,
        timeout: Optional[float] = CAPTURE_TIMEOUT,
    ) -> Result:
        try:
            done = subprocess.run(
                list(args),
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                stdin=subprocess.DEVNULL,
                env=self._merged_env(env),
                text=True,
                errors="replace",
                timeout=timeout,
            )
        except subprocess.TimeoutExpired:
            return Result(args, 124, "", "%s: timed out after %ss" % (args[0], timeout))
        except FileNotFoundError:
            return Result(args, 127, "", "%s: command not found" % args[0])
        except PermissionError:
            return Result(args, 126, "", "%s: permission denied" % args[0])
        return Result(args, done.returncode, done.stdout, done.stderr)

    def refresh_indexes(self, env: Optional[Mapping[str, str]] = None) -> None:
        """``apt-get update`` for ``--plan --refresh-indexes``: the one change plan mode may make.

        It rewrites only apt's package lists, never an installed package, and its output is
        captured (not logged) so ``--plan --json`` stays valid JSON."""
        result = self.capture(
            ["apt-get", "--error-on=any", "update"], env=env, timeout=INDEX_REFRESH_TIMEOUT
        )
        if result.returncode != 0:
            detail = (result.stderr or result.stdout).strip()
            raise StageFailed("apt-get update failed (exit %d): %s" % (result.returncode, detail))

    CHILD_INDENT = "     "

    def _echo(self, args: Sequence[str]) -> None:
        """Show the command being run, clipped to the screen; the log keeps it whole."""
        command = "$ " + " ".join(args)
        compact = command.replace(APT_YES_BOILERPLATE, "-y " + self.ui.glyph("ellipsis"))
        shown = self.ui.clip(compact, self.ui.width - 6)
        self.log.write("   " + self.ui.muted(shown) + "\n", record="   " + command + "\n")

    def _relay(self, text: str, at_line_start: bool) -> bool:
        """Print a command's output indented and muted, so ours stands out. Returns whether
        the next chunk starts a fresh line (a prompt ends mid-line and is shown at once)."""
        for piece in text.splitlines(keepends=True):
            body = piece.rstrip("\r\n")
            ending = piece[len(body):]
            self.log.write((self.CHILD_INDENT if at_line_start else "") + self.ui.muted(body) + ending)
            at_line_start = bool(ending)
        return at_line_start

    def mutate(
        self,
        args: Sequence[str],
        env: Optional[Mapping[str, str]] = None,
        check: bool = True,
        echo: bool = True,
        timeout: Optional[float] = None,
    ) -> int:
        """Run a command that changes the system, streaming its output. ``timeout`` (seconds)
        stops a hung command: it is asked to terminate, then killed, and the result is 124."""
        if self.plan_only:
            raise MutationInPlanMode(" ".join(args))
        if echo:
            self._echo(args)
        else:
            self.log.record("   $ " + " ".join(args) + "\n")
        try:
            proc = subprocess.Popen(
                list(args),
                stdin=subprocess.DEVNULL if self.unattended else None,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                env=self._merged_env(env),
            )
        except OSError as exc:  # only process creation maps to "could not run"
            self.log.info("%s: %s" % (args[0], exc))
            code = 127
        else:
            with proc:  # closes the pipe and reaps the child
                assert proc.stdout is not None
                fd = proc.stdout.fileno()
                decoder = codecs.getincrementaldecoder("utf-8")("replace")
                at_line_start = True
                deadline = None if timeout is None else time.monotonic() + timeout
                timed_out = False
                while True:
                    if deadline is not None:
                        remaining = deadline - time.monotonic()
                        if remaining <= 0:
                            timed_out = True
                            break
                        if not select.select([fd], [], [], min(remaining, 1.0))[0]:
                            continue
                    # os.read, not line iteration: prompts end without a newline.
                    chunk = os.read(fd, 4096)
                    if not chunk:
                        break
                    at_line_start = self._relay(decoder.decode(chunk), at_line_start)
                tail = decoder.decode(b"", final=True)
                if tail:
                    self._relay(tail, at_line_start)
                if timed_out:
                    proc.terminate()
                    try:
                        proc.wait(10)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
                    self.log.info("   " + self.ui.muted("timed out after %ds: %s" % (timeout, args[0])))
                    code = 124
                else:
                    code = proc.wait()
        if check and code != 0:
            raise StageFailed("command failed (exit %d): %s" % (code, " ".join(args)))
        return code
