#!/bin/sh
# unified v0.1 — Linux installer (per-user, no root needed).
#
# Installs exactly these owned paths under the prefix (default ~/.local):
#   bin/unified                          the binary
#   share/unified/README.md           guide
#   share/unified/LICENSE-MIT, LICENSE-APACHE,
#   share/unified/THIRD-PARTY-NOTICES.md, OFL.txt   licences/notices
#   share/unified/webchat/               English web-chat assets (also
#                                        embedded in the binary, /chat/)
#   share/unified/uninstall.sh           complete uninstaller
#   share/unified/config/unified.json    default config (echo provider)
#   share/unified/data/                  runtime home (logs, memory, TLS)
#   share/unified/manifest.txt           record of everything created
# Nothing else is touched. uninstall.sh removes all of it, leaving nothing
# of unified behind (directories that existed before install and foreign
# files are never deleted).
set -eu

VERSION="v0.1"
PREFIX="${PREFIX:-$HOME/.local}"

usage() {
    cat <<EOF
unified $VERSION installer
Usage: ./install.sh [--prefix=DIR]
  --prefix=DIR   install prefix (default: ~/.local, or \$PREFIX)
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix=*) PREFIX=${1#--prefix=} ;;
        --prefix) shift; [ $# -gt 0 ] || { echo "install: --prefix needs a directory" >&2; exit 2; }; PREFIX=$1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "install: unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done

[ -n "$PREFIX" ] || { echo "install: empty prefix" >&2; exit 2; }
case "$PREFIX" in
    /*) ;;
    *) PREFIX="$PWD/$PREFIX" ;;
esac
# Strip trailing slashes (but keep a lone "/").
while [ "$PREFIX" != "/" ] && [ "${PREFIX%/}" != "$PREFIX" ]; do PREFIX=${PREFIX%/}; done
[ "$PREFIX" != "/" ] || { echo "install: refusing to install into /" >&2; exit 2; }

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

# Locate the binary: explicit override, beside this script (tarball layout),
# or the repo release build (developer layout).
BIN_SRC=""
for cand in "${UNIFIED_BIN:-}" "$SCRIPT_DIR/unified" "$SCRIPT_DIR/../target/release/unified"; do
    if [ -n "$cand" ] && [ -f "$cand" ]; then BIN_SRC=$cand; break; fi
done
[ -n "$BIN_SRC" ] || {
    echo "install: unified binary not found beside install.sh." >&2
    echo "Build it first:  cargo build --release -p unified" >&2
    exit 1
}
for f in README.md uninstall.sh; do
    [ -f "$SCRIPT_DIR/$f" ] || { echo "install: missing $SCRIPT_DIR/$f" >&2; exit 1; }
done
# Licence/notice preflight (before anything is installed, so a missing
# file can never leave a partial install): beside install.sh in the
# tarball layout, repo root / crates/ali-studio/assets/ in dev layout.
for f in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md; do
    [ -f "$SCRIPT_DIR/$f" ] || [ -f "$SCRIPT_DIR/../$f" ] \
        || { echo "install: missing licence file $f" >&2; exit 1; }
done
[ -f "$SCRIPT_DIR/OFL.txt" ] \
    || [ -f "$SCRIPT_DIR/../crates/ali-studio/assets/OFL.txt" ] \
    || { echo "install: missing licence file OFL.txt" >&2; exit 1; }

APP_DIR="$PREFIX/share/unified"
MANIFEST="$APP_DIR/manifest.txt"

# Upgrade path: a previous owned install is removed first, so no stale
# file from the old version can survive — but the user's config/ and
# data/ (settings, admin token, memory, logs, browser profile) are
# preserved across the upgrade and restored into the new install.
# Dropped by design: the old wipe-everything-on-upgrade behaviour was
# harmful (it destroyed user state on every reinstall, unlike the
# Windows setup which keeps config); preserving config/data is the
# compatible, stronger equivalent. Complete removal remains the
# uninstaller's job, and it still removes everything.
PRESERVE_DIR=""
if [ -f "$MANIFEST" ]; then
    echo "install: previous unified install found in $PREFIX — upgrading (config and data preserved)."
    if [ -d "$APP_DIR/config" ] || [ -d "$APP_DIR/data" ]; then
        mkdir -p "$PREFIX"
        PRESERVE_DIR=$(mktemp -d "$PREFIX/.unified-upgrade.XXXXXX")
        trap 'echo "install: upgrade did not finish; preserved config/data kept at $PRESERVE_DIR" >&2' EXIT INT TERM
        [ -d "$APP_DIR/config" ] && mv "$APP_DIR/config" "$PRESERVE_DIR/config"
        [ -d "$APP_DIR/data" ] && mv "$APP_DIR/data" "$PRESERVE_DIR/data"
        # Carry the old manifest's owned-directory records forward:
        # directories the previous install created (e.g. ~/.local,
        # bin/, share/) still exist after its uninstall (the staging
        # dir keeps the prefix non-empty), so the new install would
        # not record creating them and complete uninstall would leave
        # them behind empty. Pre-existing foreign directories are not
        # in the old manifest and stay unrecorded/untouched.
        awk -F'\t' '$1 == "D"' "$MANIFEST" > "$PRESERVE_DIR/owned-dirs.txt" || true
    fi
    if [ -f "$APP_DIR/uninstall.sh" ]; then
        sh "$APP_DIR/uninstall.sh" --prefix="$PREFIX" --yes
    else
        echo "install: manifest exists but uninstaller is missing; refusing to guess." >&2
        exit 1
    fi
fi
# Never overwrite a binary we do not own.
if [ -e "$PREFIX/bin/unified" ]; then
    echo "install: $PREFIX/bin/unified already exists and is not ours (no manifest). Refusing to overwrite." >&2
    exit 1
fi
if [ -e "$APP_DIR" ]; then
    echo "install: $APP_DIR already exists and is not ours (no manifest). Refusing to overwrite." >&2
    exit 1
fi

TMP_MANIFEST=$(mktemp "${TMPDIR:-/tmp}/unified-manifest.XXXXXX")
trap 'rm -f "$TMP_MANIFEST"; [ -z "$PRESERVE_DIR" ] || echo "install: upgrade did not finish; preserved config/data kept at $PRESERVE_DIR" >&2' EXIT INT TERM

# Record a directory only if this install creates it, so uninstall can
# remove exactly the directories it created (and only once they are empty).
ensure_dir() {
    dir=$1
    [ -d "$dir" ] && return 0
    # Collect the missing ancestor chain, shallow first.
    missing=""
    d=$dir
    while [ ! -d "$d" ]; do
        missing="$d
$missing"
        parent=$(dirname -- "$d")
        [ "$parent" != "$d" ] || break
        d=$parent
    done
    mkdir -p "$dir"
    printf '%s' "$missing" | while IFS= read -r created; do
        [ -n "$created" ] && printf 'D\t%s\n' "$created" >> "$TMP_MANIFEST"
    done
}

install_file() {
    src=$1 dest=$2 mode=$3
    ensure_dir "$(dirname -- "$dest")"
    cp "$src" "$dest"
    chmod "$mode" "$dest"
    printf 'F\t%s\n' "$dest" >> "$TMP_MANIFEST"
}

echo "Installing unified $VERSION into $PREFIX ..."

install_file "$BIN_SRC" "$PREFIX/bin/unified" 755
install_file "$SCRIPT_DIR/README.md" "$APP_DIR/README.md" 644
# Licence/notice files: beside install.sh in the tarball layout, at the
# repo root (OFL.txt under crates/ali-studio/assets/) in the developer
# layout. Required: a shipped install must carry its licences.
for f in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md; do
    src=""
    for cand in "$SCRIPT_DIR/$f" "$SCRIPT_DIR/../$f"; do
        if [ -f "$cand" ]; then src=$cand; break; fi
    done
    [ -n "$src" ] || { echo "install: missing licence file $f" >&2; exit 1; }
    install_file "$src" "$APP_DIR/$f" 644
done
src=""
for cand in "$SCRIPT_DIR/OFL.txt" "$SCRIPT_DIR/../crates/ali-studio/assets/OFL.txt"; do
    if [ -f "$cand" ]; then src=$cand; break; fi
done
[ -n "$src" ] || { echo "install: missing licence file OFL.txt" >&2; exit 1; }
install_file "$src" "$APP_DIR/OFL.txt" 644
install_file "$SCRIPT_DIR/uninstall.sh" "$APP_DIR/uninstall.sh" 755

# Web-chat assets: beside install.sh in the tarball layout, ../webchat in
# the developer layout. The binary also embeds them and serves /chat/
# with no file dependency; the installed copy is inspectable/replaceable
# and is removed by the complete uninstaller via the manifest.
WEBCHAT_SRC=""
for cand in "$SCRIPT_DIR/webchat" "$SCRIPT_DIR/../webchat"; do
    if [ -f "$cand/index.html" ]; then WEBCHAT_SRC=$cand; break; fi
done
if [ -n "$WEBCHAT_SRC" ]; then
    for f in index.html style.css logic.js app.js README.md; do
        [ -f "$WEBCHAT_SRC/$f" ] && install_file "$WEBCHAT_SRC/$f" "$APP_DIR/webchat/$f" 644
    done
fi

# Default config: same built-in echo provider the binary uses with no
# config file, so the gateway works live with zero setup. data_dir,
# bug_monitor_path and the browser profile are pinned inside the owned
# tree (absolute, JSON-escaped) so runs that use this config never create
# a stray .unified/ in the caller's working directory — everything the
# tool creates stays where uninstall.sh removes it.
ensure_dir "$APP_DIR/config"
APP_DIR_JSON=$(printf '%s' "$APP_DIR" | sed 's/\\/\\\\/g; s/"/\\"/g')
cat > "$APP_DIR/config/unified.json" <<JSON
{
  "port": 8787,
  "data_dir": "$APP_DIR_JSON/data",
  "bug_monitor_path": "$APP_DIR_JSON/data/bugs.jsonl",
  "website": { "profile_dir": "$APP_DIR_JSON/data/one-browser/profile" },
  "providers": [
    {
      "id": "builtin-echo",
      "kind": "echo",
      "base_url": "",
      "models": ["echo-1"],
      "priority": 1000,
      "enabled": true
    }
  ],
  "news_feeds": []
}
JSON
chmod 644 "$APP_DIR/config/unified.json"
printf 'F\t%s\n' "$APP_DIR/config/unified.json" >> "$TMP_MANIFEST"

# Runtime home: point UNIFIED_HOME here so logs/memory/TLS live inside the
# owned tree and uninstall removes them too.
ensure_dir "$APP_DIR/data"

# Restore preserved user state from the previous install (upgrade):
# their config replaces the fresh default, their data replaces the
# empty runtime home. Both paths are already in the manifest / owned
# tree, so complete uninstall still removes them.
if [ -n "$PRESERVE_DIR" ]; then
    if [ -d "$PRESERVE_DIR/config" ]; then
        rm -rf "$APP_DIR/config"
        mv "$PRESERVE_DIR/config" "$APP_DIR/config"
        echo "install: preserved previous config (not overwritten)."
    fi
    if [ -d "$PRESERVE_DIR/data" ]; then
        rm -rf "$APP_DIR/data"
        mv "$PRESERVE_DIR/data" "$APP_DIR/data"
        echo "install: preserved previous data (token, memory, logs, profile)."
    fi
    [ -f "$PRESERVE_DIR/owned-dirs.txt" ] && cat "$PRESERVE_DIR/owned-dirs.txt" >> "$TMP_MANIFEST"
    rm -f "$PRESERVE_DIR/owned-dirs.txt"
    rmdir "$PRESERVE_DIR"
    PRESERVE_DIR=""
fi

# Manifest last; it lists itself as an owned file.
printf 'F\t%s\n' "$MANIFEST" >> "$TMP_MANIFEST"
{
    printf '# unified %s install manifest — every path this install created.\n' "$VERSION"
    printf '# D = directory created by install, F = file created by install.\n'
    cat "$TMP_MANIFEST"
} > "$MANIFEST"
chmod 644 "$MANIFEST"

echo "Installed unified $VERSION:"
echo "  binary:    $PREFIX/bin/unified"
echo "  config:    $APP_DIR/config/unified.json"
echo "  data/logs: $APP_DIR/data"
echo "  manifest:  $MANIFEST"
echo ""
echo "Run it:"
echo "  export UNIFIED_HOME=\"$APP_DIR/data\""
case ":$PATH:" in
    *":$PREFIX/bin:"*) echo "  unified doctor" ;;
    *) echo "  export PATH=\"$PREFIX/bin:\$PATH\""
       echo "  unified doctor" ;;
esac
echo "  unified serve --config=\"$APP_DIR/config/unified.json\"   # gateway on port 8787"
echo "  unified mcp                                              # MCP server on stdio"
echo ""
echo "Remove everything it created (complete uninstall):"
echo "  \"$APP_DIR/uninstall.sh\" --yes"
