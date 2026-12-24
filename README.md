<p align="center"><img src="app/src-tauri/icons/128x128@2x.png" alt="Server Overseer icon" width="96" height="96"></p>

<h1 align="center">Server Overseer</h1>

<p align="center">
  <strong>Keep a fleet of Linux servers updated, restarted safely and under control.</strong><br>
  One desktop app, one command line and one MCP server for your AI agents, over a small daemon on each server.
  No sudo password to type for routine work, and no way for an agent to hold one.
</p>

<p align="center">
  <a href="https://github.com/ImYourBoyRoy/Server_Overseer/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/ImYourBoyRoy/Server_Overseer/ci.yml?branch=main&style=for-the-badge&label=CI" alt="CI status"></a>
  <img src="https://img.shields.io/badge/platforms-Linux%20%7C%20Windows%20%7C%20macOS-0f766e?style=for-the-badge" alt="Linux, Windows and macOS">
  <img src="https://img.shields.io/badge/runtime-Rust%20%2B%20Tauri%202%20%2B%20Svelte%205-D97706?style=for-the-badge&logo=rust&logoColor=white" alt="Rust, Tauri 2 and Svelte 5">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-PolyForm%20Noncommercial-15803D?style=for-the-badge" alt="PolyForm Noncommercial license"></a>
</p>

<p align="center">
  <a href="#install">Install</a> · <a href="#try-it-in-two-minutes">Try it</a> · <a href="#features">Features</a> · <a href="#command-line">Command line</a> · <a href="#ai-agents-mcp">AI agents</a> · <a href="#safety-model">Safety</a> · <a href="docs/DESIGN.md">Design</a> · <a href="#license">License</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/img/fleet-light.webp">
    <img src="docs/img/fleet-dark.webp" alt="The fleet overview: health bar, what needs attention and one-click fixes" width="880">
  </picture>
</p>
<p align="center"><sub>The desktop app on a fictional fleet (the built-in demo). Nothing in these pictures is a real server.</sub></p>

> **Status: working, not finished.** Daemon, CLI, MCP server and the Linux app are built and tested, and updates, a service restart and a reboot
> have run on **one** real lab server. Nothing has run on a whole fleet. The Windows and macOS apps are built and tested by CI but have
> **never been run by a person**, and their installers are unsigned. Details: [Platforms](#platforms), [requirements](docs/REQUIREMENTS.md).

## Features

- **Fleet overview.** Health bar, a "needs you" list (failed services, full disks, security updates, restarts) and a one-click fix beside each item, or one button for the same fix on several servers.
- **Updates.** Plan (read-only), update everything or chosen packages, lock a package at its version, per-device update settings you can copy to other servers.
- **Safe restarts.** A restart verdict says what runs old code and what a reboot would interrupt. Reboots need the current verdict and the host name typed.
- **Services.** List, show, journal, start, stop, restart, reload, enable, disable. Your remote access (`ssh`, `tailscaled`) gets a preflight and a rescue timer; the daemon's own units, the network and the firewall are refused.
- **Bulk runs.** Tracked runs with a parallel limit, a canary first, a circuit breaker, wait-for-restart and history, with retry and undo where it makes sense.
- **What changed.** An observed copy of every server's rules, settings and system summary, so you can see what moved and undo a rules or settings change.
- **Network tests.** Connection, port and speed checks from this device and between servers, judged against each server's own history.
- **Accounts.** Sudo passwords live only in your system keyring (Secret Service, Keychain or Credential Manager), never in a file or a log.
- **AI agents (MCP).** Agents can read freely; every change waits for your approval in the app, per server.
- **Updates itself.** The app checks for a newer release (about twice a day, or on demand), shows what is new and installs it only when you click; every package is signature-checked first. [How releases work](docs/RELEASING.md).
- **Schedules** (preview only). Draft a schedule and see in plain words, and in a table of next runs, when it would fire. Nothing is saved or fired yet.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/img/server-overview-light.webp">
    <img src="docs/img/server-overview-dark.webp" alt="One server: next steps, memory and CPU trends, disks and daemon status" width="430">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/img/server-updates-light.webp">
    <img src="docs/img/server-updates-dark.webp" alt="Update settings, locked applications and the package list" width="430">
  </picture>
</p>
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/img/server-services-light.webp">
    <img src="docs/img/server-services-dark.webp" alt="Services with state filters and per-unit actions" width="430">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/img/network-tests-light.webp">
    <img src="docs/img/network-tests-dark.webp" alt="Fleet network check: reachability grid and speeds" width="430">
  </picture>
</p>

<p align="center">
  <img src="docs/img/tour.gif" alt="A short tour: the fleet, one server's updates, services and changes, the network tests and the app's own update dialog" width="760">
</p>
<p align="center"><sub>A 20-second tour of the demo. Pictures follow your light or dark theme on GitHub.</sub></p>

<details>
<summary>More screenshots</summary>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/img/server-changes-light.webp">
    <img src="docs/img/server-changes-dark.webp" alt="What changed on a server, with Undo for rules and settings" width="430">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/img/accounts-light.webp">
    <img src="docs/img/accounts-dark.webp" alt="Accounts: user names and sudo passwords kept in the keyring" width="430">
  </picture>
</p>
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/img/update-dialog-light.webp">
    <img src="docs/img/update-dialog-dark.webp" alt="The app's own update dialog: what is new, a signature-checked download, nothing installed until you click" width="620">
  </picture>
</p>
</details>

## How it fits together

```
 desktop app ─┐
 overseer CLI ┼─ ssh host 'overseer bridge' ─▶ overseerd ─────────▶ overseer-exec
 AI agent ────┘    (SSH keys, no open port)    unprivileged:          root, no network:
   via `overseer mcp`                          who may call, audit    a closed list of typed operations
```

| Part | Runs as | Does |
|---|---|---|
| `overseer-exec` | root | the only part that changes the machine; accepts a closed list of typed operations, never command text |
| `overseerd` | an unprivileged account **you** choose | decides who may call, audits state-changing requests, runs the update engine |
| `overseer` | the caller | the CLI; `overseer bridge` relays the protocol over SSH; `overseer mcp` serves AI agents |
| desktop app | you | manages servers over SSH, installs the daemon, shows everything above |

## Install

**Desktop app**: download the installer for your system from [Releases](../../releases): `.deb`, `.rpm` or `.AppImage` (Linux), `.msi` or `.exe` (Windows), `.dmg` (macOS, Apple silicon and Intel). Every installer carries the daemon bundle it installs on servers.

The installers are **not code-signed**. Windows SmartScreen shows a warning (More info, Run anyway). On macOS, right-click the app and choose Open, or run `xattr -dr com.apple.quarantine "/Applications/Server Overseer.app"`.

**Your servers** need systemd, `sudo`, SSH key login and x86_64 Linux (Ubuntu and Debian are what it has been run on). In the app choose **Add server**, then **Install daemon**. Which account the daemon runs as is always your choice, and nothing is created unless you pick "create". To install by hand, see [deploy/README.md](deploy/README.md).

**Your computer** needs the OpenSSH client (`ssh`, `ssh-keygen`, `ssh-keyscan`) and `tar`: standard on Linux and macOS, and part of Windows 10 and later.

## Try it in two minutes

No server needed: the demo runs the real interface in a browser against a fictional fleet.

```bash
git clone https://github.com/ImYourBoyRoy/Server_Overseer.git
cd Server_Overseer/app
pnpm install
pnpm demo            # opens http://localhost:5199
```

Or look at the engine on this machine, read-only (needs a Rust toolchain):

```bash
cargo test --workspace                                        # daemon, engine and frozen conformance vectors, against fakes
cargo run -q -p overseer -- schedule preview --local --file config/schedule.example.json
cargo run -q -p overseer-engine -- plan                       # what a full update would install here
cargo run -q -p overseer-engine -- verdict                    # whether a restart or reboot is needed
```

<details>
<summary>Verified output of the schedule preview (abridged, run 2026-12-06)</summary>

```
Nightly updates (nightly-updates): valid
Every Tuesday and Thursday around 03:30 (up to 20 minutes later), America/Chicago, only between 02:00 and 05:00. ...
Time zone data: system 2026f (computed here, not by the server)

Next 4 runs after 2026-12-04 12:00:00Z
   #  Local                           UTC
   1  Tue 2026-12-08 03:30-03:50 CST  2026-12-08 09:30:00Z to 09:50:00Z
   2  Thu 2026-12-10 03:30-03:50 CST  2026-12-10 09:30:00Z to 09:50:00Z
   3  Tue 2026-12-15 03:30-03:50 CST  2026-12-15 09:30:00Z to 09:50:00Z
   4  Thu 2026-12-17 03:30-03:50 CST  2026-12-17 09:30:00Z to 09:50:00Z
```

Exit status 0 when the document is valid, 1 when it has an error finding; `--json` prints the whole reply.
</details>

## Command line

Run on a server (or through `ssh host overseer ...`). `--json` prints the raw reply; every change needs the daemon, which needs an allowed caller.

```bash
overseer status                 # daemon, engine and queue state
overseer plan                   # read-only simulation of an update run
overseer apply                  # run it (--packages to pick some)
overseer verdict                # what needs a restart or reboot, and the id to confirm a reboot with
overseer restart                # restart services that run old code (--units nginx.service for just one)
overseer reboot --current --yes # only if the verdict still matches
overseer service list           # also: show, journal, start, stop, restart, reload, enable, disable
overseer settings               # update settings and locked applications
overseer account / access       # who the daemon runs as, and who may call it
```

`overseer --help` lists everything (jobs, log, hold, resume, interrupt, busy, policy, task, schedule, approvals, mcp, bridge).

## AI agents (MCP)

`overseer mcp` speaks the Model Context Protocol on stdio. Reads are free. Every change an agent asks for waits in the app (or `overseer approvals`) until you approve or deny it, per server and per kind of change; critical changes always wait. The gateway has no tool that approves, edits a policy or runs a command. An agent that can run shell commands as you can still do anything you can: keep it away from your keyring.

## Safety model

- **Privilege split.** The only root part has no network and accepts typed operations from a fixed list, not strings.
- **No secrets in the tool.** Sudo passwords stay in the OS keyring and are sent only to `sudo` on the server. They never reach a file, a log, an argument or an agent.
- **No account surprises.** Overseer never creates, changes or removes a user or group unless you choose "create" for that install.
- **Hard limits.** Never `SIGKILL` on `apt`, `dpkg` or `snap`; no `virsh destroy`, VM kill or host-reboot fallback; the firewall, networking and the fan controller are out of scope.
- **Checked before it changes anything.** Strict SSH host keys, a signed or checksum-verified daemon bundle, and a typed confirmation for restarts, shutdowns and bulk stops.

## Platforms

| System | App | Needs |
|---|---|---|
| **Linux** x86_64 | `.deb`, `.rpm`, `.AppImage`, plus the static daemon bundle | systemd servers for the daemon |
| **Windows** 10 or later, x64 | `.msi`, `.exe` | OpenSSH client and `tar` (both included) |
| **macOS** (Apple silicon, Intel) | `.dmg` | `ssh`, `ssh-keygen`, `ssh-keyscan`, `tar` (all included) |

The daemon and CLI are Linux server software; the app on any system manages Linux servers over SSH. **Verified:** every push builds, lints and unit-tests the app on GitHub's Linux, Windows and macOS runners, and a person has run it on Linux. **Not verified:** the Windows and macOS keystores, SSH from those systems to a real server, the installers, and the app window there. The installers are unsigned. Releases are built by [`release.yml`](.github/workflows/release.yml) from a `v*` tag into a draft pre-release; nothing is published until a person publishes it. **In-app updates** are built and tested up to the install step (a real check, download and signature verification against a local manifest); the signing key is in place and releases build signed update packages, but the install itself has not yet run on any system. See [docs/RELEASING.md](docs/RELEASING.md) and [docs/BUILD.md](docs/BUILD.md).

## Build and test

Rust 1.100+, Node 26+ and pnpm 12+. Linux also needs the Tauri system packages (see [docs/BUILD.md](docs/BUILD.md)).

```bash
cargo test --workspace                       # daemon workspace
cargo clippy --workspace --all-targets -- -D warnings
deploy/build-bundle.sh                       # static x86_64 daemon bundle into dist/
cd app && pnpm install && pnpm run check && pnpm test      # frontend
cd app/src-tauri && cargo test --lib         # app backend
cd app && pnpm tauri build                   # installers for this system
pnpm demo                                    # the interface on a fictional fleet
node demo/screenshots.mjs                    # retake docs/img (needs Chrome and `pnpm demo` running)
```

Before every commit run `scripts/check-private.sh`. It scans for private values (put your own terms, one per line, in the git-ignored `config/private-terms.txt`), keys, tokens and home paths, and CI runs its generic half.

## Repository layout

| Path | What |
|---|---|
| [`crates/`](crates/) | the daemon workspace: `overseer-proto` (typed operations), `overseer-engine` (plan, verdict, update run), `overseer-schedule`, `overseer-exec`, `overseerd`, `overseer` |
| [`app/`](app/README.md) | the desktop app (Tauri 2 + Svelte 5); [`app/demo/`](app/demo/) is the demo backend and screenshot script |
| [`deploy/`](deploy/README.md) | systemd units, `install.sh`, `uninstall.sh` and the bundle builder |
| [`docs/`](docs/) | [DESIGN](docs/DESIGN.md), [REQUIREMENTS](docs/REQUIREMENTS.md) (line-by-line status), [BUILD](docs/BUILD.md), [RELEASING](docs/RELEASING.md), [POLICY](docs/POLICY.md), [SERVICES_MANAGER](docs/SERVICES_MANAGER.md), [SCHEDULES](docs/SCHEDULES.md), [NET_TESTS](docs/NET_TESTS.md) |
| `config/*.example` | fleet policy and schedule templates (your real `fleet.policy` is git-ignored) |
| `legacy/` | the author's earlier Bash `update-clean`, kept for manual runs; not part of the tool |
| [CHANGELOG.md](CHANGELOG.md) | what changed in each release (the notes shown in the app's update dialog) |
| [AGENTS.md](AGENTS.md) | instructions for AI coding agents working on this repository |

## Not built yet

Saving and firing schedules, rings and staged waves, signed device commands, phone notifications, apps for Android and iOS, and code-signed installers (in-app update packages are signed separately, once a key exists). [docs/REQUIREMENTS.md](docs/REQUIREMENTS.md) tracks each ask.

## License

[PolyForm Noncommercial License 1.0.0](LICENSE) © Roy Dawson IV. You may use, change and share it for **noncommercial** purposes (personal use, hobby, research, education, charities and similar). **Companies may not use it commercially without a separate commercial license**; to get one, get in touch through [imyourboyroy.com](https://imyourboyroy.com) or [GitHub](https://github.com/imyourboyroy). This is source-available, not an OSI-approved open-source license.
