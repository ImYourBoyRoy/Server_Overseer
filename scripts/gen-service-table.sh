#!/bin/bash
# Regenerate the snapshot of the service manager's capability and wording tables that the app imports.
# The Rust test `snapshot_is_current` (crates/overseer-proto/tests/service_parity.rs) fails when the committed file differs.
set -eu
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
mkdir -p app/src/lib/generated
cargo run --quiet -p overseer-proto --example dump_service_table > app/src/lib/generated/service-table.json
echo "wrote app/src/lib/generated/service-table.json"
