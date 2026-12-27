#!/bin/sh
# unified v0.1 — packaging lane self-test (fake binary, no cargo build).
# Covers: fresh install incl. webchat, non-TTY uninstall refusal,
# complete uninstall, upgrade preserving config/data, upgrade with a
# missing old uninstaller (state must stay in place), manifest
# traversal/symlink/newline attacks, moved-tree uninstall (owned paths
# rebased, incl. legacy manifest without a binary hash), foreign
# binary in a moved tree and copy-instead-of-move refusals (nothing
# removed, no false complete-removal claim), package-linux webchat
# contents, and english-gate short-Persian / UTF-16 detection.
# Usage: packaging/selftest.sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(dirname -- "$SCRIPT_DIR")
WORK=$(mktemp -d "${TMPDIR:-/tmp}/unified-pack-selftest.XXXXXX")
trap 'rm -rf "$WORK"' EXIT INT TERM
PASS=0
ok() { PASS=$((PASS + 1)); echo "ok $PASS - $*"; }
fail() { echo "FAIL: $*" >&2; exit 1; }

# Fake install source tree (tarball layout).
SRC="$WORK/src"; mkdir -p "$SRC/webchat"
cp "$REPO_DIR/installer/install.sh" "$REPO_DIR/installer/uninstall.sh" \
   "$REPO_DIR/installer/README.md" "$SRC/"
# Snapshot/upload routes may drop the executable bit; the tarball layout
# this simulates always ships both scripts executable.
chmod 755 "$SRC/install.sh" "$SRC/uninstall.sh"
cp "$REPO_DIR/LICENSE-MIT" "$REPO_DIR/LICENSE-APACHE" \
   "$REPO_DIR/THIRD-PARTY-NOTICES.md" "$SRC/"
cp "$REPO_DIR/crates/ali-studio/assets/OFL.txt" "$SRC/"
cp "$REPO_DIR/webchat/index.html" "$REPO_DIR/webchat/style.css" \
   "$REPO_DIR/webchat/logic.js" "$REPO_DIR/webchat/app.js" \
   "$REPO_DIR/webchat/README.md" "$SRC/webchat/"
printf '#!/bin/sh\necho unified v0.1\n' > "$SRC/unified"; chmod 755 "$SRC/unified"

PREFIX="$WORK/prefix"
"$SRC/install.sh" --prefix="$PREFIX" > /dev/null
[ -x "$PREFIX/bin/unified" ] || fail "binary not installed"
[ -f "$PREFIX/share/unified/webchat/index.html" ] || fail "webchat not installed"
ok "fresh install includes webchat"

# Non-TTY uninstall without --yes must refuse and delete nothing.
if echo y | "$PREFIX/share/unified/uninstall.sh" > /dev/null 2>&1; then
    fail "non-TTY uninstall without --yes succeeded"
fi
[ -x "$PREFIX/bin/unified" ] || fail "non-TTY uninstall deleted files"
ok "non-TTY uninstall without --yes refuses, nothing removed"

# Upgrade preserves config/data.
printf 'mine\n' > "$PREFIX/share/unified/config/settings.json"
mkdir -p "$PREFIX/share/unified/data/logs"
printf 'log\n' > "$PREFIX/share/unified/data/logs/x.log"
"$SRC/install.sh" --prefix="$PREFIX" > /dev/null
grep -qx mine "$PREFIX/share/unified/config/settings.json" || fail "upgrade lost config"
[ -f "$PREFIX/share/unified/data/logs/x.log" ] || fail "upgrade lost data"
ok "upgrade preserves config and data"

# Upgrade with missing old uninstaller: fail, state stays in place.
rm "$PREFIX/share/unified/uninstall.sh"
if "$SRC/install.sh" --prefix="$PREFIX" > /dev/null 2>&1; then
    fail "upgrade with missing uninstaller succeeded"
fi
grep -qx mine "$PREFIX/share/unified/config/settings.json" \
    || fail "missing-uninstaller upgrade stranded/lost config"
[ -f "$PREFIX/share/unified/data/logs/x.log" ] \
    || fail "missing-uninstaller upgrade stranded/lost data"
ls "$PREFIX"/.unified-upgrade.* > /dev/null 2>&1 \
    && fail "missing-uninstaller upgrade left a staging dir" || true
ok "upgrade with missing uninstaller leaves state in place"
cp "$SRC/uninstall.sh" "$PREFIX/share/unified/uninstall.sh"

# Manifest traversal: F entry escaping via .. must not delete the victim.
printf 'victim\n' > "$WORK/victim.txt"
printf 'F\t%s/../victim.txt\n' "$PREFIX" >> "$PREFIX/share/unified/manifest.txt"
# Manifest symlink attack: bin/ replaced by a symlink to a foreign dir.
"$PREFIX/share/unified/uninstall.sh" --yes > /dev/null
[ -f "$WORK/victim.txt" ] || fail "manifest traversal deleted outside prefix"
[ ! -e "$PREFIX" ] || fail "prefix remains after complete uninstall"
ok "manifest traversal skipped; complete uninstall leaves nothing"

PREFIX2="$WORK/prefix2"; FOREIGN="$WORK/foreign"
mkdir -p "$FOREIGN"; printf 'foreign\n' > "$FOREIGN/unified"
"$SRC/install.sh" --prefix="$PREFIX2" > /dev/null
rm -rf "$PREFIX2/bin"; ln -s "$FOREIGN" "$PREFIX2/bin"
# Symlinked bin/ is foreign: uninstall must fail honestly, delete
# nothing (tree stays, so it can be re-run), and never claim removal.
if OUT=$("$PREFIX2/share/unified/uninstall.sh" --yes 2>&1); then
    fail "symlinked bin/ uninstall succeeded"
fi
case "$OUT" in *"Nothing of unified remains"*) fail "symlinked bin/ falsely claimed complete removal" ;; esac
grep -qx foreign "$FOREIGN/unified" || fail "symlinked bin/ deleted foreign file"
[ -f "$PREFIX2/share/unified/manifest.txt" ] || fail "symlinked bin/ uninstall removed the tree"
ok "symlinked bin/ refused honestly, foreign file and tree preserved"
rm "$PREFIX2/bin"
"$PREFIX2/share/unified/uninstall.sh" --yes > /dev/null
[ ! -e "$PREFIX2" ] || fail "prefix remains after symlinked-bin recovery uninstall"
ok "uninstall recovers once the foreign symlinked bin/ is moved aside"

# Moved tree: whole prefix moved after install. Manifest still records
# the old prefix; uninstall must rebase owned paths and remove
# bin/unified instead of skipping it as outside-prefix while claiming
# nothing remains.
PREFIX3="$WORK/prefix3"; MOVED3="$WORK/moved3"
"$SRC/install.sh" --prefix="$PREFIX3" > /dev/null
mv "$PREFIX3" "$MOVED3"
OUT=$("$MOVED3/share/unified/uninstall.sh" --yes 2>&1) \
    || fail "moved-tree uninstall failed: $OUT"
case "$OUT" in *"moved install detected"*) ;; *) fail "moved tree not detected: $OUT" ;; esac
[ ! -e "$MOVED3" ] || fail "moved tree remains after uninstall: $(find "$MOVED3")"
ok "moved-tree uninstall rebases owned paths and leaves nothing"

# Moved tree with a legacy manifest (no H binary-hash line): the
# original location being gone is enough to rebase and remove owned.
PREFIX4="$WORK/prefix4"; MOVED4="$WORK/moved4"
"$SRC/install.sh" --prefix="$PREFIX4" > /dev/null
grep -v "^H$(printf '\t')" "$PREFIX4/share/unified/manifest.txt" > "$WORK/manifest4"
mv "$WORK/manifest4" "$PREFIX4/share/unified/manifest.txt"
mv "$PREFIX4" "$MOVED4"
"$MOVED4/share/unified/uninstall.sh" --yes > /dev/null \
    || fail "legacy-manifest moved-tree uninstall failed"
[ ! -e "$MOVED4" ] || fail "legacy moved tree remains after uninstall"
ok "moved-tree uninstall works with legacy manifest (no binary hash)"

# Foreign binary in a moved tree: hash mismatch must refuse, preserve
# the foreign binary and the whole tree, and claim nothing removed.
PREFIX5="$WORK/prefix5"; MOVED5="$WORK/moved5"
"$SRC/install.sh" --prefix="$PREFIX5" > /dev/null
mv "$PREFIX5" "$MOVED5"
printf 'foreign\n' > "$MOVED5/bin/unified"
if OUT=$("$MOVED5/share/unified/uninstall.sh" --yes 2>&1); then
    fail "foreign binary in moved tree uninstall succeeded"
fi
case "$OUT" in *"Nothing of unified remains"*) fail "foreign binary falsely claimed complete removal" ;; esac
grep -qx foreign "$MOVED5/bin/unified" || fail "foreign binary in moved tree was deleted"
[ -f "$MOVED5/share/unified/manifest.txt" ] || fail "foreign-binary refusal removed the tree"
ok "foreign binary in moved tree refused, nothing removed"
rm "$MOVED5/bin/unified"
"$MOVED5/share/unified/uninstall.sh" --yes > /dev/null
[ ! -e "$MOVED5" ] || fail "moved tree remains after foreign-binary recovery uninstall"
ok "moved-tree uninstall recovers once the foreign binary is moved aside"

# Copy instead of move: original install still exists, so the copy's
# uninstall must refuse and remove nothing from either tree.
PREFIX6="$WORK/prefix6"; COPY6="$WORK/copy6"
"$SRC/install.sh" --prefix="$PREFIX6" > /dev/null
cp -a "$PREFIX6" "$COPY6"
if OUT=$("$COPY6/share/unified/uninstall.sh" --yes 2>&1); then
    fail "copy-tree uninstall succeeded"
fi
case "$OUT" in *"Nothing of unified remains"*) fail "copy tree falsely claimed complete removal" ;; esac
[ -x "$PREFIX6/bin/unified" ] && [ -x "$COPY6/bin/unified" ] \
    || fail "copy-tree refusal removed a binary"
[ -f "$COPY6/share/unified/manifest.txt" ] || fail "copy-tree refusal removed the copy tree"
ok "copy instead of move refused, both trees preserved"
"$PREFIX6/share/unified/uninstall.sh" --yes > /dev/null
[ ! -e "$PREFIX6" ] || fail "original prefix remains after uninstall"

# Upgrade after a move: config preserved, and the carried-forward
# owned-directory records must be rebased so the final complete
# uninstall does not leave the new prefix behind empty.
PREFIX7="$WORK/prefix7"; MOVED7="$WORK/moved7"
"$SRC/install.sh" --prefix="$PREFIX7" > /dev/null
printf 'mine\n' > "$PREFIX7/share/unified/config/settings.json"
mv "$PREFIX7" "$MOVED7"
"$SRC/install.sh" --prefix="$MOVED7" > /dev/null
grep -qx mine "$MOVED7/share/unified/config/settings.json" \
    || fail "upgrade after move lost config"
"$MOVED7/share/unified/uninstall.sh" --yes > /dev/null
[ ! -e "$MOVED7" ] || fail "prefix remains after upgrade-after-move uninstall"
ok "upgrade after move preserves config; final uninstall leaves nothing"

# Newline in prefix is refused (manifest forgery).
NL_PREFIX="$WORK/bad
prefix"
if "$SRC/install.sh" --prefix="$NL_PREFIX" > /dev/null 2>&1; then
    fail "newline prefix accepted"
fi
ok "newline prefix refused"

# package-linux.sh tarball contains webchat/ (fake repo tree).
FAKE="$WORK/fakerepo"
mkdir -p "$FAKE/installer" "$FAKE/webchat" "$FAKE/target/release" \
         "$FAKE/crates/ali-studio/assets"
cp "$REPO_DIR/installer/package-linux.sh" "$REPO_DIR/installer/install.sh" \
   "$REPO_DIR/installer/uninstall.sh" "$REPO_DIR/installer/README.md" \
   "$FAKE/installer/"
cp "$REPO_DIR/LICENSE-MIT" "$REPO_DIR/LICENSE-APACHE" \
   "$REPO_DIR/THIRD-PARTY-NOTICES.md" "$FAKE/"
cp "$REPO_DIR/crates/ali-studio/assets/OFL.txt" "$FAKE/crates/ali-studio/assets/"
cp "$SRC/webchat/"* "$FAKE/webchat/"
cp "$SRC/unified" "$FAKE/target/release/unified"
sh "$FAKE/installer/package-linux.sh" --no-build > /dev/null
tar -tzf "$FAKE/dist/unified-v0.1-linux-x86_64.tar.gz" \
    | grep -qx 'unified-v0.1-linux-x86_64/webchat/index.html' \
    || fail "package-linux tarball omits webchat"
ok "package-linux tarball contains webchat"

# English gate: short Persian (UTF-8 + UTF-16) and UTF-16 text files.
python3 - "$REPO_DIR" "$WORK" <<'PY'
import pathlib, subprocess, sys
repo, work = sys.argv[1], pathlib.Path(sys.argv[2])
fa, fa2 = "\u0633\u0644\u0627\u0645", "\u062f\u0631"  # short Persian words, escaped
cases = {
    "a.bin": b"\x00" + fa.encode() + b"\x00",
    "b.bin": b"\x00\x00" + fa2.encode("utf-16-le") + b"\x00\x00",
    "c.md": ("hello " + fa + " world\n").encode("utf-16"),
    "d.md": ("hello " + fa + " world, a longer english line here\n").encode("utf-16-le"),
}
for name, data in cases.items():
    p = work / name
    p.write_bytes(data)
    r = subprocess.run(["python3", repo + "/scripts/english-gate.py", str(p)],
                       capture_output=True, text=True)
    assert r.returncode == 1, (name, r.returncode, r.stdout)
clean = work / "clean.bin"
clean.write_bytes(b"\x00hello world\x00")
r = subprocess.run(["python3", repo + "/scripts/english-gate.py", str(clean)],
                   capture_output=True, text=True)
assert r.returncode == 0, r.stdout
PY
ok "english-gate catches short Persian UTF-8/UTF-16 and UTF-16 text"

echo "packaging selftest: PASS ($PASS checks)"
