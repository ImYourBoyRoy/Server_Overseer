# SPDX-License-Identifier: Apache-2.0
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import support  # noqa: F401  (sets sys.path)
from update_clean import policy as policy_module
from update_clean.errors import PolicyError
from update_clean.policy import load_policy, parse_policy


class ParseTests(unittest.TestCase):
    def parse(self, text, host="web1"):
        return parse_policy(text, "test.policy", host)

    def test_all_directives(self):
        p = self.parse(
            """
            # comment
            hold nvidia-* libnvidia-*      # trailing comment
            protect linux-image-generic
            limit nvidia-driver-* < 580
            snap-skip firefox
            skip-stage snap-prune rc-purge
            block-unattended-full-if-pci "Tesla P40"
            log-keep 10
            log-max-age-days 30
            """
        )
        self.assertEqual(p.hold, ["nvidia-*", "libnvidia-*"])
        self.assertEqual(p.protect, ["linux-image-generic"])
        self.assertEqual((p.limits[0].pattern, p.limits[0].operator, p.limits[0].version),
                         ("nvidia-driver-*", "lt", "580"))
        self.assertEqual(p.snap_skip, ["firefox"])
        self.assertEqual(p.skip_stages, {"snap-prune", "rc-purge"})
        self.assertEqual(p.block_unattended_full_pci, ["Tesla P40"])
        self.assertEqual((p.log_keep, p.log_max_age_days), (10, 30))

    def test_forbid_rule_parses_and_matches(self):
        p = self.parse("forbid nvidia-*-open nvidia-open\n")
        self.assertEqual(p.forbid, ["nvidia-*-open", "nvidia-open"])
        self.assertTrue(p.is_forbidden("nvidia-driver-580-open"))
        self.assertFalse(p.is_forbidden("nvidia-driver-580-server"))
        self.assertIn("forbid: nvidia-*-open nvidia-open", p.summary())
        with self.assertRaises(PolicyError):
            self.parse("forbid\n")

    def test_limit_syntax_variants(self):
        p = self.parse('limit a "<=" 2\nlimit b >=1.0\nlimit c << 3\nlimit d != 4')
        self.assertEqual([lim.operator for lim in p.limits], ["le", "ge", "lt", "ne"])
        self.assertEqual([lim.version for lim in p.limits], ["2", "1.0", "3", "4"])

    def test_host_prefix_filters_rules(self):
        text = "@gpu-* hold nvidia-*\nhold always-held\n"
        self.assertEqual(self.parse(text, host="gpu-box.lan").hold, ["nvidia-*", "always-held"])
        self.assertEqual(self.parse(text, host="web1").hold, ["always-held"])

    def test_host_prefix_list_and_short_name(self):
        text = "@alpha,beta hold x\n"
        self.assertEqual(self.parse(text, host="beta.example.net").hold, ["x"])
        self.assertEqual(self.parse(text, host="gamma").hold, [])

    def test_rules_for_other_hosts_are_validated_but_not_applied(self):
        text = "@gpu-* log-keep 5\n@gpu-* hold nvidia-*\n"
        self.assertIsNone(self.parse(text, host="web1").log_keep)
        self.assertEqual(self.parse(text, host="web1").hold, [])
        # A typo in a rule meant for another host must still fail here, so a shared
        # fleet file cannot be broken on one machine and silently accepted on the rest.
        with self.assertRaises(PolicyError):
            self.parse("@gpu-* skip-stage nonsense\n", host="web1")

    def test_errors_name_the_file_and_line(self):
        cases = {
            "hold": "test.policy:1",
            "frobnicate x": "unknown directive",
            "skip-stage nonsense": "unknown stage",
            "limit pkg": "limit needs",
            "limit pkg ~ 1": "cannot read the version constraint",
            "block-unattended-full-if-pci '('": "invalid regex",
            "log-keep zero": "positive integer",
            "hold 'unterminated": "test.policy:1",
            "@host": "host prefix without a rule",
        }
        for text, expected in cases.items():
            with self.subTest(text=text):
                with self.assertRaises(PolicyError) as ctx:
                    self.parse(text)
                self.assertIn(expected, str(ctx.exception))

    def test_matching_handles_arch_suffix(self):
        p = self.parse("hold libfoo:amd64\nprotect lib*")
        self.assertTrue(p.is_held("libfoo:amd64"))
        self.assertTrue(p.is_protected("libbar:i386"))
        self.assertFalse(p.is_held("other"))


class TrustTests(unittest.TestCase):
    def test_flags_files_that_others_can_write_or_that_belong_to_someone_else(self):
        import os

        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "p.policy"
            path.write_text("hold x\n")
            os.chmod(path, 0o644)
            self.assertIsNone(policy_module.insecure_reason(str(path)))
            os.chmod(path, 0o666)
            self.assertIn("writable by everyone", policy_module.insecure_reason(str(path)))
            os.chmod(path, 0o644)
            if os.geteuid() != 0:  # a root-owned file is always trusted, so this needs a non-root runner
                self.assertIn("owned by uid", policy_module.insecure_reason(str(path), euid=os.geteuid() + 1234))

    def test_missing_file_is_not_reported(self):
        self.assertIsNone(policy_module.insecure_reason("/nonexistent/policy"))


class ExampleTests(unittest.TestCase):
    def test_every_shipped_example_parses_on_every_kind_of_host(self):
        examples = sorted((Path(__file__).resolve().parents[1] / "examples" / "policy").glob("*.policy"))
        self.assertTrue(examples)
        for path in examples:
            for host in ("gpu-01", "build-3", "laptop"):
                with self.subTest(example=path.name, host=host):
                    parse_policy(path.read_text(), str(path), host)

    def test_gpu_example_means_what_it_says(self):
        path = Path(__file__).resolve().parents[1] / "examples" / "policy" / "fleet.policy"
        gpu = parse_policy(path.read_text(), "fleet", "gpu-01")
        other = parse_policy(path.read_text(), "fleet", "laptop")
        self.assertEqual(gpu.block_unattended_full_pci, ["Tesla P40"])
        self.assertEqual(other.block_unattended_full_pci, [])
        self.assertIn("snap-prune", parse_policy(path.read_text(), "fleet", "ci-7").skip_stages)


class LoadTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = Path(self._tmp.name)
        patcher = mock.patch.object(policy_module, "SYSTEM_POLICY", self.dir / "absent.conf")
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_no_file_means_empty_policy(self):
        p = load_policy(None, self.dir, env={})
        self.assertIsNone(p.source)
        self.assertEqual(p.hold, [])

    def test_sibling_file_next_to_executable(self):
        (self.dir / "update-clean.policy").write_text("hold sibling\n")
        self.assertEqual(load_policy(None, self.dir, env={}, hostname="h").hold, ["sibling"])

    def test_system_file_beats_sibling(self):
        (self.dir / "absent.conf").write_text("hold system\n")
        (self.dir / "update-clean.policy").write_text("hold sibling\n")
        self.assertEqual(load_policy(None, self.dir, env={}, hostname="h").hold, ["system"])

    def test_env_beats_system_and_explicit_beats_env(self):
        env_file = self.dir / "env.policy"
        env_file.write_text("hold from-env\n")
        flag_file = self.dir / "flag.policy"
        flag_file.write_text("hold from-flag\n")
        env = {policy_module.ENV_POLICY: str(env_file)}
        self.assertEqual(load_policy(None, self.dir, env=env, hostname="h").hold, ["from-env"])
        self.assertEqual(
            load_policy(str(flag_file), self.dir, env=env, hostname="h").hold, ["from-flag"]
        )

    def test_explicit_missing_file_is_an_error(self):
        with self.assertRaises(PolicyError):
            load_policy(str(self.dir / "nope.policy"), self.dir, env={})


if __name__ == "__main__":
    unittest.main()
