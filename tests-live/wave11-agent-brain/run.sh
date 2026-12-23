#!/usr/bin/env bash
# Wave 11 agent-brain live check: train the native brain, evaluate
# before/after on held-out phrasing, score the hand-written probe set,
# and demonstrate continuous learning (ungated vs gated vs replay).
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CRATE="$ROOT/crates/agent-brain"
OUT="$(dirname "$0")/results.txt"
WEIGHTS="$(mktemp -u /tmp/w11-agent-brain-XXXXXX.weights)"
cd "$CRATE"
{
  echo "== cargo test (crate) =="
  CARGO_BUILD_JOBS=2 cargo test -- --test-threads=2 2>&1 | tail -n 15
  echo
  echo "== train + before/after held-out eval =="
  CARGO_BUILD_JOBS=2 cargo build --release 2>&1 | tail -n 2
  ./target/release/agent-brain train "$WEIGHTS" 12
  echo
  echo "== probe set (novel hand-written phrasings) =="
  ./target/release/agent-brain probe "$WEIGHTS" "$ROOT/tests-live/wave11-agent-brain/probe.tsv"
  echo
  echo "== continuous learning demo =="
  ./target/release/agent-brain demo-online
  echo
  echo "== example prediction =="
  ./target/release/agent-brain predict "$WEIGHTS" \
    "Build an evidence bundle about a fraud account for official telegram reporting"
} | tee "$OUT"
rm -f "$WEIGHTS"
echo "results written to $OUT"
