# Changelog

All notable changes. Format follows [Keep a Changelog](https://keepachangelog.com/);
versions follow [Semantic Versioning](https://semver.org/).

## [3.0.0a1] - unreleased

First Python release: a port of the 2.5.0 Bash script with policy support.

### Added
- **The restart verdict**: *no restart / restart services / reboot*, with reasons, services, whether
  a reboot is safe right now (a DKMS module missing for the newest kernel blocks it), the guests it
  would stop first, policy notes and the exact next command. In the run output (and as a plain last
  line `update-clean-restart: action=...`), in `last-run.json`, and from `--restart-report [--json]`
  (exit 0 / 11 / 12).
- **`--restart recommended|services|reboot`**: acts on the verdict, gracefully and only when asked.
  Hooks (`/etc/update-clean/hooks.d/{pre,post}-restart.d/`, root-owned and trust-checked), then
  libvirt guests (guest agent, then ACPI) and Docker containers stop cleanly, then
  `systemctl try-restart` or `systemctl reboot`. Never `virsh destroy`, never a kill. A guest that
  will not stop, a failing pre hook, or a failed safety check aborts it. `--plan` previews,
  `--ignore-blockers` overrides a safety check; it writes `last-restart.json`.
- Policy rules `graceful`, `graceful-timeout`, `restart-note`, `never-restart`; commands run with a
  timeout (`Runner.mutate(timeout=)`); key-value rows wrap with a hanging indent.
- **Verified unattended upgrades.** After the upgrade, update-clean checks that every DKMS module
  is built for the newest kernel, that `require-service` units that were running still are, and
  that `nvidia-smi` still sees the GPUs (a driver-library/module mismatch is reported as a reboot
  reason, not a failure).
- **Reboot and restart reporting**: every reboot reason (package request, newer kernel installed,
  needrestart, driver mismatch, staged firmware), services still running old code
  (`needrestart -b`), the kernel in the plan, the result block and the JSON summary. Never reboots.
- **No prompts, by construction**: unattended children get no terminal input (EOF instead of a
  hang); debconf, ucf, apt-listchanges and the needrestart apt hook are switched off.
- Policy rules `require-service`, `needrestart list|auto`, `firmware report|auto|off`,
  `lock-wait`, `forbid`; a `firmware` stage (fwupd) and `skip-stage firmware`.
- **Waits for `unattended-upgrades`** (up to `lock-wait`, default 10 minutes) instead of failing on
  the dpkg lock; example systemd units and `docs/SCHEDULING.md`.
- **Apache-2.0 license** (`LICENSE`, `NOTICE`, SPDX headers on every source file).
- **A redesigned terminal display** (`ui.py`, `render.py`):
  - the plan opens with an at-a-glance overview, then shows only the sections that have content,
    with aligned tables, packed columns, status icons and a clear verdict
    (`UP TO DATE` / `CHANGES PENDING` / `BLOCKED`);
  - policy violations lead the package table, each with the rule that fixes it;
  - runs print numbered step headings with timings, tables instead of raw `apt --simulate`
    text, indented and muted child output, and a closing result block;
  - `--color auto|always|never` (honours `NO_COLOR`), `--ascii`, and `-v/--verbose`;
  - the log file is always plain text and keeps the full raw `apt` output.
- **Policy file** (`hold`, `limit`, `protect`, `forbid`, `snap-skip`, `skip-stage`,
  `block-unattended-full-if-pci`, `log-keep`, `log-max-age-days`, `@host` scoping).
- **`--plan` / `--check`**: read-only report of everything a run would do; `--json` output;
  exit 10 when changes are pending.
- **Run lock** (`/run/update-clean.lock`), exit 75 when held.
- **Log rotation** (newest 30, max 90 days) and a private log directory.
- **Exit codes** 0/1/2/3/4/10/75/130.
- Removal of **disabled old Snap revisions** after the refresh (carried over from 2.5.0).
- Warning when the policy file is writable by everyone or owned by another user.
- **`--plan --refresh-indexes`** (root): `apt-get update` first; output kept out of `--json`.
- **Run summary**: `<log>.json` plus a stable `last-run.json` for monitoring; rotated with the logs.
- **`--show-policy [--host NAME]`**: print the rules that apply on a host, for validating a
  shared fleet file from anywhere.
- Policy violations carry a `hint` that names the rule to add.
- Pre-flight: refuse when another process holds an apt/dpkg lock; print system, kernel, disk
  headroom and held packages (as the 2.x script did).
- A 180 s timeout on every inspection command, so a hung `snapd` or `apt` cannot stall a run.
- SIGTERM is handled like Ctrl-C (the running apt/dpkg command is allowed to finish).
- End-to-end tests against stub executables; real `apt` 3.2.1 output as a parser fixture.

### Changed
- Rewritten in Python (standard library only, 3.8+), shipped as one zipapp.
- A maintenance run needs root and no longer calls `sudo` per command.
- Logs default to `/var/log/update-clean/` for root.
- The Tesla P40 check is no longer built in; it is the policy rule
  `block-unattended-full-if-pci`.
- A snap refresh blocked by a running app is reported as a problem (exit 4) and the audit and
  reboot check still run. The 2.x script aborted at that point and skipped them.

### Fixed
- A long error message no longer pushes the exit code off the screen; it wraps under the headline.
- `snap refresh` exiting non-zero no longer aborts the run (it is a reported problem), and a
  failed store check (offline) no longer hides the disabled-revision list.
- The subprocess pipe is closed after every command (a leaked file descriptor per call).
- A malformed `@host` rule is rejected on every host, not only the matching one.
- The built zipapp preserves `main()`'s exit code and is byte-for-byte reproducible
  (Python's generated zipapp entry point drops the return value and embeds the build time).
