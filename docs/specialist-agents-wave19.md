# Specialist agents — wave 19

The agent core (`crates/orchestration/src/agent_core.rs`) executes
with six coarse roles. Wave 19 adds the roster layer on top:
`crates/orchestration/src/specialists.rs`, exported from the
orchestration crate root. It does not add a second execution
engine — a team plan converts to agent-core `PlanNode`s and runs
through `run_goal` with its approvals, budgets, checkpoints,
monitor timeline and proven/unproven report.

## The roster (24 specialists)

planner, researcher, coder, scripter, crawler, browser, computer,
video-editor, voice, subtitle, designer, tester, security, data,
news, telegram, gateway, media, scanner, writer, translator,
analyst, scheduler, verifier.

Every specialist carries:

- **Mission + capabilities** it honestly claims (4–5 each).
- **Tool-access matrix** over all 21 `ToolKind`s
  (files-read/write, code-run, model, http-local/external,
  browser-read/act, computer-perceive/act, media-inspect/edit,
  github-local/remote, news-fetch, scanner-run,
  telegram-read/send, gateway-route, scheduler-run,
  publish-send). Each cell is `Allow`, `Approval` or `Deny` with
  a reason. There is no implicit access: a missing cell would be
  a roster-validation failure.
- **Input/output schemas**: typed fields (`Text`, `Number`,
  `Bool`, `TextList`, `Artifact`, `Object`), required flags and
  descriptions. Payload validation refuses missing/ill-typed
  required fields, ill-typed optional fields, unknown fields,
  and artifact paths that are absolute, drive-prefixed,
  backslashed or escaping (`..`).
- **Budget profile**: weight for proportional allocation, hard
  step/wall/cost caps, max parallel width.
- **Verification spec**: acceptance criteria derived from the
  output schema (so they cannot drift from it), evidence fields
  that must be present and non-empty, and an independence flag.
- **Handoff targets**: the only specialists it may hand work to
  directly.
- **Keywords** that pull it into a team, and a **three-stage
  workflow decomposition** (prepare → execute → verifier check).

## Access is not availability

`authorize(id, tool, approved, host_provides)` returns one of
`Allowed`, `NeedsApproval`, `Denied`, `Unavailable`:

- `Deny` is absolute — approval and host sections cannot lift it.
- `Approval` needs an explicit approval for that step.
- Even allowed/approved work fails closed as `Unavailable` when
  the agent core has no live driver (browser, computer, news,
  scanner, telegram, media editing, external HTTP, remote
  GitHub, gateway, publish/send), unless the caller states the
  host section provides it. Local-safe adapters (localhost HTTP,
  read-only local git, media inspection, schedule store) are
  available and labelled as such. Nothing is simulated.

Safety invariants, enforced by `validate_roster()` and tests:
nobody may publish/send, send on Telegram, act in a browser or
on the computer, or write to remote GitHub on `Allow`;
independent checkers (tester, security, verifier) have
files-write `Deny`, so they cannot grade their own edits;
matrices are complete; evidence fields live in the output
schema; handoffs never target self; every goal-template edge is
a declared handoff and every template is an acyclic DAG.

`authorize_action` bridges the matrix to agent-core `Action`s
(write → files-write, connector telegram → telegram-send, unknown
connector → publish-send, the most restricted tool).
`team_plan_nodes` checks every step's concrete action against
its owner's matrix **before** execution: a tester step that tries
to write a file is an error at plan time, not mid-run.

## Decomposition templates

Goal-level templates (planner opens, verifier closes in all):
`media-production` (research → script → voice ∥ subtitles, with
thumbnail in parallel → edit → test → verify), `code-delivery`
(implement → test ∥ security ∥ docs), `research-report`,
`news-brief`, `telegram-operations`, `data-analysis`,
`web-automation`, `security-audit` (audit ∥ probe → fix →
retest), and `generic`. `select_template` picks by trigger
keywords, ties toward the more specific template, no match →
generic. Steps sharing a topological level are independent and
run as parallel specialists.

## Parallel team formation

`form_team(goal, total_budget)` (cap 12 members,
`form_team_capped` to change it):

1. Rejects short goals and goals containing a detected secret.
2. Instantiates the selected template pipeline.
3. Adds keyword-matched specialists outside the template as
   parallel branch steps after the research/plan anchor, feeding
   the verifier — only when both handoff edges are declared, so
   the plan never invents an undeclared edge.
4. Computes topological levels via the agent-core DAG validator.
5. Allocates budgets (`allocate_budgets`): proportional by
   weight, capped by profile, step/cost shares never summing
   past the total, wall time a per-member cap. Starving totals
   fail closed instead of silently under-funding a member.
6. States, per member, approvals needed and blocked tools, and
   an `unproven` list (host-only tools, deterministic routing —
   no model judgement is claimed).

## Handoffs and verification

`validate_handoff(from, to, payload)`: declared edge only,
receiver required inputs present and well-typed, at least one
sender output field carried, no undeclared fields, and a
detected secret refuses the whole handoff.

`verify_specialist_output(id, payload)`: output-schema
validation + evidence fields present/non-empty + acceptance
criteria as agent-core `AcceptanceEvidence`. A claim with empty
evidence (e.g. a coder summary with no test output) never
passes.

## Monitor timeline

`TeamTimeline` records formation, parallel levels, planned and
actual handoffs, and specialist verifications as ordered
`TimelineEvent`s, merges an agent-core `AgentReport` timeline
with renumbered sequence, renders as text, and emits structured
point events (`specialist-team-formed`, `specialist-handoff`)
into the one shared bug-monitor file. Details carry ids and
counts, redacted — never goal or payload text.

## Live proof

`cargo run -p unified-orchestration --example wave19_specialists_live`

Forms the media team for “Research solar pumps, write a script,
edit a video with voice and subtitles, then test it” on a temp
fixture workspace (research notes + an independent `check.py`
harness the tester runs but cannot write), validates handoffs,
matrix-checks plan nodes, executes research → script →
(voice-plan ∥ subtitles ∥ thumbnail) → video manifest →
independent test → verify through `run_goal`, verifies
specialist outputs with evidence, and prints/audits the merged
monitor timeline. Subtitle timestamps trip the core
sensitive-content digit gate, so that step carries an explicit
approval — the same path a user approval takes.

Honest limits of the live proof: voice is a voice *plan* and the
video step writes an edit *manifest*; real TTS and rendering are
media-section work and are reported unproven, never simulated.
Browser/computer/telegram/news/scanner/gateway live actions
likewise remain host-section work, surfaced per member as
blocked tools.

Tests: `crates/orchestration/tests/wave19_specialists.rs`
(roster invariants, matrix decisions, schemas, templates, team
formation, budgets, handoffs, verification, plan-node matrix
checks, timeline + monitor file).
