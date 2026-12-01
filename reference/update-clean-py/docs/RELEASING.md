# Releasing

Checklist for cutting a release. Nothing here is automated yet.

1. **CI is green** on `main`: the Python 3.8-3.13 test matrix, `ruff`, and the zipapp build.
2. **Rehearse an apply run on a disposable host** (a throwaway VM or container with `apt`):
   interactive, then `--yes`, then with a policy that blocks the plan. Compare `--plan` with
   what the run actually did. The unit and stub-host tests prove the orchestration, not apt's
   real behaviour, so this step is not optional for a release that is not marked alpha.
3. **Update** `CHANGELOG.md` (move "unreleased" under the new version) and `__version__` in
   `src/update_clean/__init__.py`.
4. **Regenerate the screenshots** if the display changed: `make screenshots`. Review
   `docs/assets/*.txt` in the diff.
5. **Build and checksum**: `make check` builds `dist/update-clean` reproducibly; publish its
   `sha256` with the release.
6. **Tag** `vX.Y.Z` and attach `dist/update-clean` and the checksum to the release.
7. Skim `README.md`, `docs/` and `examples/` for host names or details that should not be public.
