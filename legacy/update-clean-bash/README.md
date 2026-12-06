# update-clean 2.5.0 (Bash): the manual-run copy

This is the owner's plain Bash `update-clean`, version **2.5.0**, kept here as a tracked file so it is never lost and can be
copied to a host to run by hand from time to time. It is **not** part of Server Overseer: the Rust tool does not call it, does not
need it, and the bundle and installer do not ship it. Server Overseer is meant to do every one of its tasks better than this
script did (see `docs/UPDATE_CLEAN_PARITY.md`).

- Copied byte for byte from the owner's `Server_Manager/tools/update-clean/update-clean` on 2026-12-06. `SHA256SUMS` records the hash:
  check it with `sha256sum -c SHA256SUMS`.
- The installed copy on the owner's laptop was 2.4.0 (older) at that time; this 2.5.0 is the one to push out.
- `README.upstream.md` is the script's own README, with its host-by-host deployment details replaced by neutral wording (this repository is meant to be published; real host names stay in the owner's Server_Manager repository).
- It stays the owner's: change it only when the owner asks, and record the new version and hash here.
- Deploying it to a host is a host change: it follows `Server_Manager` rule 11 (explicit authorisation, never silent).
