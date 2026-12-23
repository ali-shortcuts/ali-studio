#!/bin/sh
# Live fault-injection run: build (capped) + harness. Extra args pass
# through, e.g. ./run.sh --long, ./run.sh --strict, ./run.sh --only breaker
set -eu
cd "$(dirname "$0")"
exec python3 harness.py --build "$@"
