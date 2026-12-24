# Orchestration traceability — Matrix role (wave 17, v0.1, local)

Scope: `crates/orchestration` only, plus this file. English-only,
no GitHub work, no other crate edited. This document maps every
**known** Matrix capability to its native Rust implementation,
tests, and live-proof tier, and lists the unknown-denominator
items explicitly instead of hiding them inside a percentage.

## 1. The denominator problem (backlog B-0)

Matrix is a private repository. What is actually known about it,
from the wave-1 build report, section 1 (2026-12-21): its README,
`package.json` and `src/index.ts` (about 30 KB) were read through
the GitHub MCP; the `src/` listing showed **dozens of TypeScript
modules**, of which six names were recorded — `control-plane`,
`task-dag`, `agent-factory`, `model-gateway`, `verifier`,
`memory` (the report's list ends with an ellipsis). The bundled
`index.js` came back empty (tool size limit), downloading dozens
of files was not practical, and **Matrix was never run live and
never inventoried**. `docs/research-wave11/CAPABILITY-COUNTS.md`
and `parity/CAPABILITY-2X.md` therefore record the Matrix
denominator as **unknown: no ratio**.

Owner rule applied in wave 17 (Ali, 2026-12-23): do not be
overly strict. Where a capability cannot be reproduced exactly,
ship a summarized, better/stronger compatible equivalent and
increase capabilities; completion means **exact OR better
compatible equivalent, with test/live proof documented here**.
That rule changes what counts as done; it does not invent a
denominator. Percentages below are therefore always labelled
with the exact set they are percentages *of*.

### Unknown-denominator items (explicit)

| # | Unknown item | Why it is unknown | What would close it | Owner |
|---|---|---|---|---|
| U1 | Every Matrix module beyond the six named ones ("dozens" total) | `src/` listing was seen, names not recorded | Ali grants an inventory (module list or repo access) | Ali / coordinator |
| U2 | Command/CLI/MCP surface of Matrix | Never inventoried; `src/index.ts` content not retained | Same inventory as U1 | Ali / coordinator |
| U3 | Role/agent roster size in Matrix (ours: 9 templates) | Roster never counted | Same inventory as U1 | Ali / coordinator |
| U4 | Matrix memory kinds, verifier layers, eval corpus size | Never counted | Same inventory as U1 | Ali / coordinator |
| U5 | Matrix live behaviour (it was never run) | Bundle empty via MCP; no local run | Run original or accept equivalents per owner rule | Ali |
| U6 | Exact semantics of `control-plane` and `model-gateway` inside Matrix | Names only | Inventory, or accept the equivalents in section 2 | Ali / coordinator |

Until U1 closes, any "Matrix parity %" against the original is
void. What *can* be measured honestly is coverage of the known
set (section 3) and reachability/live tiers of what ships
(section 4).

## 2. Known Matrix capabilities -> implementation, tests, live tier

Live tiers (same scale as `parity/CAPABILITY-2X.md`): **L0**
unit/mock/fixture proof; **L1** real local environment (real
binary, files, loopback); **L1-scripted** L1 files/processes
with a scripted model provider; **L2** real external
environment (real provider key, signed-in website model, real
Windows, Ali's machine). No orchestration capability claims L2.
Test counts are `#[test]` counts measured 2026-12-23 in this
crate: 195 lib + 23 integration = **218** (wave-16 baseline 211;
wave 17 adds 7). "Binary" means reachable from the shipped
`unified` binary today, verified by grep of `crates/unified/src`
(read-only); "crate" means library/example surface only.

### control-plane (name known, semantics unknown -> stronger equivalent)

| Capability | Implementation | Tests | Live tier | Status |
|---|---|---|---|---|
| Capability catalog + summary (wave-17 equivalent for the unknown control-plane module) | `src/control_plane.rs`: `capability_catalog` (32 entries), `control_plane_summary`, `validate_catalog`, `run_control_command` | 4 (`control_plane::tests::wave17_*`) | L1 (`examples/wave17_live.rs`) | Better-equivalent, crate; binary wiring pending (binary lane) |
| Composed mission runner | `src/mission.rs`: `run_mission` (criteria validation, plan, recall, DAG, final verification, memory upsert) | 5 integration (`tests/wave16_mission_scenarios.rs`) | L1-scripted, 247-event monitor audit clean (wave 16) | Implemented, crate |
| Monitor timeline audit | `src/monitor.rs`: `audit_timeline_text/file` | 12 in `monitor.rs` | L1 (wave-16 live audit) | Implemented, crate |
| Budget headroom / binding dimension | `src/hitl.rs`: `BudgetReport::headroom`, `binding_dimension` | in 12 `hitl.rs` tests | L0 | Implemented, crate |

### task-dag

| Capability | Implementation | Tests | Live tier | Status |
|---|---|---|---|---|
| Dependency DAG, bounded worker pool, fail-closed blocking | `src/lib.rs`: `Dag`, `run_dag` | 11 in `lib.rs` | L1 (`unified dag-demo` in binary) | Exact role, crate+binary |
| DAG patterns: chain, fan-out, fan-in, map-reduce, conditional branch, bounded loop | `src/agent_loop.rs`: 6 builders | in 55 `agent_loop.rs` tests | L1-scripted (`examples/wave11_live.rs`, `tests-live/wave11-orchestration/`) | Implemented, crate |
| Join modes All / Any / AtLeast / AnySettled | `src/agent_loop.rs`: `JoinMode` | in 55 | L1-scripted | Implemented, crate |
| Sub-workflows (expand, namespace, rewire, budget intersection) | `src/agent_loop.rs`: `expand_subworkflows`, `DagNode::subworkflow` | 5 integration (`tests/wave13_capabilities.rs`) | L1-scripted | Implemented, crate |
| Natural-request planner | `src/planner.rs`: `plan_request` (sequencing, parallel markers, quoted literals, sub-step groups) | 9 pre-wave-17 in `planner.rs`; 2 integration (`tests/wave14_live_scenario.rs`) | L1 (`tests-live/orchestration-wave14/`) | Implemented, crate |
| Planner command surface (wave 17) | `src/planner.rs`: `run_plan_command`, `plan_to_json`, `PLAN_COMMAND_HELP` (bounded flags, text/JSON, exit 0/1/2, unknown flags fail closed) | 3 (`planner::tests::wave17_*`) | L1 (`examples/wave17_live.rs`) | Implemented, crate; **binary wiring is the one-line gap** (binary lane) |
| Per-node retry with exactly-once carryover | `src/agent_loop.rs`: `RetryPolicy`, node retry state | in 55 | L1-scripted | Implemented, crate |
| Cooperative cancellation | `src/agent_loop.rs`: `CancellationToken` | in 55 | L0 | Implemented, crate |

### agent-factory

| Capability | Implementation | Tests | Live tier | Status |
|---|---|---|---|---|
| Agent factory, validated specs, capability profiles, tool allow-lists | `src/agent_loop.rs`: `AgentFactory`, `AgentSpec`, `CapabilityProfile`, `FilteredToolRegistry` | in 55 | L0 | Implemented, crate |
| Role templates (9: planner, researcher, coder, reviewer, security-auditor, data-analyst, translator, executor, summarizer) | `src/templates.rs`: `builtin_templates`, catalog JSON import/export with bounds | 5 in `templates.rs` | L1 (binary templates surface in `crates/unified/src/wave10.rs`) | Implemented, crate+binary; roster size vs Matrix unknown (U3) |
| Agent loop (model/tool rounds, verifier repair, evidence) | `src/agent_loop.rs`: `run_agent_loop`, `resume_agent_loop` | in 55 | L1-scripted; also L1 over real gateway HTTP to a mock upstream (`evidence/orchestration-loop.txt`) | Implemented, crate |
| Exactly-once tool dispatch (SHA-256 identity, conflict on id reuse) | `src/agent_loop.rs` dispatch ledger | in 55 + wave-11 live harness | L1-scripted | Implemented, crate |
| Human-in-the-loop interrupts (side-effect classes, timeout policy) | `src/hitl.rs` + loop `ask_human` | 12 in `hitl.rs` + mission HITL scenario | L1-scripted | Implemented, crate; Telegram/console surfacing is another lane |
| Shared budget (calls/tokens/cost/wall-time, reservations, resume totals) | `src/hitl.rs`: `SharedBudget`, `BudgetLimits::intersect` | 12 + `tests/wave12_regression.rs` | L1-scripted (budget exhaustion + checkpoint resume, wave 16) | Implemented, crate |

### model-gateway (Matrix-internal name; full gateway is its own crate)

| Capability | Implementation | Tests | Live tier | Status |
|---|---|---|---|---|
| Gateway model provider (OpenAI shape over HTTP) | `src/agent_loop.rs`: `GatewayProvider` | in 55 (loopback server test) | L1 loopback; real provider key L2 owed | Equivalent, crate; gateway crate owns routing/providers |
| Scripted mock provider | `src/agent_loop.rs`: `MockProvider` | used across 55 + integration | L1 | Implemented, crate |
| Cost table (version-boundary prefix pricing) | `src/hitl.rs`: `CostTable` | in 12 | L0 | Implemented, crate |

### verifier

| Capability | Implementation | Tests | Live tier | Status |
|---|---|---|---|---|
| Criteria verifier (fail-closed grammar incl. case-insensitive and word bounds) | `src/lib.rs`: `verify`; `src/assurance.rs`: `verify_layers`, `validate_criteria` | 11 + 33 | L1 (binary `verify` command + MCP `orchestration_verify`) | Exact role, crate+binary |
| Assurance layers, secret scan + redaction | `src/assurance.rs`: `scan_secrets`, `redact_secrets` | 33 + wave-12 regression | L0 (exercised inside L1-scripted missions) | Implemented, crate |
| Claim/evidence verification (binding, support score, contradictions, freshness) | `src/assurance.rs`: `verify_claims`, `evidence_support_score` | in 33 | L0 | Implemented, crate |
| Reverify/repair loop with oscillation detection | `src/assurance.rs`: `reverify_loop`, `decide_reverify` | in 33 | L0 | Implemented, crate |
| Eval harness (devset load, trajectory scoring, mock eval, cost caps) | `src/eval.rs`: `run_eval`, `run_mock_eval` | 8 + wave-12 regression | L0; 200-case corpus still owed (agent-brain lane) | Implemented, crate |

### memory

| Capability | Implementation | Tests | Live tier | Status |
|---|---|---|---|---|
| Provenance memory (JSONL, source/confidence, supersede chains, hash chain) | `src/checkpoint.rs`: `ProvenanceMemory`; `src/lib.rs`: `Memory` | 24 in `checkpoint.rs` + 11 | L1 (binary `memory` command) | Exact role, crate+binary |
| Ranked current-fact recall, forget, compaction | `src/checkpoint.rs`: `recall_current`, `forget`, `try_compact`, `upsert_current` | in 24 | L1-scripted (mission recall/supersede scenario) | Implemented, crate |
| Episodic memory + consolidation | `src/episodic.rs`: `EpisodicMemory`, `consolidate` | 11 | L0; not yet wired into mission runner (known limit, wave 16) | Implemented, crate |
| Vector/hybrid memory | `src/vector_memory.rs`: `VectorStore`, hybrid recall, diversity caps | 8 | L0 | Implemented, crate |
| Checkpoint/resume (atomic, checksum, backup fallback, generation monotonicity) | `src/checkpoint.rs`: `Checkpoint`, `CheckpointStore`, `resume_*` | 24 + wave-13 regression | L1-scripted (corruption recovery scenario); binary reads checkpoints for runs API | Implemented, crate+binary (read) |
| Event log (locked append, torn-tail tolerance, safe compaction) | `src/checkpoint.rs`: `EventLog` | in 24 | L0 | Implemented, crate |

## 3. Completion, honestly labelled

- **Known Matrix module areas: 6/6 covered** by an exact-role or
  better compatible equivalent with tests (control-plane and
  model-gateway are equivalents by the owner rule; task-dag,
  agent-factory, verifier, memory are exact-role).
- **Catalogued shipped capabilities: 32** (`control_plane.rs`,
  validated unique, no L2 claims). By live tier: **10 L1,
  11 L1-scripted, 11 L0, 0 L2** — so 21/32 (66%) have local
  live proof beyond unit tests, and 0/32 have external proof.
- **Binary-reachable today: 5/32 (16%)** — task DAG demo, role
  templates, criteria verifier, provenance memory, checkpoint
  read. The wave-17 `plan` and `control` command adapters are
  crate-complete and live-proven as an example binary; wiring
  them into `unified` is a one-call change per command in the
  binary lane, which this lane may not edit.
- **Matrix parity %: not computable** (B-0, section 1). Earlier
  estimates (~65-75% wave 4, ~88-93% logic wave 11) were
  judgement calls against an uncounted original and should not
  be quoted as measurements.

## 4. Gaps and owners

| Gap | Owner | Next step |
|---|---|---|
| Binary wiring for `plan` + `control` commands (adapters ready, tested, live example) | Binary lane (`crates/unified`) | Dispatch argv to `run_plan_command` / `run_control_command`, print stdout/stderr, exit with their code |
| Matrix inventory U1-U6 (denominator) | Ali / coordinator | Provide module list or accept equivalents permanently |
| Real model as mission brain (L2): website/API provider end to end | Website + gateway lanes, then this crate | Run `run_mission` against a live provider; record tier upgrade here |
| HITL surfacing via Telegram/console | Telegram + frontend lanes | Route `PendingInterrupt` to a human channel; loop side is ready |
| Episodic consolidation inside mission runner | This crate (future wave) | Consolidate mission episodes into provenance facts under verifier gate |
| Eval corpus (200 cases) | Agent-brain lane | Harness is ready; corpus is data work |
| Multi-process checkpoint/event-log locking (locks are in-process) | This crate (future wave) | File-lock layer; today one process per checkpoint directory |
| Real Windows run of checkpoint atomic-replace window | Packaging/Windows lane | Reasoned + simulated by deleting primary; not observed on Windows |

## 5. Wave-17 changes and evidence

Changed only inside `crates/orchestration` plus this file:

- `src/planner.rs`: `run_plan_command` / `plan_to_json` /
  `PLAN_COMMAND_HELP` / `PlanCommandOutput` — the planner CLI
  wiring that can live in this crate (parsing, bounds, output,
  exit codes); unknown flags fail closed, `--` separator,
  `--max-steps` 1..=256, `--max-substeps` 2..=64, `--retries`
  0..=8, text and JSON plans. 3 new tests.
- `src/control_plane.rs` (new) + `src/lib.rs` module line:
  capability catalog (32 entries over the 6 known Matrix areas),
  derived summary, catalog validation (duplicates and L2 claims
  rejected), `run_control_command` text/JSON/area filter. 4 new
  tests. This is the summarized stronger equivalent for the
  unknown `control-plane` module.
- `examples/wave17_live.rs` (new): real-binary proof of both
  command adapters.

Evidence commands (run 2026-12-23, `TMPDIR` on disk,
`CARGO_BUILD_JOBS=2`, offline): targeted
`cargo test -p unified-orchestration --offline planner::`
12 passed; full package suite and live example results are
recorded in the wave-17 lane report. English-only gate over the
crate and this file: see lane report.

## 6. Wave-18 changes (brain/skills/orchestration lane)

Two section-4 gaps closed inside `crates/orchestration`:

- **Episodic consolidation inside mission runner** (was: this
  crate, future wave). `MissionConfig.episodic`
  (`MissionEpisodicConfig`): corrupt episodic store fails
  closed before any model call; terminal runs record an
  episode (paused/interrupted record nothing, they resume);
  only a completed, independently verified result becomes a
  candidate fact, consolidated into provenance memory under
  `ContradictionVerifier` (contradiction + secret gate) when
  both stores are configured, in one locked section over both
  files. Repeat request/status reuses the episode id (no
  double record; fact returns duplicate). Failures surface in
  `MissionOutcome.episodic_error` + monitor, never hidden.
  No lesson or fact is invented for failed runs.
- **Eval corpus 200 cases** (was: agent-brain lane).
  `eval::builtin_devset()`: deterministic 10 families x 20
  topics, each with criteria, expected/allowed/forbidden
  tools, approval gates and call budgets;
  `eval::run_builtin_eval()` runs all 200 through the real
  agent loop with a scripted provider and priced mock model.
  Synthetic harness corpus, labelled as such -- not a model
  benchmark.

Catalog: 32 -> **34 entries from this lane** (37 with parallel wave-18 lanes) (`eval-corpus-200`,
`episodic-mission-consolidation`; `eval-harness` and
`episodic-memory` raised L0 -> L1-scripted on the new proof).
Known Matrix areas remain 6/6; binary-reachable count
unchanged (binary wiring still the binary lane's gap).
Matrix parity % remains not computable (B-0).

Evidence: `tests/wave18_mission_episodic_eval.rs` (4 tests:
consolidation + idempotent repeat + monitor audit, failed-run
episode without fact + corrupt-store fail-closed with zero
model calls, 200-case corpus gate, catalog entries) and
`examples/wave18_brain_skills_live.rs`. Full-suite counts are
in the wave-18 lane report. English-only; no GitHub work.
