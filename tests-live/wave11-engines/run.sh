#!/usr/bin/env bash
# Wave 11 lane 17 live proof: engine detection + every FFmpeg job on
# generated media (ffprobe-verified), Blender render only if a
# blender binary exists (otherwise script proof + UNPROVEN label).
set -euo pipefail
cd "$(dirname "$0")/../.."
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=2
mkdir -p evidence/wave11-engines

echo "== detection =="
cargo run --offline --quiet --manifest-path crates/engines/Cargo.toml \
  --bin engines_probe -- --json | tee evidence/wave11-engines/detection.json

echo "== unit tests =="
cargo test --offline --manifest-path crates/engines/Cargo.toml 2>&1 \
  | tee evidence/wave11-engines/unit-tests.log

echo "== live jobs =="
cargo test --offline --manifest-path crates/engines/Cargo.toml \
  --test live_ffmpeg -- --ignored --nocapture 2>&1 \
  | tee evidence/wave11-engines/live-tests.log

echo "== done; evidence in evidence/wave11-engines/ =="
ls -la evidence/wave11-engines/
