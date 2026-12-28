#!/bin/sh
# unified v0.1 — installer audit: install to a temp prefix from a tarball,
# run doctor / gateway / MCP from the installed location, seed runtime
# residue (logs, settings, cache, monitor) inside the owned tree, then
# uninstall and verify zero residue and foreign files preserved.
#
# Usage: packaging/audit-install.sh [TARBALL]
#   TARBALL  default: dist/unified-v0.1-linux-x86_64.tar.gz
#            dry-run: packaging/audit-install.sh dist-next/unified-v0.1-linux-x86_64.tar.gz
#
# Documented flow is audited as PASS/FAIL (UNIFIED_HOME set to the owned
# data dir, as install.sh instructs). A no-UNIFIED_HOME probe from a clean
# working directory is reported as a WARN if it leaves .unified/ behind:
# the binary does not auto-discover the installed config, so that residue
# can only be fixed in crates/ (exe-relative config/data discovery).
set -eu

VERSION="v0.1"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(dirname -- "$SCRIPT_DIR")
TARBALL=${1:-"$REPO_DIR/dist/unified-$VERSION-linux-x86_64.tar.gz"}
case "$TARBALL" in /*) ;; *) TARBALL="$PWD/$TARBALL" ;; esac
[ -f "$TARBALL" ] || { echo "audit: tarball not found: $TARBALL" >&2; exit 1; }
TEST_PORT=${AUDIT_PORT:-18788}

mkdir -p "$REPO_DIR/target"
WORK=$(mktemp -d "$REPO_DIR/target/unified-audit.XXXXXX")
SERVER_PID=""
cleanup() {
    [ -n "$SERVER_PID" ] && kill "$SERVER_PID" 2>/dev/null || true
    rm -rf "$WORK"
}
trap cleanup EXIT INT TERM
fail() { echo "FAIL: $*" >&2; exit 1; }

echo "audit: $TARBALL"
tar -tzf "$TARBALL" | sed 's/^/  /'
mkdir -p "$WORK/extract"
tar -xzf "$TARBALL" -C "$WORK/extract"
PKG_DIR="$WORK/extract/unified-$VERSION-linux-x86_64"
[ -x "$PKG_DIR/install.sh" ] && [ -x "$PKG_DIR/unified" ] || fail "tarball layout wrong"
for f in index.html style.css logic.js app.js README.md; do
    [ -f "$PKG_DIR/webchat/$f" ] || fail "tarball omits webchat/$f"
done

# --- A: fresh prefix, full run, complete uninstall -----------------------
PREFIX="$WORK/prefix"
APP_DIR="$PREFIX/share/unified"
sh "$PKG_DIR/install.sh" --prefix="$PREFIX" > "$WORK/install.log"
[ -x "$PREFIX/bin/unified" ] || fail "binary not installed"
[ -f "$APP_DIR/webchat/index.html" ] || fail "webchat not installed"
grep -q "\"data_dir\": \"$APP_DIR/data\"" "$APP_DIR/config/unified.json" \
    || fail "installed config does not pin data_dir inside owned tree"
export UNIFIED_HOME="$APP_DIR/data"

"$PREFIX/bin/unified" doctor --json --config="$APP_DIR/config/unified.json" \
    > "$WORK/doctor.json" || true
python3 - "$WORK/doctor.json" <<'PY' || fail "doctor reported failures"
import collections, json, sys
d = json.load(open(sys.argv[1])); c = collections.Counter(x["status"] for x in d["checks"])
print(f"  doctor: {len(d['checks'])} checks, " + ", ".join(f"{k}={c[k]}" for k in sorted(c)))
assert c.get("fail", 0) == 0
PY

sed "s/8787/$TEST_PORT/" "$APP_DIR/config/unified.json" > "$WORK/test-config.json"
"$PREFIX/bin/unified" serve --config="$WORK/test-config.json" > "$WORK/serve.log" 2>&1 &
SERVER_PID=$!
HEALTH=""; i=0
while [ $i -lt 50 ]; do
    HEALTH=$(curl -fsS "http://127.0.0.1:$TEST_PORT/health" 2>/dev/null) && break
    i=$((i + 1)); sleep 0.2
done
[ -n "$HEALTH" ] || fail "gateway /health did not answer"
echo "  gateway /health: $HEALTH"
echo "  gateway /v1/models: $(curl -fsS "http://127.0.0.1:$TEST_PORT/v1/models")"
kill "$SERVER_PID"; wait "$SERVER_PID" 2>/dev/null || true; SERVER_PID=""

printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
    '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_remember","arguments":{"category":"audit","text":"installer audit","source":"audit"}}}' \
    | "$PREFIX/bin/unified" mcp > "$WORK/mcp.out"
python3 - "$WORK/mcp.out" <<'PY' || fail "MCP check failed"
import json, sys
m = {x["id"]: x["result"] for x in (json.loads(l) for l in open(sys.argv[1]) if l.strip())}
print(f"  mcp: {m[1]['serverInfo']} tools={len(m[2]['tools'])}")
assert m[1]["serverInfo"]["version"] == "0.1" and len(m[2]["tools"]) > 0
PY

# Seed every kind of runtime residue inside the owned tree.
mkdir -p "$APP_DIR/data/logs" "$APP_DIR/data/cache" "$APP_DIR/data/one-browser/profile"
printf 'log\n'    > "$APP_DIR/data/logs/unified.log"
printf 'cache\n'  > "$APP_DIR/data/cache/entry.bin"
printf 'prof\n'   > "$APP_DIR/data/one-browser/profile/prefs"
printf 'set\n'    > "$APP_DIR/config/settings.json"
[ -f "$APP_DIR/data/bugs.jsonl" ] || printf '{}\n' > "$APP_DIR/data/bugs.jsonl"
echo "  seeded logs/cache/profile/settings/monitor inside owned tree"

sh "$APP_DIR/uninstall.sh" --yes > "$WORK/uninstall.log"
[ ! -e "$PREFIX" ] || fail "prefix remains after uninstall: $(find "$PREFIX" | head)"
echo "PASS A: doctor+gateway+MCP from installed location; uninstall left zero residue"

# --- B: shared prefix, foreign files preserved ---------------------------
PREFIX2="$WORK/shared"
mkdir -p "$PREFIX2/bin" "$PREFIX2/share/other"
printf 'foreign\n' > "$PREFIX2/bin/other-tool"
printf 'foreign\n' > "$PREFIX2/share/other/file.txt"
sh "$PKG_DIR/install.sh" --prefix="$PREFIX2" > /dev/null
UNIFIED_HOME="$PREFIX2/share/unified/data" \
    "$PREFIX2/share/unified/uninstall.sh" --yes > /dev/null
[ -f "$PREFIX2/bin/other-tool" ] && [ -f "$PREFIX2/share/other/file.txt" ] \
    || fail "foreign files deleted"
[ ! -e "$PREFIX2/bin/unified" ] && [ ! -e "$PREFIX2/share/unified" ] \
    || fail "unified residue in shared prefix"
echo "PASS B: foreign files/dirs preserved, unified fully removed"

# --- C: probe without UNIFIED_HOME (known crates/ gap, warn only) --------
PREFIX3="$WORK/probe-prefix"; CWD3="$WORK/probe-cwd"; mkdir -p "$CWD3"
sh "$PKG_DIR/install.sh" --prefix="$PREFIX3" > /dev/null
(cd "$CWD3" && env -u UNIFIED_HOME "$PREFIX3/bin/unified" doctor --json \
    --config="$PREFIX3/share/unified/config/unified.json" > /dev/null 2>&1) || true
if [ -e "$CWD3/.unified" ]; then
    echo "WARN C: doctor with installed config left .unified/ in CWD — Memory::new()"
    echo "        (crates/orchestration) and the global bug monitor (crates/core)"
    echo "        ignore config data_dir and eagerly create \$UNIFIED_HOME or .unified/."
else
    echo "PASS C: doctor with installed config, no UNIFIED_HOME, left no CWD residue"
fi
(cd "$CWD3" && env -u UNIFIED_HOME "$PREFIX3/bin/unified" chat hello > /dev/null 2>&1) || true
if [ -e "$CWD3/.unified" ]; then
    echo "WARN C: bare 'unified chat' (no --config/UNIFIED_HOME) created .unified/ in CWD;"
    echo "        installed config is not auto-discovered — fix belongs in crates/"
    echo "        (exe-relative ../share/unified/config + data discovery)."
else
    echo "PASS C: bare 'unified chat' left no CWD residue"
fi
UNIFIED_HOME="$PREFIX3/share/unified/data" \
    "$PREFIX3/share/unified/uninstall.sh" --yes > /dev/null
[ ! -e "$PREFIX3" ] || fail "probe prefix remains after uninstall"

echo "AUDIT PASS for unified $VERSION (warnings above, if any, are crates/ gaps)"
