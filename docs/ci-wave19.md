# CI wave 19 - five machines (v0.1, local, not pushed)

Ali asked for CI on 3-5 GitHub machines so it finishes faster. This lane
prepared exactly **5 jobs total** in `.github/workflows/ci.yml` (one
matrix, five entries) and did **not** push: the parent applies it after
PR2 merges, to avoid a workflow-file conflict. The first GitHub run
after that is the real proof; the timings below are estimates from CI
history, not measurements of this workflow.

## The five shards

Balanced by wave-19 integration test counts (4,437 total, 0 failed,
14 ignored). `ali-studio` alone is 2,478 tests (56%) and by far the
largest crate, so it anchors its own shard on each OS; no package-level
split can beat that floor. The other shards divide the remaining 1,959
tests as evenly as package boundaries allow.

| # | Job | Runner | Packages | Wave-19 tests | Extra work | Timeout |
|---|-----|--------|----------|--------------:|------------|--------:|
| 1 | Linux core/orchestration/gateway | ubuntu-latest | unified-core 151, unified-orchestration 271, unified-gateway 468, agent-training 16, kernel-bridge 17 | 923 | once-only source guards | 60m |
| 2 | Linux website/news/scanner/telegram/media/skills/brain/unified | ubuntu-latest | unified-website 316, unified-news 165, unified-scanner 126, unified-media 126, unified-telegram 108, unified-skills 38, agent-brain 15, unified 74 | 968 | Linux release build + binary gate + smoke | 60m |
| 3 | Linux ali-studio/engines | ubuntu-latest | ali-studio 2,478, unified-engines 68 | 2,546 | - | 90m |
| 4 | Windows core/sections | windows-latest | unified-core 151, unified-gateway 468, unified-orchestration 271, unified-website 316, unified-news 165, unified-scanner 126, unified-media 126, unified-telegram 108, unified-skills 38, agent-training 16, agent-brain 15, kernel-bridge 17 | 1,817 | Windows release build + binary gate + smoke | 75m |
| 5 | Windows ali-studio/engines/unified | windows-latest | ali-studio 2,478, unified-engines 68, unified 74 | 2,620 | - | 90m |

Linux total: 923 + 968 + 2,546 = 4,437. Windows total:
1,817 + 2,620 = 4,437. Same suite, both operating systems.
(Counts are the wave-19 integration run, package-by-package at
`-j1`: 4,437 passed, 0 failed, 14 ignored; per-package counts in
`docs/traceability-index.md`. The shard-coverage guard was re-run
locally at integration: exactly 5 shards, every package exactly
once per OS, `kernel-bridge` once on linux-core and once on
windows-sections.)

## No test silently dropped

Every workspace package is tested **exactly once per OS** (15 Linux
slots + 15 Windows slots, 15 workspace packages including the
wave-19 `kernel-bridge` crate, assigned to the lightest shard on
each OS: linux-core and windows-sections). This is not just a
table claim: the `linux-core` shard runs a shard-coverage guard on
every CI run that reads the package names from `crates/*/Cargo.toml`
and the `packages:` lists from `ci.yml` itself, and fails the run if
any package is missing, unknown, or duplicated on either OS, or if the
shard count is not exactly five. Adding a crate without assigning it to
a shard therefore turns CI red instead of quietly skipping its tests.
The guard was run locally against the real tree (pass) and against a
copy with `unified-scanner` removed (fails, naming the package).

Within a shard, `cargo test -p ... --locked --no-fail-fast` runs every
test binary of every listed package even if one fails, and
`fail-fast: false` means one red shard never cancels the other four
machines, so a single run reports every failure.

## Guards once, package build without a sixth job

Source guards run **once**, on `linux-core` only: shard coverage,
version guard (exactly v0.1, two numbers), shell syntax check,
English-only source gate, and the deterministic SBOM smoke test. They
previously ran on Linux (and the source gate again on Windows); nothing
is lost by running them once.

The release package build (`cargo build --release -p unified`, media
crate `opt-level=0`, mirroring `packaging/rebuild-dist.sh`), the
English-only gate on the built binary, and the `--help`/`doctor` smoke
test run inside a **sections** shard per OS (`linux-sections`,
`windows-sections`), after that shard's tests pass. There is no
separate sixth package job, and the build deliberately does not sit on
the ali-studio shard, which is already the critical path. If the studio
shard is red the workflow is red overall, so a green build step can
never ship on a partial pass; this workflow publishes nothing anyway.

## Caching, concurrency, timeouts

- **Cargo registry + git** (`~/.cargo/registry`, `~/.cargo/git`): one
  cache per OS, key `<os>-cargo-registry-<Cargo.lock hash>`, restore
  key `<os>-cargo-registry-`. Shared by all shards on that OS.
- **Target directory**: one cache per shard, key
  `<os>-<shard>-target-<Cargo.lock hash>-<crate manifests hash>`,
  restore keys fall back to the same shard with an older lockfile, then
  any older cache of that shard. Per-shard because each shard compiles
  a different package set; a shared target cache would thrash.
- `CARGO_INCREMENTAL=0` keeps cached artifacts reusable across runs.
  `CARGO_BUILD_JOBS` is 4 on the light shards and stays 2 on the
  ali-studio shards (the media crate can OOM fully parallel on hosted
  runners; raise only with RAM evidence).
- **Concurrency**: `ci-<workflow>-<ref>` with `cancel-in-progress:
  true`, so pushing a new commit to the same branch/PR cancels the
  stale run instead of queueing behind it.
- **Timeouts**: 60m light Linux, 75m Windows sections, 90m studio
  shards - several times the warm history below, so a cold cache still
  finishes, but a hung job cannot burn a runner for two hours.
- Cache caveat: five target caches plus two registry caches count
  against the repository cache quota (10 GB on GitHub-hosted runners);
  least-recently-used entries are evicted automatically. If eviction
  makes runs cold in practice, the fallback is `Swatinem/rust-cache`
  per shard, which prunes stale artifacts before saving.

## Expected wall time (estimate, not proof)

CI history for the previous two-job layout (full workspace per OS):
Linux about **7-11 minutes**, Windows about **8-12 minutes**, so wall
time was the slower of the two, roughly 8-12 minutes warm.

With five machines, wall time is the slowest single shard, which will
be a studio shard. Honest bounds on the gain:

- Test *execution* parallelises well, but *compilation* dominates a
  Rust workspace and ali-studio is most of the code, so the studio
  shard cannot shrink below compiling and testing ali-studio itself.
- The light shards (818/874 Linux tests) should finish in roughly
  3-6 minutes warm including checkout, toolchain, and cache restore;
  Windows sections (1,622 tests + release build) roughly 6-10.
- Estimated warm wall time: **about 6-10 minutes**, set by
  `windows-studio`, versus 8-12 before - a real but bounded gain, plus
  faster failure isolation (a sections failure reports in minutes
  instead of after the full suite) and no duplicated guard work.
- Cold caches (first run, lockfile change, eviction) will be slower
  than the old layout's cold run in total runner-minutes, because five
  machines each restore and compile their slice; wall time should
  still be comparable or better. The timeouts above absorb this.

If the studio shards still dominate after real runs, the next lever is
splitting `ali-studio` itself across two machines by test target
(`--lib` vs `--bins` vs `--tests`), which needs the same exactly-once
coverage guard extended to test targets before it is safe. That would
be a sixth job, so it needs Ali's approval first.

## Local validation done

- `ci.yml` parsed with Python `yaml` (PyYAML 6.0.1): valid; exactly one
  job definition, five matrix entries, `fail-fast: false`, concurrency
  cancel-in-progress, per-shard timeouts as tabled.
- Shard-coverage guard extracted from the workflow and executed
  locally: pass on the real tree (15/15 per OS after wave-19
  integration added kernel-bridge exactly once per OS), and
  correctly fails when a package is removed.
- `actionlint` is not available in this environment, so no actionlint
  pass is claimed. `cargo` is also not on PATH here, so no local test
  run is claimed; the first GitHub run after the parent applies this
  (post-PR2) is the proof, especially the Windows shards and cache
  restore behaviour.

## What did not change

Triggers (push to `main`, pull requests, manual dispatch),
`permissions: contents: read`, the v0.1 two-number version rule, the
release build flags, and the no-publish/no-push side-effect rule are
all carried over from the previous `ci.yml`. `release.yml` is
untouched.
