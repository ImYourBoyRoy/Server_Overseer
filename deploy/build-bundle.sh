#!/bin/bash
# Build the static x86_64 Linux bundle: three binaries, units, scripts and checksums, in dist/.
# Needs cargo-zigbuild and zig on PATH (see docs/BUILD.md).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET=x86_64-unknown-linux-musl
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)"
OUT="$ROOT/dist/overseer-$VERSION-$TARGET"
cd "$ROOT"
cargo zigbuild --release --target "$TARGET" -p overseer-exec -p overseerd -p overseer
BIN="${CARGO_TARGET_DIR:-$ROOT/target}/$TARGET/release"
rm -rf "$OUT"; mkdir -p "$OUT"
cp "$BIN/overseer-exec" "$BIN/overseerd" "$BIN/overseer" "$OUT/"
mkdir -p "$OUT/engine" "$OUT/policy"
python3 reference/update-clean-py/scripts/build_pyz.py --output "$OUT/engine/update-clean" >/dev/null
if [ -f config/fleet.policy ]; then cp config/fleet.policy "$OUT/policy/fleet.policy"; else cp config/fleet.policy.example "$OUT/policy/fleet.policy"; fi
cp deploy/overseer-exec.service deploy/overseerd.service deploy/install.sh deploy/uninstall.sh deploy/README.md "$OUT/"
( cd "$OUT" && sha256sum overseer-exec overseerd overseer overseer-exec.service overseerd.service install.sh uninstall.sh README.md engine/update-clean policy/fleet.policy > SHA256SUMS )
echo "$OUT"
