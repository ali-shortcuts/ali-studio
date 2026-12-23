#!/bin/bash
# Wave-11 "go make a video" agent e2e proof: build (capped) + run + tee log.
# Fixture model only; no browser, no live provider. Renders a real MP4
# into evidence/wave11-agent-video/ via the shipped studio modules.
set -euo pipefail
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
# Build target stays under the lane directory, never /tmp.
export CARGO_TARGET_DIR="$ROOT/.target"
mkdir -p "$CARGO_TARGET_DIR"
cd "$ROOT"
set +e
cargo run --offline --manifest-path harness/Cargo.toml -- "$ROOT" 2>&1 | tee run.log
if grep -q "ALL CHECKS PASS" run.log; then
  exit 0
fi
exit 1
