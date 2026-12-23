# Vendored: ali-studio

This crate is an in-repo copy of the Ali Studio core so unified-rust builds from its own clone alone, with no external path dependency.

## Provenance

- Source repo: `https://github.com/ali-shortcuts/ali-studio` (Ali's own project)
- Source path at copy time: `crates/ali-studio` in the local review clone
  (`repo-unification-review/ali-studio`)
- Source HEAD at copy time: `4fd631775b5b653c8bc0c59edf6ec0251e3f3c54`
  (2026-12-21, "README: licence is MIT OR Apache-2.0; public version name v0.1")
- Copied: 2026-12-22 (Wave 7 lane C). Excluded: `target/`, `.git/`.
- **Working-tree state copied as-is, not just HEAD:** at copy time the source
  clone had an uncommitted modification to `src/mcp.rs`
  (+144/−7 lines) and an untracked `assets/Vazirmatn-Regular.ttf`.
  Both were copied verbatim, because that working tree is exactly what
  `unified-media` was building against before vendoring. If the source repo
  later commits/discards that change, re-sync deliberately — do not assume
  this copy equals upstream HEAD.
- The `ali-studio-ui` crate from the source repo was **not** copied;
  unified-media only consumes the core `ali-studio` crate.

## Licence

- Crate licence: **MIT OR Apache-2.0** (inherited from
  `[workspace.package] license` in the unified-rust root `Cargo.toml`,
  matching the source repo's workspace licence).
- `LICENSE-MIT` and `LICENSE-APACHE` copied from the source repo root
  into this directory.
- Bundled font `assets/Vazirmatn-Regular.ttf`: SIL Open Font License 1.1,
  licence text in `assets/OFL.txt` (copied with the crate).

## Changes made while vendoring (only these)

1. `LICENSE-MIT`, `LICENSE-APACHE` added (from source repo root).
2. Five test fixtures that `src/mcp.rs` tests embedded at compile time via
   `include_str!("../../../work/...")` — i.e. files outside the crate, in
   the source repo's `work/` tree — were copied into `tests/fixtures/`
   (`mcp-tools.json`, `rank-clips.json`, `remotion-no-eligibility.json`,
   `montage.json`, `chatcut.json`) and the five `include_str!` paths in
   `src/mcp.rs` were repointed to `../tests/fixtures/<name>.json`.
   Fixture contents are byte-identical to the source `work/` files.
3. `crates/media/Cargo.toml` now depends on `ali-studio = { path = "../ali-studio" }`,
   and `crates/ali-studio` is a member of the unified-rust workspace
   (so `version.workspace` / `edition.workspace` / `license.workspace`
   in this crate's `Cargo.toml` resolve against unified-rust).

No other source changes. In particular `crates/media/src` was not touched.

## Known gaps (honest)

- Runtime dev-time fallbacks still reference a `work/` tree relative to
  this crate's manifest dir (`../../work/install-audio-scene/...`,
  `../../work/drivers-scene-silence`, `../../work/install-ffmpeg-skill/repo`
  in `src/lib.rs`, and matching test-only paths in `src/scene_detect.rs` /
  `src/silence_trim.rs`). Those are not build dependencies: the affected
  tools resolve external helpers (PySceneDetect venv, Silero VAD model,
  ffmpeg-skill repo) from env vars first (`ALI_STUDIO_VAD_MODEL`,
  `ALI_STUDIO_FFMPEG_SKILL_DIR`, …) and only fall back to the dev `work/`
  paths. In a clone-only unified-rust tree those fallbacks point at a
  non-existent `work/` directory, so those specific tools fail honestly
  at runtime unless the env vars / external tools are provided — same as
  a fresh clone of the source repo without its `work/` installs.
  The Silero ONNX model was never vendored upstream either.
- This copy will drift from the upstream ali-studio repo unless re-synced
  manually. There is no submodule / subtree automation.
