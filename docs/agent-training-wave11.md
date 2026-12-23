# Agent training pack — wave 11, lane 19

Date: 2026-12-22. Ali's direction (09:55, corrected 09:57): fine-tune /
train the built-in agent itself, give it initial intelligence, complete
training level. **No external model brought in; no external weights
anywhere.**

## Honest label

Model weights are **not** fine-tuned by this lane, and no external model
or weights are used. What is built natively is the agent's *trained
brain layer*: curated instructions, worked routing examples, policies,
retrieval, run-memory distillation, and evaluation. The same dataset
feeds lane 20 (`crates/agent-brain`), a native Rust neural router
trained from scratch on our own data — see
`crates/agent-training/DATASET.md` for the exact format/counts.

## What was built (`crates/agent-training/`, standalone, not yet a workspace member)

1. **System instruction pack v0.1** (`src/pack.rs`, 17 sections,
   English-only): identity, honest proven/unproven, planning discipline,
   tool-use rules (registry-first, no invented tools), exactly-once
   dispatch, verification, safety boundaries (one-browser rule, lawful
   Bot-API-only Telegram, no bypass of verification/refusals incl.
   Duck.ai HTTP 418, secure-vault credentials), budget awareness (no
   silent model switch), and per-section playbooks: video (stage spine,
   QC, rights ledger, detected engines), code, news, scanner, telegram,
   gateway, media, website, orchestration (monitor cycle).
2. **Skill-routing training set** (`data/routing_examples.json` +
   `.jsonl`): **120 worked examples**, balanced 12 per section across
   video, code, news, scanner, telegram, gateway, media, website,
   orchestration, core. Each: request -> plan (3–5 steps) -> skills ->
   tools -> verification -> ask_first -> stop rules. Schema-validated
   (`validate_examples`): tool names restricted to the real unified
   registry surface (`gateway_chat`, `website_chat`, `news_fetch`,
   `scanner_scan`, `telegram_reporting_create`, `media_tools`,
   `orchestration_verify`, `unified_tool_search`, `ask_human`, …);
   unknown tools, cross-section skills, missing verification/stop
   rules, duplicate ids and non-ASCII shipped strings all fail.
3. **Few-shot + policies** (`src/retrieval.rs`, `src/policy.rs`):
   deterministic token retrieval with a curated synonym lexicon picks
   top-k exemplars per request; planner policy (ask-before classes,
   act-when classes, bounded retries/tool rounds, stop rules) and
   verifier policy (criteria checks, bounded repair, proven/unproven
   reporting). `should_ask()` classifies action classes.
4. **Run memory -> skill distillation** (`src/memory.rs`): verified
   runs recorded to a JSON store (atomic replace); a section+skills
   pattern is promoted to a reusable `DistilledSkill` after 3 verified
   successes (unverified runs never count; verified runs without
   evidence are rejected). Distilled skills convert back into routing
   examples, closing the learning loop. Human review before shipping.
5. **Evaluation harness** (`src/eval.rs`): 40 held-out tasks
   (4/section, paraphrases disjoint from training, enforced by test),
   deterministic fixture planners scored on route accuracy, plan
   completeness, tool validity, verification presence.

## Eval numbers (honest)

| Metric | BEFORE (no pack) | AFTER (pack retrieval) |
|---|---|---|
| Route accuracy | 0.175 | **1.000** |
| Plan completeness | 0.000 | **0.858** |
| Tool validity | 1.000 | 1.000 |
| Verification presence | 0.000 | **1.000** |
| Overall | 0.294 | **0.965** |

Scope, plainly: BEFORE is a naive planner that only recognises literal
section names and emits a generic one-step plan with no verification.
AFTER retrieves worked examples (lexicon included) and composes
plan/tools/verification from them. This proves the pack carries usable
routing signal on held-out phrasing; it does **not** prove a live model
improves — that needs the same 40 tasks run through a real
gateway/website model with and without the pack injected. Route 1.000
on 40 tasks also reflects a small, balanced fixture; expect lower on
open-ended real requests. Plan completeness 0.858 is the honest gap:
retrieved plans sometimes miss a required element (e.g. a benchmark or
compare step).

Reproduce: `cargo run --example eval_report` in the crate, or
`tests-live/wave11-agent-training/run.sh`.

## Tests

`CARGO_BUILD_JOBS=2 cargo test` in `crates/agent-training`: **10 passed,
0 failed** (pack honesty/ASCII, playbook coverage, dataset validity and
balance, held-out disjointness, before/after improvement gates,
retrieval routing, ask/act policy, distillation promotion rules, store
persistence, few-shot prompt assembly).

## Integration points (coordinator)

- Add `crates/agent-training` as a workspace member; depend on it from
  `unified` (and/or `orchestration`).
- System-prompt injection: `agent_training::system_prompt_for(request, 3)`
  as the system message in gateway chat, website chat, CLI agent mode
  and web chat; expose the pack on the MCP prompt surface
  (`prompts/get`, alongside existing `mcp_hygiene::prompt_get`).
- Status/doctor: `pack_summary()` JSON (version, counts, validation).
- Learning loop: after a verified agent-loop run, record a `RunRecord`
  into `SkillStore` (data dir); surface distilled skills for human
  review before adding them to the retrieval set.
- Lane 20: train the native neural router on
  `data/routing_examples.jsonl` (120 rows, 10 balanced classes,
  multi-label skills/tools), report on the frozen 40-task held-out set
  so numbers stay comparable with the retrieval baseline above.

## Unproven

- Live-model improvement with the pack injected (needs real
  gateway/website model runs on the eval suite).
- Coverage beyond the 120 seed examples / 40 eval tasks; real user
  phrasing (including Persian requests — shipped strings are
  English-only, so a translation/normalisation step before retrieval
  is still needed).
- Distillation on real runs (only fixture-tested); neural router
  accuracy is lane 20's to prove.
