# SPDX-License-Identifier: Apache-2.0
"""A fake host: stub executables on PATH that record every call and answer from a script.

Used for end-to-end tests that run the real CLI, the real subprocess layer, the real
lock and log files, with no package manager involved."""

from __future__ import annotations

import os
import shlex
import stat
from pathlib import Path
from typing import Dict, Optional, Tuple

REAL_DPKG = "/usr/bin/dpkg"
DPKG_QUERY_ARGS = r"-W -f=${db:Status-Abbrev}\t${binary:Package}\n"

# name -> {"exact args": (stdout, returncode, stderr)}
Script = Dict[str, Dict[str, Tuple[str, int, str]]]


class StubHost:
    def __init__(self, root: Path):
        self.bin = root / "bin"
        self.bin.mkdir()
        self.calls_file = root / "calls.log"
        self.calls_file.write_text("")
        self.responses: Script = {}

    def reply(self, command: str, args: str, stdout: str = "", rc: int = 0, stderr: str = "") -> None:
        self.responses.setdefault(command, {})[args] = (stdout, rc, stderr)

    def install(self) -> None:
        """Write one stub script per command that has replies (and a plain one for the rest)."""
        names = set(self.responses) | {"needrestart"}
        for name in sorted(names):
            lines = [
                "#!/bin/sh",
                'echo "%s $*" >> %s' % (name, shlex.quote(str(self.calls_file))),
            ]
            if name == "dpkg":
                lines.append('[ "$1" = "--compare-versions" ] && exec %s "$@"' % REAL_DPKG)
            lines.append('case "$*" in')
            for args, (stdout, rc, stderr) in self.responses.get(name, {}).items():
                body = ""
                if stdout:
                    body += "printf '%%s' %s; " % shlex.quote(stdout)
                if stderr:
                    body += "printf '%%s' %s >&2; " % shlex.quote(stderr)
                lines.append("  %s) %sexit %d;;" % (shlex.quote(args), body, rc))
            lines += ["esac", "exit 0", ""]
            path = self.bin / name
            path.write_text("\n".join(lines))
            path.chmod(path.stat().st_mode | stat.S_IXUSR)

    def calls(self) -> list:
        return [line for line in self.calls_file.read_text().splitlines() if line]


def healthy_host(root: Path, *, upgrade: str = "", snap_all: Optional[str] = None) -> StubHost:
    """A host with an optional pending upgrade and optional disabled snap revisions."""
    host = StubHost(root)
    yes = "-y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold"
    host.reply("apt-get", "--version", "apt 2.7.14 (amd64)\n")
    host.reply("apt-get", "--simulate --fix-broken install")
    host.reply("apt-get", "--simulate full-upgrade", upgrade)
    host.reply("apt-get", "--simulate autoremove --purge")
    if upgrade:
        host.reply("apt-get", "%s full-upgrade" % yes, "Unpacking foo (2.0) ...\n")
    host.reply("dpkg", "--audit")
    host.reply("dpkg-query", r"-W -f=${Package}\t${db:Status-Abbrev}\n linux-image-[0-9]*")
    host.reply("dpkg-query", DPKG_QUERY_ARGS, "ii \tfoo\n")
    host.reply("apt-mark", "showhold")
    host.reply(
        "df",
        "-hT / /boot /boot/efi",
        "Filesystem Type Size Used Avail Use% Mounted on\n/dev/sda2 ext4 100G 50G 50G 50% /\n",
    )
    if snap_all is not None:
        host.reply("snap", "list", "Name Version Rev Tracking Publisher Notes\n")
        host.reply("snap", "refresh --list", "", stderr="All snaps up to date.\n")
        host.reply("snap", "list --all", snap_all)
        host.reply("du", "-sh /var/lib/snapd", "1.0G\t/var/lib/snapd\n")
    return host


def env_for(host: StubHost, root: Path) -> Dict[str, str]:
    return {
        "PATH": str(host.bin),
        "UPDATE_CLEAN_INHIBITED": "1",  # do not re-exec under systemd-inhibit
        "UPDATE_CLEAN_LOCK": str(root / "run.lock"),
        "HOME": str(root),
    }


def have_real_dpkg() -> bool:
    return os.access(REAL_DPKG, os.X_OK)
