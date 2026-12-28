#!/bin/sh
# unified v0.1 — strict release verification (publish gate).
#
# release/verify-release.sh is intentionally lenient for local checks:
# a missing Windows setup, missing SBOM, unknown stray files or an
# uninspected zip are WARNs there. Publishing must not ship on warnings,
# so this wrapper is strict: it requires the complete publish asset set,
# exact tarball contents (including webchat/), no extra files, and fails
# if verify-release.sh reports any WARN or FAIL.
#
# Usage: packaging/verify-strict.sh [--version v0.1] DIST_DIR
set -eu

VERSION="v0.1"
DIST_DIR=""
while [ $# -gt 0 ]; do
    case "$1" in
        --version) shift; [ $# -gt 0 ] || { echo "verify-strict: --version needs a value" >&2; exit 2; }; VERSION=$1 ;;
        --version=*) VERSION=${1#--version=} ;;
        -h|--help) echo "Usage: packaging/verify-strict.sh [--version v0.1] DIST_DIR"; exit 0 ;;
        -*) echo "verify-strict: unknown option: $1" >&2; exit 2 ;;
        *) [ -z "$DIST_DIR" ] || { echo "verify-strict: only one DIST_DIR" >&2; exit 2; }; DIST_DIR=$1 ;;
    esac
    shift
done
[ -n "$DIST_DIR" ] || { echo "verify-strict: DIST_DIR is required" >&2; exit 2; }
case "$VERSION" in
    v[0-9]*.[0-9]*) case "${VERSION#v}" in *.*.*|*[!0-9.]*) echo "verify-strict: version must be two numbers: $VERSION" >&2; exit 2 ;; esac ;;
    *) echo "verify-strict: version must be two numbers: $VERSION" >&2; exit 2 ;;
esac
[ -d "$DIST_DIR" ] || { echo "verify-strict: FAIL no such directory: $DIST_DIR" >&2; exit 1; }
DIST_DIR=$(CDPATH= cd -- "$DIST_DIR" && pwd)
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(dirname -- "$SCRIPT_DIR")

fail() { echo "verify-strict: FAIL $*" >&2; exit 1; }

# verify-release.sh extracts the tarball under $TMPDIR; /tmp is often a
# small tmpfs and extraction of the full binary fails there. Stage temp
# files under target/ (same filesystem as the checkout) instead.
mkdir -p "$REPO_DIR/target"
VERIFY_TMP=$(mktemp -d "$REPO_DIR/target/verify-strict.XXXXXX")
trap 'rm -rf "$VERIFY_TMP"' EXIT INT TERM
TMPDIR="$VERIFY_TMP"
export TMPDIR

LINUX="unified-$VERSION-linux-x86_64.tar.gz"
WINDOWS="unified-$VERSION-windows-x86_64-setup.exe"
SBOM="unified-$VERSION-sbom.cdx.json"

# Exact publish asset set: nothing missing, nothing extra.
for f in "$LINUX" "$LINUX.sha256" "$WINDOWS" "$SBOM" "SHA256SUMS.txt"; do
    [ -s "$DIST_DIR/$f" ] || fail "required publish asset missing or empty: $f"
done
for f in "$DIST_DIR"/* "$DIST_DIR"/.[!.]*; do
    [ -e "$f" ] || continue
    case "$(basename -- "$f")" in
        "$LINUX"|"$LINUX.sha256"|"$WINDOWS"|"$SBOM"|"SHA256SUMS.txt") ;;
        *) fail "unexpected file in publish directory: $(basename -- "$f")" ;;
    esac
done
echo "verify-strict: exact publish asset set present"

# Tarball contents exactly: binary, installer, licences, webchat/.
TOP="unified-$VERSION-linux-x86_64"
LISTING=$(tar -tzf "$DIST_DIR/$LINUX") || fail "tarball unreadable"
for req in unified install.sh uninstall.sh README.md LICENSE-MIT \
           LICENSE-APACHE THIRD-PARTY-NOTICES.md OFL.txt \
           webchat/index.html webchat/style.css webchat/logic.js \
           webchat/app.js webchat/README.md; do
    printf '%s\n' "$LISTING" | grep -qxF "$TOP/$req" \
        || fail "tarball missing required file: $TOP/$req"
done
# No symlinks/hardlinks/devices/fifos, no traversal, no absolute paths.
TYPES=$(tar -tvzf "$DIST_DIR/$LINUX" | cut -c1 | LC_ALL=C sort -u | tr -d '\n')
case "$TYPES" in *[!d-]*) fail "tarball contains non-regular entries (types: $TYPES)" ;; esac
printf '%s\n' "$LISTING" | grep -Eq '^/|(^|/)\.\.(/|$)' \
    && fail "tarball contains absolute/traversal paths" || true
echo "verify-strict: tarball contents complete and safe (webchat included)"

# Checksums cover exactly the artifacts and verify.
sh "$REPO_DIR/release/make-checksums.sh" --check "$DIST_DIR" >/dev/null \
    || fail "SHA256SUMS.txt does not verify / does not cover exactly the artifacts"
(cd "$DIST_DIR" && sha256sum -c "$LINUX.sha256" >/dev/null 2>&1) \
    || fail "per-file sidecar $LINUX.sha256 does not verify"

# English only is enforced by verify-release.sh below (it runs
# english-gate.py over the publish directory); require python3 so that
# check can never degrade to a warning under strict rules.
command -v python3 >/dev/null 2>&1 || fail "python3 required for english-gate"
[ -f "$REPO_DIR/scripts/english-gate.py" ] || fail "english-gate.py missing"

# The lenient verifier must report zero warnings under strict rules.
OUT=$(sh "$REPO_DIR/release/verify-release.sh" --version "$VERSION" "$DIST_DIR" 2>&1) || {
    printf '%s\n' "$OUT" >&2
    fail "verify-release.sh failed"
}
printf '%s\n' "$OUT"
if printf '%s\n' "$OUT" | grep -q '^WARN'; then
    fail "verify-release.sh reported warnings; strict publish refuses warnings"
fi
echo "verify-strict: PASS $VERSION publish assets complete, checksummed, English only, zero warnings"
