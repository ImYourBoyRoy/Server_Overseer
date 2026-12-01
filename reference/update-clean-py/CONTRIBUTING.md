# Contributing

```bash
make test       # must pass; no dependencies needed
make compat     # syntax must stay valid for Python 3.8
make lint       # ruff (optional locally, required in CI)
```

Ground rules:

- **Standard library only.** No runtime dependencies, ever; this runs as root on servers.
- **Inspect with `capture`, change with `mutate`.** Anything that alters the system goes through
  `Runner.mutate`, so plan mode can refuse it. Never call `subprocess` directly from the engine.
- **Test behaviour with the scripted `FakeRunner`** (`tests/support.py`). It fails on
  unscripted commands on purpose; script the commands your change needs.
- **Exit codes and the `--plan --json` schema are public API.** Changing either needs a
  CHANGELOG entry and, for the schema, a `schema_version` bump.
- **Fix bugs with a regression test first.**
- Keep examples and tests free of real host names, addresses, and credentials.
- **All output goes through `Ui` and `render.py`.** Never print raw escape codes or glyphs, so the
  plain, ASCII and coloured views stay in step. A display change needs a test, and
  `make screenshots` to refresh `docs/assets/`; review the `docs/assets/*.txt` diff.

## Licensing

update-clean is licensed under the [Apache License 2.0](LICENSE). By submitting a contribution you
agree it is licensed under the same terms (section 5 of the license). Every Python file starts
with `# SPDX-License-Identifier: Apache-2.0`; a test enforces it.
