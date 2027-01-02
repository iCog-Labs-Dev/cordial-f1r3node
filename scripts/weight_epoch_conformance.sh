#!/usr/bin/env bash
# Compare fresh Rust decisions and complete orders with the Lean model.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

CORDIAL_TRACE_STRICT=1 CORDIAL_TRACE_FILE="$work/trace.ndjson" \
  CORDIAL_EPOCH_CASES="$work/cases.json" \
  cargo test --locked -p cordial-por --features cordial-miners-core/trace \
    --test weight_epoch_replay -- --test-threads=1
(cd lean && lake exe weight_epoch_replay "$work/cases.json")
python3 scripts/tests/check_weight_epoch_replay.py "$work/cases.json"
