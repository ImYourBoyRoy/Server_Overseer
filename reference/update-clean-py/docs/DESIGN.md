# Design

## Goal

Keep a small fleet of Ubuntu/Debian machines current and tidy with one command that is safe to
run unattended, **auditable by a human before it runs**, and aware that some machines must not
change in some ways.

Non-goals: Ubuntu release upgrades, Flatpak, firmware, rebooting, application-level health
checks, and acting as a long-running agent.

## Why Python, standard library only

The tool is mostly orchestration of `apt-get`, `dpkg`, `apt-mark` and `snap`, and the Bash 2.x
version was fine at that. It stopped being the right tool when the work shifted to things Bash
does badly: parsing a policy language with line-accurate errors, parsing `apt-get --simulate`
and `snap` tables, checking a plan against version constraints, emitting JSON, and testing all
of that without a real package manager.

| Option | Verdict |
|---|---|
| Bash | Fine for orchestration, weak for parsing, structured output and tests. Kept as the deployed 2.x line until this one is rehearsed. |
| **Python 3.8+, stdlib only** | **Chosen.** `python3` is on every supported Ubuntu, no install step, no dependencies, readable by an administrator before running as root, and easy to test with a scripted runner. |
| Go or Rust | A static binary is the better *distribution* story, and a good later option for release artifacts. It adds a toolchain, makes the logic less approachable to review, and buys little for a tool whose time is spent waiting on `apt`. |

Packaging is a single zipapp (`make pyz`): one file to `scp`, reproducible, checksummed.
Dependencies stay at zero on purpose: a root-run maintenance tool should not have a supply chain.

The policy file is a small line-based language rather than TOML/YAML because `tomllib` only
exists from Python 3.11 and YAML needs a third-party package; both would break "stdlib on every
host". The language is about 60 lines of parser with `file:line` errors.

## Structural guarantees

- **Plan changes nothing.** The runner exposes `capture` (inspect) and `mutate` (change). Plan
  mode builds a runner whose `mutate` raises. A test asserts it, and a bug that tried to change
  the system while planning would fail loudly instead of quietly.
- **No surprise commands.** Unit tests use a scripted runner that *fails on any command nobody
  scripted*. A code path cannot start running something new without a test noticing.
- **End-to-end without a package manager.** `tests/stubhost.py` puts stub `apt-get`, `dpkg`,
  `snap`... on `PATH` that record every call and answer from a script; the integration tests
  drive the real CLI, subprocess streaming, lock, log files, rotation and summaries against them.
- **Policy is checked before anything is applied.** Each plan is simulated, parsed, and checked
  against the policy; a violating upgrade plan stops the run with nothing applied.
- **One run at a time.** An exclusive `flock` on `/run/update-clean.lock`; the kernel releases it
  however the process dies, and the lock file is never deleted (which would race).
- **Logs are private and bounded.** Mode 0600 files in a 0700 directory, rotated by count and age;
  rotation only touches files matching this tool's own naming.
- **Exit codes are API.** They are tested through every entry point (module, zipapp), because
  the first zipapp build dropped them (see CHANGELOG).

## Unattended by design

"Fully unattended" is the primary mode, so the safety model is *verify, don't refuse*:

- **Nothing can block.** Every known source of a prompt is switched off (debconf, conffiles via
  `--force-confdef/--force-confold`, ucf, apt-listchanges, the needrestart hook), and unattended
  child processes get `/dev/null` for stdin, so a surprise prompt gets EOF instead of hanging.
- **Check before, prove after.** The plan is checked against the policy before anything is applied.
  Afterwards: DKMS modules are built for the *newest* kernel (the failure that leaves a host without
  its GPU after the next reboot), required services that were running still are, GPUs still answer.
- **A reboot is a decision.** It is never taken, always reported with its reasons. When the DKMS
  check passed, the new kernel is known to carry its driver.
- **Restarts and firmware are opt-in.** Defaults report; `needrestart auto` and `firmware auto`
  act. Restarting Docker or flashing firmware unasked is not a safe default for a fleet.
- **Coexist with what is already there.** Ubuntu ships `unattended-upgrades` enabled; it holds the
  dpkg lock at dawn. update-clean waits for it, or can replace it (docs/SCHEDULING.md).
- **Probes are read-only and parsed from real output.** The DKMS, kernel, needrestart and fwupd
  parsers are tested against samples captured from real hosts.

## Restarts

- **A verdict, not an action.** Upgrades never restart or reboot. They report *no restart / restart
  services / reboot* with reasons, blockers and the exact next command, to whoever ran the tool: the
  screen for a person, `last-run.json`, `--restart-report --json` and a plain last line for an agent.
- **Acting is explicit and graceful.** `--restart` runs hooks, stops libvirt guests and containers
  cleanly, then restarts or reboots. It never forces anything: no `virsh destroy`, no kill, no
  `reboot -f`. A guest that will not stop aborts the restart.
- **Safe to reboot is a checked fact.** A DKMS module missing for the newest kernel makes a reboot
  *not safe*; the verdict says so and `--restart reboot` refuses unless told otherwise.
- **Site knowledge lives in hooks and notes, not in the program.** A guest-native shutdown (SSH,
  WinRM) belongs to the orchestrator; a policy `restart-note` carries that instruction with the
  verdict, and root-owned hooks can do it on the host. Hooks are the only code from outside the
  program, so they are trust-checked and fail closed.
- **Some units are reboot-only.** systemd, dbus, the network, the display manager and user sessions
  are never restarted live; a stale one turns the verdict into "reboot".

## Display

The screen is part of the product, so it has rules (all enforced by tests):

- **Decide first, detail second.** A plan opens with counts and ends with a verdict; only sections
  with content appear. A run prints numbered steps, tables instead of raw `apt --simulate` text,
  and a closing block with what changed, what went wrong, whether a reboot is needed, and the log.
- **Worst news first.** Violations lead tables; removals come before routine upgrades.
- **It must work everywhere.** Colour only on a terminal and never with `NO_COLOR`; only the 16
  standard ANSI colours; Unicode glyphs with an ASCII fallback; layout fits the width (64-110).
- **The screen is not an API.** Scripts use `--plan --json`, the exit codes and `last-run.json`,
  which are versioned. The text layout can change between releases.
- **The log is the record.** Always plain text, with the raw command output the screen summarises.
- **One code path.** Every message goes through `Ui`/`render`; the same functions render the
  coloured screen, the plain pipe output and the ASCII fallback, so they cannot drift apart.
- **No fabricated screenshots.** `make screenshots` renders the real program against a scripted
  demo host into `docs/assets/`, with plain-text twins that show design changes in a diff.

## Where it differs from existing tools

`unattended-upgrades` (with its package blacklist), `apt-mark hold`, `snap refresh --hold` /
`refresh.retain`, `needrestart` and `topgrade` each cover part of this. update-clean does not
replace them. It adds: an interactive, plan-first run covering APT *and* Snap in one pass; removal
of disabled snap revisions (`refresh.retain` cannot go below 2, so one old revision per snap
otherwise stays forever); a policy that is checked against the *actual proposed plan* (version
limits, protected removals, hardware-conditional guards); a read-only `--plan` with JSON; and a
post-run audit. If your need is only "install security updates automatically", use
`unattended-upgrades`.

## Why there is no MCP server

A package manager running as root is a poor tool-call target: an MCP server makes it callable by
a model, and a mistaken or manipulated call could apply an upgrade or remove packages. The
interactive confirmation that makes update-clean safe disappears behind an automated caller.

The seam is already there: `update-clean --plan --json` is read-only, unprivileged, versioned
(`schema_version`) and has a stable exit-code contract. If an assistant should be able to answer
"what is pending on host X and does the policy allow it?", a **separate, read-only wrapper
package** can expose one tool that runs `--plan --json` over SSH and returns the report. It must
never expose apply. That package does not belong in this repository's core and is not built.

## Known limitations

- `limit` blocks a violating plan; it cannot steer APT to another one (see POLICY.md: pair with `hold`).
- `--plan` reads cached indexes unless you pass `--refresh-indexes` (root, changes only apt's lists).
- The hardware guard matches `lspci`/`nvidia-smi` text only.
- Snap refresh and revision handling parse the human tables of `snap`, which has no JSON output
  for these commands; the parsers are tested against captured samples and the format could change.
- Requires APT 2.1.10+ (Ubuntu 22.04 or newer) for `--error-on=any`.
- The apply path is tested against a scripted runner, not yet rehearsed on a real host.

## Roadmap

1. Rehearse apply on disposable hosts (interactive, `--yes`, failure injection); record results.
   This is the main remaining gate: the stubs prove the orchestration, not apt's real behaviour.
2. Optional transient `hold` of limit-violating packages, so one pinned package does not block
   the rest of the run (must restore holds even on failure). Today the answer is `hold` + `limit`.
3. `policy.d/*.conf` drop-ins; more guard types than PCI.
4. Signed releases and a man page.

Done since the first alpha: `--plan --refresh-indexes`, the apply run summary and
`last-run.json`, `--show-policy --host`, the capture timeout, the apt/dpkg lock pre-check, and
splitting the engine into `context` / `probes` / `plan` / `apply`.
