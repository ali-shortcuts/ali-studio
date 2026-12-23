# Wave 10 — Orchestration (Matrix role)

Ownership: `crates/orchestration/**` only. Nothing pushed/published.

## English-only shipped surfaces (Ali rule)

- Role templates: `title_fa`/`description_fa` removed; single English
  `title`/`description`. Ids renamed `planner-fa` -> `planner`,
  `summarizer-fa` -> `summarizer`, `translator-fa-en` -> `translator`.
  Legacy JSON with `title_en`/`description_en` still imports (serde
  aliases); legacy fa fields are ignored.
- Verifier reports: `label_fa`, `reasons_fa`/`reasons_en`,
  `render_fa`/`render_en`, `ReportLang`, `detail_fa`, `hint_fa`,
  `reason_fa`, `next_actions_fa` removed. Now `Reason { code, message }`,
  `DeepReport::reasons()`, `ClaimEvidenceReport::render()` /
  `next_actions`, `ReverifyDecision::{Retry{hint}, Escalate{reason}}`.
  Legacy serialized `en`/`detail_en`/`hint_en`/`reason_en`/
  `next_actions_en` still import.
- Arabic-script audit (grep U+0600–U+06FF etc.): before — templates
  18 lines, assurance 50, episodic 5, vector_memory 22, former wave-9 note 58.
  After — shipped/user-facing strings: **0**. Remaining in source is
  internal only: negation/stopword/digit handling of user content
  (assurance 8 lines, episodic 1), script-folding normalization
  (vector_memory), and test fixtures for that handling. Those are not
  shipped surface text; removing them would break matching of user
  content. The former Persian wave-9 note was replaced by English `WAVE9.md`.

## Added

### 1) Work-conserving DAG scheduler (was wave-barrier)
A parallel slot refills as soon as its node finishes instead of
waiting for the slowest node of a wave. `Any` joins become
runnable as soon as one dependency completes (dependency results
are the completed-deps snapshot at dispatch); `AtLeast` waits for
all branches to settle so the join sees every completed branch;
impossible joins are
decided Blocked early once a dependency failure makes them
unreachable, without waiting for slow siblings. Evidence merges in
completion order, renumbered. Node threads are panic-contained
(`catch_unwind`): every dispatched node reports exactly once, the
scheduler can never hang on a dead thread.

### 2) Partial-failure policy (`FailurePolicy`)
`ContinueIndependent` (default, legacy) or `FailFast`: first terminal
failure stops new dispatch and cooperatively cancels in-flight nodes
(they end Pending with cause `DAG_FAIL_FAST_ABANDONED_INTERNAL`);
unstarted nodes stay Pending; run status Failed.

### 3) Per-node timeout + cancellation tree
`NodePolicy::timeout_ms` / `DagNode::timeout_ms`: per-attempt
cooperative deadline; exceeding it fails just that node
(`DAG_NODE_TIMEOUT_INTERNAL`, node-retryable, fresh deadline per
attempt, terminal timeout persisted into the node checkpoint so a
resume does not silently re-run it). `CancellationToken` now forms a
tree: `child()`, `with_timeout()`, `cancel_with(CancelReason::{User,
Deadline, FailFast})`, `cancel_reason()`, `remaining_ms()`. Retry
backoff sleep is interruptible by cancellation (previously a long
backoff held its slot hostage).

### 4) Shared budget: atomic admission under concurrency
Bug: hard-cap check and charge were separate steps, so N parallel
nodes could all pass the check and overshoot together (call cap
included). `SharedBudget::try_reserve` is now an atomic
check-and-reserve (calls + estimated input tokens/cost) settled by
`SharedBudgetReservation::charge` or released on drop. Call cap is
exact under concurrency; token/cost overshoot is bounded by the
output side of already-admitted calls. Mutex poisoning no longer
wedges other nodes (`unwrap` -> poison recovery).

### 5) Provenance queries
`ProvenanceMemory::query_current(category, source, needle,
min_confidence)` and `current_sources()` — current records only,
superseded facts never resurface.

## Bugs found and fixed at root

- `Dag::fail` blocked only direct dependents; grandchildren stayed
  Pending forever and `run_dag` misreported a missing dependency.
  Now transitive, and stuck diagnosis names cycle vs missing dep.
- `crate::verify` silently passed unknown/malformed criteria
  (`not_contains:TODO`, typo'd `contain:x`, `min_len:abc`) on any
  non-empty result — verifier false positive. Now fail-closed with
  full criteria parity; `min_len` counts chars, not bytes.
- Assurance criteria: empty needles (`contains:`, `starts_with:` …)
  and empty/dotted `json_key:` paths passed vacuously. Now invalid.
- Budget arithmetic overflow: cost rounding (`+999` after saturating
  multiply), ledger call/unpriced counters, shared wall clock, and
  DAG resume budget seeding now saturate instead of panic/wrap.
- Vacuous branch conditions (`Contains("")` always true), `Any` join
  with zero dependencies, and `timeout_ms = 0` are rejected at
  validation instead of silently picking a branch / never running.

## Tests and live proof

- New tests: cancellation tree/deadline/reasons, work-conserving
  refill timing, early Any-join + early impossible-join blocking,
  fail-fast dispatch stop, node timeout fail/retry, policy
  validation, shared-budget call cap exact with 8 parallel nodes,
  reservation atomicity/release/token hold, budget saturation,
  transitive blocking, verifier fail-closed (both verifiers),
  legacy bilingual JSON import, provenance query.
- Live: `cargo run -p unified-orchestration --example wave10_live`
  (English-only templates -> refill + early join -> timeout retry ->
  fail-fast -> budget cap 3/8 -> English verifier report).
- Crate test counts: see final report (run twice).

## Unproven / remaining

- Cancellation/timeout are cooperative: a provider or tool call
  already in flight is not interrupted (no thread killing); the
  deadline is observed at the next model/tool/repair check.
- Token/cost caps can still overshoot by the output of admitted
  calls; only the call cap is exact.
- Early Any-join sees only dependencies completed at dispatch; a
  slow branch finishing later is not merged into the join prompt.
  `AtLeast` deliberately waits for all branches (completeness).
- Real model/website provider not proven here (mock provider);
  CLI/MCP wiring of templates/reports/timeout/failure-policy in the
  unified binary is another lane.
- Orchestration parity estimate: ~80–88% -> ~84–90% (logic);
  product behaviour still depends on binary wiring + real models.

## Respawn lane (adversarial parity + bug-hunt, same wave)

Kept the partial wave-10 work above after audit; added:

- **Script purge completed**: Arabic-script literals in `src` are now
  zero (grep U+0600–U+06FF etc. over `src/**`, `examples/**`, docs).
  User-content processing is unchanged — Persian/Arabic negation,
  stopwords, digits and letter folding keep working, written as
  `\u{...}` escapes; comments rewritten in English.
- **Budget settle race (root fix)**: `SharedBudgetReservation::charge`
  released the reservation and charged under a second lock; an
  admission in the gap saw neither and could overshoot the call cap.
  Settle is now one lock hold. Stress test: 8 threads reserve/settle
  churn, call cap 64 and token cap 640 exact, no leaked reservation.
- **`run_dag` handler panic containment**: a panicking handler failed
  the whole run by unwinding; now it fails only its task, dependents
  Block, independent branches complete. Ghost/duplicate ids in a
  hand-built `order` no longer panic `ready()`/dispatch or
  re-dispatch; empty task id rejected in `Dag::add`.
- **Verifier parity**: assurance verifier now fails closed on an
  empty criterion (previously vacuous pass there), accepts
  `non_empty` (parity with `crate::verify`), and accepts scalar JSON
  (`123`, `true`, `"text"`, `null`) for the `json` criterion /
  `JsonMode::Required` instead of demanding `{`/`[` shape. Claim
  criteria share the same parsing.
- **Deep-graph stack safety**: checkpoint cycle check, plan
  validation and `critical_path_ranks` were recursive — a crafted
  20k-deep chain overflowed the stack. All iterative now, with
  20k-deep chain + closed-cycle tests. Cancellation reason walk is
  iterative too (20k child chain), `with_timeout(Duration::MAX)`
  clamps instead of panicking, and `remaining_ms()` reports the
  nearest ancestor deadline.
- **Checkpoint save races**: same-path saves serialize on a per-path
  in-process lock (loop checkpoint + `CheckpointStore`); probing,
  backup rotation, generation bump and write are one critical
  section, the loop-checkpoint backup rotation is atomic
  (temp+rename, was a plain copy), store generation saturates, DAG
  checkpoint rename is directory-fsynced, and event-log appends are
  a single `write_all`. Concurrent-store-save test: 8 parallel saves
  get generations 1..=8, backup holds generation 7.
- **`MockProvider` concurrency (root fix)**: closure handlers ran
  under the provider lock, serializing all parallel nodes' model
  calls behind the slowest handler (timing tests for work-conserving
  refill / early join / fail-fast were racy because of it). Handler
  is now `Arc`-shared and called lock-free; overlap test included.
  Deep cancellation chains also drop iteratively (the default drop
  cascaded per ancestor and overflowed at 20k).
- Respawn test counts: crate tests **144 passed / 0 failed**, run
  twice consecutively (`CARGO_BUILD_JOBS=2`, workspace target).
