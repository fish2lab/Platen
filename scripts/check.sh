#!/usr/bin/env bash
# Full local gate: lint, tests, release build, end-to-end CLI smoke test.
# Usage: ./scripts/check.sh   (needs test/ photos for real-photo tests and smoke)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

cargo clippy --workspace --all-targets -j18 -- -D warnings
cargo test --workspace -j18
cargo build --release -p platen-cli -j18
if [ -d test ]; then
  PLATEN_BIN=./target/release/platen ./scripts/smoke_test.sh
else
  echo "check: test/ missing, skipping smoke test"
fi
