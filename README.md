# Server Overseer

Keep a fleet of Linux servers updated, restarted safely and under control, from a laptop or a phone,
without typing a sudo password for routine work, and without letting an AI agent hold one either.

**Status (2026-12-04): working, not finished.** The daemon, the CLI and a desktop app are built and tested (the app on Linux by hand; on Windows and macOS only by the automated checks, see Platforms):
fleet overview, accounts (sudo passwords in the system keyring), updates, service and reboot control, rules and
before/after-restart tasks, a device manager (add a server, push the daemon, uninstall), a read-only cooling view of the hosts'
fan controller (with guards before a long upgrade or a reboot), and tracked bulk actions (update, install the daemon,
restart, shut down, copy update settings, restart or stop a service) with a parallel limit, a circuit breaker, wait-for-restart and run history. **The risky operations (bulk
runs, restart, shutdown, the update run) have been exercised against fakes and scripted hosts, and the update run, a service restart and a reboot ran once on a single real host (a lab host, 2026-12-08); nothing has run on a fleet, and the
daemon is installed on one host.** The daemon computes the update plan, the restart verdict and the update run itself, in Rust
(`crates/overseer-engine`, checked against 138 scripted scenarios recorded from the former Python reference and on one real host, read-only); restarting
service restarts and the reboot also run in the daemon (E3 of [docs/ENGINE_PORT.md](docs/ENGINE_PORT.md), built against fakes, then run once on a lab host), so nothing in the daemon or the app starts or looks for the host's `update-clean` (E4, 2026-12-06: the `--engine` option, the status line, the app probe's calls and the `sudo update-clean --restart` hints are gone; only the shared lock, log and policy file names remain). **The installer lets you
choose the account the daemon runs as** (an existing one, or a new dedicated one) and never creates or changes an account otherwise. Both the account and who may call the daemon can be changed later from the CLI
(`overseer account`, `overseer access`), MCP (always approved by a person) and the app, with a self-undoing account switch;
see [deploy/README.md](deploy/README.md). An update run takes options (safe upgrade, cache clean mode, per-run stage skips), the same on `overseer plan`/`apply`, MCP and the app's Updates tab (D1, against fakes only). Each device also keeps saved update settings that every run follows, unattended ones too, and a list of locked applications (held at their installed version), in a marked block of its policy file (`overseer settings`, MCP read, and a card on the Updates tab; against fakes only). A device's settings and locks can be copied to other devices from the card or the fleet page, previewed per device and undoable (names only; each device stamps its own versions; docs/SETTINGS_COPY.md; against fakes only). **Schedule preview (SCH-1, 2026-12-06, against fakes only):** `overseer schedule preview --file schedule.json` (or `-` for stdin; `--count`, `--from`, `--zone`, `--local`) says in words what a draft schedule means and lists its next runs in the server's local time and in UTC, with warnings; the daemon answers it read-only from its own time zone data (`ScheduleDryRun`), `--local` computes on your computer instead. The app has a preview-only **Schedules** tab (builder or pasted document). Nothing is saved and nothing fires yet (`docs/SCHEDULES.md`, `docs/SCH1_PLAN.md`); time zones use `jiff` 1.1.0. Not built: saving and running schedules, a schedule builder that can be copied between servers,
signed device commands, held prompts, staged waves and rings, phone notifications, and apps for Android and iOS. An MCP gateway for AI agents (`overseer mcp`, with per-host
ask/auto approvals) is built but has not been tried with a real agent or host. See
[docs/REQUIREMENTS.md](docs/REQUIREMENTS.md) for the line-by-line status. Names are working names.

## The plan in one paragraph

One Rust program with several faces over a single signed protocol: an on-demand **CLI** (the behaviour
that exists today), a per-host **daemon** split into an unprivileged network part and a small root
executor that accepts only a fixed list of typed operations, a **fleet manager** (rings, parallel
updates, maintenance windows, per-host exclusions, compliance view), an **MCP server** so AI agents can
act with per-host approval modes, and **native apps** for Windows, macOS, Linux, Android and iOS with a
device manager that adds a server over SSH. It also manages services and listening ports (including
replacing Ubuntu's `unattended-upgrades`) and lets you and your agents read the code and config behind
them, read-only. There is no web service. Read the full design in [docs/DESIGN.md](docs/DESIGN.md).

## What is in this repository

| Path | What |
|---|---|
| [docs/DESIGN.md](docs/DESIGN.md) | The design, decisions and phased plan. Start here. |
| [docs/BUILD.md](docs/BUILD.md) | How every platform is built and cross-compiled, with evidence. |
| [`crates/overseer-engine/tests/golden/`](crates/overseer-engine/tests/golden/README.md) | Frozen golden vectors recorded from the former Python `update-clean` 3.0.0a1 (removed 2026-12-06; the project is Rust only). They are the conformance specification. |
| [`legacy/update-clean-bash/`](legacy/update-clean-bash/README.md) | The owner's Bash `update-clean` 2.5.0, tracked for manual runs. Not part of the tool. |
| `overseer service ...` | **Service manager** (S0 to S5 of [docs/SERVICES_MANAGER.md](docs/SERVICES_MANAGER.md), built against fakes, with one CLI rehearsal on a real lab host on 2026-12-15 (list, show, an ordinary restart and a guarded ssh restart); the fleet bulk form is app-only: its planner and runner ran once against one real server's daemon through a test harness on 2026-12-15, the window and a multi-server run never): `list` (flags `--kind`, `--state`, `--enabled`, `--search`, `--needs-restart`, `--overridden`, `--protected`, `--limit`), `show UNIT [--journal [N]] [--errors]`, `journal UNIT`, `start`, `stop`, `restart`, `reload`, `reset-failed`, `enable [--now]`, `disable [--now]` (`--yes`, `--detach`), `override set UNIT SECTION.KEY=VALUE... [--yes]` / `override remove UNIT [--yes]`, and `protect list` / `protect add PATTERN --level blocked\|guarded\|warn [--why TEXT]` / `protect remove PATTERN` (your own protection rules for the host). A change asks "Continue? [y/N]" in a terminal and is refused without `--yes` otherwise; there is no typed phrase. Blocked units (Overseer itself, D-Bus, login, journald, networkd, resolved, the firewall, networking, the fan controller, anything serving a reserved port) are refused with the host's own sentence, the same on the CLI, in MCP and in the app. **ssh\* and tailscaled are guarded:** only start, restart, reload and reset-failed are offered, and a restart first checks the configuration (`sshd -t` for ssh), arms a transient `systemd-run` timer that starts the unit again after 90 seconds if it does not come back, restarts, verifies and cancels the timer (a restart interrupted by a daemon restart is finished at the next start). The MCP gateway has `list_services`, `show_service`, `service_journal` (redacted, capped at 200 lines, audited, untrusted data), `request_service_{start,restart,reload,reset_failed,stop,enable,enable_now,disable,disable_now}`, `request_set_override` and `request_remove_override`; every request waits for a person unless that kind is set to run at once (never for critical changes). The daemon advertises `services/1`, `services/2` and `services/3`. **Behaviour change (2026-12-10): a host that set restarts to run at once now still asks a person first for a critical change.** Critical changes are restarting a careful or guarded service (Docker, file shares, ssh, tailscaled), any action on a service the host's update rules require, and every override of a unit's settings; they have no run-at-once setting. Stop, enable and disable (and their `--now` forms) are a new separate kind, "Service changes", that starts as ask on every host. |
| `config/fleet.policy.example` | The fleet policy template (copy to the git-ignored `config/fleet.policy` for your own hosts) (per-host rules, protected packages, required services, graceful restart handlers). |
| `crates/overseer-engine/tests/fleet_policy.rs` | Tests pinning the fleet policy's meaning. |
| [`crates/`](crates/) | **The daemon (S1)**: `overseer-proto` (typed operations), `overseer-schedule` (schedule previews: calendar rules, time zones, DST, the plain-language sentence), `overseer-engine` (the update engine: plan, restart verdict and the update run itself), `overseer-exec` (root executor), `overseerd` (unprivileged front door), `overseer` (CLI and SSH bridge). Rust workspace, 175 tests. |
| [`deploy/`](deploy/README.md) | systemd units, `install.sh` / `uninstall.sh` (with `--dry-run`), and `build-bundle.sh` for the static x86_64 bundle. |
| [`app/`](app/README.md) | **The desktop app** (Tauri 2 + Svelte 5, Linux): fleet overview, accounts, per-host updates, services, ports, containers, VMs, rules, bulk actions and a read-only cooling view (temperatures and fans from each host's existing fan controller, with warnings before long operations and a reboot refusal during a thermal alarm), and **network tests** (one click checks the whole fleet and says what works, what is slower than usual and what changed; underneath, connection, port and speed checks from this device to each server, a server-to-server reachability grid, and `iperf3` speed between servers where it is already installed; [docs/NET_TESTS.md](docs/NET_TESTS.md)). |
| `spike/` | The throwaway build test (cross-compile matrix and a one-line Tauri app). Evidence for `docs/BUILD.md`, not the product. |
| `contract/` | Home of the extracted JSON schemas and golden vectors (phase P0, not started). |
| `scripts/` | `check-private.sh`: scans what git would publish for the owner's private values (see below). |
| `.github/workflows/` | CI: Rust and frontend tests, formatting and lint, and the privacy scan. |
| `docs/rollouts/` | Dated records of real-host runs. First: your own, kept private (see `docs/rollouts/README.md`). |
| [AGENTS.md](AGENTS.md) | Instructions for AI coding agents (`CLAUDE.md` imports it). |

## Platforms

| System | What you get | Needs |
|---|---|---|
| **Linux** x86_64 | the desktop app (`.deb`, `.rpm`, `.AppImage`) and the static daemon bundle | the daemon runs on systemd servers (Ubuntu and Debian are what it has been run on) |
| **Windows** 10 or later, x64 | the desktop app (`.msi`, `.exe`) | the OpenSSH client (`ssh`, `ssh-keygen`, `ssh-keyscan`) and `tar`, both part of Windows |
| **macOS** (Apple silicon and Intel) | the desktop app (`.dmg`) | `ssh`, `ssh-keygen`, `ssh-keyscan` and `tar`, all part of macOS |

The daemon and the CLI are Linux server software. The desktop app on any system manages Linux servers over SSH, and every
installer carries the daemon bundle it installs on a server. Saved sudo passwords go to the system's own store: Secret Service
(Linux), Keychain (macOS), Credential Manager (Windows).

**What has been verified.** GitHub-hosted runners for all three systems build the app, lint it and run its unit tests on every
push. A person has run the app on Linux only. The Windows and macOS keystores, SSH from those systems to a real server, and the
installers themselves have **never been run by hand**. The installers are **not code-signed** (no certificates exist yet):
Windows SmartScreen and macOS Gatekeeper will warn. Releases are built by `.github/workflows/release.yml` when a `v*` tag is pushed,
into a draft pre-release, and nothing is published until a person publishes it. See [docs/BUILD.md](docs/BUILD.md).

## See it: the desktop app

```bash
cd app && pnpm install && cargo tauri build --no-bundle
./src-tauri/target/release/server-overseer
```

Add servers in the app; hosts from a Server_Manager inventory are picked up when one is present. See [app/README.md](app/README.md).
The app keeps its history and an observed copy of each server's configuration in one private SQLite file
(`~/.config/overseer/overseer.db`), shows what changed on each server, and can undo a rules or update-settings change
through the daemon.

## Before you commit or publish

Real values (host names, addresses, user names, vault paths) must stay out of tracked files. Put your own terms,
one per line, in the git-ignored `config/private-terms.txt` (the script also reads the app's saved hosts and
accounts for names and addresses), then run:

```bash
scripts/check-private.sh
```

It scans everything git would commit and exits non-zero on any match. CI runs it with the generic checks
(private keys, tokens, home-directory paths) only, since your private terms are not in the repository.

## Try the engine (read-only)

Requirements: a Rust toolchain. Nothing is installed or changed on the machine.

```bash
cargo test --workspace                     # the whole daemon, engine and conformance vectors, against fakes
cargo run -q -p overseer -- schedule preview --local --file config/schedule.example.json   # a draft schedule in words plus its next runs (read-only, computed here)
cargo run -q -p overseer-engine -- plan    # what a full update would install on this machine (read-only)
cargo run -q -p overseer-engine -- verdict # whether a restart or reboot is needed (read-only)
```

Representative output of the schedule preview (abridged: the notes and the content-hash line are left out; run on 2026-12-06 with `--from 2026-12-04T12:00:00Z --now 2026-12-04T12:00:00Z --count 4`;
exit status 0 when the document is valid, 1 when it has an error finding, and `--json` prints the whole reply):

```
Nightly updates (nightly-updates): valid
Every Tuesday and Thursday around 03:30 (up to 20 minutes later), America/Chicago, only between 02:00 and 05:00. It checks for updates (read-only), installs updates, and restarts services that run old code. If the server was off, it catches up once, inside the window, within 3 hours. Skips 24 to 26 December.
Time zone data: system 2026f (computed here, not by the server)

Next 4 runs after 2026-12-04 12:00:00Z
   #  Local                           UTC
   1  Tue 2026-12-08 03:30-03:50 CST  2026-12-08 09:30:00Z to 09:50:00Z
   2  Thu 2026-12-10 03:30-03:50 CST  2026-12-10 09:30:00Z to 09:50:00Z
   3  Tue 2026-12-15 03:30-03:50 CST  2026-12-15 09:30:00Z to 09:50:00Z
   4  Thu 2026-12-17 03:30-03:50 CST  2026-12-17 09:30:00Z to 09:50:00Z
```

Anything that changes a real machine (update, restart, reboot) goes through the daemon and needs the owner's explicit approval for
that host (see [AGENTS.md](AGENTS.md)).

## Relationship to Server_Manager

This project sits inside the `Server_Manager` checkout but is its own Git repository. Server_Manager owns
the hosts: inventory, host-specific rules, the deployed Bash `update-clean`, and VM shutdown. Overseer
follows those rules for any action on a real host.

## License

Not chosen yet for the Rust project. (The removed Python reference was Apache-2.0; its copy is in git history and the owner's archive.)
