# Video studio depth -- wave 13, lane F

Local only, version v0.1. Builds on `docs/studio-wave12.md` (same
ownership: `crates/media/**`; HTTP wiring stays the integration
lane's job, shapes below are the contract). FFmpeg/libass/flite are
engines, labelled as such; everything else is native Rust. Blender
is not installed on this machine and is not used or claimed.

## What was added

| Area | Module | Summary |
|---|---|---|
| Templates 16 -> 22 | `studio_render.rs` | New: real-estate, fitness-workout, kids-lesson, weather-update, review-testimonial, event-countdown. Suggested caption styles include the new karaoke-pop / large-accessible / serif-elegant where they fit. |
| Presets 7 -> 10 | `studio_render.rs` | `story-720` (720x1280), `square-540` draft (540x540, 24 fps), `wide-854` (854x480 low-bandwidth). |
| Caption styles 8 -> 11 | `studio_subtitle.rs` | karaoke-pop (word-by-word ASS `\k` timing, spoken words sweep grey -> white), neon-glow, serif-elegant. `CaptionStyle.karaoke` is serde-defaulted; old style JSON loads. |
| Caption timing quality | `studio_subtitle.rs` | Cue durations weighted by spoken length (sentence/clause punctuation earns pause time), minimum-duration rebalancing inside a scene (no flash cues, scene boundaries exact), `cue_quality` report (mean/max chars-per-second, flash cues, gaps, good/fair/poor grade), `polish_cues` for imported cues (merge flashes, extend into gaps), and frame-aware splitting of burned cues so large shorts fonts never wrap to a wall of text (soft SRT keeps full cues). |
| Music mixing / ducking | `studio_native.rs`, `studio_render.rs` | Three native synthesized chord-pad beds (calm-pad, bright-pad, deep-pad -- labelled synthesized pads, not recorded music) plus sourced Music tracks (previously refused): WAV read natively, other formats decoded by ffmpeg (labelled). Smoothed sidechain ducking (10 ms voice-RMS windows, fast attack / slow release so music does not pump), loop-with-crossfade, start offset, per-track gain, end fades, soft clip. `RenderOptions.music_bed_id/music_gain_db/duck_db`; `RenderReport.music_label/music_duck/cue_quality`. Sourced voiceover/effects still refused, never dropped. |
| Thumbnail / poster | `studio_poster.rs` (new) | Candidate frames across the video scored natively (brightness fit, contrast, saturation, sharpness; dark/blown penalties), best frame rendered to 3 variants (wide-1280, vertical-720, square-1080) with optional title overlay; template posters from the native palette gradient. Frame extraction/crop/title text are ffmpeg engine work, labelled in the report. |
| Batch reliability | `studio_render.rs`, `studio_poster.rs` | `preflight_render` / `preflight_batch`: every late failure (unknown preset/style/bed, missing visual/music files, sourced non-music tracks, bad output, read-only dir, missing ffmpeg, poor caption grade) reported up front before a queue slot or ffmpeg run is spent. `verify_output`: a render only counts done when ffprobe shows video + audio (+ subtitle track when expected) at a sane duration/size. |
| API shapes | `studio_api.rs` | `music_beds_response`, `poster_variants_response`, `poster_request`, `preflight_request`. |

## Caption timing rules (wave 13)

- Minimum cue on-screen time 0.9 s; reading-speed ceiling
  20 chars/sec in the quality grade. These follow common subtitle
  guidance (roughly 0.83-1 s minimum, 17-21 CPS for adult
  audiences); they are our own constants, no external code or
  assets adopted.
- Karaoke word timing uses the same spoken-weight model as cue
  timing, so long/paused words hold the highlight longer.
- Burned-cue splitting estimates characters per line from the
  style's real font size at the render frame; each burned cue fits
  two lines. The soft subtitle track keeps the original cues.

## Endpoints for the frontend lane (additions)

| Route | Handler (`studio_api`) | Notes |
|---|---|---|
| `GET /admin/studio/music-beds` | `music_beds_response` | 3 native beds with honest labels |
| `GET /admin/studio/poster-variants` | `poster_variants_response` | 3 poster sizes |
| `POST /admin/studio/posters` | `poster_request` | `{video_path, out_dir, stem, title, variants, candidates}`; stem path traversal refused |
| `POST /admin/studio/preflight` | `preflight_request` | `{template_id, script, preset_id, output_path, caption_style_id, music_bed_id, music_gain_db, duck_db}`; renders nothing |

Existing job/queue shapes are unchanged; music options are render
options today and are not yet carried by queue jobs (see limits).

## Native vs engine-driven (wave-13 additions)

| Operation | Native Rust | Engine |
|---|---|---|
| Template/preset metadata, gallery | yes | -- |
| Weighted cue timing, quality grade, polish, frame splitting, karaoke `\k` generation | yes `studio_subtitle` | libass rasterises burned captions |
| Music-bed synthesis (chord pads), loop/crossfade, sidechain ducking mix, WAV read | yes `studio_native` | ffmpeg decodes non-WAV user music; AAC encode in final mux |
| Poster candidate scoring/selection, title wrapping, template gradient | yes `studio_poster`/`studio_native` | ffmpeg frame extraction, crop/scale, title text |
| Preflight checks, output-verification decisions | yes | ffprobe supplies stream facts |
| Video/audio encode, concat, soft-subtitle mux, speech | -- | ffmpeg libx264/AAC/mov_text; flite speech |

Licence notes: no external code, fonts, music or assets were
adopted. Music beds are original synthesized chord progressions
generated by our own code (no samples). Caption timing constants
are generic industry guidance values, not copied material. The
serif style names DejaVu Serif (already the system font family in
use; libass resolves it at render time).

## Evidence

`evidence/studio-wave13/` (runner:
`crates/media/src/bin/studio_wave13_evidence.rs`): one new real
short vertical video end to end at the small draft preset (new
fitness-workout template, karaoke-pop burned captions + soft track,
native bright-pad bed ducked under flite speech), preflight,
cue-quality, verification, ffprobe, frame check, posters from
scored candidates, gallery + previews for the six new templates.
A copy of the video, sidecars and vertical poster is in
`live-proof-media/wave13/`. See `evidence/studio-wave13/RESULTS.md`
for the measured numbers.

## Capability count

Before -> after (wave 12 -> wave 13): templates 16 -> 22,
presets 7 -> 10, caption styles 8 -> 11, music beds 0 -> 3
(+ sourced music mixing, previously refused), poster variants
0 -> 3, media-crate tests 70 -> 80 (79 run + 1 ignored live
render; see RESULTS/report for the exact run).

## Unproven / limits

- Karaoke-pop is burned and frame-checked in the evidence video;
  neon-glow and serif-elegant are verified at ASS level, not each
  burned into a video.
- Music beds are simple synthesized pads; they are background
  filler, not a replacement for a licensed track. Sourced-music
  mixing is unit/preflight-tested; the evidence render uses a
  native bed, not a user file.
- Poster candidate scoring cannot see burned-in captions or title
  cards; a chosen frame may contain them (the evidence poster
  does). Scoring prefers bright, colourful, detailed frames.
- Queue jobs do not yet carry music/poster options; the render
  options and API shapes exist for the integration lane to wire.
- Ducking envelope is RMS-window based, not a mastering-grade
  compressor; no loudness (LUFS) normalisation of the final mix.
- Piper/espeak-ng, Windows, and Blender remain unproven as in
  wave 12 (not installed here).
