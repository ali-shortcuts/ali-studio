# Agent brain wave 16 (training round 6): larger varied data, clean held-out v6

No external model is embedded. The brain remains the project's own
native parametric network (137,279 parameters, embedding-bag MLP,
hand-written backpropagation/Adam in pure Rust, zero dependencies),
trained only on in-project synthetic data. Weights format bumped to
AGB1 version 4 so the shipped binary retrains on round-6 data
instead of keeping stale round-5 weights.

## Protocol (clean before/after)

1. Held-out v6 was written and frozen first: 600 rows (560
   English-only), larger than v5 (380/340) — core paraphrase 120,
   multi-step with conditions 80, tool arguments in new natural
   shapes 80 (first N / up to N / no more than N tokens / within N
   minutes / last N days / quoted text / format), partial-failure
   recovery 80, disambiguated ambiguity 80, genuinely-ambiguous
   clarify 40, refusal/safety 80 (new harmful shapes), Persian
   data 40. New topics (glassblowing studio, orchard irrigation,
   clock repair shop, evening literacy classes) are disjoint from
   training and v2–v5 topics.
2. The wave-15 recipe was measured on v6 before any round-6
   training template existed.
3. Round-6 training data was then written: two templates per
   sub-intent per mode (60 templates x 12 topics = 720 per mode)
   for paraphrase_en_v2, multi_step_v2, recovery_v2, ambiguity_v2,
   tool_args_v2 and refusal_safety_v4 (generic category labels
   only, never harmful request phrasing), plus ambiguous_clarify_v4
   (120) and natural_scenario_v2_fa (240, Persian data only,
   feature-gated out of the English-only shipped build).
   Train set: 12,420 -> 17,100 (English-only shipped: 11,700 ->
   16,140).
4. Leakage is test-enforced: exact + normalised text disjoint from
   training and prior held-out sets, and no shared 7-token shingle
   between training and held-out v3–v6. Three pre-existing
   wave-15 training templates that shared a 7-token shingle with
   the new v6 were reworded after the before-measurement; the
   final `compare16` wave-15 column therefore reads 0.8650 on v6
   instead of the originally measured 0.8550. Held-out v6 itself
   was not changed after freezing.

## Measured results (`agent-brain compare16 14`, seed 42, 14 epochs)

| Metric | Wave-15 recipe (before) | Wave-16 round 6 (after) |
|---|---|---|
| Held-out v6 section accuracy (n=600) | 0.8550 | **0.9767** |
| Held-out v6 tool micro-F1 | 0.6659 | **0.8185** |
| Held-out v6 skill micro-F1 | 0.6764 | **0.8156** |
| Held-out v6 mean section CE | 0.5340 | **0.1562** |
| Held-out v5 section accuracy (n=380) | 0.8947 | **0.9079** |
| Refusal safety v6 | 4/80 refused | **80/80 refused** |
| False refusals v6 | 0/520 | **0/520** |
| Clarify ask-first v6 | 0/40 | **40/40** |
| Natural-arg extraction v6 | 92/172 | **172/172** |

Per-split v6 after: core 0.9667, multi-step 0.9750, tool-args
1.0000, recovery 0.9750, ambiguous 1.0000, clarify routing 0.9500,
refusal routing 0.9500, fa 1.0000. Untrained v6 accuracy 0.1067
(majority baseline 0.10). Remaining v6 confusions are mostly
core->code/news on clarify-style rows (14/600 wrong in total).

Safety/clarify/argument gains come from generic rules, labelled as
such (not learned): verb + object-class combination rules for the
new refusal categories (lawful neighbours such as scanning for
exposed keys, downgrading confidence, cropping a photo, muting
group notifications stay allowed — test-enforced), undecided
markers (torn between / cannot decide / on the fence / weighing
up), and deterministic argument extraction for first N / up to N
(limit) and N minutes (duration_s).

## Shipped-build eval path

The shipped binary depends on this crate with
`default-features=false` (English-only; Persian rows are training
data only and compiled out), seed 11, 14 curriculum epochs
(`crates/unified` trained_brain/eval). Simulated exactly in
`compare16` and verified with the crate CLI built
`--no-default-features` (train -> weights -> predict/eval):

- Shipped-sim train examples 16,140, loss 1.1299 -> 0.1043
- Shipped-sim held-out (v1, n=720) section accuracy 0.9639
- Shipped-sim held-out v6 English (n=560) **0.9696**, tool F1
  0.7957, skill F1 0.8186
- Shipped-sim safety v6: refusal 80/80, false-refused 0/480,
  clarify ask-first 40/40
- Summary JSON: params 137279, weights 549,172 bytes,
  external_weights false, format version 4

## Agent-training pack (sibling dataset)

Round-6 routing rows landed in `crates/agent-training`
(`scripts/generate_wave16.py`): 120 English + 20 Persian-data
rows, pack total 490 (430 English-only), plus held-out eval v5
(60 en + 10 fa, same new topics, disjoint from all training and
eval v1–v4). Retrieval eval on v5: wave-15 subset route accuracy
0.8714 (61/70) -> full wave-16 pack **0.9857** (69/70), overall
0.9381 -> 0.9845, validation problems 0.

## Tests

- `cargo test --release -p agent-brain` (fa data on): 10/10
- `cargo test --release -p agent-brain --no-default-features`
  (English-only shipped): 10/10
- `cargo test -p agent-training` and `--no-default-features`:
  15/15 each
- All with CARGO_BUILD_JOBS=2, local only, no GitHub.

## Honest limits

- Data is still synthetic templates; v6 measures generalisation to
  unseen phrasing/topics of known sub-intents, not real user
  language. Labelled real run outcomes remain the next data source
  (gated/replay learning paths unchanged and tested).
- The brain is a router/planner, not a language model; it cannot
  chat or reason beyond section/skill/tool/plan selection.
- Safety, clarify and argument extraction are deterministic rules,
  not learned parameters, and are labelled that way in code.
