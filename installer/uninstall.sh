#!/bin/sh
# unified v0.1 — complete uninstaller.
#
# Removes exactly everything install.sh created, plus everything the tool
# itself created inside its owned tree (config, data/logs, memory, TLS):
#   <prefix>/bin/unified
#   <prefix>/share/unified/   (whole owned tree: config, data, manifest,
#                              README, this uninstaller)
# Directories that install created (recorded in the manifest) are removed
# once empty. Directories/files that existed before install or belong to
# other programs are never touched. After a successful run, nothing of
# unified remains in the prefix.
set -eu

VERSION="v0.1"
PREFIX=""
ASSUME_YES=0

usage() {
    cat <<EOF
unified $VERSION uninstaller — removes everything unified created.
Usage: ./uninstall.sh [--prefix=DIR] [--yes]
  --prefix=DIR   install prefix (default: derived from this script's
                 location when run from <prefix>/share/unified/,
                 otherwise ~/.local)
  --yes          do not ask for confirmation
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix=*) PREFIX=${1#--prefix=} ;;
        --prefix) shift; [ $# -gt 0 ] || { echo "uninstall: --prefix needs a directory" >&2; exit 2; }; PREFIX=$1 ;;
        --yes|-y) ASSUME_YES=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "uninstall: unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

if [ -z "$PREFIX" ]; then
    # Installed layout: <prefix>/share/unified/uninstall.sh
    if [ "$(basename -- "$SCRIPT_DIR")" = "unified" ] && \
       [ "$(basename -- "$(dirname -- "$SCRIPT_DIR")")" = "share" ]; then
        PREFIX=$(dirname -- "$(dirname -- "$SCRIPT_DIR")")
    else
        PREFIX="${PREFIX:-$HOME/.local}"
    fi
fi
case "$PREFIX" in
    /*) ;;
    *) PREFIX="$PWD/$PREFIX" ;;
esac
while [ "$PREFIX" != "/" ] && [ "${PREFIX%/}" != "$PREFIX" ]; do PREFIX=${PREFIX%/}; done
[ "$PREFIX" != "/" ] || { echo "uninstall: refusing to operate on /" >&2; exit 2; }
[ -n "$PREFIX" ] || { echo "uninstall: empty prefix" >&2; exit 2; }

APP_DIR="$PREFIX/share/unified"
MANIFEST="$APP_DIR/manifest.txt"

# No manifest = not our install. Never delete blind.
if [ ! -f "$MANIFEST" ]; then
    echo "uninstall: no unified manifest at $MANIFEST" >&2
    echo "Nothing was removed. If unified was installed elsewhere, pass --prefix=DIR." >&2
    exit 1
fi

# This script deletes itself as part of the owned tree. Re-exec from a
# temporary copy so the shell never reads a deleted file.
if [ -z "${UNIFIED_UNINSTALL_REEXEC:-}" ]; then
    case "$SCRIPT_DIR/" in
        "$PREFIX"/*)
            TMP_SELF=$(mktemp "${TMPDIR:-/tmp}/unified-uninstall.XXXXXX")
            cp "$0" "$TMP_SELF"
            UNIFIED_UNINSTALL_REEXEC=1
            export UNIFIED_UNINSTALL_REEXEC
            # The temp copy removes itself via this trap after exec would
            # replace us, so instead pass its path for cleanup below.
            UNIFIED_UNINSTALL_TMP=$TMP_SELF
            export UNIFIED_UNINSTALL_TMP
            exec sh "$TMP_SELF" --prefix="$PREFIX" $([ "$ASSUME_YES" = 1 ] && echo --yes)
            ;;
    esac
fi
if [ -n "${UNIFIED_UNINSTALL_TMP:-}" ]; then
    trap 'rm -f "$UNIFIED_UNINSTALL_TMP"' EXIT INT TERM
fi

if [ "$ASSUME_YES" != 1 ] && [ -t 0 ]; then
    printf 'Remove unified %s completely from %s (binary, config, data/logs)? [y/N] ' "$VERSION" "$PREFIX"
    read -r answer
    case "$answer" in
        y|Y|yes|YES) ;;
        *) echo "Aborted; nothing removed."; exit 0 ;;
    esac
fi

# Snapshot the manifest before deleting the tree that contains it.
TMP_MANIFEST=$(mktemp "${TMPDIR:-/tmp}/unified-manifest.XXXXXX")
trap 'rm -f "$TMP_MANIFEST" "${UNIFIED_UNINSTALL_TMP:-}"' EXIT INT TERM
cp "$MANIFEST" "$TMP_MANIFEST"

echo "Removing unified $VERSION from $PREFIX ..."

# 1) Owned files outside the app tree (the binary). Every manifest path is
#    validated to be inside the prefix before anything is deleted, so a
#    tampered manifest cannot delete outside it.
while IFS="$(printf '\t')" read -r kind path; do
    [ "$kind" = "F" ] || continue
    case "$path" in
        "$APP_DIR"/*) ;;  # removed with the whole owned tree below
        "$PREFIX"/*)
            if [ -e "$path" ] || [ -L "$path" ]; then
                rm -f "$path"
                echo "  removed file: $path"
            fi
            ;;
        *) echo "  WARNING: manifest path outside prefix, skipped: $path" >&2 ;;
    esac
done < "$TMP_MANIFEST"

# 2) The whole owned tree: config, data/logs/memory/TLS created at runtime,
#    README, manifest and this uninstaller. Do not store your own files in
#    share/unified — complete uninstall removes the tree.
if [ -d "$APP_DIR" ]; then
    rm -rf "$APP_DIR"
    echo "  removed tree: $APP_DIR (config, data/logs, manifest)"
fi

# 3) Directories install created, deepest first, only when now empty.
#    Pre-existing directories are not in the manifest and stay untouched.
#    (Manifest lists directories shallow-first, so read it in reverse.)
DIRS_FILE=$(mktemp "${TMPDIR:-/tmp}/unified-dirs.XXXXXX")
trap 'rm -f "$TMP_MANIFEST" "$DIRS_FILE" "${UNIFIED_UNINSTALL_TMP:-}"' EXIT INT TERM
while IFS="$(printf '\t')" read -r kind path; do
    [ "$kind" = "D" ] || continue
    # Allowed: the prefix itself, directories under it, and ancestor
    # directories install had to create above it (rmdir below only ever
    # removes them when empty). Never / and never $HOME itself.
    if [ "$path" = "/" ] || [ "$path" = "$HOME" ]; then
        echo "  WARNING: refusing to remove protected directory: $path" >&2
        continue
    fi
    case "$path" in
        "$PREFIX"|"$PREFIX"/*) printf '%s\n' "$path" ;;
        *)
            case "$PREFIX" in
                "$path"/*) printf '%s\n' "$path" ;;
                *) echo "  WARNING: manifest dir outside prefix, skipped: $path" >&2 ;;
            esac
            ;;
    esac
done < "$TMP_MANIFEST" > "$DIRS_FILE"
# Reverse lines portably (tac is GNU-only).
awk '{ lines[NR] = $0 } END { for (i = NR; i >= 1; i--) print lines[i] }' "$DIRS_FILE" |
while IFS= read -r dir; do
    if [ -d "$dir" ]; then
        if rmdir "$dir" 2>/dev/null; then
            echo "  removed empty directory: $dir"
        else
            echo "  kept non-empty directory (contains other files): $dir"
        fi
    fi
done

# Runtime data created outside the owned tree: if UNIFIED_HOME pointed
# elsewhere, that directory is the user's to remove — say so exactly
# instead of deleting an arbitrary path.
if [ -n "${UNIFIED_HOME:-}" ]; then
    case "$UNIFIED_HOME" in
        "$APP_DIR"/*|"$APP_DIR") ;;  # already removed above
        *) if [ -d "$UNIFIED_HOME" ]; then
               echo "  note: UNIFIED_HOME=$UNIFIED_HOME is outside the install tree and was kept."
               echo "        Remove it yourself if it only holds unified data: rm -rf \"$UNIFIED_HOME\""
           fi ;;
    esac
fi

echo "unified $VERSION completely removed from $PREFIX. Nothing of unified remains there."
