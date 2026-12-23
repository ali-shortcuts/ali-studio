# Wave 11 skills live proof

Runs, in order:

1. `CARGO_BUILD_JOBS=2 cargo test` inside `crates/skills`
   (standalone crate; 11 integration tests executing all 7,081
   tested native skills and proving variant output distinctness).
2. Count assertions over `skills-count --json`: total =
   native + engine-driven, tested = native, descriptor-only =
   engine-driven (no adapters bound), native >= 3,000.
3. One representative filter graph from each filter-graph variant
   family through the real `ffmpeg` binary (lavfi testsrc/sine).
   If ffmpeg is absent this step prints SKIPPED, never passed.

```sh
./tests-live/wave11-skills/run.sh
```

See `docs/skills-wave11.md` for the architecture, exact counts,
and coordinator integration points.
