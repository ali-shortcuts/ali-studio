#!/bin/sh
# Wave 11 skills live proof: unit/integration tests, measurable
# count assertions, and representative filter graphs from every
# variant family run through the real ffmpeg binary (when present).
set -eu
cd "$(dirname "$0")/../.."
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=2

cd crates/skills
cargo test --offline
cargo run --offline --quiet --bin skills-count -- --json > /tmp/wave11-skills-count.json
cargo run --offline --quiet --bin skills-count -- --sample-filters > /tmp/wave11-skills-filters.tsv
cd ../..

python3 - <<'PY'
import json, shutil, subprocess, sys

report = json.load(open("/tmp/wave11-skills-count.json"))
assert report["total"] == report["native"] + report["engine_driven"], report
assert report["tested"] == report["native"], report
assert report["descriptor_only"] == report["engine_driven"], report
assert report["native"] >= 3000, report["native"]
print(f"count OK: total={report['total']} native={report['native']} "
      f"engine-driven={report['engine_driven']} tested={report['tested']}")

if not shutil.which("ffmpeg"):
    print("ffmpeg not found: filter-graph live check SKIPPED (not passed)")
    sys.exit(0)

audio_families = {"audio-eq", "loudnorm-target"}
two_input = {"watermark-overlay", "xfade-transition"}
checked = 0
for line in open("/tmp/wave11-skills-filters.tsv"):
    family, skill_id, graph = line.rstrip("\n").split("\t")
    if family in audio_families:
        cmd = ["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
               "sine=frequency=440:duration=1", "-af", graph, "-f", "null", "-"]
    elif family in two_input:
        cmd = ["ffmpeg", "-v", "error",
               "-f", "lavfi", "-i", "testsrc=size=320x240:rate=10:duration=6",
               "-f", "lavfi", "-i", "testsrc=size=320x240:rate=10:duration=6",
               "-filter_complex", graph, "-frames:v", "5", "-f", "null", "-"]
        if family == "xfade-transition":
            cmd[cmd.index("-frames:v"):cmd.index("-frames:v")] = ["-map", "[vout]"]
    else:
        cmd = ["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
               "testsrc=size=640x360:rate=10:duration=1",
               "-vf", graph, "-frames:v", "3", "-f", "null", "-"]
    result = subprocess.run(cmd, capture_output=True, text=True)
    if result.returncode != 0:
        print(f"FAIL {family} {skill_id}: {graph}\n{result.stderr.strip()}")
        sys.exit(1)
    print(f"ffmpeg OK {family}: {skill_id}")
    checked += 1
print(f"ffmpeg live check: {checked} representative filter graphs ran clean")
PY
