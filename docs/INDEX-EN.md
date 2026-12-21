# Ali Studio — Documentation Index (English)

[فارسی](INDEX-FA.md) · Version **0.1.0** · verified against source 2026-12-17.

> **Current counts (single source of truth):** 86 GUI tabs
> (Home + 85 inspector tabs in 7 categories) · **179 MCP tools** ·
> **82 shapes = 73 real-capable + 9 plan-only** · 232 CLI commands.
> Older per-round counts inside guides/changelog are history.

## Start here

1. Install: `ali-studio-setup.exe` (per-user, no admin) **or** unzip
   `ali-studio-windows.zip`. Both are unsigned — SmartScreen:
   *More info → Run anyway*.
2. Install FFmpeg (required, not bundled): `winget install Gyan.FFmpeg`.
3. Run `ali-studio doctor` (or the Doctor tab) — fix any `[FAIL]` first.
4. First project: [QUICKSTART-EN.md](QUICKSTART-EN.md) §2, or open the
   bundled `sample/sample.aliproject`. Persian: [USER-GUIDE-FA.md](USER-GUIDE-FA.md).
5. In the GUI: **Home** tab (recent projects, templates, quick
   pipeline, doctor status), category navigation
   (Edit/Color/Audio/Shapes/Social/Tools/Settings), tool search,
   favourites (★) and recent tools, **Ctrl+K** command palette.

## Documents

| File | Language | Covers | In zip |
|---|---|---|---|
| [INDEX-EN.md](INDEX-EN.md) / [INDEX-FA.md](INDEX-FA.md) | en/fa | this index | yes |
| [QUICKSTART-EN.md](QUICKSTART-EN.md) | en | install, first project, pipeline, shapes, families, limits | yes |
| [USER-GUIDE-FA.md](USER-GUIDE-FA.md) | fa | راهنمای کامل کاربر | yes |
| [SCRIPTING.md](SCRIPTING.md) | en | sandboxed rhai automation, host API | yes |
| [../CHANGELOG.md](../CHANGELOG.md) | en | per-round changes | yes |
| `README-WINDOWS.md` (zip root) | en | package contents, SmartScreen, troubleshooting | yes |
| `sample/README-SAMPLE.md` | en | bundled sample project | yes |
| [STATUS.md](STATUS.md) | en | development log (newest first; tail is superseded history) | repo only |
| [Master_Prompt_v3_Ali_Studio.md](Master_Prompt_v3_Ali_Studio.md) | fa | 2026-12-02 architecture spec (historical) | repo only |
| [INVENTORY-33.md](INVENTORY-33.md), [TOOLS-LIST-2026-12-02.md](TOOLS-LIST-2026-12-02.md), [AGENTS-REGISTER.md](AGENTS-REGISTER.md) | en/fa | 2026-12-02 research/history, not current instructions | repo only |

## GUI — 86 tabs

Home (49) is the dashboard; the other 82 are grouped below.
Search matches slug, English/Persian label and keywords
(e.g. `lut`, `green-screen`, `پرده سبز`). Favourites and recent
tools persist in settings; Ctrl+K opens the command palette
(actions + every tab, arrows/Enter/Esc).

### Edit

| # | Tab | slug |
|---|---|---|
| 0 | Pipeline | `pipeline` |
| 2 | Queue | `queue` |
| 4 | Templates | `templates` |
| 8 | Review | `review` |
| 10 | Keyframes | `keyframes` |
| 12 | Interchange | `interchange` |
| 13 | Record | `record` |
| 14 | Smart | `smart` |
| 18 | Photo | `photo` |
| 21 | Archive | `archive` |
| 22 | Draw | `draw` |
| 23 | Nodes | `nodes` |
| 24 | Script | `script` |
| 28 | Tracker | `tracker` |
| 29 | Remove | `remove` |
| 32 | Retime | `retime` |
| 33 | Scale | `scale` |
| 35 | Tutorial | `tutorial` |
| 50 | Subtitles | `subtitles` |
| 52 | Export farm | `export-farm` |
| 53 | Privacy | `privacy` |
| 54 | Visualizer | `visualizer` |
| 72 | Music practice | `music-practice` |
| 55 | Intro/outro | `intro-outro` |
| 56 | Stop motion | `stopmotion` |
| 57 | Timelapse | `timelapse` |
| 49 | Home | `home` |

### Color

| # | Tab | slug |
|---|---|---|
| 3 | Color | `color` |
| 25 | Grade | `grade` |
| 30 | Green screen | `greenscreen` |
| 31 | HDR | `hdr` |
| 51 | Color match | `color-match` |

### Audio

| # | Tab | slug |
|---|---|---|
| 9 | Mixer | `mixer` |
| 17 | Audio | `audio` |
| 26 | Restore | `restore` |
| 34 | Podcast | `podcast` |
| 54 | Visualizer | `visualizer` |

### Shapes

| # | Tab | slug |
|---|---|---|
| 1 | Shapes (82) | `shapes` |
| 15 | 3D | `3d` |
| 16 | VFX | `vfx` |
| 40 | Whiteboard | `whiteboard` |

### Social

| # | Tab | slug |
|---|---|---|
| 19 | Social | `social` |
| 36 | Charts | `dataviz` |
| 37 | Map | `map` |
| 38 | Lyrics | `lyrics` |
| 39 | Sports | `sports` |
| 41 | Meme | `meme` |
| 42 | Tour | `tour` |
| 43 | Event | `event` |
| 44 | News | `news` |
| 45 | Education | `education` |
| 46 | Gaming | `gaming` |
| 47 | Cooking | `cooking` |
| 48 | Fitness | `fitness` |
| 59 | Music video | `music-video` |
| 60 | Interview | `interview` |
| 61 | Travel vlog | `travel-vlog` |
| 62 | Animation studio | `animation-studio` |
| 63 | Comic & manga | `comic` |
| 64 | Audiobook | `audiobook` |
| 65 | Live stream | `live-stream` |
| 68 | Presentation | `presentation` |
| 69 | Kids story | `kids-story` |
| 70 | Ad / product | `ad-product` |
| 71 | Documentary | `documentary` |
| 73 | Language | `language` |
| 74 | Shop live | `shop-live` |
| 75 | Sermon | `sermon` |

### Tools

| # | Tab | slug |
|---|---|---|
| 5 | Doctor | `doctor` |
| 7 | Plugins | `plugins` |
| 11 | Jobs | `jobs` |
| 20 | QC | `qc` |
| 27 | 360 | `360` |
| 58 | Doc scan | `docscan` |
| 66 | Video repair | `repair` |
| 67 | Media library | `library` |
| 76 | Security cam | `security-cam` |
| 77 | Karaoke party | `karaoke-party` |
| 78 | Weather cards | `weather-cards` |
| 79 | Family archive | `family-archive` |
| 80 | Code tutorial | `code-tutorial` |
| 81 | Finance | `finance` |
| 82 | Health | `health` |
| 83 | Virtual background | `virtual-bg` |
| 84 | Product spin | `product-spin` |
| 85 | Event promo | `event-promo` |

### Settings

| # | Tab | slug |
|---|---|---|
| 6 | Settings | `settings` |

Not tabs: media bin, preview, timeline, top bar, pipeline strip, log.

## CLI — 232 commands

`ali-studio help` prints every command with flags (source of truth).
Groups: core/system (`doctor ui settings cache encoders mcp mcp-http
plugins`), engine/media (`inspect cut concat verify render caption
overlay loudness export scene-detect silence-trim media-import
waveform proxy relink chapters-*`), pipeline/batch/templates/presets,
colour/audio (`virtual-bg lut-apply scopes duck voice-clean multicam-* beats
grade restore`), interchange/review, capture/smart-local, 54 native
feature families (vector/3D/VFX/audio/photo/social/QC/archive/draw/
nodes/script/360/tracker/remove/green-screen/HDR/retime/scale/
podcast/tutorial/dataviz/map/lyrics/sports/whiteboard/meme/tour/
event/news/education/gaming/cooking/fitness/subtitle-edit/
color-match/export-farm/privacy/visualizer/intro-outro/
stopmotion/timelapse/docscan/music-video/interview/travel-vlog/
anim-studio/comic/audiobook/live-stream/repair/library/
presentation/kids-story/ad-product/documentary/
music-practice/language/shop-live/sermon/security-cam/
karaoke-party/weather-cards/family-archive/code-tutorial/
finance/health/product-spin/event-promo),
and 82 shape
spec-file commands (one per shape, below). Exit 0 = success
(QC fail verdict is still exit 0, in the JSON); exit 2 = named
refusal (`input`/`unsupported`/`missing_tool`/`not_measured`).

## Shapes — 82 (73 real, 9 plan-only)

Each shape is a Rust-form workflow: `ali-studio <shape> <spec.json>`
or the Shapes tab / MCP `ali-studio/<shape>`. Default is plan-only
(caller measurements in, plan out); `"execute_real": true` with
`source_path`/`output_path`/`work_dir` renders real media where
real-capable. Plan-only 9, with named blockers: `transcribe-fast`,
`transcribe-cpp`, `whisperx`, `kokoro-tts`, `eyes-index` (model
weights not downloaded — owner decision), `musetalk` (consent +
weights), `openvideogen` (generation out of scope),
`remotion-render` (licence-gated), `resolve-adapter` (external
DaVinci Resolve app). Nothing is faked: refusals name the blocker.

## MCP — 179 tools

`ali-studio mcp` = stdio JSON-RPC (local, no auth);
`ali-studio mcp-http` = 127.0.0.1 only + Bearer token + session id.
Wire names `ali-studio/<name>`; `tools/list` is the schema source
of truth. Groups: 10 engine + 82 shapes + 84 family tools
(pipeline, decorate, batch, media, color-audio, templates, presets,
encoders, settings, plugins, review, cache, interchange, capture,
smart-local, vector-motion, scene-3d, vfx, audio-synth, photo,
social, qc, archive, draw-anim, node-graph, script, grade, restore,
video360, tracker, object-remove, green-screen, hdr, retime, scale,
podcast, tutorial, dataviz, map-route, lyric-video, sports,
whiteboard, meme, tour, event, news, education, gaming, cooking,
fitness, subtitle-edit, color-match, export-farm, privacy,
visualizer, intro-outro, stopmotion, timelapse, docscan, music-video, interview, travel-vlog, anim-studio, comic, audiobook, live-stream, repair, library, presentation, kids-story, ad-product, documentary,
music-practice, language, shop-live, sermon, security-cam,
karaoke-party, weather-cards, family-archive, code-tutorial,
finance, health, virtual-bg, product-spin, event-promo). Arguments are flat fields (or `spec`/`spec_file` where
the schema says so).

## Pipeline, projects & files

- Smart pipeline: probe → scene/silence → transcript (caller SRT;
  transcription refused without weights) → edit plan → caption/
  motion → loudness −14 LUFS → export → verify. Deterministic
  routing, every decision recorded; not an AI model.
- `.aliproject` project file; `.alipack` archive bundle with
  SHA-256 manifest; templates/presets/batch queue JSON;
  `~/.ali-studio/settings.json` (language, theme, accent, scale,
  encoder, loudness, favourite/recent tabs, recent projects);
  `~/.ali-studio/plugins/`, `~/.ali-studio/cache/`;
  crash log `ali-studio-crash.log` (local only, no telemetry).

## Honest limits

No transcription/TTS (no Whisper/Kokoro weights bundled or
downloaded — owner decision pending); distribution licence and
product name provisional; unsigned binaries, **not run-tested on
real Windows yet**; FFmpeg not bundled; timeline 2 video + 2 audio
tracks, no PiP opacity; no face detector (caller boxes only), no
video generation; labelled approximations (DaVinci colour, HSL
qualifier, de-esser, reverb, classical super-resolution — not AI).

## Troubleshooting

`doctor` first; then QUICKSTART-EN §7 / USER-GUIDE-FA §11,
`README-WINDOWS.md`, and the crash log. SmartScreen and missing
FFmpeg are the two common first-run issues.
