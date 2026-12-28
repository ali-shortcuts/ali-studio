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
#
# Moved tree: if the whole prefix was moved after install, the manifest
# still records the old prefix. That is detected before anything is
# deleted: when the original location is gone, owned paths are rebased
# onto the new prefix (and a recorded binary hash, when present, must
# match, so a foreign/replaced bin/unified is never deleted). If the
# original install still exists, this tree is a copy or a partial move,
# not a move, and uninstall refuses with nothing removed. Any owned
# path that cannot be removed makes the run fail honestly instead of
# claiming complete removal.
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
NL=$(printf '\nX'); NL=${NL%X}
case "$PREFIX" in
    *"$(printf '\t')"*|*"$NL"*|*"$(printf '\r')"*)
        echo "uninstall: prefix must not contain tab or newline characters" >&2; exit 2 ;;
esac
case "/$PREFIX/" in
    */./*|*/../*) echo "uninstall: prefix must not contain . or .. components: $PREFIX" >&2; exit 2 ;;
esac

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

# --- Ownership / moved-tree preflight (before prompt or deletion) -------
# A tampered/corrupt manifest must not delete outside the prefix. Lexical
# prefix matching alone is not enough: "$PREFIX/../victim" starts with
# "$PREFIX/" yet escapes it, and a symlinked component below the prefix
# (e.g. $PREFIX/bin -> /elsewhere) redirects deletion outside. Reject
# ".", ".." and empty components, extra tab fields, CRs, and any path
# reached through a symlink at or below the prefix.
path_is_clean() {
    case "$1" in
        /*) ;;
        *) return 1 ;;
    esac
    case "$1" in
        *"$(printf '\r')"*|*"$(printf '\t')"*) return 1 ;;
    esac
    case "$1/" in
        */./*|*/../*) return 1 ;;
    esac
    case "$1" in
        *//*) return 1 ;;
    esac
    return 0
}
# $1 = path at/below $PREFIX. Fails if any existing component strictly
# below the prefix (excluding the final component itself, so removing a
# symlinked file removes only the link) is a symlink.
no_symlink_ancestors_below_prefix() {
    rel=${1#"$PREFIX"}
    acc=$PREFIX
    rest=$rel
    while :; do
        rest=${rest#/}
        case "$rest" in
            */*) comp=${rest%%/*}; rest=${rest#*/} ;;
            *) break ;;  # final component: not an ancestor
        esac
        acc="$acc/$comp"
        [ -L "$acc" ] && return 1
    done
    return 0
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
if [ -L "$APP_DIR" ] || [ -L "$PREFIX/share" ]; then
    echo "uninstall: $APP_DIR is reached through a symlink; refusing to delete through it. Nothing was removed." >&2
    exit 1
fi

# The prefix the manifest was written for, derived from the owned
# manifest/uninstaller paths it records. If it differs from $PREFIX the
# tree was moved (or copied): rebasing is only safe for a real move.
RECORDED_PREFIX=""
RECORDED_CONFLICT=0
while IFS="$(printf '\t')" read -r kind path extra; do
    [ "$kind" = "F" ] || continue
    [ -z "${extra:-}" ] || continue
    path_is_clean "$path" || continue
    cand=""
    case "$path" in
        */share/unified/manifest.txt) cand=${path%/share/unified/manifest.txt} ;;
        */share/unified/uninstall.sh) cand=${path%/share/unified/uninstall.sh} ;;
    esac
    [ -n "$cand" ] || continue
    if [ -z "$RECORDED_PREFIX" ]; then
        RECORDED_PREFIX=$cand
    elif [ "$RECORDED_PREFIX" != "$cand" ]; then
        RECORDED_CONFLICT=1
    fi
done < "$MANIFEST"
if [ "$RECORDED_CONFLICT" = 1 ] || [ -z "$RECORDED_PREFIX" ] || [ "$RECORDED_PREFIX" = "/" ]; then
    echo "uninstall: manifest at $MANIFEST does not consistently record its install prefix; refusing to guess ownership. Nothing was removed." >&2
    exit 1
fi
MOVED=0
[ "$RECORDED_PREFIX" != "$PREFIX" ] && MOVED=1

# Recorded binary hash (H line, written by install.sh when a SHA256 tool
# was available; older manifests have none and fall back to the
# path-relationship check below).
RECORDED_BIN_HASH=""
HASH_CONFLICT=0
while IFS="$(printf '\t')" read -r kind path extra; do
    [ "$kind" = "H" ] || continue
    [ "$path" = "$RECORDED_PREFIX/bin/unified" ] || continue
    case "${extra:-}" in
        ''|*[!0-9a-f]*) HASH_CONFLICT=1; continue ;;
    esac
    [ "${#extra}" = 64 ] || { HASH_CONFLICT=1; continue; }
    if [ -z "$RECORDED_BIN_HASH" ]; then
        RECORDED_BIN_HASH=$extra
    elif [ "$RECORDED_BIN_HASH" != "$extra" ]; then
        HASH_CONFLICT=1
    fi
done < "$MANIFEST"
if [ "$HASH_CONFLICT" = 1 ]; then
    echo "uninstall: manifest records a malformed/conflicting binary hash; refusing to guess ownership. Nothing was removed." >&2
    exit 1
fi

if [ "$MOVED" = 1 ]; then
    echo "uninstall: moved install detected: manifest recorded $RECORDED_PREFIX, tree is now at $PREFIX."
    # A real move leaves nothing owned at the recorded location. If the
    # original manifest or binary still exists there, this tree is a
    # copy or only part of the tree was moved: bin/unified here may be
    # foreign and the original would remain, so refuse honestly.
    if [ -e "$RECORDED_PREFIX/share/unified/manifest.txt" ] || [ -L "$RECORDED_PREFIX/share/unified/manifest.txt" ] || \
       [ -e "$RECORDED_PREFIX/bin/unified" ] || [ -L "$RECORDED_PREFIX/bin/unified" ]; then
        echo "uninstall: the original install still exists at $RECORDED_PREFIX, so $PREFIX is a copy or a partial move, not a moved install." >&2
        echo "Nothing was removed. Run the original uninstaller at $RECORDED_PREFIX/share/unified/uninstall.sh, or move the whole prefix (bin/ and share/ together) and retry." >&2
        exit 1
    fi
    echo "uninstall: original location is gone; owned paths will be rebased onto $PREFIX."
fi

# The binary must be a regular file reached without symlinks; a symlink,
# directory or symlinked bin/ at the owned path is foreign. Refuse
# before deleting the tree so the state stays recoverable and rerunnable.
BIN_PATH="$PREFIX/bin/unified"
if [ -L "$BIN_PATH" ] || { [ -e "$BIN_PATH" ] && [ ! -f "$BIN_PATH" ]; } || \
   ! no_symlink_ancestors_below_prefix "$BIN_PATH"; then
    echo "uninstall: $BIN_PATH is a symlink, not a regular file, or is reached through a symlink; it is not the owned binary. Nothing was removed." >&2
    echo "Move the foreign path aside and re-run to remove the rest of unified." >&2
    exit 1
fi
# In a moved tree, a binary whose hash differs from the installed one is
# foreign/replaced and must never be deleted as if it were owned.
if [ "$MOVED" = 1 ] && [ -n "$RECORDED_BIN_HASH" ] && [ -e "$BIN_PATH" ]; then
    if ! ACTUAL_BIN_HASH=$(sha256_of "$BIN_PATH"); then
        echo "uninstall: cannot verify the moved binary against its recorded hash (no sha256sum/shasum); refusing to guess ownership. Nothing was removed." >&2
        exit 1
    fi
    if [ "$ACTUAL_BIN_HASH" != "$RECORDED_BIN_HASH" ]; then
        echo "uninstall: $BIN_PATH does not match the binary recorded at install time; it is foreign or replaced. Nothing was removed." >&2
        echo "Move it aside (or restore the installed binary) and re-run to remove unified." >&2
        exit 1
    fi
fi

if [ "$ASSUME_YES" != 1 ]; then
    if [ ! -t 0 ]; then
        # Non-interactive stdin (pipe, redirect, CI, cron) is NOT consent:
        # previously this fell through and deleted everything with no
        # confirmation at all. Require an explicit --yes.
        echo "uninstall: stdin is not a terminal; refusing to remove without confirmation." >&2
        echo "Re-run with --yes to remove unified completely from $PREFIX." >&2
        exit 2
    fi
    printf 'Remove unified %s completely from %s (binary, config, data/logs)? [y/N] ' "$VERSION" "$PREFIX"
    if ! read -r answer; then
        echo "Aborted; nothing removed."; exit 0
    fi
    case "$answer" in
        y|Y|yes|YES) ;;
        *) echo "Aborted; nothing removed."; exit 0 ;;
    esac
fi

# Snapshot the manifest before deleting the tree that contains it.
TMP_MANIFEST=$(mktemp "${TMPDIR:-/tmp}/unified-manifest.XXXXXX")
trap 'rm -f "$TMP_MANIFEST" "${UNIFIED_UNINSTALL_TMP:-}"' EXIT INT TERM
cp "$MANIFEST" "$TMP_MANIFEST"
INCOMPLETE=0

echo "Removing unified $VERSION from $PREFIX ..."

# 1) Owned files outside the app tree (the binary). Every manifest path is
#    validated to be inside the prefix before anything is deleted, so a
#    tampered manifest cannot delete outside it. Paths recorded under
#    the old prefix of a moved tree are rebased onto the current prefix;
#    without that, bin/unified was skipped as "outside prefix" and left
#    behind while success was claimed. A skipped owned path that still
#    exists marks the run incomplete (honest failure at the end).
while IFS="$(printf '\t')" read -r kind path extra; do
    [ "$kind" = "F" ] || continue
    if [ -n "${extra:-}" ] || ! path_is_clean "$path"; then
        echo "  WARNING: malformed/traversing manifest path, skipped: $path" >&2
        continue
    fi
    orig_path=$path
    case "$path" in
        "$RECORDED_PREFIX"/*) path="$PREFIX${path#"$RECORDED_PREFIX"}" ;;
    esac
    case "$path" in
        "$APP_DIR"/*) ;;  # removed with the whole owned tree below
        "$PREFIX"/*)
            if ! no_symlink_ancestors_below_prefix "$path"; then
                echo "  WARNING: manifest path reached through a symlink, skipped: $path" >&2
                INCOMPLETE=1
                continue
            fi
            if [ -d "$path" ] && [ ! -L "$path" ]; then
                echo "  WARNING: manifest file path is a directory, skipped: $path" >&2
                INCOMPLETE=1
                continue
            fi
            if [ -e "$path" ] || [ -L "$path" ]; then
                rm -f "$path"
                echo "  removed file: $path"
            fi
            if [ -e "$path" ] || [ -L "$path" ]; then
                echo "  WARNING: owned file still exists after removal attempt: $path" >&2
                INCOMPLETE=1
            fi
            ;;
        *)
            echo "  WARNING: manifest path outside prefix, skipped: $orig_path" >&2
            if [ -e "$orig_path" ] || [ -L "$orig_path" ]; then
                echo "  WARNING: that path still exists and was not removed: $orig_path" >&2
                INCOMPLETE=1
            fi
            ;;
    esac
done < "$TMP_MANIFEST"

# 2) The whole owned tree: config, data/logs/memory/TLS created at runtime,
#    README, manifest and this uninstaller. Do not store your own files in
#    share/unified — complete uninstall removes the tree.
if [ -d "$APP_DIR" ]; then
    rm -rf "$APP_DIR"
    echo "  removed tree: $APP_DIR (config, data/logs, manifest)"
fi
if [ -e "$APP_DIR" ] || [ -L "$APP_DIR" ]; then
    echo "  WARNING: owned tree still exists after removal attempt: $APP_DIR" >&2
    INCOMPLETE=1
fi

# 3) Directories install created, deepest first, only when now empty.
#    Pre-existing directories are not in the manifest and stay untouched.
#    (Manifest lists directories shallow-first, so read it in reverse.)
DIRS_FILE=$(mktemp "${TMPDIR:-/tmp}/unified-dirs.XXXXXX")
trap 'rm -f "$TMP_MANIFEST" "$DIRS_FILE" "${UNIFIED_UNINSTALL_TMP:-}"' EXIT INT TERM
while IFS="$(printf '\t')" read -r kind path extra; do
    [ "$kind" = "D" ] || continue
    if [ -n "${extra:-}" ] || ! path_is_clean "$path"; then
        echo "  WARNING: malformed/traversing manifest dir, skipped: $path" >&2
        continue
    fi
    # Rebase directories of a moved tree onto the current prefix;
    # ancestors above the recorded prefix stay as recorded (install
    # created them; rmdir below only removes them once empty).
    case "$path" in
        "$RECORDED_PREFIX"|"$RECORDED_PREFIX"/*)
            path="$PREFIX${path#"$RECORDED_PREFIX"}" ;;
    esac
    if [ -L "$path" ]; then
        echo "  WARNING: manifest dir is a symlink, skipped: $path" >&2
        case "$path" in "$PREFIX"|"$PREFIX"/*) INCOMPLETE=1 ;; esac
        continue
    fi
    case "$path" in
        "$PREFIX"/*)
            if ! no_symlink_ancestors_below_prefix "$path"; then
                echo "  WARNING: manifest dir reached through a symlink, skipped: $path" >&2
                INCOMPLETE=1
                continue
            fi
            ;;
    esac
    # Allowed: the prefix itself, directories under it, and ancestor
    # directories install had to create above it (or above the recorded
    # prefix of a moved tree; rmdir below only ever removes them when
    # empty). Never / and never $HOME itself.
    if [ "$path" = "/" ] || [ "$path" = "$HOME" ]; then
        echo "  WARNING: refusing to remove protected directory: $path" >&2
        continue
    fi
    case "$path" in
        "$PREFIX"|"$PREFIX"/*) printf '%s\n' "$path" ;;
        *)
            case "$PREFIX" in
                "$path"/*) printf '%s\n' "$path" ;;
                *)
                    case "$RECORDED_PREFIX" in
                        "$path"/*) printf '%s\n' "$path" ;;
                        *) echo "  WARNING: manifest dir outside prefix, skipped: $path" >&2 ;;
                    esac
                    ;;
            esac
            ;;
    esac
done < "$TMP_MANIFEST" > "$DIRS_FILE"
# Reverse lines portably (tac is GNU-only). Read from a file, not a
# pipeline, so INCOMPLETE updates survive in this shell.
DIRS_REV=$(mktemp "${TMPDIR:-/tmp}/unified-dirs-rev.XXXXXX")
trap 'rm -f "$TMP_MANIFEST" "$DIRS_FILE" "$DIRS_REV" "${UNIFIED_UNINSTALL_TMP:-}"' EXIT INT TERM
awk '{ lines[NR] = $0 } END { for (i = NR; i >= 1; i--) print lines[i] }' "$DIRS_FILE" > "$DIRS_REV"
while IFS= read -r dir; do
    if [ -d "$dir" ] && [ ! -L "$dir" ]; then
        if rmdir "$dir" 2>/dev/null; then
            echo "  removed empty directory: $dir"
        else
            # Kept because other (foreign) files remain; that alone is
            # not unified residue, so it does not fail the run.
            echo "  kept non-empty directory (contains other files): $dir"
        fi
    elif [ -e "$dir" ] || [ -L "$dir" ]; then
        echo "  WARNING: manifest dir path is not a directory, kept: $dir" >&2
        case "$dir" in "$PREFIX"|"$PREFIX"/*) INCOMPLETE=1 ;; esac
    fi
done < "$DIRS_REV"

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

# Final verification: success is claimed only when the owned binary and
# tree are actually gone and no owned path was skipped. Otherwise fail
# honestly and name what remains instead of claiming nothing is left.
if [ -e "$BIN_PATH" ] || [ -L "$BIN_PATH" ]; then
    echo "  WARNING: owned binary still exists: $BIN_PATH" >&2
    INCOMPLETE=1
fi
if [ -e "$APP_DIR" ] || [ -L "$APP_DIR" ]; then
    echo "  WARNING: owned tree still exists: $APP_DIR" >&2
    INCOMPLETE=1
fi
if [ "$INCOMPLETE" != 0 ]; then
    echo "uninstall: INCOMPLETE: unified was NOT completely removed from $PREFIX; see the warnings above for what remains." >&2
    exit 1
fi

echo "unified $VERSION completely removed from $PREFIX. Nothing of unified remains there."
