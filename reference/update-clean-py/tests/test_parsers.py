# SPDX-License-Identifier: Apache-2.0
import unittest

import support  # noqa: F401
from update_clean.apt import (
    changes_system,
    parse_dpkg_status,
    parse_simulation,
    residual_config_packages,
    split_boot_protected,
)
from update_clean.snapctl import parse_disabled_revisions, parse_refresh_list

SIMULATION = """\
Reading package lists...
NOTE: This is only a simulation!
Inst base-files [13ubuntu10] (13ubuntu10.1 Ubuntu:24.04/noble-updates [amd64])
Inst brand-new-pkg (1.0 Ubuntu:24.04/noble [amd64])
Remv linux-image-6.8.0-31-generic [6.8.0-31.31] [linux-image-generic:amd64 ]
Purg old-thing [2.0]
Conf base-files (13ubuntu10.1 Ubuntu:24.04/noble-updates [amd64])
"""

SNAP_LIST_ALL = """\
Name              Version      Rev    Tracking       Publisher     Notes
android-studio    2026.2.2.10  252    latest/stable  snapcrafters* disabled,classic
android-studio    2026.2.2.11  254    latest/stable  snapcrafters* classic
bare              1.0          5      latest/stable  canonical**   base
firefox           150.0        9229   latest/stable  mozilla**     disabled
firefox           150.0.1      9300   latest/stable  mozilla**     -
"""


class AptParseTests(unittest.TestCase):
    def test_simulation_actions(self):
        actions = parse_simulation(SIMULATION)
        self.assertEqual([a.kind for a in actions], ["Inst", "Inst", "Remv", "Purg", "Conf"])
        upgrade, fresh, removal = actions[0], actions[1], actions[2]
        self.assertEqual((upgrade.package, upgrade.old, upgrade.new),
                         ("base-files", "13ubuntu10", "13ubuntu10.1"))
        self.assertEqual((fresh.old, fresh.new), (None, "1.0"))
        self.assertEqual((removal.package, removal.old), ("linux-image-6.8.0-31-generic", "6.8.0-31.31"))

    def test_changes_system_ignores_conf_only(self):
        self.assertFalse(changes_system(parse_simulation("Conf pkg (1 repo [amd64])\n")))
        self.assertTrue(changes_system(parse_simulation(SIMULATION)))
        self.assertFalse(changes_system([]))

    def test_dpkg_status_and_rc(self):
        rows = parse_dpkg_status("ii \tbash\nrc \told-pkg\nrc \tgrub-pc\nhi \theld\n")
        self.assertEqual(rows[0], ("ii", "bash"))
        self.assertEqual(residual_config_packages(rows), ["old-pkg", "grub-pc"])

    def test_bootloader_residuals_are_protected(self):
        eligible, protected = split_boot_protected(
            ["old-pkg", "grub-pc", "grub2-common", "shim-signed", "systemd-boot-efi", "lilo", "grubby"]
        )
        self.assertEqual(eligible, ["old-pkg", "grubby"])
        self.assertEqual(protected, ["grub-pc", "grub2-common", "shim-signed", "systemd-boot-efi", "lilo"])


class SnapParseTests(unittest.TestCase):
    def test_disabled_revisions_never_include_active(self):
        rows = parse_disabled_revisions(SNAP_LIST_ALL)
        self.assertEqual([(r.name, r.revision) for r in rows],
                         [("android-studio", "252"), ("firefox", "9229")])

    def test_disabled_with_classic_note_is_found(self):
        self.assertIn("android-studio", [r.name for r in parse_disabled_revisions(SNAP_LIST_ALL)])

    def test_header_only_and_empty(self):
        self.assertEqual(parse_disabled_revisions("Name Version Rev Tracking Publisher Notes\n"), [])
        self.assertEqual(parse_disabled_revisions(""), [])

    def test_refresh_list(self):
        text = "Name  Version  Rev  Size  Publisher  Notes\nfirefox 151.0 9400 280MB mozilla** -\n"
        self.assertEqual([(s.name, s.version) for s in parse_refresh_list(text)], [("firefox", "151.0")])
        self.assertEqual(parse_refresh_list("All snaps up to date.\n"), [])
        self.assertEqual(parse_refresh_list(""), [])


if __name__ == "__main__":
    unittest.main()
