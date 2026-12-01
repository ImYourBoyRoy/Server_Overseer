# SPDX-License-Identifier: Apache-2.0
"""The screens: what the plan, a run's result and a failure look like.

Pure functions from data to lines. Colour, glyphs and width come from the ``Ui``; the
same code produces the styled terminal view and the plain text that lands in a log file.
"""

from __future__ import annotations

import textwrap
from typing import Dict, Iterable, List, Optional, Sequence

from update_clean.apt import AptAction
from update_clean.errors import EXIT_LOCKED, EXIT_POLICY
from update_clean.guards import Violation
from update_clean.ui import Column, Row, Ui, format_duration

BLOCKING_STAGES = ("fix-broken", "upgrade")  # a violation here stops the whole run

CHANGE_LABELS: Dict[str, str] = {
    "holds_added": "package holds added",
    "upgrade": "package changes applied",
    "autoremove": "unused packages purged",
    "rc_purge": "residual configurations purged",
    "snap_refresh": "snaps refreshed",
    "snap_prune": "old snap revisions removed",
}


# ----------------------------------------------------------------------- building blocks


def _plural(count: int, singular: str, plural: Optional[str] = None) -> str:
    return "%d %s" % (count, singular if count == 1 else (plural or singular + "s"))


def action_table(
    ui: Ui, actions: Sequence[AptAction], violations: Iterable[Violation], max_rows: Optional[int]
) -> List[str]:
    """The packages a plan would change, worst news first: violations, removals, the rest."""
    flagged = {v.package: v for v in violations}
    ranked = []
    for index, action in enumerate(actions):
        if action.kind == "Conf":
            continue
        violation = flagged.get(action.package)
        if action.kind == "Inst":
            verb = "upgrade" if action.old else "install"
            current = action.old or ui.glyph("mid")
            available = "%s %s" % (ui.glyph("arrow"), action.new or "?")
        else:
            verb = "remove" if action.kind == "Remv" else "purge"
            current, available = action.old or "", ""
        note = None
        if violation:
            note = {"limit": violation.detail.split(", ", 1)[-1], "forbidden-install": "forbidden by policy"}.get(
                violation.kind, "protected"
            )
        style = "red" if violation else ("yellow" if action.kind != "Inst" else None)
        priority = 0 if violation else (1 if action.kind != "Inst" else 2)
        ranked.append((priority, index, Row([verb, action.package, current, available], style, note)))
    if not ranked:
        return []
    rows = [row for _, _, row in sorted(ranked, key=lambda item: item[:2])]
    columns = [
        Column("action"),
        Column("package", flexible=True, min_width=28),
        Column("current", flexible=True, min_width=16),
        Column("available", flexible=True, min_width=18),
    ]
    return ui.table(columns, rows, max_rows=max_rows)


def violation_lines(ui: Ui, violations: Sequence[Violation]) -> List[str]:
    lines: List[str] = []
    for v in violations:
        lines.append(ui.line("bad", "%s  %s" % (ui.bold(v.package), v.detail)))
        lines.append("     " + ui.muted("%s %s" % (ui.glyph("arrow"), v.hint())))
    return lines


def revision_items(revisions: Sequence) -> List[str]:
    return ["%s r%s" % (rev.name, rev.revision) for rev in revisions]


def _count(actions: Sequence[AptAction], kinds: Sequence[str]) -> int:
    return sum(1 for a in actions if a.kind in kinds)


# ----------------------------------------------------------------------------- the plan


def render_plan(report, ui: Ui, verbose: bool = False) -> str:  # report: plan.PlanReport
    cap = None if verbose else 20
    out: List[str] = [""]
    out += ui.title_bar(
        "update-clean " + report.version,
        "plan",
        "%s %s %s" % (report.host, ui.glyph("mid"), report.os_name),
    )
    out.append("")

    mid = " %s " % ui.glyph("mid")
    age = (
        "package indexes %.1f h old" % report.index_age_hours
        if report.index_age_hours is not None
        else "package index age unknown"
    )
    rules = _plural(len(report.policy_rules), "rule")
    pairs = [
        ("Policy", "%s%s%s" % (report.policy_source or "none", mid, rules)),
        ("Upgrade", ("full-upgrade" if report.full_upgrade else "safe upgrade, never removes") + mid + age),
    ]
    if report.skipped_stages:
        pairs.append(("Skipped", ", ".join(report.skipped_stages)))
    if report.kernel:
        kernel = "running %s" % report.kernel.running
        if report.kernel.reboot_needed:
            kernel += "%s%s installed, reboot needed" % (mid, report.kernel.newest)
        pairs.append(("Kernel", kernel))
    pairs.append(
        (
            "Mode",
            "read-only%spackage lists refreshed, nothing else changed" % mid
            if report.indexes_refreshed
            else "read-only%snothing was changed" % mid,
        )
    )
    out += ui.kv(pairs)
    if report.unattended_full_blocked_by:
        out.append("")
        out.append(
            ui.line(
                "warn",
                "unattended --full is blocked on this host (policy: %s); use --safe-upgrade"
                % report.unattended_full_blocked_by,
            )
        )

    plan_actions = list(report.fix_broken) + list(report.upgrade)
    installs = _count(plan_actions, ("Inst",))
    removals = _count(plan_actions, ("Remv", "Purg"))
    unused = _count(report.autoremove, ("Remv", "Purg"))
    blocking = report.blocking_violations

    def stat(kind_if_pending: str, count: int, label: str, note: str = "") -> str:
        kind = "ok" if count == 0 else kind_if_pending
        return ui.stat(kind, count, ui.muted(label) if count == 0 else label, note if count else "")

    out += ui.heading("Overview")
    out.append(stat("info", len(report.holds_missing), "policy holds to add"))
    out.append(stat("info", installs, "package installs and upgrades"))
    out.append(stat("warn", removals, "package removals", "review before applying"))
    out.append(stat("info", unused, "unused dependencies to purge"))
    out.append(stat("info", len(report.rc_eligible), "residual configurations to purge"))
    if report.snap.available and not report.snap.error:
        out.append(stat("info", len(report.snap.refresh), "snap refreshes"))
        out.append(stat("info", len(report.snap.prune), "old snap revisions to remove"))
    fw = report.firmware
    if fw.available and not fw.error:
        note = "installed by policy" if report.firmware_mode == "auto" else "report only"
        out.append(stat("info", len(fw.updates), "firmware updates", note))
    if report.restart_services is not None:
        stale = len(report.restart_services)
        out.append(stat("warn", stale, "services running outdated code", "restart them or reboot"))
    out.append(
        stat(
            "bad",
            len(report.violations),
            "policy violations",
            "blocks the run" if blocking else "stage skipped, run continues",
        )
    )

    if report.violations:
        out += ui.heading("Policy violations", len(report.violations))
        out += violation_lines(ui, report.violations)
    health = ["DKMS: %s; the device it drives would be missing after a reboot" % p for p in report.dkms_problems]
    health += ["%s is required by the policy but is not running now" % unit for unit in report.services_down]
    if health:
        out += ui.heading("System health", len(health))
        out += [ui.line("bad", line) for line in health]
    if fw.updates:
        out += ui.heading("Firmware updates", len(fw.updates))
        out += ui.table(
            [Column("device", flexible=True), Column("current"), Column("available")],
            [Row([u.device, u.current, "%s %s" % (ui.glyph("arrow"), u.available)]) for u in fw.updates],
            max_rows=cap,
        )
    if report.restart_services:
        out += ui.heading("Services running outdated code", len(report.restart_services))
        out += ui.columns(report.restart_services, cap)
    if report.holds_missing:
        out += ui.heading("Holds the policy would add", len(report.holds_missing))
        out += ui.columns(report.holds_missing, cap)
    table = action_table(ui, plan_actions, report.violations, cap)
    if table:
        title = "Package changes" + (" %s full-upgrade" % ui.glyph("mid") if report.full_upgrade else "")
        out += ui.heading(title, installs + removals)
        out += table
    if unused:
        out += ui.heading("Unused dependencies to purge", unused)
        out += ui.columns([a.package for a in report.autoremove if a.kind in ("Remv", "Purg")], cap)
    if report.rc_eligible:
        out += ui.heading("Residual configurations to purge", len(report.rc_eligible))
        out += ui.columns(report.rc_eligible, cap)
    if report.rc_protected:
        out.append("")
        out.append(ui.line("muted", ui.muted("left alone, protected: " + ", ".join(report.rc_protected))))

    snap = report.snap
    if not snap.available:
        out += ["", ui.line("muted", ui.muted("snap is not installed"))]
    elif snap.error:
        out += ["", ui.line("warn", "snap: " + snap.error)]
    else:
        if snap.refresh_error:
            out += ["", ui.line("warn", "snap: " + snap.refresh_error)]
        if snap.refresh:
            out += ui.heading("Snap refreshes", len(snap.refresh))
            out += ui.table(
                [Column("snap"), Column("available")],
                [Row([s.name, s.version]) for s in snap.refresh],
                max_rows=cap,
            )
        if snap.prune:
            out += ui.heading("Disabled snap revisions to remove", len(snap.prune))
            out += ui.columns(revision_items(snap.prune), cap)
        skipped = sorted({s.name for s in snap.refresh_skipped + snap.prune_skipped})
        if skipped:
            out += ["", ui.line("muted", ui.muted("kept by snap-skip: " + ", ".join(skipped)))]

    for note in report.notes:
        out += ["", ui.line("muted", ui.muted(note))]

    out += ["", ui.rule()]
    if blocking:
        badge = ui.badge("BLOCKED", "bad")
        text = "the policy stops this run; nothing would be applied"
        right = "exit 3"
    elif report.pending:
        badge = ui.badge("CHANGES PENDING", "warn")
        text = "run update-clean to apply them"
        right = "exit 10"
    else:
        badge = ui.badge("UP TO DATE", "ok")
        text = "nothing to do"
        right = "exit 0"
    out.append(ui.pad("%s  %s" % (badge, text), ui.muted(right)))
    if report.reboot_required:
        pkgs = " (%s)" % ", ".join(report.reboot_packages) if report.reboot_packages else ""
        out += ["", ui.line("warn", "a reboot is already pending" + pkgs)]
    out.append("")
    return "\n".join(out) + "\n"


# --------------------------------------------------------------------------- apply result


def result_lines(ui: Ui, ctx, exit_code: int, duration: float) -> List[str]:
    """The closing block of a run: verdict, what changed, problems, reboot, log."""
    ok = not ctx.problems
    badge = ui.badge("DONE", "ok") if ok else ui.badge("FINISHED WITH PROBLEMS", "warn")
    text = "maintenance completed successfully" if ok else _plural(len(ctx.problems), "problem")
    lines = ["", ui.rule(), ui.pad("%s  %s" % (badge, text), ui.muted(format_duration(duration)))]

    changes = [
        "%d %s" % (count, CHANGE_LABELS.get(key, key)) for key, count in ctx.changes.items() if count
    ]
    pairs = [("Changes", changes[0] if changes else "nothing needed changing")]
    pairs += [("", change) for change in changes[1:]]
    if ctx.problems:
        pairs.append(("Problems", ctx.problems[0]))
        pairs += [("", problem) for problem in ctx.problems[1:]]
    else:
        pairs.append(("Problems", "none"))
    if ctx.reboot_required:
        reasons = list(ctx.reboot_reasons) or ["reboot requested"]
        pairs.append(("Reboot", ui.kind("REQUIRED", "warn") + "  " + reasons[0]))
        pairs += [("", reason) for reason in reasons[1:]]
    else:
        pairs.append(("Reboot", "not required"))
    if ctx.restart_services:
        shown = ", ".join(ctx.restart_services[:5])
        extra = len(ctx.restart_services) - 5
        pairs.append(("Restart", shown + (" +%d more" % extra if extra > 0 else "") + "  (still running old code)"))
    advice = ctx.restart_advice
    if advice is not None and advice.next_steps:
        pairs += [("Next" if i == 0 else "", ui.bold(step)) for i, step in enumerate(advice.next_steps)]
        pairs += [("Note", note) for note in advice.notes]
    elif advice is not None:
        pairs.append(("Restart", "none needed"))
    if ctx.firmware_pending:
        pairs.append(("Firmware", "%d update%s available, not applied" % (
            len(ctx.firmware_pending), "" if len(ctx.firmware_pending) == 1 else "s")))
    if ctx.log_path:
        pairs.append(("Log", str(ctx.log_path)))
    lines += [""] + ui.kv(pairs) + [""]
    return lines


def failure_lines(ui: Ui, message: str, exit_code: int, log_path: Optional[object]) -> List[str]:
    """The closing block when a run stops: why, and where the log is."""
    if exit_code == EXIT_POLICY:
        badge, headline = ui.badge("BLOCKED", "warn"), "stopped by the policy"
    elif exit_code == EXIT_LOCKED:
        badge, headline = ui.badge("BUSY", "warn"), "another run is active"
    else:
        badge, headline = ui.badge("FAILED", "bad"), "the run stopped"
    lines = ["", ui.rule(), ui.pad("%s  %s" % (badge, headline), ui.muted("exit %d" % exit_code)), ""]
    for paragraph in message.splitlines() or [""]:
        # A long reason must wrap under the headline, never push the exit code off the line.
        lines += ["   " + part for part in (textwrap.wrap(paragraph, ui.width - 8) or [""])]
    pairs = [("Log", str(log_path))] if log_path else []
    return lines + [""] + ui.kv(pairs) + ([""] if pairs else [])
