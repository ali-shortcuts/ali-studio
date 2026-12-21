# Ali Studio

Unified native video tool — one Rust core, one timeline, one smart
pipeline, one graphical frontend (egui), CLI + MCP on top.
Name chosen by the owner 2026-12-02; **provisional/changeable**,
defined in one place (`PRODUCT_NAME` / Cargo.toml).

**Start here:** [docs/INDEX-EN.md](docs/INDEX-EN.md) ·
[docs/INDEX-FA.md](docs/INDEX-FA.md) ·
[Quickstart](docs/QUICKSTART-EN.md) ·
[راهنمای فارسی](docs/USER-GUIDE-FA.md) ·
[Scripting](docs/SCRIPTING.md) · [CHANGELOG](CHANGELOG.md)

## Current state (0.1.0, 2026-12-17)

- 86 GUI tabs: Home dashboard + 85 inspector tabs in 7 categories
  (Edit/Color/Audio/Shapes/Social/Tools/Settings), tool search,
  favourites/recent, Ctrl+K command palette; fa/en, dark/light.
- 82 Rust-form shapes: **73 real-capable** (`execute_real` renders
  verified media), **9 plan-only** with named blockers
  (weights/consent/licence/generation/external app).
- **179 MCP tools** (stdio + localhost HTTP with token), 232 CLI
  commands, smart pipeline with deterministic recorded routing.
- Native Rust families: vector/SVG/Lottie, software 3D, particles/
  VFX, procedural music/SFX, photo, social packs, QC, archive,
  drawing, node graph, scripting, grade, restore, 360, tracker,
  object removal, green screen, HDR, retime, scale, podcast,
  tutorial, dataviz, map, lyrics, sports, whiteboard, meme, tour,
  event, news, education, gaming, cooking, fitness,
  virtual background (caller plate/blur/relight approx),
  product spin (360/unboxing/spec cards), event promo
  (countdown/tickets/schedule),
  subtitle editor, colour match/white balance, export farm,
  privacy, visualizer, intro/outro, stop-motion, timelapse
  deflicker/astro, document scan, music video, interview,
  travel vlog, animation studio, comic/manga, audiobook,
  live-stream studio (local record + RTMP plan, no keys),
  video repair, media library organize/catalog,
  presentation (slides/speaker PiP/pointer/chapters), kids
  story (word highlight/SFX), ad/product variants/crops,
  documentary (archival/ducked narration/drawn map/timeline/
  credits), music practice (slow loops/metronome/chords/
  autocorrelation tuner), language (shadowing/dual subtitles/
  vocab/pronunciation compare), shop-live (live shopping
  product/countdown/ticker/recipe overlays), sermon (caller
  quote cards/chapters/audio clean), security-cam (frame-diff
  motion events/timelapse/privacy pixelate), karaoke party
  (dual lyrics/caller scores/countdown), weather cards
  (caller forecast/news cards), family archive (classical
  photo restore/year chapters/slideshow).
- Windows zip + NSIS installer cross-built (unsigned, FFmpeg not
  bundled, **not run-tested on real Windows yet**).

## Honest limits

No transcription/TTS — no Whisper/Kokoro weights bundled or
downloaded (owner decision pending). Distribution licence
undecided. No AI video generation, no face detector (caller data
only); approximations are labelled, refusals name their blocker.
Full list: INDEX-EN "Honest limits".

## Layout

- `crates/ali-studio` — core library + CLI + MCP server.
- `crates/ali-studio-ui` — native egui frontend on the core.
- `docs/` — index, guides, scripting, status log, history.
- `work/` — per-round evidence (reports, demos, screenshots).

## Building from this repository

The Vazirmatn font binaries (`crates/ali-studio/assets/Vazirmatn-Regular.ttf`
and `crates/ali-studio-ui/assets/Vazirmatn-Regular.ttf`, SIL OFL 1.1 — see
`OFL.txt` beside each) are not included in this snapshot because it was
published through a text-only channel. The code embeds them with
`include_bytes!`, so fetch `Vazirmatn-Regular.ttf` from the Vazirmatn
project (https://github.com/rastikerdar/vazirmatn) and place a copy at both
paths above before building. FFmpeg/ffprobe must also be installed
separately and available on PATH; they are not bundled.

Licence: MIT OR Apache-2.0 (see `LICENSE-MIT` and `LICENSE-APACHE`).
