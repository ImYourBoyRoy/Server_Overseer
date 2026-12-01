# SPDX-License-Identifier: Apache-2.0
"""The maintenance run: previews each stage, asks, applies, audits."""

from __future__ import annotations

import platform
import socket
import time
from pathlib import Path
from typing import List, Optional, Sequence

from update_clean import __version__
from update_clean.advice import ACTION_REBOOT, collect_advice
from update_clean.apt import AptAction, changes_system, held_packages
from update_clean.context import APT, LOCK_FILES, Context
from update_clean.errors import EXIT_OK, EXIT_STAGE, LockHeld, PolicyBlocked, StageFailed
from update_clean.guards import Violation, check_plan
from update_clean.health import (
    dkms_check,
    firmware_state,
    gpu_findings,
    gpu_state,
    kernel_state,
    service_states,
    services_that_regressed,
)
from update_clean.policy import STAGES
from update_clean.probes import (
    missing_holds,
    pretty_os_name,
    rc_candidates,
    simulate,
    snap_state,
    unattended_full_block,
    upgrade_args,
)
from update_clean.render import action_table, result_lines, revision_items, violation_lines
from update_clean.ui import Column, Row

STEPS = 13
LOCK_POLL_SECONDS = 15


def _disk_rows(ctx: Context) -> List[str]:
    """One line per distinct filesystem an upgrade writes to."""
    result = ctx.runner.capture(["df", "-hT", "/", "/boot", "/boot/efi"])
    seen, rows = set(), []
    for line in result.stdout.splitlines()[1:]:
        fields = line.split()
        if len(fields) >= 7 and fields[-1] not in seen:
            seen.add(fields[-1])
            rows.append("%-10s %4s used %s %s free" % (fields[-1], fields[5], ctx.ui.glyph("mid"), fields[4]))
    return rows


def package_lock_holder(ctx: Context) -> Optional[str]:
    """Who owns an apt/dpkg lock right now, or None. Needs ``fuser`` (psmisc)."""
    if not ctx.which("fuser"):
        return None
    result = ctx.runner.capture(["fuser", "-v", *LOCK_FILES])
    if result.returncode != 0:
        return None  # fuser exits non-zero when no process holds any file
    return (result.stderr or result.stdout).strip() or "an unidentified process"


def _banner(ctx: Context) -> None:
    ui, mid = ctx.ui, " %s " % ctx.ui.glyph("mid")
    mode = "unattended" if ctx.options.yes else "interactive"
    right = "%s%s%s" % (socket.gethostname(), mid, pretty_os_name(ctx))
    ctx.log.info("")
    ctx.show(ui.title_bar("update-clean " + __version__, "apply%s%s" % (mid, mode), right))
    ctx.log.info("")

    upgrade = (
        "full-upgrade, removals need approval"
        if ctx.options.full
        else "safe upgrade, the upgrade stage never removes packages"
    )
    rules = ctx.policy.summary()
    pairs = [
        ("System", "%s%skernel %s" % (platform.machine(), mid, platform.release())),
        ("Upgrade", upgrade),
        ("Policy", "%s%s%d rules" % (ctx.policy.source or "none", mid, len(rules))),
    ]
    pairs += [("", ui.muted(rule)) for rule in rules[:10]]
    skipped = sorted(s for s in STAGES if ctx.skipped(s))
    if skipped:
        pairs.append(("Skipped", ", ".join(skipped)))
    for index, row in enumerate(_disk_rows(ctx)):
        pairs.append(("Disk" if index == 0 else "", row))
    held = held_packages(ctx.runner)
    if held:
        shown = ", ".join(held[:6]) + (" +%d more" % (len(held) - 6) if len(held) > 6 else "")
        pairs.append(("Held", shown))
    if ctx.log_path:
        pairs.append(("Log", str(ctx.log_path)))
    ctx.show(ui.kv(pairs))
    if ctx.preflight:
        ctx.log.info("")
        for kind, text in ctx.preflight:
            ctx.log.info(ui.line(kind, text))


def run_summary(
    ctx: Context,
    exit_code: int,
    error: Optional[str],
    started: str,
    finished: str,
    log_path: Path,
    host: str,
) -> dict:
    """The machine-readable record of an apply run (written next to its log)."""
    return {
        "schema_version": 1,
        "tool": "update-clean",
        "version": __version__,
        "host": host,
        "mode": "apply",
        "unattended": ctx.options.yes,
        "full_upgrade": ctx.options.full,
        "started": started,
        "finished": finished,
        "exit_code": exit_code,
        "ok": exit_code == EXIT_OK,
        "error": error,
        "problems": list(ctx.problems),
        "changes": dict(ctx.changes),
        "reboot": {
            "required": ctx.reboot_required,
            "packages": ctx.reboot_packages,
            "reasons": list(ctx.reboot_reasons),
        },
        "kernel": ctx.kernel.as_dict() if ctx.kernel else None,
        "restart": ctx.restart_advice.as_dict() if ctx.restart_advice else None,
        "restart_services": list(ctx.restart_services),
        "firmware_pending": list(ctx.firmware_pending),
        "policy_source": ctx.policy.source,
        "log": str(log_path),
    }


def _show_plan(ctx: Context, text: str, actions: Sequence[AptAction], violations: Sequence[Violation]) -> None:
    """The raw apt simulation goes to the log only; the screen gets a table."""
    ctx.log.record(text.rstrip() + "\n")
    ctx.show(action_table(ctx.ui, actions, violations, ctx.row_cap))


def _print_violations(ctx: Context, violations: List[Violation]) -> None:
    ctx.log.info("")
    ctx.fail(ctx.ui.bold("the plan violates the policy"))
    ctx.show(violation_lines(ctx.ui, violations))


def _guard_unattended_full(ctx: Context) -> None:
    if ctx.options.yes and ctx.options.full:
        rule = unattended_full_block(ctx)
        if rule:
            raise PolicyBlocked(
                "refusing unattended full-upgrade: this host matches policy rule "
                "block-unattended-full-if-pci %r. Run interactively or use --safe-upgrade." % rule
            )


def _wait_for_package_lock(ctx: Context) -> None:
    """Another package manager (typically unattended-upgrades) may be mid-run: wait for it.

    Waits up to the policy's ``lock-wait`` (10 minutes by default) rather than failing a
    scheduled run just because the daily apt timer got there first."""
    holder = package_lock_holder(ctx)
    if not holder:
        return
    limit, waited = ctx.policy.lock_wait_minutes * 60, 0
    if limit > 0:
        ctx.log.info("")
        ctx.warn(
            "another package manager is running; waiting up to %d min for it to finish"
            % ctx.policy.lock_wait_minutes
        )
        ctx.note(holder.splitlines()[-1].strip() if holder.strip() else holder)
    while holder and waited < limit:
        ctx.sleep(LOCK_POLL_SECONDS)
        waited += LOCK_POLL_SECONDS
        holder = package_lock_holder(ctx)
    if holder:
        raise LockHeld(
            "another package-management process still owns an apt/dpkg lock after waiting "
            "%d min:\n%s" % (ctx.policy.lock_wait_minutes, holder)
        )
    if waited:
        ctx.ok("the lock is free after %ds" % waited)


def _baseline(ctx: Context) -> None:
    """Record what is healthy now, so the end of the run can tell whether the upgrade broke it."""
    ctx.services_before = service_states(ctx, ctx.policy.require_services)
    idle = [unit for unit, state in ctx.services_before.items() if state != "active"]
    if idle:
        ctx.log.info("")
        ctx.note("not running before the run, so not checked after: " + ", ".join(idle))
    ctx.gpus_before, _ = gpu_state(ctx)


def _plural(count: int, noun: str) -> str:
    return "%d %s" % (count, noun if count == 1 else noun + "s")


def _count(actions: Sequence[AptAction], kinds: Sequence[str]) -> int:
    return sum(1 for a in actions if a.kind in kinds)


def run_apply(ctx: Context) -> int:
    ui, runner, policy = ctx.ui, ctx.runner, ctx.policy
    started = time.monotonic()
    _banner(ctx)
    _wait_for_package_lock(ctx)
    _guard_unattended_full(ctx)
    _baseline(ctx)
    ctx.begin_steps(STEPS)

    ctx.step("Repairing interrupted package configuration")
    runner.mutate(["dpkg", *ctx.dpkg_options, "--configure", "-a"], env=ctx.apt_env)

    ctx.step("Previewing broken-dependency repair")
    text, actions = simulate(ctx, "--fix-broken", "install")
    violations = check_plan(policy, "fix-broken", actions, runner)
    _show_plan(ctx, text, actions, violations)
    if violations:
        _print_violations(ctx, violations)
        raise PolicyBlocked("the broken-dependency repair violates the policy; nothing was applied")
    if changes_system(actions):
        if _count(actions, ("Remv", "Purg")):
            ctx.warn("the repair plan includes package removals")
        if not ctx.confirm("Apply this broken-dependency repair plan?"):
            raise StageFailed("broken-dependency repair declined; no later maintenance stages were run")
        runner.mutate([APT, *ctx.apt_yes, "--fix-broken", "install"], env=ctx.apt_env)
    else:
        ctx.ok("no repair needed")

    ctx.step("Enforcing policy holds")
    wanted = missing_holds(ctx)
    if wanted:
        ctx.show(ui.columns(wanted, ctx.row_cap))
        runner.mutate(["apt-mark", "hold", *wanted])
        ctx.changes["holds_added"] = len(wanted)
        ctx.ok("held %s" % _plural(len(wanted), "package"))
    else:
        ctx.ok("all policy holds are in place" if policy.hold else "no hold rules in the policy")

    ctx.step("Refreshing package indexes")
    runner.mutate([APT, *ctx.apt_yes, "--error-on=any", "update"], env=ctx.apt_env)

    ctx.step("Previewing package upgrades")
    if ctx.skipped("upgrade"):
        ctx.note("skipped by policy or option")
    else:
        args = upgrade_args(ctx)
        text, actions = simulate(ctx, *args)
        violations = check_plan(policy, "upgrade", actions, runner)
        _show_plan(ctx, text, actions, violations)
        removals = _count(actions, ("Remv", "Purg"))
        if removals:
            ctx.warn("the plan removes %d package%s; review them above" % (removals, "" if removals == 1 else "s"))
        if violations:
            _print_violations(ctx, violations)
            raise PolicyBlocked(
                "the upgrade plan violates the policy; nothing was applied. Add a 'hold' rule "
                "for the package or relax its 'limit'"
            )
        if not changes_system(actions):
            ctx.ok("no package changes")
        elif ctx.confirm("Apply this upgrade plan?"):
            runner.mutate([APT, *ctx.apt_yes, *args], env=ctx.apt_env)
            ctx.changes["upgrade"] = _count(actions, ("Inst", "Remv", "Purg"))
        else:
            raise StageFailed("upgrade declined; cleanup was not continued against a partially reviewed state")

    ctx.step("Previewing unused dependency purge")
    if ctx.skipped("autoremove"):
        ctx.note("skipped by policy or option")
    else:
        text, actions = simulate(ctx, "autoremove", "--purge")
        ctx.log.record(text.rstrip() + "\n")
        unused = [a.package for a in actions if a.kind in ("Remv", "Purg")]
        if not unused:
            ctx.ok("no unused dependencies")
        else:
            ctx.show(ui.columns(unused, ctx.row_cap))
            violations = check_plan(policy, "autoremove", actions, runner)
            if violations:
                _print_violations(ctx, violations)
                ctx.note("unused dependency purge skipped because of the policy")
            elif ctx.confirm("Remove these unused dependencies and purge their configuration?"):
                runner.mutate([APT, *ctx.apt_yes, "autoremove", "--purge"], env=ctx.apt_env)
                ctx.changes["autoremove"] = len(unused)
                ctx.ok("purged %s" % _plural(len(unused), "package"))
            else:
                ctx.note("unused dependency purge skipped")

    ctx.step("Reviewing residual package configurations")
    if ctx.skipped("rc-purge"):
        ctx.note("skipped by policy or option")
    else:
        eligible, boot, policy_protected = rc_candidates(ctx)
        if boot or policy_protected:
            ctx.note("left alone, protected: " + ", ".join(boot + policy_protected))
        if not eligible:
            ctx.ok("no residual configurations to purge")
        else:
            ctx.show(ui.columns(eligible, ctx.row_cap))
            text, _ = simulate(ctx, "purge", *eligible)
            ctx.log.record(text.rstrip() + "\n")
            if ctx.confirm("Purge these residual configurations?"):
                runner.mutate([APT, *ctx.apt_yes, "purge", *eligible], env=ctx.apt_env)
                ctx.changes["rc_purge"] = len(eligible)
                ctx.ok("purged %s" % _plural(len(eligible), "residual configuration"))
            else:
                ctx.note("residual configuration purge skipped")

    ctx.step("Cleaning the package cache")
    if ctx.skipped("cache-clean"):
        ctx.note("skipped by policy or option")
    else:
        runner.mutate([APT, "clean" if ctx.options.clean_all_cache else "autoclean"])

    ctx.step("Refreshing snaps and removing disabled old revisions")
    _snap_stage(ctx)

    ctx.step("Checking for firmware updates")
    _firmware_stage(ctx)

    ctx.step("Verifying system health")
    _verify_health(ctx)

    ctx.step("Auditing package state")
    runner.mutate([APT, "check"])
    audit = runner.capture(["dpkg", "--audit"])
    if audit.returncode != 0:
        raise StageFailed("dpkg --audit failed to run successfully")
    if audit.stdout.strip():
        ctx.log.info(audit.stdout.rstrip())
        raise StageFailed("dpkg reported an inconsistent or incomplete package state")
    ctx.ok("apt dependency check and dpkg audit passed")

    ctx.step("Checking reboot and restart requirements")
    _restart_stage(ctx)
    ctx.finish_steps()

    code = EXIT_STAGE if ctx.problems else EXIT_OK
    ctx.show(result_lines(ui, ctx, code, time.monotonic() - started))
    if ctx.restart_advice:
        ctx.log.info(ctx.restart_advice.verdict_line())  # the last line of output, for scripts and agents
    return code


def _firmware_stage(ctx: Context) -> None:
    mode = ctx.policy.firmware_mode
    if mode == "off" or ctx.skipped("firmware"):
        ctx.note("skipped by policy or option")
        return
    if not ctx.which("fwupdmgr"):
        ctx.note("fwupd is not installed")
        return
    ctx.runner.mutate(["fwupdmgr", "refresh"], check=False)  # exit 2 just means "already current"
    state = firmware_state(ctx)
    if state.error:
        ctx.note("firmware: %s" % state.error)  # most server boards simply have no LVFS support
        return
    if not state.updates:
        ctx.ok("no firmware updates available")
        return
    ctx.show(
        ctx.ui.table(
            [Column("device", flexible=True), Column("current"), Column("available")],
            [Row([u.device, u.current, "%s %s" % (ctx.ui.glyph("arrow"), u.available)]) for u in state.updates],
            max_rows=ctx.row_cap,
        )
    )
    if mode != "auto":
        ctx.firmware_pending = [u.device for u in state.updates]
        ctx.note("not applied: set 'firmware auto' in the policy to install firmware updates")
        return
    if not ctx.confirm("Install these firmware updates?"):
        ctx.firmware_pending = [u.device for u in state.updates]
        ctx.note("firmware updates skipped")
        return
    code = ctx.runner.mutate(["fwupdmgr", "update", "-y", "--no-reboot-check"], check=False)
    if code in (0, 2):
        ctx.changes["firmware"] = len(state.updates)
        if code == 0:
            ctx.reboot_reasons.append("firmware updates are staged and finish at the next reboot")
        ctx.ok("firmware updates installed")
    else:
        ctx.problems.append("fwupdmgr update exited with status %d" % code)
        ctx.warn("fwupdmgr update exited with status %d" % code)


def _verify_health(ctx: Context) -> None:
    """The upgrade is only done when the things that matter are provably still working."""
    kernel = kernel_state(ctx)
    ctx.kernel = kernel
    healthy = True

    problems, modules = dkms_check(ctx, kernel.newest)
    for problem in problems:
        healthy = False
        message = "DKMS: %s; the device it drives will be missing after a reboot" % problem
        ctx.problems.append(message)
        ctx.warn(message)
    if modules and not problems:
        ctx.ok("DKMS modules (%s) are installed for kernel %s" % (", ".join(modules), kernel.newest))

    if ctx.services_before:
        broken = services_that_regressed(ctx)
        for message in broken:
            healthy = False
            ctx.problems.append(message)
            ctx.warn(message)
        running = [u for u, state in ctx.services_before.items() if state == "active"]
        if running and not broken:
            ctx.ok("required services are running: " + ", ".join(running))

    count, error = gpu_state(ctx)
    gpu_problems, gpu_reasons = gpu_findings(ctx.gpus_before, count, error)
    for message in gpu_problems:
        healthy = False
        ctx.problems.append(message)
        ctx.warn(message)
    for reason in gpu_reasons:
        ctx.reboot_reasons.append(reason)
        ctx.warn(reason + " (a reboot fixes it)")
    if count:
        ctx.ok("%d NVIDIA GPU%s respond to nvidia-smi" % (count, "" if count == 1 else "s"))

    if healthy and not (modules or ctx.services_before or count):
        ctx.note("no DKMS modules, required services or GPUs to verify on this host")


def _restart_stage(ctx: Context) -> None:
    """Report, never act on, what still runs old code: the restart verdict."""
    if not ctx.which("needrestart"):
        ctx.note("needrestart is not installed; service restarts are not analysed")
    advice = collect_advice(ctx, extra_reasons=ctx.reboot_reasons, check_gpu=False)
    ctx.restart_advice = advice
    ctx.reboot_reasons = advice.reasons
    ctx.reboot_required = advice.action == ACTION_REBOOT
    ctx.reboot_packages = advice.packages
    ctx.restart_services = advice.services

    if ctx.reboot_required:
        ctx.warn(ctx.ui.bold("a reboot is required"))
        for reason in advice.reasons:
            ctx.log.info("     " + ctx.ui.muted(reason))
    else:
        ctx.ok("no reboot required")

    if advice.services:
        count = len(advice.services)
        noun, verb = ("service", "runs") if count == 1 else ("services", "run")
        ctx.warn("%d %s still %s outdated code" % (count, noun, verb))
        ctx.show(ctx.ui.columns(advice.services, ctx.row_cap))
        ctx.note("a reboot restarts them all; or set 'needrestart auto' in the policy to restart them during the run")
    elif advice.services_known:
        ctx.ok("no services need a restart")
    for blocker in advice.blockers:
        ctx.warn(blocker)


def _snap_stage(ctx: Context) -> None:
    ui, runner = ctx.ui, ctx.runner
    want_refresh = not ctx.skipped("snap-refresh")
    want_prune = not ctx.skipped("snap-prune")
    if not (want_refresh or want_prune):
        ctx.note("skipped by policy or option")
        return
    state = snap_state(ctx, want_refresh, want_prune)
    if not state.available:
        ctx.note("snap is not installed")
        return
    if state.error:
        ctx.problems.append("Snap: " + state.error)
        ctx.warn(state.error)
        return

    if want_refresh and state.refresh_error:
        ctx.problems.append("Snap: " + state.refresh_error)
        ctx.warn(state.refresh_error)
    elif want_refresh:
        for item in state.refresh_skipped:
            ctx.note("%s kept by policy snap-skip" % item.name)
        if not state.refresh:
            ctx.ok("all snaps are up to date")
        else:
            ctx.show(
                ui.table(
                    [Column("snap"), Column("available")],
                    [Row([i.name, i.version]) for i in state.refresh],
                    max_rows=ctx.row_cap,
                )
            )
            if ctx.confirm("Refresh these snaps?"):
                names = [item.name for item in state.refresh]
                code = runner.mutate(["snap", "refresh", *names], check=False)
                if code != 0:  # e.g. a running app blocks it; the rest of the run still matters
                    ctx.problems.append("snap refresh exited with status %d" % code)
                    ctx.warn("snap refresh exited with status %d" % code)
                else:
                    ctx.changes["snap_refresh"] = len(names)
                after = snap_state(ctx, want_refresh=True, want_prune=False)
                if after.refresh_error:
                    ctx.problems.append("Snap: could not verify the refresh: " + after.refresh_error)
                elif after.refresh:
                    ctx.warn("refresh candidates remain (held, or blocked by a running app):")
                    ctx.show(ui.columns(["%s %s" % (i.name, i.version) for i in after.refresh]))
                    ctx.problems.append("Snap updates remain pending: " + ", ".join(i.name for i in after.refresh))
                else:
                    ctx.ok("all snaps refreshed")
            else:
                ctx.note("snap refresh skipped")

    if want_prune:
        # Re-read after the refresh: it is what creates new disabled revisions.
        state = snap_state(ctx, want_refresh=False, want_prune=True)
        ctx.log.info("")
        for rev in state.prune_skipped:
            ctx.note("%s r%s kept by policy snap-skip" % (rev.name, rev.revision))
        if not state.prune:
            ctx.ok("no disabled snap revisions to remove")
            return
        note = ui.muted("(the active revision is never removed)")
        ctx.log.info("   " + ui.bold("Disabled snap revisions") + " " + note)
        ctx.show(ui.columns(revision_items(state.prune), ctx.row_cap))
        ctx.note("removed revisions can no longer be rolled back to")
        before = _snapd_usage(ctx)
        if not ctx.confirm("Remove the %d disabled snap revision%s listed above?" % (
            len(state.prune), "" if len(state.prune) == 1 else "s"
        )):
            ctx.note("disabled snap revision cleanup skipped")
            return
        failures = 0
        for rev in state.prune:
            # One line per revision would bury the result; the log keeps every command.
            code = runner.mutate(
                ["snap", "remove", rev.name, "--revision=%s" % rev.revision], check=False, echo=False
            )
            if code != 0:
                failures += 1
                ctx.warn("could not remove %s r%s" % (rev.name, rev.revision))
        removed = len(state.prune) - failures
        ctx.ok(
            "removed %s%sstorage %s %s %s"
            % (_plural(removed, "revision"), " %s " % ui.glyph("mid"), before, ui.glyph("arrow"), _snapd_usage(ctx))
        )
        ctx.changes["snap_prune"] = len(state.prune) - failures
        if failures:
            ctx.problems.append("%d disabled snap revision(s) could not be removed" % failures)


def _snapd_usage(ctx: Context) -> str:
    result = ctx.runner.capture(["du", "-sh", ctx.paths["snapd_dir"]])
    fields = result.stdout.split()
    return fields[0] if result.returncode == 0 and fields else "unknown"
