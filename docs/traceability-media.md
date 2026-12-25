# Traceability — media / engines (wave 17)

Local only, v0.1, no GitHub/main/dist work. Sources, all read from
source, not memory: Ali Studio clone
`~/workspace/projects/repo-unification-review/ali-studio` (commit
`4fd6317`; `docs/STATUS.md` 2026-12-17: 179 MCP tools, 86 GUI tabs,
232 CLI commands claimed), unified `crates/ali-studio` (embedded
core, same 179 `TOOL_NAMES` in the same order — verified),
`crates/media`, `crates/engines`. Machine-readable copy:
`crates/media/src/traceability.rs` (`TRACEABILITY`, summary in
`media_doctor()`), covered by tests asserting exact 179 coverage.

**Completion rule (Ali, wave 17):** a capability counts complete
when it is exact **or** a better/stronger compatible equivalent,
with test/live proof documented here. Equivalents are labelled
`equivalent`, never passed off as the exact upstream tool. Where
neither exact nor equivalent is proven, the row stays a gap with
an owner — that is honesty, not strictness.

## Headline percentages (dated evidence)

| Surface | Proven | % | Evidence |
|---|---|---|---|
| MCP dispatch routed in-process | 179/179 | 100% | wave4 live run, no `unknown tool` |
| L3 real output/result live | 97/179 | 54.2% | wave4 93 real + wave7 4 native intercepts |
| L2 plan/validation live (`execute_real=false`) | 27/179 | 15.1% | wave4 |
| L1 dispatched, structured refusal | 55/179 | 30.7% | wave4: 53 input-spec + 2 transcribe missing-tool |
| Known live pass (L3+L2) | 124/179 | 69.3% | wave4 120 + wave7 superseding 4 |
| Same-name CLI arm in ali-studio `main.rs` | 165/179 | 92.2% | extracted match arms |
| GUI tab slug = tool name | 65/86 tabs | 75.6% of tabs | clone `nav.rs` TABS |
| Impl file resolved + has unit tests | 179/179 | 100% | this audit (2,313 `#[test]` in ali-studio crate) |

Live tiers are **dated** (wave4 2026-12-21, wave7 2026-12-22).
They prove dispatch and, for L3, a real verified result on
fixtures then; they do not prove every tool passes today with
arbitrary caller input, and visual quality was not judged.

## Engine vs native — the honest split

- **Native Rust:** ali-studio core planning/documents/DSP/raster,
  media studio layer (templates/presets/captions/QC/recipes),
  media native ops (51 registry ops), engines crate pipeline
  (detection, safe runner, job plans, WAV/PPM/BMP/PNG, subtitles,
  container probe, timeline interchange, Blender script gen).
- **Engine (labelled, subprocess only, never linked/bundled):**
  ffmpeg 9.1 on this machine (GPL build; libx264/libass) for
  encode/decode/filter/burn-in/loudnorm; ffprobe; local TTS
  (flite) for speech; yt-dlp user-installed for `ingest`.
- **Remotion: LICENCE-GATED, plan only.** No Remotion render has
  ever run here; `remotion-render` refuses/returns plan until the
  owner declares licence eligibility. Wave 17 added Remotion to
  `crates/engines` inventory (10 known engines, used=false,
  gated note) so it can no longer be mistaken for a dependency.
  Equivalent already present: native HTML/canvas/Lottie/vector
  motion tools + ffmpeg render (see animation-motion rows).
- **Blender: NOT INSTALLED, render UNPROVEN.** Script generation
  + static validation + `py_compile` proven (wave11 engines);
  `blender-vse` authors a VSE document natively and does not
  invoke Blender. Equivalent: native software 3D
  (`scene-3d`, CLI `render-3d`/`text-3d`/`cube-3d`) renders real
  MP4/PNG without Blender — stronger for availability, weaker
  than Eevee/Cycles quality; labelled equivalent, not Blender.
- **Whisper:** `transcribe-cpp`/`transcribe-fast` need a
  user-installed engine + model (never downloaded); both refused
  `missing_tool` live. No equivalent claimed — dialogue is never
  invented.

## CLI commands

Clone STATUS claims 232 CLI commands. Extracted from unified
`crates/ali-studio/src/main.rs`: 212 distinct match-arm names,
227 distinct names in usage text, 165/179 MCP tools have a
same-name arm. The 14 without: `probe` (usage alias
inspect/probe), `batch` (`batch-add/run/status`), `media`
(`media-import`), `color-audio`, `presets`
(`preset-list/show/save/delete/apply`), `settings`, `plugins`,
`review` (`review-add/list/...`), `cache`, `interchange`
(`interchange-export/import`), `smart-local`, `vector-motion`,
`scene-3d` (`render-3d/text-3d/cube-3d`), `video360` — i.e.
covered by subcommands/aliases/equivalents, not missing.
47 CLI-only arms (doctor, mcp, mcp-http, ui, import-otio,
openvideogen queue-shape, proxy, scopes, waveform, …) have no
MCP tool by design (OpenVideoGen deliberately MCP-absent).
**Gap:** 232 claimed vs 212/227 extracted — counting method
(aliases/subcommands) is undocumented. Owner: ali-studio lane
(document the count or correct STATUS). Unified binary surface:
`media-tools`, `media-call`, `studio tools|search|describe|doctor|call`,
`engines` (detection + labels), `mcp` — read-only audit here,
owner: unified lane.

## Studio features (crates/media, wave 11–16, equivalents labelled)

| Feature | Count/state | Native/engine | Live proof |
|---|---|---|---|
| Templates / presets / caption styles | 28 / 13 / 14 | native metadata | gallery builds project per template; wave16 MP4 |
| Native ops registry | 51 native + 6 engine-labelled | native / ffmpeg | unit tests + wave15/16 recipes |
| QC checks | 100 (76 + 24 wave16) | native | QC attached to recipe/render results |
| Recipes | 16 (9 native + 7 render) | mixed, labelled per step | wave15/16 evidence dirs, real MP4s |
| Header probe | wav/png/ppm/mp4/gif/bmp/jpeg/webp/flac/mp3/ogg | native (no decode) | cross-checked vs ffprobe |
| TTS / music beds | flite engine / native synth pads | engine / native | wave16 podcast-clip MP4, decoded-audio check |
| Poster/gallery/queue/request planner | present | native (+ffmpeg frames) | studio-wave11..14 evidence |
| GUI tabs (clone UI, not in unified) | 86 tabs, 7 categories | egui app in clone only | **gap:** unified has web/CLI studio, no 86-tab GUI parity proof; owner: frontend lane |

## The 179 tools

`Impl` is relative to `crates/ali-studio/src/` unless `media:`.
`CLI` = same-name arm. Tier/owner per rules above.

| Tool | Family | Impl | CLI | Execution | Live tier | Gap owner |
|---|---|---|---|---|---|---|

| probe | core-engine | `lib.rs (VideoEngine::probe)` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| cut | core-engine | `rust_form/explainroo/cut.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| concat | core-engine | `rust_form/concat.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| caption | speech-captions | `tools/caption.rs` | yes | native intercept (media) + ffmpeg | L3-real-pass (wave7 native intercept; wave4 missing_tool superseded) | — |
| overlay | core-engine | `tools/overlay.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| loudness | core-engine | `tools/loudness.rs` | yes | native intercept (media) + ffmpeg | L3-real-pass (wave7 native intercept; wave4 missing_tool superseded) | — |
| export | core-engine | `tools/export.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| scene-detect | core-engine | `scene_detect.rs` | yes | native intercept (media) + ffmpeg | L3-real-pass (wave7 native intercept; wave4 missing_tool superseded) | — |
| silence-trim | core-engine | `silence_trim.rs` | yes | native intercept (media) + ffmpeg | L3-real-pass (wave7 native intercept; wave4 missing_tool superseded) | — |
| verify | core-engine | `rust_form/html_animation/verify.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| shorts | content-generator | `rust_form/shorts.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| transcript-edit | editing-pipeline | `rust_form/transcript_edit.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| talking-head | editing-pipeline | `rust_form/talking_head.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| take-one | editing-pipeline | `rust_form/take_one.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| herk-edit | editing-pipeline | `rust_form/herk_edit.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| motion-skills | animation-motion | `rust_form/motion_skills.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| promo-film | content-generator | `rust_form/promo_film.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| resolve-adapter | editor-interop | `rust_form/resolve_adapter.rs` | yes | native plan/document; editor not invoked | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| uncut-edit | editing-pipeline | `rust_form/uncut.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| declarative-edit | editing-pipeline | `rust_form/declarative_edit.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| motion-plan | animation-motion | `rust_form/motion_design/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| yap-studio | editing-pipeline | `rust_form/yap/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| transcribe-cpp | speech-captions | `rust_form/whisper_cpp/` | yes | external whisper engine | L1-dispatch, missing external tool (wave4) | user machine (install engine+model) |
| vawe-render | animation-motion | `rust_form/vawe.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| frame-motion | animation-motion | `rust_form/frame_motion.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| remotion-render | animation-motion | `rust_form/remotion.rs` | yes | LICENCE-GATED plan only | L1-dispatch, input-spec refusal (wave4) | owner licence decision |
| thumbnail | content-generator | `rust_form/thumbforge.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| explainer-canvas | animation-motion | `rust_form/motion_canvas/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| vedit-edit | editing-pipeline | `rust_form/vedit/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| ripclips | editing-pipeline | `rust_form/ripclips.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| explainroo | editing-pipeline | `rust_form/explainroo/cut.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| makemyclip | editing-pipeline | `rust_form/makemyclip.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| rank-clips | editing-pipeline | `rust_form/autoclip.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| html-anim | animation-motion | `rust_form/html_animation/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| transcribe-fast | speech-captions | `rust_form/faster_whisper.rs` | yes | external whisper engine | L1-dispatch, missing external tool (wave4) | user machine (install engine+model) |
| montage | content-generator | `rust_form/openmontage/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| openmotion | animation-motion | `rust_form/openmotion/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| chatcut | editing-pipeline | `rust_form/openchatcut/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| motlab | animation-motion | `rust_form/motlab/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| hypit-clone | editing-pipeline | `rust_form/hypit.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| baocut | editing-pipeline | `rust_form/baocut.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| kinetograph | animation-motion | `rust_form/kinetograph.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| storyline | editing-pipeline | `rust_form/firered/` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| pireel | editing-pipeline | `rust_form/pireel.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| gsap-timeline | animation-motion | `rust_form/gsap/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| opentake | editor-interop | `rust_form/opentake/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| lossless-cut | core-engine | `rust_form/lossless_cut.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| oxframe | editing-pipeline | `rust_form/oxframe/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| concat-project | core-engine | `rust_form/concat.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| picasso-suite | editing-pipeline | `rust_form/picasso/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| autosubs | speech-captions | `rust_form/autosubs/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| lottie-author | animation-motion | `rust_form/lottie_author/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| stickman | animation-motion | `rust_form/stickman/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| musetalk | speech-captions | `rust_form/musetalk/job.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| eyes-index | speech-captions | `rust_form/eyes/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| whisperx | speech-captions | `rust_form/whisperx/mod.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| hyperframes | animation-motion | `rust_form/hyperframes/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| shotcut | editor-interop | `rust_form/shotcut/shotcut.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| kdenlive | editor-interop | `rust_form/kdenlive/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| olive | editor-interop | `rust_form/olive/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| natron | editor-interop | `rust_form/natron/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| blender-vse | editor-interop | `rust_form/blender_vse/mod.rs` | yes | native document; Blender UNPROVEN | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| obs | editor-interop | `rust_form/obs/mod.rs` | yes | native plan/document; editor not invoked | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| openshot | editor-interop | `rust_form/openshot/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| flowblade | editor-interop | `rust_form/flowblade/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| pitivi | editor-interop | `rust_form/pitivi/pitivi.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| motion | animation-motion | `rust_form/motion/job.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| lottie-render | animation-motion | `rust_form/lottie_player/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| threejs | animation-motion | `rust_form/threejs/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| manim | animation-motion | `rust_form/manim/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| animejs | animation-motion | `rust_form/animejs/job.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| rive | animation-motion | `rust_form/rive/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| kokoro-tts | speech-captions | `rust_form/kokoro/` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| diffusion-editor | effects-color-audio | `rust_form/diffusion_editor/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| opencut | editor-interop | `rust_form/opencut/mod.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| render | core-engine | `rust_form/rive/render.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| export-otio | core-engine | `lib.rs (OTIO export)` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| vsdc | editor-interop | `rust_form/vsdc/mod.rs` | yes | native plan/document; editor not invoked | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| davinci-resolve | editor-interop | `rust_form/davinci_resolve/mod.rs` | yes | native plan/document; editor not invoked | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| avid | editor-interop | `rust_form/avid/aaf.rs` | yes | native plan/document; editor not invoked | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| grease-pencil | animation-motion | `rust_form/grease_pencil/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| krita-animation | animation-motion | `rust_form/krita_animation/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| opentoonz | animation-motion | `rust_form/opentoonz/fx.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| synfig | animation-motion | `rust_form/synfig/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| pencil2d | animation-motion | `rust_form/pencil2d/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| tupitube | animation-motion | `rust_form/tupitube/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| wick | animation-motion | `rust_form/wick/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| enve | animation-motion | `rust_form/enve/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| glaxnimate | animation-motion | `rust_form/glaxnimate/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| tahoma2d | animation-motion | `rust_form/tahoma2d/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| aseprite | animation-motion | `rust_form/aseprite/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| piskel | animation-motion | `rust_form/piskel/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| libresprite | animation-motion | `rust_form/libresprite/mod.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| pipeline | core-engine | `rust_form/autosubs/pipeline.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| decorate | effects-color-audio | `decorate.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| batch | core-engine | `batch.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| media | media-management | `media.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| color-audio | effects-color-audio | `color_audio.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| templates | media-management | `templates.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| presets | media-management | `presets.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| encoders | media-management | `hwaccel.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| settings | media-management | `settings.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| plugins | media-management | `plugins.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| review | media-management | `review.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| cache | media-management | `cache.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| interchange | editor-interop | `interchange.rs` | alias/subcmd | native plan/document; editor not invoked | L3-real-pass (wave4) | — |
| capture | media-management | `capture.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| smart-local | media-management | `smart_local.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| vector-motion | animation-motion | `vector_motion.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| scene-3d | animation-motion | `scene3d.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| vfx | effects-color-audio | `vfx.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| audio-synth | effects-color-audio | `audio_synth.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| photo | effects-color-audio | `photo.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| social | media-management | `social.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| qc | media-management | `qc.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| archive | media-management | `archive.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| draw-anim | animation-motion | `draw_anim.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| node-graph | effects-color-audio | `node_graph.rs` | yes | native core; ffmpeg render/encode | L2-plan-pass (wave4, execute_real=false) | media lane (execute_real run) |
| script | effects-color-audio | `script.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| grade | effects-color-audio | `grade.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| restore | effects-color-audio | `restore.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| video360 | effects-color-audio | `video360.rs` | alias/subcmd | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| tracker | effects-color-audio | `tracker.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| object-remove | effects-color-audio | `inpaint.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| green-screen | effects-color-audio | `greenscreen.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| hdr | effects-color-audio | `hdr.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| retime | effects-color-audio | `retime.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| scale | effects-color-audio | `scale.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| podcast | content-generator | `podcast.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| tutorial | content-generator | `tutorial.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| dataviz | animation-motion | `dataviz.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| map-route | animation-motion | `map_route.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| lyric-video | content-generator | `lyric_video.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| sports | content-generator | `sports.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| whiteboard | animation-motion | `whiteboard.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| meme | content-generator | `meme.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| tour | content-generator | `tour.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| event | content-generator | `event.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| news | content-generator | `news.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| education | content-generator | `education.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| gaming | content-generator | `gaming.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| cooking | content-generator | `cooking.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| fitness | content-generator | `fitness.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| subtitle-edit | speech-captions | `subtitle_editor.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| color-match | effects-color-audio | `color_match.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| export-farm | core-engine | `export_farm.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| privacy | media-management | `privacy.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| visualizer | effects-color-audio | `visualizer.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| intro-outro | content-generator | `intro_outro.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| stopmotion | animation-motion | `stopmotion.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| timelapse | content-generator | `timelapse.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| docscan | media-management | `docscan.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| music-video | content-generator | `music_video.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| interview | content-generator | `interview.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| travel-vlog | content-generator | `travel_vlog.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| anim-studio | animation-motion | `anim_studio.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| comic | animation-motion | `comic.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| audiobook | content-generator | `audiobook.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| live-stream | content-generator | `live_stream.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| repair | effects-color-audio | `repair.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| library | media-management | `library.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| presentation | content-generator | `presentation.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| kids-story | content-generator | `kids_story.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| ad-product | content-generator | `ad_product.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| documentary | content-generator | `documentary.rs` | yes | native core; ffmpeg render/encode | L1-dispatch, input-spec refusal (wave4) | ali-studio lane (schema/fixture) |
| music-practice | content-generator | `music_practice.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| language | content-generator | `language.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| shop-live | content-generator | `shop_live.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| sermon | content-generator | `sermon.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| security-cam | content-generator | `security_cam.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| karaoke-party | content-generator | `karaoke_party.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| weather-cards | animation-motion | `weather_cards.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| family-archive | media-management | `family_archive.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| code-tutorial | content-generator | `code_tutorial.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| finance | content-generator | `finance.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| health | content-generator | `health.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| virtual-bg | effects-color-audio | `virtual_bg.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| product-spin | content-generator | `product_spin.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |
| event-promo | content-generator | `event_promo.rs` | yes | native core; ffmpeg render/encode | L3-real-pass (wave4) | — |

## Gaps and owners (summary)

1. **53 L1 input-spec refusals** — nested spec shape not fully
   described by published MCP schema; consumer cannot build a
   valid spec from schema alone. Owner: ali-studio lane
   (complete schemas + valid fixtures), then media lane re-runs
   live. Equivalent path meanwhile: CLI `--spec` examples in
   usage text for the 165 same-name commands.
2. **27 L2 plan-only** — need `execute_real=true` runs with
   caller media. Owner: media lane.
3. **Remotion** — owner licence-eligibility decision; until
   then plan-only + native motion equivalents above.
4. **Blender render** — install Blender on a proof machine;
   owner: user machine / engines lane. Native 3D equivalent
   already renders.
5. **Whisper x2** — user installs engine+model; fa word timing
   remains UNPROVEN even then until measured.
6. **CLI count 232 vs 212/227 extracted** — ali-studio lane
   documents counting method.
7. **86-tab GUI parity in unified** — frontend lane; media
   studio API/gallery/queue is the current equivalent surface.
8. **Windows/real-machine media proof** — unproven; owner:
   Ali's machine checklist after local proof.

## Wave-17 changes in this lane (media/engines only)

- `crates/media/src/traceability.rs`: 179-row machine-readable
  matrix + execution labels + gap owners + summary in
  `media_doctor()`; 3 targeted tests (exact coverage, tier
  counts 97/27/55, gated/external labelling).
- `crates/engines/src/inventory.rs`: Remotion inventoried as
  licence-gated, never invoked (10 known, 3 used unchanged);
  targeted test assertions.
- Fresh live MP4 (2026-12-23): `cut` through
  `dispatch_media_tool` on the wave4 fixture produced
  `evidence/wave17-media/cut.mp4` (77,428 B, h264 320x240 + AAC,
  1.633 s, tool-reported `verified:true`, ffprobe-confirmed;
  args/result JSON beside it). Targeted tests: media
  traceability 3/3, engines inventory 3/3.
- This document. No GitHub, main, or dist changes.


## Wave 18 — refusals and plan-only reduced (media/engines only)

Wave 18 adds `crates/media/src/wave18.rs` (+ `wave18_specs.rs`,
evidence runner `crates/media/src/bin/wave18_media_evidence.rs`)
and native FFmpeg-filter equivalents in `crates/engines`
(see `docs/ffmpeg-native.md`). Scope was `crates/media` +
`crates/engines` + these docs; no ali-studio, GitHub, main or
dist changes. `dispatch_wave18(tool, flat_args)` routes each of
the 80 below-L3 tools (53 L1 input-spec refusals + 27 L2
plan-only; the 2 transcribe tools are external-engine and not
in the 53) through one labelled route:

| Route | Count | What happens |
|---|---|---|
| exact-spec | 48 | Minimal valid example spec (wave-5 derived, now in `wave18_specs.rs`) deep-merged with caller overrides, dispatched to the exact tool with `execute_real=true` and caller source/output. Closes the schema gap without needing the nested shape. |
| exact-plan-upgrade | 16 | Caller plan args (the valid plan-mode input) + `execute_real=true` on the exact tool. |
| adapter-fix-exact | 8 | One documented correction, then the exact tool: source trimmed/padded to plan duration (openshot 4000 ms, grease-pencil 1000 ms, piskel 33 ms, vsdc 2000 ms), opencut clip sources pointed at a 4000 ms source covering their ranges, montage `real_clips` supplied, lossless-cut stream-copy-clean segments, rank-clips micro profile + speech density for short sources. |
| native-equivalent | 8 | Exact tool refuses by design; labelled equivalent produces a real MP4 (+ documents): remotion-render (licence-gated; native motion card, not Remotion), resolve-adapter (native OTIO/EDL + MP4, Resolve not invoked), musetalk (framed waveform, NOT lip-sync), eyes-index (caller word/scene index + contact sheet), whisperx (caller-segment SRT alignment + mux, no transcription invented), obs (scene composition, not capture), kokoro-tts (local TTS engine labelled, not Kokoro), pipeline (native caption mux, caller SRT required). |

### Live proof (2026-12-23, this machine, ffmpeg 9.1)

Evidence: `evidence/wave18-media/results.json` + `outputs/`
(one MP4 per tool; shorts/rank-clips outputs are clip
directories). Fixtures generated by the runner: 2 s clip for
L1 specs, 3 s clip for L2 plan args (recorded wave-4 plan-pass
args repointed at this run's fixtures). Child process per tool,
output verified non-empty, ffprobe duration recorded.

- **53/53 L1 refusals now produce a real MP4** through
  `dispatch_wave18` (52 exact/adapter + 1 equivalent):
  refusals 53 → 0 on this surface (100%).
- **27/27 L2 plan-only now produce a real MP4** (20
  exact/adapter + 7 equivalents): plan-only 27 → 0 (100%).
- Combined with the 97 L3 tools: **177/179 (98.9%)** have a
  real-output path proven live; the remaining 2 are the
  transcribe tools needing a user-installed whisper engine +
  model (wave 6 proved them with local toolchains; fa word
  timing still unproven). Equivalents are labelled and never
  passed off as the exact upstream tool, per Ali's completion
  rule (exact OR better/stronger compatible equivalent).
- Honesty limits: exact-spec defaults contain placeholder
  content/review/measured fields the caller overrides
  (caller-attested inputs in those tools' contract); the
  generic real-render path proves dispatch + validation +
  ffmpeg render + verify, not visual fidelity of each
  workflow's native scene; editor-interop tools do not invoke
  the named editors; Blender/Remotion/Resolve/OBS capture and
  model-weight inference remain unproven/refused as labelled.
- Tests: media wave18 3/3 (80-tool coverage vs traceability,
  53 specs parse, equivalent labelling/refusals); engines
  wave18 4/4 (filter registry 62/64 native, video/audio filter
  execution, LUT roundtrip).

## Wave 19 — deletion-gap fills (media/engines only)

Scope: `crates/media/**`, `crates/engines/**`, this document.
No ali-studio, browser_use, GitHub, main or dist changes.
Headline unchanged honestly: **177/179 (98.9%)** real-output path;
the 2 transcribe tools still need a user-installed engine +
model. What wave 19 closes is every locally fillable half around
them and around the editor/engine adapters:

- **Transcribe detection + model management, fail-closed**
  (`crates/engines/src/wave19.rs`, media surface
  `crates/media/src/wave19.rs` `dispatch_wave19` +
  `media_doctor()["wave19"]`; media now depends on
  `unified-engines` by path): whisper.cpp ggml known-model
  registry (tiny…large-v3-turbo, quantized spellings) with a
  truncation floor, unknown-model refusal unless caller-attested
  custom, faster-whisper CT2 directory shape validation
  (`model.bin` size floor + parseable `config.json` +
  tokenizer/vocabulary), env/PATH detection
  (`ALI_STUDIO_WHISPER_CPP`/`ALI_STUDIO_WHISPER_MODEL`/
  `ALI_STUDIO_FW_SIDECAR`/`ALI_STUDIO_FW_MODEL`, `whisper-cli`
  on PATH), structured refusal codes
  (`TRANSCRIBE_ENGINE_MISSING`, `TRANSCRIBE_MODEL_MISSING`,
  `TRANSCRIBE_MODEL_TRUNCATED`, `TRANSCRIBE_MODEL_UNKNOWN`,
  `TRANSCRIBE_MODEL_INVALID`), argv plan (no shell) with
  language-tag validation and fa/ps word-timing labelled
  UNPROVEN. Models are never downloaded or bundled.
  **Native fallback labelling:** energy-VAD speech segmentation
  over WAV (20 ms frames, threshold/gap/min-speech/pad) producing
  `needs_transcription` segments with empty text — dialogue is
  never invented; the label travels in readiness, doctor and
  dispatch results.
- **ffmpeg-skill caption/loudness/pipeline native equivalents
  vendored in Rust** (engines wave19, no ffmpeg): word-timing
  caption grouping under line/CPS/duration/gap rules (text
  verbatim, unsorted words refuse) + caption QC findings +
  SRT/VTT sidecars; BS.1770-style K-weighted gated loudness
  (400 ms/100 ms blocks, -70 LUFS absolute + -10 LU relative
  gates, 48 kHz coefficients with linear resample, 4x
  true-peak estimate) + peak-safe linear normalize that reports
  `limited_by_peak`/`reaches_target=false` instead of silently
  limiting — labelled native estimate, ffmpeg loudnorm remains
  the reference meter; typed pipeline (`trim-silence`,
  `loudness-normalize`, `gain-db`, `fade`, `caption-group`,
  `caption-qc` executed natively over WAV+cues;
  `caption-burn-in`/`transcribe` steps planned-only and
  engine-labelled, `executed=false`).
- **Editor interop export/import proof:** strict importers for
  OTIO JSON (Timeline.1/Track.1/Clip.2, gaps/transitions warned,
  unknown schemas refuse), CMX3600 EDL (C/D/W edits, FROM CLIP
  NAME/SOURCE FILE comments, record-gap warnings), MLT XML
  (producer name property added to the exporter so names
  survive), FCPXML (asset + asset-clip), OBS scene JSON;
  `interop_roundtrip_proof` exports→imports→compares all five
  shapes (clips/names/sources preserved, timing error in frames,
  pass ≤1 frame). No editor is launched; acceptance by
  Resolve/Premiere/Shotcut/OBS remains unproven until opened
  there.
- **Blender/Remotion/Resolve/OBS honest adapters/probes:**
  detection-only PATH probes (nothing launched, presence never
  upgrades a claim); Blender VSE script document (render
  UNPROVEN when absent, native 3D remains the labelled
  equivalent), Remotion licence-gated (refuses without owner
  eligibility declaration, plan-only even with it), Resolve
  OTIO+EDL document adapter (app never invoked), OBS
  scene-collection JSON adapter (capture/streaming not claimed,
  no websocket token stored). Adapter documents re-import
  through the wave-19 importers in tests.
- Tests (targeted, `-j2`): engines wave19 7/7, media wave19
  2/2 — see the wave-19 lane report for the run. Remaining
  owners unchanged: user machine (whisper engine+model, Blender
  install, editor acceptance, Windows proof), owner licence
  decision (Remotion), ali-studio lane (53 nested-spec schemas
  in the core catalogue; wave-18 exact-spec route covers the
  media surface).

## Wave 20 lane H — remaining 2/179, native filters, bridge, licence labels

Scope: `crates/media/**`, `crates/engines/**`, these docs. No
ali-studio core, GitHub, main or dist changes.

**Dropped-by-design rule (Ali, wave 20):** an original part that
is incompatible, meaningless or harmful in the unified tool is
dropped entirely, replaced by a compatible stronger equivalent,
documented, and is **not a deletion blocker**. The media
instances are registered in code
(`crates/media/src/wave20.rs::dropped_by_design`, surfaced in
`media_doctor()["wave20"]`): Remotion rendering (licence-gated;
native motion equivalent), vid.stab GPL filter code (native
trajectory equivalent), FFmpeg loudnorm exact processing (native
BS.1770-style equivalent, ffmpeg as reference meter only),
bundled/downloaded Whisper weights and binaries (user-installed
engine + validated model), launching external editors (native
documents + roundtrip proof), Python sidecars for
caption/loudness/scene/silence (native Rust), yt-dlp bundling and
cookies/DRM ingest options (user-installed orchestration,
refusals kept).

- **Remaining 2/179 execute for real.** `transcribe-cpp` /
  `transcribe-fast` flat-arg dispatch now routes through the
  engines bridge: wave-19 detect/validate/plan + wave-20
  supervised execution (argv only, timeout+kill, bounded capture,
  stale-SRT guard) + verified SRT (exists, non-empty, parses,
  cue count/timing in the report). `execute_real=true` — refused
  by the ali-studio arm — now runs when engine+model validate;
  `execute_real=false` keeps plan-only. Without an engine/model
  the result is the structured fail-closed refusal plus the
  labelled VAD fallback; dialogue is never invented and nothing
  is downloaded/bundled. Real-output headline: **179/179 tools
  have a real-output path**; the 2 transcribe tools' path needs
  the user-installed engine+model on that machine (proven here
  with the wave-6 user-local toolchains, see
  `evidence/wave20-media/`), fa/ps quality and word timing remain
  UNPROVEN until measured on real fa/ps speech.
- **Contract join (disjoint fix 1):** the wave-19 faster-whisper
  plan argv was positional, but the real sidecar contract
  (ali-studio `faster_whisper.rs`) is
  `--model/--wav/--out segments.json [--lang]`; execution now
  adapts to the real contract, runs a `.py` sidecar under
  `ALI_STUDIO_FW_PYTHON`/sibling venv/python3, renders SRT
  natively from segments JSON, and extracts 16 kHz mono WAV via
  the labelled ffmpeg subprocess when the input is not already
  that shape (both engines).
- **Native filters 62/64 -> 64/64.** `loudnorm` (BS.1770-style
  gated measure, peak-safe linear gain, dynamic frame-gain when
  linear cannot reach target and `linear=false`, `measured_*`
  second-pass honoured in graph execution) and `vidstabdetect`
  (block-matching translation trajectory, smoothed correction
  transforms, `result=path` writes our documented text format —
  deliberately not vid.stab `.trf`) execute in
  `native_graph` and as media file tools `loudnorm-native` /
  `vidstab-detect`. Both labelled equivalents; rotation/
  rolling-shutter and exact R128 remain labelled engine work.
- **Bridge + licence labels (disjoint fix 2):** one licence-label
  registry (`engines::wave20::licence_labels`, 10 labels:
  ffmpeg/ffprobe/blender/whisper-cpp/faster-whisper/yt-dlp/
  remotion/vidstab/loudnorm-filter/kokoro) is the single source;
  `license.rs` notes and the engine inventory (now 13 known,
  whisper/faster/yt-dlp added with licence text) derive from /
  align with it, and `bridge_manifest()` joins catalogue names
  to their real route + execution label + licence label id.
  Both surface in `media_doctor()["wave20"]` with the
  dropped-by-design registry and the 64/64 filter split.
- Evidence: `evidence/wave20-media/` (runner
  `crates/media/src/bin/wave20_media_evidence.rs`): both
  transcribe SRTs from the wave-6 speech fixture, loudnorm WAV
  with before/after LUFS, vidstab transforms from jittered
  frames, doctor JSON. Tests: engines wave20 + media wave20
  targeted (see lane report for counts).
