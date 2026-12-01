# SPDX-License-Identifier: Apache-2.0
import hashlib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
APACHE_2_0_SHA256 = "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"


class LicenseTests(unittest.TestCase):
    def test_license_is_the_unmodified_apache_2_0_text(self):
        digest = hashlib.sha256((ROOT / "LICENSE").read_bytes()).hexdigest()
        self.assertEqual(digest, APACHE_2_0_SHA256)

    def test_notice_exists(self):
        self.assertIn("Apache License, Version 2.0", (ROOT / "NOTICE").read_text())

    def test_every_python_file_declares_its_license(self):
        missing = []
        for path in sorted(ROOT.glob("**/*.py")):
            if "dist" in path.parts:
                continue
            head = path.read_text().splitlines()[:2]
            if "# SPDX-License-Identifier: Apache-2.0" not in head:
                missing.append(str(path.relative_to(ROOT)))
        self.assertEqual(missing, [])

    def test_packaging_metadata_names_the_license(self):
        text = (ROOT / "pyproject.toml").read_text()
        self.assertIn('license = { text = "Apache-2.0" }', text)


if __name__ == "__main__":
    unittest.main()
