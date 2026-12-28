#!/bin/sh
# unified v0.1 — pre-release verification gate for dist/ artifacts.
#
# Usage:
#   release/verify-release.sh [--version v0.1] [DIST_DIR]
#
#   DIST_DIR   Artifact directory (default: <repo>/dist).
#   --version  Expected user-visible version, exactly two numbers
#              (default: v0.1). Three-number forms such as v0.1.0 are
#              rejected everywhere in artifact names.
#
# Checks (all read-only; nothing in DIST_DIR is modified):
#   1. The primary Linux artifact unified-<version>-linux-x86_64.tar.gz
#      exists and is non-empty. The Windows installer
#      unified-<version>-windows-x86_64-setup.exe is checked the same way
#      when present; when absent it is a WARN (not built / not yet proven
#      on real Windows), never silently treated as done.
#   2. Every artifact name carries exactly the expected two-number version;
#      any three-number version (vX.Y.Z) anywhere in a name fails.
#   3. SHA256SUMS.txt exists, verifies (make-checksums.sh --check), and any
#      per-file .sha256 sidecar agrees with the computed hash.
#   4. Each .tar.gz is a sane package: readable gzip/tar, single top-level
#      directory unified-<version>-linux-x86_64/, contains the unified
#      binary + install.sh + uninstall.sh + README.md, no absolute
#      paths, no ".." traversal, no symlinks/hardlinks/devices/fifos.
#   5. English only: no *-FA.* file in dist/ or inside archives (the
#      shipped product contains no Persian/Arabic script; see
#      scripts/english-gate.py, which CI also runs on the artifacts).
#   6. The CycloneDX SBOM unified-<version>-sbom.cdx.json, when present,
#      is valid JSON naming the two-number product version; when absent
#      it is a WARN (the release workflow generates it in the Linux job
#      and refuses to publish without it, so a publish staging directory
#      always carries one - see .github/workflows/release.yml).
#   7. No secrets/keys in the package: forbidden file names (.env, *.pem,
#      *.key, id_rsa*, credentials*, *secret*, *.p12, *.pfx, .aws/, .ssh/,
#      ...) anywhere in dist/ or inside archives, and no high-confidence
#      secret patterns (private-key headers, cloud/API token shapes) in
#      extracted files. Matched values are never printed.
#
# Exit status: 0 = all checks pass (warnings allowed), 1 = a check failed,
#              2 = usage error.
set -u

VERSION="v0.1"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(dirname -- "$SCRIPT_DIR")
DIST_DIR="$REPO_DIR/dist"
DIST_GIVEN=0

usage() {
    cat <<EOF
unified $VERSION release verifier (read-only)
Usage: release/verify-release.sh [--version v0.1] [DIST_DIR]
  DIST_DIR     artifact directory (default: $REPO_DIR/dist)
  --version    expected two-number version (default: v0.1)
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --version)
            [ $# -ge 2 ] || { echo "verify-release: --version needs a value" >&2; exit 2; }
            VERSION=$2; shift ;;
        --version=*) VERSION=${1#--version=} ;;
        -h|--help) usage; exit 0 ;;
        -*) echo "verify-release: unknown option: $1" >&2; usage >&2; exit 2 ;;
        *)
            [ "$DIST_GIVEN" -eq 0 ] || {
                echo "verify-release: only one DIST_DIR may be given" >&2; exit 2; }
            DIST_DIR=$1; DIST_GIVEN=1 ;;
    esac
    shift
done

# The expected version itself must be exactly two numbers: v<digits>.<digits>
case "$VERSION" in
    v[0-9]*.[0-9]*)
        rest=${VERSION#v}
        case "$rest" in
            *.*.*|*[!0-9.]*)
                echo "verify-release: FAIL --version '$VERSION' is not a two-number version (want e.g. v0.1)" >&2
                exit 2 ;;
        esac ;;
    *)
        echo "verify-release: FAIL --version '$VERSION' is not a two-number version (want e.g. v0.1)" >&2
        exit 2 ;;
esac

if command -v sha256sum >/dev/null 2>&1; then
    hash_file() { sha256sum -- "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
    hash_file() { shasum -a 256 -- "$1" | cut -d' ' -f1; }
else
    echo "verify-release: FAIL neither sha256sum nor shasum found on PATH" >&2
    exit 1
fi

FAILS=0
WARNS=0
pass() { echo "PASS  $*"; }
warn() { echo "WARN  $*"; WARNS=$((WARNS + 1)); }
fail() { echo "FAIL  $*" >&2; FAILS=$((FAILS + 1)); }

echo "verify-release: version=$VERSION dist=$DIST_DIR"

# --- 0. dist directory -------------------------------------------------------
if [ ! -d "$DIST_DIR" ]; then
    fail "artifact directory does not exist: $DIST_DIR"
    echo "verify-release: RESULT FAIL ($FAILS failure(s), $WARNS warning(s))" >&2
    exit 1
fi
DIST_DIR=$(CDPATH= cd -- "$DIST_DIR" && pwd)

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

# --- 1. expected artifacts exist ---------------------------------------------
LINUX_NAME="unified-$VERSION-linux-x86_64.tar.gz"
WINDOWS_NAME="unified-$VERSION-windows-x86_64-setup.exe"

if [ -f "$DIST_DIR/$LINUX_NAME" ]; then
    if [ -s "$DIST_DIR/$LINUX_NAME" ]; then
        pass "primary artifact exists and is non-empty: $LINUX_NAME ($(wc -c < "$DIST_DIR/$LINUX_NAME" | tr -d ' ') bytes)"
    else
        fail "primary artifact is empty (0 bytes): $LINUX_NAME"
    fi
else
    fail "primary artifact missing: $DIST_DIR/$LINUX_NAME (build: ./installer/package-linux.sh)"
fi

# Canonical layout keeps the Windows artifacts in dist/windows/ (with
# their own SHA256SUMS.txt); a setup directly in dist/ is also accepted.
WINDOWS_PATH=""
for cand in "$DIST_DIR/windows/$WINDOWS_NAME" "$DIST_DIR/$WINDOWS_NAME"; do
    [ -f "$cand" ] && { WINDOWS_PATH=$cand; break; }
done
if [ -n "$WINDOWS_PATH" ]; then
    if [ -s "$WINDOWS_PATH" ]; then
        pass "windows installer exists and is non-empty: ${WINDOWS_PATH#"$DIST_DIR"/} ($(wc -c < "$WINDOWS_PATH" | tr -d ' ') bytes); built, NOT yet proven on real Windows"
    else
        fail "windows installer is empty (0 bytes): $WINDOWS_NAME"
    fi
    WIN_SUMS="$(dirname -- "$WINDOWS_PATH")/SHA256SUMS.txt"
    if [ -f "$WIN_SUMS" ] && (cd "$(dirname -- "$WINDOWS_PATH")" && sha256sum -c --quiet SHA256SUMS.txt 2>/dev/null); then
        pass "windows SHA256SUMS.txt verifies: ${WIN_SUMS#"$DIST_DIR"/}"
    else
        fail "windows SHA256SUMS.txt missing or does not verify next to $WINDOWS_NAME"
    fi
else
    warn "windows installer not present: $WINDOWS_NAME — not built here and NOT proven on real Windows; list it as unproven, do not claim it"
fi

if [ -z "$ARTIFACTS" ]; then
    fail "no release artifacts at all in $DIST_DIR"
fi

# --- 2. two-number version in every artifact name ----------------------------
printf '%s\n' "$ARTIFACTS" | while IFS= read -r name; do
    [ -n "$name" ] || continue
    # Three-number version anywhere (v0.1.0, 0.1.0) is forbidden user-visible.
    if printf '%s' "$name" | grep -Eq '(^|[^0-9])v?[0-9]+\.[0-9]+\.[0-9]+([^0-9]|$)'; then
        echo "FAIL  three-number version in artifact name: $name (user-visible versions are exactly two numbers, e.g. $VERSION)" >&2
        echo "x" >> "${TMPDIR:-/tmp}/.verify-release-fails.$$"
        continue
    fi
    case "$name" in
        *-"$VERSION"-*|*-"$VERSION".*)
            echo "PASS  two-number version $VERSION in name: $name" ;;
        *-v[0-9]*.[0-9]*-*)
            echo "FAIL  wrong version in artifact name: $name (expected $VERSION)" >&2
            echo "x" >> "${TMPDIR:-/tmp}/.verify-release-fails.$$" ;;
        *)
            echo "FAIL  no version in artifact name: $name (expected ...-$VERSION-...)" >&2
            echo "x" >> "${TMPDIR:-/tmp}/.verify-release-fails.$$" ;;
    esac
done
# Collect failures recorded by the subshell above (POSIX sh pipelines run in
# a subshell, so FAILS cannot be incremented directly inside the loop).
FAIL_MARKER="${TMPDIR:-/tmp}/.verify-release-fails.$$"
if [ -f "$FAIL_MARKER" ]; then
    FAILS=$((FAILS + $(wc -l < "$FAIL_MARKER" | tr -d ' ')))
    rm -f "$FAIL_MARKER"
fi

# --- 3. checksums --------------------------------------------------------------
if [ -f "$DIST_DIR/SHA256SUMS.txt" ]; then
    if sh "$SCRIPT_DIR/make-checksums.sh" --check "$DIST_DIR" > "${TMPDIR:-/tmp}/.verify-sums.$$" 2>&1; then
        pass "SHA256SUMS.txt verifies and covers exactly the artifacts present"
    else
        fail "SHA256SUMS.txt verification failed:"
        sed 's/^/      /' "${TMPDIR:-/tmp}/.verify-sums.$$" >&2
    fi
    rm -f "${TMPDIR:-/tmp}/.verify-sums.$$"
else
    fail "SHA256SUMS.txt missing in $DIST_DIR (generate: release/make-checksums.sh $DIST_DIR)"
fi

# Per-file .sha256 sidecars, when present, must agree with the real hash.
for sidecar in "$DIST_DIR"/*.sha256; do
    [ -f "$sidecar" ] || continue
    target=${sidecar%.sha256}
    sname=$(basename -- "$sidecar")
    if [ ! -f "$target" ]; then
        fail "sidecar $sname has no matching artifact $(basename -- "$target")"
        continue
    fi
    recorded=$(awk 'NR==1 {print $1}' "$sidecar")
    actual=$(hash_file "$target")
    if [ "$recorded" = "$actual" ]; then
        pass "sidecar checksum matches: $sname"
    else
        fail "sidecar checksum MISMATCH: $sname (recorded hash != computed hash; values not printed)"
    fi
done

# --- secret-name predicate (shared by dist scan and archive scan) -------------
# $1 = path/name to test. Returns 0 if the name looks like a secret/key file.
is_secret_name() {
    base=$(basename -- "$1")
    lower=$(printf '%s' "$base" | tr 'ABCDEFGHIJKLMNOPQRSTUVWXYZ' 'abcdefghijklmnopqrstuvwxyz')
    case "$1" in
        */.aws/*|*/.ssh/*|*/.gnupg/*|.aws/*|.ssh/*|.gnupg/*) return 0 ;;
    esac
    case "$lower" in
        .env|.env.*|*.env|*.pem|*.key|*.p12|*.pfx|*.keystore|*.jks|\
        id_rsa*|id_ed25519*|id_ecdsa*|id_dsa*|\
        credentials|credentials.*|*credentials*|\
        *secret*|*.secret|\
        *private*key*|*api*key*|*access*token*|*.token|\
        .netrc|.npmrc|.pypirc) return 0 ;;
    esac
    return 1
}

# --- 5a. no secret-named files sitting in dist/ --------------------------------
for f in "$DIST_DIR"/* "$DIST_DIR"/.[!.]*; do
    [ -e "$f" ] || continue
    if is_secret_name "$f"; then
        fail "secret-looking file in dist/: $(basename -- "$f") — remove it, never ship it"
    fi
    case "$(basename -- "$f")" in
        *-FA.*) fail "non-English (-FA) file in dist/: $(basename -- "$f") — shipped product is English only, never ship it" ;;
    esac
done

# --- 4+5b. archive contents -----------------------------------------------------
WORK=$(mktemp -d "${TMPDIR:-/tmp}/unified-verify.XXXXXX") || exit 1
trap 'rm -rf "$WORK"' EXIT INT TERM

# High-confidence secret content patterns. Names only are reported, never
# the matched value. Kept deliberately narrow to avoid false positives on
# documentation that merely talks about keys/tokens.
scan_extracted() {
    # $1 = extracted root, $2 = archive display name
    root=$1; label=$2
    # Private-key headers: search every extracted file as binary-safe text.
    hits=$(grep -rlE -- 'BEGIN [A-Z ]*PRIVATE KEY' "$root" 2>/dev/null || true)
    if [ -n "$hits" ]; then
        printf '%s\n' "$hits" | while IFS= read -r h; do
            echo "FAIL  private-key material inside $label: ${h#"$root"/} (value not printed)" >&2
            echo "x" >> "${TMPDIR:-/tmp}/.verify-release-fails.$$"
        done
    fi
    # Token shapes, text files only (the compiled binary is excluded to
    # avoid false positives from embedded strings).
    find "$root" -type f \( -name '*.md' -o -name '*.txt' -o -name '*.sh' \
        -o -name '*.json' -o -name '*.toml' -o -name '*.yaml' -o -name '*.yml' \
        -o -name '*.ps1' -o -name '*.nsi' -o -name '*.ini' -o -name '*.cfg' \) \
        -print 2>/dev/null | while IFS= read -r tf; do
        if grep -Eq -- 'AKIA[0-9A-Z]{16}|ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{30,}|sk-[A-Za-z0-9]{32,}' "$tf" 2>/dev/null; then
            echo "FAIL  API-token-shaped secret inside $label: ${tf#"$root"/} (value not printed)" >&2
            echo "x" >> "${TMPDIR:-/tmp}/.verify-release-fails.$$"
        fi
    done
}

check_tarball() {
    tb=$1; name=$(basename -- "$tb")
    listing="$WORK/$name.list"
    if ! tar -tzf "$tb" > "$listing" 2>"$WORK/tar.err"; then
        fail "tarball is not a readable .tar.gz: $name"
        sed 's/^/      /' "$WORK/tar.err" >&2
        return
    fi
    if [ ! -s "$listing" ]; then
        fail "tarball is empty: $name"
        return
    fi
    pass "tarball readable: $name ($(wc -l < "$listing" | tr -d ' ') entries)"

    # Path safety: no absolute paths, no traversal.
    if grep -Eq '^/' "$listing"; then
        fail "tarball $name contains absolute paths"
    fi
    if grep -Eq '(^|/)\.\.(/|$)' "$listing"; then
        fail "tarball $name contains '..' path traversal entries"
    fi

    # Entry types: only regular files and directories are sane here.
    types=$(tar -tvzf "$tb" 2>/dev/null | cut -c1 | LC_ALL=C sort -u | tr -d '\n')
    case "$types" in
        *[!d-]*)
            fail "tarball $name contains non-regular entries (types seen: $types; symlinks/hardlinks/devices/fifos are not allowed in this package)" ;;
        *)
            pass "tarball $name entry types sane (files/directories only)" ;;
    esac

    # Single top-level directory, named for the package.
    tops=$(sed 's|/.*||' "$listing" | LC_ALL=C sort -u)
    top_count=$(printf '%s\n' "$tops" | grep -c .)
    expected_top="unified-$VERSION-linux-x86_64"
    if [ "$top_count" -ne 1 ]; then
        fail "tarball $name must have exactly one top-level directory, found $top_count: $(printf '%s' "$tops" | tr '\n' ' ')"
    elif [ "$tops" != "$expected_top" ]; then
        # A differently-named single top dir is only acceptable for a
        # non-Linux tarball; the primary Linux tarball must match exactly.
        if [ "$name" = "$LINUX_NAME" ]; then
            fail "tarball $name top-level directory is '$tops', expected '$expected_top'"
        else
            warn "tarball $name top-level directory is '$tops' (not '$expected_top')"
        fi
    else
        pass "tarball $name single top-level directory: $expected_top/"
    fi

    # Required payload for the primary Linux package.
    if [ "$name" = "$LINUX_NAME" ]; then
        for req in unified install.sh uninstall.sh README.md LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md OFL.txt; do
            if grep -qxF "$expected_top/$req" "$listing"; then
                pass "tarball $name contains $expected_top/$req"
            else
                fail "tarball $name is missing required file: $expected_top/$req"
            fi
        done
    fi

    # Secret-looking names inside the archive.
    while IFS= read -r entry; do
        [ -n "$entry" ] || continue
        if is_secret_name "$entry"; then
            fail "secret-looking file inside $name: $entry — never ship it"
        fi
        case "$entry" in
            *-FA.*) fail "non-English (-FA) file inside $name: $entry — shipped product is English only, never ship it" ;;
        esac
    done < "$listing"

    # Extract (only after the traversal checks above) and scan contents.
    # Never extract if traversal/absolute entries were found.
    if grep -Eq '^/|(^|/)\.\.(/|$)' "$listing"; then
        fail "refusing to extract $name for content scan: unsafe paths present"
        return
    fi
    dest="$WORK/extract-$name"
    mkdir -p "$dest"
    if tar --version 2>/dev/null | grep -q "GNU tar"; then
        tar --no-same-owner --no-same-permissions -xzf "$tb" -C "$dest" 2>"$WORK/tar.err" || {
            fail "could not extract $name for content scan"; sed 's/^/      /' "$WORK/tar.err" >&2; return; }
    else
        tar -xzf "$tb" -C "$dest" 2>"$WORK/tar.err" || {
            fail "could not extract $name for content scan"; sed 's/^/      /' "$WORK/tar.err" >&2; return; }
    fi
    # The shipped binary must be a real, non-empty file.
    if [ "$name" = "$LINUX_NAME" ]; then
        if [ -s "$dest/$expected_top/unified" ]; then
            pass "shipped binary non-empty: $expected_top/unified ($(wc -c < "$dest/$expected_top/unified" | tr -d ' ') bytes)"
        else
            fail "shipped binary missing or empty inside $name"
        fi
    fi
    before=0
    [ -f "${TMPDIR:-/tmp}/.verify-release-fails.$$" ] && \
        before=$(wc -l < "${TMPDIR:-/tmp}/.verify-release-fails.$$" | tr -d ' ')
    scan_extracted "$dest" "$name"
    after=0
    [ -f "${TMPDIR:-/tmp}/.verify-release-fails.$$" ] && \
        after=$(wc -l < "${TMPDIR:-/tmp}/.verify-release-fails.$$" | tr -d ' ')
    if [ "$after" -eq "$before" ]; then
        pass "no secret material found inside $name"
    fi
}

for tb in "$DIST_DIR"/*.tar.gz "$DIST_DIR"/*.tgz; do
    [ -f "$tb" ] || continue
    check_tarball "$tb"
done

# Zip archives: name/secret scan of the listing when unzip is available.
for zb in "$DIST_DIR"/*.zip; do
    [ -f "$zb" ] || continue
    zname=$(basename -- "$zb")
    if command -v unzip >/dev/null 2>&1; then
        if unzip -l "$zb" > "$WORK/zip.list" 2>&1; then
            pass "zip readable: $zname"
            # Extract entry names (last column) for the secret-name scan.
            awk 'NR>3 && NF>=4 {print $NF}' "$WORK/zip.list" | while IFS= read -r entry; do
                if is_secret_name "$entry"; then
                    echo "FAIL  secret-looking file inside $zname: $entry — never ship it" >&2
                    echo "x" >> "${TMPDIR:-/tmp}/.verify-release-fails.$$"
                fi
                case "$entry" in
                    /*|../*|*/../*|*/..)
                        echo "FAIL  unsafe path inside $zname: $entry" >&2
                        echo "x" >> "${TMPDIR:-/tmp}/.verify-release-fails.$$" ;;
                esac
            done
        else
            fail "zip is not readable: $zname"
        fi
    else
        warn "unzip not available; contents of $zname not inspected (name/checksum checks still applied)"
    fi
done

# Collect any subshell-recorded failures (secret scans, zip scan).
if [ -f "${TMPDIR:-/tmp}/.verify-release-fails.$$" ]; then
    FAILS=$((FAILS + $(wc -l < "${TMPDIR:-/tmp}/.verify-release-fails.$$" | tr -d ' ')))
    rm -f "${TMPDIR:-/tmp}/.verify-release-fails.$$"
fi

# --- 6. SBOM (CycloneDX), when present ---------------------------------------
SBOM_NAME="unified-$VERSION-sbom.cdx.json"
if [ -f "$DIST_DIR/$SBOM_NAME" ]; then
    if [ ! -s "$DIST_DIR/$SBOM_NAME" ]; then
        fail "SBOM is empty (0 bytes): $SBOM_NAME"
    elif command -v python3 >/dev/null 2>&1; then
        if SBOM_PATH="$DIST_DIR/$SBOM_NAME" SBOM_VERSION="${VERSION#v}" python3 -c '
import json, os, sys
with open(os.environ["SBOM_PATH"], encoding="utf-8") as fh:
    doc = json.load(fh)
assert doc.get("bomFormat") == "CycloneDX", "bomFormat is not CycloneDX"
comp = doc.get("metadata", {}).get("component", {})
assert comp.get("name") == "unified", "metadata component is not unified"
assert comp.get("version") == os.environ["SBOM_VERSION"], "SBOM product version mismatch"
assert doc.get("components"), "SBOM has no components"
print(len(doc["components"]))
' > "${TMPDIR:-/tmp}/.verify-sbom.$$" 2>"${TMPDIR:-/tmp}/.verify-sbom-err.$$"; then
            pass "SBOM valid CycloneDX for unified $VERSION: $SBOM_NAME ($(cat "${TMPDIR:-/tmp}/.verify-sbom.$$") components)"
        else
            fail "SBOM invalid: $SBOM_NAME ($(tail -n 1 "${TMPDIR:-/tmp}/.verify-sbom-err.$$"))"
        fi
        rm -f "${TMPDIR:-/tmp}/.verify-sbom.$$" "${TMPDIR:-/tmp}/.verify-sbom-err.$$"
    else
        warn "python3 not available; SBOM $SBOM_NAME present but not validated"
    fi
else
    warn "SBOM not present: $SBOM_NAME - generate it (python3 release/make-sbom.py) before publishing; the release workflow does this and will not publish without it"
fi

# Unknown stray files in dist/ are a warning, not a failure — but they must
# be looked at before publishing, so they are never silent.
for f in "$DIST_DIR"/*; do
    [ -e "$f" ] || continue
    b=$(basename -- "$f")
    case "$b" in
        *.tar.gz|*.tgz|*.zip|*.exe|*.msi|*.dmg|*.AppImage|*.deb|*.rpm|\
        *.cdx.json|SHA256SUMS.txt|*.sha256|windows) ;;
        *) warn "unrecognised file in dist/: $b — confirm it belongs in the release or remove it" ;;
    esac
done

# English-only gate over the artifacts themselves (tarball members and
# binary string clusters; see scripts/english-gate.py for scope/limits).
if [ -f "$REPO_DIR/scripts/english-gate.py" ] && command -v python3 >/dev/null 2>&1; then
    if python3 "$REPO_DIR/scripts/english-gate.py" "$DIST_DIR"; then
        pass "english-gate: artifacts are English only"
    else
        fail "english-gate: Arabic-script or non-English (-FA) content in artifacts (see above)"
    fi
else
    warn "english-gate not run (scripts/english-gate.py or python3 missing); English-only state unproven"
fi

echo "----------------------------------------------------------------"
if [ "$FAILS" -eq 0 ]; then
    echo "verify-release: RESULT PASS (0 failures, $WARNS warning(s)) for $VERSION in $DIST_DIR"
    [ "$WARNS" -gt 0 ] && echo "verify-release: warnings above must be resolved or honestly listed as unproven before publishing"
    exit 0
fi
echo "verify-release: RESULT FAIL ($FAILS failure(s), $WARNS warning(s)) for $VERSION in $DIST_DIR" >&2
exit 1
