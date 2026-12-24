# Media pipeline patterns — research lane R4

Date: 2026-12-21 · Scope: media section (Ali Studio core, 179 tools, 172 live-run).
Rule applied throughout: **patterns are borrowed, code is ours** — native Rust
implementation, orchestrating local binaries only where that is already the
established pattern (ffmpeg/ffprobe today). No source copied from any project
below; licence notes decide what may be bundled, invoked, or only imitated.

## Baseline: where the gaps actually are

The catalogue is broad (editing pipelines, animation, editor interop, domain
generators). The proven holes are specific:

- **7 blocked tools** (`crates/media/MEDIA-LIVE-RESULTS.md`): `caption`,
  `loudness`, `scene-detect`, `silence-trim` depend on external Python
  scripts/venvs; `transcribe-cpp` needs a `whisper-cli` binary that is not
  provisioned; `transcribe-fast` needs a faster-whisper sidecar;
  `remotion-render` is licence-gated on an owner declaration.
- **No ingest**: nothing downloads or imports web media (no yt-dlp-style tool).
- **No translation/dubbing**: transcription and TTS exist, but no subtitle
  translation, no dub pipeline joining them.
- **OTIO is export-only** (`export-otio`); no import/round-trip.
- Analysis is thin: no structured QC suite (black/freeze/crop/interlace),
  no proxy/relink workflow, no contact-sheet/storyboard from scene keyframes.

## Licence map (per project)

| Project | Licence | Consequence for us |
|---|---|---|
| FFmpeg | LGPL-2.1+ core; GPL-2+ if built `--enable-gpl` (libx264, some filters: `ebur128`, `hqdn3d`, `yadif`, `cropdetect`, `blackframe`, `delogo`, `geq`, …); `--enable-nonfree` builds are unredistributable | Keep invoking the user's/system ffmpeg as a subprocess (current pattern). Probe build flavour (`ffmpeg -L`, `-buildconf`, `-filters`) in doctor; never assume a GPL-only filter exists; never bundle a nonfree build. |
| Remotion | Source-available, **not** open source: free for individuals, teams ≤3 people, non-profits, evaluation; Company License above that ($25/seat/mo creators, $0.01/render automators, $100/mo min) | Do not make it a default path. Keep the existing eligibility gate; build the licence-safe renderer below instead. |
| Revideo | MIT (Motion Canvas fork; headless render API, WebCodecs + ffmpeg) | Pattern is safe to imitate; maintenance risk (small team, sparse commits) — do not depend on it as a runtime. |
| Motion Canvas | MIT | Imitate generator-style scene sequencing; editor-centric, not a server renderer. |
| HyperFrames | Apache-2.0 | Already a tool; HTML/GSAP timing contract is licence-safe. |
| Editly / Manim | MIT | Declarative JSON edit spec (Editly) is a good spec-shape reference. |
| whisper.cpp | MIT (code **and** Whisper weights) | Safest STT to provision: single native binary, CPU-first, quantized ggml models. |
| faster-whisper / CTranslate2 | MIT | Fine, but Python sidecar — the thing that already blocks us. Prefer whisper.cpp. |
| Silero VAD | MIT | Tiny VAD for chunking/diarization-lite; ONNX or ggml port. |
| Piper | Old rhasspy/piper MIT; current piper1-gpl is **GPL-3.0**; espeak-ng phonemizer GPL-3.0; **each voice** carries its training-data licence (some non-commercial) | Invoke as external binary only, ship a voice-licence registry, default to commercially-cleared voices. |
| Kokoro-82M | Apache-2.0 (code and weights) | Already integrated (`kokoro-tts`); the licence-clean TTS default. |
| Coqui TTS / XTTS-v2 | Toolkit MPL-2.0, but XTTS weights under Coqui Public Model License — **non-commercial** | Exclude from defaults; at most an explicitly-labelled personal-use opt-in. Same caution: Fish Speech (CC-BY-NC-SA). |
| stable-diffusion.cpp | MIT engine; model weights vary — SD1.5/SDXL family CreativeML OpenRAIL-M / OpenRAIL++-M (use restrictions propagate to outputs), some newer models non-commercial | Orchestrate `sd` binary; per-model licence gate in a registry before download/use; never bundle weights silently. |
| OpenTimelineIO | Apache-2.0 (core + official adapters) | Safe to implement native read/write of the JSON schema ourselves; adapters (FCPXML/AAF/EDL) are separate packages. |
| MLT | LGPL-2.1 core, GPL-2/3 parts depending on modules | Generate/consume MLT XML (`melt`) as interchange for Shotcut/Kdenlive; do not link. |
| GStreamer | LGPL-2.1+ core/base/good; bad = quality caveats, ugly = licence/patent caveats; gst-plugins-rs mostly MPL | Only worth it for live capture/streaming (RTSP/WebRTC/PipeWire) via `gst-launch-1.0` subprocess if present; offline rendering stays ffmpeg. |
| yt-dlp | Unlicense (source); PyInstaller release binaries are GPLv3+ combined works | Orchestrate a user-installed binary; do not bundle the standalone exe without GPL compliance. Content legality is the user's: own/licensed/CC material, no DRM circumvention (yt-dlp itself refuses DRM-only services). |
| PySceneDetect | BSD-3-Clause | Algorithms (adaptive/content/threshold detectors) are safe to reimplement in Rust over ffmpeg scores. |
| Argos Translate / OPUS-MT | Argos MIT; OPUS-MT models CC-BY-4.0 or Apache-2.0 per pair (check each) | Licence-safe offline subtitle translation default. |
| NLLB-200 | CC-BY-NC-4.0 — **non-commercial** | Exclude from commercial defaults despite best low-resource coverage (fa/ps). MADLAD-400 (Apache-2.0) / M2M100 (MIT) are the permissive many-to-many fallbacks. |

## Patterns worth extracting, by area

### FFmpeg filtergraph
- **Typed graph builder in Rust**: nodes with labelled pads (`[0:v]…[vout]`),
  automatic `split`/`asplit` fan-out, escaping handled once, and a capability
  probe (`-filters`, `-encoders`, `-hwaccels`) cached per binary — the doctor
  already checks required filters; extend it to a full capability matrix so
  tools degrade honestly on LGPL-only builds.
- **Single-pass composition**: trim+scale+overlay+xfade+ass+loudnorm in one
  graph instead of temp-file chains (faster, one encode generation).
  `xfade`/`acrossfade` chains need cumulative offset arithmetic — compute in
  Rust from probed durations, quantised to frame boundaries.
- **Audio ducking**: `sidechaincompress` with the voice track as key —
  the standard music-under-narration pattern, missing as a first-class op.
- **Analysis-then-act**: detector filters (`silencedetect`, `blackdetect`,
  `freezedetect`, `cropdetect`, `idet`, `astats`, `signalstats`, `scdet`)
  emit `lavfi.*` metadata / stderr lines; parse into structured JSON, then a
  second pass acts. This one pattern natively replaces three Python-blocked
  tools and adds a QC suite.
- Stream-copy fast paths where legal (lossless-cut exists); `-progress pipe:`
  parsing for real progress instead of stderr scraping.

### Programmatic video (Remotion alternatives)
The transferable insight is not React — it is **frame as pure function of
time**: `frame(t) -> raster`, deterministic, seekable, parallelisable across
frame ranges, piped as rawvideo into ffmpeg. Licence-safe shapes: Revideo
(generator scenes on canvas), Motion Canvas (same, editor-first), HyperFrames
(HTML/CSS/GSAP, already present), Editly (declarative JSON spec over ffmpeg).
Native version: our own scene-spec (JSON) + Rust rasteriser for
text/shapes/images with easing functions, rendered frame-parallel. That
removes the Remotion eligibility gate for the common cases (titles, captions
burn-in, data-viz, promos) without any headless browser.

### Speech: whisper.cpp, Piper/Coqui
- Provision `whisper-cli` + a **model manager** (download on first use,
  checksum, size/licence shown, ggml tiny→large-v3-turbo; fa/ps need
  small/medium minimum). Word-level timestamps via DTW (`--dtw`) unlock
  karaoke captions and transcript-edit precision.
- VAD-chunk long audio (Silero or whisper.cpp's built-in VAD) before
  transcription: fewer hallucinations on silence, parallel chunks, natural
  cue boundaries.
- TTS ladder: Kokoro (Apache, default) → Piper external binary with
  voice-licence registry (fast, many languages, CPU) → XTTS only as labelled
  non-commercial opt-in. Sentence-chunk + concat with loudness-matched joins.

### Stable-diffusion local pipelines
Orchestrate stable-diffusion.cpp (`sd` CLI): txt2img, img2img, inpaint,
ControlNet (canny/depth/pose), LoRA, seed-pinned reproducibility, job queue
with VRAM/RAM fit check before download. High-value media uses: thumbnails,
B-roll stills, background plates for green-screen/virtual-bg, storyboard
frames. Every model entry carries its licence (OpenRAIL restrictions, NC
flags) and the tool refuses NC models in commercial mode. Outputs get
provenance metadata (model, seed, prompt) embedded.

### OpenTimelineIO / MLT / GStreamer
- **OTIO import** completes the loop: parse Timeline/Stack/Track/Clip/Gap/
  Transition/Marker with RationalTime (already native), map to our project
  model, re-export losslessly for the editorial subset; effects ride as
  metadata. Add CMX3600 EDL and FCPXML writers natively (plain text formats).
- **MLT XML** export/import gives Shotcut/Kdenlive round-trip beyond the
  current adapters; `melt` as optional external renderer.
- **GStreamer** only for what ffmpeg does badly: live sources, low-latency
  RTSP/WebRTC, PipeWire capture — a `gst-launch` pipeline-string tool behind
  presence detection, not a second render engine.

### yt-dlp patterns
Format-selection DSL with sort preferences (`-f`, `-S`), `--download-archive`
idempotency, info-JSON as structured metadata, chapters → split/clip,
subtitle+thumbnail embedding, SponsorBlock segment marking, output templates,
partial downloads (`--download-sections`). Native tool: `ingest` orchestrating
user-installed yt-dlp, feeding straight into probe/scene/caption pipelines,
with rights labelling (own/CC/licensed) recorded per item.

### Subtitle / translation pipeline
Cue engineering is the product: reflow to ≤2 lines × 42 chars, max CPS
reading-speed, min/max cue duration, gap enforcement, ASS styling with
RTL-aware shaping for fa/ps/ar, karaoke word-highlight from DTW timestamps.
Translation: Argos/OPUS-MT offline default (per-pair licence check),
MADLAD/M2M100 fallback, NLLB excluded from commercial defaults. **Dubbing**
joins existing parts: transcribe → translate → TTS per cue → `atempo` fit to
cue window → sidechain-duck original → loudnorm. This is the single biggest
new end-to-end capability the current parts already almost support.

### Loudness normalization
Two-pass `loudnorm`: pass 1 measures (`measured_I/TP/LRA/thresh`), pass 2
applies with `linear=true`, falling back to dynamic when linear would clip.
Presets: −14 LUFS (YouTube/Spotify), −16 (podcast), −23 (EBU R128 broadcast),
true-peak ceiling −1/−2 dBTP. Report before/after integrated loudness, LRA,
true peak. Pure ffmpeg orchestration — replaces the blocked Python
`loudness.py` outright. (Note `ebur128` filter is GPL-only in some builds;
`loudnorm` is the portable path.)

### Scene detection
`scdet` gives a per-frame score (`lavfi.scd.score`, threshold ~10 default) and
`select='gt(scene,0.4)'` a 0–1 score; neither has adaptive windowing.
Reimplement PySceneDetect's ideas natively over the score stream: rolling-
average adaptive threshold (robust to camera motion), content threshold for
hard cuts, black-frame threshold for fades, `min_scene_len` merging, then
export scene list as JSON/CSV/EDL/OTIO/chapters + keyframe contact sheet.
Replaces the blocked Python venv and feeds montage/rank-clips/thumbnail.

## Ranked missing capabilities (value / effort)

Effort: S = days, M = 1–2 weeks, L = multi-week. Value 1–5.

| # | Capability | Value | Effort | Native implementation sketch |
|---|---|---|---|---|
| 1 | Unblock 4 Python-gated tools natively: two-pass loudness, scene-detect (scdet + adaptive), silence-trim (silencedetect→cut list), caption (ASS generate/burn/mux) | 5 | S–M | Analysis-then-act pattern; pure ffmpeg orchestration + Rust parsers. Turns 172/179 into 176/179 with no new dependency. |
| 2 | Typed filtergraph compiler + capability matrix | 5 | M | Rust graph builder, pad labels, escaping, build-flavour probe; every render tool gets single-pass, ducking, xfade chains for free. Foundation for 1, 5, 9. |
| 3 | whisper.cpp provisioning + model manager + DTW word timestamps + VAD chunking | 5 | M | Download-on-first-use with checksum/licence card; unblocks `transcribe-cpp`; word timing feeds karaoke/transcript-edit. |
| 4 | `ingest` (yt-dlp orchestration) | 5 | S–M | Format sort presets, archive file, chapters/subs/thumbnail, rights label; pipeline entry point that does not exist today. |
| 5 | Subtitle translation + dubbing pipeline | 5 | M–L | Cue reflow/CPS engine, Argos/OPUS-MT (licence-checked), Kokoro/Piper TTS, atempo fit, ducking, loudnorm. fa/ps-first. |
| 6 | Licence-safe programmatic renderer (frame-as-function) | 4 | M (MVP) | Own scene-spec JSON + Rust rasteriser + rawvideo pipe to ffmpeg, frame-parallel. Removes Remotion gate for titles/promos/dataviz. |
| 7 | OTIO import + EDL/FCPXML writers; MLT XML interchange | 4 | M | Native serde models over RationalTime; editorial-subset round-trip tests. |
| 8 | Structured QC/analysis suite + autocrop + deinterlace decision | 4 | S | black/freeze/crop/idet/astats/signalstats → one JSON report; actions wired to repair/restore. |
| 9 | Proxy + relink workflow; scene contact-sheet/storyboard; thumbnail candidates | 4 | S–M | Low-res proxies with timecode-preserving relink; keyframes from #1 scene list. |
| 10 | Local diffusion pipeline via stable-diffusion.cpp | 4 | M | Job queue, seed/provenance, ControlNet/inpaint, per-model licence gate; thumbnails/B-roll/plates. |
| 11 | HLS/DASH ladder packaging + chapters/metadata embedding | 3 | S–M | ffmpeg HLS/DASH muxers, per-rendition loudness, ffmetadata chapters. |
| 12 | Beat/onset detection + diarization-lite (VAD turns) | 3 | M | Energy/onset analysis in Rust over decoded PCM; speaker turns from VAD + embeddings later. Feeds montage/karaoke-party/interview. |
| 13 | Stabilize/denoise/upscale orchestration | 3 | S | `deshake` (portable) vs `vidstab` (GPL-build-dependent — probe first); `afftdn`/`nlmeans` denoise presets. |
| 14 | Live capture/streaming via GStreamer subprocess | 3 | M–L | RTSP/WebRTC/PipeWire `gst-launch` pipelines behind presence detection; only if live-stream tool needs real sources. |

## Do-not-adopt list

- Remotion as a default (source-available; headcount licence) — keep gated.
- XTTS-v2 / Fish Speech / NLLB-200 in commercial defaults (non-commercial
  weights) — labelled opt-in only, never bundled silently.
- Bundling yt-dlp standalone binaries (GPLv3+ combined work) or nonfree
  ffmpeg builds; linking MLT/GStreamer instead of subprocess/XML interchange.
- Piper voices without checking the per-voice training-data licence;
  GPL-3 piper1-gpl/espeak-ng linked or bundled without compliance.
- Any model download without a licence card + checksum shown first
  (whisper, diffusion, TTS, translation alike).

## Sources

- FFmpeg licence: https://ffmpeg.org/doxygen/9.1/md_LICENSE.html
- Remotion licence FAQ / pricing: https://www.remotion.dev/docs/license/faq ·
  https://www.remotion.dev/docs/license/pricing
- Revideo vs Remotion (MIT, maintenance): https://www.fluos.io/blog/revideo-vs-remotion
- Remotion alternatives compared: https://snapcn.dev/remotion-alternatives ·
  https://ultrafast.mov/alternatives/remotion/
- Voice stack licences (whisper.cpp, Piper GPL/voices, XTTS CPML, Kokoro):
  https://www.ailabaustralia.com/tools/best-open-source-voice-ai-tools ·
  https://d-central.tech/local-voice-ai-models/
- stable-diffusion.cpp (MIT) + model licences:
  https://github.com/leejet/stable-diffusion.cpp ·
  https://huggingface.co/darkmaniac7/TokForge-DreamShaper-LCM-GGUF-q4
- OpenTimelineIO (Apache-2.0): https://github.com/AcademySoftwareFoundation/OpenTimelineIO
- MLT licence: https://en.wikipedia.org/wiki/Media_Lovin%27_Toolkit
- GStreamer plugin sets/licences:
  https://mediacoding.dev/library/the-gstreamer-plugin-sets-explained-base-good-bad-ugly-and-rs
- yt-dlp (Unlicense source, GPLv3+ binaries, patterns):
  https://grasppy.com/radar/repo/yt-dlp/yt-dlp/
- PySceneDetect (BSD-3, detectors) + ffmpeg scene scores:
  https://github.com/willhs/lossy/blob/HEAD/docs/research/0001-shot-detection/research.md
- Translation model licences (Argos/OPUS/NLLB/MADLAD):
  https://github.com/bevry-vibes/translation-comparison-en-id/blob/HEAD/docs/model-survey.md
- ffmpeg detector-filter pattern: https://skillmd.com/skills/damionrashford/ffmpeg-detect
