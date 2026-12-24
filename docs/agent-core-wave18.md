# Agent core wave 18 - 0-to-100 (v0.1, local)

Ali asked: what capability works "0-to-100", and to build the same
standard, stronger, inside this tool.

## What 0-to-100 actually is

Not one model call. A capable agent system composes: goal intake,
research with evidence, a plan DAG, parallel subagents, real tools
(files, code, browser, computer, connectors), memory, a monitor
timeline, verification against acceptance criteria, recovery from
failure/interruption, approvals on side effects, scheduling, and a
final report that separates **proven** from **unproven**. The model
supplies judgement inside that spine; the spine is what makes the
work trustworthy and resumable.

## What already existed (audit)

Planner (structured requests), DAG patterns with bounded
parallelism/joins/sub-workflows, agent loop with exactly-once tool
dispatch, HITL interrupts + shared budget, checkpoint/resume,
provenance/episodic/vector memory, assurance + claim-evidence
verification, bug monitor with timeline audit, mission runner,
trained native router brain, gateway model provider, computer-use
perception types, control-plane catalog.

Gaps found: no concrete local tool layer (file research/writes,
build/test execution), no connector abstraction with honest
availability, no scheduling store, no goal-level
intake/approval/recovery/report composition, and the mission/agent
surfaces were not wired into the binary beyond `plan`/`control`.

## What wave 18 added

`crates/orchestration/src/agent_core.rs` (new module):

- **Intake** - `GoalSpec::intake` validates objective/workspace
  before any work; acceptance criteria and constraints are typed.
- **Routing** - deterministic own-router (`route_goal`) to
  connectors; the report always states whether a model was used.
  The trained `agent-brain` router and an optional connected model
  (gateway/website via `GatewayProvider` + `run_mission`) supply
  judgement when configured; never silently substituted.
- **Connectors** - `connector_catalog`: files/code/model available
  with stated limits; browser/computer/GitHub fail closed with the
  exact reason (live drivers/host account live elsewhere; this
  core never reads tokens and never simulates them).
- **Research** - bounded workspace scan (file/byte caps, skips
  `.git`/`target`/`node_modules`), exact file/line citations,
  secret-redacted excerpts.
- **Plan DAG** - `canonical_plan` (research -> implementation ->
  verify -> report; undeclared implementation nodes rewire onto
  research) and `plan_levels` (cycle/duplicate/unknown-dep
  rejection, topological levels).
- **Parallel subagents** - independent nodes in a level run on
  scoped threads, bounded by `max_parallel`; peak parallelism is
  reported.
- **Tools** - workspace-confined reads/writes (path escape
  refused), allowlisted direct-argv commands (no shell; built
  workspace artifacts runnable; publish/push/destructive refused),
  timeouts, output caps, secret redaction.
- **Approvals** - `RequireApproval` pauses before any unapproved
  side effect, checkpointed, listing pending node ids;
  `AutoLocal` still cannot perform external actions.
- **Recovery** - checkpoint after every level; resume skips
  completed nodes and reports them as recovered; one repair retry
  per node; dependents of failed nodes block instead of running.
- **Verification** - acceptance criteria (assurance grammar)
  checked over real node outputs; a miss is
  `VerificationFailed`, never "completed".
- **Memory** - run records appended to `agent-memory.jsonl`
  (fingerprint + keywords only), keyword recall of prior runs.
  Provenance/episodic/vector memory remain available via the
  mission runner.
- **Monitor** - per-phase timeline in the report plus
  `agent-core-level`/`agent-core-run` bug-monitor points (counts
  only, no goal text).
- **Scheduling** - persisted `ScheduleStore`: one-shot/recurring
  goals, due computation, no catch-up storm after downtime. The
  host loop calls `due`; no daemon is spawned by the core.
- **Report** - `AgentReport` with status, plan, outputs, failures,
  pending approvals, timeline, and always-present proven/unproven
  lists.
- **CLI** - `unified goal connectors|research|schedule-list`
  (read-only surfaces; full execution is the typed `run_goal`
  crate/API call because a plan carries typed actions). Registered
  in help, completions, and the capability count (38 -> 39).

## Live proof

`crates/orchestration/examples/wave18_live.rs` runs the full
scenario in a temp workspace: spec file -> intake -> research cites
`SPEC.md:1` -> approval pause (no file written) -> approve -> resume
recovers research -> parallel writes of module + tests -> real
`rustc --test` compile -> test binary executes (2 passed) ->
acceptance verification -> schedule due check -> memory recall ->
timeline + proven/unproven printed, monitor events asserted.

Tests: `crates/orchestration/tests/wave18_agent_core.rs` (6,
capped).

## Honest limits / unproven

- Browser, computer-use, and GitHub live actions: connectors fail
  closed here; proof needs the website section / host desktop /
  connected account.
- Free-form decomposition of an unstructured goal without a
  connected model: the planner/caller supplies structure.
- External actions (publish, push, send, release): refused by
  design; they stay explicit human-approved steps elsewhere.
- Web API / MCP exposure of `run_goal`: the command adapter is
  ready for one-call wiring; not wired this wave to avoid the
  webchat/API lanes' files.
- Real Windows/desktop and signed-in website proof: host machine
  only.
