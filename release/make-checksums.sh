#!/bin/sh
# unified v0.1 — generate or verify SHA256SUMS.txt for release artifacts.
#
# Usage:
#   release/make-checksums.sh [--check] [DIST_DIR]
#
#   (default)   Write DIST_DIR/SHA256SUMS.txt covering every release artifact
#               in DIST_DIR (sorted by name, "<sha256>  <basename>" lines,
#               compatible with `sha256sum -c` / `shasum -a 256 -c`).
#   --check     Verify only (read-only): SHA256SUMS.txt must exist, every
#               listed file must match its hash, and every artifact present
#               in DIST_DIR must be listed (no unlisted extras, no duplicates).
#   DIST_DIR    Defaults to <repo>/dist (the dist/ next to this script's
#               parent directory). Pass an explicit directory to test
#               against a staging/dummy directory.
#
# Artifacts are: *.tar.gz *.tgz *.zip *.exe *.msi *.dmg *.AppImage *.deb *.rpm
# and the CycloneDX SBOM *.cdx.json (release/make-sbom.py), so the combined
# SHA256SUMS.txt binds the SBOM to the packages it describes.
# SHA256SUMS.txt itself and per-file *.sha256 sidecars are NOT artifacts and
# are never listed (sidecars are cross-checked by verify-release.sh).
#
# Exit status: 0 = ok, 1 = verification/generation failure, 2 = usage error.
set -u

VERSION="v0.1"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(dirname -- "$SCRIPT_DIR")
DIST_DIR="$REPO_DIR/dist"
MODE=generate

usage() {
    cat <<EOF
unified $VERSION checksum tool
Usage: release/make-checksums.sh [--check] [DIST_DIR]
  (default)  generate DIST_DIR/SHA256SUMS.txt from the artifacts in DIST_DIR
  --check    verify DIST_DIR/SHA256SUMS.txt read-only (hashes + coverage)
  DIST_DIR   artifact directory (default: $REPO_DIR/dist)
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --check) MODE=check ;;
        -h|--help) usage; exit 0 ;;
        -*) echo "make-checksums: unknown option: $1" >&2; usage >&2; exit 2 ;;
        *)
            if [ "$DIST_DIR" != "$REPO_DIR/dist" ]; then
                echo "make-checksums: only one DIST_DIR may be given" >&2; exit 2
            fi
            DIST_DIR=$1 ;;
    esac
    shift
done

# --- hashing backend ---------------------------------------------------------
if command -v sha256sum >/dev/null 2>&1; then
    hash_file() { sha256sum -- "$1" | cut -d' ' -f1; }
    check_sums() { (cd "$DIST_DIR" && sha256sum -c --quiet SHA256SUMS.txt); }
elif command -v shasum >/dev/null 2>&1; then
    hash_file() { shasum -a 256 -- "$1" | cut -d' ' -f1; }
    check_sums() { (cd "$DIST_DIR" && shasum -a 256 -c SHA256SUMS.txt >/dev/null); }
else
    echo "make-checksums: FAIL neither sha256sum nor shasum found on PATH" >&2
    exit 1
fi

[ -d "$DIST_DIR" ] || {
    echo "make-checksums: FAIL artifact directory does not exist: $DIST_DIR" >&2
    exit 1
}
# Normalise to an absolute path so messages and cd's are unambiguous.
DIST_DIR=$(CDPATH= cd -- "$DIST_DIR" && pwd)
SUMS="$DIST_DIR/SHA256SUMS.txt"

# List artifact basenames in DIST_DIR, sorted. Empty output = no artifacts.
list_artifacts() {
    for f in "$DIST_DIR"/*.tar.gz "$DIST_DIR"/*.tgz "$DIST_DIR"/*.zip \
             "$DIST_DIR"/*.exe "$DIST_DIR"/*.msi "$DIST_DIR"/*.dmg \
             "$DIST_DIR"/*.AppImage "$DIST_DIR"/*.deb "$DIST_DIR"/*.rpm \
             "$DIST_DIR"/*.cdx.json; do
        [ -f "$f" ] || continue
        basename -- "$f"
    done | LC_ALL=C sort
}

ARTIFACTS=$(list_artifacts)
if [ -z "$ARTIFACTS" ]; then
    echo "make-checksums: FAIL no release artifacts found in $DIST_DIR" >&2
    echo "  expected e.g. unified-$VERSION-linux-x86_64.tar.gz" >&2
    echo "  (build it first: ./installer/package-linux.sh)" >&2
    exit 1
fi

if [ "$MODE" = generate ]; then
    TMP=$(mktemp "$DIST_DIR/.SHA256SUMS.txt.tmp.XXXXXX") || exit 1
    trap 'rm -f "$TMP"' EXIT INT TERM
    # Header is a comment only; sha256sum -c ignores '#' lines? No — GNU
    # sha256sum treats them as malformed unless --ignore-missing... it warns
    # "no properly formatted lines" only if ALL lines are bad; comment lines
    # produce a warning on stderr but exit 0. To keep `sha256sum -c` output
    # perfectly clean for end users, write NO header: hash lines only.
    : > "$TMP"
    printf '%s\n' "$ARTIFACTS" | while IFS= read -r name; do
        [ -n "$name" ] || continue
        h=$(hash_file "$DIST_DIR/$name") || exit 1
        case "$h" in
            [0-9a-f][0-9a-f]*) ;;
            *) echo "make-checksums: FAIL could not hash $name" >&2; exit 1 ;;
        esac
        [ "${#h}" -eq 64 ] || {
            echo "make-checksums: FAIL unexpected hash length for $name" >&2; exit 1; }
        printf '%s  %s\n' "$h" "$name" >> "$TMP"
    done || { echo "make-checksums: FAIL generation aborted" >&2; exit 1; }
    chmod 644 "$TMP"
    mv -f "$TMP" "$SUMS"
    trap - EXIT INT TERM
    echo "make-checksums: wrote $SUMS"
    cat "$SUMS"
    # Self-verify what we just wrote before claiming success.
    if check_sums; then
        echo "make-checksums: PASS generated SHA256SUMS.txt verifies cleanly"
    else
        echo "make-checksums: FAIL generated SHA256SUMS.txt does not verify" >&2
        exit 1
    fi
    exit 0
fi

# --- --check mode (read-only) ------------------------------------------------
FAIL=0
if [ ! -f "$SUMS" ]; then
    echo "make-checksums: FAIL $SUMS is missing" >&2
    echo "  generate it: release/make-checksums.sh $DIST_DIR" >&2
    exit 1
fi

# 1) Every listed hash must match the file on disk (also catches listed-but-
#    missing files).
if check_sums; then
    echo "make-checksums: PASS all listed hashes match"
else
    echo "make-checksums: FAIL hash mismatch or missing listed file (see above)" >&2
    FAIL=1
fi

# 2) Coverage: listed set must equal the artifact set exactly — an artifact
#    that is present but unlisted, a duplicate line, or a malformed line all
#    fail. Listed names must be plain basenames (no paths, no traversal).
LISTED=$(awk '{print $2}' "$SUMS" | sed 's/^\*//')
MALFORMED=$(awk 'NF != 2 || length($1) != 64 || $1 ~ /[^0-9a-f]/ {c++} END {print c+0}' "$SUMS")
if [ "$MALFORMED" -ne 0 ]; then
    echo "make-checksums: FAIL $MALFORMED malformed line(s) in SHA256SUMS.txt" >&2
    FAIL=1
fi
case "$LISTED" in
    */*|*..*)
        echo "make-checksums: FAIL SHA256SUMS.txt contains a path/traversal entry" >&2
        FAIL=1 ;;
esac
DUPES=$(printf '%s\n' "$LISTED" | LC_ALL=C sort | uniq -d)
if [ -n "$DUPES" ]; then
    echo "make-checksums: FAIL duplicate entries in SHA256SUMS.txt: $DUPES" >&2
    FAIL=1
fi
UNLISTED=$(printf '%s\n' "$ARTIFACTS" | while IFS= read -r name; do
    [ -n "$name" ] || continue
    printf '%s\n' "$LISTED" | grep -qxF -- "$name" || printf '%s\n' "$name"
done)
if [ -n "$UNLISTED" ]; then
    echo "make-checksums: FAIL artifacts present but not listed in SHA256SUMS.txt:" >&2
    printf '%s\n' "$UNLISTED" | sed 's/^/  /' >&2
    FAIL=1
fi
STALE=$(printf '%s\n' "$LISTED" | while IFS= read -r name; do
    [ -n "$name" ] || continue
    printf '%s\n' "$ARTIFACTS" | grep -qxF -- "$name" || printf '%s\n' "$name"
done)
if [ -n "$STALE" ]; then
    echo "make-checksums: FAIL SHA256SUMS.txt lists non-artifact/stale entries:" >&2
    printf '%s\n' "$STALE" | sed 's/^/  /' >&2
    FAIL=1
fi

if [ "$FAIL" -eq 0 ]; then
    echo "make-checksums: PASS SHA256SUMS.txt covers exactly the artifacts in $DIST_DIR"
    exit 0
fi
echo "make-checksums: FAIL verification failed for $DIST_DIR" >&2
exit 1
