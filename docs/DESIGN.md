# ./docs/DESIGN.md
# Server Overseer: design

Status: **proposal, revision 3, 2026-11-28.** Owner answers to the open decisions are folded in
(section 14). Nothing here is built. Names are working names and may change (section 14). Items marked
**[open]** still need the owner.

## 1. Scope

One Rust program, Server Overseer, that is:

1. the **on-demand CLI** the Python reference implements today (`--plan`, `--yes`, `--restart`,
   `--restart-report`), with the same meaning;
2. a per-host **daemon** that performs updates, restarts and service management on request, so routine
   work needs no sudo password;
3. a **fleet manager** (think SCCM replacement, aiming to be better): every server from a laptop or a
   phone, updates in parallel, per-host enable/disable, rings, maintenance windows, compliance view;
4. an **MCP** service so AI agents work on the user's behalf without ever holding the sudo password;
5. **native apps** for Windows, macOS, Linux, Android and iOS, including a **device manager** that adds
   a server over SSH and installs the daemon. There is **no web service**;
6. a **services and ports manager**, so things like Ubuntu's `unattended-upgrades` are managed from
   here, with the code and config behind them readable by the user and by agents;
7. configuration stored on every device; staged runs with emergency stops.

The Python `update-clean` 3.0.0a1 was the **reference implementation and
the specification**; **removed on 2026-12-06 (owner: Rust only)**, its recorded behaviour kept as frozen golden vectors in
`crates/overseer-engine/tests/golden/`. Rollout of 3.x to other hosts was paused and is moot: one canary host may still carry it
(a private record, see `docs/rollouts/README.md`); the the build host, the second test host and laptop stay on the Bash 2.4.0 tool that
Server_Manager owns. Deploying anything to any host stays an explicit, per-host authorisation
(Server_Manager AGENTS.md rule 11); the device manager's install button is that authorisation.

## 2. Why Rust

A persistent root-adjacent service that parses network input is where Rust earns its cost: no
interpreter on the host, one static binary, typed protocols, memory safety. The owner's other projects already follow this shape (a Rust daemon with an MCP stdio server and a GUI). The CLI contract is protected by
porting against the Python tool's tests (section 12).

## 3. Components

One Cargo workspace, one static (`musl`) binary with subcommands; roles are separated by process and
Unix user. A shared core crate holds the engine, protocol client and crypto, so the CLI, MCP server and
every app speak the same protocol.

```
 enrolled devices (any number)                     each server
 ┌───────────────────────────────┐  signed ops   ┌───────────────────────────────────────────┐
 │ App: Windows/macOS/Linux/     │  over mTLS on │ overseerd  (user: overseer)               │
 │      Android/iOS  (core)      │ Tailscale/LAN │  - signed-command API (no HTML/cookies)   │
 │ `overseer` CLI    (core)      │──────────────▶│  - device list, approvals, queue, audit   │
 │ `overseer mcp` stdio (core)   │               │       │ unix socket, SO_PEERCRED          │
 └───────────────────────────────┘               │       ▼ typed Operation enum only         │
   each holds its own device key                 │ overseer-exec  (root, no network)         │
   (Secure Enclave / Keystore / TPM /            │  - apt, dpkg, snap, systemctl, virsh      │
    OS keyring when available)                   │  - no listener, no secrets                │
                                                 │ `overseer` CLI on the host: local engine  │
                                                 └───────────────────────────────────────────┘
```

- **`overseer-exec`** (root, **no network listener**): accepts a closed set of typed operations over a root-owned
  unix socket and checks the caller's uid with `SO_PEERCRED`. It has outbound network only through the tools it
  runs (apt must download packages), so it cannot be sandboxed off the network. It never runs a command string and
  enforces every path and name rule itself. It is the only root part.
- **`overseerd`** (unprivileged): the signed-command API, authorisation, approvals, job queue, audit
  log, policy loading. Nothing that touches the network runs as root.
- **Apps and CLI** are all *controllers*: a device with an enrolled key. The laptop is not special.
- **MCP** is stdio (`overseer mcp`) on a desktop, using that device's key restricted to an agent tier.
  No MCP listener on servers.
- **S1 transport (built):** no network listener at all. `overseerd` serves a unix socket only (sandboxed to
  `AF_UNIX`), and remote clients run `ssh host overseer bridge`, so access is SSH keys plus being on the daemon's
  allow list (users and groups the installer was told about; no group membership is ever changed). The account the daemon
  runs as is the installer user's choice (an existing account, or a new one called `overseer` by default); see
  `deploy/README.md`. The signed mTLS API below arrives with device pairing (S5).
- **Target transport: still a listener.** Each agent listens for the signed API on the Tailscale
  and LAN interfaces. No HTML, cookies, sessions or passwords: a request is a valid signed envelope
  from an enrolled key over a pinned-key mTLS channel, or it is dropped.
- Names: `overseer` (CLI), `overseerd` (agent daemon), `overseer-exec` (root executor). The name `od`
  was avoided because `od` (octal dump) is part of coreutils on every host.

## 4. The privileged operation set (the whole attack surface of root)

`Operation` is a Rust enum, serialised with serde, rejecting unknown fields:

| Operation | Notes |
|---|---|
| `Plan{stages}` | read-only simulation |
| `Apply{stages, packages?, snaps?}` | the 13-stage run; `packages` gives individual updates |
| `RestartServices{units}` | units must come from the current verdict, not the reboot-only list |
| `Reboot{expected_verdict_id}` | refused if the verdict changed or has blockers |
| `GracefulGuestShutdown` | libvirt agent/ACPI then wait; never `destroy` or kill |
| `HookRun{name}` | only executables from the root-owned hooks directory, same trust checks as 3.x |
| `ServiceList`, `PortList` | read-only inventory (section 10) |
| `ServiceControl{unit, action}` | start, stop, restart, enable, disable, mask; protected units refused |
| `ReadFile{path, range}` | read-only, allow-listed roots and deny rules, enforced in the executor |
| `ScheduleSet{...}` | the update schedule that replaces `unattended-upgrades` |
| `PolicyWrite{patch, base_version}` | validated structured patch, never free text; keeps last-known-good |
| `Rollback{run_id}` | see section 8 |
| `EnrollDevice`, `RevokeDevice` | see section 5 |
| `Pause`, `Resume`, `EmergencyStop` | queue and running-job control |

Not in the set: arbitrary commands, editing hooks, writes outside the config and log directories,
forcing a guest off, firmware flashing (until added with its own gate), and anything touching the fan
controller, iDRAC, networking or UFW (Server_Manager rules 3 and 7).

## 5. Identity, enrolment and approvals

**Everything is a device key** (Ed25519) in the strongest store the platform offers (Secure Enclave,
Android Keystore, TPM or OS keyring) behind biometric or app lock. There are no browser passwords,
passkey ceremonies, cookies or web accounts.

- **One human level.** Anyone managing these machines is a systems administrator, so every enrolled
  device is a full admin. There are no human roles for now; revocation is per device from any enrolled
  device. (Accounts for other people are a roadmap item, section 15, and would be added on top.) The
  **agent tiers** below are not human roles: an AI agent is deliberately not an administrator.
- **First setup, no ritual per server.** The device manager installs the daemon over SSH and enrols the
  installing device in the same step.
- **Any device can add devices.** A new phone, tablet or computer **pairs** from an already-enrolled
  device: it shows a short code or QR, an enrolled device compares the code, approves with biometrics,
  and pushes a signed `EnrollDevice` to the servers. No server terminal, no sudo.
- **Any device can add servers** (section 11), with the device's own SSH credentials.
- **Lost every device:** a **recovery key** generated at first setup and shown once (store it in a
  password manager) authorises a new device. Last resort is SSH plus sudo on the host.
- **The sudo password** is used only (a) typed into a terminal for the local CLI and (b) in the
  device manager's SSH install, update or uninstall: typed once and held in memory, or (the owner's opt-in,
  2026-11-30) read from the system keyring where the Accounts page saved it, so no server needs it typed.
  It is never stored in a file or logged, never returned to the window, and never sent to the daemon,
  the MCP server or any API.
- A stolen phone is not a shell on the servers: its key signs only the typed operations, and any other
  enrolled device revokes it everywhere.

### AI agents (MCP) get tiers, never the password

| Tier | May | Needs |
|---|---|---|
| `read` | status, verdicts, policy, logs, plans, services and ports, allowed file reads | agent key |
| `plan` | run `Plan`, preview individual updates, dry-run restarts | agent key |
| `apply` | start an update on a host | agent key plus the host's **approval mode** |
| `restart` | start, restart, reload or reset-failed of an ordinary service, services restart, reboot, guest shutdown | agent key plus the host's **approval mode** |
| `service` | stop, enable, disable (and `--now`) of an ordinary service or timer (2026-12-10) | agent key plus the host's **approval mode** for this class |
| `critical` | restart of a careful or guarded service, any action on a unit the fleet policy requires, every override edit (2026-12-10) | a person, always: **no auto mode** |

### Approval mode (a setting, per host, per class)

For each host, the `apply`, `restart` and `service` classes each have a mode (`critical` and `access` have none; they always ask; since 2026-12-10, which tightens a host that had `restart = auto`):

- **`ask`**: the request waits for a human to approve it on an enrolled device. The default.
- **`auto`**: allowed without asking. May be limited to a maintenance window (outside it, `ask`).
- There are exactly two modes. An agent never approves another agent's request (it would let an injected
  agent approve itself).

Approvals reach you as a **notification** (section 11). They exist only for `ask` hosts, so a fleet set
to `auto` never interrupts you. The point of `ask` is prompt injection: apt output, package
descriptions and logs are untrusted text in an agent's context, and an injected instruction must not be
able to reboot a host that is set to `ask`. Tool results mark such text as data.

## 6. Fleet management

- **Controllers are devices, not servers.** An agent takes commands only from enrolled device keys; an
  agent cannot command another agent.
- **Signed envelopes.** Each command carries target host id, operation, parameters, issuer key id,
  issue time, short expiry, nonce, a counter, and a hash of the base verdict or policy version.
  Ed25519 signature; the agent rejects replays, expired or mis-targeted commands and unknown keys.
- **Transport:** HTTPS with mutual TLS pinned to enrolled keys, over Tailscale or the LAN. Tailscale
  is reachability, not identity.
- **Up to 8 addresses per server**, in preference order: IPv4, IPv6, Tailscale IPv4 and IPv6, the
  MagicDNS name, a LAN hostname, mDNS, or anything else relevant. A server's identity is its **agent
  key**, not an address, so DHCP changes cost nothing (several hosts here are DHCP-addressed). Each
  address has a connectivity test (reachable, latency, last success) and the results are visible in the
  app, so you can see which route a device is using and which are down.
- **Collections and rings:** hosts belong to groups. An update plan targets a group, split into
  **rings** (for example canary, then the rest). Each ring has a `max_parallel` so updates run **in
  parallel** where it is safe.
- **Per-host enable/disable:** any host can be excluded from updates (and from specific waves) without
  being removed from the fleet; the app shows excluded hosts as such, never as "failed".
- **Maintenance windows** per host or group; outside the window, plans wait or ask.
- **Compliance view:** per host, current kernel and pending updates, last verified run, restart
  verdict, drift from policy, whether the daemon is current.
- **The coordinator is chosen in the app.** A **wave plan** (ordered rings, exact operations, hosts, a
  time window, parallelism) is signed by an admin device and handed to any configured always-on host
  the user selects. That coordinator sequences it, runs the circuit breaker, and cannot do anything
  the plan does not say: each target host verifies the **admin device's** signature on its own step. A
  phone that starts a wave and loses signal does not strand it.
- **Inventory:** every device keeps its own copy of the server list (name, up to 8 addresses, agent
  key fingerprint). It syncs at pairing and through signed manifests.
- **Offline:** agents run their local schedule and refuse unsigned changes; apps show "stale, last
  verified at ..." rather than guessing.

## 7. Configuration on every device

- Source of truth: the admin's inventory and per-host structured config (`config/fleet.policy` is the
  starting point). Each agent keeps the applied copy in `/etc/overseer/` (root-owned) plus a
  last-known-good.
- A push is validated by the app, signed, validated again by the agent, applied atomically, self-checked
  and the previous version kept for one-step revert. A failing config is never partially applied.
- Local edits on a host are detected by hash and reported as drift, not silently overwritten or trusted.
- Apps store host lists and preferences locally; secrets are never in config (Server_Manager
  `docs/SECRETS.md`).

### The app's local database (built 2026-12-14)

The desktop app keeps what it sees and does in **one SQLite file**, `~/.config/overseer/overseer.db` (mode 0600 in a 0700
folder; `rusqlite` with bundled SQLite, WAL, schema version in `user_version`, a newer schema is refused rather than
guessed at). It replaced the separate JSON files and the window's own storage; those are imported once and renamed
`*.imported`, never deleted.

- **What it holds:** bulk run history (newest 200) and run preferences; network test results (newest 1,000, 64 KiB each);
  disk, memory and load samples (one per server at most every ten minutes, 30 days); and **observed copies** of each
  server's configuration: its rules (`GetPolicy`), update settings (`GetUpdateSettings`), daemon facts (`Status`) and a
  stable system summary from the probe (OS, kernel, cores, memory, unit-file states, listening ports without PIDs,
  containers, VMs, disks). A new copy is stored only when the content differs from the newest one; otherwise only its
  "last seen" time moves. At most 100 copies per server and kind, 256 KiB each.
- **The server stays the authority.** The local copies are a record of what was observed, used for the change timeline,
  the fleet's "Changed this week" card and for undo. Nothing is pushed from them on its own: putting an older rules or
  update-settings copy back goes through the daemon's typed `SetPolicy` / `SetUpdateSettings` with the revision the app
  last read, so a change made on the server since is refused (`stale`) and read again, never overwritten. The daemon facts
  and the system summary are observations and cannot be "put back".
- **Storage control:** the Accounts page shows the file's path, size and counts; each kind of history can be cleared, and
  one server's trend and change history forgotten. Preferences are never cleared from there. "Back up app settings"
  copies the database with `VACUUM INTO` (a consistent copy while the app runs) beside the settings files.
- **Not stored:** passwords, keys, tokens, raw command output, process IDs, or anything the window sends that the
  backend does not validate (host ids are `[A-Za-z0-9._-]`, 1 to 64 characters).

## 8. Staged execution, emergency stop, rollback

- **Per host:** the 3.x stage machine (repair, preview, apply, clean, snaps, firmware, health, audit,
  verdict); each stage records a result before the next starts.
- **Fleet:** rings in order, canary first. A ring starts only if the previous one verified healthy
  (DKMS for the newest kernel, required services, GPU count, apt/dpkg audit). A failure opens a
  **circuit breaker**: the fleet pauses, untouched hosts stay untouched, a human decides.
- **Emergency stop** has three levels, stated in the apps so no one expects magic:
  1. *Hold*: nothing new starts.
  2. *Stop after this stage*: finish the stage, then halt.
  3. *Interrupt*: SIGTERM, wait, **never SIGKILL** a running `apt`/`dpkg`/`snap`; the next run's repair
     stage completes interrupted configuration. A hard interrupt can leave a package half-configured;
     the tool says so instead of pretending to undo it.
- **Rollback is honest and limited.** Before each apply the executor records the package set and
  versions, held/marked state, kernel list, policy version and `dpkg --get-selections`. `Rollback`
  restores config and policy exactly and reinstalls previous versions only when the archive still has
  them, reporting anything it cannot. Kernels are never removed in the run that installs the next one.
  An LVM/ZFS/btrfs snapshot is taken first where a host has them (optional per host).
- **Restarts** reuse the 3.x pipeline: pre-hooks, graceful handlers, reboot or `try-restart`,
  post-hooks, verification. On the the build host the guest shutdown is a **hook** calling the documented native
  path (`server-manager vm-shutdown --execute`, Server_Manager `docs/VM_SHUTDOWN.md`), so guest
  credentials stay in the Server_Manager environment and never enter the daemon, argv or logs. Rule 10
  stands: no `virsh destroy`, no kill, no host-reboot fallback.

## 9. Unhandled prompts: hold, don't pop up

Prompts are already **auto-handled**: the unattended environment answers debconf, ucf, needrestart and
apt-listchanges with safe defaults, and nothing is shown. Nobody has to look at anything.

For the rare prompt the defaults do not cover, the executor runs the child under a pseudo-terminal and,
instead of guessing, **holds the run** and records the prompt text. It then appears in the apps and the
audit log as a held run. **Looking is optional:** the user or an agent *may* open it and answer or
cancel; otherwise the run stays held and the verdict says so; it is never auto-answered "yes". A policy
may declare a safe default for a specific prompt so it is handled silently next time. Prompt text is
shown escaped and marked untrusted. Graphical pop-ups on a desktop are not this tool's job.

## 10. Services, ports and readable code

Ubuntu's `unattended-upgrades` is the example the owner does not want running behind the tool's back.
The tool manages services like it directly.

- **Inventory:** per host, the systemd units with state, enablement and the process; the listening
  ports with the owning process and bind address; and, for each listener, **connection links** built
  from the host's addresses (up to 8) such as `http://100.x.y.z:9106`. The scheme is a guess from the
  port or the process and is labelled as a guess.
- **Control:** `ServiceControl` over an allow-list. Protected units cannot be changed from here: the
  daemon's own units, `sshd`, `tailscaled`, and anything the owner has put out of scope (the fan
  controller stays under Server_Manager rule 3 until explicitly added).
- **Replacing `unattended-upgrades`:** a deliberate, per-host operation. It disables and masks
  `unattended-upgrades.service`, `apt-daily.timer` and `apt-daily-upgrade.timer`, and installs the
  schedule from `ScheduleSet` (maintenance windows, rings, the same policy and verification). It is
  reversible, recorded for `Rollback`, and the old state is shown first.
- **Reading code and config:** the user and agents can read the unit files (`systemctl cat`), drop-ins,
  the config of managed services, scripts a unit's `ExecStart` runs, and project source directories the
  owner registers as **code roots**, read-only.
  - The allow-list and deny rules are enforced **in `overseer-exec`**, not in the agent or the app,
    because the read runs as root.
  - Denied by default: `/etc/shadow`, SSH keys and `authorized_keys`, `.env` files, `*.pem`/`*.key`,
    anything under `/root` or another user's home, and any file whose name suggests a credential.
    Values for names matching `PASSWORD|TOKEN|SECRET|KEY` are redacted in what is shown.
  - Size-capped, never followed through symlinks out of an allowed root, and every read is audited.
    An agent at the `read` tier can read only within these roots.

## 11. Apps, notifications and the device manager

- **Stack:** Tauri 2 around one shared frontend and the core crate: one codebase for all five
  platforms. Tauri's mobile targets are the younger part; build order is Linux, Android, Windows,
  macOS, then iOS, but iOS is in scope.
- **Views:** fleet overview with per-host verdicts and compliance, host detail (plan, run, log,
  history, services and ports, readable files), approvals and held runs, policy editor with diff,
  devices, per-address connectivity tests, audit log, emergency controls one tap away.
- **Notifications (what an approval looks like).** When an AI agent asks for something on an `ask`
  host, you find out by a push notification on your phone ("an agent wants to reboot spare: approve?"),
  and you approve in the app with biometrics. Without a push the request just sits until you open the
  app. Push to iOS and Android must go through Apple's and Google's services (APNs and FCM). The owner
  already holds Apple and Google developer accounts. Design:
  - the push is **content-free** ("approval waiting"); the details are fetched from the host over the
    tailnet when you open the app;
  - the push keys stay **off the servers**: a small relay the owner controls (a Cloudflare Worker is
    the natural fit) holds them, and a host asks the relay, signed with its agent key, to ping the
    enrolled phones;
  - the keys are **discovered by path, never copied**: `config/credentials.local.toml` (Git-ignored)
    points at the owner's existing vaults (for example `~/.config/<vendor>/<store>`), with an
    environment-variable override and a documented lookup order (`config/credentials.example.toml`).
    An APNs key is team-wide, so reusing one works technically, but revoking it would also stop every other app's pushes; a dedicated key and a dedicated Firebase project for this app keep the blast radius separate. **[open]**
- **Distribution:** Android as a signed APK or Play internal testing; iOS through TestFlight (builds
  expire after 90 days, so a rebuild cycle) or unlisted distribution, using the owner's Apple account.
- **Device manager (add a server), from any device:**
  1. Enter an address (and up to 7 more later), SSH user and key; the manager first records the server
     in `../config/inventory.yaml` (Server_Manager rule 5: inventory before probing).
  2. It shows the SSH **host-key fingerprint** for confirmation and pins it (strict checking after).
  3. Read-only pre-flight: OS, free space, apt state, guests and containers, existing tools. Shown.
  4. You approve the install. The sudo password is asked once in the app, held in memory only, and
     used once; the SSH key stays in the device keystore and is never logged.
  5. It installs the static binary, creates the `overseer` user and units, writes the policy, enrols the
     installing device, starts `overseer-exec` and `overseerd`, and runs a health check.
  6. A failed step removes what it added and reports. **Uninstall** is a first-class button.
  Any enrolled device may do this; a device that holds SSH keys with root reach is a bigger loss if
  stolen, so the app lock is mandatory on every device.
- Configurable per agent: bind interfaces, port (suggested default TCP/9120; 9105, 9106, 9110 and 9292
  are taken, preserve their rules), allowed source networks (home LAN and Tailscale, never a router
  port-forward), and the device list. Verify the address before any listener or UFW change.

## 12. Port plan: contract first

The Python tool's tests and stub host become a **conformance suite** the Rust version must pass.

| Phase | Deliverable | Exit criteria |
|---|---|---|
| P0 contract | JSON schemas and golden vectors from 3.0.0a1 in `contract/`: policy grammar, `last-run.json`, `last-restart.json`, verdict line, exit codes, screen samples | Schemas versioned; the Python reference passes them |
| P1 CLI parity | Rust `overseer`: plan/apply/restart/report, no daemon | Passes conformance on the stub host; read-only runs on the canary host match Python field for field |
| P2 executor + agent | `overseer-exec`, `overseerd`, local socket, held prompts, `--packages` | the canary host applies and reboots through the daemon with no sudo typed; fuzzing on the operation parser |
| P3 services | service and port inventory, `ServiceControl`, `ReadFile`, `ScheduleSet`, `unattended-upgrades` replacement | the canary host service list matches `systemctl`; denied files are refused; replacement reversible |
| P4 protocol + fleet | device keys, signed envelopes, pairing, rings, parallelism, exclusions, windows, circuit breaker, emergency stop, multi-address | the canary host + the second test host parallel ring run; a forced failure opens the breaker; revoked key and replay rejected |
| P5 MCP | `overseer mcp` stdio, tiers, per-host approval modes | An injected-instruction test cannot reach `restart` on an `ask` host |
| P6 desktop app + device manager | Linux app first; add-a-server, uninstall | A clean VM goes from SSH credentials to a managed host and back |
| P7 mobile + push | Android, then iOS; pairing; relay; approvals | Phone over Tailscale approves a reboot with biometrics from a push |
| P8 the build host + laptop | graceful VM hook, laptop agent | the build host reboot through the daemon with guests down natively |

Test hosts: the canary host (canary, already on 3.0.0a1), the second test host, laptop; the build host last because it hosts the guests.

## 13. Top risks

| Risk | Mitigation |
|---|---|
| A root service is a high-value target | Privilege split, closed typed operation set, no network in root, fuzzing, few dependencies, `cargo deny`/`audit` in CI |
| A stolen device owns the fleet | Mandatory app lock and device keystore, signed short-lived single-target commands, per-device revocation, audit log |
| Prompt-injected AI agent causes damage | Tiers, `ask` mode per host, untrusted-text marking; `auto` is a deliberate per-host choice |
| `ReadFile` leaks secrets | Allow-list and deny rules enforced in the root executor, redaction, audit, size caps |
| Service control breaks a host | Protected-unit list, reversible operations, recorded for `Rollback` |
| Locked out after losing devices | Recovery key, SSH plus sudo fallback |
| Wave stranded by a dead phone | Signed wave plan run by a coordinator that cannot exceed it |
| Push relay becomes a secret store | Relay holds only push keys; content-free payloads; separate app ids |
| Five-platform app burden | Tauri 2 single codebase; desktop first; iOS last |
| Scope: this is a product, not a script | Phased with exit criteria; each phase usable alone; Python reference stays as the fallback |
| Update breaks a host mid-fleet | Rings, circuit breaker, health verification, previous kernel kept |
| Emergency stop misunderstood | Three explicit levels, no SIGKILL of package managers, documented limits |
| Policy drift between devices | Hash-verified applied config, drift report, last-known-good |

## 14. Decisions

| # | Question | Owner answer (2026-11-28) |
|---|---|---|
| 1 | Wave coordinator | Chosen in the app from any configured device; parallel updates; machines can be disabled from updates; SCCM-replacement scope |
| 2 | Approval notifications | Explained in section 11: a push so you can approve an agent's request from your phone |
| 3 | iOS | In scope; owner holds Apple and Google accounts; store API credentials live outside this repository |
| 4 | Roles | None for now: every enrolled device is an admin; accounts for others are a roadmap item |
| 5 | Who can add servers | Any phone, computer or tablet; each server supports up to 8 addresses; connectivity tests visible |
| 6 | Agent approval | Settled: a per-host setting per class (`apply`, `restart`, and since 2026-12-10 `service`), exactly two modes, ask (human) or auto; `critical` always asks |
| 7 | Name | New name, Server Overseer; daemon `overseerd`, `overseer-exec`; may change later |
| 8 | `unattended-upgrades` | Replace it; manage services like it here, show ports with connection links, allow reading code for user and agent |

**[decided 2026-12-24]** The project license is PolyForm Noncommercial 1.0.0 (see `LICENSE`); commercial use needs a separate license from the owner. (The removed Python reference was Apache-2.0.) Push relay hosting is
assumed to be an owner-run Cloudflare Worker and is not yet confirmed.

**[open] Job and log retention (owner decision pending; nothing is built, 2026-12-06).** What exists: the executor keeps one
`<id>.json` record and one `<id>.log` per job under its state directory (`/var/lib/overseer/jobs/`) and **never removes them**;
only a job that was refused before it started is deleted. One log is capped at 8 MiB (then one truncation note), a stored
line at 8 KiB, but the number of jobs is unbounded, so the directory grows by at most 8 MiB plus a small record per run.
`ListJobs` returns at most 100 records but reads and parses every record file to sort them, and startup recovery does the same,
so both slow down as the directory grows. The daemon's audit log (`audit.jsonl`) has no size limit or rotation either. Not
affected: the engine's own run logs under `/var/log/update-clean` are rotated (by default the newest 30 and none older than 90 days; the policy can change both), and the
settings backups keep the newest 20. Options:

1. *Count cap*: keep the newest N job pairs (for example 200) and delete older ones when a job finishes. Simple and predictable
   in disk use; loses history on a host with many small jobs.
2. *Age cap*: delete jobs older than D days (for example 90, matching the engine's run logs). History is kept for a known
   time; disk use depends on how often jobs run.
3. *Both*, whichever bites first, with the newest failed job always kept so a failure is never rotated out by later successes.
4. *Size cap* on the whole directory (delete oldest first). Bounds disk exactly; most surprising when it deletes.
5. *Compress then expire*: gzip finished logs after a day, then apply 1 or 2. Saves space, costs a reader that opens `.log.gz`.
6. *Keep as it is*: acceptable on a host that updates a few times a week (about 8 MiB at worst per run, usually far less), but
   it needs a manual `rm` eventually.

Any option needs: pruning only finished jobs (never the running one), a test with a fake clock, an index or a bounded scan for
`ListJobs`, the same treatment for `audit.jsonl` (rotation, never silent loss of the record of a state-changing request), and
a note in `deploy/README.md`. Until the owner chooses, do not add retention.

## 15. Roadmap and todo (not in scope yet)

- **Accounts for other people** through a site on Cloudflare with accounts in D1, so others can manage
  their own devices. It would add human roles on top of the single admin level and reuse the push relay.
- Firmware flashing as a gated operation; richer compliance reporting; an optional read-only status
  export for dashboards.

## 16. Docs and rules to reconcile when building

- Server_Manager `docs/SAFETY.md` still carries a "Tesla P40 hard gate". The fleet policy replaced
  refusal with verification; reconcile before the daemon enforces policy.
- Server_Manager `AGENTS.md` item 11 and `docs/UBUNTU_UPGRADE.md` describe 3.x as the unattended tool;
  update them when P2 exists.
- The fan controller (service, config, API on 9105) stays out of scope; the daemon only verifies that
  its unit is active, as 3.x does now. Since 2026-12-04 it is also **read**: the app's probe makes one GET of
  `/api/status`, and the root executor reads the controller's status file, only to warn before long operations and to
  refuse a reboot during a fresh critical state (`docs/REQUIREMENTS.md` section I). Nothing is ever written to it.
