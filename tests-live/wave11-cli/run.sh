#!/bin/sh
# Wave-11 CLI parity probe: no build (other lanes may be mid-edit);
# uses target/release/unified, target/debug/unified, or $UNIFIED_BIN.
# Extra args pass through, e.g. ./run.sh --strict
set -eu
cd "$(dirname "$0")"
exec python3 probe.py "$@"
