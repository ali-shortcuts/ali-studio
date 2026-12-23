#!/bin/sh
# Wave 11 news live proof: adversarial local fixture feed server +
# labeled fa/ps/en clustering corpus. Offline, capped jobs.
set -eu
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="$(cd ../.. && pwd)/target"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
cargo run --offline --quiet
