# ./tests/test_fleet_policy.py
"""The fleet policy must parse for every host and mean what the docs say it means.

The intent: fully unattended full-upgrades everywhere; safety by verification, not refusal.

Runs with plain unittest (no pytest needed): python3 -m unittest discover -s tests -p "test_fleet_policy.py"
"""
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "reference" / "update-clean-py" / "src"))

from update_clean.policy import parse_policy  # noqa: E402

POLICY = ROOT / "config" / "fleet.policy.example"
LAPTOP = "laptop"
HOSTS = ("builder", "fileserver", "spare", LAPTOP)
PASCAL = ("builder", "spare", LAPTOP)

# Service units that were active on each host on each example host.
ACTIVE_UNITS = {
    "builder": {
        "containerd.service", "fan-controller.service", "docker.service",
        "fwupd.service", "libvirt-guests.service", "libvirtd.service", "nmbd.service",
        "nvidia-persistenced.service", "ollama.service", "smbd.service", "tailscaled.service",
    },
    "fileserver": {
        "containerd.service", "fan-controller.service", "docker.service",
        "fwupd.service", "smbd.service", "tailscaled.service",
    },
    "spare": {
        "fan-controller.service", "fwupd.service",
        "nvidia-persistenced.service", "smbd.service",
    },
    LAPTOP: {"fwupd.service", "nvidia-persistenced.service", "tailscaled.service"},
}

# Installed NVIDIA/kernel package names on builder, for the example builder host.
BUILDER_PACKAGES = """
libnvidia-cfg1-580-server libnvidia-common-580-server libnvidia-compute-580-server
libnvidia-container1 libnvidia-container-tools libnvidia-decode-580-server
libnvidia-egl-wayland1 libnvidia-encode-580-server libnvidia-extra-580-server
libnvidia-fbc1-580-server libnvidia-gl-580-server nvidia-compute-utils-580-server
nvidia-container-toolkit nvidia-container-toolkit-base nvidia-dkms-580-server
nvidia-driver-580-server nvidia-firmware-580-server-580.178.04 nvidia-kernel-common-580-server
nvidia-kernel-source-580-server nvidia-utils-580-server linux-generic linux-image-generic
libvirt-daemon-system docker-ce
""".split()

# The spare host and the laptop use the non-"-server" 580 names.
SPARE_PACKAGES = """
libnvidia-compute-580 nvidia-dkms-580 nvidia-driver-580 nvidia-kernel-source-580 nvidia-utils-580
linux-generic linux-image-generic
""".split()


def policy_for(host):
    return parse_policy(POLICY.read_text(), str(POLICY), host)


class FleetPolicyTests(unittest.TestCase):
    def test_it_parses_for_every_host_in_the_fleet(self):
        for host in HOSTS:
            with self.subTest(host=host):
                self.assertTrue(policy_for(host).summary())

    def test_nothing_refuses_an_unattended_full_upgrade(self):
        # The whole point: `update-clean --yes` (full-upgrade) must run on every host, P40s included.
        for host in HOSTS:
            with self.subTest(host=host):
                self.assertEqual(policy_for(host).block_unattended_full_pci, [])

    def test_no_hold_is_enabled_so_kernels_and_drivers_keep_upgrading(self):
        for host in HOSTS:
            self.assertEqual(policy_for(host).hold, [], host)

    def test_safe_defaults_are_explicit_fleet_wide(self):
        for host in HOSTS:
            policy = policy_for(host)
            with self.subTest(host=host):
                self.assertEqual(policy.needrestart_mode, "list")  # report, never restart docker mid-run
                self.assertEqual(policy.firmware_mode, "report")  # list, do not flash unasked
                self.assertEqual(policy.lock_wait_minutes, 20)  # outwait unattended-upgrades

    def test_kernels_are_protected_from_removal_but_never_limited(self):
        for host in HOSTS:
            policy = policy_for(host)
            with self.subTest(host=host):
                self.assertTrue(policy.is_protected("linux-generic"))
                self.assertTrue(policy.is_protected("linux-image-generic"))
                self.assertEqual(policy.limits_for("linux-image-generic"), [])
                self.assertEqual(policy.limits_for("linux-generic"), [])

    def test_pascal_hosts_forbid_open_modules_but_not_opencl(self):
        for host in PASCAL:
            policy = policy_for(host)
            with self.subTest(host=host):
                for name in ("nvidia-driver-580-open", "nvidia-dkms-580-open", "nvidia-open",
                             "nvidia-driver-580-open-extra"):
                    self.assertTrue(policy.is_forbidden(name), name)
                for name in ("nvidia-driver-580-server", "nvidia-driver-580", "nvidia-opencl-icd-580-server",
                             "nvidia-utils-580-server"):
                    self.assertFalse(policy.is_forbidden(name), name)

    def test_the_fileserver_has_no_gpu_rules(self):
        policy = policy_for("fileserver")
        self.assertEqual(policy.forbid, [])
        self.assertEqual(policy.limits, [])
        self.assertFalse(policy.is_protected("nvidia-driver-580"))
        for name in ("docker-ce", "containerd.io", "samba", "linux-generic"):
            self.assertTrue(policy.is_protected(name), name)

    def test_branch_limits_catch_another_branch_but_spare_unrelated_nvidia_packages(self):
        policy = policy_for("builder")
        branch = {lim.pattern for lim in policy.limits}
        self.assertEqual(branch, {"nvidia-driver-*", "nvidia-dkms-*", "nvidia-utils-*", "libnvidia-compute-*"})
        self.assertTrue(policy.limits_for("nvidia-driver-590-server"))
        # Regression: epoch "1:" and a separate product's version must never be limited.
        for name in ("libnvidia-egl-wayland1", "nvidia-container-toolkit", "libnvidia-container1"):
            self.assertEqual(policy.limits_for(name), [], name)

    def test_builder_protects_exactly_the_services_and_driver_pieces_it_depends_on(self):
        policy = policy_for("builder")
        protected = {name for name in BUILDER_PACKAGES if policy.is_protected(name)}
        self.assertEqual(
            protected,
            {
                "nvidia-driver-580-server", "nvidia-dkms-580-server", "nvidia-utils-580-server",
                "nvidia-kernel-source-580-server", "libnvidia-compute-580-server",
                "nvidia-container-toolkit", "linux-generic", "linux-image-generic",
                "libvirt-daemon-system", "docker-ce",
            },
        )

    def test_the_spare_and_laptop_naming_is_covered_by_the_same_globs(self):
        for host in ("spare", LAPTOP):
            policy = policy_for(host)
            with self.subTest(host=host):
                protected = {name for name in SPARE_PACKAGES if policy.is_protected(name)}
                self.assertEqual(protected, set(SPARE_PACKAGES))
                self.assertTrue(policy.limits_for("nvidia-driver-580"))

    def test_other_branches_are_not_protected_so_autoremove_can_clean_them_up(self):
        policy = policy_for("builder")
        for name in ("nvidia-driver-570-server", "nvidia-dkms-535", "libnvidia-compute-550"):
            self.assertFalse(policy.is_protected(name), name)

    def test_every_required_service_is_a_real_running_unit_on_that_host(self):
        for host in HOSTS:
            required = policy_for(host).require_services
            with self.subTest(host=host):
                self.assertTrue(required, "every host should verify at least one service")
                self.assertEqual(sorted(set(required) - ACTIVE_UNITS[host]), [], "typo or unit not running")
                self.assertEqual(len(required), len(set(required)), "duplicate unit")

    def test_graceful_restart_handlers_match_what_each_host_runs(self):
        self.assertEqual(policy_for("builder").graceful, ["libvirt", "docker"])  # KVM guests + containers
        self.assertEqual(policy_for("fileserver").graceful, ["docker"])  # containers only, no KVM
        self.assertEqual(policy_for("spare").graceful, [])
        self.assertEqual(policy_for(LAPTOP).graceful, [])

    def test_the_builder_verdict_carries_the_native_vm_shutdown_instruction(self):
        notes = " ".join(policy_for("builder").restart_notes)
        self.assertIn("vm-shutdown --execute", notes)
        self.assertIn("never forces a guest off", notes)
        for host in ("fileserver", "spare", LAPTOP):
            self.assertEqual(policy_for(host).restart_notes, [], host)

    def test_no_unit_is_blanket_reboot_only_so_restarts_stay_service_level_where_safe(self):
        for host in HOSTS:
            self.assertEqual(policy_for(host).never_restart, [], host)

    def test_the_builder_verifies_everything_it_hosts(self):
        required = set(policy_for("builder").require_services)
        for unit in ("docker.service", "containerd.service", "libvirtd.service", "ollama.service",
                     "nvidia-persistenced.service", "fan-controller.service",
                     "tailscaled.service"):
            self.assertIn(unit, required)


if __name__ == "__main__":
    unittest.main()
