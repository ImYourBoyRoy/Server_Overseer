#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Build dist/update-clean, a single-file zipapp, from src/.

The result is one executable file you can copy to a host and run with the system
python3 (no install step, no dependencies). The build is deterministic: file times
are fixed (SOURCE_DATE_EPOCH if set), so the same source yields the same checksum.

We write our own ``__main__.py`` instead of letting zipapp generate one, because the
generated entry point discards main()'s return value (every run would exit 0, losing
the exit-code contract) and is stamped with the current time (non-reproducible).
"""

from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import sys
import tempfile
import zipapp
from pathlib import Path
from typing import Optional

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "src" / "update_clean"
DEFAULT_OUTPUT = ROOT / "dist" / "update-clean"
DEFAULT_EPOCH = 1767225600  # 2026-01-01T00:00:00Z

ENTRY_POINT = (
    "# SPDX-License-Identifier: Apache-2.0\n"
    "import sys\nfrom update_clean.cli import main\n\nsys.exit(main())\n"
)


def build(output: Path = DEFAULT_OUTPUT, epoch: Optional[int] = None) -> str:
    """Build the zipapp at ``output`` and return its sha256."""
    epoch = int(os.environ.get("SOURCE_DATE_EPOCH", DEFAULT_EPOCH)) if epoch is None else epoch
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        package = root / "update_clean"
        package.mkdir()
        for source in sorted(PACKAGE.glob("*.py")):
            if source.name == "__main__.py":
                continue  # the package's own -m entry is not needed inside the zipapp
            shutil.copyfile(source, package / source.name)
        (root / "__main__.py").write_text(ENTRY_POINT)
        for path in [root, package, *root.rglob("*")]:
            os.utime(path, (epoch, epoch))
        zipapp.create_archive(root, output, interpreter="/usr/bin/env python3", compressed=True)
    output.chmod(0o755)
    return hashlib.sha256(output.read_bytes()).hexdigest()


def main(argv: Optional[list] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    args = parser.parse_args(argv)
    digest = build(args.output)
    print("built %s (%d bytes)\nsha256 %s" % (args.output, args.output.stat().st_size, digest))
    return 0


if __name__ == "__main__":
    sys.exit(main())
