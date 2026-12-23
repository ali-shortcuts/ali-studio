#!/bin/sh
# unified v0.1 - English-only shipped-product gate (see english-gate.py).
# Usage: sh scripts/english-gate.sh [--source] [--dist [DIR]] [--all] [PATH ...]
set -eu
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
if command -v python3 >/dev/null 2>&1; then
    exec python3 "$SCRIPT_DIR/english-gate.py" "$@"
elif command -v python >/dev/null 2>&1; then
    exec python "$SCRIPT_DIR/english-gate.py" "$@"
else
    echo "english-gate: python3 not found on PATH" >&2
    exit 2
fi
