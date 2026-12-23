# Wave-11 orchestration live proof

Runs `crates/orchestration/examples/wave11_live.rs` twice
(monitor-cycle repeat) and tees output to `evidence.log`.

Scenarios: bounded conditional loop early exit, conditional branch
exactly-one-side, shared call budget as a total across resume,
missing-primary checkpoint recovery from backup, exactly-once
dispatch-id conflict refusal. MockProvider only — no live model,
website, or Windows proof is claimed here.

Run: `bash tests-live/wave11-orchestration/run.sh`
