#!/usr/bin/env bash
# Wave 10 lane 9R live proof: native Rust studio pipeline renders real
# MP4s (16:9 YouTube + 9:16 Shorts + 1:1 square) via ffmpeg, with
# ffprobe evidence written to out/ffprobe.txt by the proof driver.
# The proof harness compiles the exact shipped studio modules standalone
# (serde-only deps); the same modules also build inside unified-media:
#   cargo test -p unified-media studio_
# Builds are capped (2 jobs) and use a subdir of the workspace target
# directory (avoids the shared target lock held by parallel lanes).
set -euo pipefail
cd "$(dirname "$0")"
ROOT="$(cd ../.. && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=2
export CARGO_TARGET_DIR="$ROOT/target/wave10-studio"
(cd proof && cargo test --offline -- --nocapture)
(cd proof && cargo run --offline)
echo "=== out/ffprobe.txt ==="
cat out/ffprobe.txt
ls -la out/
