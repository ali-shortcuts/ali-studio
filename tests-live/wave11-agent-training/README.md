# Wave 11 agent-training checks

`run.sh` runs the crate tests (10) and prints the before/after eval
report JSON (40 held-out tasks). Expected: overall 0.294 -> 0.965,
route accuracy 0.175 -> 1.000. Fixture planners only; live-model
improvement is unproven (see `docs/agent-training-wave11.md`).
