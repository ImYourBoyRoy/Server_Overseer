# SPDX-License-Identifier: Apache-2.0
"""Single-instance lock so two update-clean runs can never overlap."""

from __future__ import annotations

import errno
import fcntl
import os
from contextlib import contextmanager
from pathlib import Path
from typing import Iterator, Optional

from update_clean.errors import LockHeld

DEFAULT_LOCK = Path("/run/update-clean.lock")
ENV_LOCK = "UPDATE_CLEAN_LOCK"


def lock_path(env: Optional[dict] = None) -> Path:
    env = os.environ if env is None else env
    return Path(env[ENV_LOCK]) if env.get(ENV_LOCK) else DEFAULT_LOCK


@contextmanager
def exclusive_lock(path: Path) -> Iterator[None]:
    """Hold an exclusive, non-blocking flock for the duration of the block.

    The lock file is never deleted (deleting it races with a waiter); the kernel
    releases the lock when the process exits, however it exits."""
    fd = os.open(str(path), os.O_RDWR | os.O_CREAT, 0o600)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as exc:
            if exc.errno not in (errno.EAGAIN, errno.EACCES, errno.EWOULDBLOCK):
                raise
            holder = os.pread(fd, 32, 0).decode("ascii", "replace").strip() or "unknown"
            raise LockHeld(
                "another update-clean run holds %s (pid %s); wait for it to finish" % (path, holder)
            ) from None
        os.ftruncate(fd, 0)
        os.write(fd, ("%d\n" % os.getpid()).encode("ascii"))
        try:
            yield
        finally:
            fcntl.flock(fd, fcntl.LOCK_UN)
    finally:
        os.close(fd)
