# SPDX-License-Identifier: Apache-2.0
"""Fully unattended upgrades: nothing may prompt, and the result is verified, not assumed."""

import json
import subprocess
import unittest

import support  # noqa: F401
from support import ContextCase, KERNEL_QUERY_KEY, make_fake
from update_clean.apply import package_lock_holder, run_apply, run_summary
from update_clean.context import LOCK_FILES, Options
from update_clean.errors import EXIT_OK, EXIT_STAGE, LockHeld, PolicyError
from update_clean.health import (
    dkms_problems,
    gpu_findings,
    kernel_key,
    newest_kernel,
    parse_dkms_status,
    parse_fwupd_updates,
    parse_installed_kernels,
    parse_needrestart_batch,
)
from update_clean.logs import Logger
from update_clean.plan import build_plan
from update_clean.policy import parse_policy
from update_clean.render import result_lines
from update_clean.runner import Result, Runner

FUSER = "fuser -v " + " ".join(LOCK_FILES)
KERNELS = "linux-image-7.0.0-43-generic \tii \nlinux-image-7.0.0-44-generic \tii \n"
DKMS_OK = (
    "nvidia-srv/580.178.04, 7.0.0-43-generic, x86_64: installed\n"
    "nvidia-srv/580.178.04, 7.0.0-44-generic, x86_64: installed\n"
)
DKMS_NEW_KERNEL_UNBUILT = (
    "nvidia-srv/580.178.04, 7.0.0-43-generic, x86_64: installed\n"
    "nvidia-srv/580.178.04, 7.0.0-44-generic, x86_64: built\n"
)
TWO_GPUS = "GPU 0: Tesla P40 (UUID: GPU-a)\nGPU 1: Tesla P40 (UUID: GPU-b)\n"
MISMATCH = "Failed to initialize NVML: Driver/library version mismatch\n"
FWUPD = json.dumps({"Devices": [
    {"Name": "UEFI dbx", "Version": "371", "Releases": [{"Version": "459"}]},
    {"Name": "Fixed device", "Version": "1.0"},
]})


def policy(text):
    return parse_policy(text, "test.policy", "testhost")


class ParserTests(unittest.TestCase):
    def test_kernel_ordering_is_numeric_not_alphabetical(self):
        self.assertGreater(kernel_key("7.0.0-44-generic"), kernel_key("7.0.0-9-generic"))
        self.assertGreater(kernel_key("7.1.0-1-generic"), kernel_key("7.0.0-99-generic"))
        self.assertEqual(kernel_key("garbage"), (0,))

    def test_installed_kernels_only_count_fully_installed_images(self):
        text = (
            "linux-image-7.0.0-43-generic \tii \nlinux-image-unsigned-7.0.0-45-generic \tii \n"
            "linux-image-6.8.0-31-generic \trc \nlinux-image-generic \tii \n"
        )
        self.assertEqual(parse_installed_kernels(text), ["7.0.0-43-generic", "7.0.0-45-generic"])

    def test_newest_kernel_prefers_the_running_flavour(self):
        installed = ["7.0.0-44-generic", "7.0.0-60-lowlatency", "7.0.0-9-generic"]
        self.assertEqual(newest_kernel(installed, "7.0.0-43-generic"), "7.0.0-44-generic")
        self.assertEqual(newest_kernel(installed, "7.0.0-43-lowlatency"), "7.0.0-60-lowlatency")
        self.assertEqual(newest_kernel(installed, "weird"), "7.0.0-60-lowlatency")  # unknown flavour: any
        self.assertIsNone(newest_kernel([], "7.0.0-43-generic"))

    def test_dkms_status_in_the_new_and_the_old_layout(self):
        text = (
            "nvidia-srv/580.178.04, 7.0.0-44-generic, x86_64: installed\n"
            "nvidia, 535.183.01, 6.8.0-45-generic, x86_64: installed\n"
            "virtualbox/7.0.16, 7.0.0-44-generic, x86_64: installed "
            "(WARNING! Diff between built and installed module!)\n"
            "foo/1.0: added\n"
        )
        entries = parse_dkms_status(text)
        self.assertEqual([(e.module, e.version, e.kernel, e.installed) for e in entries], [
            ("nvidia-srv", "580.178.04", "7.0.0-44-generic", True),
            ("nvidia", "535.183.01", "6.8.0-45-generic", True),
            ("virtualbox", "7.0.16", "7.0.0-44-generic", True),
        ])

    def test_dkms_flags_a_module_missing_for_the_newest_kernel(self):
        problems, modules = dkms_problems(parse_dkms_status(DKMS_NEW_KERNEL_UNBUILT), "7.0.0-44-generic")
        self.assertEqual(modules, ["nvidia-srv"])
        self.assertEqual(problems, ["nvidia-srv is not installed for kernel 7.0.0-44-generic (built)"])

    def test_dkms_flags_a_module_never_built_for_the_newest_kernel(self):
        problems, _ = dkms_problems(parse_dkms_status(DKMS_OK.splitlines()[0]), "7.0.0-44-generic")
        self.assertEqual(problems, ["nvidia-srv is not installed for kernel 7.0.0-44-generic (not built)"])

    def test_dkms_accepts_a_different_module_version_for_the_new_kernel(self):
        text = (
            "nvidia-srv/580.100, 7.0.0-43-generic, x86_64: installed\n"
            "nvidia-srv/580.178, 7.0.0-44-generic, x86_64: installed\n"
        )
        self.assertEqual(dkms_problems(parse_dkms_status(text), "7.0.0-44-generic")[0], [])

    def test_dkms_ignores_modules_that_were_never_installed_anywhere(self):
        built_only = parse_dkms_status("old/1.0, 6.8.0-1-generic, x86_64: built")
        self.assertEqual(dkms_problems(built_only, "7.0.0-44-generic"), ([], []))

    def test_gpu_findings(self):
        self.assertEqual(gpu_findings(2, 2, ""), ([], []))
        self.assertIn("dropped from 2 to 1", gpu_findings(2, 1, "")[0][0])
        self.assertEqual(gpu_findings(None, None, ""), ([], []))  # no nvidia-smi on this host
        problems, reasons = gpu_findings(2, None, MISMATCH)
        self.assertEqual(problems, [])  # the normal state after a driver upgrade: a reboot fixes it
        self.assertIn("newer than the loaded kernel module", reasons[0])
        self.assertIn("fails now", gpu_findings(2, None, "NVIDIA-SMI has failed")[0][0])
        self.assertEqual(gpu_findings(None, None, "NVIDIA-SMI has failed"), ([], []))  # was already broken

    def test_needrestart_batch_output(self):
        text = (
            "NEEDRESTART-VER: 3.6\nNEEDRESTART-KCUR: 7.0.0-43-generic\nNEEDRESTART-KEXP: 7.0.0-44-generic\n"
            "NEEDRESTART-KSTA: 3\nNEEDRESTART-SVC: docker.service\nNEEDRESTART-SVC: ssh.service\n"
        )
        report = parse_needrestart_batch(text)
        self.assertEqual((report.kernel_status, report.kernel_expected), (3, "7.0.0-44-generic"))
        self.assertEqual(report.services, ["docker.service", "ssh.service"])
        self.assertTrue(report.kernel_pending)
        self.assertFalse(parse_needrestart_batch("NEEDRESTART-KSTA: 1\n").kernel_pending)

    def test_fwupd_updates_only_list_devices_with_a_release(self):
        updates = parse_fwupd_updates(FWUPD)
        self.assertEqual([(u.device, u.current, u.available) for u in updates], [("UEFI dbx", "371", "459")])
        self.assertEqual(parse_fwupd_updates("{}"), [])


class RealHostOutputTests(unittest.TestCase):
    """Captured read-only from the real hosts on 2026-11-27 (GPU serials redacted)."""

    HOST_A_DKMS = (
        "nvidia-srv/580.178.04, 7.0.0-42-generic, x86_64: installed\n"
        "nvidia-srv/580.178.04, 7.0.0-44-generic, x86_64: installed\n"
    )
    HOST_A_KERNELS = "linux-image-7.0.0-42-generic\tii \nlinux-image-7.0.0-44-generic\tii \n"
    HOST_B_DKMS = (
        "nvidia/580.178.04, 7.0.0-43-generic, x86_64: installed\n"
        "nvidia/580.178.04, 7.0.0-44-generic, x86_64: installed\n"
    )
    HOST_B_KERNELS = (
        "linux-image-7.0.0-38-generic\trc \nlinux-image-7.0.0-43-generic\tii \n"
        "linux-image-7.0.0-44-generic\tii \n"
    )
    FWUPD_NOTHING = '{\n  "Devices": [\n  ]\n}\n'

    def test_host_a_is_healthy_and_needs_no_reboot(self):
        newest = newest_kernel(parse_installed_kernels(self.HOST_A_KERNELS), "7.0.0-44-generic")
        self.assertEqual(newest, "7.0.0-44-generic")
        self.assertEqual(dkms_problems(parse_dkms_status(self.HOST_A_DKMS), newest), ([], ["nvidia-srv"]))

    def test_host_b_needs_a_reboot_and_it_is_safe_because_the_module_is_built_for_the_new_kernel(self):
        installed = parse_installed_kernels(self.HOST_B_KERNELS)
        self.assertEqual(installed, ["7.0.0-43-generic", "7.0.0-44-generic"])  # the rc entry is ignored
        newest = newest_kernel(installed, "7.0.0-43-generic")
        self.assertEqual(newest, "7.0.0-44-generic")
        self.assertGreater(kernel_key(newest), kernel_key("7.0.0-43-generic"))  # reboot needed
        self.assertEqual(dkms_problems(parse_dkms_status(self.HOST_B_DKMS), newest), ([], ["nvidia"]))

    def test_fwupd_with_no_updatable_devices_is_empty_not_an_error(self):
        self.assertEqual(parse_fwupd_updates(self.FWUPD_NOTHING), [])


class PolicyRuleTests(unittest.TestCase):
    def test_new_rules_parse_and_summarise(self):
        p = policy("needrestart auto\nfirmware auto\nrequire-service docker.service libvirtd.service\nlock-wait 20\n")
        self.assertEqual((p.needrestart_mode, p.firmware_mode, p.lock_wait_minutes), ("auto", "auto", 20))
        self.assertEqual(p.require_services, ["docker.service", "libvirtd.service"])
        self.assertIn("lock-wait: 20 minutes", p.summary())

    def test_defaults_are_the_safe_ones(self):
        p = policy("")
        self.assertEqual((p.needrestart_mode, p.firmware_mode, p.lock_wait_minutes), ("list", "report", 10))

    def test_lock_wait_zero_is_allowed_and_bad_values_are_rejected(self):
        self.assertEqual(policy("lock-wait 0").lock_wait_minutes, 0)
        for bad in ("needrestart sometimes", "firmware maybe", "require-service", "lock-wait soon", "lock-wait"):
            with self.subTest(rule=bad):
                with self.assertRaises(PolicyError):
                    policy(bad)

    def test_firmware_is_a_valid_stage_to_skip(self):
        self.assertIn("firmware", policy("skip-stage firmware").skip_stages)


class NoPromptTests(ContextCase):
    def env(self, text="", yes=True):
        return self.context(make_fake(), policy(text), Options(yes=yes)).apt_env

    def test_unattended_switches_off_every_known_source_of_a_dialog(self):
        env = self.env()
        self.assertEqual(env["DEBIAN_FRONTEND"], "noninteractive")
        self.assertEqual(env["APT_LISTCHANGES_FRONTEND"], "none")
        self.assertEqual(env["APT_LISTBUGS_FRONTEND"], "none")
        self.assertEqual(env["UCF_FORCE_CONFFOLD"], "1")

    def test_by_default_needrestart_is_suspended_so_nothing_restarts_mid_run(self):
        env = self.env()
        self.assertEqual((env["NEEDRESTART_MODE"], env["NEEDRESTART_SUSPEND"]), ("l", "1"))

    def test_needrestart_auto_lets_the_hook_restart_services(self):
        env = self.env("needrestart auto")
        self.assertEqual(env["NEEDRESTART_MODE"], "a")
        self.assertNotIn("NEEDRESTART_SUSPEND", env)

    def test_interactive_runs_keep_their_prompts(self):
        env = self.env(yes=False)
        self.assertEqual(env["DEBIAN_FRONTEND"], "readline")

    def test_conffile_questions_are_answered_by_the_apt_options(self):
        ctx = self.context(make_fake(), policy(""), Options(yes=True))
        self.assertIn("Dpkg::Options::=--force-confold", " ".join(ctx.apt_yes))
        self.assertEqual(ctx.dpkg_options, ["--force-confdef", "--force-confold"])

    def test_an_unattended_child_gets_eof_instead_of_waiting_for_input(self):
        out = __import__("io").StringIO()
        runner = Runner(Logger(None, stream=out), unattended=True)
        # `read` would block forever on a terminal; with stdin closed it returns at once.
        code = runner.mutate(["sh", "-c", "read answer; echo got=[$answer]"], check=False)
        self.assertEqual(code, 0)
        self.assertIn("got=[]", out.getvalue())

    def test_an_interactive_child_keeps_stdin(self):
        runner = Runner(Logger(None, stream=__import__("io").StringIO()), unattended=False)
        self.assertFalse(runner.unattended)


class LockWaitTests(ContextCase):
    def ctx(self, fake, text=""):
        ctx = self.context(fake, policy(text), Options(yes=True), snap=False)
        ctx.which = lambda name: "/usr/bin/fuser" if name == "fuser" else None
        return ctx

    def holder(self, rc=0):
        return Result(["fuser"], rc, "", "root 4321 F.... unattended-upgr\n" if rc == 0 else "")

    def test_it_waits_for_unattended_upgrades_then_proceeds(self):
        fake = make_fake(snap=False)
        fake.on_sequence(FUSER, [self.holder(), self.holder(), self.holder(rc=1)])
        ctx = self.ctx(fake)
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertEqual(self.slept, [15, 15])
        self.assertIn("waiting up to 10 min", self.out.getvalue())
        self.assertIn("the lock is free after 30s", self.out.getvalue())

    def test_it_gives_up_after_the_configured_wait(self):
        fake = make_fake(snap=False)
        fake.on(FUSER, rc=0, stderr="root 4321 F.... unattended-upgr\n")
        with self.assertRaises(LockHeld) as caught:
            run_apply(self.ctx(fake, "lock-wait 1"))
        self.assertEqual(sum(self.slept), 60)
        self.assertIn("after waiting 1 min", str(caught.exception))
        self.assertEqual(fake.mutations, [])

    def test_lock_wait_zero_fails_immediately(self):
        fake = make_fake(snap=False)
        fake.on(FUSER, rc=0, stderr="root 4321 F.... apt\n")
        with self.assertRaises(LockHeld):
            run_apply(self.ctx(fake, "lock-wait 0"))
        self.assertEqual(self.slept, [])

    def test_a_free_lock_costs_nothing(self):
        fake = make_fake(snap=False)
        fake.on(FUSER, rc=1)
        self.assertIsNone(package_lock_holder(self.ctx(fake)))
        self.assertEqual(self.slept, [])


class HealthChecksInARun(ContextCase):
    def ctx(self, fake, text="", tools=(), root=False, kernel="7.0.0-43-generic", options=None):
        ctx = self.context(fake, policy(text), options or Options(yes=True), snap=False)
        ctx.which = lambda name: "/usr/bin/" + name if name in tools else None
        ctx.is_root = lambda: root
        ctx.running_kernel = lambda: kernel
        return ctx

    def test_dkms_module_missing_for_the_new_kernel_is_a_problem_with_a_reboot_warning(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        fake.on("dkms status", DKMS_NEW_KERNEL_UNBUILT)
        ctx = self.ctx(fake, tools=("dkms",))
        self.assertEqual(run_apply(ctx), EXIT_STAGE)
        expected = "nvidia-srv is not installed for kernel 7.0.0-44-generic (built)"
        self.assertTrue(any(expected in p for p in ctx.problems))
        self.assertIn("missing after a reboot", self.out.getvalue())
        self.assertTrue(ctx.reboot_required)  # running 43, newest installed 44
        self.assertIn("running kernel 7.0.0-43-generic, newest installed 7.0.0-44-generic", ctx.reboot_reasons)

    def test_healthy_dkms_is_confirmed(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        fake.on("dkms status", DKMS_OK)
        ctx = self.ctx(fake, tools=("dkms",))
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertIn("DKMS modules (nvidia-srv) are installed for kernel 7.0.0-44-generic", self.out.getvalue())

    def test_a_service_that_stops_during_the_upgrade_is_a_problem(self):
        fake = make_fake(snap=False)
        unit = "systemctl is-active docker.service"
        fake.on_sequence(unit, [Result([unit], 0, "active\n"), Result([unit], 3, "failed\n")])
        ctx = self.ctx(fake, "require-service docker.service")
        self.assertEqual(run_apply(ctx), EXIT_STAGE)
        self.assertIn("docker.service was running before the upgrade and is now failed", ctx.problems)
        self.assertEqual(sum(self.slept), 30)  # it waited for the service to settle first

    def test_a_service_that_comes_back_within_the_settling_time_is_fine(self):
        fake = make_fake(snap=False)
        unit = "systemctl is-active docker.service"
        fake.on_sequence(unit, [
            Result([unit], 0, "active\n"), Result([unit], 3, "activating\n"), Result([unit], 0, "active\n")])
        ctx = self.ctx(fake, "require-service docker.service")
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertIn("required services are running: docker.service", self.out.getvalue())
        self.assertEqual(self.slept, [2])

    def test_a_service_that_was_not_running_before_is_not_blamed(self):
        fake = make_fake(snap=False)
        fake.on("systemctl is-active docker.service", "inactive\n", rc=3)
        ctx = self.ctx(fake, "require-service docker.service")
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertIn("not running before the run", self.out.getvalue())

    def test_a_driver_library_mismatch_after_the_upgrade_asks_for_a_reboot_not_a_failure(self):
        fake = make_fake(snap=False)
        fake.on_sequence("nvidia-smi -L", [
            Result(["nvidia-smi"], 0, TWO_GPUS), Result(["nvidia-smi"], 18, "", MISMATCH)])
        ctx = self.ctx(fake, tools=("nvidia-smi",))
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertTrue(ctx.reboot_required)
        self.assertIn("NVIDIA driver libraries are newer than the loaded kernel module", ctx.reboot_reasons)

    def test_a_lost_gpu_is_a_problem(self):
        fake = make_fake(snap=False)
        fake.on_sequence("nvidia-smi -L", [
            Result(["nvidia-smi"], 0, TWO_GPUS), Result(["nvidia-smi"], 0, "GPU 0: Tesla P40 (UUID: GPU-a)\n")])
        ctx = self.ctx(fake, tools=("nvidia-smi",))
        self.assertEqual(run_apply(ctx), EXIT_STAGE)
        self.assertTrue(any("GPU count dropped from 2 to 1" in p for p in ctx.problems))

    def test_healthy_gpus_are_confirmed(self):
        fake = make_fake(snap=False)
        fake.on("nvidia-smi -L", TWO_GPUS)
        ctx = self.ctx(fake, tools=("nvidia-smi",))
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertIn("2 NVIDIA GPUs respond to nvidia-smi", self.out.getvalue())

    def test_nothing_to_verify_is_said_plainly(self):
        self.assertEqual(run_apply(self.ctx(make_fake(snap=False))), EXIT_OK)
        self.assertIn("no DKMS modules, required services or GPUs to verify", self.out.getvalue())


class RestartAndRebootReporting(ContextCase):
    def ctx(self, fake, text="", root=True, flag=False):
        ctx = self.context(fake, policy(text), Options(yes=True), snap=False)
        ctx.which = lambda name: "/usr/bin/needrestart" if name == "needrestart" else None
        ctx.is_root = lambda: root
        ctx.running_kernel = lambda: "7.0.0-44-generic"
        if flag:
            (self.tmp / "reboot-required").write_text("")
            (self.tmp / "reboot-required.pkgs").write_text("linux-image-7.0.0-44-generic\n")
        return ctx

    def test_services_running_old_code_are_listed_and_never_restarted(self):
        fake = make_fake(snap=False)
        fake.on(
            "needrestart -b -r l",
            "NEEDRESTART-KSTA: 1\nNEEDRESTART-SVC: docker.service\nNEEDRESTART-SVC: ssh.service\n",
        )
        ctx = self.ctx(fake)
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertEqual(ctx.restart_services, ["docker.service", "ssh.service"])
        self.assertIn("2 services still run outdated code", self.out.getvalue())
        self.assertIn("needrestart auto", self.out.getvalue())  # says how to opt in to restarts
        self.assertFalse(any(m.startswith("needrestart") for m in fake.mutations))
        self.assertRegex(self.out.getvalue(), r"Restart\s+docker.service, ssh.service")

    def test_no_stale_services_is_confirmed(self):
        fake = make_fake(snap=False)
        fake.on("needrestart -b -r l", "NEEDRESTART-KSTA: 1\n")
        run_apply(self.ctx(fake))
        self.assertIn("no services need a restart", self.out.getvalue())

    def test_every_reboot_reason_is_listed(self):
        fake = make_fake(snap=False)
        fake.on(KERNEL_QUERY_KEY, "linux-image-7.0.0-44-generic \tii \nlinux-image-7.0.0-45-generic \tii \n")
        fake.on("needrestart -b -r l", "NEEDRESTART-KSTA: 3\n")
        ctx = self.ctx(fake, flag=True)
        run_apply(ctx)
        self.assertTrue(ctx.reboot_required)
        self.assertEqual(ctx.reboot_packages, ["linux-image-7.0.0-44-generic"])
        self.assertEqual(ctx.reboot_reasons, [
            "a package asked for a reboot (linux-image-7.0.0-44-generic)",
            "running kernel 7.0.0-44-generic, newest installed 7.0.0-45-generic",
        ])
        self.assertRegex(self.out.getvalue(), r"Reboot\s+REQUIRED\s+a package asked for a reboot")

    def test_a_pending_kernel_from_needrestart_alone_is_reported(self):
        fake = make_fake(snap=False)
        fake.on("needrestart -b -r l", "NEEDRESTART-KSTA: 2\n")
        ctx = self.ctx(fake)
        run_apply(ctx)
        self.assertEqual(ctx.reboot_reasons, ["needrestart reports a pending kernel update"])

    def test_no_reboot_is_reported_as_such(self):
        fake = make_fake(snap=False)
        fake.on("needrestart -b -r l", "NEEDRESTART-KSTA: 1\n")
        ctx = self.ctx(fake)
        run_apply(ctx)
        self.assertFalse(ctx.reboot_required)
        self.assertRegex(self.out.getvalue(), r"Reboot\s+not required")

    def test_without_root_needrestart_is_skipped_quietly(self):
        ctx = self.ctx(make_fake(snap=False), root=False)  # an unscripted needrestart call would fail
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertEqual(ctx.restart_services, [])

    def test_the_summary_carries_reasons_services_kernel_and_firmware(self):
        fake = make_fake(snap=False)
        fake.on("needrestart -b -r l", "NEEDRESTART-KSTA: 3\nNEEDRESTART-SVC: docker.service\n")
        ctx = self.ctx(fake)
        ctx.firmware_pending = ["UEFI dbx"]
        run_apply(ctx)
        data = run_summary(ctx, 0, None, "s", "f", self.tmp / "x.log", "h")
        self.assertTrue(data["reboot"]["required"])
        self.assertEqual(data["reboot"]["reasons"], ["needrestart reports a pending kernel update"])
        self.assertEqual(data["restart_services"], ["docker.service"])
        self.assertEqual(data["firmware_pending"], ["UEFI dbx"])
        self.assertEqual(data["kernel"]["running"], "7.0.0-44-generic")

    def test_result_block_lists_all_reasons_and_pending_firmware(self):
        ctx = self.ctx(make_fake(snap=False))
        ctx.reboot_required, ctx.reboot_reasons = True, ["first reason", "second reason"]
        ctx.restart_services = ["a.service"] * 7
        ctx.firmware_pending = ["x", "y"]
        text = "\n".join(result_lines(ctx.ui, ctx, 0, 1.0))
        self.assertRegex(text, r"Reboot\s+REQUIRED\s+first reason\n\s+second reason")
        self.assertIn("+2 more", text)
        self.assertRegex(text, r"Firmware\s+2 updates available, not applied")


class FirmwareStages(ContextCase):
    def ctx(self, fake, text="", answers=None):
        ctx = self.context(fake, policy(text), Options(yes=True), snap=False, answers=answers)
        ctx.which = lambda name: "/usr/bin/fwupdmgr" if name == "fwupdmgr" else None
        return ctx

    def scripted(self, rc=0, stdout=FWUPD):
        fake = make_fake(snap=False)
        fake.on("fwupdmgr get-updates --json", stdout, rc=rc)
        return fake

    def test_default_mode_only_reports(self):
        fake = self.scripted()
        ctx = self.ctx(fake)
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertIn("fwupdmgr refresh", fake.mutations)
        self.assertNotIn("fwupdmgr update -y --no-reboot-check", fake.mutations)
        self.assertEqual(ctx.firmware_pending, ["UEFI dbx"])
        self.assertIn("set 'firmware auto'", self.out.getvalue())

    def test_auto_mode_installs_and_notes_the_staged_reboot(self):
        fake = self.scripted()
        ctx = self.ctx(fake, "firmware auto")
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertIn("fwupdmgr update -y --no-reboot-check", fake.mutations)
        self.assertEqual(ctx.changes["firmware"], 1)
        self.assertIn("firmware updates are staged and finish at the next reboot", ctx.reboot_reasons)
        self.assertTrue(ctx.reboot_required)

    def test_a_failed_firmware_update_is_a_problem_not_an_abort(self):
        fake = self.scripted()
        fake.mutate_rc["fwupdmgr update -y --no-reboot-check"] = 1
        ctx = self.ctx(fake, "firmware auto")
        self.assertEqual(run_apply(ctx), EXIT_STAGE)
        self.assertIn("fwupdmgr update exited with status 1", ctx.problems)
        self.assertIn("apt-get check", fake.mutations)  # the audit still ran

    def test_nothing_to_update_and_unsupported_hardware_are_both_quiet(self):
        ctx = self.ctx(self.scripted(rc=2, stdout=""))
        self.assertEqual(run_apply(ctx), EXIT_OK)
        self.assertIn("no firmware updates available", self.out.getvalue())
        fake = make_fake(snap=False)
        fake.on("fwupdmgr get-updates --json", "", rc=1, stderr="No updatable devices\n")
        ctx = self.ctx(fake)
        self.assertEqual(run_apply(ctx), EXIT_OK)  # an unsupported board is not a problem
        self.assertIn("firmware: No updatable devices", self.out.getvalue())

    def test_off_and_skip_stage_never_touch_fwupd(self):
        for text in ("firmware off", "skip-stage firmware"):
            with self.subTest(rule=text):
                fake = make_fake(snap=False)  # an unscripted fwupdmgr call would fail
                self.assertEqual(run_apply(self.ctx(fake, text)), EXIT_OK)
                self.assertFalse(any("fwupdmgr" in m for m in fake.mutations))

    def test_the_declined_update_is_remembered_as_pending(self):
        fake = self.scripted()
        ctx = self.context(fake, policy("firmware auto"), Options(yes=False), snap=False, answers=["n"])
        ctx.which = lambda name: "/usr/bin/fwupdmgr" if name == "fwupdmgr" else None
        # answer "n" to the firmware question only: every earlier prompt has nothing to ask
        run_apply(ctx)
        self.assertEqual(ctx.firmware_pending, ["UEFI dbx"])


class PlanSystemSection(ContextCase):
    def report(self, fake, text="", tools=(), root=False, kernel="7.0.0-43-generic"):
        ctx = self.context(fake, policy(text), Options(), snap=False)
        ctx.which = lambda name: "/usr/bin/" + name if name in tools else None
        ctx.is_root = lambda: root
        ctx.running_kernel = lambda: kernel
        return build_plan(ctx)

    def test_kernel_dkms_services_and_firmware_appear_in_the_plan(self):
        fake = make_fake(plan_only=True, snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        fake.on("dkms status", DKMS_NEW_KERNEL_UNBUILT)
        fake.on("systemctl is-active docker.service", "inactive\n", rc=3)
        fake.on("fwupdmgr get-updates --json", FWUPD)
        fake.on("needrestart -b -r l", "NEEDRESTART-KSTA: 1\nNEEDRESTART-SVC: ssh.service\n")
        report = self.report(
            fake, "require-service docker.service\nfirmware auto",
            tools=("dkms", "fwupdmgr", "needrestart"), root=True)
        self.assertTrue(report.kernel.reboot_needed)
        self.assertEqual(len(report.dkms_problems), 1)
        self.assertEqual(report.services_down, ["docker.service"])
        self.assertEqual([u.device for u in report.firmware.updates], ["UEFI dbx"])
        self.assertEqual(report.restart_services, ["ssh.service"])
        self.assertTrue(report.pending)  # firmware auto + an update available
        data = json.loads(json.dumps(report.as_dict()))
        self.assertEqual(data["system"]["kernel"]["newest_installed"], "7.0.0-44-generic")
        self.assertEqual(data["system"]["required_services_down"], ["docker.service"])
        self.assertEqual(data["system"]["firmware"]["mode"], "auto")
        self.assertEqual(data["system"]["restart_services"], ["ssh.service"])

    def test_firmware_in_report_mode_does_not_make_the_plan_pending(self):
        fake = make_fake(plan_only=True, snap=False)
        fake.on("fwupdmgr get-updates --json", FWUPD)
        report = self.report(fake, tools=("fwupdmgr",))
        self.assertEqual(len(report.firmware.updates), 1)
        self.assertFalse(report.pending)

    def test_restart_services_are_unknown_without_root(self):
        fake = make_fake(plan_only=True, snap=False)
        report = self.report(fake, tools=("needrestart",), root=False)
        self.assertIsNone(report.restart_services)

    def test_the_rendered_plan_shows_the_system_section_and_kernel_row(self):
        from update_clean.render import render_plan
        from update_clean.ui import Ui

        fake = make_fake(plan_only=True, snap=False)
        fake.on(KERNEL_QUERY_KEY, KERNELS)
        fake.on("dkms status", DKMS_NEW_KERNEL_UNBUILT)
        text = render_plan(self.report(fake, tools=("dkms",)), Ui.plain())
        self.assertRegex(text, r"Kernel\s+running 7\.0\.0-43-generic · 7\.0\.0-44-generic installed, reboot needed")
        self.assertIn("SYSTEM HEALTH", text)
        self.assertIn("nvidia-srv is not installed for kernel 7.0.0-44-generic (built)", text)


class RealSubprocessHandling(unittest.TestCase):
    def test_a_missing_fuser_style_tool_is_not_an_error(self):
        # capture() turns a missing command into exit 127, which every probe treats as "absent".
        runner = Runner(Logger(None, stream=__import__("io").StringIO()))
        self.assertEqual(runner.capture(["definitely-not-installed-xyz"]).returncode, 127)

    def test_dpkg_compare_is_still_the_reference_for_kernel_like_versions(self):
        if subprocess.run(["which", "dpkg"], capture_output=True).returncode != 0:
            self.skipTest("no dpkg")
        done = subprocess.run(["dpkg", "--compare-versions", "7.0.0-44", "gt", "7.0.0-9"])
        self.assertEqual(done.returncode, 0)  # and our numeric key agrees with it
        self.assertGreater(kernel_key("7.0.0-44-generic"), kernel_key("7.0.0-9-generic"))


if __name__ == "__main__":
    unittest.main()
