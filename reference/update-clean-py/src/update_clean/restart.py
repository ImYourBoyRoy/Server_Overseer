# SPDX-License-Identifier: Apache-2.0
"""Restarting gracefully: stop what must stop cleanly, restart, verify. Never forces anything.

update-clean reports a restart verdict on its own (advice.py) but never acts on it unasked.
``update-clean --restart ...`` is the explicit step: it runs this pipeline.

    pre-restart hooks  ->  graceful stops (libvirt guests, Docker containers)  ->
    restart services | reboot  ->  (services) restart what was stopped, post-restart hooks, verify

* Libvirt guests get ``virsh shutdown`` (guest agent, then ACPI) and are waited for. A guest that
  does not stop in time aborts the restart: there is no ``virsh destroy`` and no kill. Guests
  that need a guest-native shutdown (SSH, WinRM) are the job of a pre-restart hook or of the
  orchestrator, which runs before this does.
* Hooks are scripts in ``/etc/update-clean/hooks.d/{pre,post}-restart.d/``. They are the only
  place a command comes from outside the program, so each must be a regular file owned by root,
  executable, and not writable by group or others, in a directory with the same properties; any
  other hook is refused and blocks the restart. A failing pre hook stops the restart.
"""

from __future__ import annotations

import os
import re
import socket
import stat
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Dict, List, Optional, Sequence

from update_clean.advice import ACTION_NONE, ACTION_REBOOT, ACTION_SERVICES, RestartAdvice
from update_clean.context import Context
from update_clean.errors import StageFailed
from update_clean.health import service_states, services_that_regressed
from update_clean.ui import Ui

DEFAULT_HOOKS_DIR = Path("/etc/update-clean/hooks.d")
ENV_HOOKS_DIR = "UPDATE_CLEAN_HOOKS_DIR"
_HOOK_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_.-]*$")
_SKIP_SUFFIXES = (".dpkg-old", ".dpkg-new", ".dpkg-dist", ".bak", ".orig", ".swp", "~")
DOCKER_UNITS = ("docker.service", "docker.socket", "containerd.service")
VIRSH = ["virsh", "-c", "qemu:///system"]
POLL_SECONDS = 5


# --------------------------------------------------------------------------------- hooks


@dataclass(frozen=True)
class Hook:
    path: str
    phase: str  # "pre" or "post"
    problem: Optional[str] = None  # why it will not be run

    @property
    def name(self) -> str:
        return Path(self.path).name


def hooks_dir(env: Optional[Dict[str, str]] = None) -> Path:
    env = os.environ if env is None else env
    return Path(env[ENV_HOOKS_DIR]) if env.get(ENV_HOOKS_DIR) else DEFAULT_HOOKS_DIR


def _trust_problem(path: Path, euid: int, need_exec: bool) -> Optional[str]:
    info = os.lstat(str(path))
    if stat.S_ISLNK(info.st_mode):
        return "is a symbolic link"
    if need_exec and not stat.S_ISREG(info.st_mode):
        return "is not a regular file"
    if info.st_uid not in (0, euid):
        return "is owned by uid %d (must be root)" % info.st_uid
    if info.st_mode & 0o022:
        return "is writable by group or others"
    if need_exec and not info.st_mode & 0o111:
        return "is not executable"
    return None


def discover_hooks(root: Path, phase: str, euid: Optional[int] = None) -> List[Hook]:
    """Hooks for ``phase`` in run order. An untrustworthy hook, or directory, comes back with a
    ``problem`` and must not be run."""
    euid = os.geteuid() if euid is None else euid
    directory = root / ("%s-restart.d" % phase)
    if not directory.is_dir():
        return []
    problem = _trust_problem(directory, euid, need_exec=False)
    if problem:
        return [Hook(str(directory), phase, "the hook directory " + problem)]
    hooks = []
    for entry in sorted(directory.iterdir()):
        if _HOOK_NAME.match(entry.name) and not entry.name.endswith(_SKIP_SUFFIXES):
            hooks.append(Hook(str(entry), phase, _trust_problem(entry, euid, need_exec=True)))
    return hooks


# ---------------------------------------------------------------------------------- plan


@dataclass
class RestartPlan:
    requested: str  # recommended | services | reboot
    action: str  # none | services | reboot
    units: List[str] = field(default_factory=list)  # services to restart
    left_for_reboot: List[str] = field(default_factory=list)  # units that only a reboot may fix
    handlers: List[str] = field(default_factory=list)  # built-in graceful handlers that will run
    pre_hooks: List[Hook] = field(default_factory=list)
    post_hooks: List[Hook] = field(default_factory=list)
    guests: List[str] = field(default_factory=list)
    blockers: List[str] = field(default_factory=list)
    problems: List[str] = field(default_factory=list)  # refuse to execute while any remain
    notes: List[str] = field(default_factory=list)

    def as_dict(self) -> dict:
        return {
            "requested": self.requested,
            "action": self.action,
            "services": self.units,
            "left_for_reboot": self.left_for_reboot,
            "graceful_handlers": self.handlers,
            "pre_hooks": [h.name for h in self.pre_hooks],
            "post_hooks": [h.name for h in self.post_hooks],
            "guests_stopped_first": self.guests,
            "blockers": self.blockers,
            "problems": self.problems,
            "notes": self.notes,
        }


def build_restart_plan(
    ctx: Context, advice: RestartAdvice, requested: str, hooks_root: Path, euid: Optional[int] = None
) -> RestartPlan:
    if requested == "recommended":
        action = {ACTION_REBOOT: "reboot", ACTION_SERVICES: "services", ACTION_NONE: "none"}[advice.action]
    else:
        action = requested
    plan = RestartPlan(requested=requested, action=action, notes=list(advice.notes))
    if action == "none":
        return plan

    graceful = ctx.policy.graceful
    if action == "services":
        plan.units = advice.restartable_services
        plan.left_for_reboot = list(advice.unsafe_services)
        if any(unit in DOCKER_UNITS for unit in plan.units) and "docker" in graceful:
            plan.handlers = ["docker"]  # a docker restart stops its containers
        if not advice.services_known:
            plan.notes.append("cannot tell which services need a restart without root")
        if advice.action == ACTION_REBOOT:
            plan.notes.append("a reboot is still needed afterwards: " + advice.reasons[0])
    else:
        plan.handlers = list(graceful)
        plan.blockers = list(advice.blockers)
        plan.guests = list(advice.guests)

    plan.pre_hooks = discover_hooks(hooks_root, "pre", euid)
    plan.post_hooks = discover_hooks(hooks_root, "post", euid) if action == "services" else []
    for hook in plan.pre_hooks + plan.post_hooks:
        if hook.problem and hook.problem.startswith("the hook directory"):
            plan.problems.append("%s (%s)" % (hook.problem, hook.path))
        elif hook.problem:
            plan.problems.append("hook %s %s" % (hook.name, hook.problem))
    return plan


def plan_lines(ui: Ui, plan: RestartPlan) -> List[str]:
    if plan.action == "none":
        return ["", ui.line("ok", "no restart is needed")]
    out = ui.heading("Restart plan", "reboot" if plan.action == "reboot" else "restart services")
    pairs = [("Hooks first", ", ".join(h.name for h in plan.pre_hooks) or ui.muted("none"))]
    stops: List[str] = []
    if "libvirt" in plan.handlers:
        guests = [g[len("libvirt:"):] for g in plan.guests if g.startswith("libvirt:")]
        stops.append("libvirt guests (%s)" % (", ".join(guests) if guests else "none running"))
    if "docker" in plan.handlers:
        boxes = [g[len("docker:"):] for g in plan.guests if g.startswith("docker:")]
        stops.append("docker containers (%s)" % (", ".join(boxes) if boxes else "those running"))
    nothing = ui.muted("nothing (no graceful handler applies)")
    pairs.append(("Then stops", "; ".join(stops) + " gracefully" if stops else nothing))
    if plan.action == "services":
        pairs.append(("Restarts", ", ".join(plan.units) or ui.muted("nothing safe to restart")))
        if plan.left_for_reboot:
            pairs.append(("Left alone", ", ".join(plan.left_for_reboot) + "  (a reboot is the safe fix)"))
        if plan.post_hooks:
            pairs.append(("Hooks after", ", ".join(h.name for h in plan.post_hooks)))
    else:
        pairs.append(("Then", "systemctl reboot  (graceful; never a forced power-off)"))
    for index, blocker in enumerate(plan.blockers):
        pairs.append(("Not safe" if index == 0 else "", blocker, "bad"))
    for index, problem in enumerate(plan.problems):
        pairs.append(("Refused" if index == 0 else "", problem, "bad"))
    pairs += [("Note", note) for note in plan.notes]
    return out + ui.kv(pairs)


# ------------------------------------------------------------------------------- handlers


def _timeout_seconds(ctx: Context) -> int:
    return ctx.policy.graceful_timeout_minutes * 60


def _libvirt_running(ctx: Context) -> List[str]:
    result = ctx.runner.capture([*VIRSH, "list", "--name"])
    return [line.strip() for line in result.stdout.splitlines() if line.strip()] if result.returncode == 0 else []


def graceful_libvirt(ctx: Context) -> List[str]:
    """Ask every running guest to shut down (guest agent, then ACPI) and wait. Never forces."""
    names = _libvirt_running(ctx)
    if not names:
        ctx.ok("no libvirt guests are running")
        return []
    ctx.show(ctx.ui.columns(names, ctx.row_cap))
    for name in names:
        ctx.runner.mutate([*VIRSH, "shutdown", name, "--mode", "agent,acpi"], check=False, echo=False)
    limit, waited = _timeout_seconds(ctx), 0
    remaining = names
    while True:
        remaining = [name for name in _libvirt_running(ctx) if name in names]
        if not remaining:
            break
        if waited >= limit:
            raise StageFailed(
                "%d libvirt guest%s still running after %d min: %s. Nothing was forced off (no destroy, "
                "no kill) and nothing was restarted. Shut them down with their own tooling and retry."
                % (len(remaining), "" if len(remaining) == 1 else "s", limit // 60, ", ".join(remaining))
            )
        ctx.sleep(POLL_SECONDS)
        waited += POLL_SECONDS
    ctx.changes["guests_stopped"] = len(names)
    took = " in %ds" % waited if waited else ""
    ctx.ok("%d guest%s shut down cleanly%s" % (len(names), "" if len(names) == 1 else "s", took))
    return names


def graceful_docker_stop(ctx: Context) -> List[str]:
    """Stop running containers with a grace period; returns those that are now stopped."""
    ids = ctx.runner.capture(["docker", "ps", "-q"]).stdout.split()
    if not ids:
        ctx.ok("no docker containers are running")
        return []
    ctx.runner.mutate(["docker", "stop", "-t", str(_timeout_seconds(ctx)), *ids], check=False, echo=True)
    still = set(ctx.runner.capture(["docker", "ps", "-q"]).stdout.split())
    stopped = [cid for cid in ids if cid not in still]
    if still:
        ctx.problems.append("%d docker container%s did not stop" % (len(still), "" if len(still) == 1 else "s"))
        ctx.warn("%d container%s did not stop in time" % (len(still), "" if len(still) == 1 else "s"))
    ctx.changes["containers_stopped"] = len(stopped)
    ctx.ok("%d container%s stopped" % (len(stopped), "" if len(stopped) == 1 else "s"))
    return stopped


# ------------------------------------------------------------------------------ execution


@dataclass
class RestartOutcome:
    action: str
    restarted: List[str] = field(default_factory=list)
    failed: List[str] = field(default_factory=list)
    guests_stopped: List[str] = field(default_factory=list)
    containers_stopped: List[str] = field(default_factory=list)
    reboot_requested: bool = False


def _hook_env(ctx: Context, plan: RestartPlan, phase: str) -> Dict[str, str]:
    return {
        "UPDATE_CLEAN_ACTION": plan.action,
        "UPDATE_CLEAN_PHASE": phase,
        "UPDATE_CLEAN_SERVICES": " ".join(plan.units),
        "UPDATE_CLEAN_TIMEOUT": str(_timeout_seconds(ctx)),
        "UPDATE_CLEAN_HOST": socket.gethostname(),
    }


def _run_hooks(ctx: Context, plan: RestartPlan, hooks: Sequence[Hook], phase: str) -> None:
    if not hooks:
        ctx.note("no %s-restart hooks" % phase)
        return
    for hook in hooks:
        code = ctx.runner.mutate(
            [hook.path], env=_hook_env(ctx, plan, phase), check=False, timeout=_timeout_seconds(ctx)
        )
        if code == 0:
            ctx.ok("%s finished" % hook.name)
        elif phase == "pre":
            raise StageFailed("pre-restart hook %s failed (exit %d); nothing was restarted" % (hook.name, code))
        else:
            ctx.problems.append("post-restart hook %s failed (exit %d)" % (hook.name, code))
            ctx.warn("%s failed (exit %d)" % (hook.name, code))


def execute_restart(
    ctx: Context, plan: RestartPlan, on_reboot: Callable[[], None] = lambda: None
) -> RestartOutcome:
    outcome = RestartOutcome(plan.action)
    if plan.action == "none":
        return outcome
    reboot = plan.action == "reboot"
    ctx.begin_steps(3 if reboot else 4)
    ctx.services_before = service_states(ctx, ctx.policy.require_services)

    ctx.step("Running pre-restart hooks")
    _run_hooks(ctx, plan, plan.pre_hooks, "pre")

    ctx.step("Stopping guests and containers gracefully")
    if not plan.handlers:
        ctx.note("no graceful handler applies (see the policy 'graceful' rule)")
    if "libvirt" in plan.handlers:
        outcome.guests_stopped = graceful_libvirt(ctx)
    if "docker" in plan.handlers:
        outcome.containers_stopped = graceful_docker_stop(ctx)

    if reboot:
        ctx.step("Rebooting")
        ctx.warn("rebooting now; this session will end")
        on_reboot()  # the summary and log are written before the machine goes down
        code = ctx.runner.mutate(["systemctl", "reboot"], check=False)
        if code != 0:
            raise StageFailed("systemctl reboot exited with status %d" % code)
        outcome.reboot_requested = True
        ctx.finish_steps()
        return outcome

    ctx.step("Restarting services")
    for unit in plan.units:
        # try-restart: restart only if it is running, and never start something that was stopped.
        if ctx.runner.mutate(["systemctl", "try-restart", unit], check=False) == 0:
            outcome.restarted.append(unit)
        else:
            outcome.failed.append(unit)
            ctx.problems.append("restarting %s failed" % unit)
            ctx.warn("restarting %s failed" % unit)
    if outcome.restarted:
        ctx.changes["services_restarted"] = len(outcome.restarted)
        ctx.ok("restarted %s" % ", ".join(outcome.restarted))
    if outcome.containers_stopped:
        ctx.runner.mutate(["docker", "start", *outcome.containers_stopped], check=False)
        ctx.ok("started %d container%s again" % (
            len(outcome.containers_stopped), "" if len(outcome.containers_stopped) == 1 else "s"))
    if plan.left_for_reboot:
        ctx.note("left for a reboot: " + ", ".join(plan.left_for_reboot))

    ctx.step("Running post-restart hooks and verifying")
    _run_hooks(ctx, plan, plan.post_hooks, "post")
    broken = services_that_regressed(ctx)
    for message in broken:
        ctx.problems.append(message)
        ctx.warn(message)
    if ctx.services_before and not broken:
        ctx.ok("required services are running")
    ctx.finish_steps()
    return outcome


def restart_summary(
    ctx: Context,
    plan: RestartPlan,
    outcome: Optional[RestartOutcome],
    exit_code: int,
    error: Optional[str],
    started: str,
    finished: str,
    log_path: Path,
    host: str,
) -> dict:
    """The machine-readable record of a restart run (``last-restart.json``)."""
    from update_clean import __version__

    return {
        "schema_version": 1,
        "tool": "update-clean",
        "version": __version__,
        "host": host,
        "mode": "restart",
        "requested": plan.requested,
        "action": plan.action,
        "unattended": ctx.options.yes,
        "started": started,
        "finished": finished,
        "exit_code": exit_code,
        "ok": exit_code == 0,
        "error": error,
        "problems": list(ctx.problems),
        "restarted": outcome.restarted if outcome else [],
        "failed": outcome.failed if outcome else [],
        "guests_stopped": outcome.guests_stopped if outcome else [],
        "containers_stopped": outcome.containers_stopped if outcome else [],
        "reboot_requested": bool(outcome and outcome.reboot_requested),
        "plan": plan.as_dict(),
        "log": str(log_path),
    }


def result_lines(ui: Ui, ctx: Context, plan: RestartPlan, outcome: RestartOutcome, duration: float) -> List[str]:
    from update_clean.ui import format_duration

    if outcome.reboot_requested:
        badge, text = ui.badge("REBOOTING", "warn"), "the machine is going down now"
    elif ctx.problems:
        badge, text = ui.badge("FINISHED WITH PROBLEMS", "warn"), "%d problem%s" % (
            len(ctx.problems), "" if len(ctx.problems) == 1 else "s")
    else:
        badge, text = ui.badge("DONE", "ok"), "services restarted"
    lines = ["", ui.rule(), ui.pad("%s  %s" % (badge, text), ui.muted(format_duration(duration)))]
    pairs: List[Sequence[str]] = []
    if outcome.guests_stopped:
        count = len(outcome.guests_stopped)
        pairs.append(("Stopped", "%d guest%s" % (count, "" if count == 1 else "s")))
    if outcome.containers_stopped:
        pairs.append(("Containers", "%d stopped%s" % (
            len(outcome.containers_stopped), "" if plan.action == "reboot" else ", then started again")))
    if outcome.restarted:
        pairs.append(("Restarted", ", ".join(outcome.restarted)))
    if plan.left_for_reboot:
        pairs.append(("Left alone", ", ".join(plan.left_for_reboot) + "  (reboot to fix)"))
    for index, problem in enumerate(ctx.problems):
        pairs.append(("Problems" if index == 0 else "", problem))
    if ctx.log_path:
        pairs.append(("Log", str(ctx.log_path)))
    return lines + [""] + ui.kv(pairs) + [""]
