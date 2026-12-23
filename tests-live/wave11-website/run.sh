#!/usr/bin/env bash
# Wave 11 website-models: fixture adversarial tests + CDP presence
# probe (read-only) + English-only audit of owned files.
# Never launches a browser (one-browser rule).
set -u
cd "$(dirname "$0")"
ROOT="$(cd ../.. && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
FAIL=0

echo "== CDP presence (read-only, no launch) =="
python3 check.py || FAIL=1

echo "== wave11 fixture tests =="
(cd "$ROOT" && CARGO_BUILD_JOBS=2 cargo test -p unified-website wave11) || FAIL=1

echo "== English-only audit (owned files) =="
python3 - "$ROOT/crates/website" "$ROOT/docs/website-wave11.md" <<'PY' || FAIL=1
import pathlib, sys
bad = []
for arg in sys.argv[1:]:
    p = pathlib.Path(arg)
    files = [p] if p.is_file() else [f for f in p.rglob("*.rs")]
    for f in files:
        for i, line in enumerate(f.read_text(errors="ignore").splitlines(), 1):
            for ch in line:
                o = ord(ch)
                if (0x0600 <= o <= 0x06FF or 0x0750 <= o <= 0x077F or
                        0x08A0 <= o <= 0x08FF or 0xFB50 <= o <= 0xFDFF or
                        0xFE70 <= o <= 0xFEFF):
                    bad.append(f"{f}:{i} U+{o:04X}")
print("\n".join(bad) if bad else "clean: no Arabic-script characters in owned files")
sys.exit(1 if bad else 0)
PY

[ "$FAIL" = "0" ] && echo "ALL WAVE11 WEBSITE CHECKS PASSED" || echo "WAVE11 WEBSITE CHECKS FAILED"
exit "$FAIL"
