# Ali Studio UI — native Rust frontend

egui/eframe GUI for Ali Studio. No HTML/JS. Depends on the core
`ali-studio` crate and uses its real `Project`/`Timeline` types —
no mirrored duplicates.

## Build

Core toolchain is rustc 1.85.1. eframe 0.32's fresh transitive
resolve pulls crates needing rustc up to 1.89, so this crate is
excluded from the workspace default members and carries an
MSRV-fallback resolver config (`.cargo/config.toml`) plus a
committed `Cargo.lock`. See `work/frontend-integration/REPORT.md`
for the measured toolchain evidence and exact commands.

```sh
# GUI
cargo run --manifest-path crates/ali-studio-ui/Cargo.toml
# headless self-check
cargo run --manifest-path crates/ali-studio-ui/Cargo.toml -- --check
# headless real pipeline (probe→scene→caption→loudness→export→verify)
cargo run --manifest-path crates/ali-studio-ui/Cargo.toml -- \
  --run-pipeline <source.mp4> <captions.srt|-> <out.mp4> [reels|shorts|tiktok]
```

## What the buttons do

Buttons act on the caller-entered **source path** (media bin panel)
and run on a worker thread (`src/worker.rs`), streaming stage
events back over mpsc into the inspector + log:

- Probe / Scene detect / Silence trim / Caption (SRT) / Loudness
  (-14 LUFS) / Export (preset) / Cut 1s — real `VideoEngine` calls.
- **Run pipeline** — the one smart pipeline with real stages
  (`execute_real`), review gate approved by the owner pressing it.
- Refusals (missing SRT, transcribe without weights, over-cap
  export, cancel-not-wired) surface in the log with their error
  kind — never hidden, never faked.

Preview is a labelled placeholder (no fake render); real preview
frames via FFmpeg extraction are a later step. Persian labels use
bundled Vazirmatn (`assets/`, SIL OFL 1.1); egui has no complex
text shaping, so Persian joining/bidi is imperfect — recorded,
not hidden.
