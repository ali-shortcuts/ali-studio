#!/bin/bash
# Wave-14 orchestration live proof.
#
# 1. Real shipped binary (when present): dag-demo through the
#    gateway echo model, verifier criteria, skills count.
# 2. Orchestration example binary, twice (monitor-cycle repeat):
#    natural-language request -> plan -> sub-workflow DAG -> tool
#    execution -> transient-failure injection -> budget exhaustion
#    + checkpoint resume -> node retry / verifier repair ->
#    verified artifact -> per-node budget cap -> complete monitor
#    timeline validation. Scripted in-process model; no live
#    website/gateway model, browser, or Windows proof is claimed.
set -euo pipefail
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-1}
cd "$ROOT"
BIN=${UNIFIED_BIN:-"$ROOT/target/debug/unified"}
{
  if [ -x "$BIN" ]; then
    echo "== real binary: $BIN =="
    TMP_HOME=$(mktemp -d)
    UNIFIED_HOME="$TMP_HOME" timeout 60 "$BIN" dag-demo
    UNIFIED_HOME="$TMP_HOME" timeout 60 "$BIN" verify \
      --criteria="contains:VERIFIED;min_len:5;no_secrets" "report VERIFIED"
    UNIFIED_HOME="$TMP_HOME" timeout 60 "$BIN" skills count | head -n 5
    rm -rf "$TMP_HOME"
  else
    echo "== real binary not present at $BIN (skipped; set UNIFIED_BIN) =="
  fi
  echo "== wave14_live run 1 =="
  cargo run --offline -p unified-orchestration --example wave14_live
  echo "== wave14_live run 2 (monitor-cycle repeat) =="
  cargo run --offline -p unified-orchestration --example wave14_live
} 2>&1 | tee tests-live/orchestration-wave14/evidence.log
grep -q "wave14_live: all scenarios passed" tests-live/orchestration-wave14/evidence.log
