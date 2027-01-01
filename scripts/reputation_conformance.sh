#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
unset POR_REGENERATE_REPUTATION
cargo +nightly-2026-02-09 test --locked -p cordial-por --test reputation_fixtures
(
  cd lean
  lake build reputation_replay
  .lake/build/bin/reputation_replay
)
python3 scripts/tests/test_reputation_replay.py
