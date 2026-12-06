---
name: server-overseer
description: >-
  Work on Server Overseer, the Rust fleet update tool (CLI, per-host daemon, desktop app; MCP and other
  platforms still to come). Use to orient in the project, run the tests, extend the conformance contract (frozen golden
  vectors), or rehearse on a real host read-only. The tool is Rust only. Not for deploying to hosts: that needs the
  owner's explicit per-host approval and Server_Manager's rules.
---

# Server Overseer

## Orient (read in this order)

1. `AGENTS.md`: hard rules and boundaries.
2. `docs/DESIGN.md`: scope, operations, security model, phases (section 12), decisions (section 14).
3. `MEMORY.md` if present (private continuity; source and tests override it).
4. `docs/rollouts/README.md`: where private real-host run records go (they are not published).

## Run the tests (from the project root)

```bash
cargo test --workspace            # protocol, executor, daemon chain, CLI, MCP, engine and its frozen golden vectors
bash deploy/tests/installer.sh    # installer and uninstaller against shimmed account tools
```

In `app/`: `pnpm run check` (also guards the CSS rule) and `pnpm test`; in `app/src-tauri`: `cargo test --lib` (8 ignored probe real
hosts read-only). Run `scripts/check-private.sh` before any commit. Report the counts you see; they change as tests are added.
There is no Python in the tool and no Python test suite.

## Extend the conformance contract

The Rust engine is the implementation; the **frozen golden vectors** (`crates/overseer-engine/tests/golden/`) and the fleet policy tests
(`crates/overseer-engine/tests/fleet_policy.rs`) are the specification inherited from the removed Python reference. To pin new behaviour,
add a Rust test (or a vector built the same way as the existing ones); to change recorded behaviour, record the deliberate
difference in `docs/ENGINE_PORT.md` first. Never include secrets, passwords or private addresses.

## Rehearse on a real host (read-only only)

Allowed without further approval: `overseer plan`, `overseer verdict`, `overseer status` and `overseer busy`
as the unprivileged user, over SSH with strict host-key checking, after the host is in
`../config/inventory.yaml`. Not allowed without the owner's explicit approval for that host: `overseer apply`,
`restart`, `reboot`, deploying or replacing any tool, changing a service or timer.
When a host is changed with approval, write a dated record under `docs/rollouts/` (commands, outputs,
exit codes, verification, rollback).

## Do not

- Add Python to the tool, or call or look for the host's `update-clean` from it (the owner's Bash copy lives in `legacy/update-clean-bash/` for manual runs only).
- Read, copy or print credentials from a separate credentials folder outside this repository or any `.env`.
- Design a root component that accepts command strings, listens on the network, or reads files outside the
  executor's allow-list.
