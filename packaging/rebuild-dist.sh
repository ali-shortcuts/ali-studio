#!/bin/sh
# unified v0.1 — rebuild the Linux release artifacts (integration entry point).
#
# Produces in the output directory (default: dist/):
#   unified-v0.1-linux-x86_64.tar.gz          binary + install.sh +
#                                             uninstall.sh + README.md +
#                                             LICENSE-MIT + LICENSE-APACHE +
#                                             THIRD-PARTY-NOTICES.md + OFL.txt +
#                                             webchat/ (English web-chat
#                                             assets; also embedded in the
#                                             binary and served at /chat/)
#   unified-v0.1-linux-x86_64.tar.gz.sha256   per-file checksum sidecar
#   SHA256SUMS.txt                            canonical checksum list
#                                             (release/verify-release.sh
#                                             expects this exact name)
#
# Integration runs this AFTER the code lanes finish:
#   packaging/rebuild-dist.sh              # build if binary missing, -> dist/
#   packaging/rebuild-dist.sh --build      # always rebuild the binary first
# Dry-run without touching dist/ (uses the existing release binary):
#   packaging/rebuild-dist.sh --no-build --out-dir=dist-next
#
# The user-visible version is exactly v0.1 everywhere; the script refuses
# to package staged text containing a three-number version form.
set -eu

VERSION="v0.1"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(dirname -- "$SCRIPT_DIR")
INSTALLER_DIR="$REPO_DIR/installer"
BIN="$REPO_DIR/target/release/unified"
OUT_DIR="$REPO_DIR/dist"
PKG_NAME="unified-$VERSION-linux-x86_64"
DO_BUILD=auto

usage() {
    cat <<EOF
unified $VERSION dist rebuild
Usage: packaging/rebuild-dist.sh [--build | --no-build] [--out-dir=DIR]
  --build       always run: cargo build --release -p unified
  --no-build    never build; fail if target/release/unified is missing
  (default)     build only if the release binary is missing
  --out-dir=DIR artifact directory (default: dist/; use dist-next/ for a
                dry-run that leaves dist/ untouched)
Environment:
  CARGO_BUILD_JOBS     parallel jobs (default 1; the media crate is huge)
  UNIFIED_LOW_MEMORY=0 full optimization (default: ali-studio media crate
                       unoptimized, it OOMs optimized in small environments)
  UNIFIED_STRIP=0      do not strip the packaged binary copy
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --build) DO_BUILD=yes ;;
        --no-build) DO_BUILD=no ;;
        --out-dir=*) OUT_DIR=${1#--out-dir=} ;;
        --out-dir) shift; [ $# -gt 0 ] || { echo "rebuild: --out-dir needs a directory" >&2; exit 2; }; OUT_DIR=$1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "rebuild: unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done

case "$OUT_DIR" in
    /*) ;;
    *) OUT_DIR="$PWD/$OUT_DIR" ;;
esac
[ -n "$OUT_DIR" ] && [ "$OUT_DIR" != "/" ] || { echo "rebuild: bad --out-dir" >&2; exit 2; }

if [ "$DO_BUILD" = yes ] || { [ "$DO_BUILD" = auto ] && [ ! -f "$BIN" ]; }; then
    echo "Building unified $VERSION (release) ..."
    if [ "${UNIFIED_LOW_MEMORY:-1}" = 0 ]; then
        PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}" \
            cargo build --release --locked -p unified --manifest-path "$REPO_DIR/Cargo.toml"
    else
        echo "Low-memory build: ali-studio media crate unoptimized (UNIFIED_LOW_MEMORY=0 for full optimization)."
        PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}" \
            cargo build --release --locked -p unified --manifest-path "$REPO_DIR/Cargo.toml" \
            --config 'profile.release.package.ali-studio.opt-level=0' \
            --config 'profile.release.package.ali-studio.codegen-units=256'
    fi
fi
[ -f "$BIN" ] || {
    echo "rebuild: release binary not found: $BIN" >&2
    echo "Build it: cargo build --release -p unified (or rerun with --build)" >&2
    exit 1
}
for f in install.sh uninstall.sh README.md; do
    [ -f "$INSTALLER_DIR/$f" ] || { echo "rebuild: missing installer/$f" >&2; exit 1; }
done
for f in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md; do
    [ -f "$REPO_DIR/$f" ] || { echo "rebuild: missing $f" >&2; exit 1; }
done
OFL_SRC="$REPO_DIR/crates/ali-studio/assets/OFL.txt"
[ -f "$OFL_SRC" ] || { echo "rebuild: missing crates/ali-studio/assets/OFL.txt" >&2; exit 1; }
# Web-chat assets ship beside the binary (inspectable/replaceable) as well
# as embedded in it (served at /chat/); English only, no *-FA files.
for f in index.html style.css logic.js app.js README.md; do
    [ -f "$REPO_DIR/webchat/$f" ] || { echo "rebuild: missing webchat/$f" >&2; exit 1; }
done
command -v sha256sum >/dev/null 2>&1 || { echo "rebuild: sha256sum not found" >&2; exit 1; }

# Stage under target/, not /tmp: the binary is tens of MB and /tmp may be a
# small tmpfs. Build the tarball to a temp name and rename, so a failed run
# never leaves a half-written artifact in the output directory.
mkdir -p "$REPO_DIR/target" "$OUT_DIR"
STAGE=$(mktemp -d "$REPO_DIR/target/unified-rebuild.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT INT TERM
mkdir -p "$STAGE/$PKG_NAME"
cp "$BIN" "$STAGE/$PKG_NAME/unified"
if [ "${UNIFIED_STRIP:-1}" != 0 ] && command -v strip >/dev/null 2>&1; then
    if strip "$STAGE/$PKG_NAME/unified" 2>/dev/null; then
        echo "Stripped packaged binary copy (UNIFIED_STRIP=0 to keep symbols)."
    else
        echo "package: strip failed; packaging unstripped binary copy" >&2
    fi
fi
cp "$INSTALLER_DIR/install.sh" "$INSTALLER_DIR/uninstall.sh" \
   "$INSTALLER_DIR/README.md" "$STAGE/$PKG_NAME/"
cp "$REPO_DIR/LICENSE-MIT" "$REPO_DIR/LICENSE-APACHE" \
   "$REPO_DIR/THIRD-PARTY-NOTICES.md" "$STAGE/$PKG_NAME/"
cp "$OFL_SRC" "$STAGE/$PKG_NAME/OFL.txt"
mkdir -p "$STAGE/$PKG_NAME/webchat"
cp "$REPO_DIR/webchat/index.html" "$REPO_DIR/webchat/style.css" \
   "$REPO_DIR/webchat/logic.js" "$REPO_DIR/webchat/app.js" \
   "$REPO_DIR/webchat/README.md" "$STAGE/$PKG_NAME/webchat/"
chmod 755 "$STAGE/$PKG_NAME/unified" "$STAGE/$PKG_NAME/install.sh" \
          "$STAGE/$PKG_NAME/uninstall.sh"
chmod 644 "$STAGE/$PKG_NAME/README.md" "$STAGE/$PKG_NAME/LICENSE-MIT" \
          "$STAGE/$PKG_NAME/LICENSE-APACHE" \
          "$STAGE/$PKG_NAME/THIRD-PARTY-NOTICES.md" "$STAGE/$PKG_NAME/OFL.txt" \
          "$STAGE/$PKG_NAME/webchat/"*

# Version guard: user-visible version is exactly v0.1 (two numbers). Any
# three-number form in the staged text files fails the rebuild.
if grep -nE 'v[0-9]+\.[0-9]+\.[0-9]+' \
        "$STAGE/$PKG_NAME/install.sh" "$STAGE/$PKG_NAME/uninstall.sh" \
        "$STAGE/$PKG_NAME/README.md" "$STAGE/$PKG_NAME/LICENSE-MIT" \
        "$STAGE/$PKG_NAME/LICENSE-APACHE" \
        "$STAGE/$PKG_NAME/THIRD-PARTY-NOTICES.md" "$STAGE/$PKG_NAME/OFL.txt" \
        "$STAGE/$PKG_NAME/webchat/"*; then
    echo "rebuild: FAIL three-number version found above (must be exactly $VERSION)" >&2
    exit 1
fi
grep -q "VERSION=\"$VERSION\"" "$STAGE/$PKG_NAME/install.sh" || {
    echo "rebuild: FAIL installer VERSION is not $VERSION" >&2; exit 1; }
# Bare three-number version fields (e.g. "plugin_version": "0.1.0" or
# "version": "0.1.0") are user-visible too and must be two numbers; the
# v-prefixed grep above cannot see them. Dependency version tables in
# THIRD-PARTY-NOTICES.md are not product versions and stay exempt.
if grep -nE '"(plugin_)?version"[[:space:]]*:[[:space:]]*"v?[0-9]+\.[0-9]+\.[0-9]+"' \
        "$STAGE/$PKG_NAME/install.sh" "$STAGE/$PKG_NAME/uninstall.sh" \
        "$STAGE/$PKG_NAME/README.md" "$STAGE/$PKG_NAME/webchat/"*; then
    echo "rebuild: FAIL three-number version field found above (must be two numbers)" >&2
    exit 1
fi

TARBALL="$OUT_DIR/$PKG_NAME.tar.gz"
TMP_TARBALL="$OUT_DIR/.$PKG_NAME.tar.gz.tmp.$$"
trap 'rm -rf "$STAGE"; rm -f "$TMP_TARBALL"' EXIT INT TERM
# Reproducible-ish archive when GNU tar is available; plain tar otherwise.
# Fixed mtime keeps rebuilds of the same inputs byte-identical.
if tar --version 2>/dev/null | grep -q "GNU tar"; then
    tar --sort=name --owner=0 --group=0 --numeric-owner \
        --mtime='2026-01-01 00:00:00 UTC' \
        -czf "$TMP_TARBALL" -C "$STAGE" "$PKG_NAME"
else
    tar -czf "$TMP_TARBALL" -C "$STAGE" "$PKG_NAME"
fi
mv "$TMP_TARBALL" "$TARBALL"

# Checksums: per-file sidecar + canonical SHA256SUMS.txt covering every
# artifact in OUT_DIR (so a Windows setup.exe added later is included when
# this is rerun; release/make-checksums.sh is the shared implementation).
(cd "$OUT_DIR" && sha256sum "$PKG_NAME.tar.gz" > "$PKG_NAME.tar.gz.sha256")
if [ -f "$REPO_DIR/release/make-checksums.sh" ]; then
    sh "$REPO_DIR/release/make-checksums.sh" "$OUT_DIR"
    sh "$REPO_DIR/release/make-checksums.sh" --check "$OUT_DIR"
else
    (cd "$OUT_DIR" && sha256sum "$PKG_NAME.tar.gz" > SHA256SUMS.txt)
fi
(cd "$OUT_DIR" && sha256sum -c "$PKG_NAME.tar.gz.sha256" >/dev/null)

echo "Package: $TARBALL"
echo "Size:    $(wc -c < "$TARBALL" | tr -d ' ') bytes"
echo "SHA256:  $(cut -d' ' -f1 "$TARBALL.sha256")"
echo "Sums:    $OUT_DIR/SHA256SUMS.txt (verified)"
echo "Contents:"
tar -tzf "$TARBALL" | sed 's/^/  /'
