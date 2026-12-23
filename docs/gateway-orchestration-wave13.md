# Gateway + orchestration wave 13 — depth + adversarial bug hunt

Scope owned and edited: `crates/gateway/**`, `crates/orchestration/**`,
this file, `evidence/gateway-wave13/`. Local only, v0.1, no GitHub.
English-only shipped strings.

Method (monitor cycle): 10 regression tests were written first against
correct behaviour (`crates/gateway/tests/wave13_regression.rs`,
`crates/orchestration/tests/wave13_regression.rs`) and run against the
wave-12 code: **all 10 failed**, each on the bug it names. Root causes
were then fixed in the owning crate and the same tests re-run.
Capability tests live in `tests/wave13_capabilities.rs` in each crate.

## Capability count before / after

Measured the same way before and after (public items in `src`,
excluding `#[cfg(test)]` modules; test count = `#[test]` in `src` +
`tests`; raw data in `evidence/gateway-wave13/capability-*.json`):

| crate | pub items before | pub items after | tests before | tests after |
|---|---|---|---|---|
| gateway | 806 | 826 | 366 | 379 |
| orchestration | 490 | 502 | 178 | 187 |
| total | 1296 | 1328 | 544 | 566 |

That is +32 public items and +22 tests, closing four named peer gaps
(below). It is not a literal doubling of the whole surface; it is a
step toward 2x peer depth on the specific capabilities peers
(LiteLLM/Portkey-class gateways, LangGraph-class orchestrators) have
that these crates lacked. Provider health scoring and shared agent
budgets already existed (waves 4–12) and were not re-added.

## Capabilities added

1. **Hedged execution** (`gateway::routing::execute_hedged`,
   `HedgePolicy`). Tail-latency hedging: primary attempt first; if it
   has not succeeded within `delay_ms`, the next attempt starts
   concurrently and the first success wins exactly once. A fast
   failure fails over immediately without waiting for the delay.
   Losers receive a `HedgeCancelToken` and their late results are
   discarded; panicking attempts fail over instead of wedging the
   caller. Non-idempotent work and a disabled policy run exactly one
   attempt — side effects are never duplicated. Every lifecycle step
   is returned as a `HedgeEvent` (attempt index + elapsed only, no
   payloads) for the caller's monitor. Attempts are capped at 4.
   Honest cap: this is the routing-layer executor; it is not yet
   wired into `Gateway::chat_full_keyed`, whose `&self` request path
   cannot safely detach a losing attempt thread. Wiring it needs an
   `Arc<Gateway>` entry point so attempts can own the gateway.
2. **Virtual-key reservation TTL**
   (`virtual_keys::DEFAULT_RESERVATION_TTL_SECS` = 3600,
   `with_reservation_ttl_secs`, `expire_reservations`,
   `Authorized::reservation_expires_at`). This closes the wave-12
   unproven item: a leaked reservation no longer counts against
   budgets until process restart. Expiry is swept on
   authorize/settle/usage-snapshot and via the public sweep.
   Settle-after-expiry policy (the decision wave 12 deferred):
   expiry frees the budget *hold*, never the spend — a late settle
   still charges actuals exactly once from a bounded tombstone
   (100k cap, oldest dropped), and a late release is a clean
   no-charge. `0` disables expiry.
3. **DAG sub-workflows** (`orchestration::agent_loop::DagNode::subworkflow`,
   `expand_subworkflows`). A node can be a container of child nodes,
   expanded before validation/scheduling in `run_dag_pattern`:
   children are namespaced `<parent>__<child>` (filename-safe for
   per-node checkpoints), entry children inherit the container's
   dependencies/interrupt/condition, dependents of the container wait
   for every exit child, and the container's agent/retry/timeout are
   inherited where a child sets none, its criteria are added to
   exits, and its budget is intersected into every child. Nesting is
   capped at depth 8 and 4096 expanded nodes; empty containers,
   duplicate ids after namespacing, non-`All` container joins, and
   conditions reading a multi-exit container are rejected up front.
   Shared budget, checkpoints, joins and HITL apply uniformly to the
   expanded graph.
4. **Per-node budget caps** (`NodePolicy::budget`,
   `DagNode::budget`). A node's token/cost/call/wall cap is
   intersected with the shared DAG budget for that node only, so one
   node cannot consume the whole graph budget while siblings keep
   running. Cumulative across resumes via the node checkpoint
   ledger; validated up front (`DAG_PATTERN_BUDGET_INVALID_CONFIG`).
   The existing `budget-hard-stop` monitor point records the
   dimension, with `shared=false` distinguishing a per-node stop.

## Gateway bugs found and fixed

1. **Error sanitizer leaked secret tails and whole assignments.**
   `sanitize_message` stopped bearer-token redaction at `+`/`/`/`=`
   (base64 tail leaked verbatim), and did not redact `Basic` auth,
   `password=`, `client_secret:`, quoted `"api_key": "..."`, or
   `aws_secret_access_key = ...` at all. Fix: label-based redaction
   with the full secret charset (whitespace/quotes/structure
   punctuation terminate), bounded input scan.
2. **Upstream `param`/`code` and caller model names were unbounded
   and unsanitized.** A hostile upstream could put CRLF, a secret, or
   megabytes into `error.param`/`error.code`, and a caller model
   name reached the client and logs verbatim via `model_not_found`.
   Fix: param sanitized + capped at 128 chars; code accepted only
   as a safe machine token (otherwise the classified default
   stands); model name sanitized in the error message.
3. **URL parsing allowed request splitting and echoed secrets.**
   CRLF/space in host or path passed through into the rendered
   request line/Host header; a query-only URL swallowed the query
   into the host; fragments were sent upstream; port 0 was accepted;
   error messages echoed the full URL including userinfo/query
   secrets. Fix: reject control/space/backslash, split authority at
   `/` or `?`, strip fragments, validate host/port, and never echo
   the URL in errors. `build_request` also renders header
   names/values with controls replaced (defense in depth).
4. **Backoff cap ignored when below the base.** `backoff_ms(_, 1000,
   100, _)` returned up to 1000; cap 0 still returned the base. Fix:
   the cap is a hard ceiling; cap 0 returns 0.
5. **Scope-breaker state grew without bound under scope churn.**
   Scope names can be caller-influenced; the map never evicted. Fix:
   hard cap `MAX_BREAKER_SCOPES` (4096) with deterministic
   oldest-first eviction and queue compaction; `scope_count()`
   exposes the bound.
6. **Explicit cooldown could shorten an active one.** A second,
   shorter `enter_cooldown_at` re-admitted traffic before the first
   deadline, contradicting the breaker's own never-shorten rule for
   failures during cooldown. Fix: explicit cooldowns only extend.
7. **Virtual-keys file load was unbounded.** A corrupt/hostile keys
   file was read into memory whole. Fix: `MAX_KEYS_FILE_BYTES`
   (128 MiB) size check before reading.

## Orchestration bugs found and fixed

8. **DAG terminal states were not exactly-once.** `complete()` after
   `fail()` resurrected a failed task to Done (dependents already
   blocked), and `fail()` after `complete()` flipped a Done task to
   Failed. Fix: Done/Failed/Blocked are terminal for `complete`,
   Done is terminal for `fail`.
9. **Episodic load malformed report grew without bound.** Every
   malformed line (including all lines past the load cap) was pushed
   into `malformed_lines`, so a hostile file turned the report
   itself into unbounded memory. Fix: retain at most
   `MAX_MALFORMED_REPORT` (1024) line numbers, count the exact total
   in the new `malformed_total`, and cap `load_from` file size
   (`MAX_EPISODIC_FILE_BYTES`, 32 MiB).
10. **Template catalog import was unbounded.** Any number of
    templates / any JSON size was accepted. Fix: `MAX_TEMPLATES`
    (1024) in validation and `MAX_TEMPLATE_JSON_BYTES` (16 MiB) on
    import.
11. **Checkpoint/event-log/memory loads read whole files unbounded.**
    Fix: bounded reads (`MAX_CHECKPOINT_FILE_BYTES` 16 MiB,
    `MAX_EVENT_LOG_FILE_BYTES` 64 MiB) with metadata check plus a
    capped reader, failing on size before parsing.

## Monitor cycle

- Caller-controlled model names were written raw into monitor
  records (`cache_hit`, `cache_coalesced`, `cache_flight_retry`,
  `virtual_key_denied`, `embedding_failed`): CRLF log injection and
  echoed secrets could reach the bug file. All five now record a
  sanitized, 64-char-capped model (`Gateway::monitor_model`).
- Reservation expiry was invisible: the gateway authorize path now
  sweeps first and records `virtual_key_reservations_expired
  count=<n>` when a sweep frees holds, so the monitor's budget
  picture matches admission.
- Sub-workflow expansion records `dag-subworkflow-expanded` with the
  expanded node count under the DAG correlation id; expansion
  failure records cause `DAG_SUBWORKFLOW_INVALID_CONFIG`.
- Checkpoint/memory oversize loads record typed causes
  `CHECKPOINT_TOO_LARGE_FILE_IO` / `MEMORY_TOO_LARGE_FILE_IO` with
  `file_bytes`, instead of a generic parse failure.
- `Dag::add` duplicate-dependency rejection recorded nothing (the
  other add rejections did); it now records
  `DAG_DUPLICATE_DEPENDENCY_CONFIG`.
- Per-node budget stops ride the existing `budget-hard-stop` point
  with `shared=false`, exactly distinguishing them from shared
  stops. Hedge events are returned to the caller for recording
  (routing has no monitor sink of its own).

## Tests

- Baseline (wave 12): gateway 366 passed, orchestration 178 passed
  (544 total).
- Pre-fix evidence: the 10 new wave-13 regression tests all failed
  on wave-12 code (6 gateway + 4 orchestration).
- After: **gateway 379 passed** (336 lib + 2 gateway-serve bin +
  16 wave-11 + 12 wave-12 + 7 wave-13 capabilities + 6 wave-13
  regression), **orchestration 187 passed** (171 lib + 7 wave-12 +
  5 wave-13 capabilities + 4 wave-13 regression); **566 total,
  0 failed** (full log in `evidence/gateway-wave13/test-run.log`).
- English gate over `crates/gateway/src`, `crates/gateway/tests`,
  `crates/orchestration/src`, `crates/orchestration/tests`:
  **PASS, 0 findings**.
- Command: `CARGO_BUILD_JOBS=1 cargo test --offline -j1
  -p unified-gateway -p unified-orchestration`.

## Unproven / honest caps

- Real third-party providers and real Windows runs: unchanged, all
  proof is local/mock in this environment.
- Hedging is not wired into the `Gateway` request path yet (see
  capability 1); the executor is proven, the `Arc<Gateway>` wiring
  is the remaining step. Streaming must never be hedged.
- Reservation tombstones are in-memory: settle-after-expiry across a
  process restart is unknown-reservation (the spend is then only in
  the ledger, not the virtual-key budget). Tombstones beyond the
  100k cap or older than one TTL are dropped.
- Sub-workflow containers do not retry as a unit (child retry
  policies apply), and a container's own prompt is not executed;
  outcome node ids are the namespaced child ids.
- Guardrail detectors remain shape heuristics (wave-12 caps stand).
