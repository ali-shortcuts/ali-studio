# Ali Studio 0.1.0 — Quickstart

> Full documentation index and current counts: [INDEX-EN.md](INDEX-EN.md) — 50 GUI tabs (Home + 49 in Edit/Color/Audio/Shapes/Social/Tools/Settings), tool search, favourites/recent, Ctrl+K command palette.

Ali Studio is a native Rust video tool: an egui GUI plus a CLI in one
package. Media work runs locally through **ffmpeg/ffprobe**. Labels are
honest: **[REAL]** renders and verifies output with ffprobe; **[PLAN]**
produces a plan only.

## 1. Install (Windows 10/11, 64-bit)

No installer. Unzip anywhere (e.g. `C:\AliStudio\`) and keep all files
together: `ali-studio-ui.exe` (GUI), `ali-studio.exe` (CLI + MCP),
`libunwind.dll` (required runtime), `README-WINDOWS.md`.

ffmpeg/ffprobe are **not bundled** and are required — without them the
GUI opens but probe/cut/render/export fail with `missing_tool`:

```powershell
winget install Gyan.FFmpeg
```

Close and reopen PowerShell so PATH refreshes (or add ffmpeg's `bin`
folder to PATH manually, or copy `ffmpeg.exe`/`ffprobe.exe` next to
Ali Studio). Then verify:

```powershell
ffmpeg -version
.\ali-studio.exe doctor
.\ali-studio.exe help
```

`doctor` exits 0 only when ffmpeg/ffprobe are found. Exit codes
everywhere: 0 ok, 1 usage error, 2 failure/refusal — never fake success.

**SmartScreen:** the binaries are unsigned, so Windows will likely show
"Windows protected your PC". If you trust the source of the zip:
**More info → Run anyway**. Honest note: this package is cross-built on
Linux and has not yet been run-tested on real Windows.

## 2. First project

GUI:

```powershell
.\ali-studio-ui.exe
# or: .\ali-studio.exe ui
```

Import media (multi-file or drag-and-drop; each file is ffprobe-measured
with a thumbnail) → Add to timeline (2 video tracks, 2nd as PiP; 2 audio
tracks; speed 0.1–10×; wipe/slide/fade/dissolve) → preview → save with
Ctrl+S as `.aliproject` (Ctrl+O opens; autosave recovery prompt on
launch). Shortcuts: Space play/pause, S split, Delete ripple-delete,
arrows frame-step, M marker, Ctrl+Z/Y undo/redo.

CLI equivalents:

```powershell
.\ali-studio.exe inspect video.mp4
.\ali-studio.exe cut video.mp4 --from 2 --to 7 --out clip.mp4
.\ali-studio.exe export video.mp4 --preset reels --out reel.mp4
.\ali-studio.exe verify clip.mp4 --expect 5
```

`cut` re-encodes frame-accurately by default; `--copy` is faster but
snaps to keyframes. Inputs are never overwritten.

## 3. The smart pipeline

One pipeline runs for real: **probe → scene → silence → caption (from
your SRT) → loudness → export → verify** (output re-measured with
ffprobe). Scene cuts are candidates, never forced; captions are never
invented.

```powershell
.\ali-studio.exe pipeline spec.json
```

Set `"execute_real": true` in the spec to render; without it you get the
stage plan. Cancel works at stage boundaries.

## 4. Shapes: 73 real, 9 plan-only

82 workflow "shapes" (native Rust re-expressions of known video tools,
not ports of their code). 72 render real media with
`"execute_real": true` plus your media — clips, animation frames,
editor timelines, motion, karaoke captions from your word timings,
validated effects (eq/hue/blur/sharpen/vignette/chromakey/zoom/fades,
keyframed variants, audio FX), xfade transitions. Each of the first 72 was
individually demoed with a verified render.

9 are plan-only and refuse `execute_real` with a named blocker:
`transcribe-fast`, `transcribe-cpp`, `whisperx`, `kokoro-tts`,
`eyes-index` (model weights not downloaded), `musetalk` (consent +
weights), `openvideogen` (generation),
`remotion-render` (licence gate), `resolve-adapter` (external Resolve
app). There is no face detector — face-track crop uses boxes you supply.
The DaVinci shape is a labelled ffmpeg approximation, not a Resolve
grade. Browse all 82 in the GUI Shapes tab ([REAL]/[PLAN] badges).

## 5. Export presets

| Preset | Output |
|---|---|
| `reels` / `shorts` / `tiktok` | 1080×1920 |
| `youtube` | 1920×1080 |
| `square` | 1080×1080 |
| `portrait` | 1080×1350 |
| `gif` | 640×360 @ 15 fps |
| `webp` | 640×360 @ 15 fps animated WebP |
| `mp3` / `wav` | audio only (192k / pcm_s16le) |

Output extension must match the preset kind. `--fit pad|crop` controls
framing. Hardware encoders (NVENC/QSV/AMF/VideoToolbox) are used only
after a tiny probe encode succeeds — check `.\ali-studio.exe encoders`,
select with `ALI_STUDIO_ENCODER=auto` or the GUI toggle; otherwise you
get labelled libx264 fallback with the reason.

## 6. Templates, presets, batch

Six built-in templates (reels-hook, talking-head, product-promo,
explainer, podcast-clip, travel-montage) create `.aliproject` skeletons
with labelled placeholder slots — nothing renders until real media
replaces them.

```powershell
.\ali-studio.exe templates
.\ali-studio.exe template-new reels-hook my.aliproject
.\ali-studio.exe preset-save presets.json my-look --export reels --loudness streaming
.\ali-studio.exe batch-add queue.json job1 pipeline spec.json
.\ali-studio.exe batch-run queue.json --workers 2
.\ali-studio.exe batch-status queue.json
```

Batch queues persist after every job: re-running resumes (done jobs
skipped, failed retried only with `--retry-failed`, partial failure
exits 2). Workers are CPU-capped.

More CLI: `decorate` (titles/watermark/subtitle styles/stabilize/
speed-ramp), `media-import`, `waveform`, `proxy`, `relink`,
`chapters-youtube`, `lut-apply`, `scopes`, `duck`, `voice-clean`,
`multicam-sync`, `beats`, `project-save/load/info`, `plugins` /
`plugin-example` / `plugin-run`, `review-list/add/resolve/reply/
export`, and `mcp` (stdio JSON-RPC server, 143 tools, local only,
no auth).

## 6b. Language, theme and settings

The GUI **Settings** tab (right inspector) switches the whole UI
between Persian (fa, shaped display) and English (en, never
shaped), dark/light theme, five accent colours, UI scale
(75–175%), a high-contrast palette, and an experimental RTL
panel order (media bin / inspector sides swap; egui has no true
RTL layout). Encoder preference and loudness preset live there
too. Everything persists in `~/.ali-studio/settings.json`
(`%USERPROFILE%\.ali-studio\settings.json` on Windows) and a
project file also snapshots language/theme/accent.

```powershell
.\ali-studio.exe settings                 # show (defaults labelled)
.\ali-studio.exe settings-path
.\ali-studio.exe settings-set language en
.\ali-studio.exe settings-set theme light
.\ali-studio.exe settings-set ui_scale 1.25
```

Bad values refuse with the accepted list; a corrupt settings
file is reported, never silently reset. Keyboard: Tab moves
through controls in creation order (top bar, pipeline strip,
media bin, inspector, timeline, preview); Space play, S split,
M marker, Delete delete, Ctrl+Z/Y undo/redo, Ctrl+S save,
Ctrl+O open (ignored while a text field has focus). Log lines
stay English monospace in both languages (paths, error kinds,
copy-paste diagnostics).

## 6c. MCP over HTTP, plugins, review comments

`mcp-http` serves the same 143 MCP tools over HTTP for clients
that cannot spawn a stdio server:

```powershell
.\ali-studio.exe mcp-http --port 8765
# prints: http://127.0.0.1:8765/mcp  +  Authorization: Bearer <token>
```

It binds **127.0.0.1 only** (no `--host` flag exists), plain HTTP
(loopback only — never port-forward it), and every request needs
the Bearer token printed once at startup (generated per run, or
`--token` to fix one). `initialize` returns an `Mcp-Session-Id`
header to send back on later requests. Treat the token like a
password: whoever holds it can call every tool.

**Plugins** are JSON manifests in `~/.ali-studio/plugins`
(`%USERPROFILE%\.ali-studio\plugins` on Windows) describing an
external command. `plugin-example` writes a working ffprobe
example; `plugins` lists them; the GUI **Plugins** tab shows the
exact argv and only runs after you confirm. Execution is
argv-only (**no shell**), with a timeout and output caps — but it
is **not** an OS sandbox: a plugin runs with your user rights, so
only install plugins you trust.

**Review comments** are timecoded notes stored in the
`.aliproject` (GUI **Review** tab: add at playhead, reply,
resolve, click to seek). `review-export` writes one
self-contained HTML review sheet to send to a client.

## 6d. Interchange with other editors

Export/import timelines as CMX3600 EDL, FCPXML (Final Cut), XMEML
(Premiere), expanded OTIO, or a CSV shot list — GUI Interchange tab
or CLI:

```
ali-studio interchange-export project.aliproject out.fcpxml
ali-studio interchange-import in.edl back.aliproject --fps 30
ali-studio subtitle-convert subs.srt subs.vtt
ali-studio subtitle-convert subs.vtt subs.ass
```

Subtitles convert between SRT, WebVTT and ASS. Anything the target
format cannot express (masks in EDL, karaoke tags in SRT, ...) is
named as a warning in the report — never silently dropped. EDL
carries no frame rate; pass `--fps` on import (default 30).
MCP: `ali-studio/interchange` (143 tools total).

## 7. Troubleshooting

| Symptom | Fix |
|---|---|
| `missing_tool` / ffmpeg not found | Install ffmpeg (above), reopen terminal, run `doctor`. |
| "Windows protected your PC" | Unsigned binary; More info → Run anyway if you trust the source. |
| `libunwind.dll` not found | Re-unzip the whole package into one folder. |
| `ui` fails to launch | Keep `ali-studio-ui.exe` next to `ali-studio.exe`. |
| `--copy` cut is imprecise | Expected (keyframe snap); drop `--copy` for frame accuracy. |
| Transcribe refused | No model weights installed; supply an SRT instead. |
| [PLAN] shape won't render | By design; see the blocker list in §4. |
| Hardware encoder not used | Probe encode failed; result names the libx264 fallback reason. |

## Smart local tools (no AI model)

The Smart tab and CLI `contact-sheet`, `duplicates`,
`auto-chapters`, `highlight`, `filler-remove` are deterministic
rules over measured signals and your data — no model, no weights,
labelled as such: contact sheet / scene strip, dHash duplicate
detection, auto chapters (scene cut near silence end), highlight
reel (fixed loudness/scene/face-box weights), and en/fa filler-word
removal from your own word timings (refused by name without them).
MCP: `ali-studio/smart-local` (143 tools total).

## Vector, text animation and 3D (native Rust, no browser/GPU)

- `svg-render in.svg --out out.mp4` / `lottie-render-native in.json
  --out out.mp4` / `text-anim --text "..." --effect pop --out out.mp4`
  — SVG/Lottie subsets and animated Vazirmatn text (fa shaping).
  MCP: `ali-studio/vector-motion` (143 tools total).
- `render-3d model.obj|model.gltf|model.glb --out out.mp4`,
  `text-3d --text "..." --out out.mp4`, `cube-3d --out out.mp4` —
  software z-buffer 3D: OBJ (+.mtl diffuse), glTF subset (meshes,
  node hierarchy, baseColorFactor; skins/animations/textures named
  unsupported), extruded glyph text, orbit camera keyframes,
  flat/Lambert shading, ground shadow, wireframe. GUI: 3D tab.
  MCP: `ali-studio/scene-3d` (143 tools total).
- `vfx particles --preset fire|sparkles|snow|confetti --out out.mp4
  [--source clip.mp4] [--emitter-keys keys.json] [--gravity G]
  [--wind-x X]`, `vfx light-leak|flare|glitch|rgb-split|scanlines|
  vhs|film-grain|speed-lines --out out.mp4 [--source clip.mp4]`,
  `--transparent --out out.mov` for alpha (qtrle; VP9 alpha is
  runtime-probed and refused by name when ffmpeg drops it) —
  native Rust CPU particles/VFX, deterministic `--seed`.
  GUI: VFX tab. MCP: `ali-studio/vfx` (143 tools total).

- `audio-synth music --mood calm|epic|happy|dark --out music.wav
  [--bpm N] [--key Am] [--duration <s>] [--seed N]`,
  `audio-synth sfx --preset whoosh|pop|click|riser|impact|notification
  --out sfx.wav`, `audio-synth voice --preset
  pitch|robot|echo|telephone --source voice.wav --out out.wav
  [--semitones N]`, `audio-synth metronome --bpm 120 --bars 4
  --count-in-bars 1 --out metro.wav` — native Rust DSP
  (no weights/samples), WAV by Rust, MP3 via ffmpeg, LUFS
  measured on the written file. GUI: Audio tab.
  MCP: `ali-studio/audio-synth` (143 tools total).

- `photo slideshow --out show.mp4 --duration 3 p1.jpg p2.jpg p3.jpg`
  (Ken Burns pan/zoom + xfade, `--music song.mp3` optional),
  `photo collage --out collage.mp4 p1.jpg p2.jpg p3.jpg p4.jpg`
  (or `--out collage.png` still), `photo before-after --before a.jpg
  --after b.jpg --out ba.mp4`, `photo beat-sync --music song.mp3
  --beats-per-photo 2 --out beats.mp4 p1.jpg p2.jpg` (cuts on
  measured beats), `photo parallax --source p.jpg --depth-map
  depth.png --out par.mp4` (caller grayscale depth, bright = near),
  `photo orient --source phone.jpg --out fixed.png` (EXIF
  orientation parsed in Rust, applied in every photo action).
  GUI: Photo tab. MCP: `ali-studio/photo` (143 tools total).
- Social: `social safe-zone --source clip.mp4 --platform tiktok --out zones.png`
  (approximate UI danger areas; GUI preview overlay too),
  `social captions --source clip.mp4 --srt subs.srt --style hormozi|karaoke|minimal|bold --out out.mp4`,
  `social hook --source clip.mp4 --text "..." --template question --out out.mp4`,
  `social progress-bar --source clip.mp4 --out out.mp4`,
  `social loop-detect --source clip.mp4 [--out trimmed.mp4]`,
  `social thumbnails --source clip.mp4 --text "BIG EDIT" --variants 4 --out thumb`,
  `social draft --transcript "..." --out draft.txt` (deterministic
  keywords, not AI). GUI: Social tab. MCP: `ali-studio/social` (143 tools total).

- Delivery QC: `qc check --source clip.mp4 --preset youtube|tv|podcast|social --out report.html [--srt subs.srt --platform tiktok]`
  (black/freeze/silence ranges, loudness/true-peak vs preset,
  codec/aspect/fps, caption overlaps + reading speed fa/en +
  approximate safe-zone position; verdict pass|warn|fail in
  JSON, exit 0 even on fail), `qc fix --source clip.mp4 --out fixed.mp4`
  (trims head/tail black+silence + two-pass loudnorm, then
  re-checks). GUI: QC tab. MCP: `ali-studio/qc` (143 tools total).

- Project archive: `archive pack --project demo.aliproject --out demo.alipack`
  (uncompressed ustar written in native Rust + SHA-256 manifest;
  project + used media/fonts/LUTs/captions, paths rewritten
  bundle-relative; missing assets refuse unless `--allow-missing`),
  `archive verify --pack demo.alipack` (verdict pass|fail, mismatches
  named), `archive unpack --pack demo.alipack --out restored/`
  (checksum-verified, traversal-safe extract, paths relinked,
  still-missing named), `archive snapshot --project demo.aliproject
  --name "Before Export"`, `archive diff --project old.aliproject
  --other new.aliproject` (clips added/removed/changed),
  `archive consolidate --project demo.aliproject --out consolidated/
  --handles-ms 500` (only used media, trimmed to used span +
  handles, re-encoded, unused bin entries dropped).
  GUI: Archive tab. MCP: `ali-studio/archive` (143 tools total).

## 8. Honest limits (0.1.0)

- No transcription/TTS: no Whisper/Kokoro weights are bundled or
  downloaded; that download decision is still the owner's. Captions
  come from your SRT/JSON.
- Distribution licence undecided; the name "Ali Studio" is provisional.
- Windows zip unsigned, ffmpeg not bundled, not yet run-tested on real
  Windows.
- Timeline caps at 2 video + 2 audio tracks; no PiP opacity.
- Timeline-Pro: nested sequences (`sequence_ref` into
  `Project.sequences`, recursive render, depth cap 4), adjustment
  layers (Adjustment track clips carry `real_effects` applied to
  the composite in their range), clip masks (rectangle/ellipse,
  feather, invert), track lock/mute/solo/hide (L/M/S/H header
  toggles) and clip enable/disable. Locked tracks refuse edits;
  hidden/muted/solo-excluded tracks do not render.
- Approximations are labelled (DaVinci grade, reverb, de-esser, beat
  detection). When Ali Studio cannot do something, it says so.

## 9. Draw, node graph, scripting (multi-round)

- Draw: GUI Draw tab (brush/eraser/shapes, onion skin, frame
  strip) or `ali-studio draw-anim demo --out draw.mp4`
  (`--shape pencil2d` renders through an animation shape).
  PNG frames are uncompressed and large.
- Node graph: GUI Nodes tab (centre canvas, wire output port
  to input port) or `ali-studio node-graph run --spec graph.json`;
  the graph is saved inside `.aliproject`. Effect runs render
  in one pass per segment; plan-only shapes refuse by name.
- Scripting: `ali-studio script rename.rhai --project in.aliproject`
  (dry-run; add `--out-project out.aliproject --apply` to write).
  Sandboxed Rhai, host API only — see docs/SCRIPTING.md.
  MCP 143 tools (see INDEX-EN.md) (`draw-anim`, `node-graph`, `script`).

## 10. Grade, restore, 360 (multi-round-2)

- Grade: GUI Grade tab or `ali-studio grade grade --source
  clip.mp4 --out graded.mp4 --lift 0.03,0,0.08 --gain
  1.1,1,1.15 --saturation 1.25` (wheels/curves/HSL baked
  into a Rust-generated LUT); `grade match --reference
  ref.mp4` shot-matches by measured frame mean/std;
  `grade lut-export --out look.cube`; `grade stats`.
- Restore: GUI Restore tab or `ali-studio restore chain
  --source damaged.wav --out clean.wav --steps
  declip,declick,hum,dialogue:clarity`. Classic DSP, no
  model; before/after (clipped %, hum, LUFS) measured.
- 360: GUI 360 tab or `ali-studio video360 reframe --source
  360.mp4 --out flat.mp4 --spec reframe.json` (keyframes),
  `planet`, `vr180`, `stabilise` (needs caller roll track),
  `info`. MCP 143 tools (see INDEX-EN.md).

## 11. Tracker, object removal, green screen (multi-round-3)

- Tracker: GUI Tracker tab or `ali-studio tracker track
  --source clip.mp4 --point 0.5,0.5` (native Rust NCC
  template matching, subpixel, occlusion confidence;
  translation only). `tracker attach --text label --marker
  --out out.mp4` pins text/overlay to the track;
  `tracker stabilise --smooth 0.9 --zoom 1.2` smooths shake.
- Object removal: GUI Remove tab or `ali-studio
  object-remove remove --source clip.mp4 --out clean.mp4
  --mask 0.4,0.4,0.2,0.2 --point 0.5,0.5` (mask follows the
  tracked point; classical temporal + diffusion inpaint,
  labelled — no AI model). `object-remove delogo` for a
  static logo at full resolution; `wire` for thin wires.
- Green screen: GUI Green screen tab or `ali-studio
  green-screen key --source green.mp4 --plate bg.jpg
  --out keyed.mp4 --key-color auto --light-wrap 0.5`
  (choke/feather/despill refine), `blur-bg` for a blurred
  virtual background, `matte --out matte.png`, transparent
  `key --out alpha.mov`, `sample` reads the key colour.
  MCP 143 tools (see INDEX-EN.md).
- HDR: GUI HDR tab or `ali-studio hdr info --source clip.mp4`
  (primaries/transfer/matrix/range, bit depth, mastering/CLL
  SEI), `hdr tonemap --source hdr.mp4 --out sdr.mp4
  --algorithm hable` (PQ/HLG to SDR BT.709), `hdr to-hdr
  --source sdr.mp4 --out hdr.mp4 --peak-nits 1000` (10-bit
  BT.2020 PQ, labelled HDR-ish — no invented highlights;
  `--transfer hlg` for HLG), `hdr scopes --source hdr.mp4
  --out scope-dir` (native-bit-depth histogram/waveform/
  vectorscope + signalstats).
- Retime: GUI Retime tab or `ali-studio retime slowmo
  --source clip.mp4 --out slow.mp4 --speed 0.25` (minterpolate
  mci/blend/dup/framerate), `retime interpolate --target-fps 60`,
  `retime blend --blend-frames 6` (tmix ghosting, labelled),
  `retime timelapse --speed 8` / `--interval 10`,
  `retime hyperlapse --speed 8 --zoom 1.1` (vidstab/deshake
  stabilise). Classic motion estimation, no AI.
- Scale: GUI Scale tab or `ali-studio scale upscale --source
  clip.mp4 --out big.mp4 --scale 2 --algorithm lanczos
  --sharpen 0.5`, `scale superres --scale 3` (classical chain,
  NOT AI), `scale downscale --width 640 --algorithm area`,
  `scale fit --width 1080 --height 1920 --pad-color 101018`,
  `scale fill-crop --width 1080 --height 1920`,
  `scale blur-bars --width 1080 --height 1920` (blurred
  aspect-fill bars). `--denoise hqdn3d|nlmeans` denoises
  before scaling.
- Podcast: GUI Podcast tab or `ali-studio podcast align
  --track host.wav --track guest.wav` (waveform correlation,
  shared audio required), `podcast mix --spec mix.json`
  (align + pan/gain + loudnorm -16 LUFS + embedded chapters +
  YouTube chapter text), `podcast clean --source ep.wav
  --out clean.wav` (measured silence shrink; caller word
  timings remove fillers), `podcast transcript-edit --spec
  edit.json` (caller words/cut ranges, chapters remapped; no
  transcript = refused), `podcast chapters --auto-chapters`,
  `podcast audiogram --cover cover.png --title "..."`.
- Tutorial: GUI Tutorial tab or `ali-studio tutorial full
  --spec events.json` — caller cursor/click/key events, zoom
  regions, tracked blur regions (JSON); never detected.
- Charts: GUI Charts tab or `ali-studio dataviz bar --csv
  data.csv --out chart.mp4 --fa-digits`, `dataviz
  line|pie|counter`, transparent overlay via
  `--transparent --out chart.mov` (qtrle alpha re-probed;
  transparent WebM refused, alpha is dropped there).
- Map route: GUI Map tab or `ali-studio map-route route
  --gpx track.gpx --out route.mp4 --follow` — drawn map
  style, no tiles downloaded; GPX/GeoJSON/coords, haversine
  distance counter.
- Lyric video: GUI Lyrics tab or `ali-studio lyric-video
  full --srt lyrics.srt --audio song.mp3 --out lyric.mp4` —
  kinetic/karaoke type, native FFT spectrum, beat pulse.
- Sports: GUI Sports tab or `ali-studio sports full
  --source match.mp4 --spec sports.json --out out.mp4` —
  caller arrows/circles/spotlight, freeze+draw, scorebug.
- Whiteboard: GUI Whiteboard tab or `ali-studio whiteboard
  scenes --spec scenes.json --out board.mp4` — caller SVG
  strokes / PNG line art / text revealed like hand drawing
  (drawn hand, board styles, scene sequencing).
- Meme: GUI Meme tab or `ali-studio meme caption|reaction|
  duet|stitch --source clip.mp4 [--second partner.mp4]
  --top T --bottom T --out meme.mp4` — impact text,
  reaction PiP, duet split, stitch sequence, caption styles.
- Tour: GUI Tour tab or `ali-studio tour full --spec
  tour.json --out tour.mp4` — caller photos with labels,
  price/feature cards, floorplan markers lighting in order.
- Event: GUI Event tab or `ali-studio event full --spec
  event.json --out event.mp4` — intro titles, photo film,
  speech ducking, highlight, credits roll.
- News: GUI News tab or `ali-studio news full --source
  clip.mp4 --spec news.json --out news.mp4` — lower thirds,
  ticker, split interview, weather caller cards, breaking.
- Education: GUI Education tab or `ali-studio education
  full --spec education.json --out lesson.mp4` — quiz
  countdown/reveal, flashcards, chapters, worksheet HTML.
- Gaming: GUI Gaming tab or `ali-studio gaming full
  --source game.mp4 [--facecam cam.mp4] [--music music.mp3]
  [--beat-sync] --spec gaming.json --out montage.mp4` —
  caller kill/highlight markers, facecam PiP, beat-snapped
  cuts, intro/outro.
- Cooking: GUI Cooking tab or `ali-studio cooking full
  [--source clip.mp4] --spec cooking.json --out cooking.mp4`
  — caller recipe step cards, ingredients, timer overlay,
  top-down crop guide.
- Fitness: GUI Fitness tab or `ali-studio fitness full
  [--music music.mp3] --spec fitness.json --out fitness.mp4`
  — caller exercises, interval timer, progress counter,
  synthesized cue beeps ducking music.
- Subtitle editor: GUI Subtitles tab or
  `ali-studio subtitle-edit <check|edit|spellcheck|translate|snap|export>
  --input in.srt [--media clip.mp4] [--spec sub.json] --out out.srt`
  — cue split/merge/shift/retime, waveform-onset snap, basic
  fa/en spellcheck, caller-dictionary translate (untranslated
  reported, nothing invented).
- Colour match: GUI Color match tab or
  `ali-studio color-match <white-balance|match|skin-protect|kelvin|stats>
  --source clip.mp4 [--reference ref.mp4] --out out.mp4`
  — multi-frame measured gray-world WB, match, skin-hue protect
  (hue band, no detection), one baked LUT, re-measured.
- Export farm: GUI Export farm tab or
  `ali-studio export-farm run --source clip.mp4 --out farm/
  --platforms youtube,shorts,tiktok,x,square,podcast --srt caps.srt`
  — per-platform upload-ready package (media + thumbnail +
  captions + description + QC auto-check + manifest).
- Privacy: GUI Privacy tab or
  `ali-studio privacy <blur|pixelate|blackout|spotlight|punch-in|full>
  --source clip.mp4 --out out.mp4 --spec privacy.json`
  — caller tracked boxes/markers only; nothing is detected.
- Visualizer: GUI Visualizer tab or
  `ali-studio visualizer <bars|circle|waveform|particles|full>
  --audio song.mp3 --out viz.mp4 [--title T] [--style neon]`
  — native FFT spectrum, caller lyric lines synced.
- Intro/outro: GUI Intro/outro tab or
  `ali-studio intro-outro <intro|outro|subscribe|end-screen|full>
  --channel NAME --out intro.mp4 [--logo logo.png]`
  — drawn logo reveal, subscribe + bell, end-screen cards.
- Stop motion: GUI Stop motion tab or
  `ali-studio stopmotion <import|onion|hold|camera|full>
  --dir captures/ --out stop.mp4 [--fps 12] [--hold 2]`
  — caller capture sequence, onion ghosts, holds, camera keys.
- Timelapse: GUI Timelapse tab or
  `ali-studio timelapse <deflicker|day-night|astro|trails|full>
  --dir frames/ --out tl.mp4` — measured-luma deflicker,
  day-night ramp, astro stacking from caller frames.
- Doc scan: GUI Doc scan tab or
  `ali-studio docscan <correct|flip|overlay|full>
  --image page.jpg --out doc.mp4 --spec doc.json`
  — caller corners + caller OCR lines; no OCR model.
- Music video: GUI Music video tab or
  `ali-studio music-video <beat-cuts|lyric|visualizer|colour-pulse|full>
  --music song.mp3 --source a.mp4 --out mv.mp4 [--spec mv.json]`
  — measured/caller beats, beat cuts, caller lyrics, spectrum.
- Interview: GUI Interview tab or
  `ali-studio interview <auto-switch|lower-thirds|quote-cards|full>
  --cam-a a.mp4 --cam-b b.mp4 --out interview.mp4 [--spec iv.json]`
  — audio-level switching, lower thirds, caller quote cards.
- Travel vlog: GUI Travel vlog tab or
  `ali-studio travel-vlog <map|chapters|speed-ramp|photos|budget|full>
  --source trip.mp4 --out vlog.mp4 [--spec vlog.json]`
  — drawn caller map, day chapters, speed ramp, budget cards.
- Animation studio: GUI Animation studio tab or
  `ali-studio anim-studio <rig|lip-sync|walk|full> --out anim.mp4 [--spec anim.json]`
  — caller 2D bones, caller mouth timings, walk cycle.
- Comic/manga: GUI Comic & manga tab or
  `ali-studio comic <panels|bubbles|page-turn|full> --out comic.mp4 --spec comic.json`
  — caller pages/panels/bubbles, comic or manga reading order.
- Audiobook: GUI Audiobook tab or
  `ali-studio audiobook <build|waveform|info|full> --source ch1.wav --out book.m4b [--spec book.json]`
  — chapters, cover, metadata, speed, measured loudness.
- Live stream: GUI Live stream tab or
  `ali-studio live-stream <scenes|overlays|countdown|rtmp-plan|record|full> --out record.mp4 [--spec live.json]`
  — caller scenes/overlays recorded locally + RTMP command
  plan with `<STREAM_KEY>` placeholder; nothing is streamed
  and stream keys are never accepted or stored.
- Video repair: GUI Video repair tab or
  `ali-studio repair <probe|remux|sync|deinterlace|fps|full> --source broken.mp4 --out fixed.mp4`
  — box/stream diagnosis, remux, audio offset/drift fix,
  deinterlace, fps convert; moov-missing MP4 is honestly
  refused (ffmpeg alone cannot repair it).
- Media library: GUI Media library tab or
  `ali-studio library <scan|rename-plan|rename|organize|duplicates|catalog|full> --dir media --out catalog.html`
  — date/camera scan (EXIF > creation_time > mtime),
  batch rename/organize (confirm-gated), exact duplicates,
  HTML catalog with thumbnails.
- Presentation: GUI Presentation tab or
  `ali-studio presentation <slides|speaker|pointer|chapters|full> --out pres.mp4 [--speaker cam.mp4] --spec pres.json`
  — caller slide images/PDF pages, speaker PiP, pointer
  annotations, chapter marks + YouTube chapters text.
- Kids story: GUI Kids story tab or
  `ali-studio kids-story <pages|narration|highlight|sfx|full> --out story.mp4 [--narration voice.mp3] --spec story.json`
  — caller pages/narration, word-by-word highlight (caller
  timings, or evenly estimated and labelled), synth SFX.
- Ad/product: GUI Ad / product tab or
  `ali-studio ad-product <variants|price-cta|logo|crops|full> --out ad.mp4 --product NAME --price P --cta TEXT --spec ad.json`
  — 15/30 s variants and platform crops, price/CTA end card,
  logo; prices and claims are caller-supplied, never invented.
- Documentary: GUI Documentary tab or
  `ali-studio documentary <narration|archive|map|timeline|credits|full> --out doc.mp4 [--narration voice.mp3] [--music music.mp3] --spec doc.json`
  — caller archival scenes, ducked music, drawn map, history
  timeline, credits.
- Music practice: GUI Music practice tab or
  `ali-studio music-practice <loop|metronome|chords|tuner|full> --out practice.mp4 [--audio song.mp3] --spec practice.json`
  — slow loops, metronome, chord cards, autocorrelation tuner.
- Language: GUI Language tab or
  `ali-studio language <shadowing|dual-subtitles|vocab|pronunciation|full> --out lang.mp4 [--source clip.mp4] [--learner voice.mp3] --spec lang.json`
  — shadowing gaps, dual subtitles, vocab, pronunciation compare.
- Shop live: GUI Shop live tab or
  `ali-studio shop-live <product|countdown|ticker|recipe|full> --out shop.mp4 [--source host.mp4] --spec shop.json`
  — caller product cards/prices/stock, countdown, ticker, recipe steps.
- Sermon: GUI Sermon tab or
  `ali-studio sermon <quote|chapters|audio-clean|full> --out sermon.mp4 [--source talk.wav] --spec sermon.json`
  — caller quote cards/chapters, audio clean, measured LUFS.
- Security cam: GUI Security cam tab or
  `ali-studio security-cam <events|timelapse|privacy|full> --source cam.mp4 --out review.mp4`
- Karaoke party (dual lyrics/caller scores/countdown):
  `ali-studio karaoke-party <dual|score|countdown|full> --source stage.mp4 --out party.mp4 --spec karaoke.json`
- Weather cards (caller forecast/news only):
  `ali-studio weather-cards <today|forecast|news|full> --out weather.mp4 --spec weather.json`
- Family archive (classical restore/year chapters/slideshow):
  `ali-studio family-archive <chapters|restore|slideshow|full> --out album.mp4 --spec family.json`
- Code tutorial (caller code typing/highlight/terminal replay;
  nothing executed):
  `ali-studio code-tutorial <typing|highlight|terminal|full> --out code.mp4 --spec code.json`
- Finance (caller assets chart/ticker/portfolio; not advice):
  `ali-studio finance <chart|ticker|portfolio|full> --out finance.mp4 --spec finance.json`
- Health (caller metrics/meditation/breathing; not medical advice):
  `ali-studio health <charts|meditation|breathing|full> --out health.mp4 --spec health.json`
- Virtual background (caller plate/blur/relight approx; chroma key):
  `ali-studio virtual-bg <plate|blur|relight|full> --source green.mp4 --plate plate.png --out vbg.mp4 --spec vbg.json`
- Product spin (caller 360 frames/unboxing/specs):
  `ali-studio product-spin <spin|unboxing|specs|full> --frames-dir frames --out spin.mp4 --spec spin.json`
- Event promo (caller countdown/tickets/schedule):
  `ali-studio event-promo <countdown|tickets|schedule|full> --out promo.mp4 --spec promo.json`
  MCP 179 tools (see INDEX-EN.md).
