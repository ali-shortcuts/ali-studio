#!/bin/sh
# Wave 12 lane 9: light adversarial gates (no build). Report-only by
# default; --strict exits 1 when any GAP is present, for coordinator CI.
# WAVE12_DIST=1 also runs the slow dist english-gate (~1 min).
set -u
cd "$(dirname "$0")/.." || exit 2
STRICT=0
[ "${1:-}" = "--strict" ] && STRICT=1
python3 - "$STRICT" <<'PY'
import os, re, subprocess, sys
strict = sys.argv[1] == "1"
gaps = []
def report(ok, name, detail=""):
    print(("PASS " if ok else "GAP  ") + name + ((" -- " + detail) if detail else ""))
    if not ok:
        gaps.append(name)
def read(p):
    try:
        return open(p, encoding="utf-8", errors="ignore").read()
    except OSError:
        return ""

# 1. Shipped-source English gate (fast surface list).
r = subprocess.run(["python3", "scripts/english-gate.py", "--source"],
                   capture_output=True, text=True)
report(r.returncode == 0, "english-gate --source", r.stdout.strip().splitlines()[-1] if r.stdout.strip() else r.stderr.strip()[:120])

# 2. Companion extension is user-facing but outside the gate's source
#    surfaces and outside dist; Arabic-script UI text there is a gap
#    against the English-only product rule until Ali decides otherwise.
arabic = re.compile(r"[\u0600-\u06ff\u0750-\u077f\u08a0-\u08ff]")
for p in ["companion/popup.js", "companion/popup.html", "companion/background.js"]:
    hits = [i + 1 for i, l in enumerate(read(p).splitlines()) if arabic.search(l)]
    report(not hits, f"english-only {p}", f"arabic-script lines {hits[:6]}" if hits else "")

# 3. Two-number version: ali-studio VERSION must not be the raw Cargo
#    three-number package version if it is printed / served.
lib = read("crates/ali-studio/src/lib.rs")
main = read("crates/ali-studio/src/main.rs")
leak = 'pub const VERSION: &str = env!("CARGO_PKG_VERSION")' in lib and "{VERSION}" in main
report(not leak, "ali-studio version two-number",
       "VERSION=CARGO_PKG_VERSION (0.1.0) printed in usage/version/doctor" if leak else "")

# 4. Three-number version strings on shipped text surfaces.
pat = re.compile(r"\bv\d+\.\d+\.\d+\b")
bad = []
for p in ["README.md", "docs/USER-GUIDE-EN.md", "webchat/index.html",
          "webchat/app.js", "webchat/logic.js", "installer/install.sh",
          "installer/uninstall.sh", "installer/windows/unified.nsi"]:
    for i, l in enumerate(read(p).splitlines(), 1):
        if pat.search(l):
            bad.append(f"{p}:{i}")
report(not bad, "no three-number version on shipped text", ", ".join(bad[:8]))

# 5. Secret-redaction surfaces outside the monitor (wave-11 L2 recheck).
uni = read("crates/unified/src/main.rs")
m = re.search(r"fn scrub_url.*?\n\}\n", uni, re.S)
report(bool(m) and "path" not in m.group(0).split("format!")[-1],
       "scrub_url drops token-bearing path",
       "scrub_url keeps {path}; /bot<token>/ style URLs survive /admin/config" if m else "scrub_url not found")
err = read("crates/gateway/src/errors.rs")
report("redact_text" in err or "token=" in err.split("sanitize_message")[1][:2000] if "sanitize_message" in err else False,
       "gateway sanitize_message covers token=/password/cookie shapes",
       "sanitize_message only covers bearer/sk-/api_key markers")

# 6. Token in argv (visible in process list / shell history).
report("--token" not in main, "no --token argv surface",
       "ali-studio mcp-http [--token TOKEN] puts bearer token in argv" if "--token" in main else "")

# 7. README claim vs gate reality is checked only with the dist scan.
if os.environ.get("WAVE12_DIST") == "1":
    r = subprocess.run(["python3", "scripts/english-gate.py", "--dist", "dist"],
                       capture_output=True, text=True)
    report(r.returncode == 0, "english-gate --dist dist",
           r.stdout.strip().splitlines()[-1] if r.stdout.strip() else "")
    stale = "Artifact gate currently FAILS" in read("README.md")
    report(not (stale and r.returncode == 0), "README english-gate claim current",
           "README says artifact gate FAILS but --dist passes" if stale else "")
else:
    print("SKIP english-gate --dist (set WAVE12_DIST=1; ~1 min)")

print(f"wave12-audit-gates: {len(gaps)} gap(s): {', '.join(gaps) if gaps else 'none'}")
sys.exit(1 if (strict and gaps) else 0)
PY
