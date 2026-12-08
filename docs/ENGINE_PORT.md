# Replacing the update script with an engine inside the daemon

> **Removed 2026-12-06 (owner):** the Python reference (`reference/update-clean-py/`), its test-vector generators and `compare.py` are gone;
> the project is Rust only. The recorded vectors under `crates/overseer-engine/tests/golden/` are frozen and are now the specification
> (see its README). Paths below that name `reference/` or the generators describe how things were built; the files live in git history
> and in `~/.local/share/server-overseer-archive/update-clean-py-3.0.0a1-reference.tar.gz`.

**Decision (owner, 2026-12-01):** `update-clean --yes` is not part of the utility. The daemon does everything the script
did, in Rust. Nothing on a host should need Python or a shell script to plan, apply or restart.

## Why now

The daemon currently *runs* the host's `update-clean` and relays its output. That has already caused real failures:
on a host with the old 2.x script, an update started from the app died at once with `HOME: unbound variable`, because
the root executor deliberately runs children with a cleared environment. The same dependency means a host on an old
script cannot be planned (`Unknown option: --plan`), and every host needs the script installed and kept in step with
the daemon. Until the engine exists, the daemon refuses to start a job on a host whose tool is not 3.x, with a plain
message, instead of running something it cannot drive.

## What it replaces

The reference is `reference/update-clean-py/` (frozen; it is the specification and the conformance oracle).

| Reference module | Does | Rust home |
|---|---|---|
| `apt.py`, `snapctl.py`, `runner.py`, `lock.py` | apt and snap wrappers, process runner, run lock | `overseer-engine::{host,lock}` built (E1: read-only `Host`; E2: `ApplyHost`, `Control`, `lock`); apt and snap steps live in `apply` |
| `probes.py`, `health.py`, `guards.py` | facts, DKMS, required services, GPU and pre-flight guards | `overseer-engine::{probe,health,guard}` built |
| `plan.py`, `policy.py` | the plan document and the fleet policy grammar | `overseer-engine::{plan,policy,fnmatch}` built |
| `advice.py`, `restart.py` | the restart verdict and the graceful restart pipeline | `overseer-engine::verdict` built (E1); `restart` in E3 |
| `apply.py`, `logs.py` | the staged update run, logs, `last-run.json` | `overseer-engine::{apply,logs}` built (E2) |
| `render.py`, `ui.py`, `cli.py` | terminal screens and the command line | not ported: the app and `overseer` CLI show results |

## Stages (each ends with something that can be checked before the next starts)

1. **E1, read-only (safe to run on any host):** `plan` and `verdict` in Rust, producing the same JSON documents the app
   already reads (`PlanDoc`, `RestartDoc`). Checked three ways: unit tests on captured `apt`/`dpkg`/`systemctl` output,
   the Python reference's own test fixtures, and a field-by-field comparison with the Python tool's output on real
   hosts (read-only runs only). The daemon switches its `Plan` and `Verdict` operations to the Rust engine.
2. **E2, the update run:** the staged apply (repair dpkg, update indexes, upgrade without removals unless allowed,
   autoremove, snap refresh and prune, firmware only when the policy says, verification of DKMS, required services
   and GPUs afterwards), executed in the daemon's job runner with its own log lines, interrupt handling (SIGINT then
   SIGTERM, never SIGKILL) and `last-run.json`. Tested against a recording stand-in for `apt-get`, `dpkg`, `snap`
   and `systemctl`, then rehearsed on a disposable host before any real one.
3. **E3, restarts:** service restarts and the reboot pipeline natively, reusing the daemon's existing before and after
   tasks (guests stopped from inside, then a check, then the reboot). No `virsh destroy`, no kill, no host-reboot
   fallback.
4. **E4, removal:** the Python tool leaves the bundle and the daemon's configuration; the daemon no longer looks for
   `update-clean` at all. The reference stays in the repository as the specification.

## E1 status (2026-12-02): built, verified read-only on one real host

`crates/overseer-engine` computes the plan and the restart verdict in Rust and nothing else. The daemon's `Plan` and
`Verdict` operations, and the plan or verdict reads inside `Apply`, `RestartServices` and `Reboot`, now call it in
process; none of them starts `update-clean` any more. Until E2 they still started it for the mutating step.

What exists:

- **The library.** `Engine::plan(&PlanOptions)` returns the `PlanDoc` JSON and its exit code (0, 3 policy blocks a change,
  10 changes pending); `Engine::verdict()` returns the `RestartDoc` JSON and its exit code (0, 11 restart services,
  12 reboot). Both take everything they know about the machine from one trait, `Host` (`run`, `has_tool`, `is_root`,
  `running_kernel`, `hostname`, `read_file`, `exists`, `modified`, `now`). There is no method on it that changes anything.
  `SystemHost` is the real one: it finds a program by name only in the system directories, clears the environment (and
  sets `PATH`, `HOME`, `LANG`, `LC_ALL`, `TERM` explicitly, so the old `HOME: unbound variable` failure cannot recur),
  closes stdin, bounds output and time (180 s per command; on a timeout the child is sent SIGTERM and never killed).
- **The policy.** `policy.rs` ports `policy.py`: the shell-style tokeniser (POSIX `shlex` quoting and comments),
  `@host` prefixes, every directive and its error messages, `fnmatch` globs (`fnmatch.rs`), and the summary lines the plan
  prints. The same file the Python tool reads works unchanged (`config/fleet.policy.example` parses for every example
  host; a test pins that). The daemon reads it from `/etc/update-clean/policy.conf` (`overseer-exec --policy FILE`
  changes the path); a missing file means no restrictions, an unreadable or invalid one is an error that stops the plan,
  the verdict and everything that depends on them, with the file and line in the message.
- **The daemon.** `overseer-exec` computes on a blocking thread with an overall limit of four times its probe timeout, and
  maps a failure to the same `ErrorCode::Unavailable` as before. The verdict id is still `overseer_proto::verdict_id` over
  the action, reasons, services, unsafe services and blockers, so it does not change with the clock.
- **`overseer-engine` the program** (`plan`, `verdict`, `--policy`, `--safe-upgrade`): prints the same JSON for diagnosis and
  for the comparison below. It is not in the install bundle.

How it was checked:

1. **Unit tests** on the parsers, with the reference's captured `apt-get`, `dpkg-query`, `snap`, `dkms`, `needrestart`
   and `fwupdmgr` fixtures and its policy tests (`cargo test -p overseer-engine`).
2. **Conformance vectors.** `crates/overseer-engine/tests/golden/generate.py` scripts 63 hosts (every stage, every
   violation kind, snap and firmware failures, DKMS, GPU mismatch, guests, not-root, stale indexes, each verdict path),
   runs the Python reference's own `build_plan` and `collect_advice` on them, and stores the script with both documents.
   `tests/conformance.rs` replays each script through the Rust engine and requires the same documents, exit codes, error
   messages and the same set of questions asked of the host. The reference is frozen, so the vectors change only when a
   scenario does.
3. **A field-by-field comparison on real hosts**, read-only: `crates/overseer-engine/tools/compare.py` runs the Python tool
   and the Rust engine on the same host and diffs the parsed documents. Over SSH the Rust binary is streamed to the host
   and run from an anonymous memory file, so nothing is written there. Recorded 2026-12-02 on the primary lab host and on
   the developer's laptop: **identical** except `tool`, `version` and `generated`.
4. **Daemon tests.** The executor, daemon and CLI tests now start the executor with a fixture host
   (`overseer_engine::testing::FixtureHost`, state in the rig's `fake.conf`) instead of a stand-in script, and new tests
   cover: plan and verdict work when the host's `update-clean` is the 2.x script or is missing, the verdict id ignores the
   clock, and a policy typo stops plan, verdict and apply with a plain reason.

Deliberate differences from the reference (none changes a field the app reads):

- The policy grammar gained `upgrade-mode full|safe` and `cache-clean all|obsolete` (2026-12-06). They are floors for every run, an unattended one too: `safe` means the plan and the update use `upgrade --with-new-pkgs`, `obsolete` means `autoclean`, and no request can undo them. The reference rejects both words, so a host still running it must not receive them. Defaults leave every frozen vector unchanged.
- `tool` is `overseer-engine` and `version` is the engine's own version; `generated` is, of course, the Rust run's time.
- apt runs with `DEBIAN_FRONTEND=noninteractive`, `NEEDRESTART_SUSPEND=1` and `APT_LISTCHANGES_FRONTEND=none` (the
  reference's plan used the interactive frontend). `--simulate` output does not depend on it.
- `block-unattended-full-if-pci` is a Rust `regex` (linear time, no look-around or back-references); the reference used
  Python `re`. A pattern only Python accepts is reported as an invalid regex, on every host, when the file is read.
  Policy numbers must be ASCII digits.
- The package database is read once per plan, not twice (the reference's two reads served the hold check and the
  residual-config list).
- A plan with `--refresh-indexes` is not offered: it would run `apt-get update`, which changes apt's lists. It belongs to E2.

Not verified, and why:

- **Root-only fields on a real host.** The lab host's sudo needs a password that was not available, so both documents were
  taken unprivileged: `restart_services` is `null`, `services_known` is false and the running guests are not listed in
  either. Those code paths (`needrestart -b -r l`, `virsh`, `docker ps`) are covered by the conformance vectors only. To
  close it, run `compare.py --local` as root on the host, or compare the daemon's `Plan` and `Verdict` (they run as root)
  with `sudo update-clean --plan --json` after the new executor is installed.
- Other hosts (only the lab host and the laptop), other distributions, and a host with a held `apt` lock.
- The installed daemon on the lab host is an older build; this change is not deployed anywhere.
- The `--policy` flag and the engine inside `overseer-exec` have run only in tests, not as the installed service.

## E2 status (2026-12-03): built, verified against a recording stand-in; run once on a real host (a lab host, 2026-12-08)

`overseer-exec`'s `Apply` (scope all) now runs the update inside the daemon's executor, in `overseer-engine::apply`. It
no longer starts the host's `update-clean`, so a host with the 2.x script (the `HOME: unbound variable` failure) or no
script at all can be updated. `Apply` of named packages did not use the tool for its mutating step already; it lost the
`require_engine` gate too. `RestartServices` and `Reboot` keep their current path and their gate (E3); the gate's message
now says that updates no longer need the tool.

What exists:

- **`ApplyHost: Host`** adds the three things a run needs: `exec` (a mutating command in its own process group, its merged
  output streamed line by line, only ever sent SIGTERM, never SIGKILL), `sleep` and `inhibit` (blocks shutdown and sleep for
  the run through a `systemd-inhibit` helper). `Control` carries the daemon's interrupt into the engine: `cancelled()`, and
  the process group of the running command so the executor can send its usual SIGINT, then SIGTERM after the grace period.
  The engine checks `cancelled()` before and after every command and stops with exit 130.
- **`apply::run_apply`**, the 13 steps of the reference in its order: dpkg repair, broken-dependency repair (preview, guard,
  apply), policy holds, index refresh, upgrade (the PCI rule for unattended full-upgrades is checked first), autoremove,
  residual-config purge (the package database is read again after the upgrade), cache clean, snap refresh and prune,
  firmware, verification (DKMS, required services with a settle wait, GPUs, compared to a baseline taken before), the
  `apt-get check` / `dpkg --audit` audit, and the restart verdict. It never reboots or restarts anything.
- **Exit codes** as the reference: 0 ok, 1 a command or stage failed, 2 usage (not root, apt older than 2.1.10), 3 policy
  block, 4 finished with problems, 75 another run holds the lock, 130 interrupted.
- **The lock** is `flock` on `/run/update-clean.lock`, the same file the Python tool uses, so a scheduled `update-clean` and a
  run by the daemon exclude each other. **Logs** go to `/var/log/update-clean/` as the tool did: a private log, a `.json`
  summary next to it and `last-run.json` (files 0600 in a 0700 directory, rotated by count and age). The summary has the
  reference's keys; `tool` is `overseer-engine`. Both paths are `overseer-exec` options (`--lock-file`, `--run-log-dir`).
- **The job log** gets the run's own lines (step headings `| n/13  Title`, `$ command`, indented command output, results,
  the `update-clean-restart: action=...` line), then `[exit N]`. Exit 0 is an `Ok` job; any other exit is a `Failed` job
  with that exit code and a note in plain words (for exit 4, the problems found).
- **A policy typo** stops `Apply` before a job exists, with the file and line, like plan and verdict.

How it was verified:

1. **Conformance vectors.** `tests/golden/generate_apply.py` runs the reference's real `run_apply` against a recording fake
   runner on 75 scenarios (clean run, every kind of failure and refusal, holds, guards, snap and firmware cases, DKMS,
   services and GPU regressions, lock and settle waits, the PCI block, not root, old apt). It records the ordered commands, the
   environment of every mutating command, the waits, the exit code, the error and the summary. `tests/conformance_apply.rs`
   replays each through the Rust engine and requires the same. A second test requires that no scenario runs a program
   that reboots, restarts or kills, and a third that every mutating command belongs to a closed set.
2. **Edge tests** (`tests/apply_edge.rs`): log, summary and `last-run.json` and their modes, not root, a held lock and its
   release, interrupts at several points and during the upgrade, an unusable policy, a read-only engine, and a source check
   that nothing in the engine can SIGKILL a child.
3. **Host tests** for `SystemHost::exec` and `sleep` against local stand-in programs (output streaming, exit codes, process
   group, no SIGKILL, interrupt).
4. **Daemon tests** (`exec_flow`, CLI and daemon chain) run the apply through the executor with a fixture host: log shape,
   success, a failing upgrade, finishing with problems (exit 4), interrupt, one job at a time, hold, a missing or 2.x host
   tool, and the run's log and `last-run.json`.

Deliberate differences from the reference:

- The run is unattended only: no prompts, no terminal screens; the reference's confirmations are logged as `y (unattended)`.
  The log is plain ASCII (the executor runs with `TERM=dumb`). Log file names are UTC.
- apt runs with the non-interactive environment of E1. Mutating commands have no timeout, as in the reference.
- The `overseer-engine` binary has no `apply` subcommand: applying is a daemon operation.
- The inhibitor is a helper process (`systemd-inhibit ... sleep`) that is sent SIGTERM when the run ends, not a held file
  descriptor.
- Engine exit 4 (finished with problems) is a `Failed` job. The old path accepted 11 and 12 (restart or reboot advised) as
  success; the engine returns 0 for those and carries the verdict in the log and the summary.

Not verified:

- **Real-host evidence (2026-12-08, one lab host, owner-authorised):** an apply interrupted during the index refresh ended `interrupted` (exit 130) and left dpkg clean; a full apply of 38 package changes (kernel, Docker CE, tailscale) finished exit 0 in 88 s, and a second plan said nothing to do. Details in the private record `docs/rollouts/` (a dated folder). **Everything else below is still unproven on a real host:** one host and one run only; no disposable guest was used.
- **Before that run nothing had been applied on a real host or a disposable guest.** The real behaviour of apt, dpkg, snap and fwupd, a held
  package lock, a long upgrade, and `needrestart` after a real upgrade is covered only by recorded and faked output.
  A rehearsal on a disposable guest needs the owner's explicit say-so.
- `SystemHost::exec` and the inhibitor were tested with local stand-in programs, not with `systemd-inhibit` on a real
  logind, and not under the installed daemon's service sandbox (check that `/var/log/update-clean` and `/run` are
  writable for the unit).
- The interrupt path end to end under the real daemon (SIGINT to apt, then SIGTERM after the grace period).
- The interplay with the old tool's lock while a scheduled `update-clean` is mid-run.
- Fleet policy fields that the 75 scenarios do not exercise.

## E3 status (2026-12-04): built against fakes; run once on a real host (a lab host, 2026-12-08)

**Real-host run (a lab host, 2026-12-08, owner-authorised):** a restart of four low-impact units (`fwupd`, `polkit`, `udisks2`, `upower`) through `RestartServices` ended `ok` with every service active before and after; then `Reboot` with a fresh verdict (snapshot, second blocker check with no blocker, `systemctl reboot`) took the host down for about 3.5 minutes and it came back on the new kernel with the daemon, `smbd`, `docker`, `tailscaled` and `ssh` active, the reboot-required flag cleared and the verdict `none`. **Still unproven on a real host:** `graceful` stops of Docker containers or libvirt guests (none existed), a refused reboot (a real blocker), the SIGTERM step after SIGINT for a hung step (SIGINT was enough in every real case), a `require-service` re-check after a restart, and any host but that one.

`RestartServices` and `Reboot` run in the executor (`crates/overseer-exec/src/ops/restart.rs`); `require_engine` is deleted and nothing
starts the host's script for them. The reboot job is: snapshot, before-tasks, **second blocker check**, the policy's `graceful` stops,
arm the after-reboot tasks, `systemctl reboot` (no fallback). A services restart is one `try-restart` per unit with `graceful docker`
around a docker restart and a `require-service` re-check. Both take the engine's run lock. A step that overruns gets SIGINT, SIGTERM, and
is then left alone (never SIGKILLed). Owner defaults for the open questions: `docs/UPDATE_CLEAN_PARITY.md` ("E3 defaults taken").
Unproven: any real host or guest; `systemctl reboot` under the daemon's sandbox with another inhibitor held; real `virsh`/`docker` behaviour.
**E4 (2026-12-06, built against fakes only):** `Config.engine`, `overseer-exec --engine`, the status `--version` call, `StatusInfo.engine`
and the test fixture `fake-engine.sh` are gone; the CLI `status` no longer prints a host update tool; the app's probe script runs no update
tool and no longer reports `update_clean`, `restart` or `plan` (an unmanaged host shows plain facts only: kernel, reboot-required flag, apt's
count; the plan and verdict need the daemon); `next_steps` in the verdict now names `overseer reboot --verdict-id ID` and `overseer restart`.
That text is the one deliberate difference from the reference's golden vectors: the conformance tests compare both sides without
`next_steps`, and `next_steps_name_this_tools_commands` pins the new wording. **Kept on purpose (owner decision still open):** the on-host
names `/etc/update-clean/policy.conf`, `/run/update-clean.lock`, `/var/log/update-clean/` and the `update-clean-restart:` marker line, so a
host that still has the old tool or an outside monitor keeps working. Renaming them needs a migration; say if you want it.

## Rules that do not change

- Typed operations only; the engine takes no command strings from clients.
- The root executor stays the only privileged part and has no network.
- Never SIGKILL `apt`, `dpkg` or `snap`; never remove packages unless the policy and the operation allow it.
- A host that cannot be verified afterwards is reported as such, not as success.
- No host is changed without explicit authorisation for that host; E1 is read-only; E2 and E3 are rehearsed on a disposable host first.
