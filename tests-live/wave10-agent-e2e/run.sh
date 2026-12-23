#!/bin/bash
# Wave-10 agent e2e proof: build (capped) + run + tee log.
# Fixture model only; no browser, no live provider.
set -euo pipefail
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
# Build target stays under the workspace (lane-owned), never /tmp.
export CARGO_TARGET_DIR="$ROOT/.target"
mkdir -p "$CARGO_TARGET_DIR"
cd "$ROOT"
set +e
cargo run --offline --manifest-path harness/Cargo.toml -- "$ROOT" 2>&1 | tee run.log
status=${PIPESTATUS:-}
# POSIX sh has no PIPESTATUS; re-derive from the log marker instead.
if grep -q "ALL CHECKS PASS" run.log; then
  exit 0
fi
exit 1
