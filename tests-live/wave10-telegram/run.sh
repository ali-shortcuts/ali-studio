#!/bin/sh
# Capped, offline, workspace target dir (never /tmp).
set -eu
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="$(cd ../.. && pwd)/target"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
python3 mock_bot_api.py
cargo test --offline --quiet
cargo run --offline --quiet
