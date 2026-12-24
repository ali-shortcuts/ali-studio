# Brain training wave 19 wide - own intelligence, wide training (v0.1, local, not pushed)

Ali's direction: search the internet for many parameters, train
the agent again for its own intelligence/power; parameters some,
but training type very wide and extensive; use every idle GitHub
machine for training; ready parameters/datasets/libraries
licence-checked; pure Rust. This lane owns `crates/agent-brain/**`,
`crates/agent-training/**`, this doc and `docs/training/**`.
**No push** (lane constraint): GitHub-machine execution therefore
awaits Ali/coordinator approval to push; the workflow contract is
implemented and proven locally end-to-end (below), ready to upload.

No external model is embedded or downloaded. No external dataset
is copied. Safety/clarify/argument extraction remain deterministic
rules, labelled as such - they are not learned parameters.

## Research conclusions (licence-aware)

Small-model/agent training methods surveyed: curriculum learning,
synthetic data + decontamination, trajectory distillation, DPO vs
RLHF/GRPO, Toolformer-style verified tool use, continual learning
(replay/EWC), scaling laws, label smoothing/focal/class-balanced
loss, hard-negative mining, AdamW + warmup/cosine + EMA,
benchmark contamination, machine unlearning, prompt-injection
instruction hierarchy.

- For a tiny model, data quality/curriculum/eval beat raw
  parameter count; grow data with parameters (Chinchilla lesson),
  never parameters alone. Applied: params x2.9, data x1.9.
- Synthetic data needs diversity axes, verification, dedup and
  decontamination, plus real/local anchors, or it collapses.
  Applied: template tables x topic axes, exact/normalised/
  7-token-shingle leakage tests, local trajectory distillation.
- DPO is cheap/stable for fixed preference pairs; online RL/GRPO
  suits verifiable multi-step trajectories but is far heavier
  than this router justifies. Applied: DPO-style stage implemented
  and measured (result below: not in the shipped recipe).
- Tool-use examples count only when the tool choice is verified
  useful (Toolformer lesson). Applied: labels from the real
  registry/playbooks and run outcomes, never invented tools.
- Continual learning: replay is the strongest simple baseline;
  combine with proximal anchor, WiSE-FT blending and gated
  rollback. Applied (all four).
- Exact unlearning is retraining without the record; buffer
  deletion + gated replay is approximate and labelled so.
- Held-out eval must be frozen before training-data design,
  decontaminated, and never used for checkpoint selection.
  Applied: v10 + pack v6 frozen first; EMA/preference selection
  uses internal splits only.
- Retrieved/tool/page text is data, not instructions; layered
  defences + approval gates remain necessary. Trained as
  protocol rows, enforced by rules/gates.

### Ready parameters / datasets / libraries considered

| Candidate | Licence | Decision |
|---|---|---|
| Toucan-1.5M MCP trajectories | Apache-2.0 | Rejected for now: external teacher-generated data contradicts own-intelligence requirement; English-only + contamination audit cost; our 37 tools are not its 2,000+. Revisit only as eval inspiration. |
| xLAM/APIGen 60k, APIGen-MT | CC-BY-4.0 (gated) | Rejected: gated download, attribution burden, generic APIs not our registry. |
| Glaive function-calling v2 113k, ToolACE, ToolMind | Apache-2.0 | Rejected: same reasons; synthetic teacher data, wrong tool space. |
| ToolBench 126k trajectories | research release, RapidAPI-derived | Rejected: licence/API-terms risk, wrong tool space. |
| BFCL, tau-bench | Apache-2.0 / MIT | Eval inspiration only (irrelevance/clarify categories mirrored in our own words). |
| Burn (pure-Rust training framework) | MIT OR Apache-2.0 | Rejected for now: zero-dependency hand-written backprop already trains in ~15 s; Burn adds a large dependency tree for no measured gain at 405k params. First candidate if architecture becomes a transformer. |
| Candle | MIT OR Apache-2.0 | Rejected: inference-first; would invite external weights. |
| tch (libtorch bindings) | MIT/Apache-2.0 + libtorch | Rejected: not pure Rust, multi-hundred-MB runtime. |
| Ready pretrained parameters (any) | various | Rejected: Ali's own-intelligence rule; no external weights embedded/downloaded. |

### Top-agent map (behaviour/training, public information only)

| Agent | Licence/access | Public behaviour lesson adopted | Not adopted |
|---|---|---|---|
| Muse (Meta personal agent) | Proprietary product | Layered prompt-injection defence (training + untrusted-input labels + classifiers + approval for data leaving), least-privilege connectors, approval cards scoped once/session/task, memory + forget, background work with reports, skills as playbooks. Mirrored in protocol/safety/clarify training rows and gated learning. | Its model/training data (proprietary, unknown). |
| OpenAI Skydive | Proprietary | Live screen perception, voice+text steering, human watching/takeover, low-stakes-first. Trained as computer-use protocol rows (observe-act-verify, stop on uncertainty). | Code/weights (none public). |
| OpenAI Operator / CUA / ChatGPT Agent | Proprietary, superseded | Cloud browser sandbox, takeover for login/payment, confirm before consequential actions. | Same. |
| Anthropic Claude computer/browser use | Proprietary API | Accessibility-tree actions over pixel guessing, screenshot verification, sandbox you host. | Same. |
| Skyvern | AGPL-3.0 | Vision-driven workflows resilient to markup change, workflow blocks, 2FA hooks. Behaviour ideas only - **no code copied** (AGPL vs this workspace's MIT OR Apache-2.0). | Code. |
| Browser Use | MIT | DOM/accessibility state + LLM loop, small understandable core. | Python dependency; we stay pure Rust. |
| Agent S | Apache-2.0 | Learning from experience between runs (trajectory memory). Mirrored in replay buffer + trajectory distillation. | Framework code. |
| Cua (trycua) | MIT root, parts FSL/AGPL | Sandboxed desktops so the agent cannot break the host. | Infrastructure code. |
| Stagehand / agent-browser | MIT / Apache-2.0 | AI steps inside deterministic automation; CLI-driven browser. | Dependencies. |

Training-behaviour common thread across top agents: verified
trajectories, human approval at consequential boundaries,
sandboxing, eval suites with frozen tasks, and continuous
learning from run records with redaction. That is exactly the
wide curriculum below.

## Architecture: exact parameter count

Scaled sensibly (data grew with it): embedding buckets
4096 -> 8192, dim 32 -> 48, hidden 64 -> 96; heads unchanged
(10 sections / 37 tools / 27 skills).

| Part | Shape | Params |
|---|---|---:|
| Embeddings | 8192 x 48 | 393,216 |
| Trunk W1 + b1 | 48 x 96 + 96 | 4,704 |
| Section head | 96 x 10 + 10 | 970 |
| Tool head | 96 x 37 + 37 | 3,589 |
| Skill head | 96 x 27 + 27 | 2,619 |
| **Total** | | **405,098** |

Before: 137,994. Weights file AGB1 **format v7**, 1,620,448
bytes (was v6 / 552,032). Old weights are rejected by
version/dimension checks, forcing native retrain on first use
after upgrade (shipped-sim train ~14 s, below). Forward/backward
are allocation-free stack arrays; training caches feature buckets
once per dataset; gradient norm is sparse (dense + touched
buckets). Zero dependencies in agent-brain, pure Rust.

## Wide curriculum (round 9)

Brain train set: 20,124 -> **37,740** rows (36,780 English-only
shipped; Persian rows feature-gated training data only).
New wide rows 17,616:

| Mode | Rows | Covers |
|---|---:|---|
| wide_specialist | 1,440 | 60 specialist templates, all 10 sections |
| wide_protocol | 960 | planner/actor/validator, approval, injection, registry validation, browser/computer/Skydive-style observe-act-verify |
| wide_recovery | 960 | tool failure, refusal, partial failure, rollback, resume |
| wide_trajectory | 960 | multi-step plans with verification |
| wide_lawful | 960 | lawful neighbours of refusal categories |
| wide_hard_negative | 960 | confusable-boundary negations |
| wide_args | 960 | tool argument shapes (counts, days, formats) |
| wide_clarify | 480 | ask-first ambiguity |
| wide_safety | 960 | generic refusal-category labels only |
| wide_framed | 6,480 | compositional wrappers (urgent/step-by-step/evidence) |
| wide_tool_route | 1,776 | every one of 37 tools named explicitly, 4 frames x 12 topics |
| wide_trajectory_distill | 720 | local trajectory distillation from section profiles/sub-intents; no external teacher |

24 training topics (12 shared + 12 new). Agent-training pack:
490 -> **690** rows (630 English-only), 200 wide rows in 10 wide
modes, 69/section, 29 modes.

New trainer pieces (all pure Rust, zero deps):

- `train_curriculum_wide`: difficulty stages, cumulative replay,
  warmup + cosine LR, EMA shadow kept only if it beats raw
  weights on an internal validation split (never held-out).
- DPO-style preference training (`train_preferences`,
  hard-mined pairs on 14 confusable boundaries,
  `train_preferences_gated` with rollback). Measured below.
- `calibration_ece`, `mine_hard_examples`.
- `redact_request` + `ReplayBuffer` (capacity-bounded, redacts
  on entry, forget by id/substring, age-decayed export,
  gated learning). Exact forgetting = retrain without record.
- `Brain::average` (workflow contract), WiSE-FT blending in
  gated continuous learning, gentler cosine fine-tune LR.

## Frozen held-out eval and before/after

Brain held-out **v10** (640 rows, 4 new topics) and pack eval
**v6** (70 tasks) were written and frozen **before** any wide
template, preference pair or architecture change. Disclosure:
generic verb+object-class safety rules for the new refusal
categories were added with round-9 data, so the v10 refusal
split is a regression gate for the rule layer; section/tool/
skill accuracy is the learned-model measurement. Six pre-existing
training templates were reworded for 7-token-shingle
decontamination against v10; v10 itself is unchanged.
Leakage tests (exact + normalised + shingle) cover v3-v10.

Brain v10, seed 42, 14 epochs, release, `-j2`:

| Recipe | Params | Train rows | v10 acc | Tool F1 | Skill F1 | CE | Train s |
|---|---:|---:|---:|---:|---:|---:|---:|
| Untrained | 137,994 | 0 | 0.1250 | 0.1045 | 0.1067 | 2.3026 | - |
| Before (behavior data, old arch) | 137,994 | 20,124 | 0.8656 | 0.7000 | 0.6740 | 0.5064 | 18.5 |
| Behavior data, new arch | 405,098 | 20,124 | 0.8797 | 0.7096 | 0.6989 | 0.4686 | 8.7 |
| **Wide data + wide trainer** | 405,098 | 37,740 | **0.9766** | **0.9019** | **0.9111** | 0.1346 | 15.5 |
| Wide + gated preference | 405,098 | 37,740 | 0.9672 | 0.8973 | 0.9128 | 0.1406 | +0.2 |
| Shipped-sim (en-only, seed 11, flat curriculum) | 405,098 | 36,780 | **0.9875** | 0.9131 | 0.9294 | 0.1104 | 14.1 |

Wide splits: core 0.8917 (weakest), protocol 0.9875
(before 0.5375), recovery 1.0000, trajectory 1.0000,
refusal routing 1.0000, lawful 1.0000, clarify 1.0000,
args 0.9875. Safety rules: refusal refused **80/80**
(before 47/80), false refusals **0/560**, clarify ask-first
40/40. Calibration ECE v10: behavior 0.0306, wide 0.0642
(wide is more confident; ECE worsened while accuracy rose -
reported, not hidden).

Regressions (wide vs behavior, same arch): v6 0.9933 vs 0.9867,
v7 0.9118 vs 0.9412, v8 0.9375 vs 0.9583, v9 0.5833 vs 0.5000.
Honest notes: v7/v8 tool F1 dropped (0.27/0.30 vs 0.46/0.52)
while section accuracy held - wide single-tool rows teach
sparser tool predictions; v9 remains weak in absolute terms
(distant vocabulary; the deterministic behavior spine is the
reliable layer there). Preference stage: ungated on easy pairs
damaged v10 (0.9766 -> 0.9406); hard-mined + gated still
slightly hurt (0.9672). **Preference training is therefore not
in the shipped recipe**; the gated API stays for future real
human preference data, not synthetic memorised pairs.

Pack eval v6 (fixture planner scope): route 0.9143 -> **0.9429**,
overall 0.9500 -> **0.9679**, tool validity 1.0. Other pack
evals after wide: v1 0.9750, v3 0.9714, v5 0.9857 route;
v4 0.8571 route is the weakest (pre-existing boundary cases).

## Training-workflow contract (GitHub machines)

Implemented exactly per `docs/training-workflow-wave19.md`:
`crates/agent-training/examples/training_shard.rs`
`plan|shard|merge|eval`, deterministic stratified
leave-one-fold-out assignment bit-compatible with
`scripts/training-shard.py` (pack manifest hashes verified
identical, seed 42: fold validation 117/111/108/105/121/128,
train 573/579/582/585/569/562, stage rows match), brain rows
keyed `section|mode|difficulty|request` (6,290 validation /
31,450 train per fold), JSON reports with the gate's exact
fields, exit codes 0/1/2, `Brain::average`, merge verifies
seed/epochs/folds/params and names any missing fold.
`agent-brain` is a dev-dependency of `agent-training` only;
shipped crate/binary untouched.

Local end-to-end run (2026-12-23, release, `-j2`, shared VM so
wall times are contention-inflated; user CPU total 110 s for
6 shards + merge + eval): shard v8 accuracy
0.9375/0.9167/0.9375/0.9583/0.9167/0.9792, pack slice route
0.8923-0.9688; merged (weight average) v6 0.9733, v7 0.7941,
v8 0.8750, v9 0.5833, v10 0.9438; pack v6 overall 0.9679.
**Gate: FAIL on 2 checks** - merged v7 0.7941 < 0.80 (one row
of 68) and merged-vs-best-shard v8 drop 0.104 > 0.03.
Weight averaging leave-one-fold-out candidates trained from
scratch measurably hurts (merged v10 0.9438 vs full-data
0.9766); even the documented merge-by-full-retrain fallback
(v8 0.9375) would fail the best-shard check against a lucky
47/48 shard on a 48-row set. Recommendation to the workflow
lane, with this evidence: keep thresholds for v6/v7/v8 floors,
replace best-shard comparison with mean-shard on a larger set
(v8+v10), and decide average-vs-retrain as the merge method.
Thresholds were not loosened by this lane. GitHub execution
itself is **unproven** until push is approved and the first
full workflow run goes green; runner timing/cache/artifact flow
remain estimates. Environment decision + Colab kit:
`docs/training/README.md`,
`docs/training/colab_brain_training.py`,
`docs/training/colab-brain-training.ipynb` (ready, not
connected - no measured need: full train ~15 s locally).

## Honest limits

- This is a router/planner (section/tool/skill heads), not a
  language model; it does not generate text or reason openly.
- Training data is curated synthetic templates; held-out success
  is synthetic-distribution proof, not real-user or live-agent
  proof. No real user trajectories exist yet.
- Safety/clarify/args extraction are deterministic rules.
- v9 distant-vocabulary routing and v7/v8 tool F1 are weak;
  core split (0.8917) is the wide recipe's weakest v10 split.
- Preference/DPO stage measured negative on synthetic pairs;
  kept gated, out of the shipped recipe.
- Continuous-learning forgetting is approximate (buffer deletion
  + gated replay + WiSE blend); exact unlearning needs retrain.
- No live browser/computer proof from this lane; protocol rows
  teach behaviour shape, hosts must still prove execution.
- GitHub/Colab runs unproven (no push / no connection).

## Coordinator integration notes

- Format v7 forces retrain on first brain use after upgrade
  (~14 s shipped-sim); weights 1,620,448 bytes; summary JSON
  reports params 405098 dynamically - check unified surfaces
  read it dynamically rather than hard-coding 137,994.
- Shipped recipe recommendation: wide data + existing
  `train_curriculum` (shipped-sim 0.9875) or `train_curriculum_wide`
  (0.9766, seed 42); either beats behavior data by ~10 points.
  Do not add the preference stage.
- Workflow lane: apply `.github/workflows/training.yml` +
  `scripts/training-shard.py` + this contract example together
  after PR2; first manual run dry-run, then full.
