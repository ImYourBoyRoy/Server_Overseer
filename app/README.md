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
  cores, fullest disk, memory, what it needs and which sudo account it uses. A narrower pane shows fewer columns (11, then 7, then 5); **Details** under a server's name opens a row with everything the table leaves out, so nothing is unreachable. The "needs you" heading, the sentence at the top and the list count only things that need a person; notes (such as a server left out of bulk actions) are listed apart under "For information". Tick servers (or use the quick selections) and a bar of actions appears at the bottom; nothing is shown until something is ticked. Bulk actions:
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
  server from bulk actions without removing it; "Back up app settings" copies the settings files and the app's database (not passwords).
  The bulk actions have only been tested against fakes and a mock host, not on real hosts.
- **Update settings and copying them:** the Updates tab's card keeps a device's upgrade mode, cache cleaning, the steps that run
  and its locked applications (held at the installed version) in a marked block of its policy file. **Copy to...** on the card, or
  **Copy update settings...** in the fleet action bar, copies those four items from one server to others: it reads every server
  afresh, shows each one's exact result in the card's own sentences, and writes nothing until you confirm. Only package **names**
  travel; each server stamps its own version and date, and rules written by hand are never copied. By default it **adds** to what a
  server has; "Make identical" would also release the server's own locks and turned-off steps, names each one and needs a typed phrase.
  A lock for a package that is not installed on a server is skipped; one with a pending security update, or at a different version,
  starts unticked. It runs as a tracked run (4 at a time, stops after 2 failures, 1 canary first), a server that is busy or unreachable
  is skipped and can be retried, and **Undo this copy** (on the run, in its history) restores the servers that still hold what the
  copy wrote and reports the rest as "moved on". Only against fakes and a mock backend so far.
- **Schedules (preview only):** each server's Schedules tab drafts a schedule (a pattern: every day, selected weekdays, days of the
  month, a weekday of the month, once, or every few hours; one to four times; a time zone; a random delay; an optional window; days it
  does not run; what it does) or takes a pasted document, and shows what it means in a sentence, any findings (errors, warnings, notes,
  each with a symbol and a word) and a table of the next runs in the server's local time and in UTC. The daemon does the calendar maths
  when it advertises `schedule-preview/1` in its status; otherwise (or if you ask) this computer does, and the answer says "Computed
  here, not by the server". **Nothing is saved and nothing fires**; saving schedules is a later slice (`docs/SCHEDULES.md`). The
  draft is kept in memory per server while the window is open, so switching tabs does not lose it. Only against fakes and unit
  tests so far; the real window was not driven.
- **AI agents:** requests an AI agent files through `overseer mcp` wait here (with what the agent said it is for,
  shown as untrusted text) until you approve or deny them; approving runs exactly the typed operation the agent
  filed. Per server you choose, separately for updates, for restarts (restarts, reboots, shutdowns, ordinary service start/restart/reload) and for service changes (stop, enable, disable), whether requests
  wait (the default) or run at once. **Critical changes (restarting a careful or guarded service, a unit the update rules require, any override of a unit's settings) always wait: they have no run-at-once setting, so a server that was set to run restarts at once now still asks for these.** A desktop notification announces a new request. "Connect an agent" writes the
  hosts file and shows the command to add the server to an MCP client. The gateway has no tool that approves, edits a
  policy or a mode, or runs a command, which stops an agent that only has those tools; an agent that can run commands
  as you can do anything you can.
- **Accounts:** save user names and sudo passwords. Passwords live only in the system keyring (Secret Service on
  Linux), never in a file, log or argument, and are never returned to the window. One account can serve every
  server or be assigned per server, for SSH user name and/or sudo. SSH sign-in itself stays key-based.
  Account metadata (no passwords) is in `~/.config/overseer/accounts.json` (mode 0600).
- **Local database and change history:** run history, network test results, disk/memory/load trends and an observed copy
  of each server's rules, update settings, daemon facts and system summary are kept in one private SQLite file,
  `~/.config/overseer/overseer.db` (0600). Each server has a **Changes** tab (what changed, in plain words, with the risky
  ones marked; "Undo this change" or "Put this version back" for rules and update settings, through the daemon with the
  revision it expects). The fleet page shows **Changed this week**, and the Accounts page shows what is kept, where and
  how large, with a Clear per kind and "forget one server". The server stays the authority; see `docs/DESIGN.md` section 7.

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
- **Network tests (left bar, every server):** **Check the fleet** (also a strip on the fleet page) tests every server and every
  pair in one click and shows what works, what is slower than *its own usual* and what changed, with reasons for the rest.
  Detail pages: from this device to each server (delay, which ports answer and why a failed one
  failed, direct or relayed Tailscale, optional upload/download speed over SSH, with the change since the last run), a
  server-to-server connection grid, and an `iperf3` speed test between two servers where it is already installed (one-shot
  listener after a confirmation; never installed or opened in a firewall by the app). One test at a time, all bounded; see
  [`../docs/NET_TESTS.md`](../docs/NET_TESTS.md).
- **Add server (device manager):** name, SSH user, up to 8 addresses, key; confirm the host-key fingerprint; a
  read-only connection check; then install the daemon over SSH. Servers added here live in
  `~/.config/overseer/hosts.yaml`; Server_Manager's inventory is never written. When the server has a sudo
  account with a saved password (Accounts), installing, updating and uninstalling use it and nothing is typed;
  "Type a password instead" is one click away, and offered again if the saved one fails. A typed password is
  used once, sent only to `sudo` on the server on stdin, never stored or logged (tested with a recording stand-in
  for ssh that checks where the password goes). Uninstall and "Remove from Overseer" are there too.
- **Services (needs the daemon, S0 to S5 of `docs/SERVICES_MANAGER.md`, checked against a mock only, not on a real host):** the
  Services tab lists every service, timer, socket and path (search, state chips with counts, Needs restart / Has override /
  Protected, kind, boot setting, grouping), with one-click Clear failure on a failed unit and an action menu that shows why an
  action is unavailable. A row opens a drawer: About, the unit file (read-only), the journal (50 lines, up to 200, "Only
  problems"; shown as plain text, labelled as data) and Settings (the allow-listed override editor). Actions are start, stop,
  restart, reload, reset-failed, enable, enable and start, disable, disable and stop (one click in a plain confirm dialog, never a typed phrase; a guarded restart of ssh or tailscaled says how it recovers: its settings are checked first and the host starts it again by itself if it does not come back within 90 seconds). Settings saves an override after a dialog sentence that is the same text the CLI prints. The **Rules** tab has a "Services to protect" card for your own rules (pattern, how careful, why), saved with the policy; an older daemon (before `services/3`) cannot keep them; the words, the protection reasons and the filter rules come from
  `src/lib/generated/service-table.json` (written by `scripts/gen-service-table.sh` from the daemon crates; `cargo test -p overseer-proto` fails if it
  is stale), so there is no protection table in the app. Protected units (SSH, networking, the fan controller, Overseer itself)
  are refused by the daemon, and units like Docker show the host's caution in the dialog. A daemon older than `services/1` gets today's list and
  a one-line note.
  **On several servers (S4):** "Change a service..." on the Fleet page action bar, or "Do this on other servers..." in a unit's drawer, opens one
  dialog: the unit (suggestions from the chosen servers), the action (Restart is the default; Start, Reload and Clear failure beside it; Stop,
  Disable and Enable at boot appear after a second tick) and the servers (all that can take part are ticked; each row says what will happen or why it is
  skipped, in the host's own words). Each server's unit is read first, then changed, then read again and compared with what the action promises. A
  guarded or blocked unit is never changed from here, a daemon without `services/2` is skipped, a lost reply is never resent. One server goes first
  (the canary), 4 run at a time, the run stops after 2 failures (all editable and remembered). Restart, start, reload and clear failure ask for one
  click that states the count; stop, enable and disable (and a careful unit on more than 3 servers) ask you to type `<action> <unit> on N servers`.
  "Undo this run" for stop, enable and disable puts back only servers still in the state the run left them in. Built against fakes; not run on a real fleet.

## Run it

Needs Rust 1.100+, Node 26+, pnpm, the Tauri CLI 2.13 (`cargo install tauri-cli --version ^2 --locked`) and,
on Linux, the WebKitGTK 4.1 development packages.

```bash
cd app
pnpm install
pnpm run tauri:dev               # live-reload development window (dev server on port 5273, so it does not clash with other Vite projects on 5173)
cargo tauri build --no-bundle      # release binary: src-tauri/target/release/server-overseer
./src-tauri/target/release/server-overseer
```

### Demo mode and the README screenshots

`pnpm demo` serves this same interface in a browser on http://localhost:5199 with a **fictional fleet** (hosts `builder`, `spare`,
`files`, `lab` and `laptop` at documentation addresses `192.0.2.x`, user `alice`). `demo/mock-tauri.js` stands in for the Tauri backend;
nothing connects anywhere and no server is read. Edit that file to show other data (the server list, updates, services, network
results); restart `pnpm demo` after a change to it (the file is read when the server starts).

`node demo/screenshots.mjs [outdir]` retakes everything in `../docs/img` with headless Chrome (set `CHROME` for another binary, `DEMO_URL`
for another address; it needs `pnpm demo` running and no npm dependency): dark and light stills at 2x (the update dialog comes from `?update`),
the short animated tour, and the repository's social-preview card. With `ffmpeg` on the PATH the stills are WebP and the tour is built; without
it the stills are PNG and there is no tour. GitHub cannot set the social preview from a file in the repository: upload
`docs/img/social-preview.png` in the repository's Settings. Keep every value in the mock fictional: the pictures are published.

### Updates of the app itself

`src-tauri/src/app_update.rs` owns the flow (install kind, check, download with a signature check, install and restart, "skip this
version", the background check); the window only shows it (`UpdateDialog.svelte`, the chip in the top bar, `appupdate.ts` and
`appupdate.svelte.ts`) and has **no updater permission** of its own. The updater plugin is registered only when the build has
`plugins.updater` in its configuration, which only the release workflow adds (`src-tauri/tauri.updater.conf.json`, needs the owner's
public key); every other build reports "Updates are not set up in this build". Release steps and the one-time key setup:
[../docs/RELEASING.md](../docs/RELEASING.md). In demo mode, open `http://localhost:5199/?update` to play an offered update.

## Checks

```bash
pnpm run check                     # svelte-check + TypeScript (app, node config, tests) + scripts/check-css.mjs
pnpm test                          # status-logic tests (Node's built-in runner)
cd src-tauri && cargo test --lib   # backend tests (11 ignored): inventory, SSH, probe, accounts, installer
# The ignored tests touch real hosts read-only and need OVERSEER_TEST_HOST (and OVERSEER_TEST_ADDR):
OVERSEER_TEST_HOST=<inventory id> cargo test --lib -- --ignored --nocapture
```

## Layout

| Path | What |
|---|---|
| `src/` | Svelte 5 + TypeScript UI (`App.svelte`, `lib/HostCard.svelte`, `lib/HostDetail.svelte`, `lib/derive.ts`) |
| `src/lib/schedule.ts`, `schedulework.svelte.ts`, `SchedulesTab.svelte`, `ScheduleBuilder.svelte`, `SchedulePreview.svelte` | the preview-only Schedules tab (pure draft-to-document core, per-server draft kept in memory, form, preview) |
| `src/lib/explain.ts` | a daemon refusal as one plain sentence (what "changed since you looked" means depends on what was being changed) |
| `src/lib/joblog.ts` | reading a job's output in chunks until it is drained (the daemon says `done` only when the job ended and nothing is left) |
| `src/lib/contrast.test.ts` | reads the real token files and fails if a palette edit drops below WCAG AA (4.5:1 text, 3:1 control borders) in either theme |
| `src-tauri/src/schedule.rs` | the local schedule preview (`schedule_preview_local`), run on the golden vectors in `cargo test --lib` |
| `src/styles/` | all CSS: tokens, themes, base, shared classes, `components/`, `views/` (see Styling) |
| `scripts/check-css.mjs` | fails if CSS appears outside `src/styles`; warns about unused or undefined classes |
| `src-tauri/src/inventory.rs` | reads and validates the inventory |
| `src-tauri/src/ssh.rs` | runs the fixed script over `ssh` (or locally), classifies failures |
| `src-tauri/src/probe.rs` | the fixed probe script and its parser, with a test that it contains no mutating command |
| `src-tauri/icon-source/icon.svg` | icon source; `cargo tauri icon icon-source/icon.svg` regenerates all sizes |

Bundle id: `com.imyourboyroy.overseer` (the final product name may change).

## Styling

All CSS lives under `src/styles/`. There is no `<style>` block in any `.svelte` file, no CSS or inline style in `.ts` or
`.rs` files, and no stylesheet other than the one `src/main.ts` imports (`styles/index.css`, which `@import`s the rest once).
`scripts/check-css.mjs` (part of `pnpm run check`, so CI runs it) enforces this.

| File | What it holds |
|---|---|
| `tokens.css` | every color, radius, type size, weight, spacing step, shadow and z-index, as custom properties on `:root`. Light is the default. |
| `themes/dark.css` | the dark palette: applies when the system prefers dark (unless `data-theme="light"`) or when `<html data-theme="dark">`. |
| `base.css` | reset, element defaults at zero specificity (`:where()`), focus ring, `prefers-reduced-motion`, the `.sr` helper |
| `buttons.css` `forms.css` `dialog.css` `tables.css` | one shared definition each: `.btn` family, `.chip-btn`, `.split-chip`, `.btn-row`; form controls and `.field`; `.dialog`; `.tbl` |
| `ui.css` | tone classes (`tone-ok`, `tone-down`, ...), `.badge`, `.pill`, `.banner`, `.dot`, `.gauge`, `.eyebrow`, `.card`, `.dashed`, `.flex-row`, `.flex-col` |
| `layout.css` | the app shell (header, sidebar, main) |
| `components/*.css`, `views/*.css` | rules for one component or page, each class prefixed with the component's short name (`fleet-`, `ov-`, `run-`, ...) |
| `utilities.css` | a few single-purpose helpers (`.muted`, `.small`, `.mono`, `.m-0`, ...), loaded last so they win |

**Themes.** A theme is only a token file. To add one, copy `themes/dark.css`, change the selector to
`:root[data-theme='name']`, change the values, and add one `@import` to `index.css`. Set `document.documentElement.dataset.theme`
to switch. Components never name a color, so nothing else changes.

**Tones.** `tone-ok | tone-warn | tone-down | tone-info | tone-muted` set two custom properties (`--tone`, `--tone-bg`); badges,
pills, banners, dots, gauges and text read them. A few domain words are aliases of those (`tone-restart`, `tone-running`, ...),
so markup can use a state name directly: `class="badge tone-{state}"`.

**Dynamic values** are custom properties set from markup and read by a rule in a stylesheet. These are all of them:

| Where | Markup | Rule |
|---|---|---|
| `OverviewTab.svelte` (4 gauges), `FleetDashboard.svelte` (2 gauges), `RunPanel.svelte` (1) | `style:--pct={percent}` | `.gauge-fill { width: calc(var(--pct, 0) * 1%) }` |
| `FleetDashboard.svelte` (status-bar segments) | `style:--n={count}` | `.fleet-seg { flex-grow: var(--n) }` |

**Checking.** `node scripts/check-css.mjs` fails on a `<style>` block, on a `style=` attribute or `style:prop` directive that is not a
`--custom-property`, and on CSS rule text or inline style in `.ts`, `.rs` or `index.html`. It warns (exit 0; `--strict` fails) about
classes used in markup that no stylesheet defines and selectors that no markup or string uses. The warnings are best effort: a class
built from a variable (`tone-{x}`) is matched by its prefix only, a class that is merely named in a string counts as used, and
selectors are read with a regular expression, not a CSS parser.

### Conventions for new UI (the account panel and later work)

1. Put no CSS in `.svelte`, `.ts` or `.rs`. Add rules to `styles/components/<name>.css` or `styles/views/<name>.css` and import the file once in `styles/index.css`.
2. Reuse before you write: `.btn` (+ `btn-secondary`, `btn-danger`, `btn-sm`), `.dialog` (+ `dialog-md|lg`, title `dialog-title`, buttons `btn-row end`), `.badge`/`.banner`/`.dot`/`.gauge` with a `tone-*`, `.tbl`, `.field`, `.card`, `.eyebrow`, `.muted`, `.small`. A new rule is only for what is truly specific to the component.
3. Prefix every new class with the component's short name; never style a bare tag outside `base.css`.
4. Use tokens for color, radius, type size, weight and z-index (`var(--radius-sm)`, `var(--fs-sm)`, `var(--fw-medium)`). Spacing has tokens (`--sp-*`), but a one-off layout value in a view file may stay a literal `rem`.
5. A value that changes at runtime goes through a custom property (`style:--x={v}`) read by a stylesheet rule; add it to the table above.
6. Keep focus rings (`base.css` handles `:focus-visible`), keep text contrast in both themes, and respect `prefers-reduced-motion` for any new animation.
7. Keep a stylesheet under about 300 lines; split by area when it grows. Use neutral names (`alice`, `builder`) in anything you add.
8. Run `pnpm run check` before finishing; it must print no `FAIL` line and, ideally, no `WARN` line.
