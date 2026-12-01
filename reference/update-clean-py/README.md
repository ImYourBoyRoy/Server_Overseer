<h1 align="center">update-clean</h1>

<p align="center">
  <strong>Policy-aware APT and Snap maintenance for Ubuntu and Debian.</strong><br>
  A read-only plan, guardrails for hosts that must not change, and output you can actually read.
</p>

<p align="center">
  <img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-blue">
  <img alt="Python 3.8+" src="https://img.shields.io/badge/python-3.8%2B-blue">
  <img alt="Dependencies: none" src="https://img.shields.io/badge/dependencies-none-brightgreen">
  <img alt="Status: alpha" src="https://img.shields.io/badge/status-alpha-orange">
</p>

<p align="center">
  <img src="docs/assets/plan.svg" alt="update-clean --plan: an overview, a policy violation with its fix, the package table and a BLOCKED verdict" width="760">
</p>

`update-clean` does the routine of keeping a Linux host current in one command: it repairs
package state, shows you every change before making it, upgrades, purges what is unused,
refreshes snaps, **removes the disabled old snap revisions that quietly eat gigabytes**, audits
the result and tells you whether a reboot is needed.

What sets it apart is that it is **aware of what must not change**. A small policy file says
"keep the GPU driver where it is", "never remove this package", "don't touch that snap", and
the tool checks the *actual proposed plan* against it before anything is applied.

- **See before you run.** `--plan` shows everything a run would do, changes nothing, needs no
  root, and exits `10` when something is pending, so it drops straight into monitoring.
- **Guardrails, not hopes.** Hold packages, cap versions (`limit nvidia-driver-* < 536`), protect
  removals, skip stages, and refuse unattended upgrades on specific hardware.
- **Unattended means unattended.** Nothing it runs can wait on a prompt (debconf, conffile,
  needrestart, apt-listchanges are all off), and it waits out `unattended-upgrades` instead of
  failing on the dpkg lock. It never reboots.
- **It proves the result.** After the upgrade it checks that every DKMS module (the NVIDIA
  driver) is built for the newest kernel, that the services you listed are still running, and
  that the GPUs still answer, then reports whether a reboot is needed and why.
- **Safe to schedule.** Soft problems don't abort the audit, every run leaves a log and a
  machine-readable summary, and exit codes mean something.
- **One file, no dependencies.** A single Python script (standard library only, 3.8+). Copy it to a
  host and run it.

> **Status: alpha (3.0.0a1).** The decision logic and the whole run are covered by an
> extensive test suite, including end-to-end runs against stub `apt`/`snap`/`dpkg` executables.
> It has **not yet been rehearsed against a real package manager**: try it on a disposable
> machine before trusting it unattended.

## Contents

[Install](#install) · [Usage](#usage) · [Plan mode](#plan-mode) · [Policy](#policy) ·
[A full run](#a-full-run) · [Restarts](#restarts) · [Output](#output) · [Logs, locks and summaries](#logs-locks-and-summaries) ·
[Requirements](#requirements) · [Safety](#safety) · [Development](#development) · [License](#license)

## Install

Build the single-file executable and copy it to a host:

```bash
make pyz                                                # writes dist/update-clean (reproducible)
sudo install -m 0755 dist/update-clean /usr/local/bin/update-clean
update-clean --version
```

Optionally install a policy (see [Policy](#policy)):

```bash
sudo install -d /etc/update-clean
sudo install -m 0644 examples/policy/gpu-host.policy /etc/update-clean/policy.conf
```

The target host needs only its system `python3`. Install the program in a root-owned directory:
a policy file placed next to it is read when no other policy exists.

## Usage

```bash
update-clean --plan                  # what would a run do? read-only, no root needed
sudo update-clean                    # interactive: every plan is shown and confirmed
sudo update-clean --yes              # unattended: the displayed plans are auto-approved
sudo update-clean --yes --safe-upgrade   # unattended, and the upgrade stage never removes packages
```

To run it every night from a systemd timer, and alongside (or instead of) Ubuntu's own
`unattended-upgrades`, see [docs/SCHEDULING.md](docs/SCHEDULING.md).

| Option | What it does |
|---|---|
| `--plan`, `--check` | Show what a run would do and change nothing. Exit `10` if changes are pending. |
| `--json` | With `--plan`: the same report as stable JSON. |
| `--refresh-indexes` | With `--plan`: run `apt-get update` first (root; changes only apt's package lists). |
| `--restart-report` | Read-only restart verdict: none / restart services / reboot, with reasons and the next command. Exit `0` / `11` / `12`; add `--json` for agents. |
| `--restart recommended\|services\|reboot` | Act on the verdict, gracefully (hooks, guests and containers stop cleanly, then restart). Add `--plan` to preview. |
| `--ignore-blockers`, `--hooks-dir DIR` | With `--restart`: override a failed safety check; use another hooks directory. |
| `--yes`, `-y` | Unattended: auto-approve the displayed plans; allow non-TTY use. |
| `--safe-upgrade` | `upgrade --with-new-pkgs` instead of `full-upgrade` (default). |
| `--autoclean` | Remove only obsolete cached archives instead of the whole `.deb` cache. |
| `--no-snap`, `--no-snap-prune`, `--no-rc-purge` | Skip snaps, old snap revisions, or residual-config purging. |
| `--policy FILE` | Use this policy file. |
| `--show-policy [--host NAME]` | Print the rules that apply on a host and exit. |
| `--color auto\|always\|never`, `--ascii`, `-v/--verbose` | Control the [output](#output). |
| `--log-dir DIR`, `--log-keep N`, `--log-max-age-days D` | Log location and rotation. |

## Plan mode

`--plan` computes everything a run would do and **changes nothing**: it takes no lock, writes no
log, needs no root, and reads only cached package indexes (the report says how old they are).
This is enforced in code: the runner has separate `capture` (inspect) and `mutate` (change)
calls, and `mutate` refuses to run in plan mode.

`--plan --json` prints a versioned report (`schema_version: 1`) for dashboards and scripts. Policy
violations in it carry a `hint` naming the rule that fixes them.

| Exit code | Meaning |
|:-:|---|
| `0` | Success, or (plan) nothing to do. |
| `1` | Error. |
| `2` | Usage error, including an unreadable or invalid policy file. |
| `3` | Blocked by the policy file. |
| `4` | The run finished, but a stage reported a problem (for example a snap refresh held by a running app). |
| `10` | `--plan` only: changes are pending. |
| `11` | `--restart-report` only: services still run old code. |
| `12` | `--restart-report` only: a reboot is recommended. |
| `75` | Another update-clean run holds the lock. |
| `130` | Interrupted. |

## Policy

A policy file is one rule per line. Every rule *restricts* what the tool does.

```text
hold nvidia-* libnvidia-*                  # keep apt-mark holds on these; added if missing
limit nvidia-driver-* < 536                # stop if a plan would install a version outside this
protect linux-image-generic                # a plan may never remove these
forbid nvidia-*-open                       # a plan may never newly install these
require-service docker.service             # must still be running after the upgrade, if it was before
needrestart list                           # report services running old code (or: auto = restart them)
firmware report                            # list fwupd updates (or: auto = install them, off = skip)
lock-wait 20                               # minutes to outwait unattended-upgrades for the dpkg lock
graceful libvirt docker                    # --restart stops guests and containers cleanly first
restart-note "Run vm-shutdown first."      # shown with every restart verdict
snap-skip firefox                          # never refresh or prune this snap
skip-stage snap-prune                      # skip a whole stage
block-unattended-full-if-pci "Tesla P40"   # optional: refuse `--yes` full-upgrade on this hardware
@gpu-*  hold nvidia-*                      # a leading @hostglob scopes a rule to matching hosts
```

A violating plan stops the run with exit `3` **before anything is applied**, and each violation
says how to resolve it. The file is read from `--policy`, `$UPDATE_CLEAN_POLICY`,
`/etc/update-clean/policy.conf`, or `update-clean.policy` next to the program, in that order.
`--show-policy --host gpu-01` checks a shared fleet file from anywhere, and a mistake in any rule
(even one scoped to another host) fails everywhere with a `file:line` message.

Full reference: [docs/POLICY.md](docs/POLICY.md). Starting points: [examples/policy/](examples/policy/).

## A full run

<details>
<summary>An unattended run, start to finish (output from a scripted demo host)</summary>
<br>
<img src="docs/assets/apply.svg" alt="update-clean --yes: eleven numbered steps from repairing dpkg to the restart check, ending in a green DONE block" width="760">
</details>

1. Repair interrupted dpkg configuration; preview and apply a broken-dependency repair.
2. Enforce the policy's `hold` rules.
3. Refresh the package indexes (any repository error stops the run).
4. Preview the upgrade, **check it against the policy**, then apply it.
5. Preview and apply `autoremove --purge`; purge residual `rc` configurations (bootloader and protected packages are never selected).
6. Clean the `.deb` cache.
7. Refresh snaps, then remove **disabled** old revisions (the active revision is never selected).
8. List fwupd firmware updates (installed only with `firmware auto`).
9. **Verify health:** DKMS modules built for the newest kernel, `require-service` units still running, GPUs still answering.
10. Audit (`apt-get check`, `dpkg --audit`).
11. **Give a restart verdict**: no restart, restart services, or reboot, with the reasons, any blocker, and the exact next command. It never restarts anything itself.

Before step 1, if another package manager holds the apt/dpkg lock (typically `unattended-upgrades`
at dawn), it waits up to `lock-wait` minutes rather than failing. A *soft* problem (a
snap refresh blocked by a running app, an offline store check) is recorded and the run carries
on to the audit and the reboot check, ending with exit `4`. A *hard* failure (a failed
`apt-get update`, an inconsistent dpkg state, a policy violation) stops the run.

## Restarts

update-clean **never restarts or reboots on its own**; it tells you, and whatever ran it, what the
machine needs. The verdict (no restart / restart services / reboot, with the reasons, whether a
reboot is safe right now, and the next command) is in the run output, in `last-run.json`, and
from `update-clean --restart-report --json`. The last line of a run is always a plain
`update-clean-restart: action=... services=... reasons=... blockers=...`, easy for a script or an
agent to read.

Acting on it is a separate, explicit step: `update-clean --restart recommended` runs your
pre-restart hooks, stops libvirt guests (guest agent, then ACPI) and Docker containers
gracefully, **never forcing anything off**, then restarts the services or reboots. A reboot is
refused if a health check says it is unsafe. Details, hooks and the agent workflow:
[docs/RESTARTS.md](docs/RESTARTS.md).

<p align="center">
  <img src="docs/assets/restart.svg" alt="update-clean --restart-report: REBOOT RECOMMENDED, the reasons, the guests and containers a reboot stops first, a note from the policy and the next command" width="760">
</p>

## Output

The screen is designed to be read quickly and to survive any terminal:

- **A summary first.** The plan opens with an overview of counts, then only the sections that
  have something in them; the verdict (`UP TO DATE`, `CHANGES PENDING`, `BLOCKED`) is last.
- **Worst news first.** Policy violations lead the package table, then removals, then the rest.
- **Long lists stay short.** Tables show the first 20 rows (`-v` shows all) and short items such
  as snap revisions are packed into columns. The log and `--json` always keep everything.
- **Colour that behaves.** On only when the output is a terminal; off for pipes and files;
  `NO_COLOR` is honoured; `--color always|never` overrides. Only the 16 standard ANSI colours are
  used, so every terminal theme works.
- **Unicode with a fallback.** Box and status glyphs on UTF-8 terminals; plain ASCII on the Linux
  console, with `--ascii`, or with `UPDATE_CLEAN_ASCII=1`.
- **Fits the width.** Layout follows `$COLUMNS`/the terminal (64 to 110 columns).
- **The log is always plain text**, even when the screen is coloured, and keeps the full raw
  `apt` output that the screen summarises.

## Logs, locks and summaries

- A **lock** (`/run/update-clean.lock`) serialises runs; a second run exits `75` and says who holds it.
- **Logs** go to `/var/log/update-clean/` (mode 0600, directory 0700), rotated by count (newest
  30) and age (90 days); change them with `--log-keep`, `--log-max-age-days`, or the policy.
- Every run writes a **summary** next to its log and refreshes `last-run.json`, a stable path for
  monitoring:

```json
{"schema_version": 1, "host": "gpu-01", "mode": "apply", "ok": true, "exit_code": 0,
 "started": "2026-11-26T18:10:09Z", "finished": "2026-11-26T18:14:51Z",
 "changes": {"upgrade": 9, "snap_prune": 13}, "problems": [], "error": null,
 "reboot": {"required": false, "packages": []},
 "policy_source": "/etc/update-clean/policy.conf", "log": "/var/log/update-clean/20261126-181009-4242.log"}
```

## Requirements

- Linux with **APT 2.1.10 or newer** (Ubuntu 22.04+, Debian 11+) and **Python 3.8+**.
- Snap, `needrestart`, `dkms`, `fwupd`, `nvidia-smi` and `systemctl` are all optional; the
  checks that need them are skipped if absent. `fuser` (psmisc) enables the apt-lock wait.
- A maintenance run needs root; `--plan` does not.

## Safety

- A plan that violates the policy is refused before anything is applied.
- A stop request (SIGTERM) is treated like Ctrl-C: the running `apt`/`dpkg` command is allowed to
  finish rather than being killed mid-transaction.
- `--yes` auto-approves the plans it *displays*, including removals APT proposes. Bound what an
  unattended run may do with `protect`, `forbid`, `limit` and `skip-stage`, and review with `--plan`.
- It never reboots or restarts services on its own (only `--restart` does, gracefully, and never
  with `virsh destroy` or a kill), and never flashes firmware unless the policy says `firmware auto`.
- Restart hooks are the one place a command comes from outside the program, so a hook that is not
  root-owned, or is writable by anyone else, is refused.
- The policy file is warned about when others can write to it. See [SECURITY.md](SECURITY.md).

It does not upgrade between Ubuntu releases, manage Flatpak or firmware, or reboot.

## Development

```bash
make test         # the full test suite, standard library only
make lint         # ruff (CI runs it)
make compat       # syntax check against Python 3.8
make pyz          # build dist/update-clean
make screenshots  # re-render docs/assets/ from the real CLI
```

Design notes and the reasoning behind them are in [docs/DESIGN.md](docs/DESIGN.md); contribution
rules in [CONTRIBUTING.md](CONTRIBUTING.md); release steps in [docs/RELEASING.md](docs/RELEASING.md);
history in [CHANGELOG.md](CHANGELOG.md). Upgrading from the 2.x Bash script? See the changelog:
the P40 refusal, for example, is now a policy rule.

## License

[Apache License 2.0](LICENSE). Copyright 2026 The update-clean contributors; see [NOTICE](NOTICE).
