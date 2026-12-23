#!/bin/sh
# Wave 11 monitor-cycle suite: fault injection vs ground truth,
# missing-event mutations, classification, leak adversaries, grouping.
set -eu
cd "$(dirname "$0")/../.."
export PATH="$HOME/.cargo/bin:$PATH"
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" cargo test -p unified-core monitor_faults
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" cargo test -p unified-core wave11
