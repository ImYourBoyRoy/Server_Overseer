# contract/

Home of the **conformance contract** the Rust Server Overseer must match (phase P0 in
[`../docs/DESIGN.md`](../docs/DESIGN.md), section 12). Empty until P0 starts.

Planned contents, each versioned and produced from the Python reference (`../reference/update-clean-py/`):

- JSON schemas for `last-run.json` and `last-restart.json`
- the policy grammar and golden policy-parse results (including the fleet policy for every host)
- the `update-clean-restart:` verdict line and the exit-code table
- sample screens for plan, apply and restart from the deterministic stub host

Every entry names the reference command that produced it and has a test that the reference still does.
