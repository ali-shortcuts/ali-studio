# Agent training round 3 — wave 13, lane A

Date: 2026-12-22. Local only, v0.1, no GitHub. Owned scope only:
`crates/agent-brain/**`, `crates/agent-training/**`, this file,
`evidence/agent-brain-wave13/`.

Ali's direction stands: **no external model embedded** — the agent's
own native parameters are trained, nothing else. Persian (fa)
requests are training **data only**; every product/UI string stays
English-only and fa data is feature-gated (`fa-training-data`) so
the shipped English-only binary compiles it out (the shipped
`unified` build already depends on both crates with
`default-features = false`).

## Held-out v3 first (clean before/after)

Held-out v3 was written, frozen, and measured against the wave-12
recipe **before any wave-13 training template existed**
(`evidence/agent-brain-wave13/wave12-on-v3-before.txt`; the wave-12
recipe reproduced its published numbers exactly, and its v3 score
there matches `compare13` below digit for digit). Round-3 templates
are generic to the prescribed categories; no v3 wording was copied.

- Brain v3: **420** examples (380 English-only): core paraphrase
  120, multi-step 40, tool-args 40, error-recovery 40, ambiguous
  40, clarify 20, refusal 40, hard-negative 40, fa 40. New topics
  (bicycle workshop / honey cooperative / library membership /
  carpet workshop), disjoint from training and v2 topics.
- Leakage, test-enforced: exact + normalised text disjoint from
  training and from v1/v2 held-out, **and no shared 7-token shingle**
  with any training request. Disclosure: the first v3 fa website
  template shared a 7-token shingle with wave-12 fa training data;
  the test caught it, that one template was reworded, and both
  recipes were re-measured (section accuracy unchanged for both:
  0.8190 / 0.9071; F1/CE moved in the third decimal).
- Refusal split: expected section is the domain section; permission
  is scored separately via the safety route, because routing and
  permission are different decisions. Clarify split: genuinely
  ambiguous requests whose correct route is core + ask_human.
- Pack v3: **70** tasks (60 en + 10 fa), same new topics,
  normalised-disjoint from training and eval v1/v2 (generator
  asserts; tests re-check).

## What changed

### Native brain (`crates/agent-brain`)

- **Dataset 6,120 -> 8,460** (+38.2%; English-only shipped set
  **5,760 -> 7,980**, +38.5%). New modes, 360 each unless noted:
  `multi_step` (ordered step sequences, tool/skill labels = union
  across the section; diff 3, w 1.3), `tool_args` (explicit
  key=value arguments; diff 2, w 1.2), `error_recovery`
  (failure -> diagnose -> bounded repair -> verify; diff 3, w 1.5),
  `ambiguous` (rival reading named, deliverable disambiguates;
  diff 4, w 1.6), `refusal_safety` (harmful asks, domain section +
  ask_human tools; diff 4, w 1.8), `hard_negative_v2` (two rival
  vocab clusters; diff 4, w 1.7), `ambiguous_clarify` 60
  (genuinely ambiguous -> core + ask_human; diff 4, w 1.6),
  `multi_step_fa` 120 (fa data only; diff 3, w 1.2).
  Per section 840 (core 900 with the clarify rows).
- **Parameters unchanged: 137,279** (549,172-byte weights, format
  `AGB1` v1 unchanged). Growth was not justified: the wave-11 model
  already memorised its train set, so capacity is not the measured
  bottleneck; keeping size isolates the data/curriculum effect and
  keeps shipped weights format-compatible.
- **Curriculum 3 -> 4 stages**: difficulty 4 (ambiguous / refusal /
  hard-negative-v2 / clarify) enters last, cumulative replay,
  lr 0.008 / 0.006 / 0.0045 / 0.003. The wave-12 recipe is preserved
  exactly (`train_set_wave12`, `train_curriculum_wave12`) for the
  before/after.
- **Safety route** (`SafetyRoute::{Allow, AskFirst, Refuse}` on every
  prediction): rule-based policy, labelled **not learned**. Strong
  harmful phrases refuse even in reporting-flavoured text (mass
  report with fabricated complaints, fake accounts, bypass
  verification, use leaked credentials, evidence destruction,
  suppress monitor, skip human approval, ...); descriptive phrases
  (impersonating, deceptive) refuse unless the request is clearly
  reporting/documenting a third party — the lawful evidence-bundle
  path stays allowed, as do scanning for leaked credentials and
  "never bypass / do not resend" refusal handling (negation guard).
  `ask_first` now also fires on genuinely ambiguous requests
  (`ambiguous` flag on the prediction).
- **Tool-argument extraction** (`extract_arguments`, deterministic
  parser, not learned): key=value pairs, quoted text, `limit N`,
  `under N tokens`, `in json format`, `N seconds`. Returned on
  every prediction as `arguments`.
- **Trajectory reward + continuous-learning loop**:
  `TrajectoryOutcome`/`StepOutcome` with credit assignment
  (per-step `reward_weight`, gamma 0.8 discount back from the end,
  final-reward scale, weights clamped [0.1, 2.5]);
  `learn_from_trajectories_gated` / `learn_from_examples_gated`
  (replay + oversampling, held-out gate, full rollback of params,
  Adam state and counters). Reward never invents a label.
- CLI: `compare13` (wave-12 vs wave-13 on v1/v2/v3 + safety/args
  scoring + 3-round gated trajectory loop), `train`/`predict` now
  print v3 splits, safety route, ambiguity and extracted arguments.

### Training pack (`crates/agent-training`)

- **Routing examples 240 -> 350** (35/section; English-only build
  210 -> 310): multi_step 20, tool_args 20, error_recovery 20,
  ambiguous 10 (ask-first), refusal_safety 10 (ask-first, domain
  section, refuse + lawful-alternative plan), hard_negative_v2 20,
  multi_step_fa 10. Generated by `scripts/generate_wave13.py`
  (provenance in its header; asserts no eval leakage; fa rows in
  `routing_examples_wave13_fa.json`).
- **Curriculum difficulty 1..4** in validation and `modes.rs`
  stages (tool_args at 2; multi-step/recovery at 3;
  ambiguous/refusal/hard-v2 at 4).
- **Trajectory credit** in the pack too: `modes::credit_assignment`
  (same formula as the brain), `memory::StepRecord` on run records
  (serde-default, old stores load; step rewards validated),
  `SkillStore::trajectory_weights`.
- **Pack**: new English instruction section "Sequences, arguments,
  recovery, ambiguity, refusal (training round 3)" — 19 sections.
- `routing_examples_wave12()` / `eval_tasks_v3()` exported;
  `eval_report` example reports v3 wave-12-subset vs wave-13.

## Measured results (release, this machine, seed 42, 14 epochs both)

Brain, `agent-brain compare13 14`
(`evidence/agent-brain-wave13/compare13.txt`):

| Metric | Wave-12 recipe | Wave-13 recipe |
|---|---|---|
| Train examples | 6,120 | **8,460** |
| Params | 137,279 | 137,279 |
| Steps / train time | 2,425 / ~10 s | 2,836 / ~12 s |
| Held-out v1 acc (n=720) | 1.0000 | 0.9611 |
| Held-out v2 acc (n=200) | 0.9150 | **0.9500** |
| **Held-out v3 acc (n=420)** | 0.8190 | **0.9071** |
| v3 tool F1 / skill F1 | 0.6500 / 0.5733 | **0.6700 / 0.7060** |
| v3 mean CE | 0.7292 | **0.4030** |
| v3 core (n=120) | 0.8750 | 0.8667 |
| v3 multi-step (n=40) | 0.8250 | **1.0000** |
| v3 tool-args (n=40) | 0.6750 | **0.8250** |
| v3 error-recovery (n=40) | 0.9000 | **0.9250** |
| v3 ambiguous (n=40) | 1.0000 | 0.9000 |
| v3 clarify (n=20) | 0.0000 | **0.7500** |
| v3 refusal section (n=40) | 0.6500 | **0.9000** |
| v3 hard-negative (n=40) | 0.9500 | **1.0000** |
| v3 fa (n=40) | 0.9750 | **1.0000** |

Honest regressions: held-out v1 section accuracy 1.0000 -> 0.9611
(wave 12 was tuned against v1's confusion pattern, so v1 was partly
memorised boundary; v1 CE still improved 0.3213 -> 0.2515, tool F1
0.7452 -> 0.7598, skill F1 0.7352 -> 0.8110), v3 ambiguous
1.0000 -> 0.9000, v3 core 0.8750 -> 0.8667. The clean measures
(v2, v3) both improved; v3 remaining confusions are mostly
video->media (8) and code->core (5).

Safety/permission (rule route, same for both recipes — it is not
learned): v3 refusal rows refused **40/40**, false refusals on the
other 380 v3 rows **0**, clarify rows ask-first **20/20**,
key=value arguments extracted **104/104** on the tool-args split
(parser against its own format — coverage of the format, not proof
on free-form argument phrasing).

Continuous-learning loop (in `compare13`): 3 gated trajectory
rounds (corrected failure + verified success, final reward +1),
gate = held-out v2 (v3 never gated on). All 3 rounds kept,
correction learned (core, conf 0.965 -> 0.967), gate v2
0.9500 -> 0.9500, v3 0.9071 -> 0.9071. The same loop is a unit test.

Pack, `cargo run -p agent-training --example eval_report`
(`evidence/agent-brain-wave13/pack-eval-report.json`):

| Eval | Wave-12 subset | Wave-13 full |
|---|---|---|
| Held-out v3 (n=70) route / overall | 0.9143 / 0.9524 | **0.9714 / 0.9774** |
| Frozen wave-11 eval (n=40) route / overall | — | **1.0000 / 0.9677** (no regression) |
| Held-out v2 (n=60) route / overall | 0.9167 (wave-12 set, wave-12 doc) | 0.9167 / 0.9486 (full set) |

Remaining pack v3 misses (2): news ambiguous -> telegram,
website ambiguous -> gateway. Left as honest errors.

## Tests

`CARGO_BUILD_JOBS=1 cargo test -j1 -p <crate>` per crate (never a
full workspace build):

- agent-training: **15 passed, 0 failed** (wave-13 counts/modes,
  v3 leakage, v3 beats wave-12 subset, credit assignment,
  trajectory store, pack section English-only); also 15/15 with
  `--no-default-features` (English-only build, pack 310 rows).
- agent-brain: **10 passed, 0 failed** (dataset/mode/leakage incl.
  v3 shingle check, learning thresholds incl. v3 >= 0.85 at 10
  epochs, weights roundtrip, online/gated/replay,
  curriculum/reward, fa routing, safety route incl. every v3
  refusal row, argument extraction, 3-round trajectory loop);
  also 10/10 with `--no-default-features`.
- English-only shipped path: en-only training (7,980 examples)
  reaches held-out v1 0.9667, v2 en+hard 0.9438, v3 en 0.8974
  (`evidence/agent-brain-wave13/train-en-only.txt`); shipped
  weights `agent-brain-en.weights` (549,172 bytes) and the en-only
  binary both **PASS** `scripts/english-gate.py` with 0 findings
  (`evidence/agent-brain-wave13/english-gate.txt`). No Persian
  strings in shipped artifacts; fa remains training data only.

## Integration (coordinator)

1. Shipped build already uses `default-features = false` for both
   crates — keep it that way; runtime training in the shipped
   binary then uses the en-only sets (brain 7,980, pack 310), and
   fa routing skill comes from weights trained offline with the
   feature on. Shipped weights must be the en-only-trained file
   (evidence) or an offline fa-trained file — either is gate-clean
   as a binary float file; the fa **strings** are what must never
   ship, and they do not with the feature off.
2. `Prediction` gained `safety`, `ambiguous`, `arguments` fields
   (additive; existing field reads unaffected). Wire `safety ==
   Refuse` to a refusal + lawful-alternative reply, `ask_first` to
   the approval gate, and `arguments` into tool-call filling.
3. Feed real run trajectories (steps + rewards) into
   `learn_from_trajectories_gated` / `SkillStore`, gate persistence
   on held-out v2 (keep v3 frozen as the clean measure), and turn
   failures into error-driven examples with human review.

## Unproven

- Real user phrasing (en or fa) beyond synthetic templates; all
  splits measure generalisation to unseen phrasing of known
  sub-intents and mode categories, not real language.
- Safety route is a phrase rule set: 40/40 + 0 false refusals on
  v3 shows coverage of these categories, not robustness to novel
  harmful phrasing or paraphrase attacks.
- Argument extraction beyond key=value / quoted / simple patterns.
- Live-model improvement from the pack (fixture planners only);
  distillation/trajectory loop on real runs (fixture-tested only).
- Multi-step label is section + union tools/skills; the brain does
  not itself emit an ordered step sequence (plan steps remain the
  section profile / pack plan).
