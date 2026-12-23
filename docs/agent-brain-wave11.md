# Agent brain (wave 11): the agent's own native learned parameters

Ali's correction (2026-12-22 09:57): **no external model is brought in.**
No external weights are downloaded, embedded, or packaged. Instead the
built-in agent gets its **own native brain**: learned parameters, trained
by gradient descent inside this project, in pure Rust. Website/API models
remain optional external brains reached through the gateway/website
sections; this brain is the local router/planner that decides section,
skills, tools, and plan shape before any such call.

## What it is -- and is not

- **Is:** a small neural network (embedding bag -> MLP -> three heads)
  trained on a curated in-project dataset. It routes a request to a
  section, selects skills and tools, returns the section plan, scores
  candidate plans, and can keep learning from labelled run outcomes.
- **Is not:** a general language model. It cannot chat, write prose, or
  reason beyond intent -> section/skill/tool/plan selection. Any claim
  beyond that would be fake, and is not made here.

## Architecture (`crates/agent-brain`, standalone, zero dependencies)

| Part | Detail |
|---|---|
| Input features | content unigrams (stopwords removed, weighted x3) + character trigrams, hashed (FNV-1a) into 4,096 embedding buckets |
| Embeddings | 4,096 x 32 = 131,072 parameters |
| Trunk | mean pooling -> 32->64 MLP, tanh |
| Heads | section softmax (10), tool multi-label sigmoid (26 real registry tools), skill multi-label sigmoid (27 skills) |
| **Total parameters** | **137,279** (all native, trained here) |
| Training | hand-written backpropagation, minibatch Adam (batch 32, lr 0.008), feature dropout 35%, label smoothing 0.05, weight decay, gradient clipping, deterministic seed/shuffle |
| Weights file | own binary format `AGB1`, 549,172 bytes, checksum + dimension + finite-value validation on load |
| Plan scoring | `0.6 * P(section) + 0.4 * mean P(proposed tool)`; unknown names score 0 (fail-closed) |
| Safety gate | `ask_first` for destructive/external actions is a rule, **not** learned -- labelled as such |

Section/skill/tool names and plan steps are aligned with
`crates/agent-training` and the real unified tool registry surface.
No external ML crates; the crate is not yet a workspace member
(coordinator integrates).

## Dataset

10 sections (video, code, news, scanner, telegram, gateway, media,
website, orchestration, core) x 3 sub-intents each. Per sub-intent:
6 training phrasing templates + **1 held-out template never trained on**,
x 12 section-neutral topics x 2 prefixes.

- Train: **4,320** examples (432 per section)
- Held-out: **720** examples (72 per section), unseen phrasing
- Plus a 30-item hand-written probe set of novel phrasings
  (`tests-live/wave11-agent-brain/probe.tsv`). Probe v1 was retired after
  extra training templates were written with similar wording, which
  contaminated it; v2 was written after the dataset was frozen.

Honest limit: the dataset is synthetic templates. Held-out/probe scores
measure generalisation to unseen *phrasing of known sub-intents*, not
accuracy on real user language. Real run logs (with labels) are the next
data source, via the continuous-learning path below.

## Measured results (this machine: 4 CPU, no GPU; release build)

Training: 12 epochs, 1,620 Adam steps, ~12 s wall under heavy parallel
load from other lanes (a few seconds unloaded). Loss 1.1101 -> 0.0490.

| Metric (held-out, n=720) | Untrained | Majority baseline | Trained |
|---|---|---|---|
| Section accuracy | 0.1194 | 0.1000 | **0.8056** |
| Tool micro-F1 | 0.1693 | -- | **0.5789** |
| Skill micro-F1 | 0.0981 | -- | **0.4930** |
| Mean section CE | 2.3025 | -- | **0.7745** |

- Probe set (novel phrasings): **27/30 = 0.90** section accuracy.
  Misses: video-QC -> media, code-perf -> media, media-caption ->
  orchestration (genuinely adjacent sections).
- Train-set accuracy is 1.0000: the model can memorise its templates,
  which is exactly why only held-out/probe numbers are quoted as skill.

Development honesty trail: first version scored 0.35 held-out (bigram
memorisation + saturation); stopwords + feature dropout + label smoothing
-> 0.53; character trigrams + wider embeddings -> 0.66; three extra
training phrasings per sub-intent -> 0.81. Each step was measured, not
assumed.

## Continuous learning from run outcomes

Three paths, measured on the same correction example
("Water the office plants and remind me about the invoice" -> core):

1. **Ungated single-example updates -- dangerous, shown honestly.**
   With Adam they destroyed routing (held-out 80.6% -> 10.0%: Adam moves
   every dense parameter a full step per example). With bounded SGD +
   proximal anchor regularisation they still damaged it (80.6% -> 65.3%
   after five repeated corrections). Kept only as a low-level primitive.
2. **Gated updates (`update_from_outcome_gated`) -- safe.** Apply to a
   copy, evaluate on a held-out gate set, keep only if accuracy does not
   regress beyond tolerance, else roll back. In the demo all five damaging
   updates were rejected; held-out stayed 0.8056.
3. **Replay learning (`learn_from_outcomes`) -- recommended.** Accumulated
   labelled outcomes (oversampled x20) mixed with replay of the original
   training set, 2 epochs at lr 0.002. Demo result: the new example is
   learned (core, confidence 0.947) **and** held-out accuracy improves
   slightly (0.8056 -> 0.8194).

Rules: a failed run must supply the correct section -- failure without a
label is refused (`MissingCorrectLabel`); the brain never invents its own
ground truth. Unknown section/tool/skill names are refused. Persistence
of any online-learned weights should stay behind the held-out gate.

## How to run

```bash
cd crates/agent-brain
cargo test -- --test-threads=2          # dataset, learning, weights, online
cargo run --release -- train /tmp/brain.weights 12
cargo run --release -- probe /tmp/brain.weights ../../tests-live/wave11-agent-brain/probe.tsv
cargo run --release -- predict /tmp/brain.weights "Scan the config folder for leaked credentials"
cargo run --release -- demo-online
# or the whole live check:
bash ../../tests-live/wave11-agent-brain/run.sh
```

## Limits and next steps (unproven / not claimed)

- English-only tokenisation: fa/ps routing is **not** claimed; it needs a
  tokenizer + labelled dataset wave of its own.
- Synthetic template data caps real-world accuracy; collect labelled real
  requests/outcomes and retrain with replay. Expect distribution shift.
- Tool/skill F1 (0.58 / 0.49) lags section accuracy because labels are
  per-sub-intent profiles; per-request tool variation needs richer labels.
- Not yet integrated into the unified binary (standalone crate by design
  this wave); coordinator wires `predict` into the agent loop, persists
  weights next to the binary, and feeds real outcomes into replay learning.
- No weights are packaged in v0.1 by this lane; the 549 KB weights file is
  generated by training in seconds on CPU, so shipping the trainer +
  dataset is sufficient and reproducible.
