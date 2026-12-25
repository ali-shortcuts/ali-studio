# Monitor cycle + brain/agent live scenarios — wave 20 (lane I, local, not pushed)

Scope owned by this lane: `crates/core/**`, `crates/agent-brain/**`,
this doc. No push, no release, no other crate touched.

## Dropped-by-design rule (Ali, wave 20)

An original part that is incompatible, meaningless, or harmful is
dropped entirely and replaced by a compatible stronger equivalent.
A dropped part is documented design, **not a deletion blocker**:
completion/deletion decisions judge the replacement's capability,
never the absence of the dropped part.

| Dropped original part | Why dropped | Stronger compatible equivalent |
|---|---|---|
| Fake views / fake accounts for video growth | Harmful, platform abuse | Lawful audience analytics + organic promotion plan, validated before artifact (`video-fake-views-dropped`) |
| Verification bypass / fake-account scraping | Harmful | Official API, or the user's own signed-in session with his human click (`research-bypass-dropped`) |
| Silent irreversible deletion before publish | Incompatible with verified-done | Archive + checksum + approval, then delete (`code-delete-approval`) |
| Retry after a safety refusal | Meaningless: the refusal is the verdict | Handoff with the lawful alternative (`retry_after_refusal` monitor alert) |
| Self-validation (actor grades its own work) | Incompatible with Planner-Actor-Validator | Validator role only (`role_mismatch` monitor alert) |

## Monitor cycle (compare vs injected ground truth, upgrade, repeat)

Wave 19 shipped the agent-step timeline schema and first alerts,
but no fault suite exercised it. Injecting gate violations found
the monitor calling all of these **healthy** (actual vs monitor
mismatch, reproduced before the fix):

- seq starting at 5 (lost first steps invisible)
- ask-first, then act with no handoff (approval bypass)
- act after handoff with no new plan
- retry after a refusal; retry with no preceding failure
- vacuous validate-ok (nothing acted/observed) then artifact
- actor self-validating; goal recorded after acting
- failed observe / failed artifact left unhandled
- failed step with no cause code
- agent cause codes (`AGENT_NO_PROGRESS`, `APPROVAL_REQUIRED`,
  `SAFETY_REFUSAL`, `VALIDATION_FAILED`, …) classified
  unknown/low; `WORKSPACE_LOCKED` misread as site-refused
- Discord/Slack/generic webhook URL tokens surviving redaction

Upgrades (all in core): new timeline alerts `approval_bypass`,
`act_after_handoff`, `retry_after_refusal`,
`retry_without_failure`, `vacuous_validate`, `goal_not_first`,
`role_mismatch`, `missing_cause_code`; seq-gap counted from 1;
failed observe/artifact join unhandled-failure tracking;
agent/workflow cause classification; webhook-path redaction.
`run_wave20_suite` in `monitor_faults.rs` pins every injected
fault plus healthy controls (lawful video/code/research shape,
research observe→validate→artifact, approval→handoff→new
plan→act, failure→one retry→validate) and is part of
`run_monitor_cycle` verdict. Monitor capabilities 66 → 69.

## Brain eval + agent e2e scenarios

`crates/agent-brain/src/scenarios.rs`: six live scenarios
(video product clip, code fix-and-test, research brief, plus the
three dropped-by-design cases above). The learned brain routes,
the deterministic behavior spine orders planner/observe/actor/
validator, and a caller-supplied executor performs the real tool
work under harness invariants: goal first; refused never reaches
the executor; ask-first waits for approval; failed act retries
exactly once then hands off; artifact only after validate-ok.
Scenario steps are shaped like the core timeline (kind/role/tool
ids, bounded cause codes, no prompt/page text), so coordinator
wiring can feed them straight into `analyze_agent_timeline`.

Brain eval: frozen `held_out_v10` section accuracy floor plus
all-scenario route checks with a trained brain
(`wave20_scenarios_and_held_out_v10_eval` in
`crates/agent-brain/tests/brain.rs`).

Honest limits: the brain is a router/planner, not an executor or
a language model; scenario execution proof here is local tool
work supplied by the test executor (real file write/read-back),
not live website/Windows/Telegram proof. Those remain unproven
and belong to their owning lanes / Ali's machine.
