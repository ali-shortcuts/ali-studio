#!/bin/sh
# Wave 12 lane 9: recount the 10x table inputs. Light grep/python only,
# no build. Lines/tests are depth signals, never capability ratios.
set -eu
cd "$(dirname "$0")/.." || exit 2
python3 - <<'PY'
import os, re
def read(p):
    try:
        return open(p, encoding="utf-8", errors="ignore").read()
    except OSError:
        return ""
print("crate lines #[test]  (ali-studio = vendored original, listed apart)")
tot_l = tot_t = 0
for c in sorted(os.listdir("crates")):
    lines = tests = 0
    for dp, dirs, fs in os.walk(f"crates/{c}"):
        dirs[:] = [d for d in dirs if d != "target"]
        for f in fs:
            if f.endswith(".rs"):
                s = read(os.path.join(dp, f))
                lines += s.count("\n"); tests += s.count("#[test]")
    print(f"{c:16s} {lines:7d} {tests:5d}")
    if c != "ali-studio":
        tot_l += lines; tot_t += tests
print(f"{'TOTAL non-vendored':16s} {tot_l:7d} {tot_t:5d}")
print("scanner catalog checks:", read("crates/scanner/src/catalog.rs").count("check!"))
print("media TOOL_NAMES:", re.search(r"TOOL_NAMES: \[&str; (\d+)\]",
      read("crates/ali-studio/src/mcp.rs")).group(1))
cli = read("crates/unified/src/wave10.rs")
block = re.search(r"CLI_COMMANDS.*?\[&str\]\)\] = &\[(.*?)\n\];", cli, re.S)
print("CLI registry top-level:", len(re.findall(r'^\s*\("', block.group(1), re.M)) if block else "?")
faults = read("crates/core/src/monitor_faults.rs")
caps = re.search(r"MONITOR_CAPABILITIES: &\[&str\] = &\[(.*?)\n\];", faults, re.S)
print("monitor capabilities:", len(re.findall(r'^\s*"', caps.group(1), re.M)) if caps else "?")
print("monitor fault catalog:", len(re.findall(r"fault\(S::", faults)))
print("note: skills 7283 = 48 hand-written + 7033 templated variants + 202 engine-driven (docs/skills-wave11.md); variants are not 10x breadth")
PY
