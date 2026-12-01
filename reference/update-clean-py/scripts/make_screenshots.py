#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Render the real CLI output, in colour, to SVG terminal screenshots for the README.

The output comes from the actual program running against a *scripted demo host* (the
same stub executables the end-to-end tests use), so the pictures are reproducible and
contain no real machine's data. Run:  python scripts/make_screenshots.py
"""

from __future__ import annotations

import contextlib
import io
import os
import re
import shlex
import sys
import tempfile
from html import escape
from pathlib import Path
from typing import List, Tuple
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT / "tests"))

from stubhost import DPKG_QUERY_ARGS, StubHost, env_for  # noqa: E402
from update_clean import cli  # noqa: E402

ASSETS = ROOT / "docs" / "assets"
COLUMNS = 100
YES = "-y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold"

# --------------------------------------------------------------------------- demo data

UPGRADE_PLAN = """\
Inst linux-image-generic [6.8.0.51.53] (6.11.0.25.26 Ubuntu:24.04/noble-updates [amd64])
Inst nvidia-driver-580-server [580.142.00-0ubuntu0.24.04.1] (580.178.04-0ubuntu0.24.04.1 Ubuntu:24.04/noble-updates [amd64])
Inst docker-ce [5:29.9.3-1~ubuntu.24.04~noble] (5:29.10.0-1~ubuntu.24.04~noble Docker:noble/stable [amd64])
Inst libvirt-daemon-system [10.0.0-2ubuntu8.5] (10.0.0-2ubuntu8.6 Ubuntu:24.04/noble-updates [amd64])
Inst libssl3t64 [3.0.13-0ubuntu3.4] (3.0.13-0ubuntu3.5 Ubuntu:24.04/noble-security [amd64])
Inst openssl [3.0.13-0ubuntu3.4] (3.0.13-0ubuntu3.5 Ubuntu:24.04/noble-security [amd64])
Inst curl [8.5.0-2ubuntu10.5] (8.5.0-2ubuntu10.6 Ubuntu:24.04/noble-security [amd64])
Inst systemd [255.4-1ubuntu8.5] (255.4-1ubuntu8.6 Ubuntu:24.04/noble-updates [amd64])
Inst tzdata [2024b-0ubuntu0.24.04] (2025a-0ubuntu0.24.04 Ubuntu:24.04/noble-updates [all])
Inst nvidia-driver-590-server (590.44.01-0ubuntu0.24.04.1 Ubuntu:24.04/noble-updates [amd64])
Inst nvidia-dkms-590-server (590.44.01-0ubuntu0.24.04.1 Ubuntu:24.04/noble-updates [amd64])
Inst nvidia-driver-580-open (580.178.04-0ubuntu0.24.04.1 Ubuntu:24.04/noble-updates [amd64])
Remv linux-image-6.8.0-45-generic [6.8.0-45.45]
"""
SAFE_PLAN = "\n".join(
    line for line in UPGRADE_PLAN.splitlines() if "590-server" not in line and "-open" not in line
) + "\n"
AUTOREMOVE = "\n".join("Remv %s [1.0]" % p for p in (
    "linux-headers-6.8.0-45", "linux-headers-6.8.0-45-generic", "linux-modules-6.8.0-45-generic",
    "libllvm17t64")) + "\n"
SNAP_REFRESH = (
    "Name     Version   Rev   Size  Publisher   Notes\n"
    "firefox  134.0.2   5187  280MB mozilla**   -\n"
    "snapd    2.66.1    23258 40MB  canonical** snapd\n"
)
SNAP_ALL = "Name Version Rev Tracking Publisher Notes\n" + "".join(
    "%s 1.0 %d latest/stable pub disabled\n%s 1.1 %d latest/stable pub -\n" % (n, r, n, r + 1)
    for n, r in [
        ("core20", 2318), ("core22", 1722), ("core24", 888), ("firefox", 5110), ("gnome-42-2204", 202),
        ("gtk-common-themes", 1535), ("snap-store", 1216), ("snapd", 23177), ("bare", 5),
        ("cmake", 1585), ("gradle", 517), ("flutter", 161), ("powershell", 448), ("rustup", 1533),
    ]
)
HEADER = "Filesystem Type Size Used Avail Use% Mounted on\n"


def demo_host(root: Path, kind: str) -> StubHost:
    host = StubHost(root)
    plan = UPGRADE_PLAN if kind == "plan" else SAFE_PLAN
    host.reply("apt-get", "--version", "apt 2.7.14 (amd64)\n")
    host.reply("apt-get", "--simulate --fix-broken install")
    host.reply("apt-get", "--simulate full-upgrade", plan)
    host.reply("apt-get", "--simulate autoremove --purge", AUTOREMOVE)
    host.reply("apt-get", "%s full-upgrade" % YES, (
        "Reading package lists... Done\nBuilding dependency tree... Done\n"
        "Preparing to unpack .../libssl3t64_3.0.13-0ubuntu3.5_amd64.deb ...\n"
        "Unpacking libssl3t64:amd64 (3.0.13-0ubuntu3.5) over (3.0.13-0ubuntu3.4) ...\n"
        "Setting up libssl3t64:amd64 (3.0.13-0ubuntu3.5) ...\n"
        "Processing triggers for libc-bin (2.39-0ubuntu8.3) ...\n"))
    host.reply("apt-get", "%s --error-on=any update" % YES, (
        "Hit:1 http://archive.ubuntu.com/ubuntu noble InRelease\n"
        "Get:2 http://security.ubuntu.com/ubuntu noble-security InRelease [126 kB]\n"
        "Fetched 126 kB in 1s (118 kB/s)\nReading package lists... Done\n"))
    host.reply("dpkg", "--audit")
    host.reply("dpkg-query", r"-W -f=${Package}\t${db:Status-Abbrev}\n linux-image-[0-9]*",
               "linux-image-6.8.0-52-generic\tii \nlinux-image-6.11.0-25-generic\tii \n")
    host.reply("dkms", "status", "nvidia-srv/580.178.04, 6.8.0-52-generic, x86_64: installed\n"
                                 "nvidia-srv/580.178.04, 6.11.0-25-generic, x86_64: installed\n")
    host.reply("nvidia-smi", "-L", "GPU 0: Tesla P40 (UUID: GPU-xxxxxxxx-xxxx)\nGPU 1: Tesla P40 (UUID: GPU-yyyyyyyy-yyyy)\n")
    host.reply("systemctl", "is-active docker.service ollama.service tailscaled.service", "active\nactive\nactive\n")
    host.reply("needrestart", "-b -r l", "NEEDRESTART-VER: 3.6\nNEEDRESTART-KSTA: 3\n"
                                         "NEEDRESTART-SVC: docker.service\nNEEDRESTART-SVC: ssh.service\n")
    host.reply("virsh", "-c qemu:///system list --name", "win-guest\nmacOS\n\n")
    host.reply("docker", "ps --format {{.Names}}", "ollama\nopen-webui\nregistry\n")
    host.reply("fwupdmgr", "get-updates --json", '{"Devices":[{"Name":"System Firmware","Version":"1.14.0",'
                                                 '"Releases":[{"Version":"1.15.1"}]}]}')
    host.reply("dpkg-query", DPKG_QUERY_ARGS,
               "ii \tnvidia-driver-550\nii \tlibnvidia-compute-550\nii \tbash\n"
               "rc \tlinux-headers-6.8.0-31\nrc \tlibfoo-old\n")
    host.reply("apt-mark", "showhold")
    host.reply("df", "-hT / /boot /boot/efi", HEADER
               + "/dev/nvme0n1p2 ext4 458G 212G 223G 49% /\n/dev/nvme0n1p1 vfat 511M 6.1M 505M 2% /boot/efi\n")
    host.reply("snap", "list", "Name Version Rev Tracking Publisher Notes\n")
    host.reply("snap", "refresh --list", SNAP_REFRESH)
    host.reply("snap", "list --all", SNAP_ALL)
    host.reply("snap", "refresh firefox snapd", "firefox 134.0.2 from Mozilla refreshed\n")
    host.reply("du", "-sh /var/lib/snapd", "11G\t/var/lib/snapd\n")
    host.install()
    _stateful_snap_and_du(host, root)
    return host


def _stateful_snap_and_du(host: StubHost, root: Path) -> None:
    """Replace the static snap/du stubs with ones that remember: a refresh clears the pending
    list, and removing revisions shrinks the reported storage."""
    refreshed, removed = root / "refreshed", root / "removed"
    snap = host.bin / "snap"
    snap.write_text(
        "#!/bin/sh\n"
        'echo "snap $*" >> %s\n'
        'case "$*" in\n'
        "  list) printf 'Name Version Rev Tracking Publisher Notes\\n';;\n"
        '  "refresh --list") if [ -e %s ]; then echo "All snaps up to date." >&2; else printf \'%%s\' %s; fi;;\n'
        "  \"list --all\") printf '%%s' %s;;\n"
        '  "refresh firefox snapd") : > %s;'
        " printf 'firefox 134.0.2 from Mozilla** refreshed\\nsnapd 2.66.1 from Canonical** refreshed\\n';;\n"
        "  remove*) : > %s;;\n"
        "esac\nexit 0\n"
        % (host.calls_file, refreshed, shlex.quote(SNAP_REFRESH), shlex.quote(SNAP_ALL), refreshed, removed)
    )
    (host.bin / "du").write_text(
        "#!/bin/sh\n"
        "if [ -e %s ]; then printf '5.2G\\t/var/lib/snapd\\n'; else printf '11G\\t/var/lib/snapd\\n'; fi\n" % removed
    )


_COMMON = (
    "forbid nvidia-open nvidia-*-open nvidia-*-open-*\n"
    "limit nvidia-driver-* < 581\n"
    "limit nvidia-dkms-* < 581\n"
    "protect linux-generic linux-image-generic\n"
    "require-service docker.service ollama.service tailscaled.service\n"
)
_RESTART = (
    "graceful libvirt docker\n"
    'restart-note "Shut the guests down natively first: vm-shutdown --execute."\n'
)
POLICIES = {
    "plan": _COMMON,
    "apply": _COMMON + "snap-skip bare\n" + _RESTART,
    "restart": _COMMON + _RESTART,
}


class Utf8Capture(io.StringIO):
    """A StringIO that claims UTF-8, so the UI chooses Unicode glyphs."""

    encoding = "utf-8"


def capture(kind: str) -> str:
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        host = demo_host(root, kind)
        policy = root / "etc" / "update-clean" / "policy.conf"
        policy.parent.mkdir(parents=True)
        policy.write_text(POLICIES[kind])
        osrel = root / "os-release"
        osrel.write_text('PRETTY_NAME="Ubuntu 24.04.2 LTS"\n')
        argv = ["--color", "always", "--policy", str(policy)]
        if kind == "plan":
            argv += ["--plan"]
        elif kind == "restart":
            argv += ["--restart-report"]
        else:
            argv += ["--yes", "--log-dir", str(root / "var/log/update-clean")]
        out = Utf8Capture()
        env = dict(env_for(host, root), COLUMNS=str(COLUMNS), HOME=str(root))
        from update_clean import context

        with contextlib.ExitStack() as stack:
            stack.enter_context(mock.patch.dict(os.environ, env, clear=True))
            stack.enter_context(mock.patch("os.geteuid", return_value=0))
            stack.enter_context(mock.patch("socket.gethostname", return_value="gpu-01"))
            stack.enter_context(mock.patch("platform.machine", return_value="x86_64"))
            stack.enter_context(mock.patch("platform.release", return_value="6.8.0-52-generic"))
            stack.enter_context(mock.patch.dict(context.DEFAULT_PATHS, {"os_release": str(osrel)}))
            stack.enter_context(mock.patch("update_clean.cli.insecure_reason", return_value=None))
            stack.enter_context(contextlib.redirect_stdout(out))
            cli.main(argv)
        return out.getvalue().replace(str(root), "")  # show /etc/... and /var/log/..., not the temp dir


# --------------------------------------------------------------------------- ANSI -> SVG

THEME = {
    "bg": "#0d1117", "fg": "#c9d1d9", "bar": "#161b22", "border": "#30363d",
    "muted": "#8b949e", "red": "#ff7b72", "green": "#56d364", "yellow": "#e3b341",
    "blue": "#79c0ff", "magenta": "#d2a8ff", "cyan": "#56d4dd",
}
SGR_COLOUR = {"31": "red", "32": "green", "33": "yellow", "34": "blue", "35": "magenta", "36": "cyan", "90": "muted"}
TOKEN = re.compile(r"\x1b\[([0-9;]*)m")
CHAR_W, LINE_H, FONT = 8.4, 19, 14
PAD_X, PAD_TOP, BAR_H = 18, 16, 36

Run = Tuple[str, str, bool, bool]  # text, colour name, bold, reverse


def parse_line(line: str) -> List[Run]:
    runs: List[Run] = []
    colour, bold, reverse, pos = "fg", False, False, 0
    for match in TOKEN.finditer(line):
        if match.start() > pos:
            runs.append((line[pos : match.start()], colour, bold, reverse))
        pos = match.end()
        for code in (match.group(1) or "0").split(";"):
            if code in ("0", ""):
                colour, bold, reverse = "fg", False, False
            elif code == "1":
                bold = True
            elif code == "7":
                reverse = True
            elif code in SGR_COLOUR:
                colour = SGR_COLOUR[code]
    if pos < len(line):
        runs.append((line[pos:], colour, bold, reverse))
    return runs


def to_svg(ansi: str, title: str) -> str:
    lines = ansi.rstrip("\n").split("\n")
    cols = max(len(TOKEN.sub("", line)) for line in lines)
    width = int(cols * CHAR_W + PAD_X * 2)
    height = int(len(lines) * LINE_H + PAD_TOP * 2 + BAR_H)
    out = [
        '<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" viewBox="0 0 %d %d" role="img" aria-label="%s">'
        % (width, height, width, height, escape(title)),
        '<rect width="%d" height="%d" rx="10" fill="%s" stroke="%s"/>' % (width, height, THEME["bg"], THEME["border"]),
        '<path d="M0 10a10 10 0 0 1 10-10h%da10 10 0 0 1 10 10v%dH0z" fill="%s"/>' % (width - 20, BAR_H - 10, THEME["bar"]),
        '<circle cx="20" cy="18" r="6" fill="#ff5f56"/><circle cx="40" cy="18" r="6" fill="#ffbd2e"/>'
        '<circle cx="60" cy="18" r="6" fill="#27c93f"/>',
        '<text x="%d" y="23" fill="%s" font-size="12" text-anchor="middle" font-family="sans-serif">%s</text>'
        % (width // 2, THEME["muted"], escape(title)),
        '<g font-family="ui-monospace,SFMono-Regular,Menlo,Consolas,\'DejaVu Sans Mono\',monospace" font-size="%d" '
        'xml:space="preserve">' % FONT,
    ]
    for row, line in enumerate(lines):
        y = BAR_H + PAD_TOP + (row + 1) * LINE_H - 5
        x = float(PAD_X)
        for text, colour, bold, reverse in parse_line(line):
            span = len(text) * CHAR_W
            if reverse:
                out.append('<rect x="%.1f" y="%.1f" width="%.1f" height="%d" fill="%s"/>'
                           % (x, y - LINE_H + 5, span, LINE_H, THEME[colour]))
            fill = THEME["bg"] if reverse else THEME[colour]
            # Every word sits on an explicit grid cell. Viewers collapse runs of spaces inside
            # <text>, so nothing may depend on whitespace to line columns up.
            for word in re.finditer(r"\S+", text):
                out.append('<text x="%.1f" y="%d" fill="%s"%s textLength="%.1f" lengthAdjust="spacingAndGlyphs">%s</text>'
                           % (x + word.start() * CHAR_W, y, fill, ' font-weight="700"' if bold else "",
                              len(word.group()) * CHAR_W, escape(word.group())))
            x += span
    out.append("</g></svg>")
    return "\n".join(out) + "\n"


def main() -> int:
    ASSETS.mkdir(parents=True, exist_ok=True)
    for kind, title in (
        ("plan", "update-clean --plan"),
        ("apply", "sudo update-clean --yes"),
        ("restart", "update-clean --restart-report"),
    ):
        ansi = capture(kind)
        target = ASSETS / ("%s.svg" % kind)
        target.write_text(to_svg(ansi, title))
        # Plain-text twin: readable without images, and diffable when the design changes.
        (ASSETS / ("%s.txt" % kind)).write_text(TOKEN.sub("", ansi))
        print("wrote %s (%d lines)" % (target.relative_to(ROOT), ansi.count("\n")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
