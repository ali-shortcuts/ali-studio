#!/bin/sh
# unified v0.1 — build the Linux release tarball:
#   dist/unified-v0.1-linux-x86_64.tar.gz
# containing unified (binary) + install.sh + uninstall.sh + README.md +
# webchat/ (English web-chat assets) +
# LICENSE-MIT + LICENSE-APACHE + THIRD-PARTY-NOTICES.md + OFL.txt
# (bundled Liberation Sans licence),
# plus a .sha256 checksum file beside it.
set -eu

VERSION="v0.1"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(dirname -- "$SCRIPT_DIR")
BIN="$REPO_DIR/target/release/unified"
DIST_DIR="$REPO_DIR/dist"
PKG_NAME="unified-$VERSION-linux-x86_64"
TARBALL="$DIST_DIR/$PKG_NAME.tar.gz"
DO_BUILD=auto

usage() {
    cat <<EOF
unified $VERSION Linux packager
Usage: ./installer/package-linux.sh [--build | --no-build]
  --build      always run: cargo build --release -p unified
  --no-build   never build; fail if target/release/unified is missing
  (default)    build only if the release binary is missing
Environment:
  CARGO_BUILD_JOBS     parallel jobs (default 1; the media crate is huge)
  UNIFIED_LOW_MEMORY=0 full optimization for every crate (needs lots of RAM;
                       default builds the ali-studio media crate unoptimized
                       because optimized builds of it run out of memory in
                       small build environments — everything else is a
                       normal optimized release build)
  UNIFIED_STRIP=0      do not strip the packaged binary copy
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --build) DO_BUILD=yes ;;
        --no-build) DO_BUILD=no ;;
        -h|--help) usage; exit 0 ;;
        *) echo "package: unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done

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
    echo "package: release binary not found: $BIN" >&2
    echo "Build it: cargo build --release -p unified" >&2
    exit 1
}
for f in install.sh uninstall.sh README.md; do
    [ -f "$SCRIPT_DIR/$f" ] || { echo "package: missing installer/$f" >&2; exit 1; }
done
for f in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md; do
    [ -f "$REPO_DIR/$f" ] || { echo "package: missing $f" >&2; exit 1; }
done
OFL_SRC="$REPO_DIR/crates/ali-studio/assets/OFL.txt"
[ -f "$OFL_SRC" ] || { echo "package: missing crates/ali-studio/assets/OFL.txt" >&2; exit 1; }
# Web-chat assets ship beside the binary; install.sh requires them.
# (This packager previously omitted webchat/ entirely, so its tarball
# installed without the web-chat files rebuild-dist.sh ships.)
for f in index.html style.css logic.js app.js README.md; do
    [ -f "$REPO_DIR/webchat/$f" ] || { echo "package: missing webchat/$f" >&2; exit 1; }
done
command -v sha256sum >/dev/null 2>&1 || { echo "package: sha256sum not found" >&2; exit 1; }

# Stage under target/, not /tmp: the binary is tens of MB and /tmp may be a
# small tmpfs.
mkdir -p "$REPO_DIR/target"
STAGE=$(mktemp -d "$REPO_DIR/target/unified-package.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT INT TERM
mkdir -p "$STAGE/$PKG_NAME" "$DIST_DIR"
cp "$BIN" "$STAGE/$PKG_NAME/unified"
if [ "${UNIFIED_STRIP:-1}" != 0 ] && command -v strip >/dev/null 2>&1; then
    if strip "$STAGE/$PKG_NAME/unified" 2>/dev/null; then
        echo "Stripped packaged binary copy (UNIFIED_STRIP=0 to keep symbols)."
    else
        echo "package: strip failed; packaging unstripped binary copy" >&2
    fi
fi
cp "$SCRIPT_DIR/install.sh" "$SCRIPT_DIR/uninstall.sh" "$SCRIPT_DIR/README.md" "$STAGE/$PKG_NAME/"
cp "$REPO_DIR/LICENSE-MIT" "$REPO_DIR/LICENSE-APACHE" \
   "$REPO_DIR/THIRD-PARTY-NOTICES.md" "$STAGE/$PKG_NAME/"
cp "$OFL_SRC" "$STAGE/$PKG_NAME/OFL.txt"
mkdir -p "$STAGE/$PKG_NAME/webchat"
cp "$REPO_DIR/webchat/index.html" "$REPO_DIR/webchat/style.css" \
   "$REPO_DIR/webchat/logic.js" "$REPO_DIR/webchat/app.js" \
   "$REPO_DIR/webchat/README.md" "$STAGE/$PKG_NAME/webchat/"
chmod 755 "$STAGE/$PKG_NAME/unified" "$STAGE/$PKG_NAME/install.sh" "$STAGE/$PKG_NAME/uninstall.sh"
chmod 644 "$STAGE/$PKG_NAME/README.md" "$STAGE/$PKG_NAME/LICENSE-MIT" \
          "$STAGE/$PKG_NAME/LICENSE-APACHE" \
          "$STAGE/$PKG_NAME/THIRD-PARTY-NOTICES.md" "$STAGE/$PKG_NAME/OFL.txt" \
          "$STAGE/$PKG_NAME/webchat/"*

# Version guard: user-visible version is exactly v0.1 (two numbers). Any
# three-number form in the staged text files fails the package.
if grep -nE 'v[0-9]+\.[0-9]+\.[0-9]+' \
        "$STAGE/$PKG_NAME/install.sh" "$STAGE/$PKG_NAME/uninstall.sh" \
        "$STAGE/$PKG_NAME/README.md" "$STAGE/$PKG_NAME/webchat/"*; then
    echo "package: FAIL three-number version found above (must be exactly $VERSION)" >&2
    exit 1
fi

rm -f "$TARBALL" "$TARBALL.sha256"
# Reproducible-ish archive when GNU tar is available; plain tar otherwise.
if tar --version 2>/dev/null | grep -q "GNU tar"; then
    tar --sort=name --owner=0 --group=0 --numeric-owner \
        -czf "$TARBALL" -C "$STAGE" "$PKG_NAME"
else
    tar -czf "$TARBALL" -C "$STAGE" "$PKG_NAME"
fi

(cd "$DIST_DIR" && sha256sum "$PKG_NAME.tar.gz" > "$PKG_NAME.tar.gz.sha256")
(cd "$DIST_DIR" && sha256sum -c "$PKG_NAME.tar.gz.sha256" >/dev/null)

echo "Package: $TARBALL"
echo "Size:    $(wc -c < "$TARBALL" | tr -d ' ') bytes"
echo "Binary:  $(wc -c < "$STAGE/$PKG_NAME/unified" | tr -d ' ') bytes packaged ($(wc -c < "$BIN" | tr -d ' ') bytes before strip)"
[ -f "$TARBALL.sha256" ] && echo "SHA256:  $(cut -d' ' -f1 "$TARBALL.sha256")"
echo "Contents:"
tar -tzf "$TARBALL" | sed 's/^/  /'
