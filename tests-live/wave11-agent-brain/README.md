# Wave 11 agent-brain live check

Trains the agent's own native neural router/planner (`crates/agent-brain`,
137,279 parameters, hand-written backpropagation + Adam in pure Rust, no
external model weights, no external ML crates) and measures it honestly:

- before (untrained) vs after (trained) on 720 held-out examples whose
  phrasing templates were never trained on;
- a 30-item hand-written probe set (`probe.tsv`) of novel phrasings;
- continuous learning three ways: ungated single-example updates (shown to
  damage routing), gated updates (evaluate-then-keep-or-rollback), and
  replay learning (outcomes mixed with original training data).

Run: `bash run.sh` -- writes `results.txt` next to this file.
Weights are written to a temp file and deleted; no weights are packaged.

See `docs/agent-brain-wave11.md` for architecture, numbers, and limits.
