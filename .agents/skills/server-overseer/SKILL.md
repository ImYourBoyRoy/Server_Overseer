---
name: server-overseer
description: >-
  Work on Server Overseer, the Rust fleet update tool (CLI, per-host daemon, desktop app; MCP and other
  platforms still to come). Use to orient in the project, run the reference tests, extend the contract that the Rust
  version must match, or rehearse the Python reference read-only. Not for deploying to hosts: that needs the
  owner's explicit per-host approval and Server_Manager's rules.
---

# Server Overseer

## Orient (read in this order)

1. `AGENTS.md`: hard rules and boundaries.
2. `docs/DESIGN.md`: scope, operations, security model, phases (section 12), decisions (section 14).
3. `MEMORY.md` if present (private continuity; source and tests override it).
4. `docs/rollouts/README.md`: where private real-host run records go (they are not published).

## Run the tests (stdlib only, from the project root)

```bash
python3 -m unittest discover -s tests -p "test_fleet_policy.py"
python3 -m unittest discover -s reference/update-clean-py/tests
```

Expect 16 and 290 passing. Also `cargo test --workspace` (98), and in `app/` `pnpm test` (50) and
`cargo test --lib` in `app/src-tauri` (73, 8 ignored). Run `scripts/check-private.sh` before any commit.
Report any other count.

## Extend the contract (phase P0)

The Rust tool must match the Python reference. For each behaviour to pin:

1. Produce real output from the reference (the stub host in `reference/update-clean-py/tests/stubhost.py`
   gives deterministic runs; real captures come from read-only runs).
2. Store a versioned JSON schema or golden vector under `contract/`, with the reference command that made it.
3. Add a test that the reference still produces it.
4. Never include secrets, passwords or private addresses beyond host names already in the fleet policy.

## Rehearse on a real host (read-only only)

Allowed without further approval: `--plan`, `--restart-report`, `--restart reboot --plan`, `--show-policy`
as the unprivileged user, over SSH with strict host-key checking, after the host is in
`../config/inventory.yaml`. Not allowed without the owner's explicit approval for that host: `--yes`,
`--restart` (without `--plan`), deploying or replacing any tool, changing a service or timer.
When a host is changed with approval, write a dated record under `docs/rollouts/` (commands, outputs,
exit codes, verification, rollback).

## Do not

- Add features to the Python reference; open a design discussion instead.
- Read, copy or print credentials from a separate credentials folder outside this repository or any `.env`.
- Design a root component that accepts command strings, listens on the network, or reads files outside the
  executor's allow-list.
