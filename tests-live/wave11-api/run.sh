#!/bin/sh
# Wave 11 lane 4 live proof: build + serve + curl every /api/v1 endpoint.
set -eu
cd "$(dirname "$0")"
exec python3 run.py "$@"
