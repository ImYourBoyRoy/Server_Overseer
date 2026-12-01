# SPDX-License-Identifier: Apache-2.0
"""The restart verdict, and the graceful restart pipeline that acts on it."""

import json
import os
import tempfile
import time
import unittest
from pathlib import Path

import support  # noqa: F401
from stubhost import healthy_host, have_real_dpkg
from support import ContextCase, KERNEL_QUERY_KEY, make_fake
from test_integration import IntegrationCase
from update_clean.advice import (
    ACTION_NONE,
    ACTION_REBOOT,
    ACTION_SERVICES,
    advice_lines,
    collect_advice,
    is_unsafe_to_restart,
)
from update_clean.apply import run_apply, run_summary
from update_clean.context import Options
from update_clean.errors import EXIT_OK, EXIT_REBOOT, EXIT_RESTART_SERVICES, StageFailed
from update_clean.logs import Logger
from update_clean.policy import parse_policy
from update_clean.restart import (
    build_restart_plan,
    discover_hooks,
    execute_restart,
    plan_lines,
    restart_summary,
)
from update_clean.runner import Result, Runner
from update_clean.ui import Ui

VIRSH_LIST = "virsh -c qemu:///system list --name"
DKMS_BROKEN = "nvidia-srv/580, 7.0.0-43-generic, x86_64: installed\nnvidia-srv/580, 7.0.0-44-generic, x86_64: built\n"
KERNELS = "linux-image-7.0.0-43-generic \tii \nlinux-image-7.0.0-44-generic \tii \n"


def policy(text):
    return parse_policy(text, "test.policy", "testhost")


class Base(ContextCase):
    def ctx(self, fake, text="", root=True, tools=("needrestart",), kernel="7.0.0-44-generic"):
        ctx = self.context(fake, policy(text), Options(yes=True), snap=False)
        ctx.which = lambda name: "/usr/bin/" + name if name in tools else None
        ctx.is_root = lambda: root
        ctx.running_kernel = lambda: kernel
        return ctx

    def needrestart(self, fake, ksta=1, services=()):
        text = "NEEDRESTART-VER: 3.6\nNEEDRESTART-KSTA: %d\n" % ksta
        text += "".join("NEEDRESTART-SVC: %s\n" % s for s in services)
        fake.on("needrestart -b -r l", text)


class AdviceVerdicts(Base):
    def test_a_clean_machine_needs_no_restart(self):
        fake = make_fake(snap=False)
        self.needrestart(fake)
        advice = collect_advice(self.ctx(fake))
        self.assertEqual(advice.action, ACTION_NONE)
        self.assertEqual(advice.exit_code, EXIT_OK)
        self.assertEqual(advice.next_steps, [])
        self.assertEqual(advice.headline, "no restart needed")
        self.assertEqual(advice.verdict_line(), "update-clean-restart: action=none services=- reasons=0 blockers=0")

    def test_stale_services_alone_mean_restart_services(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("docker.service", "ssh.service"))
        advice = collect_advice(self.ctx(fake))
        self.assertEqual(advice.action, ACTION_SERVICES)
        self.assertEqual(advice.exit_code, EXIT_RESTART_SERVICES)
        self.assertEqual(advice.next_steps, ["sudo update-clean --restart services"])
        self.assertEqual(advice.headline, "2 services still run old code; restart them")
        self.assertEqual(advice.restartable_services, ["docker.service", "ssh.service"])
        self.assertIn("services=docker.service,ssh.service", advice.verdict_line())

    def test_one_stale_service_reads_naturally(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("docker.service",))
        self.assertEqual(collect_advice(self.ctx(fake)).headline, "1 service still runs old code; restart it")

    def test_a_newer_installed_kernel_means_reboot(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        self.needrestart(fake, ksta=3, services=("docker.service",))
        advice = collect_advice(self.ctx(fake, kernel="7.0.0-43-generic"))
        self.assertEqual(advice.action, ACTION_REBOOT)
        self.assertEqual(advice.exit_code, EXIT_REBOOT)
        self.assertEqual(advice.reasons, ["running kernel 7.0.0-43-generic, newest installed 7.0.0-44-generic"])
        self.assertEqual(advice.services, ["docker.service"])  # a reboot restarts them too
        self.assertEqual(advice.next_steps, ["sudo update-clean --restart reboot"])
        self.assertTrue(advice.headline.startswith("reboot recommended: running kernel"))

    def test_a_package_listed_twice_in_the_hosts_file_is_shown_once(self):
        fake = make_fake(snap=False)
        self.needrestart(fake)
        ctx = self.ctx(fake)
        (self.tmp / "reboot-required").write_text("")
        (self.tmp / "reboot-required.pkgs").write_text("libc6\nlibc6\nlinux-base\nlibc6\n")
        self.assertEqual(collect_advice(ctx).packages, ["libc6", "linux-base"])

    def test_a_package_reboot_request_is_a_reason_with_the_packages(self):
        fake = make_fake(snap=False)
        self.needrestart(fake)
        ctx = self.ctx(fake)
        (self.tmp / "reboot-required").write_text("")
        (self.tmp / "reboot-required.pkgs").write_text("linux-base libc6\n")
        advice = collect_advice(ctx)
        self.assertEqual(advice.reasons, ["a package asked for a reboot (linux-base, libc6)"])
        self.assertEqual(advice.packages, ["linux-base", "libc6"])

    def test_a_service_that_cannot_be_restarted_safely_turns_the_verdict_into_a_reboot(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("docker.service", "systemd-logind.service", "dbus.service"))
        advice = collect_advice(self.ctx(fake))
        self.assertEqual(advice.action, ACTION_REBOOT)
        self.assertEqual(advice.unsafe_services, ["systemd-logind.service", "dbus.service"])
        self.assertEqual(advice.restartable_services, ["docker.service"])
        self.assertIn("systemd-logind.service cannot be restarted safely while the system runs", advice.reasons)

    def test_never_restart_extends_the_unsafe_list(self):
        self.assertFalse(is_unsafe_to_restart("ssh.service"))
        self.assertFalse(is_unsafe_to_restart("docker.service"))
        self.assertTrue(is_unsafe_to_restart("user@1000.service"))
        self.assertTrue(is_unsafe_to_restart("NetworkManager.service"))
        self.assertTrue(is_unsafe_to_restart("ssh.service", extra=("ssh*",)))
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("ollama.service",))
        advice = collect_advice(self.ctx(fake, "never-restart ollama.service"))
        self.assertEqual(advice.action, ACTION_REBOOT)

    def test_dkms_trouble_is_a_blocker_that_makes_the_reboot_unsafe(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        fake.on("dkms status", DKMS_BROKEN)
        self.needrestart(fake, ksta=3)
        advice = collect_advice(self.ctx(fake, kernel="7.0.0-43-generic", tools=("needrestart", "dkms")))
        self.assertEqual(advice.action, ACTION_REBOOT)
        self.assertEqual(len(advice.blockers), 1)
        self.assertIn("a reboot would leave the device without its driver", advice.blockers[0])
        self.assertFalse(advice.as_dict()["reboot_safe"])

    def test_running_guests_a_reboot_would_stop_are_listed_with_their_kind(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        self.needrestart(fake, ksta=3)
        fake.on(VIRSH_LIST, "win-guest\nmacOS\n\n")
        fake.on("docker ps --format {{.Names}}", "ollama\nweb\n")
        advice = collect_advice(self.ctx(fake, kernel="7.0.0-43-generic", tools=("needrestart", "virsh", "docker")))
        self.assertEqual(advice.guests, ["libvirt:win-guest", "libvirt:macOS", "docker:ollama", "docker:web"])

    def test_without_root_the_service_list_is_unknown_and_says_so(self):
        advice = collect_advice(self.ctx(make_fake(snap=False), root=False))
        self.assertFalse(advice.services_known)
        self.assertIn("run as root for the list of services that need a restart", advice.notes)
        self.assertEqual(advice.guests, [])

    def test_policy_notes_travel_with_the_verdict(self):
        fake = make_fake(snap=False)
        self.needrestart(fake)
        advice = collect_advice(self.ctx(fake, 'restart-note "Run vm-shutdown first."\nrestart-note "Then reboot."'))
        self.assertEqual(advice.notes, ["Run vm-shutdown first.", "Then reboot."])

    def test_a_driver_mismatch_is_a_reboot_reason_and_extra_reasons_are_not_repeated(self):
        fake = make_fake(snap=False)
        self.needrestart(fake)
        fake.on("nvidia-smi -L", "", rc=18, stderr="Failed to initialize NVML: Driver/library version mismatch\n")
        ctx = self.ctx(fake, tools=("needrestart", "nvidia-smi"))
        mismatch = "NVIDIA driver libraries are newer than the loaded kernel module"
        advice = collect_advice(ctx, extra_reasons=[mismatch])
        self.assertEqual(advice.reasons, [mismatch])  # once, not twice

    def test_the_json_form_is_complete_and_serialisable(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        self.needrestart(fake, ksta=3, services=("docker.service",))
        data = json.loads(json.dumps(collect_advice(self.ctx(fake, kernel="7.0.0-43-generic")).as_dict()))
        self.assertEqual(
            sorted(data),
            sorted(["action", "headline", "reasons", "services", "unsafe_services", "services_known", "blockers",
                    "reboot_safe", "guests_stopped_first", "notes", "packages", "kernel", "next_steps"]),
        )
        self.assertEqual(data["action"], "reboot")
        self.assertTrue(data["reboot_safe"])
        self.assertTrue(data["kernel"]["reboot_needed"])

    def test_the_screen_shows_a_badge_the_reasons_and_the_next_command(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        self.needrestart(fake, ksta=3, services=("docker.service", "systemd-logind.service"))
        advice = collect_advice(self.ctx(fake, kernel="7.0.0-43-generic"))
        text = "\n".join(advice_lines(Ui.plain(), advice, "gpu-01", "Ubuntu"))
        self.assertIn("REBOOT RECOMMENDED", text)
        self.assertIn("exit 12", text)
        self.assertRegex(text, r"Kernel\s+running 7\.0\.0-43-generic · 7\.0\.0-44-generic installed")
        self.assertIn("systemd-logind.service (reboot only)", text)
        self.assertRegex(text, r"Next\s+sudo update-clean --restart reboot")
        for line in text.splitlines():
            self.assertLessEqual(len(line), 100)

    def test_no_restart_screen_is_green_and_quiet(self):
        fake = make_fake(snap=False)
        self.needrestart(fake)
        text = "\n".join(advice_lines(Ui.plain(), collect_advice(self.ctx(fake))))
        self.assertIn("NO RESTART NEEDED", text)
        self.assertNotIn("Next", text)


class VerdictInTheRun(Base):
    def test_the_run_ends_with_the_plain_marker_line_and_a_next_step(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        self.needrestart(fake, ksta=3, services=("docker.service",))
        ctx = self.ctx(fake, kernel="7.0.0-43-generic")
        run_apply(ctx)
        lines = self.out.getvalue().rstrip("\n").splitlines()
        self.assertTrue(lines[-1].startswith("update-clean-restart: action=reboot services=docker.service"), lines[-1])
        self.assertRegex(self.out.getvalue(), r"Next\s+sudo update-clean --restart reboot")

    def test_a_clean_run_says_no_restart_and_still_ends_with_the_marker(self):
        fake = make_fake(snap=False)
        self.needrestart(fake)
        run_apply(self.ctx(fake))
        self.assertRegex(self.out.getvalue(), r"Restart\s+none needed")
        self.assertTrue(self.out.getvalue().rstrip().splitlines()[-1].startswith("update-clean-restart: action=none"))

    def test_the_summary_carries_the_whole_advice_for_an_agent(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("docker.service",))
        ctx = self.ctx(fake)
        run_apply(ctx)
        data = run_summary(ctx, 0, None, "s", "f", self.tmp / "x.log", "h")
        self.assertEqual(data["restart"]["action"], "restart-services")
        self.assertEqual(data["restart"]["next_steps"], ["sudo update-clean --restart services"])
        self.assertEqual(data["restart_services"], ["docker.service"])

    def test_policy_notes_appear_in_the_result_block(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        self.needrestart(fake, ksta=3)
        ctx = self.ctx(fake, 'restart-note "Shut guests down with vm-shutdown first."', kernel="7.0.0-43-generic")
        run_apply(ctx)
        self.assertRegex(self.out.getvalue(), r"Note\s+Shut guests down with vm-shutdown first\.")


class Hooks(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.pre = self.root / "pre-restart.d"
        self.pre.mkdir()
        os.chmod(self.pre, 0o755)

    def hook(self, name, mode=0o755, body="#!/bin/sh\nexit 0\n"):
        path = self.pre / name
        path.write_text(body)
        os.chmod(path, mode)
        return path

    def found(self):
        return [(h.name, h.problem) for h in discover_hooks(self.root, "pre")]

    def test_trustworthy_hooks_run_in_name_order(self):
        self.hook("20-docker")
        self.hook("10-guests.sh")
        self.assertEqual(self.found(), [("10-guests.sh", None), ("20-docker", None)])

    def test_unsafe_hooks_are_reported_not_run(self):
        self.hook("a-writable", mode=0o777)
        self.hook("b-group-writable", mode=0o775)
        self.hook("c-not-executable", mode=0o644)
        (self.pre / "d-link").symlink_to(self.pre / "a-writable")
        problems = dict(self.found())
        self.assertIn("writable by group or others", problems["a-writable"])
        self.assertIn("writable by group or others", problems["b-group-writable"])
        self.assertIn("not executable", problems["c-not-executable"])
        self.assertIn("symbolic link", problems["d-link"])

    def test_another_users_hook_directory_and_hooks_are_refused(self):
        self.hook("owned")
        hooks = discover_hooks(self.root, "pre", euid=os.geteuid() + 4321)
        self.assertEqual(len(hooks), 1)  # the directory is not root's, so nothing in it is trusted
        self.assertIn("the hook directory is owned by uid", hooks[0].problem)

    def test_a_writable_hook_directory_poisons_everything_in_it(self):
        self.hook("10-fine")
        os.chmod(self.pre, 0o777)
        hooks = discover_hooks(self.root, "pre")
        self.assertEqual(len(hooks), 1)
        self.assertIn("the hook directory is writable by group or others", hooks[0].problem)

    def test_backup_and_hidden_files_are_ignored(self):
        for name in ("10-real", ".hidden", "10-real.bak", "10-real~", "10-real.dpkg-old", "has space"):
            self.hook(name)
        self.assertEqual([n for n, _ in self.found()], ["10-real"])

    def test_a_missing_directory_means_no_hooks(self):
        self.assertEqual(discover_hooks(self.root, "post"), [])


class PlanBuilding(Base):
    def advice(self, fake, text="", **kw):
        ctx = self.ctx(fake, text)
        return ctx, collect_advice(ctx)

    def test_nothing_recommended_means_a_none_plan(self):
        fake = make_fake(snap=False)
        self.needrestart(fake)
        ctx, advice = self.advice(fake)
        plan = build_restart_plan(ctx, advice, "recommended", self.tmp)
        self.assertEqual(plan.action, "none")
        self.assertIn("no restart is needed", "\n".join(plan_lines(Ui.plain(), plan)))

    def test_recommended_follows_the_verdict(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("ssh.service",))
        ctx, advice = self.advice(fake)
        self.assertEqual(build_restart_plan(ctx, advice, "recommended", self.tmp).action, "services")

    def test_services_plan_leaves_unsafe_units_for_the_reboot_and_says_a_reboot_is_still_needed(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("ssh.service", "dbus.service"))
        ctx, advice = self.advice(fake)
        plan = build_restart_plan(ctx, advice, "services", self.tmp)
        self.assertEqual((plan.units, plan.left_for_reboot), (["ssh.service"], ["dbus.service"]))
        self.assertTrue(any("a reboot is still needed afterwards" in n for n in plan.notes))

    def test_docker_handler_joins_a_services_plan_only_when_docker_itself_restarts(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("docker.service", "ssh.service"))
        ctx, advice = self.advice(fake, "graceful libvirt docker")
        self.assertEqual(build_restart_plan(ctx, advice, "services", self.tmp).handlers, ["docker"])
        fake2 = make_fake(snap=False)
        self.needrestart(fake2, services=("ssh.service",))
        ctx2, advice2 = self.advice(fake2, "graceful libvirt docker")
        # restarting libvirtd never needs the guests stopped
        self.assertEqual(build_restart_plan(ctx2, advice2, "services", self.tmp).handlers, [])

    def test_a_reboot_plan_uses_every_configured_handler_and_lists_the_guests(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        self.needrestart(fake, ksta=3)
        fake.on(VIRSH_LIST, "macOS\n")
        fake.on("docker ps --format {{.Names}}", "ollama\n")
        tools = ("needrestart", "virsh", "docker")
        ctx = self.ctx(fake, "graceful libvirt docker", kernel="7.0.0-43-generic", tools=tools)
        plan = build_restart_plan(ctx, collect_advice(ctx), "reboot", self.tmp)
        self.assertEqual(plan.handlers, ["libvirt", "docker"])
        self.assertEqual(plan.guests, ["libvirt:macOS", "docker:ollama"])
        text = "\n".join(plan_lines(Ui.plain(), plan))
        self.assertIn("libvirt guests (macOS)", text)
        self.assertIn("docker containers (ollama)", text)
        self.assertIn("systemctl reboot  (graceful; never a forced power-off)", text)

    def test_untrusted_hooks_make_the_plan_refuse_to_execute(self):
        pre = self.tmp / "pre-restart.d"
        pre.mkdir()
        os.chmod(pre, 0o755)
        bad = pre / "10-bad"
        bad.write_text("#!/bin/sh\n")
        os.chmod(bad, 0o777)
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("ssh.service",))
        ctx, advice = self.advice(fake)
        plan = build_restart_plan(ctx, advice, "services", self.tmp)
        self.assertEqual(len(plan.problems), 1)
        self.assertIn("hook 10-bad is writable by group or others", plan.problems[0])
        self.assertIn("Refused", "\n".join(plan_lines(Ui.plain(), plan)))

    def test_blockers_are_carried_into_a_reboot_plan_only(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        fake.on("dkms status", DKMS_BROKEN)
        self.needrestart(fake, ksta=3, services=("ssh.service",))
        ctx = self.ctx(fake, kernel="7.0.0-43-generic", tools=("needrestart", "dkms"))
        advice = collect_advice(ctx)
        self.assertEqual(len(build_restart_plan(ctx, advice, "reboot", self.tmp).blockers), 1)
        self.assertEqual(build_restart_plan(ctx, advice, "services", self.tmp).blockers, [])


class Pipeline(Base):
    def plan_for(self, fake, text, requested, tools, kernel="7.0.0-43-generic", hooks_root=None):
        for key in (VIRSH_LIST, "docker ps --format {{.Names}}"):  # the verdict lists running guests
            fake.queues.setdefault(key, [Result([], 0, "")])
        ctx = self.ctx(fake, text, tools=tools, kernel=kernel)
        advice = collect_advice(ctx)
        return ctx, build_restart_plan(ctx, advice, requested, hooks_root or self.tmp)

    def reboot_fake(self, **replies):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        self.needrestart(fake, ksta=3)
        return fake

    def test_a_reboot_shuts_guests_down_gracefully_waits_then_reboots_after_flushing(self):
        fake = self.reboot_fake()
        fake.on_sequence(VIRSH_LIST, [
            Result([], 0, "win-guest\nmacOS\n"),   # the verdict lists the guests
            Result([], 0, "win-guest\nmacOS\n"),   # execution starts
            Result([], 0, "macOS\n"),              # one guest is off
            Result([], 0, ""),                     # both off
        ])
        ctx, plan = self.plan_for(fake, "graceful libvirt", "reboot", ("needrestart", "virsh"))
        events = []
        outcome = execute_restart(ctx, plan, on_reboot=lambda: events.append("flush"))
        mutations = fake.mutations
        self.assertIn("virsh -c qemu:///system shutdown win-guest --mode agent,acpi", mutations)
        self.assertIn("virsh -c qemu:///system shutdown macOS --mode agent,acpi", mutations)
        self.assertEqual(mutations[-1], "systemctl reboot")
        self.assertEqual(events, ["flush"])
        self.assertTrue(outcome.reboot_requested)
        self.assertEqual(outcome.guests_stopped, ["win-guest", "macOS"])
        self.assertEqual(self.slept, [5])
        self.assertFalse(any("destroy" in m or "kill" in m for m in mutations))  # never forced

    def test_a_guest_that_will_not_stop_aborts_the_reboot_without_forcing_anything(self):
        fake = self.reboot_fake()
        fake.on(VIRSH_LIST, "win-guest\n")
        ctx, plan = self.plan_for(fake, "graceful libvirt\ngraceful-timeout 1", "reboot", ("needrestart", "virsh"))
        with self.assertRaises(StageFailed) as caught:
            execute_restart(ctx, plan)
        self.assertIn("1 libvirt guest still running after 1 min: win-guest", str(caught.exception))
        self.assertIn("Nothing was forced off", str(caught.exception))
        self.assertNotIn("systemctl reboot", fake.mutations)  # the machine was not rebooted
        self.assertFalse(any("destroy" in m or "kill" in m for m in fake.mutations))
        self.assertEqual(sum(self.slept), 60)

    def test_docker_containers_are_stopped_with_a_grace_period_before_a_reboot(self):
        fake = self.reboot_fake()
        fake.on("docker ps --format {{.Names}}", "a\nb\n")
        fake.on_sequence("docker ps -q", [Result([], 0, "id1\nid2\n"), Result([], 0, "")])
        ctx, plan = self.plan_for(fake, "graceful docker\ngraceful-timeout 2", "reboot", ("needrestart", "docker"))
        outcome = execute_restart(ctx, plan)
        self.assertIn("docker stop -t 120 id1 id2", fake.mutations)
        self.assertEqual(outcome.containers_stopped, ["id1", "id2"])
        self.assertEqual(fake.mutations[-1], "systemctl reboot")
        self.assertFalse(any(m.startswith("docker start") for m in fake.mutations))  # a reboot restarts them itself

    def test_a_container_that_will_not_stop_is_a_problem_but_the_reboot_still_proceeds(self):
        fake = self.reboot_fake()
        fake.on("docker ps --format {{.Names}}", "a\n")
        fake.on_sequence("docker ps -q", [Result([], 0, "id1\n"), Result([], 0, "id1\n")])
        ctx, plan = self.plan_for(fake, "graceful docker", "reboot", ("needrestart", "docker"))
        execute_restart(ctx, plan)
        self.assertIn("1 docker container did not stop", ctx.problems)

    def test_a_services_restart_stops_and_restarts_docker_around_the_unit_in_the_right_order(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("docker.service", "ssh.service"))
        fake.on_sequence("docker ps -q", [Result([], 0, "id1\n"), Result([], 0, "")])
        ctx, plan = self.plan_for(
            fake, "graceful docker", "services", ("needrestart", "docker"), kernel="7.0.0-44-generic"
        )
        outcome = execute_restart(ctx, plan)
        order = [m for m in fake.mutations]
        self.assertEqual(order, [
            "docker stop -t 300 id1",
            "systemctl try-restart docker.service",
            "systemctl try-restart ssh.service",
            "docker start id1",
        ])
        self.assertEqual(outcome.restarted, ["docker.service", "ssh.service"])
        self.assertFalse(outcome.reboot_requested)
        self.assertEqual(ctx.changes["services_restarted"], 2)

    def test_try_restart_is_used_so_a_stopped_service_is_never_started(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("ssh.service",))
        ctx, plan = self.plan_for(fake, "", "services", ("needrestart",), kernel="7.0.0-44-generic")
        execute_restart(ctx, plan)
        self.assertEqual(fake.mutations, ["systemctl try-restart ssh.service"])

    def test_a_failed_service_restart_is_recorded_and_the_rest_continue(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("a.service", "b.service"))
        fake.mutate_rc["systemctl try-restart a.service"] = 1
        ctx, plan = self.plan_for(fake, "", "services", ("needrestart",), kernel="7.0.0-44-generic")
        outcome = execute_restart(ctx, plan)
        self.assertEqual((outcome.restarted, outcome.failed), (["b.service"], ["a.service"]))
        self.assertIn("restarting a.service failed", ctx.problems)

    def test_a_required_service_that_does_not_come_back_is_a_problem(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("docker.service",))
        unit = "systemctl is-active docker.service"
        fake.on_sequence(unit, [Result([], 0, "active\n"), Result([], 3, "failed\n")])
        ctx, plan = self.plan_for(
            fake, "require-service docker.service", "services", ("needrestart",), kernel="7.0.0-44-generic"
        )
        execute_restart(ctx, plan)
        self.assertIn("docker.service was running before the upgrade and is now failed", ctx.problems)

    def test_hooks_run_in_order_with_the_context_in_their_environment(self):
        pre = self.tmp / "pre-restart.d"
        post = self.tmp / "post-restart.d"
        for directory in (pre, post):
            directory.mkdir()
            os.chmod(directory, 0o755)
        for directory, name in ((pre, "10-pre"), (post, "10-post")):
            (directory / name).write_text("#!/bin/sh\n")
            os.chmod(directory / name, 0o755)
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("ssh.service",))
        ctx, plan = self.plan_for(fake, "graceful-timeout 3", "services", ("needrestart",), kernel="7.0.0-44-generic")
        execute_restart(ctx, plan)
        self.assertEqual(
            fake.mutations, [str(pre / "10-pre"), "systemctl try-restart ssh.service", str(post / "10-post")]
        )
        env = fake.envs[str(pre / "10-pre")]
        self.assertEqual((env["UPDATE_CLEAN_ACTION"], env["UPDATE_CLEAN_PHASE"]), ("services", "pre"))
        self.assertEqual(env["UPDATE_CLEAN_SERVICES"], "ssh.service")
        self.assertEqual(env["UPDATE_CLEAN_TIMEOUT"], "180")
        self.assertEqual(fake.timeouts[str(pre / "10-pre")], 180)  # a hung hook cannot hang the restart
        self.assertEqual(fake.envs[str(post / "10-post")]["UPDATE_CLEAN_PHASE"], "post")

    def test_a_failing_pre_hook_stops_everything_before_anything_is_touched(self):
        pre = self.tmp / "pre-restart.d"
        pre.mkdir()
        os.chmod(pre, 0o755)
        (pre / "10-vm-shutdown").write_text("#!/bin/sh\n")
        os.chmod(pre / "10-vm-shutdown", 0o755)
        fake = self.reboot_fake()
        fake.mutate_rc[str(pre / "10-vm-shutdown")] = 3
        ctx, plan = self.plan_for(fake, "graceful libvirt", "reboot", ("needrestart", "virsh"))
        with self.assertRaises(StageFailed) as caught:
            execute_restart(ctx, plan)
        self.assertIn("pre-restart hook 10-vm-shutdown failed (exit 3); nothing was restarted", str(caught.exception))
        self.assertEqual(fake.mutations, [str(pre / "10-vm-shutdown")])  # no guest touched, no reboot

    def test_a_failing_post_hook_is_a_problem_not_an_abort(self):
        post = self.tmp / "post-restart.d"
        post.mkdir()
        os.chmod(post, 0o755)
        (post / "10-notify").write_text("#!/bin/sh\n")
        os.chmod(post / "10-notify", 0o755)
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("ssh.service",))
        fake.mutate_rc[str(post / "10-notify")] = 1
        ctx, plan = self.plan_for(fake, "", "services", ("needrestart",), kernel="7.0.0-44-generic")
        outcome = execute_restart(ctx, plan)
        self.assertEqual(outcome.restarted, ["ssh.service"])
        self.assertIn("post-restart hook 10-notify failed (exit 1)", ctx.problems)

    def test_a_reboot_with_nothing_to_stop_still_reboots(self):
        fake = self.reboot_fake()
        ctx, plan = self.plan_for(fake, "", "reboot", ("needrestart",))
        execute_restart(ctx, plan)
        self.assertEqual(fake.mutations, ["systemctl reboot"])
        self.assertIn("no graceful handler applies", self.out.getvalue())

    def test_a_none_plan_does_nothing(self):
        fake = make_fake(snap=False)
        self.needrestart(fake)
        ctx, plan = self.plan_for(fake, "", "recommended", ("needrestart",), kernel="7.0.0-44-generic")
        self.assertEqual(execute_restart(ctx, plan).action, "none")
        self.assertEqual(fake.mutations, [])

    def test_the_restart_summary_records_what_happened(self):
        fake = make_fake(snap=False)
        self.needrestart(fake, services=("ssh.service",))
        ctx, plan = self.plan_for(fake, "", "services", ("needrestart",), kernel="7.0.0-44-generic")
        outcome = execute_restart(ctx, plan)
        data = restart_summary(ctx, plan, outcome, 0, None, "s", "f", self.tmp / "x.log", "h")
        self.assertEqual((data["mode"], data["action"], data["ok"]), ("restart", "services", True))
        self.assertEqual(data["restarted"], ["ssh.service"])
        self.assertEqual(data["plan"]["services"], ["ssh.service"])


class RealSubprocesses(unittest.TestCase):
    def test_a_hung_command_is_terminated_at_its_timeout(self):
        out = __import__("io").StringIO()
        runner = Runner(Logger(None, stream=out))
        started = time.monotonic()
        code = runner.mutate(["sleep", "30"], check=False, timeout=0.6, echo=False)
        self.assertEqual(code, 124)
        self.assertLess(time.monotonic() - started, 5)
        self.assertIn("timed out after", out.getvalue())

    def test_output_before_the_timeout_is_still_shown(self):
        out = __import__("io").StringIO()
        runner = Runner(Logger(None, stream=out))
        code = runner.mutate(["sh", "-c", "echo started; sleep 30"], check=False, timeout=0.8, echo=False)
        self.assertEqual(code, 124)
        self.assertIn("started", out.getvalue())

    def test_a_finishing_command_is_unaffected_by_a_generous_timeout(self):
        out = __import__("io").StringIO()
        self.assertEqual(Runner(Logger(None, stream=out)).mutate(["sh", "-c", "echo ok"], timeout=20, echo=False), 0)

    def test_real_hooks_run_with_their_environment_in_order(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            pre = root / "pre-restart.d"
            pre.mkdir()
            os.chmod(pre, 0o755)
            record = root / "record.txt"
            for name in ("20-second", "10-first"):
                path = pre / name
                body = '#!/bin/sh\necho "%s $UPDATE_CLEAN_ACTION $UPDATE_CLEAN_PHASE" >> %s\n'
                path.write_text(body % (name, record))
                os.chmod(path, 0o755)
            self.run_pipeline(root)
            self.assertEqual(record.read_text().splitlines(), ["10-first services pre", "20-second services pre"])

    def test_a_real_failing_hook_aborts_the_restart(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            pre = root / "pre-restart.d"
            pre.mkdir()
            os.chmod(pre, 0o755)
            path = pre / "10-fail"
            path.write_text("#!/bin/sh\necho refusing; exit 7\n")
            os.chmod(path, 0o755)
            with self.assertRaises(StageFailed) as caught:
                self.run_pipeline(root)
            self.assertIn("exit 7", str(caught.exception))

    def run_pipeline(self, root):
        from update_clean.context import Context
        from update_clean.restart import RestartPlan

        log = Logger(None, stream=__import__("io").StringIO())
        ctx = Context(Runner(log), log, parse_policy("", "t", "h"), Options(yes=True), ui=Ui.plain())
        plan = RestartPlan(requested="services", action="services")
        plan.pre_hooks = discover_hooks(root, "pre")
        return execute_restart(ctx, plan)


@unittest.skipUnless(have_real_dpkg(), "needs dpkg")
class RestartCli(IntegrationCase):
    _hosts = 0

    def host(self, ksta=1, services=()):
        RestartCli._hosts += 1
        sub = self.root / ("host%d" % RestartCli._hosts)
        sub.mkdir()
        host = healthy_host(sub)
        text = "NEEDRESTART-KSTA: %d\n" % ksta + "".join("NEEDRESTART-SVC: %s\n" % s for s in services)
        host.reply("needrestart", "-b -r l", text)
        return host

    def test_the_report_exits_0_11_or_12_and_gives_json_for_an_agent(self):
        code, out, _ = self.run_cli(self.host(), "--restart-report", "--json")
        self.assertEqual(code, 0)
        self.assertEqual(json.loads(out)["restart"]["action"], "none")

        code, out, _ = self.run_cli(self.host(services=("docker.service",)), "--restart-report", "--json")
        self.assertEqual(code, 11)
        data = json.loads(out)
        self.assertEqual(
            (data["mode"], data["exit_code"], data["restart"]["action"]),
            ("restart-report", 11, "restart-services"),
        )
        self.assertEqual(data["restart"]["next_steps"], ["sudo update-clean --restart services"])

        code, out, _ = self.run_cli(self.host(ksta=3, services=("docker.service",)), "--restart-report", "--json")
        self.assertEqual(code, 12)  # needrestart says the kernel update is pending
        self.assertEqual(json.loads(out)["restart"]["action"], "reboot")

    def test_the_text_report_ends_with_the_marker_line_and_never_changes_anything(self):
        host = self.host(services=("docker.service",))
        code, out, _ = self.run_cli(host, "--restart-report", "--color", "never")
        self.assertEqual(code, 11)
        self.assertIn("RESTART SERVICES", out)
        self.assertTrue(out.rstrip().splitlines()[-1].startswith("update-clean-restart: action=restart-services"))
        self.assertFalse(any(c.startswith("systemctl") for c in host.calls()))

    def test_restart_plan_previews_without_root_and_runs_nothing(self):
        host = self.host(services=("docker.service",))
        code, out, _ = self.run_cli(host, "--restart", "services", "--plan", "--json", root=False)
        self.assertEqual(code, 0)
        data = json.loads(out)
        self.assertEqual(data["plan"]["action"], "services")
        self.assertFalse(any("try-restart" in c for c in host.calls()))

    def test_restarting_needs_root(self):
        if os.geteuid() == 0:
            self.skipTest("running as root")
        host = self.host(services=("docker.service",))
        code, _, err = self.run_cli(host, "--restart", "services", "--yes", root=False)
        self.assertEqual(code, 2)
        self.assertIn("needs root", err)

    def test_a_services_restart_end_to_end_writes_last_restart_json_and_leaves_last_run_alone(self):
        host = self.host(services=("docker.service", "ssh.service"))
        host.reply("systemctl", "try-restart docker.service")
        host.reply("systemctl", "try-restart ssh.service")
        code, out, _ = self.run_cli(host, "--restart", "services", "--yes", "--log-dir", str(self.logs),
                                    "--hooks-dir", str(self.root / "no-hooks"))
        self.assertEqual(code, 0, out)
        self.assertIn("systemctl try-restart docker.service", host.calls())
        self.assertIn("systemctl try-restart ssh.service", host.calls())
        summary = json.loads((self.logs / "last-restart.json").read_text())
        self.assertEqual((summary["mode"], summary["ok"]), ("restart", True))
        self.assertEqual(summary["restarted"], ["docker.service", "ssh.service"])
        self.assertFalse((self.logs / "last-run.json").exists())

    def test_nothing_to_do_exits_0_and_touches_nothing(self):
        host = self.host()
        code, out, _ = self.run_cli(host, "--restart", "recommended", "--yes", "--log-dir", str(self.logs))
        self.assertEqual(code, 0)
        self.assertIn("no restart is needed", out)
        self.assertFalse(any(c.startswith("systemctl") for c in host.calls()))

    def test_an_untrusted_hook_refuses_the_restart_with_exit_1(self):
        host = self.host(services=("docker.service",))
        hooks = self.root / "hooks"
        (hooks / "pre-restart.d").mkdir(parents=True)
        hook = hooks / "pre-restart.d" / "10-x"
        hook.write_text("#!/bin/sh\n")
        os.chmod(hook, 0o755)
        # root is patched in, so a hook owned by this user is "another user's hook": refused.
        code, out, _ = self.run_cli(host, "--restart", "services", "--yes", "--log-dir", str(self.logs),
                                    "--hooks-dir", str(hooks))
        self.assertEqual(code, 1)
        self.assertIn("refusing to restart", out)
        self.assertFalse(any("try-restart" in c for c in host.calls()))

    def test_flag_combinations_are_validated(self):
        host = self.host()
        for argv, text in (
            (("--restart-report", "--plan"), "stands alone"),
            (("--restart-report", "--restart", "services"), "stands alone"),
            (("--ignore-blockers",), "only valid with --restart"),
            (("--json",), "--plan or --restart-report"),
        ):
            with self.subTest(argv=argv):
                code, _, err = self.run_cli(host, *argv, root=False)
                self.assertEqual(code, 2)
                self.assertIn(text, err)


if __name__ == "__main__":
    unittest.main()
