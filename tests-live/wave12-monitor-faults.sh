#!/bin/sh
# Wave 12 lane 9: monitor completeness fault-injection ideas as a light
# static harness (no build by default). WAVE12_CARGO=1 additionally runs
# the real monitor_faults suite in unified-core (heavier; coordinator).
# --strict exits 1 when any GAP is present.
set -u
cd "$(dirname "$0")/.." || exit 2
STRICT=0
[ "${1:-}" = "--strict" ] && STRICT=1
python3 - "$STRICT" <<'PY'
import re, sys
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

faults = read("crates/core/src/monitor_faults.rs")
monitor = read("crates/core/src/bug_monitor.rs")

# Capability registry: exactly the wave-11 claim, unique, 28 -> 50.
m = re.search(r"MONITOR_CAPABILITIES: &\[&str\] = &\[(.*?)\n\];", faults, re.S)
caps = re.findall(r'^\s*"([^"]+)",', m.group(1), re.M) if m else []
report(len(caps) == 50 and len(set(caps)) == 50,
       "monitor capabilities = 50 unique", f"counted {len(caps)}")
report("CAPABILITIES_BEFORE_WAVE11: usize = 28" in faults,
       "capabilities before wave 11 = 28")

# Fault catalog breadth: every shipped section must have ground truth.
catalog = re.findall(r"fault\(S::(\w+),", faults)
sections = sorted(set(catalog))
report(len(catalog) >= 34, "fault catalog size", f"{len(catalog)} faults, sections {sections}")
for needed in ["Telegram", "Skills", "Engines", "Agent"]:
    report(needed in sections, f"fault catalog covers {needed.lower()}",
           "no ground-truth fault; section added after the 9-section taxonomy")

# Taxonomy: a first-class section must not be Custom, because the
# summary counts every Custom event as a taxonomy violation.
allm = re.search(r"pub const ALL: \[Section; (\d+)\]", monitor)
report(bool(allm) and int(allm.group(1)) >= 10,
       "Section::ALL includes telegram-era sections",
       f"ALL has {allm.group(1) if allm else '?'} sections; telegram is Custom(\"telegram\")")
report('Section::Custom("telegram"' not in read("crates/unified/src/main.rs"),
       "telegram events are not taxonomy violations",
       "Custom section => summary taxonomy_violations for every telegram event")

# Leak shapes the monitor must recognise in free text.
report("bot" in monitor and re.search(r"\\d\{5,\}:\[|telegram.*token.*shape|is_telegram_token", monitor, re.I) is not None,
       "bare telegram bot-token shape redacted",
       "looks_like_secret has no <digits>:<35-char> shape and exempts hyphenated long tokens")
report("!t.contains('-')" not in monitor,
       "hyphenated long token not exempt from secret shape",
       "looks_like_secret: >=32 chars with '-' never trips the entropy rule")

print(f"wave12-monitor-faults: {len(gaps)} gap(s): {', '.join(gaps) if gaps else 'none'}")
sys.exit(1 if (strict and gaps) else 0)
PY
rc=$?
if [ "${WAVE12_CARGO:-0}" = "1" ]; then
  export PATH="$HOME/.cargo/bin:$PATH"
  CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" cargo test -p unified-core monitor_faults || rc=1
else
  echo "SKIP cargo monitor_faults suite (set WAVE12_CARGO=1)"
fi
exit $rc
