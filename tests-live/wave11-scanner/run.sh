#!/bin/sh
# Wave-11 scanner probe: catalog accounting + wave11 Rust tests.
# Loopback/fixtures only; no external network, no third-party scanning.
set -eu
cd "$(dirname "$0")"
exec python3 probe.py "$@"
