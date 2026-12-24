# Inventory - Ali Studio (original) mapped into unified Ali Studio (wave 18b)

Date: 2026-12-23. Scope: documentation only, no code changed by this lane.
Every CLI command, MCP tool, tool/feature family, GUI tab, module, document,
asset and env surface of the ORIGINAL Ali Studio, mapped to where it lives
now in the unified tool, ending with the deletion checklist for the original.

Sources read from source, not memory:

- Original clone: `~/workspace/projects/repo-unification-review/ali-studio`
  (HEAD `4fd6317`, v0.1, 2026-12-17 status: 179 MCP tools, 86 GUI tabs,
  232 CLI commands claimed, 82 shapes = 73 real + 9 plan-only).
- Unified: `~/workspace/projects/unified-rust` - vendored core
  `crates/ali-studio` (see its `VENDORED.md`), `crates/media`,
  `crates/engines`, `crates/unified`, `docs/traceability-media.md`
  (wave 17 matrix + wave 18 live-proof section, reused and re-verified here).

Status words used in every table:

- **exact** - the original code itself is inside unified and reachable.
- **equivalent** - a labelled better/compatible replacement (Ali's rule:
  exact OR better equivalent counts, never passed off as the exact thing).
- **source-only** - code preserved in the vendored crate and buildable
  (`cargo build -p ali-studio`), but NOT reachable from the shipped
  `unified` binary/package. Not yet a user-facing capability.
- **gap** - not in unified in any proven form; owner named.

## Verdict first

The original CORE is fully inside unified: all 179 MCP tools, all CLI arms,
all 100 library modules and all 85 rust-form modules are vendored verbatim
or improved, and the 179 tools are reachable in the shipped binary via
`unified media-call`, `unified studio call` and unified MCP
(`ali-studio/<tool>`). Wave 18 proved a real-output path for 177/179 tools
live (2 transcribe tools still need a user-installed whisper engine+model).

The original as a whole is **NOT yet deletable**. Four blockers:

1. **The GUI crate was never vendored.** `ali-studio-ui` (egui, 86 tabs,
   fa/en i18n, 17,813 LOC) exists only in the original. Unified has web
   chat/console/studio pages - an equivalent surface, not proven 86-tab
   parity, and no fa UI (product is English-only by Ali's later rule, so
   this needs an explicit owner decision, not silence).
2. **CLI-only commands are source-only.** The shipped package contains
   only the `unified` binary (verified in the Linux tarball); the
   67 CLI arms with no same-name MCP tool (doctor/mcp/ui/
   settings/cache/review-*/preset-*/project-*/openvideogen/...) are not
   shipped-reachable except where an MCP action or studio command covers
   them (table 3). The wave-18 real-output route (`dispatch_wave18`) is
   likewise not wired into `dispatch_media_tool`/CLI/MCP yet - only its
   summary shows in `media_doctor()`.
3. **History/docs/evidence live only in the original** (STATUS log,
   guides, changelog, `work/` demos) and the vendored copy can drift
   (no resync automation; it was copied from a dirty working tree).
4. **`ali-shortcuts/ali-studio` is now unified's own publication repo.**
   Deleting that GitHub repo would delete unified's home, CI and
   releases. What can eventually be deleted is the original standalone
   product/history inside it, after archiving - never the repo itself
   while unified publishes there.

## 1. Counts reconciled

| Surface | Original claim | Extracted from source | In unified |
|---|---|---|---|
| MCP tools | 179 | 179 `TOOL_NAMES` in `mcp.rs` | 179, identical names and order; wire name `ali-studio/<tool>` |
| CLI commands | 232 | 237 distinct match-arm names in core `main.rs` (incl. 6 help/version aliases = 231 commands, vs 232 claimed) | same 237 arms in vendored `main.rs` (source-only binary); shipped reachability in table 3 |
| GUI tabs | 86 | 86 `TABS` in UI `nav.rs`, 7 categories | 0 egui tabs; web studio/console equivalent (gap) |
| Rust-form shapes | 82 (73 real + 9 plan) | 82 `SHAPE_CATALOG` entries | vendored exact; wave-18 equivalents for plan-only routes |
| Core library modules | - | 100 `pub mod` in `lib.rs` + 85 rust-form modules | all vendored, same lists |
| Core size | - | 462 files, 216,332 Rust LOC, 2,438 `#[test]` | vendored 470 files, 217,997 LOC, 2,439 tests |
| UI size | - | 12 files, 17,813 Rust LOC, 8 tests | not vendored (gap) |
| Whole original repo | - | 496 files, 234,145 Rust LOC | core vendored; UI/docs/work not |

The 232-vs-extracted CLI gap is a counting-method gap (aliases/subcommand
actions counted differently), already owned in traceability-media.md;
this inventory lists all 237 extracted arm names so nothing hides
behind the count.

## 2. Repository / crate / file mapping

| Original | Unified location | Status |
|---|---|---|
| `crates/ali-studio` (core lib + CLI + MCP) | `crates/ali-studio` (vendored, workspace member; `crates/media` depends on it) | exact, improved in places |
| `crates/ali-studio-ui` (egui GUI) | - (web chat `/chat/`, console, studio pages in `crates/unified` + `crates/media`) | equivalent surface, 86-tab parity gap |
| `Cargo.toml` workspace (core+UI, default core) | unified workspace (14 crates incl. ali-studio) | equivalent |
| `Cargo.lock` | unified `Cargo.lock` | equivalent (re-resolved) |
| `README.md`, `CHANGELOG.md` | unified `README.md`, `CHANGELOG.md` (rewritten for unified) | equivalent; original history not carried |
| `LICENSE-MIT`, `LICENSE-APACHE` | repo root + copied into `crates/ali-studio/` | exact |
| `docs/` (11 files, table 7) | `docs/` wave/traceability/user-guide files | partial; original docs not migrated (gap) |
| `work/` (5 demo/fixture JSON) | `crates/ali-studio/tests/fixtures/` (byte-identical copies) | exact for fixtures; evidence history gap |
| `crates/ali-studio/assets/Vazirmatn-Regular.ttf` + `OFL.txt` | `assets/LiberationSans-Regular.ttf` + `OFL.txt` | equivalent (English-only rule); fa font dropped - owner decision |
| `crates/ali-studio-ui/assets/` (same font) | - | gap with UI crate |
| `examples/` (demo_rust_form, demo_tools, timeline_ux_demo) | vendored `examples/` unchanged | exact (source-only) |
| `tests/` (core) | vendored `tests/`; 369 of 461 common core files byte-identical, 92 differ (mostly test-header/English-only and wave improvements; none deleted) | exact/improved |
| `.gitignore` | unified `.gitignore` | equivalent |

Only-in-original core file: `assets/Vazirmatn-Regular.ttf`.
Only-in-vendored: `VENDORED.md`, licences, Liberation font, 5 test fixtures.
Known vendoring debt (from `VENDORED.md`): copied 2026-12-22 from a dirty
tree (uncommitted `mcp.rs` +144/-7, untracked font); runtime fallbacks to a
dev `work/` tree (PySceneDetect venv, Silero VAD model, ffmpeg-skill repo)
still exist - those tools need env vars/external installs, same as a fresh
original clone; no submodule/subtree resync automation.

## 3. CLI commands - every arm mapped

Original binary: `ali-studio <cmd>` (core) and `ali-studio-ui`
(`--check`, `--run-pipeline <src> <srt|-> <out> [preset]`, GUI default;
both headless modes are UI-crate-only = gap, pipeline itself is MCP
`ali-studio/pipeline`).

Shipped unified reachability: `unified media-tools`,
`unified media-call <tool> [json]`, `unified studio tools|search|describe|
doctor|call`, `unified mcp`, `unified engines`, web `/chat/` + console +
`/api/v1/studio/*`. The vendored `ali-studio` binary target still builds
from source but is not in the Linux/Windows packages (only `unified` is).

### 3a. CLI arms that are also MCP tools (170 of 237) - exact and shipped-reachable

Each name below: original `ali-studio <name>` = vendored arm (exact) =
shipped `unified media-call <name> '<json>'` / `unified studio call <name>`
/ MCP `ali-studio/<name>`. Per-tool family/impl/live tier: table 4.

- `settings`, `cache`, `capture`, `vfx`, `audio-synth`, `photo`
- `social`, `qc`, `archive`, `draw-anim`, `node-graph`, `script`
- `grade`, `restore`, `video360`, `tracker`, `object-remove`, `green-screen`
- `hdr`, `retime`, `scale`, `podcast`, `tutorial`, `dataviz`
- `map-route`, `lyric-video`, `sports`, `whiteboard`, `meme`, `tour`
- `event`, `news`, `education`, `gaming`, `cooking`, `fitness`
- `subtitle-edit`, `color-match`, `export-farm`, `privacy`, `visualizer`, `intro-outro`
- `stopmotion`, `timelapse`, `docscan`, `music-video`, `interview`, `travel-vlog`
- `anim-studio`, `comic`, `audiobook`, `live-stream`, `repair`, `library`
- `presentation`, `kids-story`, `ad-product`, `documentary`, `music-practice`, `language`
- `shop-live`, `sermon`, `security-cam`, `karaoke-party`, `weather-cards`, `family-archive`
- `code-tutorial`, `finance`, `health`, `virtual-bg`, `product-spin`, `event-promo`
- `probe`, `cut`, `verify`, `concat`, `export-otio`, `scene-detect`
- `silence-trim`, `caption`, `overlay`, `loudness`, `export`, `shorts`
- `transcript-edit`, `talking-head`, `take-one`, `herk-edit`, `motion-skills`, `promo-film`
- `resolve-adapter`, `uncut-edit`, `declarative-edit`, `motion-plan`, `yap-studio`, `transcribe-cpp`
- `vawe-render`, `frame-motion`, `remotion-render`, `thumbnail`, `explainer-canvas`, `vedit-edit`
- `ripclips`, `explainroo`, `makemyclip`, `rank-clips`, `html-anim`, `transcribe-fast`
- `montage`, `openmotion`, `chatcut`, `motlab`, `hypit-clone`, `baocut`
- `kinetograph`, `storyline`, `pireel`, `gsap-timeline`, `opentake`, `lossless-cut`
- `oxframe`, `concat-project`, `picasso-suite`, `autosubs`, `lottie-author`, `stickman`
- `musetalk`, `eyes-index`, `whisperx`, `hyperframes`, `shotcut`, `kdenlive`
- `olive`, `natron`, `blender-vse`, `obs`, `openshot`, `flowblade`
- `pitivi`, `motion`, `lottie-render`, `threejs`, `manim`, `animejs`
- `rive`, `kokoro-tts`, `diffusion-editor`, `opencut`, `vsdc`, `davinci-resolve`
- `avid`, `grease-pencil`, `krita-animation`, `opentoonz`, `synfig`, `pencil2d`
- `tupitube`, `wick`, `enve`, `glaxnimate`, `tahoma2d`, `aseprite`
- `piskel`, `libresprite`, `decorate`, `templates`, `encoders`, `pipeline`
- `render`, `plugins`

### 3b. MCP tools with no same-name CLI arm (9) - covered by subcommands/aliases

`batch`, `media`, `color-audio`, `presets`, `review`, `interchange`, `smart-local`, `vector-motion`, `scene-3d`.
(`batch`/`media`/`presets`/`review`/`interchange` via their `*-`
action arms in 3c; `color-audio`, `smart-local`, `vector-motion`,
`scene-3d` are MCP/GUI-first in the original too - `contact-sheet`/
`duplicates`/`highlight` etc. cover smart-local, `svg-render`/
`text-anim` cover vector-motion, `render-3d`/`text-3d`/`cube-3d`
cover scene-3d on CLI. All 179 remain shipped-reachable as MCP tools.)

### 3c. CLI-only arms (67) - source-preserved, shipped mapping per arm

| Original CLI arm | Shipped unified mapping | Status |
|---|---|---|
| `help` | unified help / studio help (equivalent) | equivalent (arm exact in vendored source) |
| `--help` | unified help (equivalent) | equivalent (arm exact in vendored source) |
| `-h` | unified help (equivalent) | equivalent (arm exact in vendored source) |
| `mcp` | unified mcp (192 tools: 13 core + 179 ali-studio/*; equivalent, broader) | equivalent (arm exact in vendored source) |
| `ui` | web chat + console + studio pages (equivalent surface; 86-tab egui GUI NOT ported - GAP) | gap (arm exact in vendored source) |
| `doctor` | unified studio doctor + media_doctor() (equivalent, broader) | equivalent (arm exact in vendored source) |
| `version` | unified version output (equivalent) | equivalent (arm exact in vendored source) |
| `--version` | unified version output (equivalent) | equivalent (arm exact in vendored source) |
| `-V` | unified version output (equivalent) | equivalent (arm exact in vendored source) |
| `settings-path` | MCP ali-studio/settings (action) | equivalent (arm exact in vendored source) |
| `settings-set` | MCP ali-studio/settings (action) | equivalent (arm exact in vendored source) |
| `cache-clear` | MCP ali-studio/cache (action) | equivalent (arm exact in vendored source) |
| `cache-path` | MCP ali-studio/cache (action) | equivalent (arm exact in vendored source) |
| `capture-devices` | MCP ali-studio/capture (action) | equivalent (arm exact in vendored source) |
| `svg-render` | MCP ali-studio/vector-motion (action) | equivalent (arm exact in vendored source) |
| `lottie-render-native` | MCP ali-studio/lottie-render (action) | equivalent (arm exact in vendored source) |
| `text-anim` | MCP ali-studio/vector-motion (action) | equivalent (arm exact in vendored source) |
| `render-3d` | MCP ali-studio/scene-3d (action) | equivalent (arm exact in vendored source) |
| `text-3d` | MCP ali-studio/scene-3d (action) | equivalent (arm exact in vendored source) |
| `cube-3d` | MCP ali-studio/scene-3d (action) | equivalent (arm exact in vendored source) |
| `contact-sheet` | MCP ali-studio/smart-local (action) | equivalent (arm exact in vendored source) |
| `duplicates` | MCP ali-studio/smart-local (action) | equivalent (arm exact in vendored source) |
| `auto-chapters` | MCP ali-studio/smart-local (action) | equivalent (arm exact in vendored source) |
| `highlight` | MCP ali-studio/smart-local (action) | equivalent (arm exact in vendored source) |
| `filler-remove` | MCP ali-studio/smart-local (action) | equivalent (arm exact in vendored source) |
| `interchange-export` | MCP ali-studio/interchange (action) | equivalent (arm exact in vendored source) |
| `interchange-import` | MCP ali-studio/interchange (action) | equivalent (arm exact in vendored source) |
| `subtitle-convert` | MCP ali-studio/interchange / subtitle-edit (action) | equivalent (arm exact in vendored source) |
| `inspect` | MCP ali-studio/probe (exact tool, alias) | equivalent (arm exact in vendored source) |
| `import-otio` | MCP ali-studio/interchange (action); export-otio is its own MCP tool | equivalent (arm exact in vendored source) |
| `project-save` | MCP ali-studio/render + archive project file (partial) | partial (arm exact in vendored source) |
| `project-load` | MCP ali-studio/render + archive project file (partial) | partial (arm exact in vendored source) |
| `project-info` | MCP ali-studio/probe + archive (partial) | partial (arm exact in vendored source) |
| `openvideogen` | no MCP tool by design in original either; source-only in unified (GAP for shipped CLI) | gap (arm exact in vendored source) |
| `media-import` | MCP ali-studio/media (action) | equivalent (arm exact in vendored source) |
| `waveform` | MCP ali-studio/media (action) | equivalent (arm exact in vendored source) |
| `proxy` | MCP ali-studio/media (action) | equivalent (arm exact in vendored source) |
| `chapters-youtube` | MCP ali-studio/podcast (action) | equivalent (arm exact in vendored source) |
| `chapters-embed` | MCP ali-studio/podcast (action) | equivalent (arm exact in vendored source) |
| `relink` | MCP ali-studio/media/library (action) | equivalent (arm exact in vendored source) |
| `lut-apply` | MCP ali-studio/grade (action) | equivalent (arm exact in vendored source) |
| `scopes` | MCP ali-studio/qc/grade (action) | equivalent (arm exact in vendored source) |
| `duck` | MCP ali-studio/color-audio (action) | equivalent (arm exact in vendored source) |
| `voice-clean` | MCP ali-studio/restore (action) | equivalent (arm exact in vendored source) |
| `multicam-sync` | MCP ali-studio/interview (partial) | partial (arm exact in vendored source) |
| `multicam-render` | MCP ali-studio/interview (partial) | partial (arm exact in vendored source) |
| `beats` | MCP ali-studio/audio-synth (action) | equivalent (arm exact in vendored source) |
| `batch-add` | MCP ali-studio/batch (action) | equivalent (arm exact in vendored source) |
| `batch-run` | MCP ali-studio/batch (action) | equivalent (arm exact in vendored source) |
| `batch-status` | MCP ali-studio/batch (action) | equivalent (arm exact in vendored source) |
| `template-new` | MCP ali-studio/templates (action) | equivalent (arm exact in vendored source) |
| `template-save` | MCP ali-studio/templates (action) | equivalent (arm exact in vendored source) |
| `preset-save` | MCP ali-studio/presets (action) | equivalent (arm exact in vendored source) |
| `preset-list` | MCP ali-studio/presets (action) | equivalent (arm exact in vendored source) |
| `preset-show` | MCP ali-studio/presets (action) | equivalent (arm exact in vendored source) |
| `preset-delete` | MCP ali-studio/presets (action) | equivalent (arm exact in vendored source) |
| `preset-apply` | MCP ali-studio/presets (action) | equivalent (arm exact in vendored source) |
| `mcp-http` | unified gateway/MCP HTTP surface; original localhost token HTTP MCP not shipped as-is (partial) | partial (arm exact in vendored source) |
| `plugin-example` | MCP ali-studio/plugins (action) | equivalent (arm exact in vendored source) |
| `plugin-run` | MCP ali-studio/plugins (action) | equivalent (arm exact in vendored source) |
| `review-list` | MCP ali-studio/review (action) | equivalent (arm exact in vendored source) |
| `review-add` | MCP ali-studio/review (action) | equivalent (arm exact in vendored source) |
| `review-resolve` | MCP ali-studio/review (action) | equivalent (arm exact in vendored source) |
| `review-reopen` | MCP ali-studio/review (action) | equivalent (arm exact in vendored source) |
| `review-delete` | MCP ali-studio/review (action) | equivalent (arm exact in vendored source) |
| `review-reply` | MCP ali-studio/review (action) | equivalent (arm exact in vendored source) |
| `review-export` | MCP ali-studio/review (action) | equivalent (arm exact in vendored source) |

## 4. MCP tools - all 179 mapped

Original transports: stdio JSON-RPC (`ali-studio mcp`) and localhost HTTP
with token (`mcp-http`, `mcp_http.rs`); methods initialize, ping,
tools/list, tools/call, resources/list, notifications/initialized.
Unified: `unified mcp` serves 192 tools (13 core + the same 179 as
`ali-studio/<tool>`, lazy search/describe/call meta-tools, structured
output); the vendored stdio server code is exact in source. The original
token-HTTP MCP transport is not shipped as-is (gateway HTTP is the
equivalent surface) - partial, owner: unified lane if exact transport is
ever required.

Live tiers are dated evidence from traceability-media.md: wave 4/7
97 L3 real / 27 L2 plan / 55 L1 refusal, then wave 18 (2026-12-23)
real-output route for 80 below-L3 tools (48 exact-spec, 16 exact-plan-
upgrade, 8 adapter-fix-exact, 8 labelled native-equivalent), giving
177/179 with a proven real-output path; `transcribe-cpp` and
`transcribe-fast` remain external-engine (user whisper + model, fa word
timing unproven). Caveat: `dispatch_wave18` is not yet wired into the
shipped dispatch path, so wave-18 proof is library/evidence-level until
that wiring lands. Equivalents are labelled, never exact.

| # | MCP tool (wire: ali-studio/<tool>) | Family | Impl (crates/ali-studio/src/) | Same-name CLI | Execution | Live tier (dated) | Gap owner |
|---|---|---|---|---|---|---|---|
| 1 | `probe` | core-engine | `lib.rs (VideoEngine::probe)` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 2 | `cut` | core-engine | `rust_form/explainroo/cut.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 3 | `concat` | core-engine | `rust_form/concat.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 4 | `caption` | speech-captions | `tools/caption.rs` | yes | native intercept (media) + ffmpeg | L3-real-pass (wave7 native intercept; wave4 missing_tool superseded) | - |
| 5 | `overlay` | core-engine | `tools/overlay.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 6 | `loudness` | core-engine | `tools/loudness.rs` | yes | native intercept (media) + ffmpeg | L3-real-pass (wave7 native intercept; wave4 missing_tool superseded) | - |
| 7 | `export` | core-engine | `tools/export.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 8 | `scene-detect` | core-engine | `scene_detect.rs` | yes | native intercept (media) + ffmpeg | L3-real-pass (wave7 native intercept; wave4 missing_tool superseded) | - |
| 9 | `silence-trim` | core-engine | `silence_trim.rs` | yes | native intercept (media) + ffmpeg | L3-real-pass (wave7 native intercept; wave4 missing_tool superseded) | - |
| 10 | `verify` | core-engine | `rust_form/html_animation/verify.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 11 | `shorts` | content-generator | `rust_form/shorts.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 12 | `transcript-edit` | editing-pipeline | `rust_form/transcript_edit.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 13 | `talking-head` | editing-pipeline | `rust_form/talking_head.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 14 | `take-one` | editing-pipeline | `rust_form/take_one.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 15 | `herk-edit` | editing-pipeline | `rust_form/herk_edit.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 16 | `motion-skills` | animation-motion | `rust_form/motion_skills.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 17 | `promo-film` | content-generator | `rust_form/promo_film.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 18 | `resolve-adapter` | editor-interop | `rust_form/resolve_adapter.rs` | yes | native plan/document; editor not invoked | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 19 | `uncut-edit` | editing-pipeline | `rust_form/uncut.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 20 | `declarative-edit` | editing-pipeline | `rust_form/declarative_edit.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 21 | `motion-plan` | animation-motion | `rust_form/motion_design/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 22 | `yap-studio` | editing-pipeline | `rust_form/yap/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 23 | `transcribe-cpp` | speech-captions | `rust_form/whisper_cpp/` | yes | external whisper engine | L1-dispatch, missing external tool (wave4) | user machine (install engine+model) |
| 24 | `vawe-render` | animation-motion | `rust_form/vawe.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 25 | `frame-motion` | animation-motion | `rust_form/frame_motion.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 26 | `remotion-render` | animation-motion | `rust_form/remotion.rs` | yes | LICENCE-GATED plan only | L1-dispatch, input-spec refusal (wave4) | owner licence decision |
| 27 | `thumbnail` | content-generator | `rust_form/thumbforge.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 28 | `explainer-canvas` | animation-motion | `rust_form/motion_canvas/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 29 | `vedit-edit` | editing-pipeline | `rust_form/vedit/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 30 | `ripclips` | editing-pipeline | `rust_form/ripclips.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 31 | `explainroo` | editing-pipeline | `rust_form/explainroo/cut.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 32 | `makemyclip` | editing-pipeline | `rust_form/makemyclip.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 33 | `rank-clips` | editing-pipeline | `rust_form/autoclip.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 34 | `html-anim` | animation-motion | `rust_form/html_animation/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 35 | `transcribe-fast` | speech-captions | `rust_form/faster_whisper.rs` | yes | external whisper engine | L1-dispatch, missing external tool (wave4) | user machine (install engine+model) |
| 36 | `montage` | content-generator | `rust_form/openmontage/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 37 | `openmotion` | animation-motion | `rust_form/openmotion/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 38 | `chatcut` | editing-pipeline | `rust_form/openchatcut/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 39 | `motlab` | animation-motion | `rust_form/motlab/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 40 | `hypit-clone` | editing-pipeline | `rust_form/hypit.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 41 | `baocut` | editing-pipeline | `rust_form/baocut.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 42 | `kinetograph` | animation-motion | `rust_form/kinetograph.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 43 | `storyline` | editing-pipeline | `rust_form/firered/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 44 | `pireel` | editing-pipeline | `rust_form/pireel.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 45 | `gsap-timeline` | animation-motion | `rust_form/gsap/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 46 | `opentake` | editor-interop | `rust_form/opentake/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 47 | `lossless-cut` | core-engine | `rust_form/lossless_cut.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 48 | `oxframe` | editing-pipeline | `rust_form/oxframe/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 49 | `concat-project` | core-engine | `rust_form/concat.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 50 | `picasso-suite` | editing-pipeline | `rust_form/picasso/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 51 | `autosubs` | speech-captions | `rust_form/autosubs/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 52 | `lottie-author` | animation-motion | `rust_form/lottie_author/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 53 | `stickman` | animation-motion | `rust_form/stickman/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 54 | `musetalk` | speech-captions | `rust_form/musetalk/job.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 55 | `eyes-index` | speech-captions | `rust_form/eyes/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 56 | `whisperx` | speech-captions | `rust_form/whisperx/mod.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 57 | `hyperframes` | animation-motion | `rust_form/hyperframes/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 58 | `shotcut` | editor-interop | `rust_form/shotcut/shotcut.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 59 | `kdenlive` | editor-interop | `rust_form/kdenlive/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 60 | `olive` | editor-interop | `rust_form/olive/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 61 | `natron` | editor-interop | `rust_form/natron/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 62 | `blender-vse` | editor-interop | `rust_form/blender_vse/mod.rs` | yes | native document; Blender UNPROVEN | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 63 | `obs` | editor-interop | `rust_form/obs/mod.rs` | yes | native plan/document; editor not invoked | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 64 | `openshot` | editor-interop | `rust_form/openshot/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 65 | `flowblade` | editor-interop | `rust_form/flowblade/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 66 | `pitivi` | editor-interop | `rust_form/pitivi/pitivi.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 67 | `motion` | animation-motion | `rust_form/motion/job.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 68 | `lottie-render` | animation-motion | `rust_form/lottie_player/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 69 | `threejs` | animation-motion | `rust_form/threejs/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 70 | `manim` | animation-motion | `rust_form/manim/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 71 | `animejs` | animation-motion | `rust_form/animejs/job.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 72 | `rive` | animation-motion | `rust_form/rive/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 73 | `kokoro-tts` | speech-captions | `rust_form/kokoro/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 74 | `diffusion-editor` | effects-color-audio | `rust_form/diffusion_editor/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 75 | `opencut` | editor-interop | `rust_form/opencut/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 76 | `render` | core-engine | `rust_form/rive/render.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 77 | `export-otio` | core-engine | `lib.rs (OTIO export)` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 78 | `vsdc` | editor-interop | `rust_form/vsdc/mod.rs` | yes | native plan/document; editor not invoked | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 79 | `davinci-resolve` | editor-interop | `rust_form/davinci_resolve/mod.rs` | yes | native plan/document; editor not invoked | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 80 | `avid` | editor-interop | `rust_form/avid/aaf.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 81 | `grease-pencil` | animation-motion | `rust_form/grease_pencil/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 82 | `krita-animation` | animation-motion | `rust_form/krita_animation/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 83 | `opentoonz` | animation-motion | `rust_form/opentoonz/fx.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 84 | `synfig` | animation-motion | `rust_form/synfig/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 85 | `pencil2d` | animation-motion | `rust_form/pencil2d/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 86 | `tupitube` | animation-motion | `rust_form/tupitube/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 87 | `wick` | animation-motion | `rust_form/wick/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 88 | `enve` | animation-motion | `rust_form/enve/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 89 | `glaxnimate` | animation-motion | `rust_form/glaxnimate/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 90 | `tahoma2d` | animation-motion | `rust_form/tahoma2d/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 91 | `aseprite` | animation-motion | `rust_form/aseprite/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 92 | `piskel` | animation-motion | `rust_form/piskel/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 93 | `libresprite` | animation-motion | `rust_form/libresprite/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 94 | `pipeline` | core-engine | `rust_form/autosubs/pipeline.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 95 | `decorate` | effects-color-audio | `decorate.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 96 | `batch` | core-engine | `batch.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 97 | `media` | media-management | `media.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 98 | `color-audio` | effects-color-audio | `color_audio.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 99 | `templates` | media-management | `templates.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 100 | `presets` | media-management | `presets.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 101 | `encoders` | media-management | `hwaccel.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 102 | `settings` | media-management | `settings.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 103 | `plugins` | media-management | `plugins.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 104 | `review` | media-management | `review.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 105 | `cache` | media-management | `cache.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 106 | `interchange` | editor-interop | `interchange.rs` | alias/subcmd | native plan/document; editor not invoked | L3-real-pass (wave4) | - |
| 107 | `capture` | media-management | `capture.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 108 | `smart-local` | media-management | `smart_local.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 109 | `vector-motion` | animation-motion | `vector_motion.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 110 | `scene-3d` | animation-motion | `scene3d.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 111 | `vfx` | effects-color-audio | `vfx.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 112 | `audio-synth` | effects-color-audio | `audio_synth.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 113 | `photo` | effects-color-audio | `photo.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 114 | `social` | media-management | `social.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 115 | `qc` | media-management | `qc.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 116 | `archive` | media-management | `archive.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 117 | `draw-anim` | animation-motion | `draw_anim.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 118 | `node-graph` | effects-color-audio | `node_graph.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| 119 | `script` | effects-color-audio | `script.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 120 | `grade` | effects-color-audio | `grade.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 121 | `restore` | effects-color-audio | `restore.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 122 | `video360` | effects-color-audio | `video360.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 123 | `tracker` | effects-color-audio | `tracker.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 124 | `object-remove` | effects-color-audio | `inpaint.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 125 | `green-screen` | effects-color-audio | `greenscreen.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 126 | `hdr` | effects-color-audio | `hdr.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 127 | `retime` | effects-color-audio | `retime.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 128 | `scale` | effects-color-audio | `scale.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 129 | `podcast` | content-generator | `podcast.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 130 | `tutorial` | content-generator | `tutorial.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 131 | `dataviz` | animation-motion | `dataviz.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 132 | `map-route` | animation-motion | `map_route.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 133 | `lyric-video` | content-generator | `lyric_video.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 134 | `sports` | content-generator | `sports.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 135 | `whiteboard` | animation-motion | `whiteboard.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 136 | `meme` | content-generator | `meme.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 137 | `tour` | content-generator | `tour.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 138 | `event` | content-generator | `event.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 139 | `news` | content-generator | `news.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 140 | `education` | content-generator | `education.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 141 | `gaming` | content-generator | `gaming.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 142 | `cooking` | content-generator | `cooking.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 143 | `fitness` | content-generator | `fitness.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 144 | `subtitle-edit` | speech-captions | `subtitle_editor.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 145 | `color-match` | effects-color-audio | `color_match.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 146 | `export-farm` | core-engine | `export_farm.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 147 | `privacy` | media-management | `privacy.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 148 | `visualizer` | effects-color-audio | `visualizer.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 149 | `intro-outro` | content-generator | `intro_outro.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 150 | `stopmotion` | animation-motion | `stopmotion.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 151 | `timelapse` | content-generator | `timelapse.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 152 | `docscan` | media-management | `docscan.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 153 | `music-video` | content-generator | `music_video.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 154 | `interview` | content-generator | `interview.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 155 | `travel-vlog` | content-generator | `travel_vlog.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 156 | `anim-studio` | animation-motion | `anim_studio.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 157 | `comic` | animation-motion | `comic.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 158 | `audiobook` | content-generator | `audiobook.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 159 | `live-stream` | content-generator | `live_stream.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 160 | `repair` | effects-color-audio | `repair.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 161 | `library` | media-management | `library.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 162 | `presentation` | content-generator | `presentation.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 163 | `kids-story` | content-generator | `kids_story.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 164 | `ad-product` | content-generator | `ad_product.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 165 | `documentary` | content-generator | `documentary.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| 166 | `music-practice` | content-generator | `music_practice.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 167 | `language` | content-generator | `language.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 168 | `shop-live` | content-generator | `shop_live.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 169 | `sermon` | content-generator | `sermon.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 170 | `security-cam` | content-generator | `security_cam.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 171 | `karaoke-party` | content-generator | `karaoke_party.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 172 | `weather-cards` | animation-motion | `weather_cards.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 173 | `family-archive` | media-management | `family_archive.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 174 | `code-tutorial` | content-generator | `code_tutorial.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 175 | `finance` | content-generator | `finance.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 176 | `health` | content-generator | `health.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 177 | `virtual-bg` | effects-color-audio | `virtual_bg.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 178 | `product-spin` | content-generator | `product_spin.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |
| 179 | `event-promo` | content-generator | `event_promo.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | - |

## 5. Feature / module inventory

### 5a. Core library modules (100 `pub mod` in lib.rs) - all vendored exact

- `archive`, `audio_synth`, `batch`, `capture`, `cache`, `crash`, `doctor`, `color_audio`
- `decorate`, `draw_anim`, `driver_common`, `grade`, `hwaccel`, `interchange`, `mcp`, `mcp_http`
- `node_graph`, `script`, `plugins`, `photo`, `review`, `restore`, `media`, `presets`
- `project_file`, `qc`, `rust_form`, `scene_detect`, `scene3d`, `settings`, `silence_trim`, `smart_local`
- `social`, `templates`, `timeline_pro`, `timeline_edit`, `tools`, `vector_motion`, `vfx`, `video360`
- `frameio`, `tracker`, `inpaint`, `greenscreen`, `render_util`, `hdr`, `retime`, `scale`
- `podcast`, `tutorial`, `dataviz`, `raster`, `map_route`, `lyric_video`, `sports`, `whiteboard`
- `meme`, `tour`, `event`, `news`, `education`, `gaming`, `cooking`, `fitness`
- `subtitle_editor`, `color_match`, `export_farm`, `privacy`, `visualizer`, `intro_outro`, `stopmotion`, `timelapse`
- `docscan`, `music_video`, `interview`, `travel_vlog`, `anim_studio`, `comic`, `audiobook`, `live_stream`
- `repair`, `library`, `presentation`, `kids_story`, `ad_product`, `documentary`, `music_practice`, `language`
- `shop_live`, `sermon`, `security_cam`, `karaoke_party`, `weather_cards`, `family_archive`, `code_tutorial`, `finance`
- `health`, `virtual_bg`, `product_spin`, `event_promo`

Plus `lib.rs` itself (VideoEngine trait, FFmpeg driver, project/timeline
types), `main.rs` (CLI, table 3), `mcp.rs`/`mcp_http.rs` (table 4),
`tools/` (caption, export, loudness, overlay). Feature families these
carry: timeline/project (`.aliproject`), archive (`.alipack` ustar),
interchange (EDL/FCPXML/XMEML/OTIO/CSV), capture (screen/webcam/mic,
consent-gated), doctor, settings/cache, plugins (consent), Rhai scripting,
node graph, review comments, templates/presets, QC, grade/restore/HDR/
greenscreen/tracker/inpaint/retime/scale, photo/social/dataviz/map and
the content generators (podcast..event-promo) - each also an MCP tool in
table 4, so feature coverage = tool coverage for the core.

### 5b. Rust-form modules (85) - all vendored exact

- `autoclip`, `autosubs`, `animejs`, `baocut`, `blender_vse`, `concat`, `declarative_edit`, `diffusion_editor`
- `explainroo`, `eyes`, `faster_whisper`, `firered`, `flowblade`, `frame_motion`, `gsap`, `herk_edit`
- `html_animation`, `hyperframes`, `hypit`, `kdenlive`, `kinetograph`, `kokoro`, `lossless_cut`, `lottie_author`
- `lottie_player`, `makemyclip`, `manim`, `motion`, `motion_canvas`, `motion_design`, `motion_skills`, `motlab`
- `musetalk`, `natron`, `obs`, `olive`, `openchatcut`, `opencut`, `openmontage`, `openmotion`
- `openshot`, `opentake`, `openvideogen`, `oxframe`, `picasso`, `pireel`, `pitivi`, `promo_film`
- `remotion`, `resolve_adapter`, `ripclips`, `rive`, `shorts`, `shotcut`, `stickman`, `take_one`
- `talking_head`, `threejs`, `thumbforge`, `transcript_edit`, `uncut`, `vawe`, `vedit`, `whisper_cpp`
- `whisperx`, `yap`, `vsdc`, `davinci_resolve`, `avid`, `grease_pencil`, `krita_animation`, `opentoonz`
- `synfig`, `pencil2d`, `tupitube`, `wick`, `enve`, `glaxnimate`, `tahoma2d`, `aseprite`
- `piskel`, `libresprite`, `pipeline`, `real_render`, `catalog`

Shape catalog: 82 shapes (73 real-capable, 9 plan-only with
named blockers: weights/consent/licence/generation/external app).
These are workflow-shape re-expressions, not ports of the named tools;
editor-named modules (shotcut/kdenlive/olive/natron/blender-vse/obs/
davinci-resolve/avid/...) author documents/plans natively and do not
invoke those editors - same honesty label in unified. Blender render,
Remotion render (licence-gated), Resolve, OBS capture and model-weight
inference remain unproven/refused exactly as in the original.

### 5c. GUI feature surface (UI crate, not vendored)

- 86 tabs in 7 categories (table 6), Home dashboard, tool search,
  favourites/recent (persisted slugs), Ctrl+K command palette.
- fa/en i18n (1,410 strings claimed 2026-12-17), dark/light theme,
  accents, RTL panels, Persian reshaping (`persian.rs`, `i18n.rs`),
  Vazirmatn font. Unified product is English-only by Ali's rule; fa UI
  is therefore a deliberate-drop candidate needing his explicit say-so.
- Worker thread running real engine work with refusal kinds in the log
  (`worker.rs`), demo model (`model.rs`), headless `--check` and
  `--run-pipeline`. Unified equivalent: studio queue/API + web chat
  live tool activity; no egui worker parity proof.
- 359 `ALI_STUDIO_*` env names in UI code (358 UI-only:
  per-tab action/source/output/spec seeds, tab/nav/palette seeds) -
  these die with the UI crate unless the web frontend adopts them.
- Core env surface (22, all preserved in vendored core): `ALI_STUDIO_AUTO_EDITOR`, `ALI_STUDIO_CACHE`, `ALI_STUDIO_CACHE_CAP_MB`, `ALI_STUDIO_CHROME`, `ALI_STUDIO_CRASH_LOG`, `ALI_STUDIO_ENCODER`, `ALI_STUDIO_FFMPEG`, `ALI_STUDIO_FFMPEG_SKILL_DIR`, `ALI_STUDIO_FFPROBE`, `ALI_STUDIO_FONT`, `ALI_STUDIO_FW_PYTHON`, `ALI_STUDIO_FW_SIDECAR`, `ALI_STUDIO_PLUGIN`, `ALI_STUDIO_PLUGINS`, `ALI_STUDIO_PYTHON`, `ALI_STUDIO_SETTINGS`, `ALI_STUDIO_SNAPSHOTS`, `ALI_STUDIO_UI_BIN`, `ALI_STUDIO_VAD_MODEL`, `ALI_STUDIO_VAD_SIDECAR`, `ALI_STUDIO_WHISPER_CPP`, `ALI_STUDIO_WHISPER_MODEL`.
- Settings file `~/.ali-studio/settings.json` (language, theme, accent,
  ui_scale, high_contrast, rtl_panels, encoder, loudness_preset,
  favourite/recent tabs+projects) and disk cache `~/.ali-studio/cache`
  (cap env, off switch): core code exact; unified data-dir/settings
  migration for existing original users is not proven (gap, small).

### 5d. What unified adds beyond the original (equivalents, labelled)

`crates/media` studio layer (templates/presets/caption styles, 51 native
ops + 6 engine-labelled, 100 QC checks, 16 recipes, header probe, TTS/
music beds, poster/gallery/queue/request planner, subtitle pipeline,
ingest), `crates/engines` (engine inventory incl. licence-gated Remotion,
native ffmpeg-filter equivalents), wave-18 spec/adapter/equivalent route,
plus the other six sections. These strengthen the media section; they do
not by themselves close the GUI/CLI-only gaps above.

## 6. GUI tabs - all 86 mapped

Mapping rule: slug = MCP tool name means the underlying capability is
exact and shipped-reachable (table 4); the tab itself (egui panel) is
not ported in every row. Non-tool slugs map to their nearest tool/section.

| Tab id | Slug | Category | Capability in unified | Tab panel |
|---|---|---|---|---|
| 0 | `pipeline` | Edit | `pipeline` tool (exact) | not ported (web equivalent) |
| 1 | `shapes` | Shapes | 82-shape catalog (table 5b) | not ported (web equivalent) |
| 2 | `queue` | Edit | `batch` tool + studio queue | not ported (web equivalent) |
| 3 | `color` | Color | `grade`/`color-audio` tools | not ported (web equivalent) |
| 4 | `templates` | Edit | `templates` tool (exact) | not ported (web equivalent) |
| 5 | `doctor` | Tools | studio doctor | not ported (web equivalent) |
| 6 | `settings` | Settings | `settings` tool (exact) | not ported (web equivalent) |
| 7 | `plugins` | Tools | `plugins` tool (exact) | not ported (web equivalent) |
| 8 | `review` | Edit | `review` tool (exact) | not ported (web equivalent) |
| 9 | `mixer` | Audio | `color-audio`/loudness tools | not ported (web equivalent) |
| 10 | `keyframes` | Edit | timeline core (no same-name tool) | not ported (web equivalent) |
| 11 | `jobs` | Tools | `batch`/`cache` tools + studio queue | not ported (web equivalent) |
| 12 | `interchange` | Edit | `interchange` tool (exact) | not ported (web equivalent) |
| 13 | `record` | Edit | `capture` tool | not ported (web equivalent) |
| 14 | `smart` | Edit | `smart-local` tool | not ported (web equivalent) |
| 15 | `3d` | Shapes | `scene-3d` tool | not ported (web equivalent) |
| 16 | `vfx` | Shapes | `vfx` tool (exact) | not ported (web equivalent) |
| 17 | `audio` | Audio | `audio-synth` tool | not ported (web equivalent) |
| 18 | `photo` | Edit | `photo` tool (exact) | not ported (web equivalent) |
| 19 | `social` | Social | `social` tool (exact) | not ported (web equivalent) |
| 20 | `qc` | Tools | `qc` tool (exact) | not ported (web equivalent) |
| 21 | `archive` | Edit | `archive` tool (exact) | not ported (web equivalent) |
| 22 | `draw` | Edit | `draw-anim` tool | not ported (web equivalent) |
| 23 | `nodes` | Edit | `node-graph` tool | not ported (web equivalent) |
| 24 | `script` | Edit | `script` tool (exact) | not ported (web equivalent) |
| 25 | `grade` | Color | `grade` tool (exact) | not ported (web equivalent) |
| 26 | `restore` | Audio | `restore` tool (exact) | not ported (web equivalent) |
| 27 | `360` | Tools | `video360` tool | not ported (web equivalent) |
| 28 | `tracker` | Edit | `tracker` tool (exact) | not ported (web equivalent) |
| 29 | `remove` | Edit | `object-remove` tool | not ported (web equivalent) |
| 30 | `greenscreen` | Color | nearest tool in table 4 | not ported (web equivalent) |
| 31 | `hdr` | Color | `hdr` tool (exact) | not ported (web equivalent) |
| 32 | `retime` | Edit | `retime` tool (exact) | not ported (web equivalent) |
| 33 | `scale` | Edit | `scale` tool (exact) | not ported (web equivalent) |
| 34 | `podcast` | Audio | `podcast` tool (exact) | not ported (web equivalent) |
| 35 | `tutorial` | Edit | `tutorial` tool (exact) | not ported (web equivalent) |
| 36 | `dataviz` | Social | `dataviz` tool (exact) | not ported (web equivalent) |
| 37 | `map` | Social | `map-route` tool | not ported (web equivalent) |
| 38 | `lyrics` | Social | `lyric-video` tool | not ported (web equivalent) |
| 39 | `sports` | Social | `sports` tool (exact) | not ported (web equivalent) |
| 40 | `whiteboard` | Shapes | `whiteboard` tool (exact) | not ported (web equivalent) |
| 41 | `meme` | Social | `meme` tool (exact) | not ported (web equivalent) |
| 42 | `tour` | Social | `tour` tool (exact) | not ported (web equivalent) |
| 43 | `event` | Social | `event` tool (exact) | not ported (web equivalent) |
| 44 | `news` | Social | `news` tool (exact) | not ported (web equivalent) |
| 45 | `education` | Social | `education` tool (exact) | not ported (web equivalent) |
| 46 | `gaming` | Social | `gaming` tool (exact) | not ported (web equivalent) |
| 47 | `cooking` | Social | `cooking` tool (exact) | not ported (web equivalent) |
| 48 | `fitness` | Social | `fitness` tool (exact) | not ported (web equivalent) |
| 49 | `home` | Edit | studio dashboard/API (equivalent) | not ported (web equivalent) |
| 50 | `subtitles` | Edit | `subtitle-edit` tool | not ported (web equivalent) |
| 51 | `color-match` | Color | `color-match` tool (exact) | not ported (web equivalent) |
| 52 | `export-farm` | Edit | `export-farm` tool (exact) | not ported (web equivalent) |
| 53 | `privacy` | Edit | `privacy` tool (exact) | not ported (web equivalent) |
| 54 | `visualizer` | Audio | `visualizer` tool (exact) | not ported (web equivalent) |
| 55 | `intro-outro` | Edit | `intro-outro` tool (exact) | not ported (web equivalent) |
| 56 | `stopmotion` | Edit | `stopmotion` tool (exact) | not ported (web equivalent) |
| 57 | `timelapse` | Edit | `timelapse` tool (exact) | not ported (web equivalent) |
| 58 | `docscan` | Tools | `docscan` tool (exact) | not ported (web equivalent) |
| 59 | `music-video` | Social | `music-video` tool (exact) | not ported (web equivalent) |
| 60 | `interview` | Social | `interview` tool (exact) | not ported (web equivalent) |
| 61 | `travel-vlog` | Social | `travel-vlog` tool (exact) | not ported (web equivalent) |
| 62 | `animation-studio` | Edit | nearest tool in table 4 | not ported (web equivalent) |
| 63 | `comic` | Social | `comic` tool (exact) | not ported (web equivalent) |
| 64 | `audiobook` | Audio | `audiobook` tool (exact) | not ported (web equivalent) |
| 65 | `live-stream` | Social | `live-stream` tool (exact) | not ported (web equivalent) |
| 66 | `repair` | Tools | `repair` tool (exact) | not ported (web equivalent) |
| 67 | `library` | Tools | `library` tool (exact) | not ported (web equivalent) |
| 68 | `presentation` | Social | `presentation` tool (exact) | not ported (web equivalent) |
| 69 | `kids-story` | Social | `kids-story` tool (exact) | not ported (web equivalent) |
| 70 | `ad-product` | Social | `ad-product` tool (exact) | not ported (web equivalent) |
| 71 | `documentary` | Social | `documentary` tool (exact) | not ported (web equivalent) |
| 72 | `music-practice` | Audio | `music-practice` tool (exact) | not ported (web equivalent) |
| 73 | `language` | Social | `language` tool (exact) | not ported (web equivalent) |
| 74 | `shop-live` | Social | `shop-live` tool (exact) | not ported (web equivalent) |
| 75 | `sermon` | Social | `sermon` tool (exact) | not ported (web equivalent) |
| 76 | `security-cam` | Tools | `security-cam` tool (exact) | not ported (web equivalent) |
| 77 | `karaoke-party` | Social | `karaoke-party` tool (exact) | not ported (web equivalent) |
| 78 | `weather-cards` | Social | `weather-cards` tool (exact) | not ported (web equivalent) |
| 79 | `family-archive` | Social | `family-archive` tool (exact) | not ported (web equivalent) |
| 80 | `code-tutorial` | Edit | `code-tutorial` tool (exact) | not ported (web equivalent) |
| 81 | `finance` | Social | `finance` tool (exact) | not ported (web equivalent) |
| 82 | `health` | Social | `health` tool (exact) | not ported (web equivalent) |
| 83 | `virtual-bg` | Color | `virtual-bg` tool (exact) | not ported (web equivalent) |
| 84 | `product-spin` | Social | `product-spin` tool (exact) | not ported (web equivalent) |
| 85 | `event-promo` | Social | `event-promo` tool (exact) | not ported (web equivalent) |

## 7. Documents and evidence

| Original doc | Unified equivalent | Status |
|---|---|---|
| `README.md` | unified README.md | equivalent; original v0.1 claims/history not carried |
| `CHANGELOG.md (46 KB)` | unified CHANGELOG.md | equivalent; pre-unification history gap |
| `docs/INDEX-EN.md` | docs/ wave + traceability index | partial |
| `docs/INDEX-FA.md` | - (English-only product) | deliberate-drop candidate, owner decision |
| `docs/QUICKSTART-EN.md` | docs/USER-GUIDE-EN.md | equivalent |
| `docs/USER-GUIDE-FA.md (61 KB)` | - (English-only product) | deliberate-drop candidate, owner decision |
| `docs/SCRIPTING.md` | script tool + studio docs | partial |
| `docs/STATUS.md (183 KB status log)` | BUILD-REPORT-FA.md + wave docs | partial; round-by-round history gap |
| `docs/INVENTORY-33.md` | this inventory + traceability-media.md | superseded |
| `docs/TOOLS-LIST-2026-12-02.md` | table 4 (179 tools) | superseded |
| `docs/AGENTS-REGISTER.md` | - | gap (process history) |
| `docs/Master_Prompt_v3_Ali_Studio.md` | - | gap (design history; archive before deletion) |
| `crates/ali-studio-ui/README.md` | - | gap with UI crate |
| `work/ demo JSON x5` | tests/fixtures/ byte-identical | exact |
| `work/ evidence (screenshots/reports, referenced)` | evidence/ wave dirs (new evidence) | original evidence not migrated - gap |

## 8. Deletion checklist for the original

Rule (Ali, 2026-12-23): originals are deleted only when Muse tells him
with evidence that capabilities are complete in the single tool; exact
or better equivalent both count, labelled. Current state per item:

### Done (evidence in this inventory)

- [x] Core crate vendored in-repo; unified builds from its own clone
      alone, no sibling-tree dependency (`VENDORED.md`, packaging notes).
- [x] All 179 MCP tools present, identical names/order, dispatchable
      in-process and shipped-reachable (media-call / studio call / MCP).
- [x] All CLI arms and all library/rust-form modules preserved in
      vendored source; no core file deleted in vendoring.
- [x] Real-output live proof for 177/179 tools (wave 18, dated,
      equivalents labelled); remaining 2 are external-engine by design
      in the original too.
- [x] Test fixtures from `work/` copied byte-identical; licences and
      font OFL carried; English-only gate passes on unified surface.
- [x] Unified packages (Linux tarball + Windows setup) build/install/
      uninstall proven locally; media section inside the one binary.

### Blockers - must close or be explicitly waived by Ali before deletion

- [ ] GUI: port the 86-tab egui UI, or Ali waives it in favour of the
      web studio/console with a tab-by-tab equivalence sign-off
      (table 6). Includes fa/en i18n, RTL, Vazirmatn, Ctrl+K,
      favourites/recent, worker log, `--check`/`--run-pipeline`.
- [ ] CLI-only arms shipped-reachable: either ship the `ali-studio`
      binary in packages, or expose the table-3c gaps (ui, mcp-http,
      openvideogen, project-*, and any arm still marked gap) through
      `unified studio`/MCP, or Ali waives each named arm.
- [ ] Wire `dispatch_wave18` into shipped dispatch (media-call /
      studio call / MCP) and re-run the 80-tool live proof through
      that path, so wave-18 proof is user-reachable, not library-only.
- [ ] Docs/history archive: export original README/CHANGELOG/STATUS/
      guides/Master Prompt/agents register + `work/` evidence into
      unified (or a tagged archive) before removing the original tree;
      decide fa docs under the English-only rule explicitly.
- [ ] Drift control: record the vendored-copy provenance against the
      original HEAD (dirty-tree copy), freeze the original (no new
      commits) or set a resync rule, so deletion loses no later fix.
- [ ] Settings/cache migration: prove an original user's
      `~/.ali-studio/settings.json`, cache, `.aliproject`/`.alipack`
      files open in unified (formats are exact in code; user-data
      migration is unproven).
- [ ] Owner-machine proof: real Windows install/run of the media
      section, real Chrome/website-model brain, and any tool Ali
      actually uses daily, on his machine (standing live-proof rule).
- [ ] External-engine decisions recorded: Remotion licence, whisper
      engine+model install, Blender - each either proven or accepted
      as labelled equivalent/refusal (same limits as original).
- [ ] GitHub: archive/tag the original standalone state (branch or
      tag + release assets + issues export) inside
      `ali-shortcuts/ali-studio`; do NOT delete the repo - it is
      unified's publication home. Delete only the superseded
      standalone product content after the archive verifies.
- [ ] Ali's explicit deletion approval for Ali Studio specifically,
      after seeing this checklist with blockers closed/waived.

### Verdict

**Do not delete the original yet.** Core/tool capability is complete
and evidenced; GUI, shipped CLI-only surface, docs/history archive,
wave-18 wiring and owner-machine proof are not. When every blocker
above is checked or waived by Ali, deletion loses nothing: the core
already lives in unified, and the archive step preserves history.

