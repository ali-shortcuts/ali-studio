#!/bin/sh
# Wave 11 lane 19 live check: unit tests + before/after eval report.
set -eu
export PATH="$HOME/.cargo/bin:$PATH"
cd "$(dirname "$0")/../../crates/agent-training"
CARGO_BUILD_JOBS=2 cargo test
CARGO_BUILD_JOBS=2 cargo run --quiet --example eval_report
