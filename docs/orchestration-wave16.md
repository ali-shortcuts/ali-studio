# Orchestration wave 16 (v0.1, local)

Lane D deepening of `crates/orchestration`: a composed mission
runner over the existing native agent/DAG/verifier/memory/budget/
checkpoint pieces, planner structure fixes for natural requests,
new verifier criteria, budget headroom, idempotent provenance
upsert, and a public monitor-timeline audit. English-only, no
GitHub work, no other crates touched.

## What changed

### Mission runner (`src/mission.rs`, new)

`run_mission(request, provider, tools, factory, config, cancel)`
chains the existing guarantees instead of re-wiring them per
caller:

1. Final criteria are validated first (assurance grammar) — a
   typo fails before planning or any model call.
2. `plan_request` builds the DAG; sub-workflows expand.
3. Provenance memory (optional): relevant current facts are
   recalled and injected as redacted context; superseded facts
   never surface and the mission's own earlier record is excluded
   (no self-confirmation). A corrupt memory file fails closed
   before execution.
4. `run_dag_pattern` executes with the caller's budget,
   checkpoint directory, human answers, and cancellation:
   bounded parallelism, node retries, HITL interrupts, shared
   token/cost budget, exactly-once dispatch, checkpoint resume.
5. `final_criteria` are stamped on the final sink node's verifier
   gate, so a miss is repaired inside the loop under budget; the
   completed final text is then re-checked with the full
   assurance layers (criteria + secret scan). A failed re-check
   is `MissionStatus::VerificationFailed` and nothing is
   remembered.
6. A completed, verified mission upserts its final text into
   provenance memory keyed by request fingerprint (repeat =
   no-op, changed result = supersede with history). Reload +
   upsert + save is one per-path locked section, so concurrent
   missions sharing a memory file do not lose records. A memory
   failure surfaces in `MissionOutcome::memory_error` and the
   monitor; it is never hidden and never downgrades verified
   work silently.

`MissionOutcome` carries the plan, DAG outcome, final
verification report, recalled facts, memory upsert, and
per-dimension budget headroom; `summary()` is a one-line,
text-free evidence string. One monitor sink drives planner, DAG,
verifier, memory, and the `mission-run` operation. `Err` is only
for caller/configuration faults (invalid criteria, unplannable
request, corrupt memory/checkpoint, invalid DAG policy); run
outcomes are reported in the outcome.

### Planner natural-request fixes (`src/planner.rs`)

- Double-quoted and back-quoted spans are literal: separators,
  sequencing words, and parentheses inside quotes are text, not
  structure (`write "ready; then go (now)"` is one step).
  Unterminated quote fails closed with
  `PLANNER_UNTERMINATED_QUOTE_CONFIG`.
- Sub-step splitting is quote/nesting aware
  (`write "cash, card and credit", check totals` stays two
  sub-steps).
- Abbreviations and initials (`e.g.`, `etc.`, `Dr.`) and
  `Step 1.` numbering no longer end a sentence.
- Parallel markers: `meanwhile`, `simultaneously`,
  `concurrently`, `in the background` join `in parallel` /
  `at the same time` / `also`.
- Sequencing: `afterwards`, `subsequently`, `lastly` split
  clauses; `Step N:` / `Step N.` / bullet / ordinal (`First,`,
  `Next,`) prefixes are stripped, not planned as content.

### Verifier criteria (`src/assurance.rs`, `src/lib.rs`)

New criteria in both `verify_layers` and `crate::verify`
(parity-tested), plus `validate_criteria`:

- `contains_ci:` / `not_contains_ci:` — case-insensitive
  contains (model replies vary capitalisation).
- `min_words:` / `max_words:` — word bounds (a summary can pass
  `min_len` with one long token).

Empty needles and malformed counts still fail closed; monitor
failure kinds are `missing_ci`, `forbidden_present_ci`,
`too_few_words`, `too_many_words` (needle text never recorded).

### Budget headroom (`src/hitl.rs`)

`BudgetReport::headroom(limits)` returns used/cap/remaining/
utilization per dimension (calls, tokens, cost, wall time);
`binding_dimension(limits)` names the capped dimension closest
to exhaustion — the constraint a resume decision should cite.
Over-cap utilization is reported honestly above 1.0.

### Provenance upsert (`src/checkpoint.rs`)

`ProvenanceMemory::upsert_current(category, text, source,
confidence)` keyed by `(category, source)`: first fact
`Created`, same text `Unchanged` (nothing appended), changed
text `Superseded` (history kept, hash chain verifies).

### Monitor timeline audit (`src/monitor.rs`)

`audit_timeline_text` / `audit_timeline_file` prove a monitor
file tells the whole story and leaked nothing: sequence numbers
strictly +1 (restart continuity), every started operation closes
exactly once, no orphan closes/parents, cause codes agree, and
none of the caller's forbidden strings (request text, secrets,
tool/error/result text) appears anywhere. Problems report a
forbidden string by index only, so the audit cannot echo it.
Other sections of the shared bug file are counted and
sequence-checked; pairing/tallies cover orchestration.

## Evidence

- Baseline before wave 16: 198 orchestration tests green
  (180 lib + 18 integration), with `TMPDIR` on disk because the
  shared `/tmp` tmpfs (512 MB) was full — the 54 initial
  failures were all `No space left on device`, not code faults.
- New tests: planner quoted/abbreviation/meanwhile cases,
  verifier CI/word parity, budget headroom, memory upsert,
  timeline audit faults, and 5 end-to-end mission scenarios in
  `tests/wave16_mission_scenarios.rs`:
  - natural mission with unknown tool, locked ledger, HTTP 429,
    verifier + final-criteria repair, budget exhaustion then
    checkpoint resume, exactly-once write, idempotent repeat;
  - HITL destructive rejection (wrong-id stays parked, archive
    instead of delete, delete never dispatched);
  - checkpoint primary corruption recovered from backup with
    dispatch ledger intact; primary+backup corruption fails
    closed with zero dispatch and exact checksum cause;
  - configuration faults spend zero model calls;
  - recall injects only the current fact; changed result
    supersedes the mission record.
  Every scenario audits the monitor timeline clean with
  forbidden request/secret/result strings.
- Live binary: `examples/wave16_live.rs`
  (`cargo run -p unified-orchestration --example wave16_live`).
- Final: **211 orchestration tests green** (188 lib + 23
  integration; baseline 198, +13 new), exit 0, no compiler
  warnings in this crate. Command:
  `CARGO_BUILD_JOBS=2 cargo test -p unified-orchestration --offline`
  (run with `TMPDIR` and a private `CARGO_TARGET_DIR` under
  `target/` because the shared `/tmp` was full and the shared
  build lock was saturated by parallel lanes; scratch removed
  after the run, logs kept at `target/wave16-orch-test.log` and
  `target/wave16-orch-live.log`).
- Live run: mission A budget-exhausted at 3 calls (2/7 nodes),
  resumed to 7/7 completed (14 model calls, 4 tool dispatches,
  peak parallel 2, memory `created`, verified), identical repeat
  checkpoint-served with no new calls (memory `unchanged`);
  247-event monitor timeline audit clean with exact causes
  `UNKNOWN_TOOL_CONFIG`, `TOOL_DISPATCH_ERROR`,
  `TASK_PROVIDER_HTTP_429`, `TASK_BUDGET_EXHAUSTED_CONFIG`,
  `VERIFIER_CRITERION_NOT_MET_INTERNAL` and no request/secret/
  result text. Mission B config faults: 0 provider calls,
  12-event timeline audit clean.

## Honest limits

- The planner is still rule-based structure only; free-form
  decomposition of an unstructured request remains a model job.
  Single-quoted spans are not treated as literal (apostrophes
  make that ambiguous); use double quotes or backticks.
- Mission memory records the final text (capped at 4,000 chars),
  not per-node results; episodic consolidation is not wired into
  the mission runner yet.
- Live proof here is scripted-model + real tools/files/
  checkpoints in-process, as in waves 14-15; a real website/API
  model as mission brain remains the binary lane's proof.
