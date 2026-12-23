# Wave 11 monitor-cycle suite (simulated)

Runnable form of Ali's monitor-cycle rule for the one unified
`bugs.jsonl`: inject ground-truth faults across all nine sections,
mutate a healthy file to simulate missing events, and compare the
monitor's findings against ground truth. Also covers cause
classification confidence, secret/PII/message-text leak adversaries
(write side and every read-side view), and issue grouping quality.

The suite itself lives in core (`crates/core/src/monitor_faults.rs`)
so it runs with the normal test suite; this directory is the entry
point. Simulated/local only — no network, no real accounts, no real
secrets. Live proof on a real machine remains separate.

Run:

```sh
tests-live/wave11-monitor/run.sh
```

See `docs/monitor-wave11.md` for the capability delta (28 → 50),
root-cause fixes, grouping v2 migration, and the trace waterfall
frontend API.
