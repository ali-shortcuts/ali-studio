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
#                                        (plus an H line with the
#                                        binary's SHA256, when a hash
#                                        tool is available, so a moved
#                                        tree's binary can be verified
#                                        as owned before removal)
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
# The manifest is tab-separated, one path per line: a prefix containing a
# tab/newline/CR could forge manifest entries pointing outside the prefix
# (which uninstall would then delete). Refuse such prefixes outright.
NL=$(printf '\nX'); NL=${NL%X}
case "$PREFIX" in
    *"$(printf '\t')"*|*"$NL"*|*"$(printf '\r')"*)
        echo "install: prefix must not contain tab or newline characters" >&2; exit 2 ;;
esac
# Reject "." / ".." components: they make manifest paths non-canonical and
# defeat the uninstaller's inside-prefix validation.
case "/$PREFIX/" in
    */./*|*/../*) echo "install: prefix must not contain . or .. components: $PREFIX" >&2; exit 2 ;;
esac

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

# Web-chat assets are required, checked in preflight (before an upgrade
# removes the old install): beside install.sh in the tarball layout,
# ../webchat in the developer layout. A package missing them must fail
# here, never install silently without webchat/.
WEBCHAT_SRC=""
for cand in "$SCRIPT_DIR/webchat" "$SCRIPT_DIR/../webchat"; do
    if [ -f "$cand/index.html" ]; then WEBCHAT_SRC=$cand; break; fi
done
[ -n "$WEBCHAT_SRC" ] || { echo "install: missing webchat assets (expected webchat/index.html beside install.sh)" >&2; exit 1; }
for f in index.html style.css logic.js app.js README.md; do
    [ -f "$WEBCHAT_SRC/$f" ] || { echo "install: missing webchat/$f" >&2; exit 1; }
done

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
    # Check the old uninstaller exists BEFORE moving anything: moving
    # config/data into a staging dir and only then discovering there is
    # no uninstaller stranded the user's state outside the install tree
    # (effective data loss on the next run). Nothing is touched until
    # every upgrade precondition holds.
    if [ ! -f "$APP_DIR/uninstall.sh" ]; then
        echo "install: manifest exists but uninstaller is missing; refusing to guess. Nothing was moved or removed." >&2
        exit 1
    fi
    if [ -L "$APP_DIR" ] || [ -L "$PREFIX/share" ]; then
        echo "install: $APP_DIR is reached through a symlink; refusing to upgrade through it." >&2
        exit 1
    fi
    echo "install: previous unified install found in $PREFIX — upgrading (config and data preserved)."
    # Always stage (even with no config/data) so the old manifest's
    # owned-directory records are carried forward: directories the
    # previous install created (e.g. ~/.local, bin/, share/) still exist
    # after its uninstall (the staging dir keeps the prefix non-empty),
    # so the new install would not record creating them and complete
    # uninstall would leave them behind empty. Pre-existing foreign
    # directories are not in the old manifest and stay untouched.
    mkdir -p "$PREFIX"
    PRESERVE_DIR=$(mktemp -d "$PREFIX/.unified-upgrade.XXXXXX")
    trap 'echo "install: upgrade did not finish; preserved config/data kept at $PRESERVE_DIR" >&2' EXIT INT TERM
    # Carry the owned-directory records forward, rebasing them if the
    # tree was moved after the previous install (its manifest records
    # the old prefix). Carrying the stale old paths verbatim left the
    # new prefix itself unrecorded, so a later complete uninstall left
    # it behind empty while claiming nothing remained. Records that
    # end up neither under nor above the current prefix are dropped:
    # the old uninstaller already rmdir-attempted the old ancestors.
    OLD_RECORDED_PREFIX=""
    while IFS="$(printf '\t')" read -r kind path extra; do
        [ "$kind" = "F" ] && [ -z "${extra:-}" ] || continue
        case "$path" in
            */share/unified/manifest.txt)
                OLD_RECORDED_PREFIX=${path%/share/unified/manifest.txt} ;;
            */share/unified/uninstall.sh)
                [ -n "$OLD_RECORDED_PREFIX" ] \
                    || OLD_RECORDED_PREFIX=${path%/share/unified/uninstall.sh} ;;
        esac
    done < "$MANIFEST"
    : > "$PRESERVE_DIR/owned-dirs.txt"
    while IFS="$(printf '\t')" read -r kind path extra; do
        [ "$kind" = "D" ] && [ -z "${extra:-}" ] || continue
        if [ -n "$OLD_RECORDED_PREFIX" ]; then
            case "$path" in
                "$OLD_RECORDED_PREFIX"|"$OLD_RECORDED_PREFIX"/*)
                    path="$PREFIX${path#"$OLD_RECORDED_PREFIX"}" ;;
            esac
        fi
        case "$path" in
            "$PREFIX"|"$PREFIX"/*)
                printf 'D\t%s\n' "$path" >> "$PRESERVE_DIR/owned-dirs.txt" ;;
            *)
                case "$PREFIX" in
                    "$path"/*)
                        printf 'D\t%s\n' "$path" >> "$PRESERVE_DIR/owned-dirs.txt" ;;
                esac
                ;;
        esac
    done < "$MANIFEST"
    [ -d "$APP_DIR/config" ] && mv "$APP_DIR/config" "$PRESERVE_DIR/config"
    [ -d "$APP_DIR/data" ] && mv "$APP_DIR/data" "$PRESERVE_DIR/data"
    if ! sh "$APP_DIR/uninstall.sh" --prefix="$PREFIX" --yes; then
        # Old uninstall failed part-way: put the user's state back where
        # it was if the tree still stands, so a failed upgrade never
        # strands or loses config/data.
        restored=1
        if [ -d "$APP_DIR" ]; then
            [ -d "$PRESERVE_DIR/config" ] && [ ! -e "$APP_DIR/config" ] \
                && mv "$PRESERVE_DIR/config" "$APP_DIR/config" || true
            [ -d "$PRESERVE_DIR/data" ] && [ ! -e "$APP_DIR/data" ] \
                && mv "$PRESERVE_DIR/data" "$APP_DIR/data" || true
            [ -d "$PRESERVE_DIR/config" ] || [ -d "$PRESERVE_DIR/data" ] && restored=0
        else
            restored=0
        fi
        if [ "$restored" = 1 ]; then
            rm -rf "$PRESERVE_DIR"; PRESERVE_DIR=""
            echo "install: upgrade aborted; previous install and its config/data left in place." >&2
        else
            echo "install: upgrade aborted; preserved config/data kept at $PRESERVE_DIR" >&2
        fi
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
# Refuse to write through a symlinked component at or below the prefix:
# a pre-planted $PREFIX/bin -> /elsewhere symlink would make install
# overwrite foreign files and record them as owned in the manifest.
check_no_symlink_below_prefix() {
    rel=${1#"$PREFIX"}
    acc=$PREFIX
    rest=$rel
    while [ -n "$rest" ]; do
        rest=${rest#/}
        [ -n "$rest" ] || break
        comp=${rest%%/*}
        acc="$acc/$comp"
        if [ -L "$acc" ]; then
            echo "install: refusing to install through symlink: $acc" >&2
            exit 1
        fi
        case "$rest" in */*) rest=${rest#*/} ;; *) rest="" ;; esac
    done
}

ensure_dir() {
    dir=$1
    check_no_symlink_below_prefix "$dir"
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

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum -- "$1" | awk '{ print $1 }'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 -- "$1" | awk '{ print $1 }'
    else
        return 1
    fi
}

install_file() {
    src=$1 dest=$2 mode=$3
    ensure_dir "$(dirname -- "$dest")"
    if [ -L "$dest" ]; then
        echo "install: refusing to overwrite symlink: $dest" >&2; exit 1
    fi
    cp "$src" "$dest"
    chmod "$mode" "$dest"
    printf 'F\t%s\n' "$dest" >> "$TMP_MANIFEST"
}

echo "Installing unified $VERSION into $PREFIX ..."

install_file "$BIN_SRC" "$PREFIX/bin/unified" 755
# Record the binary's hash so uninstall can tell the owned binary from a
# foreign/replaced one after the whole prefix is moved. Best-effort:
# without a hash tool the manifest simply has no H line and uninstall
# falls back to its moved-tree path checks.
if BIN_HASH=$(sha256_of "$PREFIX/bin/unified"); then
    case "$BIN_HASH" in
        ''|*[!0-9a-f]*) ;;
        *) [ "${#BIN_HASH}" = 64 ] \
               && printf 'H\t%s\t%s\n' "$PREFIX/bin/unified" "$BIN_HASH" >> "$TMP_MANIFEST" ;;
    esac
fi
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

# Web-chat assets (required, located in preflight above). The binary also
# embeds them and serves /chat/ with no file dependency; the installed
# copy is inspectable/replaceable and is removed by the complete
# uninstaller via the manifest.
for f in index.html style.css logic.js app.js README.md; do
    install_file "$WEBCHAT_SRC/$f" "$APP_DIR/webchat/$f" 644
done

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
    printf '# D = directory created by install, F = file created by install,\n'
    printf '# H = SHA256 of the installed binary (moved-tree ownership check).\n'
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
