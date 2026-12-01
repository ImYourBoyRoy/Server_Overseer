# SPDX-License-Identifier: Apache-2.0
"""Command-line entry point."""

from __future__ import annotations

import argparse
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import textwrap
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import List, Optional, Set

from update_clean import __version__
from update_clean.apt import dpkg_compare
from update_clean.advice import advice_lines, collect_advice
from update_clean.apply import run_apply, run_summary
from update_clean.context import Context, Options
from update_clean.plan import build_plan
from update_clean.render import failure_lines, render_plan
from update_clean.errors import (
    EXIT_ERROR,
    EXIT_INTERRUPTED,
    EXIT_OK,
    EXIT_STAGE,
    PolicyBlocked,
    StageFailed,
    UpdateCleanError,
    UsageError,
)
from update_clean.lock import exclusive_lock, lock_path
from update_clean.logs import (
    DEFAULT_KEEP,
    DEFAULT_MAX_AGE_DAYS,
    Logger,
    default_log_dir,
    new_log_path,
    rotate_logs,
    write_summary,
)
from update_clean.policy import Policy, insecure_reason, load_policy
from update_clean.probes import pretty_os_name
from update_clean.restart import (
    build_restart_plan,
    execute_restart,
    hooks_dir,
    plan_lines,
    restart_summary,
)
from update_clean.restart import result_lines as restart_result_lines
from update_clean.runner import Runner
from update_clean.ui import Ui

MIN_APT = "2.1.10"  # apt-get --error-on=any

EPILOG = """\
exit codes:
  0   success / nothing pending        3   blocked by the policy file
  1   error                            4   finished, but a stage reported a problem
  2   usage error                      10  --plan: changes are pending
  75  another run holds the lock       130 interrupted

--plan never changes the system, needs no root, and writes no log.
"""


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="update-clean",
        description="Policy-aware APT and Snap maintenance with previews, a plan-only "
        "mode, package-state repair, logging and post-run auditing.",
        epilog=EPILOG,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument(
        "--plan",
        "--check",
        dest="plan",
        action="store_true",
        help="show what a run would do and change nothing (exit 10 if changes are pending)",
    )
    parser.add_argument("--json", action="store_true", help="with --plan: machine-readable output")
    parser.add_argument(
        "--refresh-indexes",
        action="store_true",
        help="with --plan: run apt-get update first (needs root; changes only apt's package lists)",
    )
    parser.add_argument(
        "--restart-report",
        action="store_true",
        help="read-only verdict: no restart / restart services / reboot, with reasons and the next "
        "command (exit 0 / 11 / 12; add --json for scripts and agents)",
    )
    parser.add_argument(
        "--restart",
        choices=["recommended", "services", "reboot"],
        metavar="{recommended,services,reboot}",
        help="act on the verdict, gracefully: hooks, then guests and containers stop cleanly, then "
        "restart services or reboot. Add --plan to preview.",
    )
    parser.add_argument("--ignore-blockers", action="store_true",
                        help="with --restart reboot: reboot even though the health checks say it is not safe")
    parser.add_argument("--hooks-dir", metavar="DIR",
                        help="restart hooks directory (default $UPDATE_CLEAN_HOOKS_DIR or /etc/update-clean/hooks.d)")
    parser.add_argument(
        "--yes",
        "-y",
        "--unattended",
        dest="yes",
        action="store_true",
        help="auto-approve the displayed plans; allow non-TTY use",
    )
    upgrade = parser.add_mutually_exclusive_group()
    upgrade.add_argument("--full", dest="full", action="store_true", default=True,
                         help="full-upgrade (default)")
    upgrade.add_argument("--safe-upgrade", "--safe", dest="full", action="store_false",
                         help="upgrade --with-new-pkgs; the upgrade stage never removes packages")
    cache = parser.add_mutually_exclusive_group()
    cache.add_argument("--clean-cache", dest="clean_all_cache", action="store_true", default=True,
                       help="delete the whole downloaded .deb cache (default)")
    cache.add_argument("--autoclean", dest="clean_all_cache", action="store_false",
                       help="delete only obsolete cached archives")
    parser.add_argument("--no-snap", action="store_true",
                        help="skip Snap refresh and old-revision cleanup")
    parser.add_argument("--no-snap-prune", action="store_true",
                        help="refresh Snaps but keep disabled old revisions")
    parser.add_argument("--no-rc-purge", action="store_true",
                        help="do not offer to purge residual 'rc' configurations")
    parser.add_argument("--policy", metavar="FILE",
                        help="policy file (default: $UPDATE_CLEAN_POLICY, "
                        "/etc/update-clean/policy.conf, then update-clean.policy next to this program)")
    parser.add_argument(
        "--color",
        choices=["auto", "always", "never"],
        default="auto",
        help="colour the output (default auto: on a terminal, off when piped or NO_COLOR is set)",
    )
    parser.add_argument("--ascii", action="store_true", help="draw with plain ASCII instead of Unicode glyphs")
    parser.add_argument("--verbose", "-v", action="store_true",
                        help="show every row of long tables instead of the first 20")
    parser.add_argument("--show-policy", action="store_true",
                        help="print the policy that applies to this host and exit")
    parser.add_argument("--host", metavar="NAME",
                        help="with --show-policy: apply @host rules as if running on NAME")
    parser.add_argument("--log-dir", metavar="DIR", help="log directory")
    parser.add_argument("--log-keep", type=int, metavar="N",
                        help="keep the newest N logs, including this run (default %d)" % DEFAULT_KEEP)
    parser.add_argument("--log-max-age-days", type=int, metavar="DAYS",
                        help="delete logs older than DAYS (default %d)" % DEFAULT_MAX_AGE_DAYS)
    parser.add_argument("--version", action="version", version="update-clean %s" % __version__)
    return parser


def _skipped_stages(args: argparse.Namespace) -> Set[str]:
    skip: Set[str] = set()
    if args.no_snap:
        skip |= {"snap-refresh", "snap-prune"}
    if args.no_snap_prune:
        skip.add("snap-prune")
    if args.no_rc_purge:
        skip.add("rc-purge")
    return skip


def _reexec_under_inhibit() -> None:
    """Block sleep/shutdown for the whole run by re-executing under systemd-inhibit."""
    if os.environ.get("UPDATE_CLEAN_INHIBITED") == "1":
        return
    if not os.path.isdir("/run/systemd/system") or not shutil.which("systemd-inhibit"):
        return
    probe = subprocess.run(
        ["systemd-inhibit", "--list"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    )
    if probe.returncode != 0:
        return
    os.environ["UPDATE_CLEAN_INHIBITED"] = "1"
    argv: List[str] = list(getattr(sys, "orig_argv", None) or [sys.executable] + sys.argv)
    os.execvp(
        "systemd-inhibit",
        [
            "systemd-inhibit",
            "--what=shutdown:sleep",
            "--who=update-clean",
            "--why=System package maintenance in progress",
            "--mode=block",
            *argv,
        ],
    )


def _check_apt_version(runner: Runner) -> None:
    result = runner.capture(["apt-get", "--version"])
    fields = result.stdout.split()
    version = fields[1] if result.returncode == 0 and len(fields) > 1 else ""
    if not version or not dpkg_compare(runner, version, "ge", MIN_APT):
        raise UsageError(
            "APT %s is too old for strict repository-error handling (--error-on=any); "
            "update APT first" % (version or "(not found)")
        )


def _make_ui(args: argparse.Namespace) -> Ui:
    return Ui.for_stream(sys.stdout, args.color, args.ascii)


def _run_plan(args: argparse.Namespace, policy: Policy, options: Options) -> int:
    ui = _make_ui(args)
    runner = Runner(Logger(None), plan_only=True, ui=ui)
    if args.refresh_indexes:
        if os.geteuid() != 0:
            raise UsageError("--refresh-indexes needs root (apt-get update); run it with sudo")
        runner.refresh_indexes(Context(runner, Logger(None), policy, options).apt_env)
    ctx = Context(runner, Logger(None), policy, options, ui=ui)
    report = build_plan(ctx)
    report.indexes_refreshed = args.refresh_indexes
    if args.json:
        print(json.dumps(report.as_dict(), indent=2, sort_keys=True))
    else:
        sys.stdout.write(render_plan(report, ui, args.verbose))
    return report.exit_code


def _utc_now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _raise_interrupt(signum: int, frame: object) -> None:
    raise KeyboardInterrupt


def _restart_context(policy: Policy, options: Options, ui: Ui) -> Context:
    runner = Runner(Logger(None), plan_only=True, ui=ui)
    return Context(runner, Logger(None), policy, options, ui=ui)


def _run_restart_report(args: argparse.Namespace, policy: Policy, options: Options) -> int:
    ui = _make_ui(args)
    ctx = _restart_context(policy, options, ui)
    advice = collect_advice(ctx)
    host, os_name = socket.gethostname(), pretty_os_name(ctx)
    if args.json:
        print(json.dumps({
            "schema_version": 1, "tool": "update-clean", "version": __version__, "host": host,
            "mode": "restart-report", "generated": _utc_now(), "exit_code": advice.exit_code,
            "restart": advice.as_dict(),
        }, indent=2, sort_keys=True))
    else:
        sys.stdout.write("\n".join(advice_lines(ui, advice, host, os_name)) + "\n" + advice.verdict_line() + "\n")
    return advice.exit_code


def _run_restart(args: argparse.Namespace, policy: Policy, options: Options) -> int:
    ui = _make_ui(args)
    hooks_root = Path(args.hooks_dir) if args.hooks_dir else hooks_dir()
    if args.plan:  # preview: read-only, needs no root
        ctx = _restart_context(policy, options, ui)
        advice = collect_advice(ctx)
        plan = build_restart_plan(ctx, advice, args.restart, hooks_root)
        if args.json:
            print(json.dumps({"schema_version": 1, "tool": "update-clean", "mode": "restart-plan",
                              "restart": advice.as_dict(), "plan": plan.as_dict()}, indent=2, sort_keys=True))
        else:
            host, os_name = socket.gethostname(), pretty_os_name(ctx)
            lines = advice_lines(ui, advice, host, os_name) + plan_lines(ui, plan) + [""]
            sys.stdout.write("\n".join(lines) + "\n" + advice.verdict_line() + "\n")
        return EXIT_OK
    if os.geteuid() != 0:
        raise UsageError("restarting needs root; use sudo (--plan previews it without root)")
    if not options.yes and not (sys.stdin.isatty() and sys.stdout.isatty()):
        raise UsageError("an interactive terminal is required (or pass --yes)")
    signal.signal(signal.SIGTERM, _raise_interrupt)

    log_dir = Path(args.log_dir) if args.log_dir else default_log_dir()
    keep = args.log_keep or policy.log_keep or DEFAULT_KEEP
    max_age = args.log_max_age_days or policy.log_max_age_days or DEFAULT_MAX_AGE_DAYS
    with exclusive_lock(lock_path()):
        log_path = new_log_path(log_dir)
        log = Logger(log_path)
        runner = Runner(log, ui=ui, unattended=options.yes)
        ctx = Context(runner, log, policy, options, ui=ui, log_path=log_path)
        started, host = _utc_now(), socket.gethostname()
        code, error, plan, outcome = EXIT_INTERRUPTED, "interrupted", None, None

        def write(exit_code: int, message: Optional[str]) -> None:
            if plan is None:
                return
            try:
                summary = restart_summary(
                    ctx, plan, outcome, exit_code, message, started, _utc_now(), log_path, host)
                write_summary(log_path, summary, latest="last-restart.json")
            except OSError as exc:
                log.warn("could not write the restart summary: %s" % exc)

        try:
            rotate_logs(log_dir, keep, max_age, current=log_path)
            advice = collect_advice(ctx)
            ctx.restart_advice = advice
            plan = build_restart_plan(ctx, advice, args.restart, hooks_root)
            log.info("")
            ctx.show(plan_lines(ui, plan))
            if plan.action == "none":
                code, error = EXIT_OK, None
                log.info(advice.verdict_line())
                return code
            if plan.problems:
                raise StageFailed("refusing to restart: " + "; ".join(plan.problems))
            if plan.blockers and not args.ignore_blockers:
                raise PolicyBlocked(
                    "a reboot is not safe right now: %s. Fix that first, or pass --ignore-blockers."
                    % "; ".join(plan.blockers)
                )
            question = "Reboot this machine now?" if plan.action == "reboot" else "Restart these services?"
            log.info("")
            if not ctx.confirm(question):
                raise StageFailed("declined; nothing was restarted")
            began = time.monotonic()
            outcome = execute_restart(ctx, plan, on_reboot=lambda: write(EXIT_OK, None))
            code, error = (EXIT_STAGE if ctx.problems else EXIT_OK), None
            ctx.show(restart_result_lines(ui, ctx, plan, outcome, time.monotonic() - began))
            return code
        except UpdateCleanError as exc:
            code, error = exc.exit_code, str(exc)
            ctx.finish_steps()
            ctx.show(failure_lines(ui, str(exc), code, log_path))
            return code
        except Exception as exc:
            code, error = EXIT_ERROR, "unexpected %s: %s" % (type(exc).__name__, exc)
            raise
        finally:
            write(code, error)
            log.close()


def _run_apply(args: argparse.Namespace, policy: Policy, options: Options) -> int:
    if os.geteuid() != 0:
        raise UsageError("a maintenance run needs root; use sudo (--plan works without it)")
    if not options.yes and not (sys.stdin.isatty() and sys.stdout.isatty()):
        raise UsageError("an interactive terminal is required (or pass --yes)")
    _reexec_under_inhibit()
    signal.signal(signal.SIGTERM, _raise_interrupt)  # a stop request is an orderly interrupt

    log_dir = Path(args.log_dir) if args.log_dir else default_log_dir()
    keep = args.log_keep or policy.log_keep or DEFAULT_KEEP
    max_age = args.log_max_age_days or policy.log_max_age_days or DEFAULT_MAX_AGE_DAYS

    with exclusive_lock(lock_path()):
        log_path = new_log_path(log_dir)
        log = Logger(log_path)
        ui = _make_ui(args)
        runner = Runner(log, ui=ui, unattended=options.yes)
        ctx = Context(runner, log, policy, options, ui=ui, log_path=log_path)
        started = _utc_now()
        code, error = EXIT_INTERRUPTED, "interrupted"  # what a KeyboardInterrupt leaves behind
        try:
            removed = rotate_logs(log_dir, keep, max_age, current=log_path)
            problem = insecure_reason(policy.source) if policy.source else None
            if problem:
                ctx.preflight.append(("warn", "policy file may not be trustworthy: %s" % problem))
            if removed:
                plural = "" if len(removed) == 1 else "s"
                ctx.preflight.append(("muted", "rotated %d old log%s" % (len(removed), plural)))
            _check_apt_version(runner)
            code, error = run_apply(ctx), None
            return code
        except UpdateCleanError as exc:
            code, error = exc.exit_code, str(exc)
            ctx.finish_steps()
            ctx.show(failure_lines(ui, str(exc), code, log_path))
            return code
        except Exception as exc:
            code, error = EXIT_ERROR, "unexpected %s: %s" % (type(exc).__name__, exc)
            raise
        finally:
            try:
                summary = run_summary(
                    ctx, code, error, started, _utc_now(), log_path, socket.gethostname()
                )
                write_summary(log_path, summary)
            except OSError as exc:
                log.warn("could not write the run summary: %s" % exc)
            log.close()


def _show_policy(policy: Policy, host: str, width: int = 100) -> int:
    print("Policy file: %s" % (policy.source or "none (no restrictions)"))
    print("Rules for host: %s" % host)
    rules = policy.summary()
    for rule in rules or ["(no rules apply)"]:
        print(textwrap.fill(rule, width=width - 2, initial_indent="  ", subsequent_indent="      ",
                            break_long_words=False, break_on_hyphens=False))
    problem = insecure_reason(policy.source) if policy.source else None
    if problem:
        print("Warning: this file may not be trustworthy: %s" % problem)
    return 0


def main(argv: Optional[List[str]] = None) -> int:
    args = build_parser().parse_args(argv)
    try:
        if args.json and not (args.plan or args.restart_report):
            raise UsageError("--json is only valid with --plan or --restart-report")
        if args.restart_report and (args.restart or args.plan):
            raise UsageError("--restart-report stands alone; do not combine it with --restart or --plan")
        if args.ignore_blockers and not args.restart:
            raise UsageError("--ignore-blockers is only valid with --restart")
        if args.refresh_indexes and not args.plan:
            raise UsageError("--refresh-indexes is only valid with --plan")
        if args.host and not args.show_policy:
            raise UsageError("--host is only valid with --show-policy")
        executable_dir = Path(sys.argv[0]).resolve().parent if sys.argv and sys.argv[0] else None
        policy = load_policy(args.policy, executable_dir, hostname=args.host)
        if args.show_policy:
            return _show_policy(policy, args.host or socket.gethostname(), _make_ui(args).width)
        options = Options(
            yes=args.yes,
            full=args.full,
            clean_all_cache=args.clean_all_cache,
            skip=_skipped_stages(args),
            verbose=args.verbose,
        )
        if args.restart_report:
            return _run_restart_report(args, policy, options)
        if args.restart:
            return _run_restart(args, policy, options)
        if args.plan:
            return _run_plan(args, policy, options)
        return _run_apply(args, policy, options)
    except UpdateCleanError as exc:
        print("ERROR: %s" % exc, file=sys.stderr)
        return exc.exit_code
    except KeyboardInterrupt:
        print("\nInterrupted. Package tools may need recovery on the next run.", file=sys.stderr)
        return EXIT_INTERRUPTED


if __name__ == "__main__":
    sys.exit(main())
