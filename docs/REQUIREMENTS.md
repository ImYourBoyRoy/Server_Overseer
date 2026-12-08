# ./docs/REQUIREMENTS.md
# Requirements checklist (the owner's explicit asks)

Every explicit ask from the owner, in their own terms, with where the design covers it and what exists
today. This file is the build checklist: a feature slice is not scoped until it is mapped here, and the
owner sees what is in and out before it is built. Status as of 2026-12-01; **every row was re-checked against the code, tests and
manifests on 2026-12-06** (corrections from that pass are in the rows). Statements of the form "verified/read on a real host" come
from earlier sessions' records and were **not** re-run in that pass (there is no real host in this environment).

Status key: **done** works and was verified; **partial** exists but is incomplete; **none** not started.
S1 (the daemon) is built and tested and is installed on **one** host so far (an older build than the current bundle);
items marked *built, not installed* have passed their tests against a fake engine and still need a real-host run
to count as verified. **Nothing destructive (bulk update, restart, shutdown) has been run on a real fleet.**

## What exists today

- `crates/overseer-engine/tests/golden/` and `legacy/update-clean-bash/`: the frozen golden vectors from the removed Python reference (the specification), and the owner's Bash `update-clean` 2.5.0 kept for manual runs. The Python tool itself was removed 2026-12-06.
- `crates/overseer-engine/`: the Rust engine: plan, restart verdict and (E2) the update run, used by the daemon; see `docs/ENGINE_PORT.md`.
- `crates/` and `deploy/`: the daemon (`overseer-proto`, `overseer-exec`, `overseerd`) and the `overseer` CLI, with a
  static musl bundle and installer (account choice, sole-use uninstall; `deploy/tests/installer.sh`). Workspace tests, against a fake engine and a recording stand-in for `ssh`.
- `app/`: the Linux desktop app: Fleet overview, Accounts, per-host Overview, Updates, Services, Network, Running,
  Rules, Schedules (preview only), Connection and Activity; device manager; bulk actions with a parallel runner, circuit breaker, wait-for-restart tracking, run history and per-server exclusion. One platform. Counted 2026-12-06: 191 frontend tests (run: all pass) and 99 backend test functions in `app/src-tauri/src` (8 of them `#[ignore]`, they need a real keyring or host; not re-run in that pass).
- `spike/`: build proof for Linux, Android, Windows CLI, macOS CLI (not product features).
- **Not built:** signed device commands and pairing, named waves and rings, saving or firing a schedule (only the preview exists, K5), phone notifications, other
  platforms' apps, and any run of the bulk or power actions on real hosts. (The engine's plan, verdict, update run, restart and reboot (E1 to E4), the MCP server and the approval modes are built, against fakes.)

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
system facts, and a connection test per address. Read against the four real hosts in an earlier session (not re-run 2026-12-06).

## B. Adding and connecting servers

| # | Ask | Design | Status |
|---|---|---|---|
| B1 | **Device manager**: add a new server, give the SSH connection, install the daemon, start managing | DESIGN 11 | **built, not yet run on a real new server**: five-step wizard (find, details, verify fingerprint, connection check, install) and an Install button on any host without the daemon; the install path is tested end to end against a recording stand-in for ssh |
| B2 | Up to **8 addresses** per server (IPv4, IPv6, Tailscale, MagicDNS, others); connection **tests visible** | DESIGN 6 | **built**: on every host (inventory or added here) addresses the server reports for itself are offered with an Add button, and a failed login can try the user's other keys; the Connection panel edits the SSH user, key, **port**, and up to 8 addresses (label, enabled, order); a Test button checks each address for reachability, host-key state and the SSH login; a new address's host key is verified and trusted from the panel. Settings for an inventory host are saved in the app as overrides and never touch Server_Manager's inventory; Reset removes them |
| B5 | Control **what the app does to each host without the daemon**: turn status checks off or schedule them, and see exactly what runs | owner, 2026-11-29 | **built**: per-host switch for the read-only SSH status checks, a refresh interval (only when asked, 1 to 60 minutes), and the exact status script shown on request. Hosts with checks off are contacted only when their own Refresh is pressed |
| B6 | **Accounts**: save user names and sudo passwords privately, use one for all servers or one per server, update existing ones, assign them to SSH sign-in and/or sudo | owner, 2026-11-30 | **built (SSH sign-in stays key-based)**: Accounts page; passwords only in the system keyring (real Secret Service round trip tested); an account sets the SSH *user name* and/or supplies the sudo password; a sudo account for a different user than the sign-in user is refused; "Check sudo" tests a saved password without changing anything; one account can be applied to every server. **Not built:** SSH *password* sign-in (keys only), macOS/Windows keyring runs (code is portable, untested there) |
| B3 | **Any** phone/computer/tablet can manage and add devices; pairing from an enrolled device, recovery key | DESIGN 5 | **none** |
| B4 | Confirm and pin the SSH host-key fingerprint when adding; uninstall button | DESIGN 11 | **built**: fingerprint shown and confirmed before it is recorded, a changed key is never overwritten (checked against a real trusted host); Uninstall on every host with the daemon |

## C. Fleet management (the "SCCM replacement" ask)

| # | Ask | Design | Status |
|---|---|---|---|
| C6 | A **fleet overview dashboard**: basic health of each server, daemon version, uptime and more | owner, 2026-11-30 | **built**: Fleet page (the default view): totals (reachable, updates, restarts, daemons current/old/missing, busy, saved sudo passwords) and one row per server with health, daemon version and whether a newer one is available, uptime, load against cores, disk, memory, what it needs, and its sudo account |
| C7 | **Bulk actions**: update all, update the daemon on all, restart all, shut down all; each server follows its own before/after-reboot tasks held on the server | owner, 2026-11-30 | **built, fakes only**: select servers and **install or update the daemon** (installs it where missing; 2 servers at a time by default, saved sudo password; never installs the 3.x engine, which stays paused by the owner), **install updates** (4 servers at a time by default, one daemon job per server) and **restart** (typed confirmation; each server's own policy and tasks run; busy servers whose rules block it refuse). **Shut down** powers hosts off through a new typed `Shutdown` operation: the host name must match the machine's own, before-restart tasks run first, and it refuses while the package manager works or VMs would be cut off (never forced); no after-restart tasks are armed. Typed confirmation; the app cannot turn a host back on. Live per-server results. No real bulk run or real power-off has been tried |
| C1 | Choose the **wave coordinator** from any configured device in the app | DESIGN 6 | **none** |
| C2 | Updates in **parallel** (rings, max parallel) | DESIGN 6 | **partial, built not run on real hosts**: a bounded pool (1 to 8 servers at a time, chosen per kind of run and remembered); each server's job is followed to the end. Rings and waves are not built |
| C3 | **Disable** machines from updates without removing them | DESIGN 6 | **built**: "Leave out" on a server in the fleet list keeps it listed and monitored but out of bulk updates, restarts and shutdowns (saved in `bulk.json`) |
| C4 | Maintenance windows; groups; compliance view; reports | DESIGN 6 | **partial**: a basic status summary only |
| C5 | Staged waves with circuit breaker | DESIGN 8 | **partial**: a canary stage (run on 1 to 3 servers first, carry on only if all succeed), a circuit breaker, Stop, and "retry what did not finish" from any run. Named waves and rings are not built |

## D. Services, ports and code

| # | Ask | Design | Status |
|---|---|---|---|
| D1 | Manage services such as `unattended-upgrades` (and replace it with the tool's schedule) | DESIGN 10 | **partial, built not installed**: start, stop, restart, enable and disable any service or timer through the daemon, with a protected list (SSH, networking, the fan controller, Overseer itself) and warnings (Docker, file shares); Ubuntu's automatic updates are called out with their state. The tool's own replacement schedule is not built (only a preview of one, K5) |
| D2 | Show **what ports services serve** with **connection address links** | DESIGN 10 | **built** (all hosts, read-only): listening ports with the process where visible, links built from each server's addresses, copy and open; "Find the web pages" checks which ports really answer as http/https (the scheme is a labelled guess until then) |
| D3 | **Read code and config** in the application, and let the agent do the same (read-only, allow-listed) | DESIGN 10 | **partial**: any service or timer can be opened from the Services tab to read what it is, what it runs, its documentation, connected units and the full unit file with drop-ins (over the daemon, or over plain read-only SSH when there is no daemon). **Editing** is a typed override, not free text: allow-listed settings only (timer schedule, restart policy, timeouts, memory/CPU limits), written to one drop-in file the tool owns, reloaded and verified, rolled back on failure, removable. No `ExecStart` or environment. The MCP tool `read_unit` gives an agent the same unit read (read-only, no approval). Not yet: files outside units (for example `/etc/apt/apt.conf.d/50unattended-upgrades`) |
| D4 | **Know what is busy** (CI jobs, builds, VMs) and keep **rules for updates and restarts** that the **daemon follows**, plus **custom before-reboot and after-reboot tasks** added by the owner and by the model | DESIGN 10 | **built, not installed on a host yet**: the daemon keeps one policy per host (`/var/lib/overseer/policy.json`, revisioned so editors never overwrite each other) and enforces it: busy rules (watched programs, CPU threshold, VMs, logins) that **block or warn** a reboot or service restart; ordered **before-reboot** tasks (wait until idle, shut VMs down gracefully and never force, stop containers, run a named hook) that stop the reboot if one fails unless set to carry on; **after-reboot** tasks armed before the reboot and run once when the boot id changes (start VMs and containers, run a hook). Tasks are a closed typed set, never command text; a hook is a root-owned script a person installs. Edited in the window's **Rules** tab (live preview of what happens on a reboot, author and time on every task, conflict handling) and by the model through `overseer policy show/set` and `overseer task add/remove/enable/disable` (reference: `docs/POLICY.md`). Without the daemon the window still reads the last check and keeps its own busy rules. **Not yet:** guest-native VM shutdown from the daemon (it uses an ACPI request; Server_Manager's `vm-shutdown` stays the preferred way, see docs/POLICY.md), an MCP tool that edits the policy (the MCP tools `get_policy` and `busy_state` only read it; editing is the CLI today), update windows or saved schedules, and a real reboot of a real host has not been run |

## E. Agents and approvals

| # | Ask | Design | Status |
|---|---|---|---|
| E1 | **MCP** so AI agents act for the user without the sudo password | DESIGN 3, 5 | **built, not yet tried with a real agent or host**: `overseer mcp` (stdio) with read tools and `request_*` tools; reaches hosts over SSH with the app's keys; no tool takes a command string, approves, edits a policy or mode, or holds or interrupts; every result is labelled untrusted data. Runs on the user's computer (no listener, no new account on any server) |
| E2 | Per-host **approval mode** for agent apply and restart: `ask` or `auto` | DESIGN 5 | **built**: per host and per class (updates; restarts, reboots, shutdowns, services), default `ask`; requests wait in the app's AI agents panel (or `overseer approvals`) and only a person can approve, and the approver runs it; 30 minute expiry; a desktop notification when one arrives. Enforced by the gateway on the user's computer: it stops an agent that only has the MCP tools, not one with a shell as the same user. `auto` has no maintenance window yet |
| E3 | Approval **notifications** to the phone (push); deferred until the project can build | DESIGN 11 | deferred by owner |

## F. Platforms and tooling

| # | Ask | Design | Status |
|---|---|---|---|
| F1 | Apps for **Windows, macOS, Linux, Android, iOS** (no web service) | DESIGN 11 | **partial**: the Linux desktop app (it acts through the daemon; the status probe is read-only); an Android APK build was recorded earlier for a test app only (`spike/`, not re-run 2026-12-06); Windows/macOS/iOS GUI untested |
| F2 | On-demand **CLI in Rust**, exactly as the current CLI | DESIGN 12 (P0 to P1) | **built (E1 to E4), against fakes, and run once on a lab host (2026-12-08: interrupted apply, full apply, service restart, reboot; one host, private record in `docs/rollouts/`)**: `overseer` status, plan, verdict, apply, restart, shutdown, reboot, jobs, log, hold, resume, interrupt, service, busy, policy, settings, task, account, access, schedule preview, approvals, mcp, bridge; `--json` on every command (2026-12-06: also on hold, resume and interrupt, and `access show --json` prints the same account document as `access set`). Owner's decision (2026-12-01): the daemon does everything itself in Rust, so the script is not part of the utility; staged in `docs/ENGINE_PORT.md`. The plan and verdict are computed by `crates/overseer-engine`, with 63 plan/verdict and 75 update-run frozen golden vectors from the removed Python reference passing (counted in `crates/overseer-engine/tests/golden/`); an earlier session recorded identical documents on one real host and the laptop (read-only, not as root; not re-run). `Apply` runs the staged update in the daemon's own process (lock and logs shared with the on-host file names, never reboots or restarts by itself); restart and reboot are native (K2) and nothing starts or looks for the host's `update-clean` (K3). Only one lab host has run the update, restart and reboot (once, 2026-12-08); no disposable guest has |
| F3 | **Daemon** on every server (unprivileged agent plus small root executor) | DESIGN 3, 4 | **built, installed on one host (older build)**: `overseer-exec` (root), `overseerd` (sandboxed, unix socket), static musl bundle with installer; 418 workspace tests (`cargo test --workspace`, counted 2026-12-06); an app Fleet page flags an old or missing daemon and updates it. "Installed on one host" is from an earlier record |
| F4 | **Latest stable everything**; cross-compile everything that can be | BUILD | **partial, not re-verified in full**: `cargo deny` passes on the workspace; on `app/src-tauri` it fails on a yanked `pin-project-lite 0.2.18` (2026-12-06, see H7); versions of everything else were not re-researched in that pass |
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
| H1 | Automatic checks on every push: Rust tests, format and lint, frontend check, tests and build, the Tauri crate's format, lint and tests, the dependency audit (H7) and the generic privacy scan (the Python tests job was removed with the Python tool, M2) | **built**: `.github/workflows/ci.yml` (not yet run on GitHub: there is no remote) |
| H2 | A scan that keeps the owner's names, hosts and addresses out of tracked files | **built**: `scripts/check-private.sh` reads the owner's git-ignored terms and the app's saved hosts and accounts; CI runs its generic half |
| H3 | Run the bulk and power flows on a disposable guest before any real fleet | **none**: needs the owner's authorisation on the build host. The runner and its waiting logic are tested against scripted fakes and driven end to end against a mock host in a browser only |
| H4 | Signed daemon bundles and a daemon that updates itself, so a saved sudo password becomes optional | **partial**: `deploy/build-bundle.sh` signs `SHA256SUMS` (OpenSSH signature, namespace `overseer-bundle`) with a release key kept in the owner's config folder; the app checks the bundle's files against it and, once the matching public key is pinned (`release_signers`), refuses any bundle that is unsigned or does not verify. Hosts check checksums only (a key sent with the bundle would prove nothing). A self-updating daemon is not built |
| H5 | A circuit breaker and a "wait until the host is back" check in bulk restart and shut down | **built**: a restart is done only when the host answers again with a new boot time and its after-restart tasks have finished (timeout 15 min, adjustable); a shutdown only when it stops answering |
| H6 | Central run history, failure notifications, backup or export of the app's settings | **partial**: every bulk run is recorded as it progresses (newest 200, `history.json`; a run left open by a closed app shows as interrupted) under Past runs; a desktop notification (a switch under Past runs) when a run ends unless you are looking at the window and it went well; "Back up app settings" copies the settings files (not passwords). Notifications are not yet seen on a real desktop; phone push and a central history across devices are not built |
| H7 | Cargo and pnpm dependency audit (`cargo audit`, `cargo deny`) and a dependency-update routine | **built, CI not yet run; failing on the app tree today**: `deny.toml` (advisories, licenses, sources) passes on the daemon workspace, but on 2026-12-06 `cargo deny --manifest-path app/src-tauri/Cargo.toml check` fails advisories on a yanked `pin-project-lite 0.2.18` (fix: `cargo update -p pin-project-lite` in `app/src-tauri`, not done here). `unmaintained = "none"` in `deny.toml`, so the four unmaintained notices it lists (chrono, zbus_names, zvariant, zvariant_derive) are recorded, not re-checked. `pnpm audit --prod` runs in the `dependencies` CI job (not run in that pass) |
| H8 | Stop a host's guests cleanly (native, in-guest) before a restart, with a guard that refuses while any guest runs | **templates written, not installed**: `deploy/hooks/` and `docs/HOST_SHUTDOWN.md`; needs the owner to install them on the host and rehearse on a disposable guest |

## I. Fleet health: cooling, read only (added 2026-12-04, owner: "read only if available")

Scope the owner chose: a **read-only** view of the fan controller that already runs on the hosts, and guards that use it.
Out of scope, by rule: changing fan settings, the controller's service or configuration, iDRAC, and anything that calls
the controller's `POST` endpoints. The controller stays its own service.

| # | Item | Status |
|---|---|---|
| I1 | Show each host's temperatures, fan speeds, controller mode and age of its last reading, read from the controller's status API (`GET /api/status`, port 9105, on the host's own loopback, over the existing SSH probe) | **built, one real host read**: the probe script adds one read-only section (one GET, never a POST); the shared parser is `overseer-proto::thermal`; a Cooling panel on the host's Overview, a card badge, a fleet tile and entries in the needs-you list. Both fetch paths (`curl`, and `bash` when `curl` is missing) were run against a local stand-in server; the real status shape was read once from a lab server without fan control |
| I2 | Say honestly when a host's controller cannot set fans (`racadm_supported` false): telemetry only | **built**: "monitoring only" on the headline and the details; the wording never claims fans were put in a protective mode on such a host. One lab host is such a server (read 2026-12-04: no fan control, controller in safe mode because its hottest drive was at 50 C against the controller's safe threshold of 49 C by default) |
| I3 | Warn before a long upgrade or a reboot when the controller is down or its data is stale, or when the host is running warm | **built**: the warning shows on the host's Updates tab, in the confirmation dialogs and in the bulk plan; it never refuses. A host with no controller at all adds nothing. Staleness is judged by the host's own clock; the limit is 120 s (the controller samples every 10 s by default) |
| I4 | Refuse a reboot while a thermal alarm is active | **built**: the engine adds a verdict blocker when the controller's status file is fresh and in `critical` mode, so the daemon refuses `Reboot` with the temperatures in the message; the app also withdraws the Reboot buttons and the one-click restart from the needs-you list. A stale or missing status never blocks (a dead monitor must not stop every reboot); it warns (I3). The shutdown path is unchanged |
| I5 | The root executor reads the status without opening a network socket | **built**: it reads the same JSON from the controller's status file (`/run/dell-thermal-controller-fan-controller/status.json`), which the API serves verbatim; only the app's SSH probe uses the loopback API |
| I6 | Thermal history and a trend chart per host; notifications on an alarm | **none**: not asked yet; the probe already runs every check so a trend could reuse it |

## J. Accounts and the installer (added 2026-12-04, owner)

Owner's words: "we should NOT be creating users or groups on any machine"; then "I think we should have this as an OPTION
for selecting an existing account, using user account, or creating one with overseer as the default for creating an account.
this should show in the overseer however which account/group it is a part of. it isn't bad practice to use a service account,
but we need to ensure this is an option and not forced."

| # | Ask | Where | Status |
|---|---|---|---|
| J1 | The account the daemon runs as is the person's choice: an existing service account, the sign-in account, or a new dedicated account (default name `overseer`); never forced, never preselected | `deploy/install.sh` (`--run-as USER`, `--create-account [NAME]`, asks in a terminal, stops in a script), the Add-server dialog and the bulk install dialog | **built**: 82 shell checks against shimmed account tools (`deploy/tests/installer.sh`, 2026-12-06); the app's request does not parse without a choice. Not yet run on a real host |
| J2 | Nothing is created or changed unless "create" was chosen: no `usermod`, no group membership changes, an existing account is never touched, a name that already exists is refused rather than adopted | `install.sh` | **built** (the tests fail if `usermod`, `gpasswd` or `adduser` is ever called) |
| J3 | Who may call the daemon is separate from who it runs as (`--allow-user`, `--allow-group`); the sign-in account is always allowed | `overseerd --allow-user/--allow-group`, `install.sh`, the app | **built**: the socket accepts any local connection and answers only an allowed uid (kernel peer credentials) |
| J4 | The Overseer shows which account and group it runs as, whether the installer created it, and who may call it | `StatusInfo.account` from `/etc/overseer/install.json` plus the live system; `overseer status`; the host's Overview ("Runs as", "May call it") | **built** |
| J5 | Uninstall removes the account only if the person opts in ("remove [account] service account and [group] group"), only if the installer created it, and only if nothing else uses it (processes, files, other services, crontabs, sudoers, other users, group members) | `deploy/uninstall.sh --remove-account`, the uninstall dialog | **built**: an existing account is never removed; if something else uses it, it is kept with the reason and the exit status is 3. Not yet run on a real host |
| J6 | No Python and no `update-clean` in the installer or the bundle | `deploy/build-bundle.sh`, `install.sh`, units | **built**: no Python, no `update-clean` in the installer, the bundle, the executor or the app probe (E3, E4) |
| J7 | Move the one host that already has an account made by the old installer to the new model (switch accounts, optionally remove the old one) | the new installer and uninstaller | **not done**: needs the owner's go-ahead, a sudo password typed by the owner, and the switch to be rehearsed first |
| J8 | The user and group can be **changed afterwards**, not only chosen at install: who may call the daemon (users and groups) and which account it runs as, from the app, the CLI and MCP, easily and properly (owner, 2026-12-04) | typed `SetAccess` / `SetAccount`; `overseer access show/set/add/remove`, `overseer account show/switch`; MCP `get_account`, `request_set_access`, `request_switch_account`; app Account panel | **backend, CLI, MCP and installer built and tested** (fake tools; no real account touched). Access changes take effect on the next connection (the daemon re-reads the root-owned install record). A switch rewrites the units from templates kept on the host, schedules a delayed restart, and undoes itself if the daemon does not answer under the new account. The previous account is kept and never removed automatically. MCP changes always wait for a person (no auto mode). **App dialog built** (Overview, "Change…": `app/src/lib/AccountDialog.svelte`; not opened in the running app, only type-checked and unit-tested). Not run on a real host |
| J9 | Removing the account the daemon no longer uses (the previous one, when the installer created it) is an explicit, separate, sole-use-checked action | uninstall's sole-use checks reused | **not done**: the previous account is only shown; removal needs its own design and the owner's go-ahead |

## K. Everything useful in `update-clean`, native, and usable from the dashboard (added 2026-12-04, owner)

Owner's words: "we need to ensure every advantageous component of the update-clean is incorporated fully into the rust
application daemon and dynamically usable from the dashboard. we probably want to have a schedule builder as well that can
replicate between servers too."

| # | Ask | Where | Status |
|---|---|---|---|
| K1 | A feature-by-feature list of what `update-clean` does (plan, apply, cleanup, snap and firmware handling, restart verdict, restart and reboot, holds, policy, hooks, logs, locks, unattended mode) against what the daemon and dashboard do today | `docs/UPDATE_CLEAN_PARITY.md` | **done** (2026-12-04, from reading the source; no host or test run): 59 table rows of capabilities with Rust status, current control, gap, verdict (PORT / ALREADY DONE / DROP) and slice. Engine side is mostly ported (plan, update run, verdict, policy, health, lock, logs); the gaps are restart and reboot (E3), unexposed run options, and almost no dashboard reach into the fleet policy, last-run results and cleanup detail |
| K2 | Restart services and reboot native (no `update-clean` process) | E3 in `docs/ENGINE_PORT.md`; scope in `docs/UPDATE_CLEAN_PARITY.md` section 2 | **built (2026-12-04), against fakes; run once on a lab host (2026-12-08: four-unit restart and a reboot, both ok)**: `RestartServices` (explicit units or none) and `Reboot` run natively in the executor (`crates/overseer-exec/src/ops/restart.rs`): one `try-restart` per unit, `require-service` re-check, `graceful docker` around a docker restart, the run lock, an explicit second blocker check after the before-tasks, the fleet policy's `graceful`/`graceful-timeout` honoured (refused up front if it cannot be), `systemctl reboot` as the only reboot with no fallback, and a hung hook gets SIGINT then SIGTERM and is never killed. The `require_engine` gate is gone and no code path starts the host script for these. The six owner decisions are recorded in `docs/UPDATE_CLEAN_PARITY.md` ("E3 defaults taken": accepted by the owner 2026-12-06 and still changeable); still open: a restart preview document, and whether a reboot refused by the second check should start the guests the before-tasks stopped |
| K3 | Remove the `update-clean` script and the `--engine` option from the daemon | E4; scope in `docs/UPDATE_CLEAN_PARITY.md` section 2 | **built 2026-12-06** (fakes only): `--engine`, `Config.engine`, `StatusInfo.engine`, the status `--version` call, the app probe's update-tool calls and the old `next_steps` text are gone (deliberate difference recorded in `docs/ENGINE_PORT.md`). **Open decision:** the on-host names `/etc/update-clean/policy.conf`, `/run/update-clean.lock`, `/var/log/update-clean/` and the `update-clean-restart:` marker are kept for compatibility; rename only with a migration |
| K4 | Every native capability reachable and adjustable from the dashboard (cleanup options, snap/firmware, skips, holds, hooks), not only a button to run it | app; `docs/UPDATE_CLEAN_PARITY.md` section 3 | **partial**: plan, apply, verdict, restart, reboot, before/after tasks, busy rules and unit overrides, and run options (safe upgrade, cache mode, per-run stage skips: CLI, MCP and the Updates tab, D1 2026-12-06) are there. Missing, by value: full plan detail (read-only, data already present), last-run and last-restart results (new read op), check-for-updates (new op), fleet-policy viewer and editor for everything except the four rules K7 manages (`upgrade-mode`, `cache-clean`, `skip-stage`, `hold`, which have a card): protect, forbid, limit, snap-skip, require-service, firmware, needrestart, lock-wait, graceful, notes, log retention; new typed ops, firmware install (owner decision). Hooks stay person-installed files, named by typed tasks |
| K5 | A **schedule builder**: define when updates (and optionally a restart window) run, from the dashboard, enforced by the daemon, honouring busy rules, holds and the thermal guard | executor state plus typed operations; app editor | **design accepted by the owner (2026-12-06); the preview slice SCH-1 is built (2026-12-06, against fakes only), the store and the clock are not**: `docs/SCHEDULES.md` (clock and store in the root executor, typed calendar rules with DST and missed-run rules, guards unchanged, audit, agents read-only, phased slices SCH-1 to SCH-6) and `docs/SCH1_PLAN.md`. Built: the pure `overseer-schedule` crate (rules, time zones with DST gaps and folds via `jiff` 1.1.0, jitter range, window, blackouts, plain-language sentence, validation findings, bounded search), the read-only typed `ScheduleDryRun` (no approval class, in no MCP tool list; `StatusInfo.features` carries `schedule-preview/1`), `overseer schedule preview` (`--local` computes on the asking computer) and a preview-only **Schedules** tab in the app (a builder or a pasted document, next runs, findings; nothing is saved and nothing fires). Not built: saving a schedule, the tick loop, any step that runs (SCH-2 onward), a real-host run, the real Tauri window was not driven |
| K6 | A schedule can be **replicated between servers**: copy one server's schedule to others, or keep a fleet schedule in sync, as data pushed through the daemon's typed operations, never by editing files over SSH | same | **design accepted by the owner (2026-12-06), not built**: `docs/SCHEDULES.md` section 5 (templates in the controller's config folder, per-host overrides, drift, diff and host-side dry run, canary and breaker through the bulk runner, undo). Nothing built; depends on K5 |
| K7 | **Per-device saved update settings** that every run follows, unattended and scheduled ones included, and **application version locks** (hold an application at its installed version, release it again), set per device in a clear GUI, CLI and MCP (read) | owner, 2026-12-06 ("autonomous selections", "lock version set", "configured per device"); `docs/UPDATE_CLEAN_PARITY.md` control 7 | **built against fakes only (2026-12-06)**: managed block in the host's policy file (`upgrade-mode`, `cache-clean`, `skip-stage`, `hold`), typed `GetUpdateSettings`/`SetUpdateSettings` with a revision check and an immediate `apt-mark hold`/`unhold` that is undone if the file cannot be written or the change runs out of its time budget (planning 120 s, marks 270 s, undo 120 s, at most 550 s against the daemon's 600 s; each `apt-mark` 90 s; `SettingsLimits`), a policy file's CRLF or mixed line endings kept, admin only (agents can read, never change), CLI `overseer settings`, Updates-tab card with a confirmation listing each change, a one-click Lock on the package list, and the per-run options showing what the device already forces. Not done: a real-host run, version ranges (`limit`) and the rest of the policy editor (D3), copying settings between devices is K8 (one-shot copy now; stored templates ride on K6) |
| K8 | **Copy one device's update settings and locks to other devices**, previewed per device, confirmed, and undoable | owner, 2026-12-06 (K7 follow-up; `docs/SETTINGS_COPY.md`) | **built against fakes only (2026-12-06; the daemon side C0/C2 and the app side C1, C3 to C6; not tried in the real window or on any real host)**: a "Copy to..." button on the Update settings card (disabled while there are unsaved edits) and a "Copy update settings..." fleet action open one dialog: pick the source and targets, tick the four items copied (upgrade mode, cache mode, skipped stages, locks by package name only; versions, dates, hand-written rules and the source's name never travel), choose add (default) or make identical, and read each server's exact result in the card's own sentences. Locks for packages not installed on a target are skipped (typed `GetPackageStates`; an old daemon means "not checked", never a silent drop); locks with a pending security update or a different installed version are unticked by default; typed phrase `copy settings to N servers` when more than 3 are written or anything is released, loosened or a red warning is ticked; one acknowledgment per run when `upgrade-mode`/`cache-clean` would be written into a block that has neither (the old Python tool rejects them). It is the `settings` kind of the bulk runner (4 at a time, stop after 2 failures, 1 canary), reads the revision before each write, never retries a lost reply (it re-reads), verifies the host's own reply, and records the undo data before the first write. "Undo this copy" restores only servers that still hold what the copy wrote. Agents never write; MCP and the CLI gain nothing. Not done: CLI `settings set --from-file` (C7), stored templates as a source (C8), the "safe would keep back N packages" count (needs two plan reads; the dialog warns in words instead), a real-host run |

## How to read the gap

Actions need the daemon, because the design forbids typing a sudo password into the app for routine work. S1 to S3,
the fleet pages (C6, C7), the bulk runner with its canary and circuit breaker (C5, H5), and the MCP server with approval modes
(E1, E2) have since been built, so the display is no longer the only thing that exists. What is
missing is trust in the risky half: it has run only against fakes, there are no named waves or rings, and signing of device
commands, pairing, other platforms and held prompts are not started.

## Build order (S1 to S3, the fleet pages and parts of S4 and S5 are built; the rest is not started)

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

## L. Styling (added 2026-12-04, owner)

Owner's words: all CSS in segregated files, not in the `.rs` files or anywhere else, to cut wasted tokens, reduce duplicate code
and make theming easy.

| # | Ask | Where | Status |
|---|---|---|---|
| L1 | No CSS in component, Rust or TypeScript files; one place for styles, themable | `app/src/styles/**` (tokens, `themes/dark.css`, shared, `components/`, `views/`), `app/scripts/check-css.mjs` (runs in `pnpm run check`, fails on a style block or inline style) | **built** (computed-style comparison on a mocked bridge, dark re-run after the last edit; light not re-run, no hover/focus states or real window checked; a few small visual normalizations listed in `app/README.md`) |

## M. Rust only (added 2026-12-06, owner)

Owner's words: "pull the 2.5.0 version locally and keep that as a tracked version here" and "clean the python version of the utility
so that we have a RUST ONLY version that performs these tasks better than update-clean did."

| # | Ask | Where | Status |
|---|---|---|---|
| M1 | The Bash `update-clean` 2.5.0 is tracked here, for the owner to run by hand from time to time; not part of the tool | `legacy/update-clean-bash/` (script, upstream README, `SHA256SUMS`) | **built** (copied byte for byte; the laptop still has 2.4.0 installed: deploying 2.5.0 to any host is the owner's call, Server_Manager rule 11) |
| M2 | No Python in the tool or its test suite: the Python reference, its generators, `compare.py` and the Python fleet-policy test are removed; the behaviour they recorded is kept as frozen golden vectors and Rust tests | `crates/overseer-engine/tests/golden/` (README), `crates/overseer-engine/tests/fleet_policy.rs` (13 tests, ported), CI Python job removed | **built 2026-12-06**. A copy of the removed files is archived at `~/.local/share/server-overseer-archive/` and in git history. The privacy scan no longer calls Python (it uses `jq` when present). |
| M3 | The Rust tool does every task better than `update-clean` did | `docs/UPDATE_CLEAN_PARITY.md`: gaps D1 run options, D2 read-only depth, D3 and D4, the schedule builder (K5/K6) | **in progress**: plan, verdict, update, restart and reboot are native (E1 to E4); D1 (run options) is built; what is still missing is the dashboard reaching snap and firmware detail, `last-run.json`, and schedules |

