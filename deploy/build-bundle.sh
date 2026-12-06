#!/bin/bash
# Build the static x86_64 Linux bundle: three binaries, unit templates, scripts and checksums, in dist/. No Python and no
# update-clean in it. Uses cargo-zigbuild when installed, otherwise plain cargo (the musl target links without zig).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET=x86_64-unknown-linux-musl
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)"
OUT="$ROOT/dist/overseer-$VERSION-$TARGET"
cd "$ROOT"
if command -v cargo-zigbuild >/dev/null 2>&1; then BUILD=(cargo zigbuild); else BUILD=(cargo build); fi
"${BUILD[@]}" --release --target "$TARGET" -p overseer-exec -p overseerd -p overseer
BIN="${CARGO_TARGET_DIR:-$ROOT/target}/$TARGET/release"
rm -rf "$OUT"; mkdir -p "$OUT"
cp "$BIN/overseer-exec" "$BIN/overseerd" "$BIN/overseer" "$OUT/"
mkdir -p "$OUT/policy"
if [ -f config/fleet.policy ]; then cp config/fleet.policy "$OUT/policy/fleet.policy"; else cp config/fleet.policy.example "$OUT/policy/fleet.policy"; fi
cp deploy/overseer-exec.service.in deploy/overseerd.service.in deploy/install.sh deploy/uninstall.sh deploy/README.md "$OUT/"
( cd "$OUT" && sha256sum overseer-exec overseerd overseer overseer-exec.service.in overseerd.service.in install.sh uninstall.sh README.md policy/fleet.policy > SHA256SUMS )
# Sign the checksum list when a release key exists (the private key stays in your own config folder, never in this
# repository). The app pins the matching public key and refuses a bundle that does not verify.
KEY="${OVERSEER_SIGNING_KEY:-${XDG_CONFIG_HOME:-$HOME/.config}/overseer/signing/release_ed25519}"
if [ -z "${OVERSEER_NO_SIGN:-}" ] && [ -f "$KEY" ]; then
  ( cd "$OUT" && ssh-keygen -Y sign -q -n overseer-bundle -f "$KEY" SHA256SUMS )
  SIGNERS="$(mktemp)"; trap 'rm -f "$SIGNERS"' EXIT
  echo "overseer-release namespaces=\"overseer-bundle\" $(cut -d' ' -f1,2 "$KEY.pub")" > "$SIGNERS"
  ssh-keygen -Y verify -f "$SIGNERS" -I overseer-release -n overseer-bundle -s "$OUT/SHA256SUMS.sig" < "$OUT/SHA256SUMS" >/dev/null
  echo "signed: SHA256SUMS.sig verified against $KEY.pub" >&2
else
  echo "not signed (no key at $KEY, or OVERSEER_NO_SIGN is set)" >&2
fi
echo "$OUT"
