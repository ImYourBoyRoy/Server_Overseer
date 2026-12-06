# contract/

Where the **conformance contract** lives. It is already in place, in the engine crate: the frozen golden vectors in
[`../crates/overseer-engine/tests/golden/`](../crates/overseer-engine/tests/golden/README.md) (plan, verdict and update run, recorded from
the Python reference before it was removed on 2026-12-06) and the fleet policy meaning tests in
[`../crates/overseer-engine/tests/fleet_policy.rs`](../crates/overseer-engine/tests/fleet_policy.rs).

This folder stays empty on purpose until a contract outside the engine is needed (for example JSON schemas for the daemon protocol).
