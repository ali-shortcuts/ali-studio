#!/usr/bin/env bash
# Wave 11 lane 2 live proof: script -> template scenes -> real local
# TTS (ffmpeg flite here) -> burned captions + soft track -> MP4,
# with a no-burn twin for native frame-diff verification, gallery
# previews, asset dedup/tag/search, and pollable queue progress.
# Evidence: ../../evidence/wave11-studio/
# The proof harness compiles the exact shipped studio modules
# standalone (serde-only deps); the same modules also build inside
# unified-media: cargo test -p unified-media
set -euo pipefail
cd "$(dirname "$0")"
ROOT="$(cd ../.. && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=2
export CARGO_TARGET_DIR="$ROOT/target/wave11-studio"
(cd proof && cargo run --offline)
echo "=== evidence/wave11-studio ==="
ls -la "$ROOT/evidence/wave11-studio" "$ROOT/evidence/wave11-studio/frames" "$ROOT/evidence/wave11-studio/previews"
