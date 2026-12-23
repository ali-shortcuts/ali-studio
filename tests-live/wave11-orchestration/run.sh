#!/bin/bash
# Wave-11 orchestration live proof: bounded loop, conditional
# branch, budget total across resume, checkpoint corruption
# recovery, exactly-once dispatch conflict. MockProvider only;
# no browser, no live provider. Run twice (monitor cycle): the
# harness uses fresh temp state each run and must pass identically.
set -euo pipefail
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
export CARGO_TARGET_DIR="$ROOT/tests-live/wave11-orchestration/.target"
cd "$ROOT"
{
  echo "== run 1 =="
  cargo run --offline -p unified-orchestration --example wave11_live
  echo "== run 2 (monitor-cycle repeat) =="
  cargo run --offline -p unified-orchestration --example wave11_live
} 2>&1 | tee tests-live/wave11-orchestration/evidence.log
grep -q "wave11_live: all scenarios passed" tests-live/wave11-orchestration/evidence.log
