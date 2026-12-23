#!/bin/sh
# Capped, offline, workspace target dir (never /tmp). Runs the mock
# proof twice against the same journal: run 2 must change nothing.
set -eu
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(cd ../.. && pwd)/target}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
# Fake credentials through the production env route only; never printed.
export UNIFIED_TELEGRAM_BOT_TOKEN="123456789:AAEexampleTokenValue_1234567890abc"
export UNIFIED_TELEGRAM_WEBHOOK_SECRET="wave11-mock-webhook-secret"
rm -rf out/state out/evidence.json out/evidence-repeat.json out/monitor-events.json
cargo run --offline --quiet
cargo run --offline --quiet
echo "ALL PASS wave11-telegram (first + repeat run)"
