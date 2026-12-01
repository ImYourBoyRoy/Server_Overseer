# SPDX-License-Identifier: Apache-2.0
"""Exit codes and the exceptions that carry them."""

from __future__ import annotations

EXIT_OK = 0
EXIT_ERROR = 1
EXIT_USAGE = 2
EXIT_POLICY = 3  # the policy file blocked the run (limit/protect violation, guard)
EXIT_STAGE = 4  # the run finished but one or more stages reported problems
EXIT_PENDING = 10  # --plan only: changes are pending, nothing was applied
EXIT_RESTART_SERVICES = 11  # --restart-report only: services still run old code
EXIT_REBOOT = 12  # --restart-report only: a reboot is recommended
EXIT_LOCKED = 75  # another update-clean run holds the lock (EX_TEMPFAIL)
EXIT_INTERRUPTED = 130


class UpdateCleanError(Exception):
    exit_code = EXIT_ERROR


class UsageError(UpdateCleanError):
    exit_code = EXIT_USAGE


class PolicyError(UsageError):
    """The policy file could not be read or parsed."""


class PolicyBlocked(UpdateCleanError):
    exit_code = EXIT_POLICY


class StageFailed(UpdateCleanError):
    exit_code = EXIT_ERROR


class LockHeld(UpdateCleanError):
    exit_code = EXIT_LOCKED
