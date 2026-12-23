# Wave-14 orchestration live proof

Run: `bash tests-live/orchestration-wave14/run.sh`
(evidence in `evidence.log`, refreshed each run).

## What runs

1. The real shipped `unified` binary, when present
   (`UNIFIED_BIN` or `target/debug/unified`): `dag-demo` through
   the gateway echo model, `verify` with orchestration criteria,
   and `skills count`, all under a throwaway `UNIFIED_HOME`.
2. `crates/orchestration/examples/wave14_live.rs`, twice
   (monitor-cycle repeat, fresh temp state each run):

   - natural-language multi-step request
   - deterministic planner (`crates/orchestration/src/planner.rs`):
     sequential clauses, an `in parallel` clause sharing
     dependencies, and a parenthesised sub-step group becoming a
     sub-workflow container
   - sub-workflow DAG expansion/rewiring (7 leaves)
   - real tool execution: `sum_numbers`, `checksum`, and
     `write_artifact` (real file, read-back checked)
   - failure injection: transient provider error on the
     arithmetic check; verifier rejection on the verify step
   - shared budget exhaustion after 3 model calls, then resume
     from per-node checkpoints with a raised cap — completed
     nodes are not re-run and tool dispatch stays exactly-once
     (including a repeated call id served from the dispatch cache)
   - recovery: node retry after the transient failure, verifier
     repair round, verified final text + artifact bytes on disk
   - per-node budget cap: a greedy node stopped by its own
     1-call cap while its sibling completes
   - complete monitor timeline: sequence continuity, every
     start closed exactly once, parent linkage, exact failure
     causes (`TASK_PROVIDER_TRANSIENT_NETWORK`,
     `TASK_BUDGET_EXHAUSTED_CONFIG`), and no request, prompt,
     error, or result text in the monitor file

## Honest limits

- The model is a scripted in-process provider. This proves the
  orchestration chain end to end, not a live website or gateway
  model acting as the agent brain.
- The planner is rule-based: it structures explicit sequencing
  (`;`, `then`, `finally`, numbering, `in parallel`,
  `(sub-step, sub-step)` groups) and fails closed on requests it
  cannot structure. Free-form decomposition remains a model job.
- The planner is not yet exposed as a `unified` CLI command;
  wiring it into the binary is outside this lane's file ownership.
- No Windows proof.
