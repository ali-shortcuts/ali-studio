# Orchestration wave 11 — parity deepening + adversarial bug hunt

Lane 6 of wave 11 for the unified native Rust tool (v0.1, local only).
Scope owned and edited: `crates/orchestration/**`,
`tests-live/wave11-orchestration/**`, this file. Nothing pushed or
published. Orchestration is the Matrix role (multi-agent DAG
orchestration, agent factory, verifier, checkpoint/resume, budgets,
memory).

## Capability count before / after

Measured with the same grep method on `crates/orchestration/src/*.rs`
before the lane started and after it finished:

| Metric | Wave 10 (before) | Wave 11 (after) |
| --- | ---: | ---: |
| Top-level `pub` items (`struct/enum/trait/fn/const/type`) | 206 | 212 |
| Indented `pub fn` (methods) | 263 | 274 |
| `#[test]` tests in crate | 144 | 171 |
| Source lines | 18,516 | 20,599 |
| Built-in role templates | 9 | 9 (validated harder, promises enforced) |
| DAG pattern builders | 3 (chain, fan_out, fan_in) | 6 (+ map_reduce, conditional_branch, bounded_loop) |
| Join modes | 3 (All, Any, AtLeast) | 4 (+ AnySettled) |

New public surface: `assurance::validate_criteria`,
`assurance::evidence_support_score`, `DeepConfig.max_evidence_age_ms`
/ `now_ms`, `BudgetLimits::intersect`,
`SharedBudget::hard_exceeded_with_reserved` / `remaining`,
`ProvenanceMemory::recall_current` / `forget` / `try_compact` +
`RankedMemoryRecord`, `Memory::remember_checked` / `recall_report`,
`CapabilityProfile::validate`, `AgentSpec::validate` +
`suggested_budget` / `suggested_retry` / `default_criteria`,
`RetryPolicy::validate`, `JoinMode::AnySettled`, `map_reduce`,
`conditional_branch`, `bounded_loop`, `RecallQuery.max_per_record`,
`AgentLoopConfig.checkpoint_identity`.

## What deepened

### DAG patterns
- `conditional_branch`: gate node, then/else sides gated on
  contains / not-contains, join with `AnySettled` so the join waits
  for both sides to settle and runs on whichever completed.
- `bounded_loop`: 1..=64 iterations, `{iteration}` /
  `{max_iterations}` prompt substitution, iteration i>1 gated on the
  previous iteration's continue condition, result node joins all
  iterations with `AnySettled`. Early exit and bound-hit both proven.
- `map_reduce`: fan-out workers + reducer over settled workers.
- Branch conditions are now evaluated only against a **completed**
  dependency's result. Previously a condition could read a
  skipped/failed node's synthetic status text and take a branch on
  words the model never produced.
- Node retry policy and `estimated_ms` are validated in DAG
  validation; duplicate dependencies are rejected everywhere
  (plan, DAG, checkpoint) instead of double-counting join arithmetic
  (`AtLeast(2)` over `[a, a]` used to be met by one completion).

### Exactly-once under retry / crash
- Dispatch identity is now a SHA-256 fingerprint over step, trimmed
  call id, tool and canonical arguments (sorted keys, integral floats
  normalized), with a length-prefixed v2 key. Previously the key was
  step+call-id only: a provider reusing a call id for a different
  tool/arguments silently received the cached result and the distinct
  side effect never dispatched. Now that is a
  `dispatch_id_conflict` error to the model (evidence
  `tool_dispatch_conflict`, monitor `TOOL_DISPATCH_ID_CONFLICT_INTERNAL`),
  never a dispatch and never a cache hit. Legacy wave-10 records are
  still recognized and identity-checked against their stored fields.
- Node retries carry the in-memory loop state (dispatch ledger,
  evidence, budget) across attempts **with or without**
  `checkpoint_dir`. Previously a retry without a checkpoint directory
  restarted from blank state and re-dispatched completed tool calls.
  Evidence is merged per attempt without duplication.
- Missing primary checkpoint now falls back to the `.prev` backup
  (loop checkpoint, run resume, DAG budget seeding). The Windows
  atomic-replace window deletes the primary before renaming; a crash
  there previously meant a fresh start re-dispatching completed
  tools despite a good backup on disk.
- Generation can no longer regress: saves derive the next generation
  from max(self, primary, backup) and never rotate an older primary
  over a newer backup. Same fix in `CheckpointStore`, where carried
  memory also comes from the newest valid state.
- Loop checkpoints get semantic validation on save and load
  (dispatch record states, outcome/step key agreement, evidence and
  budget sequence contiguity, budget totals vs entries,
  interrupt/resume-state consistency), not checksum only. A
  hand-stamped semantically corrupt primary falls back to backup.
- Provider panics are contained as a charged terminal step failure
  (`TASK_PROVIDER_PANIC_INTERNAL`); tool panics preserve the dispatch
  intent, record `TOOL_DISPATCH_PANIC_INTERNAL`, and resume reports
  outcome-unknown instead of re-dispatching. Previously either panic
  unwound the whole run.
- Node checkpoint identity excludes the dependency-result snapshot
  appended to the prompt, so a resume whose snapshot grew (early Any
  join) is the same node; a changed node definition/agent still
  fails closed. Wave-10 node checkpoints whose fingerprint matches
  the recomputed legacy snapshot are migrated in place; any other
  mismatch stays fail-closed.
- `Checkpoint::from_parts` no longer silently drops tasks missing
  from `dag.order` or duplicates repeated order entries.
- EventLog: appends are locked per path and fsynced; `read_all`
  tolerates only a torn final line, a malformed line elsewhere is an
  error with its line number, and compaction refuses a corrupt log
  instead of deleting the evidence. Memory JSONL got the same
  treatment (`remember_checked`, `recall_report` malformed count).

### Budgets
- The DAG model-call cap is a **total across resumes**, seeded from
  node checkpoints like tokens/cost already were. Previously resume
  reset it to the full cap. Raise `max_model_calls` to grant more.
  A corrupt node checkpoint now fails the run before dispatch
  instead of silently seeding the budget from zero.
- `SharedBudget::try_reserve` refuses zero-estimate calls when spent
  already equals the cap (projected == cap used to admit the next
  call past the cap). Hard-stop checks count reserved amounts.
- Cost-table prefix pricing only at a version boundary (`gpt-x`
  prices `gpt-x-2026-01`, never unrelated `gpt-xyz`); empty model
  never matches. Charge totals saturate instead of overflowing.

### Agent factory / templates
- `ask_human` respects the capability profile: a no-tools agent is
  neither offered it nor able to elicit human input through it.
- Factory registration validates the whole spec: exact names (no
  whitespace/control, case-insensitive duplicates rejected), tool
  names exact/unique/bounded, prompt bounded, budget/retry/criteria validated.
- Template promises are enforced: `to_spec()` carries
  `suggested_budget` / `suggested_retry` / `default_criteria`;
  spawn intersects the suggested budget into the caller budget
  (never widens) and clamps `max_model_calls`; node runs apply the
  suggested retry when the node set none and default criteria when
  the step set none.
- Template validation: description required, criteria grammar,
  retry bounds, profile validation, case-insensitive duplicate ids.

### Verifier claim-evidence
- Only **valid** evidence counts as support. Empty, tampered,
  absent-from-result, empty-id or stale evidence no longer lands in
  the bound set, earns the two-evidence confidence boost, or lets a
  per-claim verdict Pass. `ClaimEvidenceReport.unsupported_claim_ids`
  now means no valid support, not merely no bound row.
- Binding is not support: `evidence_support_score` requires claim
  token coverage (or a shared exact number); an excerpt that merely
  occurs elsewhere in the result is `evidence_does_not_support_claim`.
- Duplicate copies of one excerpt from one source are one piece of
  evidence for confidence, however many ids they carry.
- Optional evidence freshness gate (`max_evidence_age_ms` + `now_ms`
  clock): missing/future/stale timestamps do not support.
- Numbers: signs at boundaries only (`-5` != `5`, `2020-2026` is a
  range), thousands separators (`1,000` = 1000), Persian/Arabic
  digits and separators via escapes. "not only X" is not negation.
  Claim presence is containment, so a short claim inside a long
  report is not diluted below threshold.
- NaN / out-of-range `min_confidence` fails closed in both
  `verify_claims` and `decide_reverify` (`confidence < NaN` used to
  wave a Pass through). Reverify detects A-B-A oscillation, not only
  an unchanged repair. `validate_criteria` exposes the fail-closed
  criteria grammar for template/catalog/eval import.

### Memory
- Provenance: ranked recall over current records only
  (`recall_current`: relevance + confidence + 90-day-half-life
  recency, deterministic), explicit `forget` (all-or-nothing,
  splices supersede chains, hash chain re-anchored, verify passes),
  `try_compact` validates the policy (NaN floor and `max_records=0`
  rejected instead of forgetting everything), empty category
  rejected on insert.
- Episodic: deserialized cap above `MAX_EPISODES` is clamped on add;
  NaN/negative recall weights fall back to defaults; `save_to` uses
  a per-call unique temp, fsync and Windows-safe replace;
  consolidation NaN floor holds facts, fact-id collisions with
  different content are rejected instead of silently settled, and
  duplicate facts record the existing record id as proof.
- Vector recall: NaN `min_score` is an error, and
  `max_per_record` caps chunks per record so one long document
  cannot crowd out every other source.

### Plan validation
- Duplicate dependencies and invalid criteria are rejected up front;
  `max_steps_per_run = Some(0)` now pauses instead of running all
  steps. Eval devset validation covers criteria and tool lists.

## Tests

- Baseline: 144 passed / 0 failed.
- After: 171 tests in crate (+27 adversarial tests: dispatch-id
  conflict, node retry exactly-once without checkpoint dir, bounded
  loop early-exit/bound, conditional branch single-side, condition
  on failed dep, duplicate dependency + bad criteria, budget total
  across resume + missing-primary recovery, semantic corruption
  fallback, provider/tool panic containment, factory validation +
  template budget intersection, ask_human blocked for no-tools
  agent, unrelated-excerpt support, invalid/duplicate evidence,
  stale evidence + NaN threshold, numeric sign/thousands/not-only,
  reverify oscillation, event-log corruption, store backup
  memory/generation, forget splicing + ranked recall, compaction
  policy validation, zero-estimate budget refusal + prefix boundary,
  episodic cap clamp + NaN weights/floor, template validation +
  carryover, vector diversity cap + NaN min_score, DAG duplicate
  dependency + verify parity, memory checked write + malformed
  count).
- Command: `CARGO_BUILD_JOBS=2 cargo test -p unified-orchestration`
  (package name is `unified-orchestration`).
- Monitor-cycle repeat runs: the full package suite and the live
  harness were each run twice consecutively with identical results
  (see `tests-live/wave11-orchestration/`).
- Live harness: `crates/orchestration/examples/wave11_live.rs`
  (bounded loop, conditional branch, budget across resume,
  missing-primary recovery, dispatch conflict) driven by
  `tests-live/wave11-orchestration/run.sh`, evidence in
  `tests-live/wave11-orchestration/evidence.log`.

Measured 2026-12-22 in this environment (isolated lane target dir
under `tests-live/wave11-orchestration/.target`, removed after the
runs, because the shared workspace target was lock-contended by
parallel lanes and `/tmp` was full):

- `CARGO_BUILD_JOBS=2 cargo test --offline -p unified-orchestration`:
  **171 passed / 0 failed** (doc-tests 0), run twice consecutively
  with identical results, zero compiler warnings.
- `bash tests-live/wave11-orchestration/run.sh`: live harness passed
  twice (monitor-cycle repeat), evidence in `evidence.log`.
- First full run found 5 failures, all fixed at root and re-proven:
  budget-marker admission refusal was charged as a dispatched call
  (starved resume seeding), NaN `min_confidence` sanitized to 1.0
  still passed a 1.0-confidence report (now above any attainable
  confidence), an over-strict empty-allowlist profile rule broke the
  legitimate dispatch-refusal profile, and two new-test assertions
  were wrong.

## English-only

All new shipped strings are English. Persian/Arabic digit and
separator handling uses `\u{...}` escapes; no Arabic-script bytes
were added to shipped source. The English gate was run over the
crate after the edits (result below).

Measured: `python3 scripts/english-gate.py crates/orchestration
docs/orchestration-wave11.md tests-live/wave11-orchestration` ->
**PASS, 0 findings**. (The explicit-directory scan initially flagged
3 pre-existing references to the former Persian wave-9 note in
`WAVE9.md`/`WAVE10.md`; those references were reworded inside this
lane's ownership so the whole crate now passes.)

## Parity estimate (honest)

Logic parity for the Matrix role moves from roughly 84-90% (wave 10)
to roughly 88-93%: the remaining logic gaps are mostly wiring and
scale, not semantics — durable multi-day execution is now
crash-safe at the checkpoint level but not yet driven by a real
scheduler service; role templates are still 9, not the roadmap's
90; the eval set is a harness, not a 200-case corpus; HITL exists in
the loop but console/Telegram surfacing is another lane.

## Unproven

- Real model/website provider as agent brain (all proof here is
  MockProvider + scripted tools, in-process).
- Real Windows run (atomic-replace crash window is reasoned and
  unit-simulated by deleting the primary, not observed on Windows).
- CLI/MCP/console wiring of the new builders, `AnySettled`, ranked
  recall and forget (binary lane; no external exhaustive match on
  `JoinMode` exists today, verified by grep).
- Cooperative cancellation limits and token/cost overshoot by an
  admitted call's output (unchanged from wave 10: admission is
  exact, output size is the provider's).
- Legacy node-checkpoint identity migration when the dependency
  snapshot changed between wave-10 write and wave-11 resume: fails
  closed by design, needs operator action.
- Multi-process (not just multi-thread) checkpoint/event-log
  locking: locks are in-process; two processes on one checkpoint
  directory are still not supported.
