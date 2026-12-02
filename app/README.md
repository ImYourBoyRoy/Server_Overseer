# Server Overseer app

The Linux desktop app (Tauri 2 + Svelte 5). Its default view is the **Fleet overview**; each server also has its own
detail page. Reading status needs only SSH. Anything that changes a machine goes through the Overseer daemon (typed
operations, never command text) or the daemon installer. See [`../docs/DESIGN.md`](../docs/DESIGN.md) and the
status of every feature in [`../docs/REQUIREMENTS.md`](../docs/REQUIREMENTS.md).

## The fleet pages

- **Fleet overview:** a getting-started checklist until the servers, sudo passwords and daemons are set up (hide it
  when you like), a health bar, a "needs you" list (unreachable, full disks, failed services, restarts, security
  updates) with a one-click fix beside each item that has one ("Install updates", "Restart…", "Install daemon") and one
  button when the same fix applies to several servers, which opens the confirmation with them already chosen and one row per server: health, daemon version and whether a newer one is available, uptime, load against
  cores, fullest disk, memory, what it needs and which sudo account it uses. Tick servers (or use the quick selections) and a bar of actions appears at the bottom; nothing is shown until something is ticked. Bulk actions:
  install or update the daemon (installs it where missing), install updates, restart, shut down. Restart and shut
  down need a typed confirmation, and each server follows its own before/after-restart tasks and busy rules.
- **Trends:** each server's Overview shows how its fullest disk, memory and load have moved (a sample every ten minutes or so, kept in the window's own storage), with a one-line summary such as "up 6 points over 5 days".
- **Runs:** every bulk action is a tracked run. Choose how many servers are worked on at once (1 to 8; a restart
  defaults to one at a time), how many servers to try first as a canary (carry on only if they all succeed), and
  after how many failures to stop starting new ones; servers already under way are never interrupted. Anything a
  run did not get through can be retried with one click. Each server's job is followed to the end; a restart counts as done only when the server
  answers again with a new boot time and its after-restart tasks have finished. A run stays on the page (even when
  you open a server) until dismissed, and every run is kept under **Past runs** (newest 200). A desktop notification
  says when a run ends (a switch under Past runs turns it off). "Leave out" removes a
  server from bulk actions without removing it; "Back up app settings" copies the settings files (not passwords).
  The bulk actions have only been tested against fakes and a mock host, not on real hosts.
- **AI agents:** requests an AI agent files through `overseer mcp` wait here (with what the agent said it is for,
  shown as untrusted text) until you approve or deny them; approving runs exactly the typed operation the agent
  filed. Per server you choose, separately for updates and for restarts/reboots/shutdowns/services, whether requests
  wait (the default) or run at once. A desktop notification announces a new request. "Connect an agent" writes the
  hosts file and shows the command to add the server to an MCP client. The gateway has no tool that approves, edits a
  policy or a mode, or runs a command, which stops an agent that only has those tools; an agent that can run commands
  as you can do anything you can.
- **Accounts:** save user names and sudo passwords. Passwords live only in the system keyring (Secret Service on
  Linux), never in a file, log or argument, and are never returned to the window. One account can serve every
  server or be assigned per server, for SSH user name and/or sudo. SSH sign-in itself stays key-based.
  Account metadata (no passwords) is in `~/.config/overseer/accounts.json` (mode 0600).

## What it does

- Reads the host list from Server_Manager's `config/inventory.yaml` (override with `OVERSEER_INVENTORY`)
  and adds **this device**, probed locally.
- For each host it tests the SSH port on every listed address (up to 8), then runs one **fixed, read-only**
  script over SSH (`ssh -i <key> -o BatchMode=yes -o StrictHostKeyChecking=yes ...`): kernel, uptime, reboot
  flag, simulated `apt-get full-upgrade` count, disk and memory.
- On hosts with `update-clean` 3.x (currently the canary host) it also shows the structured restart verdict and
  update plan from `update-clean --restart-report --json` and `--plan --json`.
- Hosts still on the Bash 2.x tool get the basic view. A full verdict needs 3.x there.
- **Layout:** each host has tabs (Overview, Updates, Services, Network, Running, Connection, Activity) so nothing is a long
  scroll; the Overview lists next steps (each names what is wrong and what its button does, e.g. the failed unit, how many updates are security) beside disk and memory gauges; Updates has a restart banner, All/Security/Kernel filters and search; Services opens on Failed when there are failures; Network shows a typical-service guess when process names are hidden. Running shows container health, restart loops and published ports with Open links; Activity opens on the running job with elapsed time, a highlighted live log, Follow and Copy. The host list shows the facts that matter per host (failed units, disk, restart, updates and security count) and the top-bar counts filter it. Disabled controls say why. **Rules tab:** the host's policy, kept and enforced by the daemon: busy rules (block or warn), ordered before-reboot and after-reboot tasks (shut VMs down gracefully, stop and start containers, wait until idle, run a hook), a live preview of what a reboot will do, and who added each task. The same document is edited by the model through the `overseer` command line (`docs/POLICY.md`). **Busy awareness:** the Overview's "Busy right now" card lists what a restart would interrupt (builds and package installs by program name, any program using a CPU threshold, running VMs, logins, heavy load); each host has editable rules (`~/.config/overseer/rules.yaml`) that warn or block reboots and service restarts while busy. **Units:** service names open a viewer (what it is, where it comes from, the unit file) and, with the daemon, a safe override editor. The last tab per host is remembered.
- **Autodiscovery (nothing typed that the app can find out):** *Add server* lists machines found on Tailscale and on this
  device's private subnets (each probed for an SSH banner); the Connection tab suggests the addresses the server itself reports
  and can try your other SSH keys when a login fails; the Network tab can check which listening ports really answer as web
  pages (only the host's own addresses, at most 64 targets) before showing "Open". Discovery only reads; it never logs in.
- **Control panel (needs the Overseer daemon on the host):** plan, update selected packages or everything, restart
  chosen or all restartable services, reboot (needs the current verdict, no blockers, and the host name typed),
  Hold/Resume the queue, stop a running job, and a live activity log. All of it goes through the daemon over
  `ssh host overseer bridge`; the app never sends a command string and never sees a sudo password. A host
  without the daemon shows how to install it.

It never trusts an unknown or changed SSH host key (the host shows as unreachable with a hint), never asks
for a password, and the UI can only probe ids that exist in the inventory.

- **Everything below works on every host, with or without the daemon (read-only):** the full list of updates,
  services (state, boot setting, filter, search), listening ports with connection links, Docker containers and
  libvirt virtual machines.
- **Connection panel (every host):** edit the SSH user, key, port and up to 8 addresses (label, enable/disable,
  order), test each address (reachable, host-key state, SSH login), trust a new address's host key, and choose
  whether and how often the read-only status checks run. Changes to an inventory host are saved in the app
  (`~/.config/overseer/hosts.yaml`, `overrides:`) and win over the inventory; Server_Manager's file is never
  written. The exact status script can be read from the panel.
- **Add server (device manager):** name, SSH user, up to 8 addresses, key; confirm the host-key fingerprint; a
  read-only connection check; then install the daemon over SSH. Servers added here live in
  `~/.config/overseer/hosts.yaml`; Server_Manager's inventory is never written. The sudo password is typed
  once, sent only to `sudo` on the server on stdin, never stored or logged (tested with a recording stand-in
  for ssh that checks where the password goes). Uninstall and "Remove from Overseer" are there too.
- **Services (needs the daemon):** start, stop, restart, enable, disable. Protected units (SSH, networking,
  the fan controller, Overseer itself) are refused by the daemon, and units like Docker ask for the name typed.

## Run it

Needs Rust 1.100+, Node 26+, pnpm, the Tauri CLI 2.13 (`cargo install tauri-cli --version ^2 --locked`) and,
on Linux, the WebKitGTK 4.1 development packages.

```bash
cd app
pnpm install
cargo tauri dev                    # live-reload development window
cargo tauri build --no-bundle      # release binary: src-tauri/target/release/server-overseer
./src-tauri/target/release/server-overseer
```

## Checks

```bash
pnpm run check                     # svelte-check + TypeScript (app, node config, tests)
pnpm test                          # status-logic tests (Node's built-in runner, 50)
cd src-tauri && cargo test --lib   # backend tests (73, 8 ignored): inventory, SSH, probe, accounts, installer
# The ignored tests touch real hosts read-only and need OVERSEER_TEST_HOST (and OVERSEER_TEST_ADDR):
OVERSEER_TEST_HOST=<inventory id> cargo test --lib -- --ignored --nocapture
```

## Layout

| Path | What |
|---|---|
| `src/` | Svelte 5 + TypeScript UI (`App.svelte`, `lib/HostCard.svelte`, `lib/HostDetail.svelte`, `lib/derive.ts`) |
| `src-tauri/src/inventory.rs` | reads and validates the inventory |
| `src-tauri/src/ssh.rs` | runs the fixed script over `ssh` (or locally), classifies failures |
| `src-tauri/src/probe.rs` | the fixed probe script and its parser, with a test that it contains no mutating command |
| `src-tauri/icon-source/icon.svg` | icon source; `cargo tauri icon icon-source/icon.svg` regenerates all sizes |

Bundle id: `com.imyourboyroy.overseer` (the final product name may change).
