# Wave 20 lane G — Matrix 2,314 skills, agent-core fixes, specialist scenarios

Local only (not pushed/published). Source denominator:
`docs/inventory-matrix.md` Appendix A, Matrix commit
`bbd5e8538d9c8202d81c2d3f31a25623b331681b`, 2,314 unique skill ids
(2,020 intake/sagargupta, 125 scientific, 53 marketingskills, rest
specialist/orchestration/repo/proof/quality/security/ops/proposed…).

## Executable equivalents (`crates/skills/src/matrix_coverage.rs`)

- Ids embedded in `crates/skills/data/matrix-skill-ids.txt`.
- Every id resolves to exactly one row: domain, wave-19 specialist
  owner, Matrix manifest kind (planner/coder/reviewer/researcher/
  math/devops/context), permissions (repo.read/write, shell.test/
  build, docs.write — never publish/send), approval-required list,
  lifecycle status, coverage class.
- `StrongToken`: native tested executable Ali Studio skill sharing
  ≥2 meaningful tokens / exact leaf. `DomainEquivalent`: domain
  procedure native skill (planner/verifier/data/media/security
  core). `ManualProposed`: 4 proposed specs.
- `execute_equivalent` really runs the resolved native skill and
  returns an envelope naming Matrix id + equivalent id + class.
- `validate_manifest` (fail-closed), `CoverageGate` enable/disable,
  `coverage_report` (unmapped must be 0, executable equivalents
  counted only when native+tested+executable in the registry).

## Dropped-by-design (Ali rule, wave 20)

Incompatible/meaningless/harmful original parts are dropped
entirely, replaced by a compatible stronger equivalent, documented
`dropped_by_design`, and are **not deletion blockers**:

| Dropped | Replacement |
|---|---|
| 4 unconfirmed `skills/proposed/*` specs (sirena, context-haft, punytail, cloud-code) | planner/tool-router procedure; rows refuse execution |
| Niche upstream recipe content inside intake skills (specific framework/cloud recipes) | domain procedure + specialist owner + native executable core |
| External publish/send/deploy behaviour inside skills | approval-gated host sections; core permissions never grant it |

## Agent-core / orchestration fixes

1. **Stale checkpoint reuse** (`agent_core.rs`): completed outputs
   were recovered for a *different* supplied plan with the same node
   ids (same objective/state). Now recovery requires the supplied-
   plan fingerprint to match; a different plan re-runs its nodes.
2. **Retry budget overrun** (`agent_core.rs`): the repair retry
   could push usage past `max_steps`/`max_cost_units` because the
   budget gate reserved one attempt. Retry now only when headroom
   for a second attempt for the whole chunk fits.
3. **Unavailable specialist tool** (`specialists.rs`):
   `team_plan_nodes` silently turned `Unavailable` (no live driver
   in core) into plan nodes. It now fails closed at plan time with
   the limit text; `NeedsApproval` remains a node for agent-core's
   approval/sensitive gates; `Denied` unchanged.

## Specialist live scenarios (`crates/orchestration/tests/wave20_lane_g.rs`)

Code delivery, media production, and data analysis goals each form
a specialist team (planner+verifier mandatory), map steps to typed
local actions, and execute end-to-end through `run_goal` on a real
temp workspace, asserting Completed with every step output present.
Plus the three fix regressions above.

## Measured coverage (test output)

total 2314, unique 2314, unmapped 0, strong_token 54,
domain_equivalent 2256, manual/dropped_by_design 4,
executable_equivalents 2310. Skills tests: 3 passed.
Orchestration wave20 tests: 4 passed; wave19 specialists: 12 passed.

## Honest limits

DomainEquivalent is a category-level executable equivalent, not a
port of niche upstream content (dropped by design, above). Real
external drivers (browser/computer/telegram/gateway) remain host
sections, fail-closed in core. Live provider/model proof is not
claimed here.
