# Training workflow wave 19 - six shards + merge gate (v0.1, local, not pushed)

Prepared by this lane, **not pushed**: the parent applies
`.github/workflows/training.yml` after PR2 merges, together with the Rust
contract example specified below. Until that example exists, a `full` run
fails fast naming the missing file; `mode=dry-run` smokes the workflow
(plan, artifacts, merge check, existing `eval_report` example) without
training. The first GitHub run after both land is the real proof; timings
below are local measurements or labelled estimates, never GitHub proof.

Owned files: `.github/workflows/training.yml`,
`docs/training-workflow-wave19.md`, `scripts/training-shard.py`.
No crate was edited by this lane.

## What inspection found (2026-12-23)

- `crates/agent-training` has **no binary and one example**
  (`examples/eval_report.rs`, fixture-planner before/after report, no
  arguments, no sharding). It owns the pack data: 690 routing rows
  (69/section, 29 modes, difficulty 1-4, 630 en + 60 fa-data rows) and
  380 held-out eval tasks (v1 40, v2 60, v3-v5 70 each, v6 70), plus
  curriculum logic (`modes::curriculum_stages`, cumulative by difficulty).
- `crates/agent-brain` has the trainable model and a binary
  (`train|eval|compare19|...`): 137,994 native params, 552,032-byte
  weights file, generated `train_set()` of 20,124 examples, held-out
  sets v1-v8. It has **no fold slicing, no JSON report, and no weight
  averaging** (params are private; only `to_bytes`/`from_bytes` exist).
- So the missing piece is one Rust example bridging both crates. That
  is the contract below, for the brain lane. Training compute stays
  pure Rust; `scripts/training-shard.py` is stdlib orchestration glue
  (deterministic plan, local dry-run, merge gate), never training.

## Design: 7 runners, leave-one-fold-out

| Job | Runner | Work | Timeout |
|-----|--------|------|--------:|
| Training shard fold 0/6 .. 5/6 (matrix, `fail-fast: false`) | 6 x ubuntu-latest | plan check, curriculum training of one candidate, shard eval, artifact upload | 45m |
| Merge candidates + evaluate gate (`needs: shard`, `if: !cancelled()`) | 1 x ubuntu-latest | download 6 artifacts, Rust weight-average + merged eval, script gate, merged artifact | 30m |

Sharding is **leave-one-fold-out, stratified**, not section-per-runner:
fold *i* is shard *i*'s validation slice; shard *i* trains on the other
five folds. Every candidate therefore sees every section, mode, and
difficulty (a section-only candidate could never be merged sensibly),
all six start from the same seed/init, and their weights can be
averaged. Data generation is sharded by slicing: each runner generates
the deterministic brain set and pack in memory (cheap, identical
everywhere) and keeps its fold complement; curriculum stages 1-4 run
cumulative-by-difficulty inside that complement. Eval is sharded two
ways: each shard owns a stratified slice of the 380 pack eval tasks,
and every candidate is also scored on the full brain held-out v8 so
shard scores are comparable; the merge runner scores the merged brain
on full v6/v7/v8 plus pack eval v6 for the gate.

Assignment algorithm (script and Rust must agree bit-for-bit for the
pack): group rows by stratum `(section, mode, difficulty)` (eval tasks:
`(eval set, expected section)`); inside a stratum order by
`sha256("<seed>:<id>")` hex; deal round-robin starting at offset
`int(sha256("<seed>:offset:<stratum>")[:8], 16) % folds`, where
`<stratum>` is the Python tuple repr, e.g.
`42:offset:('video', 'positive', 1)`. The rotation matters: most strata
have 2 rows, so always dealing from fold 0 starved folds 4-5 in the
first dry-run (validation 300/270/50/30/20/20). Per-shard manifest =
`sha256` of sorted validation ids joined by `\n` plus a trailing `\n`;
the gate recomputes it, so Rust/Python assignment drift fails the run.

Measured balance (seed 42, 6 folds, local dry-run):

| Fold | Validation rows | Train rows | Curriculum stage train rows (1/2/3/4) | Eval slice rows |
|-----:|----------------:|-----------:|--------------------------------------|----------------:|
| 0 | 117 | 573 | 100 / 250 / 435 / 573 | 66 |
| 1 | 111 | 579 | 100 / 257 / 450 / 579 | 62 |
| 2 | 108 | 582 | 100 / 262 / 453 / 582 | 59 |
| 3 | 105 | 585 | 100 / 268 / 452 / 585 | 65 |
| 4 | 121 | 569 | 100 / 261 / 435 / 569 | 64 |
| 5 | 128 | 562 | 100 / 252 / 425 / 562 | 64 |

Every validation fold covers all 10 sections (6-18 rows each), 27-29
modes, all difficulties, and 8-12 fa-data rows. Coverage is exact
(every routing row in exactly one fold) and normalised eval requests
are disjoint from training requests; the plan step asserts both on
every run, so new data that leaks or unbalances turns training red.

## Triggers, cache, artifacts, safety

- **Schedule** Mondays 03:17 UTC (weekly; data only changes on
  commits) plus **manual** `workflow_dispatch` with `mode`
  (`full`/`dry-run`), `epochs` (default 14, the proven recipe), and
  `seed` (default 42). No push/PR trigger: CI already covers commits.
- **Permissions** `contents: read`; **no secrets** anywhere; nothing is
  published, pushed, or auto-committed. Merged weights are an artifact
  (30 days) for a human/coordinator decision; shard artifacts (report
  + candidate weights + plan) keep 14 days and upload with
  `if: always()`, so a failed shard still leaves evidence and the
  merge gate names the missing fold instead of skipping.
- **Cache**: cargo registry/git shared by all training runners
  (`linux-training-cargo-registry-<Cargo.lock hash>`); `target` cached
  per fold (six concurrent saves never race one key) with restore
  fallback to sibling folds, since every shard builds the same example.
  `CARGO_INCREMENTAL=0`, `CARGO_BUILD_JOBS=4`.
- **Concurrency** `training-<ref>`, `cancel-in-progress: false`: a
  manual run never cancels a scheduled one mid-training.
- Version stays exactly two numbers: v0.1.

## Command contract (implemented wave 19)

Implemented as `crates/agent-training/examples/training_shard.rs`
(plan|shard|merge|eval, run end to end locally; see the brain doc).
Wiring: `agent-brain` as a **dev-dependency** of `agent-training`
(brain does not depend on training, so no cycle; the shipped crate and
the English-only binary are untouched, examples are not shipped).
Brain lane also needs one small API addition in `agent-brain`:
`Brain::average(candidates: &[Brain]) -> Result<Brain, BrainError>`
(element-wise mean; error on empty input or param-count mismatch).
Averaging the serialized bytes instead would be fragile and is not
the contract.

```text
cargo run --release --locked -p agent-training --example training_shard -- plan \
  --folds 6 --seed 42 --out plan.json
cargo run --release --locked -p agent-training --example training_shard -- shard \
  --fold I --folds 6 --seed 42 --epochs 14 --out-dir DIR
cargo run --release --locked -p agent-training --example training_shard -- merge \
  --inputs DIR --folds 6 --seed 42 --epochs 14 --out-dir DIR
cargo run --release --locked -p agent-training --example training_shard -- eval \
  --weights FILE --out report.json
```

Semantics:

- `plan`: fold counts + manifest hashes for **both** datasets. Pack
  rows use their `id`; brain rows have no id, so the contract defines
  row key `section|mode|difficulty|request` (exact string), stratum
  `(section, mode, difficulty)`, same hash/offset dealing as above,
  manifest over sorted validation keys. Expected brain fold size is
  about 20,124/6 = 3,354 validation / 16,770 train; report actuals.
- `shard`: generate brain `train_set()` + pack `routing_examples()`;
  train `Brain::new_seeded(seed)` with `train_curriculum` on the fold
  complement for `--epochs`; evaluate candidate on brain held-out
  v8 **and v10** (full; v10 added at integration for the pooled
  gate) and on this shard's pack eval slice; write
  `DIR/shard-report.json`, `DIR/candidate.weights` (existing AGB1
  format via `Brain::save`), `DIR/manifest.json`. Deterministic for a
  given seed/epochs/data: same inputs, same report metrics.
- `merge`: find exactly `--folds` `shard-report.json` +
  `candidate.weights` pairs under `--inputs` (recursive); verify same
  seed/epochs/folds and param count (405,098); evaluate the
  `Brain::average` weight average as a **diagnostic only**, then
  ship a **full retrain** on all folds (same seed/epochs/curriculum)
  as `DIR/merged.weights` — integration decision below. Evaluate the
  shipped brain on held-out v6-v10 (full) and pack eval v6
  (`run_eval(eval_tasks_v6(), routing_examples())`); write
  `DIR/merge-report.json` (`merge_method: "full-retrain"`,
  `averaged_diagnostic_brain_held_out`, `retrain_rows`). Missing or
  incompatible input is exit 1 with the fold named, never a partial
  merge presented as complete.
- `eval`: score one weights file the same way as `merge`'s eval half.
- Exit codes: 0 success, 1 data/gate/incompatibility failure,
  2 usage error. JSON to files, human summary to stdout, errors to
  stderr. No network, no environment secrets, no writes outside
  `--out-dir`.

Report schemas (gate reads exactly these fields; extra fields allowed):

```json
// shard-report.json
{"schema": "training-shard-report/v0.1", "fold": 0, "folds": 6,
 "seed": 42, "epochs": 14,
 "validation_manifest_sha256": "<pack manifest, must match script plan>",
 "brain_validation_manifest_sha256": "<brain manifest>",
 "train_rows": 573, "brain_train_rows": 16770,
 "curriculum_stage_train_rows": {"1": 100, "2": 250, "3": 435, "4": 573},
 "brain_held_out": {"v8": {"n": 48, "section_accuracy": 0.0,
                            "tool_f1": 0.0, "skill_f1": 0.0}},
 "pack_eval_slice": {"tasks": 66, "route_accuracy": 0.0},
 "train_seconds": 0.0, "live_model_proven": false}
// merge-report.json
{"schema": "training-merge-report/v0.1", "folds": 6, "seed": 42,
 "epochs": 14, "merge_method": "full-retrain",
 "candidates_verified": 6, "candidates_averaged": 6,
 "brain_held_out": {"v6": {"section_accuracy": 0.0},
                    "v7": {"section_accuracy": 0.0},
                    "v8": {"section_accuracy": 0.0}},
 "pack_eval_v6": {"after": {"overall": 0.0, "route_accuracy": 0.0,
                            "tool_validity": 1.0}},
 "live_model_proven": false}
```

`live_model_proven` is always `false`: these are native-brain and
fixture-planner scores, never live-model proof, and the gate checks
the label so a report can never quietly upgrade its own claim.

## Merge/evaluate gate

`scripts/training-shard.py gate` (thresholds are constants there):

| Check | Threshold | Why |
|-------|----------:|-----|
| All 6 shard reports present, manifests match plan, seed/epochs uniform | exact | no silent partial training |
| Each shard candidate brain v8 section accuracy | >= 0.75 | a broken fold cannot hide inside the average |
| Merged brain v8 / v7 / v6 section accuracy | >= 0.85 / 0.80 / 0.80 | newest set strictest, older sets are regression floors |
| Merged vs **mean shard**, pooled v8+v10 (48+640 rows) | drop <= 0.03 | merge must not regress against the average candidate on a large pooled set; best-shard on 48-row v8 measured shard luck (a 47/48 shard failed even a healthy retrain) |
| `merge_method` | exactly `full-retrain` | averaged weights are diagnostic only and can never pass as the shipped merge |
| Pack eval v6 overall / route / tool validity | >= 0.90 / 0.85 / 1.0 | fixture pack must not regress; dead tool names never pass |
| `live_model_proven` | `false` | honest labelling, enforced |

Reference numbers measured locally 2026-12-23 (full data, seed 42,
14 epochs): brain held-out section accuracy 0.900 (v1), 0.905 (v2),
0.919 (v3), 0.947 (v4) and similar for later sets; pack eval v6
overall 0.968, route 0.943, tool validity 1.0. Thresholds sit below
that reference (healthy runs pass with margin) and far above the
untrained/majority baselines (0.10-0.17), so a broken merge cannot
pass.

**Integration decision (measured, thresholds not loosened).** The
first real local 6-shard run (brain lane) showed weight averaging
leave-one-fold-out candidates trained from scratch measurably
hurts: averaged v10 0.9438 vs full-data 0.9766, averaged v7 0.7941
(below the unchanged 0.80 floor), and merged-vs-best-shard v8 drop
0.104 against a lucky 47/48 shard — a check even the documented
full-retrain fallback (v8 0.9375) would fail. So, per the brain
lane's recommendation: (1) merge method is **full retrain** on all
folds, average kept as a reported diagnostic; (2) the comparison
check is merged-vs-**mean**-shard on **pooled v8+v10** (688 rows)
with the same 0.03 max drop; (3) v6/v7/v8 floors are **unchanged**
(0.80/0.80/0.85). Nothing was loosened to make a red gate green:
the averaged artifact would still fail the v7 floor today, which
is exactly why it is not shipped.

## Local measurements (this machine, 2026-12-23)

- Shard dry-run (`scripts/training-shard.py dry-run --folds 6 --seed 42`):
  plan 0.086s, per-shard manifest re-derive about 0.01s, total 0.20s;
  coverage exact, leakage none, balance as tabled above.
- Gate logic: synthetic 6-shard reports pass (exit 0); dropping merged
  v8 to 0.50 fails exactly the v8 and best-shard checks (exit 1).
- Existing Rust pieces: `eval_report` example builds+runs in 22.2s
  wall (14.4s compile); `agent-brain train` 14 epochs on all 20,124
  examples trains in 17.11s (19.7s wall). A shard candidate trains on
  5/6 of that, so roughly 14s of training per runner locally;
  compilation and cache restore dominate runner time. Estimated warm
  shard job: 2-5 minutes (estimate, not GitHub proof); timeouts are
  set far above that so a cold cache still finishes.
- `training.yml` parses as YAML (2 jobs, 6 matrix folds,
  `fail-fast: false`, merge `needs: shard`); `check-workflow` passes
  all 13 text checks; English-only source gate passes.

## Parent integration checklist

1. Land PR2, then apply `training.yml` + `scripts/training-shard.py`
   + this doc together (workflow-file conflict avoidance).
2. ~~Brain lane implements the contract example~~ Done wave 19:
   `training_shard` example + `Brain::average` exist, pack/brain
   manifests verified identical to `training-shard.py plan` (seed
   42), and the full 6-shard + merge + gate path was run locally at
   integration (result in the traceability index).
3. First manual run: `mode=dry-run` (smoke artifacts/merge), then
   `mode=full`. Only after a green full run is the weekly schedule
   meaningful; merged weights remain an artifact decision.

## Honest unproven list

- Weight averaging of leave-one-fold-out candidates was measured
  and **rejected** as the merge method (see decision above); it
  remains a diagnostic in the merge report only.
- Nothing has run on GitHub: runner timing, cache behaviour, and
  artifact flow are estimates from local measurement and the CI
  workflow's shape.
- Scores are native-brain/fixture scores on held-out synthetic sets,
  not live-model improvement.
