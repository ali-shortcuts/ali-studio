# Wave 9 — Orchestration (Matrix role)

Ownership: `crates/orchestration/**` only. Nothing pushed/published.
(English replacement of the former Persian wave-9 note, per the English-only
shipped-product rule; template/report APIs described here were made
English-only in wave 10 — see WAVE10.md.)

## Added

### 1) Agent-loop checkpoint integrity (`LoopCheckpoint` v2)
SHA-256 over the payload, monotonic `generation`, previous healthy
generation rotated to `<name>.prev.json` before each save (a corrupt
file never overwrites a healthy backup), unique tmp name per save,
directory fsync. Load: corrupt primary auto-recovers from backup with
`recovered_from_backup=true` + monitor event + resume evidence; both
corrupt = error naming both causes; a missing primary is not revived
from backup. Legacy v1 files load and upgrade to v2 on next save; v2
without checksum is corrupt, not legacy.

### 2) DAG scheduling policy (`SchedulingPolicy`)
`PlanOrder` (default), `CriticalPath` (weighted longest downstream
chain claims parallel slots first), `Priority` (explicit
`NodePolicy.priority` + critical-path rank + plan order). Node weight:
`NodePolicy.estimated_ms` (default 1). APIs: `critical_path_ranks`,
`DagNode::priority/estimated_ms`, `DagPatternConfig.scheduling`.

### 3) Jittered backoff + Retry-After (`RetryPolicy`)
`JitterMode::{None, Full, Equal}`; jitter is deterministic from
node id + attempt (reproducible evidence, no RNG) and prevents
thundering-herd retries. `parse_retry_after_ms` reads `retry-after: 5`,
`Retry-After: 2s`, `retry_after_ms=1500`, `retry-after: 750ms`;
`RetryPolicy::scheduled_delay` floors the delay at the hint (5 min cap).

### 4) Agent role templates (`templates`)
9-template catalog: planner, researcher, coder, reviewer,
security-auditor, data-analyst, translator, executor, summarizer —
role prompt, enforceable capability caps, suggested budget/retry,
default verifier criteria. Read-only roles get no tools.
`AgentFactory::from_templates()`, `register_template()`,
`templates_to_json/from_json` with fail-closed validation.

### 5) Claim-evidence report (`assurance::ClaimEvidenceReport`)
Per-claim verdict/confidence, bound evidence (source + fingerprint +
redacted preview), reasons, contradictions, exact next actions.
`render()` / `to_json()` / `exit_code()` (0 pass, 2 uncertain, 1 fail).

## Tests and live proof

- Crate tests 111 -> 122 at wave 9.
- Live: `cargo run -p unified-orchestration --example wave9_live`.

## Unproven at wave 9 (addressed in wave 10 where noted)

- CLI/MCP wiring of templates and verifier report in the binary.
- Wave-barrier scheduling (fixed in wave 10: work-conserving).
- Real model/website provider not proven (mock provider).
