# Training environments: local vs GitHub machines vs Colab (wave 19 wide)

Decision, measured 2026-12-23 on this machine (release build, `-j2`):

| Environment | Measured / estimated | Verdict |
|---|---|---|
| Local (this VM) | Full wide train 37,740 rows x 14 epochs: **14-17 s**. Shipped-sim (English-only 36,780, seed 11): **14.1 s**. One leave-one-fold-out shard (31,450 brain rows): about 12 s training (estimate from full-train timing). | **Default.** A 405,098-parameter router does not need external compute for a single train. |
| GitHub Actions (6 shard runners + 1 merge runner) | Not run: this lane is **no-push**, and GitHub machines cannot be used without pushing the workflow + code. Warm shard job estimated 2-5 min, dominated by compile/cache restore, not training (estimate, workflow lane doc). | **Use for sweeps and proof**, once Ali/coordinator approves push: seed/epoch/hyperparameter sweeps in parallel, leave-one-fold-out candidates, merge gate. Contract: `docs/training-workflow-wave19.md`; implementation: `crates/agent-training/examples/training_shard.rs` (`plan|shard|merge|eval`) + `Brain::average`. |
| Colab | Not connected (no measured need). Ready script + notebook in this folder. Colab CPU would train the same pure-Rust code; GPU is irrelevant at this size (embedding-bag MLP, no matmul-heavy layers). | **Optional.** Useful only if local machine is unavailable or for a much larger future model (transformer-scale experiments). |

## When external compute becomes worthwhile

- Hyperparameter / seed sweeps: dozens of 15-second trains are still
  cheap locally, but GitHub matrix runners parallelise them and
  produce comparable artifacts + gate evidence.
- Curriculum grows 10-100x (real trajectories from users), or the
  architecture becomes a small transformer: then Colab/GitHub GPU or
  many-core CPU runners earn their setup cost.
- Release proof: a green full workflow run is independent evidence
  the training contract works outside this VM.

## Artifact format (shared with the workflow lane)

- `candidate.weights` / `merged.weights`: AGB1 format v7,
  405,098 params, 1,620,448 bytes, checksum inside the file.
- `shard-report.json`: schema `training-shard-report/v0.1`
  (fold, folds, seed, epochs, pack + brain manifest SHA-256,
  train rows, curriculum stage rows, brain held-out v8 metrics,
  pack eval slice, train seconds, `live_model_proven: false`).
- `merge-report.json`: schema `training-merge-report/v0.1`
  (candidates averaged, brain held-out v6-v10, pack eval v6,
  `live_model_proven: false`).
- `plan.json`: schema `training-shard-plan/v0.1`; pack manifest
  hashes match `scripts/training-shard.py plan` bit-for-bit
  (verified locally, seed 42, 6 folds).
- Gate thresholds live in `scripts/training-shard.py` (workflow
  lane): shard v8 >= 0.75; merged v8/v7/v6 >= 0.85/0.80/0.80;
  merged-vs-best-shard drop <= 0.03; pack v6 overall/route/tool
  >= 0.90/0.85/1.0; `live_model_proven` must be false.

## Commands (pure Rust training everywhere)

```text
cargo run --release --locked -p agent-training --example training_shard -- plan --folds 6 --seed 42 --out plan.json
cargo run --release --locked -p agent-training --example training_shard -- shard --fold I --folds 6 --seed 42 --epochs 14 --out-dir DIR
cargo run --release --locked -p agent-training --example training_shard -- merge --inputs DIR --folds 6 --seed 42 --epochs 14 --out-dir DIR
cargo run --release --locked -p agent-training --example training_shard -- eval --weights FILE --out report.json
cargo run --release -p agent-brain -- compare19wide 14
```

No external model is embedded or downloaded in any environment;
no external dataset is copied. Python appears only as
orchestration glue (workflow script, Colab launcher), never as
the training compute.
