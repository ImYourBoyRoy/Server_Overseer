# ./docs/REQUIREMENTS.md
# Requirements checklist (the owner's explicit asks)

Every explicit ask from the owner, in their own terms, with where the design covers it and what exists
today. This file is the build checklist: a feature slice is not scoped until it is mapped here, and the
owner sees what is in and out before it is built. Status as of 2026-12-01.

Status key: **done** works and was verified; **partial** exists but is incomplete; **none** not started.
S1 (the daemon) is built and tested and is installed on **one** host so far (an older build than the current bundle);
items marked *built, not installed* have passed their tests against a fake engine and still need a real-host run
to count as verified. **Nothing destructive (bulk update, restart, shutdown) has been run on a real fleet.**

## What exists today

- `reference/update-clean-py/`: the Python tool and the update engine the daemon drives (CLI, works; frozen).
- `crates/` and `deploy/`: the daemon (`overseer-proto`, `overseer-exec`, `overseerd`) and the `overseer` CLI, with a
  static musl bundle and installer. 98 workspace tests, against a fake engine and a recording stand-in for `ssh`.
- `app/`: the Linux desktop app: Fleet overview, Accounts, per-host Overview, Updates, Services, Network, Running,
  Rules, Connection and Activity; device manager; bulk actions with a parallel runner, circuit breaker, wait-for-restart tracking, run history and per-server exclusion. 85 backend and 76 frontend tests; 115 daemon-workspace tests; one platform.
- `spike/`: build proof for Linux, Android, Windows CLI, macOS CLI (not product features).
- **Not built:** the Rust update engine, signed device commands and pairing, the MCP server and approval modes,
  named waves and rings, update windows and schedules, phone notifications, other
  platforms' apps, and any run of the bulk or power actions on real hosts.

## A. Managing servers (the core ask)

| # | Ask | Design | Status |
|---|---|---|---|
| A1 | Manage all servers from a single point | DESIGN 1, 3, 6 | **partial**: every server and this device in one window with updates, services, ports, containers and VMs; actions on hosts that have the daemon; servers can be added in the app |
| A2 | Run **individual updates** and **manual updates** (pick what to apply) | DESIGN 4 (`Apply{packages}`) | **built, not installed**: select packages or run everything from the app and CLI; limited to the plan, removes nothing |
| A3 | Restart services / reboot machine, tracked, with the verdict | DESIGN 4, 8 | **built, not installed**: restart chosen or all restartable services; reboot needs the current verdict id, no blockers and the host name typed |
| A4 | Thorough staged runs with **emergency stops** when things fail | DESIGN 8 | **partial, built not installed**: Hold and Interrupt (SIGINT then SIGTERM, never SIGKILL), one job at a time, activity log and audit log. "Stop after this stage", rings and the circuit breaker wait for the Rust engine and S4 |
| A5 | Interact when a prompt blocks, only if the user or agent wants to | DESIGN 9 | **none**, deliberately deferred: jobs run with no stdin today, so a prompt fails the step instead of blocking. Holding needs the executor to run steps under a pseudo-terminal, which changes how the engine behaves and has to be rehearsed on a real host first |
| A6 | Graceful VM shutdown before a restart (`vm-shutdown`, never forced) | DESIGN 8 | **partial, templates not installed**: the Rules tab checks that the `stop-guests` and `guard-guests-off` hooks are installed and adds both tasks in order; templates in `deploy/hooks/`, order in `docs/HOST_SHUTDOWN.md`. The in-guest shutdown itself runs from the hook on the host, never from the app. Not yet rehearsed on a guest |
| A7 | Configs associated with the machine, stored on every device; policy editor with diff | DESIGN 7 | **partial**: the Rules tab edits the host's policy (busy rules and before/after tasks) and shows a plain-language list of what will change before you save. Configs stored on every device are not built |

## What the window shows today, for every host (no daemon needed)

The full list of updates waiting (package, now, available, repository), every service with its state and boot
setting and a filter, listening ports with connection links, Docker containers, libvirt virtual machines,
system facts, and a connection test per address. Verified against the four real hosts.

## B. Adding and connecting servers

| # | Ask | Design | Status |
|---|---|---|---|
| B1 | **Device manager**: add a new server, give the SSH connection, install the daemon, start managing | DESIGN 11 | **built, not yet run on a real new server**: four-step wizard (details, verify fingerprint, connection check, install) and an Install button on any host without the daemon; the install path is tested end to end against a recording stand-in for ssh |
| B2 | Up to **8 addresses** per server (IPv4, IPv6, Tailscale, MagicDNS, others); connection **tests visible** | DESIGN 6 | **built**: on every host (inventory or added here) addresses the server reports for itself are offered with an Add button, and a failed login can try the user's other keys; the Connection panel edits the SSH user, key, **port**, and up to 8 addresses (label, enabled, order); a Test button checks each address for reachability, host-key state and the SSH login; a new address's host key is verified and trusted from the panel. Settings for an inventory host are saved in the app as overrides and never touch Server_Manager's inventory; Reset removes them |
| B5 | Control **what the app does to each host without the daemon**: turn status checks off or schedule them, and see exactly what runs | owner, 2026-11-29 | **built**: per-host switch for the read-only SSH status checks, a refresh interval (only when asked, 1 to 60 minutes), and the exact status script shown on request. Hosts with checks off are contacted only when their own Refresh is pressed |
| B6 | **Accounts**: save user names and sudo passwords privately, use one for all servers or one per server, update existing ones, assign them to SSH sign-in and/or sudo | owner, 2026-11-30 | **built (SSH sign-in stays key-based)**: Accounts page; passwords only in the system keyring (real Secret Service round trip tested); an account sets the SSH *user name* and/or supplies the sudo password; a sudo account for a different user than the sign-in user is refused; "Check sudo" tests a saved password without changing anything; one account can be applied to every server. **Not built:** SSH *password* sign-in (keys only), macOS/Windows keyring runs (code is portable, untested there) |
| B3 | **Any** phone/computer/tablet can manage and add devices; pairing from an enrolled device, recovery key | DESIGN 5 | **none** |
| B4 | Confirm and pin the SSH host-key fingerprint when adding; uninstall button | DESIGN 11 | **built**: fingerprint shown and confirmed before it is recorded, a changed key is never overwritten (checked against a real trusted host); Uninstall on every host with the daemon |

## C. Fleet management (the "SCCM replacement" ask)

| # | Ask | Design | Status |
|---|---|---|---|
| C6 | A **fleet overview dashboard**: basic health of each server, daemon version, uptime and more | owner, 2026-11-30 | **built**: Fleet page (the default view): totals (reachable, updates, restarts, daemons current/old/missing, busy, saved sudo passwords) and one row per server with health, daemon version and whether a newer one is available, uptime, load against cores, disk, memory, what it needs, and its sudo account |
| C7 | **Bulk actions**: update all, update the daemon on all, restart all, shut down all; each server follows its own before/after-reboot tasks held on the server | owner, 2026-11-30 | **built, fakes only**: select servers and **install or update the daemon** (installs it where missing; one at a time, saved sudo password; never installs the 3.x engine, which stays paused by the owner), **install updates** (all at once, one daemon job per server) and **restart** (typed confirmation; each server's own policy and tasks run; busy servers whose rules block it refuse). **Shut down** powers hosts off through a new typed `Shutdown` operation: the host name must match the machine's own, before-restart tasks run first, and it refuses while the package manager works or VMs would be cut off (never forced); no after-restart tasks are armed. Typed confirmation; the app cannot turn a host back on. Live per-server results. No real bulk run or real power-off has been tried |
| C1 | Choose the **wave coordinator** from any configured device in the app | DESIGN 6 | **none** |
| C2 | Updates in **parallel** (rings, max parallel) | DESIGN 6 | **partial, built not run on real hosts**: a bounded pool (1 to 8 servers at a time, chosen per kind of run and remembered); each server's job is followed to the end. Rings and waves are not built |
| C3 | **Disable** machines from updates without removing them | DESIGN 6 | **built**: "Leave out" on a server in the fleet list keeps it listed and monitored but out of bulk updates, restarts and shutdowns (saved in `bulk.json`) |
| C4 | Maintenance windows; groups; compliance view; reports | DESIGN 6 | **partial**: a basic status summary only |
| C5 | Staged waves with circuit breaker | DESIGN 8 | **partial**: a canary stage (run on 1 to 3 servers first, carry on only if all succeed), a circuit breaker, Stop, and "retry what did not finish" from any run. Named waves and rings are not built |

## D. Services, ports and code

| # | Ask | Design | Status |
|---|---|---|---|
| D1 | Manage services such as `unattended-upgrades` (and replace it with the tool's schedule) | DESIGN 10 | **partial, built not installed**: start, stop, restart, enable and disable any service or timer through the daemon, with a protected list (SSH, networking, the fan controller, Overseer itself) and warnings (Docker, file shares); Ubuntu's automatic updates are called out with their state. The tool's own replacement schedule is not built |
| D2 | Show **what ports services serve** with **connection address links** | DESIGN 10 | **built** (all hosts, read-only): listening ports with the process where visible, links built from each server's addresses, copy and open; "Find the web pages" checks which ports really answer as http/https (the scheme is a labelled guess until then) |
| D3 | **Read code and config** in the application, and let the agent do the same (read-only, allow-listed) | DESIGN 10 | **partial**: any service or timer can be opened from the Services tab to read what it is, what it runs, its documentation, connected units and the full unit file with drop-ins (over the daemon, or over plain read-only SSH when there is no daemon). **Editing** is a typed override, not free text: allow-listed settings only (timer schedule, restart policy, timeouts, memory/CPU limits), written to one drop-in file the tool owns, reloaded and verified, rolled back on failure, removable. No `ExecStart` or environment. Not yet: files outside units (for example `/etc/apt/apt.conf.d/50unattended-upgrades`), and agent/MCP access to the same reads |
| D4 | **Know what is busy** (CI jobs, builds, VMs) and keep **rules for updates and restarts** that the **daemon follows**, plus **custom before-reboot and after-reboot tasks** added by the owner and by the model | DESIGN 10 | **built, not installed on a host yet**: the daemon keeps one policy per host (`/var/lib/overseer/policy.json`, revisioned so editors never overwrite each other) and enforces it: busy rules (watched programs, CPU threshold, VMs, logins) that **block or warn** a reboot or service restart; ordered **before-reboot** tasks (wait until idle, shut VMs down gracefully and never force, stop containers, run a named hook) that stop the reboot if one fails unless set to carry on; **after-reboot** tasks armed before the reboot and run once when the boot id changes (start VMs and containers, run a hook). Tasks are a closed typed set, never command text; a hook is a root-owned script a person installs. Edited in the window's **Rules** tab (live preview of what happens on a reboot, author and time on every task, conflict handling) and by the model through `overseer policy show/set` and `overseer task add/remove/enable/disable` (reference: `docs/POLICY.md`). Without the daemon the window still reads the last check and keeps its own busy rules. **Not yet:** guest-native VM shutdown from the daemon (it uses an ACPI request; Server_Manager's `vm-shutdown` stays the preferred way, see docs/POLICY.md), an MCP tool for the model (the CLI is the route today), update windows or schedules, and a real reboot of a real host has not been run |

## E. Agents and approvals

| # | Ask | Design | Status |
|---|---|---|---|
| E1 | **MCP** so AI agents act for the user without the sudo password | DESIGN 3, 5 | **built, not yet tried with a real agent or host**: `overseer mcp` (stdio) with read tools and `request_*` tools; reaches hosts over SSH with the app's keys; no tool takes a command string, approves, edits a policy or mode, or holds or interrupts; every result is labelled untrusted data. Runs on the user's computer (no listener, no new account on any server) |
| E2 | Per-host **approval mode** for agent apply and restart: `ask` or `auto` | DESIGN 5 | **built**: per host and per class (updates; restarts, reboots, shutdowns, services), default `ask`; requests wait in the app's AI agents panel (or `overseer approvals`) and only a person can approve, and the approver runs it; 30 minute expiry; a desktop notification when one arrives. Enforced by the gateway on the user's computer: it stops an agent that only has the MCP tools, not one with a shell as the same user. `auto` has no maintenance window yet |
| E3 | Approval **notifications** to the phone (push); deferred until the project can build | DESIGN 11 | deferred by owner |

## F. Platforms and tooling

| # | Ask | Design | Status |
|---|---|---|---|
| F1 | Apps for **Windows, macOS, Linux, Android, iOS** (no web service) | DESIGN 11 | **partial**: Linux read-only window; Android APK builds (test app only); Windows/macOS/iOS GUI untested |
| F2 | On-demand **CLI in Rust**, exactly as the current CLI | DESIGN 12 (P0 to P1) | **partial**: `overseer` status, plan, verdict, apply, restart, reboot, jobs, log, hold, resume, interrupt, bridge. It drives the Python engine; the engine itself is not yet ported |
| F3 | **Daemon** on every server (unprivileged agent plus small root executor) | DESIGN 3, 4 | **built, installed on one host (older build)**: `overseer-exec` (root), `overseerd` (sandboxed, unix socket), static musl bundle with installer; 98 workspace tests; an app Fleet page flags an old or missing daemon and updates it |
| F4 | **Latest stable everything**; cross-compile everything that can be | BUILD | **done** for what builds here |
| F5 | Bundle id `com.imyourboyroy.<name>`; app name decided later | DESIGN 14 | pattern chosen |
| F6 | A license that blocks commercial use and reuse without permission | pending | **open, blocks publishing**: PolyForm Strict proposed, awaiting the owner's yes and a contact line. Until then the repository has no top-level LICENSE, which means all rights reserved |

## G. Safety rules the owner set (must hold in every slice)

- The sudo password is never sent to the daemon, the MCP server or any API. By default it appears once, in
  memory, during the device manager's SSH install. **Owner decision, 2026-11-30:** the owner may choose to
  *save* an account's password so fleet-wide actions need no typing. It is then kept **only in the operating
  system's keyring** (never in a file, log, argv or environment variable, and never returned to the window),
  goes only to `sudo` on the server over SSH, and is zeroised after use. Saving is opt-in per account.
- No host change without explicit authorisation for that host; the fan controller, iDRAC, UFW and
  networking are out of scope; no `virsh destroy`, no VM kill, no SIGKILL of `apt`/`dpkg`/`snap`.
- One human level (every enrolled device is an admin); agents get tiers and per-host approval modes.

## H. Engineering hygiene (added 2026-12-01 from a gap review)

| # | Item | Status |
|---|---|---|
| H1 | Automatic checks on every push: Rust tests, format and lint, frontend check and tests, Python tests, and the generic privacy scan | **built**: `.github/workflows/ci.yml` (not yet run on GitHub: there is no remote) |
| H2 | A scan that keeps the owner's names, hosts and addresses out of tracked files | **built**: `scripts/check-private.sh` reads the owner's git-ignored terms and the app's saved hosts and accounts; CI runs its generic half |
| H3 | Run the bulk and power flows on a disposable guest before any real fleet | **none**: needs the owner's authorisation on the build host. The runner and its waiting logic are tested against scripted fakes and driven end to end against a mock host in a browser only |
| H4 | Signed daemon bundles and a daemon that updates itself, so a saved sudo password becomes optional | **partial**: `deploy/build-bundle.sh` signs `SHA256SUMS` (OpenSSH signature, namespace `overseer-bundle`) with a release key kept in the owner's config folder; the app checks the bundle's files against it and, once the matching public key is pinned (`release_signers`), refuses any bundle that is unsigned or does not verify. Hosts check checksums only (a key sent with the bundle would prove nothing). A self-updating daemon is not built |
| H5 | A circuit breaker and a "wait until the host is back" check in bulk restart and shut down | **built**: a restart is done only when the host answers again with a new boot time and its after-restart tasks have finished (timeout 15 min, adjustable); a shutdown only when it stops answering |
| H6 | Central run history, failure notifications, backup or export of the app's settings | **partial**: every bulk run is recorded as it progresses (newest 200, `history.json`; a run left open by a closed app shows as interrupted) under Past runs; a desktop notification (a switch under Past runs) when a run ends unless you are looking at the window and it went well; "Back up app settings" copies the settings files (not passwords). Notifications are not yet seen on a real desktop; phone push and a central history across devices are not built |
| H7 | Cargo and pnpm dependency audit (`cargo audit`, `cargo deny`) and a dependency-update routine | **built, CI not yet run**: `deny.toml` (advisories, licenses, sources) checked locally on both trees, plus `pnpm audit --prod` in the `dependencies` CI job. Four unmaintained notices are known and not fixable |
| H8 | Stop a host's guests cleanly (native, in-guest) before a restart, with a guard that refuses while any guest runs | **templates written, not installed**: `deploy/hooks/` and `docs/HOST_SHUTDOWN.md`; needs the owner to install them on the host and rehearse on a disposable guest |

## How to read the gap

Actions need the daemon, because the design forbids typing a sudo password into the app for routine work. S1 to S3
and the fleet pages (C6, C7) have since been built, so the display is no longer the only thing that exists. What is
missing is trust in the risky half: it has run only against fakes, there are no rings or circuit breaker, and the
agent, signing and multi-device parts (S4 to S7) are not started.

## Build order (S1 to S3 and the fleet pages are built; S4 onwards not started)

Each slice ends with the owner running it, and each one **acts**, not only displays.

| Slice | Delivers | Covers |
|---|---|---|
| S1 Daemon + first actions | Rust `overseer-exec` (root, typed operations) and `overseerd`, on the canary host first; the app gets Plan, Apply (all or chosen packages), restart services, reboot, with confirmation, a live activity log, and Hold / Stop-after-stage / Interrupt | A2, A3, A4, F2, F3 (first part) |
| S2 Device manager | Add and edit a server (up to 8 addresses with tests including an SSH login test), confirm and pin the host-key fingerprint, install the daemon over SSH (sudo password once, in memory), uninstall | B1, B2, B4 |
| S3 Services, ports, code | Service list and control, listening ports with connection links per address, read-only code and config viewer, the `unattended-upgrades` replacement | D1, D2, D3 |
| S4 Fleet | Groups and rings, parallel runs, per-host exclusions, maintenance windows, coordinator picker, circuit breaker, compliance view, per-host config and policy editor | A7, C1 to C5 |
| S5 Agents and devices | Per-host ask/auto approval modes, approvals queue, MCP server, device pairing, recovery key | E1, E2, B3 |
| S6 Other platforms | Same UI as Android, Windows, macOS and iOS apps | F1 |
| S7 Prompts and VMs | Held prompts view, graceful VM shutdown hook for the the build host | A5, A6 |

An alternative is to build the **full set of screens first** (device manager, services and ports, fleet
settings, approvals) with real data where it can be read safely, wiring each button to the daemon as S1
to S5 land. That shows the whole product sooner but several controls would be inert until their slice ships.
