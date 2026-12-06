# Golden vectors

`vectors/` (63 plan and verdict scenarios) and `apply_vectors/` (75 update-run scenarios) are **frozen**. Each file records a scripted
host together with what the Python `update-clean` 3.0.0a1 reference produced for it: the plan and verdict documents, or every
command of an update run in order, with its environment, waits, exit code, error and summary. `tests/conformance.rs` and
`tests/conformance_apply.rs` replay them through the Rust engine, which must give the same results.

The Python reference and its generators were **removed on 2026-12-06** (the project is Rust only). The vectors are now the
specification: fix the Rust, not the vectors. A vector may change only when the owner decides on a deliberate difference, and
the difference must be recorded in `docs/ENGINE_PORT.md` (today: `next_steps` text, which the tests compare without).

The reference is not lost: it is in git history, and a copy was archived at
`~/.local/share/server-overseer-archive/update-clean-py-3.0.0a1-reference.tar.gz` on the owner's laptop.
