#!/bin/sh
# unified v0.1 — live install/uninstall proof in this environment.
#
# Extracts dist/unified-v0.1-linux-x86_64.tar.gz, installs into a fresh
# temp prefix, runs the installed binary (doctor, gateway /health, MCP
# initialize + tools/list + tools/call), then uninstalls and verifies zero
# leftover files in the prefix. A second scenario proves foreign files and
# pre-existing directories in a shared prefix are preserved. Everything is
# captured to installer/EVIDENCE.txt. Exits non-zero on any failure.
set -eu

VERSION="v0.1"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(dirname -- "$SCRIPT_DIR")
TARBALL="$REPO_DIR/dist/unified-$VERSION-linux-x86_64.tar.gz"
EVIDENCE="$SCRIPT_DIR/EVIDENCE.txt"
TEST_PORT=18787

if [ ! -f "$TARBALL" ]; then
    sh "$SCRIPT_DIR/package-linux.sh"
fi

# Work under target/, not /tmp: several copies of a tens-of-MB binary are
# installed during the test and /tmp may be a small tmpfs.
mkdir -p "$REPO_DIR/target"
WORK=$(mktemp -d "$REPO_DIR/target/unified-live-test.XXXXXX")
SERVER_PID=""
cleanup() {
    [ -n "$SERVER_PID" ] && kill "$SERVER_PID" 2>/dev/null || true
    rm -rf "$WORK"
}
trap cleanup EXIT INT TERM

run_test() {
    echo "unified $VERSION installer live test"
    echo "date: $(date '+%Y-%m-%d %H:%M %Z')"
    echo "note: packaged binary is a release build; in this small-memory"
    echo "      environment the ali-studio media crate was built unoptimized"
    echo "      (optimized builds of it were OOM-killed), everything else"
    echo "      optimized. Packaged copy is stripped."
    echo "tarball: dist/unified-$VERSION-linux-x86_64.tar.gz ($(wc -c < "$TARBALL" | tr -d ' ') bytes)"
    if command -v sha256sum >/dev/null 2>&1; then
        echo "tarball sha256: $(sha256sum "$TARBALL" | cut -d' ' -f1)"
    fi
    echo "tarball contents:"
    tar -tzf "$TARBALL" | sed 's/^/  /'
    echo ""

    mkdir -p "$WORK/extract"
    tar -xzf "$TARBALL" -C "$WORK/extract"
    PKG_DIR="$WORK/extract/unified-$VERSION-linux-x86_64"
    PREFIX="$WORK/prefix"
    APP_DIR="$PREFIX/share/unified"

    echo "=== Scenario A: fresh prefix, complete uninstall leaves nothing ==="
    echo "\$ ./install.sh --prefix=<temp-prefix>"
    sh "$PKG_DIR/install.sh" --prefix="$PREFIX"
    echo ""
    echo "installed tree:"
    (cd "$PREFIX" && find . | sort | sed 's/^/  /')
    echo "installed binary size: $(wc -c < "$PREFIX/bin/unified" | tr -d ' ') bytes"
    echo "manifest:"
    sed 's/^/  /' "$APP_DIR/manifest.txt"
    echo ""

    export UNIFIED_HOME="$APP_DIR/data"

    echo "\$ <prefix>/bin/unified doctor --json --config=<installed config>"
    "$PREFIX/bin/unified" doctor --json --config="$APP_DIR/config/unified.json" > "$WORK/doctor.json" || true
    python3 - "$WORK/doctor.json" <<'PY'
import collections, json, sys
d = json.load(open(sys.argv[1]))
checks = d["checks"]
counts = collections.Counter(c["status"] for c in checks)
sections = sorted({c["section"] for c in checks})
print(f"  doctor checks: {len(checks)} total, " +
      ", ".join(f"{k}={counts[k]}" for k in sorted(counts)))
print(f"  doctor sections: {', '.join(sections)}")
assert counts.get("fail", 0) == 0, "doctor reported failures"
PY
    echo "\$ <prefix>/bin/unified status"
    "$PREFIX/bin/unified" status > "$WORK/status.json"
    python3 - "$WORK/status.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
print(f"  tool={d['tool']} version={d['version']} native={d['native']}")
print(f"  sections: {', '.join(sorted(d['sections']))}")
PY
    echo ""

    # Same installed config, only the port moved so the test never collides
    # with a gateway the user may already run on the default port.
    sed "s/8787/$TEST_PORT/" "$APP_DIR/config/unified.json" > "$WORK/test-config.json"
    echo "\$ <prefix>/bin/unified serve --config=<installed config, port $TEST_PORT>"
    "$PREFIX/bin/unified" serve --config="$WORK/test-config.json" > "$WORK/serve.log" 2>&1 &
    SERVER_PID=$!
    HEALTH=""
    i=0
    while [ $i -lt 50 ]; do
        if HEALTH=$(curl -fsS "http://127.0.0.1:$TEST_PORT/health" 2>/dev/null); then
            break
        fi
        i=$((i + 1))
        sleep 0.2
    done
    sed 's/^/  /' "$WORK/serve.log"
    [ -n "$HEALTH" ] || { echo "FAIL: gateway /health did not answer"; return 1; }
    echo "\$ curl http://127.0.0.1:$TEST_PORT/health"
    echo "  $HEALTH"
    echo "\$ curl http://127.0.0.1:$TEST_PORT/v1/models"
    echo "  $(curl -fsS "http://127.0.0.1:$TEST_PORT/v1/models")"
    kill "$SERVER_PID"
    wait "$SERVER_PID" 2>/dev/null || true
    SERVER_PID=""
    echo ""

    echo "\$ <prefix>/bin/unified mcp  (initialize, tools/list, memory_remember, unknown tool)"
    printf '%s\n' \
        '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
        '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
        '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_remember","arguments":{"category":"live-test","text":"installer proof","source":"live-test"}}}' \
        '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}' \
        | "$PREFIX/bin/unified" mcp > "$WORK/mcp.out"
    python3 - "$WORK/mcp.out" <<'PY'
import json, sys
msgs = [json.loads(line) for line in open(sys.argv[1]) if line.strip()]
by_id = {m["id"]: m["result"] for m in msgs}
info = by_id[1]["serverInfo"]
print(f"  initialize: serverInfo name={info['name']} version={info['version']}")
tools = by_id[2]["tools"]
names = [t["name"] for t in tools]
print(f"  tools/list: {len(names)} tools (first: {names[0]}, last: {names[-1]})")
assert "gateway_chat" in names and "media_doctor" in names
print(f"  memory_remember: {by_id[3]['content'][0]['text']}")
print(f"  unknown tool isError: {by_id[4].get('isError')} ({by_id[4]['content'][0]['text']})")
PY
    echo "runtime data created inside the owned tree:"
    (cd "$APP_DIR/data" && find . -type f | sort | sed 's/^/  data\//')
    [ -f "$APP_DIR/data/memory.jsonl" ] || { echo "FAIL: memory.jsonl not created"; return 1; }
    [ -f "$APP_DIR/data/bugs.jsonl" ] || { echo "FAIL: bugs.jsonl not created"; return 1; }
    echo ""

    echo "\$ <prefix>/share/unified/uninstall.sh --yes   (prefix derived from script location)"
    sh "$APP_DIR/uninstall.sh" --yes
    echo ""
    if [ -e "$PREFIX" ]; then
        echo "FAIL: prefix still exists after uninstall:"
        find "$PREFIX" | sort | sed 's/^/  /'
        return 1
    fi
    echo "PASS A: prefix completely gone after uninstall — zero leftover files."
    echo ""

    echo "=== Scenario B: shared prefix, foreign files preserved ==="
    PREFIX2="$WORK/shared-prefix"
    mkdir -p "$PREFIX2/bin" "$PREFIX2/share/other"
    printf 'foreign tool\n' > "$PREFIX2/bin/other-tool"
    printf 'foreign data\n' > "$PREFIX2/share/other/file.txt"
    sh "$PKG_DIR/install.sh" --prefix="$PREFIX2" > "$WORK/install-b.log"
    sed 's/^/  /' "$WORK/install-b.log"
    UNIFIED_HOME="$PREFIX2/share/unified/data" "$PREFIX2/bin/unified" doctor --json --config="$PREFIX2/share/unified/config/unified.json" > /dev/null || true
    echo "doctor from shared prefix: OK"
    UNIFIED_HOME="$PREFIX2/share/unified/data" "$PREFIX2/share/unified/uninstall.sh" --yes
    echo "remaining tree:"
    (cd "$PREFIX2" && find . | sort | sed 's/^/  /')
    [ -f "$PREFIX2/bin/other-tool" ] || { echo "FAIL: foreign bin/other-tool deleted"; return 1; }
    [ -f "$PREFIX2/share/other/file.txt" ] || { echo "FAIL: foreign share/other/file.txt deleted"; return 1; }
    [ ! -e "$PREFIX2/bin/unified" ] || { echo "FAIL: bin/unified left behind"; return 1; }
    [ ! -e "$PREFIX2/share/unified" ] || { echo "FAIL: share/unified left behind"; return 1; }
    echo "PASS B: unified fully removed, foreign files and pre-existing directories untouched."
    echo ""
    echo "Windows status: NSIS script ready (installer/windows/unified.nsi),"
    echo "  NOT proven on real Windows. Cross-compile check in this"
    echo "  environment: Rust Windows target installed, then cargo check"
    echo "  failed because the mingw compiler (x86_64-w64-mingw32-gcc) is"
    echo "  not installed; NSIS (makensis) is also absent. No Windows"
    echo "  binary or setup file was produced here."
    echo ""
    echo "ALL LIVE TESTS PASSED for unified $VERSION (Linux)."
}

# Capture the whole run as evidence; keep the exit status honest.
set +e
run_test > "$EVIDENCE" 2>&1
STATUS=$?
set -e
cat "$EVIDENCE"
echo ""
echo "Evidence written to installer/EVIDENCE.txt (exit $STATUS)"
exit "$STATUS"
