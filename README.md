# Server Overseer

Keep a fleet of Linux servers updated, restarted safely and under control, from a laptop or a phone,
without typing a sudo password for routine work, and without letting an AI agent hold one either.

**Status (2026-12-01): working, not finished.** The daemon, the CLI and a Linux desktop app are built and tested:
fleet overview, accounts (sudo passwords in the system keyring), updates, service and reboot control, rules and
before/after-restart tasks, a device manager (add a server, push the daemon, uninstall) and tracked bulk actions (update,
install the daemon, restart, shut down) with a parallel limit, a circuit breaker, wait-for-restart and run history. **The risky operations (bulk runs, restart, shutdown) have only been
exercised against fakes, never on a real fleet, and the daemon is installed on one host.** Not built: the Rust
update engine (the daemon drives the Python reference), signed device commands, held prompts, staged waves and rings,
schedules, phone notifications, and apps for other platforms. An MCP gateway for AI agents (`overseer mcp`, with per-host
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
| `reference/update-clean-py/` | Python `update-clean` 3.0.0a1: the reference implementation and specification (stdlib only, Python 3.8+). Own [README](reference/update-clean-py/README.md), license (Apache-2.0) and docs. |
| `config/fleet.policy.example` | The fleet policy template (copy to the git-ignored `config/fleet.policy` for your own hosts) (per-host rules, protected packages, required services, graceful restart handlers). |
| `tests/` | Tests pinning the fleet policy's meaning. |
| [`crates/`](crates/) | **The daemon (S1)**: `overseer-proto` (typed operations), `overseer-exec` (root executor), `overseerd` (unprivileged front door), `overseer` (CLI and SSH bridge). Rust workspace, 98 tests. |
| [`deploy/`](deploy/README.md) | systemd units, `install.sh` / `uninstall.sh` (with `--dry-run`), and `build-bundle.sh` for the static x86_64 bundle. |
| [`app/`](app/README.md) | **The desktop app** (Tauri 2 + Svelte 5, Linux): fleet overview, accounts, per-host updates, services, ports, containers, VMs, rules and bulk actions. |
| `spike/` | The throwaway build test (cross-compile matrix and a one-line Tauri app). Evidence for `docs/BUILD.md`, not the product. |
| `contract/` | Home of the extracted JSON schemas and golden vectors (phase P0, not started). |
| `scripts/` | `check-private.sh`: scans what git would publish for the owner's private values (see below). |
| `.github/workflows/` | CI: Rust, frontend and Python tests, formatting and lint, and the privacy scan. |
| `docs/rollouts/` | Dated records of real-host runs. First: your own, kept private (see `docs/rollouts/README.md`). |
| [AGENTS.md](AGENTS.md) | Instructions for AI coding agents (`CLAUDE.md` imports it). |

## See it: the desktop app

```bash
cd app && pnpm install && cargo tauri build --no-bundle
./src-tauri/target/release/server-overseer
```

Add servers in the app; hosts from a Server_Manager inventory are picked up when one is present. See [app/README.md](app/README.md).

## Before you commit or publish

Real values (host names, addresses, user names, vault paths) must stay out of tracked files. Put your own terms,
one per line, in the git-ignored `config/private-terms.txt` (the script also reads the app's saved hosts and
accounts for names and addresses), then run:

```bash
scripts/check-private.sh
```

It scans everything git would commit and exits non-zero on any match. CI runs it with the generic checks
(private keys, tokens, home-directory paths) only, since your private terms are not in the repository.

## Try the reference implementation

Requirements: Python 3.8 or newer; nothing to install.

```bash
# Tests (about 3 seconds)
python3 -m unittest discover -s tests -p "test_fleet_policy.py"
python3 -m unittest discover -s reference/update-clean-py/tests

# Read-only: see what the fleet policy applies to a host
PYTHONPATH=reference/update-clean-py/src python3 -m update_clean --show-policy \
  --policy config/fleet.policy --host spare
```

Anything that changes a real machine (`--yes`, `--restart`) is **not** part of trying it out. See
`reference/update-clean-py/README.md` and the rollout record before running those, and note that
deploying to a host needs the owner's explicit approval (see [AGENTS.md](AGENTS.md)).

## Relationship to Server_Manager

This project sits inside the `Server_Manager` checkout but is its own Git repository. Server_Manager owns
the hosts: inventory, host-specific rules, the deployed Bash `update-clean`, and VM shutdown. Overseer
follows those rules for any action on a real host.

## License

Not chosen yet for the Rust project. The reference implementation under `reference/update-clean-py/` is
Apache-2.0 (see its `LICENSE`).
