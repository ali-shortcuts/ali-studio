# Ali Studio — status

Date: 2026-12-17 (updated after multi-round-21: virtual-bg + product-spin + event-promo)

## Done
## Multi-round-21 (2026-12-17): BI virtual-bg, BJ product-spin, BK event-promo
- **BI Virtual background** (`virtual_bg.rs`, CLI/MCP
  `virtual-bg`, GUI tab 83 Virtual background/Color):
  plate|blur|relight|full; caller plate image/video behind
  chroma-keyed subject (existing greenscreen chain), plate
  blur / blurred+desaturated source plate, relight presets
  warm|cool|studio|sunset|night (eq+colorbalance+vignette,
  labelled classical approximation, not a lighting model),
  light wrap. No segmentation model: green/blue screen only.
- **BJ Product spin** (`product_spin.rs`, CLI/MCP
  `product-spin`, GUI tab 84 Product spin/Social):
  spin|unboxing|specs|full; caller turntable frames (true
  360 spin + degree readout; single photo = labelled
  pseudo-spin squash), unboxing chapters from caller
  photos/text, spec cards, caller price/tagline.
- **BK Event promo** (`event_promo.rs`, CLI/MCP
  `event-promo`, GUI tab 85 Event promo/Social):
  countdown|tickets|schedule|full; caller remaining seconds
  ticking in real time, ticket tiers (price/perks/remaining/
  featured), schedule rows, CTA. Nothing fetched or sold.
- Counts: **2471 core tests, UI 8, 0 warnings; 179 MCP
  tools, 86 GUI tabs, 232 CLI commands, i18n 1410 strings;
  shapes unchanged 82 = 73 real + 9 plan-only.** Demo, MCP
  smoke (179 unique, success+refusal per new tool), GUI
  screenshots (fa/dark) in `work/multi-round-21/`.
## Multi-round-20 (2026-12-17): BF code-tutorial, BG finance, BH health
- **BF Code tutorial** (`code_tutorial.rs`, CLI/MCP
  `code-tutorial`, GUI tab 80 Code tutorial/Edit):
  typing|highlight|terminal|full; caller code typing reveal
  with blinking cursor + line numbers, simple deterministic
  syntax tokenizer (keywords/strings/numbers/comments/types,
  labelled not a parser), highlighted lines, caller terminal
  replay (command/output/error/success, delays). Nothing is
  executed.
- **BG Finance** (`finance.rs`, CLI/MCP `finance`, GUI tab 81
  Finance/Social): chart|ticker|portfolio|full; caller assets
  only — animated normalised chart with legend last/change,
  symbol cards + scrolling ticker tape, portfolio allocation
  bars + total. Change/allocation are arithmetic on caller
  numbers; nothing fetched, disclaimer burned in, not
  financial advice.
- **BH Health** (`health.rs`, CLI/MCP `health`, GUI tab 82
  Health/Social): charts|meditation|breathing|full; caller
  metrics bar charts with goal lines + avg/last, meditation
  ring timer (caller duration compressed into segment,
  bell marks), breathing circle phases (default 4-4-4-4).
  Nothing sensed/diagnosed; disclaimer burned in, not
  medical advice.
- Counts: **2467 core tests, UI 8, 0 warnings; 176 MCP
  tools, 83 GUI tabs, 229 CLI commands, i18n 1383 strings;
  shapes unchanged 82 = 73 real + 9 plan-only.** Demo, MCP
  smoke (176 unique, success+refusal per new tool), GUI
  screenshots (fa/dark) in `work/multi-round-20/`.
## Multi-round-19 (2026-12-17): BC karaoke-party, BD weather-cards, BE family-archive
- **BC Karaoke party** (`karaoke_party.rs`, CLI/MCP
  `karaoke-party`, GUI tab 77 Karaoke party/Social):
  dual|score|countdown|full; caller dual lyrics (line +
  translation, singer colours, next-line preview) with true
  karaoke wipe fill (RTL-aware for Persian), caller scores
  ranked with winner card (never judged by the tool),
  3-2-1-GO countdown ring, party|neon|minimal styles,
  backdrop clip + audio carried.
- **BD Weather cards** (`weather_cards.rs`, CLI/MCP
  `weather-cards`, GUI tab 78 Weather cards/Social):
  today|forecast|news|full; caller forecast values only
  (nothing fetched or invented) — drawn condition icons
  (sun/moon/partly/cloud/rain/storm/snow/fog), today card
  with humidity/wind/precip chips, animated forecast cards
  with low-high range bars, caller news cards,
  sky|studio|minimal, C|F unit label.
- **BE Family archive** (`family_archive.rs`, CLI/MCP
  `family-archive`, GUI tab 79 Family archive/Social):
  chapters|restore|slideshow|full; classical photo restore
  (median scratch removal + percentile fade fix, measured
  mean/std before-after, labelled no-AI), year chapters
  from caller years (never guessed), Ken Burns slideshow
  with crossfades and caption/year bars, optional restore
  + music, paper|cinema|minimal. No face detection.
- Counts: **2463 core tests, UI 8, 0 warnings; 173 MCP
  tools, 80 GUI tabs, 226 CLI commands, i18n 1356 strings;
  shapes unchanged 82 = 73 real + 9 plan-only.** Demo, MCP
  smoke (173 unique, success+refusal per new tool), GUI
  screenshots (fa/dark) in `work/multi-round-19/`.
## Multi-round-18 (2026-12-17): AZ shop-live, BA sermon, BB security-cam
- **AZ Shop live** (`shop_live.rs`, CLI/MCP `shop-live`,
  GUI tab 74 Shop live/Social): product|countdown|ticker|
  recipe|full; caller products/prices/old prices/stock/code
  only — LIVE badge + host, countdown clock (fa digits),
  sliding product card with discount badge, struck old
  price, stock bar, discount code as text (no fake QR),
  scrolling ticker, recipe steps style. Prices never
  invented; empty caller material refuses by name.
- **BA Sermon** (`sermon.rs`, CLI/MCP `sermon`, GUI tab 75
  Sermon/Social): quote|chapters|audio-clean|full; caller
  quote/scripture cards with reference, chapter chip +
  list card, chapters embedded via ffmetadata and YouTube
  chapters text (first entry forced 0:00), audio clean via
  restore chain (declick/hum/denoise/dialogue) + loudnorm
  to caller target (default -16 LUFS), measured LUFS
  reported. Text never generated or fetched.
- **BB Security cam** (`security_cam.rs`, CLI/MCP
  `security-cam`, GUI tab 76 Security cam/Tools):
  events|timelapse|privacy|full; deterministic frame
  differencing on 3x3-blurred gray (prep-lane noise
  measurement), global-change frames (>65%) excluded and
  counted, motion events with bbox, annotated review
  segments with 0.5 s handles, timelapse step/motion-only,
  privacy pixelate of caller boxes or measured motion box
  (refuses not_measured when neither). No person/object
  detection or recognition.
- Counts: **2459 core tests, UI 8, 0 warnings; 170 MCP
  tools, 77 GUI tabs, 223 CLI commands, i18n 1326 strings;
  shapes unchanged 82 = 73 real + 9 plan-only.** Demo, MCP
  smoke (170 unique, success+refusal per new tool), GUI
  screenshots (fa/dark) in `work/multi-round-18/`.
## Multi-round-17 (2026-12-17): AW documentary, AX music practice, AY language
- **AW Documentary** (`documentary.rs`, CLI/MCP `documentary`,
  GUI tab 71 Documentary/Social): narration|archive|map|
  timeline|credits|full; caller archival scenes with sepia/
  grain/vignette treatment and slow zoom, lower-third captions
  with year/place chips, caller narration with music
  sidechain-ducked under it (real sidechaincompress), drawn
  route map from caller lat/lon (graticule, animated reveal,
  no tiles downloaded), caller history timeline (alternating
  events), scrolling credits (# = heading), letterbox bars,
  styles classic|cinema|paper, fa digits. Actions refuse by
  name without their caller material.
- **AX Music practice** (`music_practice.rs`, CLI/MCP
  `music-practice`, GUI tab 72 Music practice/Audio):
  loop|metronome|chords|tuner|full; slow pitch-preserved
  section loops (atempo chain 0.25-1.5x, repeats, progress
  bar, chord card + drawn 2-octave piano keyboard), native
  synthesised metronome (beat dots, accent downbeat), caller
  chord cards with fingering, tuner pitch by classical
  autocorrelation in Rust (loudest-window, first-strong-peak
  octave guard, parabolic interpolation; silent/unvoiced
  refuses not_measured, never guesses), cents needle dial.
- **AY Language** (`language.rs`, CLI/MCP `language`, GUI
  tab 73 Language/Social): shadowing|dual-subtitles|vocab|
  pronunciation|full; caller sentences/translations/recordings
  only — shadowing play/gap loops with LISTEN/YOUR TURN badge
  and countdown ring (silent gaps), dual subtitle lines over
  caller clip still, vocab cards, pronunciation reference vs
  learner waveform peaks + autocorrelation pitch/duration
  ratios. Never transcribed/translated by a model.
- Counts: **2455 core tests, UI 8, 0 warnings; 167 MCP
  tools, 74 GUI tabs, 220 CLI commands, i18n 1295 strings;
  shapes unchanged 82 = 73 real + 9 plan-only.** Demo, MCP
  smoke (167 unique, success+refusal per new tool), GUI
  screenshots (fa/dark) in `work/multi-round-17/`.
## Multi-round-16 (2026-12-17): AT presentation, AU kids story, AV ad/product
- **AT Presentation** (`presentation.rs`, CLI/MCP
  `presentation`, GUI tab 68 Presentation/Social):
  slides|speaker|pointer|chapters|full; caller slide images
  or PDF pages (optional external `pdftoppm -png -r 150`,
  named MissingTool refusal when absent — PDF support is
  not bundled), title/bullets with staggered reveal,
  300 ms crossfade, speaker PiP (caller clip looped, 4
  corners, name label), caller pointer events
  (dot/ring/arrow/highlight), chapter marks + YouTube
  chapters text file, footer with deck/chapter/slide
  counter/progress, fa digits. Slides without images are
  labelled drawn title/bullet cards, counted.
- **AU Kids story** (`kids_story.rs`, CLI/MCP `kids-story`,
  GUI tab 69 Kids story/Social):
  pages|narration|highlight|sfx|full; caller page images
  (drawn storybook card fallback, counted), caller
  narration (never invented/transcribed; narration action
  refuses without it), word-by-word highlight pill —
  caller word timings win, otherwise evenly spread and
  labelled `estimated` — page SFX presets
  (pop/whoosh/click/riser/impact/notification) synthesised
  by the native audio-synth engine, music gain-ducked
  under narration, page-turn wipe, progress dots.
- **AV Ad/product** (`ad_product.rs`, CLI/MCP `ad-product`,
  GUI tab 70 Ad / product/Social):
  variants|price-cta|logo|crops|full; 15/30 s duration
  variants × platform crops (reels/shorts/tiktok
  720x1280, youtube/x 1280x720, square 1080x1080, portrait
  1080x1350; re-rendered per aspect, not centre-cropped),
  hook 15% + caller scenes 65% + price/CTA end card 20%
  (struck-through old price, pulsing CTA pill), caller
  logo contain-fit top-right, caller music padded per
  variant. Prices/claims/CTA are caller-supplied, never
  invented; price-cta/logo actions refuse without them.
- Counts: **2451 core tests, UI 8, 0 warnings; 164 MCP
  tools, 71 GUI tabs, 217 CLI commands, i18n 1261 strings;
  shapes unchanged 82 = 73 real + 9 plan-only.** Demo,
  MCP smoke (164 unique, success+refusal per new tool),
  GUI screenshots (fa/dark) in `work/multi-round-16/`.
## Multi-round-15 (2026-12-17): AQ live stream, AR repair, AS library
- **AQ Live stream studio** (`live_stream.rs`, CLI/MCP
  `live-stream`, GUI tab 65 Live stream/Social):
  scenes|overlays|countdown|rtmp-plan|record|full; caller
  scenes (camera/screen/media/title/countdown/brb) and
  overlays (lower-third/ticker/top-left/top-right/bug)
  composited natively into a local record MP4 (LIVE bug,
  pulsing countdown disc, fa digits optional, caller audio
  padded to record length; missing camera/screen source =
  labelled placeholder, counted). RTMP is a command PLAN
  only: `<STREAM_KEY>` placeholder, 2 s keyframes
  (sc_threshold 0), CBR + AAC; stream keys are never
  accepted/stored/printed and URLs with an embedded key are
  refused. Nothing was streamed.
- **AR Video repair** (`repair.rs`, CLI/MCP `repair`, GUI
  tab 66 Video repair/Tools): probe|remux|sync|deinterlace|
  fps|full; native MP4 box scan + tolerant ffprobe
  diagnosis (missing moov/mdat, truncation past EOF, A/V
  start diff), stream-copy remux with labelled re-encode
  fallback, audio offset (adelay/setpts) and drift
  (asetpts rescale + aresample async) fix, yadif/bwdif/
  w3fdif deinterlace, fps/minterpolate/blend convert.
  Prep-lane proof applied: an MP4 whose moov is gone cannot
  be repaired by ffmpeg alone and is honestly refused
  (reference-file recovery is a separate feature).
- **AS Media library** (`library.rs`, CLI/MCP `library`,
  GUI tab 67 Media library/Tools):
  scan|rename-plan|rename|organize|duplicates|catalog|full;
  date/camera from native EXIF JPEG parser (photos) >
  ffprobe creation_time > file mtime, labelled per file;
  pattern batch rename ({date}_{time}_{camera}_{seq} etc.)
  and YYYY/YYYY-MM/camera organize, both confirm-gated for
  destructive modes and never overwriting; exact-duplicate
  groups by size + SHA-256 with wasted bytes (near-dup not
  claimed); HTML catalog with ffmpeg thumbnails.
- **2445 core tests / 0 failed** (2309 lib + 136
  integration, incl. new multi_round_15 3/3), UI 8, 0
  warnings both crates, i18n 1226 strings; MCP 161 unique
  (smoke: ok + named refusal per new tool, stderr empty);
  GUI fa/dark screenshots tabs 65/66/67 inspected; demo
  verified (live record + RTMP plan, repair probe/remux/
  full, library plan/catalog/organize + 3 named refusals);
  Windows zip+installer rebuilt (unsigned, ffmpeg not
  bundled, not run-tested). Report:
  work/multi-round-15/REPORT.md.
## Multi-round-14 (2026-12-17): AN animation studio, AO comic/manga, AP audiobook
- **AN Animation studio pro** (`anim_studio.rs`, CLI/MCP
  `anim-studio`, GUI tab 62 Animation studio/Edit):
  rig|lip-sync|walk|full; caller 2D bones (parent chain,
  pose keys, forward kinematics, cycle/missing-parent
  refusals), labelled built-in humanoid template rig when
  no caller bones, lip-sync mouth shapes A/E/I/O/U/M/F/L
  from caller cue timings (explicit shape wins, else first
  letter viseme approximation incl. Persian, never
  transcribed), walk cycle (leg/shin/arm swing, bob,
  ground scroll, travel), caller background/bone sprites,
  blink + cue captions.
- **AO Comic/manga** (`comic.rs`, CLI/MCP `comic`, GUI tab
  63 Comic & manga/Social): panels|bubbles|page-turn|full;
  caller pages/panels/bubbles, panel reveal in comic
  (left-to-right) or manga (right-to-left) reading order,
  speech/thought/shout/caption bubbles with tails, page
  turn leaf composite, caller page/panel images or
  labelled placeholder panels (counted, art never
  invented/fetched).
- **AP Audiobook** (`audiobook.rs`, CLI/MCP `audiobook`,
  GUI tab 64 Audiobook/Audio): build|waveform|info|full;
  caller sources + chapters + cover + title/author/
  narrator into m4b (ipod muxer, M4B brand, attached_pic
  cover, ffmetadata chapters; narrator also in comment
  tag because ipod drops performer) / m4a / mp3, speed
  0.5-3x atempo chain with chapter times scaled,
  loudnorm to caller target (default -18 LUFS) with
  measured correction pass, chapters/cover/metadata read
  back by ffprobe; waveform audiogram video; info probes
  an existing book. Nothing transcribed.
- **2435 core tests / 0 failed** (incl. new multi_round_14
  3/3), UI 8, 0 warnings both crates, i18n 1189 strings;
  MCP 158 unique (smoke: ok + named refusal per new tool,
  stderr empty); GUI fa/dark screenshots tabs 62/63/64
  inspected; demo verified (anim/comic/book.m4b/waveform
  + 3 named refusals); Windows zip+installer rebuilt
  (unsigned, ffmpeg not bundled, not run-tested). Report:
  work/multi-round-14/REPORT.md.
## Multi-round-13 (2026-12-17): AK music video, AL interview, AM travel vlog
- **AK Music video** (`music_video.rs`, CLI/MCP `music-video`,
  GUI tab 59 Music video/Social): beat-cuts|lyric|visualizer|
  colour-pulse|full over caller clips + caller song;
  deterministic onset-flux beats with caller BPM grid
  fallback, beat cuts, caller lyric lines/SRT/LRC with word
  highlight, native FFT spectrum bars, colour pulse/cut
  flash, title/artist card; lyrics never transcribed, no
  music = named refusal.
- **AL Interview** (`interview.rs`, CLI/MCP `interview`, GUI
  tab 60 Interview/Social): auto-switch|lower-thirds|
  quote-cards|full; two caller cameras auto-switched by
  measured RMS audio level (smoothing, ratio, minimum hold),
  other-camera PiP, lower thirds, caller-transcript quote
  cards/captions, both audios mixed + loudnorm; speakers
  are not identified or transcribed, one camera = refusal.
- **AM Travel vlog** (`travel_vlog.rs`, CLI/MCP
  `travel-vlog`, GUI tab 61 Travel vlog/Social): map|
  chapters|speed-ramp|photos|budget|full; drawn caller
  route map (coords/GPX/GeoJSON, no tiles), day chapter
  cards + YouTube chapter text, piecewise speed-ramp time
  integration, Ken Burns photo inserts, caller budget
  cards/totals by currency; places/prices never invented.
- **2426 core tests / 0 failed** (2296 lib + 130 integration,
  incl. new multi_round_13 3/3), UI 8, 0 warnings both
  crates; MCP 155 unique (smoke: ok + named refusal per new
  tool, stderr empty); GUI fa/dark screenshots tabs
  59/60/61 inspected; Windows zip+installer rebuilt
  (unsigned, ffmpeg not bundled, not run-tested). Report:
  work/multi-round-13/REPORT.md.
## Multi-round-12 (2026-12-17): AH stop-motion, AI timelapse, AJ doc scan
- **AH Stop-motion** (`stopmotion.rs`, CLI/MCP `stopmotion`, GUI
  tab 56 Stop motion/Edit): import|onion|hold|camera|full over
  caller capture frames[] or source_dir (natural sort frame2 <
  frame10); onion ghosts prev/next with red/green tint, holds
  (default on twos, per-capture holds[]), smoothstep camera
  pan/zoom keys; nothing captured/detected, no frames = named
  refusal.
- **AI Timelapse** (`timelapse.rs`, CLI/MCP `timelapse`, GUI
  tab 57 Timelapse/Edit): deflicker|day-night|astro|trails|full
  from caller clip/frames[]/source_dir; measured mean-luma
  deflicker (moving-average gains, std before/after reported;
  demo 33.76 -> 3.66), smoothstep day-night exposure+warmth
  ramp, astro average stacking + star-trails lighten blend
  (caller shifts[] or brightest-centroid align), PNG still
  option; not retime speed-up.
- **AJ Doc scan** (`docscan.rs`, CLI/MCP `docscan`, GUI tab 58
  Doc scan/Tools): correct|flip|overlay|full; perspective
  correction from caller corners (native homography warp,
  bilinear), shaded page-flip transitions, caller OCR lines
  highlighted+labelled — no OCR model run, overlay without
  lines = named refusal.
- **2417 core tests / 0 failed** (2290 lib + 127 integration,
  incl. new multi_round_12 3/3), UI 8, 0 warnings both crates;
  MCP 152 unique (smoke: ok + named refusal per new tool,
  stderr empty); GUI fa/dark screenshots tabs 56/57/58
  inspected; Windows zip+installer rebuilt (unsigned, ffmpeg
  not bundled, not run-tested). Report:
  work/multi-round-12/REPORT.md.
## Multi-round-11 (2026-12-17): AE privacy, AF visualizer, AG intro/outro
- **AE Privacy** (`privacy.rs`, CLI/MCP `privacy`, GUI tab 53
  Privacy/Edit): blur|pixelate|blackout|spotlight|punch-in|full
  over caller tracked boxes (keyframe-interpolated, normalised)
  and caller punch-in markers (350 ms ramps); feathered edges,
  labels, boxes stay glued through punch zoom; nothing is
  detected (no face/body recognition), no boxes = named refusal.
- **AF Visualizer** (`visualizer.rs`, CLI/MCP `visualizer`, GUI
  tab 54 Visualizer/Audio): bars|circle|waveform|particles|full,
  native FFT spectrum + RMS from caller audio, reactive
  deterministic particles, caller lyric lines synced by their
  timings with word highlight (never transcribed), styles
  neon|sunset|mono|pastel, transparent .mov option.
- **AG Intro/outro** (`intro_outro.rs`, CLI/MCP `intro-outro`,
  GUI tab 55 Intro-outro/Edit): intro|outro|subscribe|end-screen|
  full; logo reveal zoom|slide|wipe|rings|minimal, drawn
  subscribe button + bell + cursor + confetti (no platform
  assets), end-screen caller cards, themes dark|light|brand.
- Short music/audio is looped to duration (encode -shortest
  pipe-break found in demo and fixed).
- **2411 core tests / 0 failed** (2287 lib + 124 integration,
  incl. new multi_round_11 3/3), UI 8, 0 warnings both crates;
  MCP 149 unique (smoke: ok + named refusal per new tool,
  stderr empty); GUI fa/dark screenshots tabs 53/54/55
  inspected; Windows zip+installer rebuilt (unsigned, ffmpeg
  not bundled, not run-tested on Windows).
  Report `work/multi-round-11/REPORT.md`.
## Multi-round-10 (2026-12-17): AB subtitle editor, AC colour match, AD export farm
- **AB Subtitle editor** (`subtitle_editor.rs`, CLI/MCP
  `subtitle-edit`, GUI tab 50 Subtitles/Edit): check|edit|
  spellcheck|translate|snap|export over srt/vtt/ass via
  interchange; ops shift/split/merge/set-text/delete/insert/
  retime/fix-overlaps; validation (overlap/order/empty/short/
  reading-speed fa15/en20 cps rule-of-thumb/long-line/tiny-gap);
  basic embedded fa/en spellcheck (~200/~250 words + caller
  dictionary, edit-distance suggestions); translate is
  caller-dictionary only (longest phrase, untranslated reported,
  no dictionary = named refusal); waveform-onset snap
  (RMS edges, silent media = not_measured). GUI: real cue-list
  editor (time/text edit, split/merge/delete/insert/shift-all/
  fix-overlaps), cue-span strip + cached waveform peaks.
- **AC Colour match + WB** (`color_match.rs`, CLI/MCP
  `color-match`, GUI tab 51 Color match/Color):
  white-balance|match|skin-protect|kelvin|stats; multi-frame
  measured stats (trimmed mean/std/p99), gray-world gains with
  highlight cap + soft shoulder, green anchor option, match
  affine with corrective second pass, skin-hue protect
  (25° band, saturation-weighted; labelled, no detection),
  kelvin/tint; one baked 33³ LUT, re-measured after render.
  Demo warm cast spread 0.360 -> 0.0045; match mean delta
  0.154 -> 0.093 with skin-protect 0.8.
- **AD Export farm** (`export_farm.rs`, CLI/MCP `export-farm`,
  GUI tab 52 Export farm/Edit): run|plan for youtube/shorts/
  reels/tiktok/x/square/podcast (new export presets x +
  podcast); per platform upload-ready package: media
  (loudnorm to platform LUFS, podcast native mp3 loudnorm),
  optional caption burn, thumbnail, srt+vtt sidecars,
  description.txt (deterministic draft, platform title/desc/
  hashtag limits = caller-editable defaults), QC auto-check
  after render (qc.json), manifest.json. Plan = plan-only,
  verified=false.
- **2398 core tests / 0 failed** (2284 lib + 114 integration,
  incl. new multi_round_10 3/3), UI 8, 0 warnings both crates;
  MCP 146 unique (smoke: ok + named refusal per new tool,
  stderr empty); GUI fa/dark screenshots tabs 50/51/52
  inspected (translated labels, no raw keys); Windows
  zip+installer rebuilt (unsigned, ffmpeg not bundled, not
  run-tested on Windows). Report `work/multi-round-10/REPORT.md`.
## Consolidation (2026-12-17): category nav + Home + palette + docs index
- **GUI reorganise** (`nav.rs` catalogue): flat 49-tab strip
  replaced by Edit/Color/Audio/Shapes/Social/Tools/Settings
  categories + Home dashboard tab 49 (50 tabs); fa/en tool
  search (slug/label/keywords, Arabic-Persian folding, ranked);
  favourites/recent persisted in settings
  (`favourite_tabs`/`recent_tabs`/`recent_projects`, validated,
  old files load); Ctrl+K command palette (actions + all tabs).
- **Home dashboard**: recent projects (missing flagged),
  templates, quick pipeline, doctor OK/WARN/FAIL status,
  favourite/recent chips, counts line. Screenshots fa/dark in
  `work/consolidation/gui/` (home/palette/search, inspected).
- **MCP regression demo** (`work/consolidation/mcp-regression.py`):
  representative call per category (11 categories, 13 calls,
  1 named `unsupported` refusal for kokoro-tts), tools/list
  name-set equality vs embedded 143, stderr empty, real
  outputs verified. Representative, not all 143 individually.
- **Docs index** `docs/INDEX-EN.md` + `docs/INDEX-FA.md`:
  counts single source of truth; stale guide counts fixed
  (73/9 shapes, 143 MCP); README landing page; STATUS tail
  bannered superseded; CLI help gains 16 missing shape
  commands; index shipped in zip + installer (installer also
  gains SCRIPTING/CHANGELOG parity).
- **2391 core tests / 0 failed** (2273 lib + 118 integration),
  UI 8, 0 warnings; MCP 143 unique; Windows zip+installer
  rebuilt (unsigned, ffmpeg not bundled, not run-tested).
  Report: `work/consolidation/REPORT.md`.
## Multi-round-9 (2026-12-17): gaming + cooking + fitness
- **Y Gaming** (core `gaming.rs`): caller kill/highlight
  markers (never detected) planned into merged segments,
  intro/outro cards, facecam PiP layouts (4 corners),
  kill counter + marker banners, beat sync snapping cuts
  to beats detected in caller music (deterministic
  onset-flux, labelled; pulse ring), music looped +
  loudnorm -14 LUFS or segment audio carried. Styles
  neon|esports|minimal. CLI `gaming`, GUI Gaming tab
  (46, بازی), MCP `ali-studio/gaming`.
- **Z Cooking** (core `cooking.rs`): caller recipe step
  cards over clip or board, animated ingredient list,
  per-step timer overlay (real timer_s scaled to step
  screen time, labelled), top-down crop guide (thirds,
  safe margins, centre cross/ring). Styles
  warm|fresh|minimal. CLI `cooking`, GUI Cooking tab
  (47, آشپزی), MCP `ali-studio/cooking`.
- **AA Fitness** (core `fitness.rs`): caller exercises,
  prepare/work/rest interval phases, big timer ring,
  progress counter (exercise x/y, round), synthesized
  cue beeps (3-2-1 + go + rest; beeps, not voice)
  sidechain-ducking caller music, loudnorm -14 LUFS,
  optional dimmed background clip. Styles
  energy|calm|minimal. CLI `fitness`, GUI Fitness tab
  (48, ورزش), MCP `ali-studio/fitness`.
- Demo verified (synthetic media): gaming full 640x360
  10.0s beat-sync + facecam, cooking full 9.83s, guide
  14.0s, fitness full 16.0s 10 beeps ducked; named
  refusals (gaming no markers, cooking guide no source,
  fitness no exercises). Frames visually verified.
- Core **2390 tests passed / 0 failed** (2384 + 3 unit +
  3 integration), UI 6, 0 warnings both crates.
- MCP **143 tools**, scripted session 143/143 unique,
  ok + named refusal per new tool, stderr empty.
- GUI fa-dark screenshots tabs 46/47/48 visually verified.
- Windows zip + NSIS installer rebuilt (unsigned, ffmpeg
  not bundled, not run-tested on Windows).
- Shapes unchanged: 73/82 real-capable, 9 plan-only
  (weights/consent/licence/external-app blockers).
## Multi-round-8 (2026-12-17): event + news + education
- **V Event/wedding** (core `event.rs`): intro titles with
  ornament/double frame, Ken Burns photo film + captions,
  speech-over-music sidechain ducking (reuses
  color_audio::duck_music; `full` pads/trims ducked mix to
  exact film length), deterministic highlight (reuses
  smart_local scoring), credits roll + thanks. Styles
  wedding|birthday|corporate|minimal. CLI `event`,
  GUI Event tab (43), MCP `ali-studio/event`.
- **W News** (core `news.rs`): lower thirds, scrolling
  ticker with channel bug, split-screen interview with name
  cards, weather/map caller-data cards (drawn map panel +
  caller pins, nothing fetched), breaking banner with
  pulsing dot. Styles studio|classic|minimal. CLI `news`,
  GUI News tab (44), MCP `ali-studio/news`.
- **X Education** (core `education.rs`): quiz (read +
  countdown ring + reveal + explanation), flashcards with
  flip animation, lesson chapter cards with progress
  segments, printable worksheet HTML with separate
  answer-key page. Styles classroom|playful|minimal.
  CLI `education`, GUI Education tab (45, درس),
  MCP `ali-studio/education`.
- Demo verified (synthetic media): event full 960x540
  13.3s ducked -14.14 LUFS, duck 6s -14.03 LUFS, highlight
  4s, news full/split/weather, education full 31s +
  worksheet HTML; named refusals (event no title, news
  weather no cities, education quiz no questions).
  Frames visually verified.
- Core **2384 tests passed / 0 failed** (2378 + 3 unit +
  3 integration), UI 6, 0 warnings both crates.
- MCP **140 tools**, scripted session 140/140 unique,
  ok + named refusal per new tool, stderr empty.
- GUI fa-dark screenshots tabs 43/44/45 visually verified.
- Windows zip + NSIS installer rebuilt (unsigned, ffmpeg
  not bundled, not run-tested on Windows).
- Shapes unchanged: 73/82 real-capable, 9 plan-only
  (weights/consent/licence/external-app blockers).
## Multi-round-7 (2026-12-17): whiteboard + meme + tour
- **S Whiteboard** (core `whiteboard.rs`): caller SVG path
  strokes revealed by arc length, PNG line art revealed in
  ink-pixel reading order (labelled not a tracing model),
  text per character (fa shaped), drawn hand+marker following
  the frontier (simple drawing, not a photo), white/chalk/
  paper/dark boards, scene sequencing + keep-previous grid,
  caption pills, caller audio carried. CLI `whiteboard`,
  GUI Whiteboard tab (40), MCP `ali-studio/whiteboard`.
- **T Meme/short pack** (core `meme.rs`): caller clip/still
  + top/bottom impact text (outlined, wrapped, fa), reaction
  PiP pop-in with corner choice, duet split (auto orientation),
  stitch sequence with STITCH badge + countdown bar and
  concatenated audio, caption styles classic/subtitle/bold/
  karaoke (caller words; labelled bold fallback). CLI `meme`,
  GUI Meme tab (41), MCP `ali-studio/meme`.
- **U Tour** (core `tour.rs`): caller photos, Ken Burns +
  crossfade, room label cards, progress segments, feature
  chips, intro/outro price/feature/contact cards (fa digits
  optional), floorplan markers lighting in caller order with
  pulse, numbered discs, label pills and connecting path —
  positions caller-supplied, never detected. CLI `tour`,
  GUI Tour tab (42), MCP `ali-studio/tour`.
- Demo verified (synthetic media): whiteboard 960x540 8.6s
  3 scenes, meme caption/reaction/duet 3s + stitch 6s,
  tour 960x540 13.8s 3 photos/3 markers; named refusals
  (bad board, duet without partner, tour without photos).
- Core **2378 tests passed / 0 failed** (2371 + 4 unit +
  3 integration), UI 6, 0 warnings both crates.
- MCP **137 tools**, scripted session 137/137 unique,
  ok + named refusal per new tool, stderr empty.
- GUI fa-dark screenshots tabs 40/41/42 visually verified.
- Windows zip + NSIS installer rebuilt (unsigned, ffmpeg
  not bundled, not run-tested on Windows).
- Shapes unchanged: 73/82 real-capable, 9 plan-only
  (weights/consent/licence/external-app blockers).
## Multi-round-6 (2026-12-16): map route + lyric video + sports
- **P Map route** (core `map_route.rs` + shared `raster.rs`
  RGBA canvas): caller GPX (trkpt>rtept>wpt, ele/name,
  DOCTYPE/ENTITY refused) / GeoJSON (LineString/Multi/
  Feature/Collection, [lon,lat]) / inline coords on a native
  drawn-map style dark|light|terrain|blueprint (graticule,
  compass, scale bar — no tiles downloaded, not real
  cartography); animated reveal by distance, travelling
  head pulse, pins/markers, haversine distance + elevation
  counters, follow camera, fa digits. Antimeridian jump
  refused. GUI Map tab (tab 37).
  CLI `map-route <route|info>`.
- **Q Lyric video** (core `lyric_video.rs`): caller lines /
  SRT / LRC (word timings caller or proportional-labelled;
  lyrics never invented/transcribed), kinetic|karaoke|
  minimal|bold typography, fa shaping, native radix-2 FFT
  spectrum bars (Hann, log bands, decay smoothing), beat
  pulse from deterministic onset-flux on own PCM buckets
  (near-silent = labelled no-pulse, render continues) or
  caller BPM; gradient/image background, audio muxed.
  GUI Lyrics tab (tab 38).
  CLI `lyric-video <kinetic|karaoke|visualizer|full>`.
- **R Sports** (core `sports.rs`): caller annotations
  arrow|circle|ellipse|spotlight|line|zone|label with
  normalised coords + interpolated track points (never
  detected), draw-on + fade; freeze segments hold frame and
  draw annotations (audio silence-padded to stretched
  duration); scorebug classic|minimal|broadcast, positions,
  score events, running clock, fa team names.
  GUI Sports tab (tab 39).
  CLI `sports <telestrate|freeze|scorebug|full>`.
- MCP `map-route` + `lyric-video` + `sports` (**134 tools**,
  scripted 134/134 unique, stderr empty; ok + named refusal
  per new tool).
- Tests: core **2371 passed / 0 failed** (2360 + 11:
  raster 2, map 2, lyric 2, sports 2 unit, 3 integration),
  UI 6, 0 warnings. Demo: GPX route 960x540 5 s (118.7 km
  Kabul-Jalalabad, fa digits), GeoJSON follow, lyric full
  8 s with synth song + SRT, karaoke LRC, sports full
  4 s + 1.5 s freeze = 5.5 s with audio, 3 named refusals;
  frames visually verified. GUI fa-dark Xvfb screenshots
  verified (Map/Lyrics/Sports tabs).
- Windows zip + NSIS installer rebuilt at end of round
  (sizes/hashes in work/multi-round-6/REPORT.md). Unsigned,
  ffmpeg not bundled, not run-tested on Windows — owner test
  owed. 73/82 shapes real, 9 plan-only; weights/licence
  owner decisions unchanged.

## Multi-round-5 (2026-12-16): podcast + tutorial + dataviz
- **M Podcast** (core `podcast.rs`): `align` multitrack voice
  alignment by waveform cross-correlation (shared audio
  required, uncorrelated refused not_measured); `mix`
  per-track offset/gain/pan, loudnorm -16 LUFS + measured
  correction pass, chapters embedded; `clean` /
  `transcript-edit` caller word timings (conservative en/fa
  fillers, explicit cuts, words re-timed, chapters remapped;
  no transcript refused, timings never invented) or measured
  silence shrink; `chapters` caller/auto-from-silence,
  ffmetadata embed ffprobe-verified, YouTube text;
  `audiogram` cover/gradient + animated waveform +
  fa-shaped title. GUI Podcast tab (tab 34).
  CLI `podcast <align|mix|clean|chapters|audiogram|transcript-edit>`.
- **N Tutorial** (core `tutorial.rs`): caller events only,
  never detected — cursor highlight ring + click pulse,
  smoothstep zoom-to-region keyframes, keystroke label bar
  (fa shaped), tracked sensitive-region blur; annotations
  mapped through zoom crop; native Rust raster at capped
  working size (frames in RAM, bilinear zoom softens —
  labelled). GUI Tutorial tab (tab 35).
  CLI `tutorial <cursor|zoom|keys|blur|full>`.
- **O Dataviz** (core `dataviz.rs`): animated
  bar/line/pie-donut/counter native Rust raster from caller
  CSV/JSON/inline data, fa labels + fa digits; MP4/WebM or
  transparent MOV (qtrle/ProRes alpha re-probed;
  transparent WebM refused — VP9/AV1 alpha dropped,
  measured). GUI Charts tab (tab 36).
  CLI `dataviz <bar|line|pie|counter>`.
- MCP `podcast` + `tutorial` + `dataviz` (**131 tools**,
  scripted 131/131 unique, stderr empty; ok + named refusal
  per new tool).
- Tests: core **2360 passed / 0 failed** (2346 + 14:
  podcast 4, tutorial 4, dataviz 3 unit, 3 integration),
  UI 6, cargo check --all-targets both crates 0 warnings.
  Demo: align offset -700 ms corr 1.000, mix -16.24 LUFS
  with fa chapters embedded, clean/transcript-edit,
  audiogram 720x720, tutorial full 640x360 120 frames,
  charts 960x540 + transparent argb MOV, 3 named refusals.
  GUI fa-dark Xvfb screenshots verified
  (Podcast/Tutorial/Charts tabs).
- Windows zip + NSIS installer rebuilt at end of round
  (sizes/hashes in work/multi-round-5/REPORT.md). Unsigned,
  ffmpeg not bundled, not run-tested on Windows — owner test
  owed. 73/82 shapes real, 9 plan-only; weights/licence
  owner decisions unchanged.

## Multi-round-4 (2026-12-16): HDR + retime + scale
- **J HDR** (core `hdr.rs` + shared `render_util.rs` colour
  probe): `info` reads primaries/transfer/matrix/range,
  pix_fmt/bit depth, mastering-display + MaxCLL/MaxFALL SEI
  from first-frame side data (stream probe alone misses it);
  `tonemap` PQ/HLG -> SDR BT.709 via prep-proven chain
  (zscale linear 100-nit reference, float RGB gamut convert,
  tonemap operator hable/mobius/reinhard/gamma/linear/clip
  with measured peak, raw intermediate so mastering/CLL boxes
  do not leak into the SDR file; SDR input refused unless
  force, untagged force assumes PQ explicitly); `to-hdr`
  SDR -> 10-bit BT.2020 PQ (mastering/CLL SEI written +
  re-probed) or HLG via linear exposure expansion, labelled
  HDR-ish, no invented highlights; `scopes`
  histogram/waveform/vectorscope + signalstats on native
  bit-depth planes (10-bit Y values reported raw, no 8-bit
  down-conversion). Dolby Vision/HDR10+ dynamic metadata not
  handled; zscale/libzimg required (doctor lists it), named
  missing_tool otherwise. GUI HDR tab (tab 31).
  CLI `hdr <info|tonemap|to-hdr|scopes>`.
- **K Retime** (core `retime.rs`, distinct from timeline
  clip-speed `retime_sync`): `slowmo`/`interpolate` via
  minterpolate mci/blend/dup (+ mc/me/search/scene-detect)
  or framerate linear; tpad-clone + trim fixes the
  minterpolate tail loss (prep-proven, durations measured
  exact); `blend` tmix frame blending (ghosting labelled);
  `timelapse` speed-up or every-Nth-frame; `hyperlapse`
  stabilise-first (vidstab two-pass, deshake fallback
  labelled) then speed-up + crop zoom; atempo audio stretch
  or labelled drop; fps/duration/frame count measured.
  Classic block motion estimation — occlusions warp, no AI.
  GUI Retime tab (tab 32).
  CLI `retime <slowmo|interpolate|blend|timelapse|hyperlapse>`.
- **L Scale** (core `scale.rs`): resize/upscale/downscale
  lanczos/spline/bicubic/bilinear/area/gauss/sinc/neighbor,
  denoise-before-scale hqdn3d/nlmeans, unsharp post sharpen;
  `superres` classical denoise + spline + CAS/unsharp chain
  labelled NOT AI; `fit` letterbox pad colour, `fill-crop`
  centre-crop, `blur-bars` blurred darkened aspect-fill
  background; SDR colour tags preserved through tmix/overlay
  (setparams), HDR source labelled (tonemap first). GUI
  Scale tab (tab 33; env seeds ALI_STUDIO_UPSCALE_* because
  ALI_STUDIO_SCALE is UI scale).
  CLI `scale <resize|upscale|downscale|superres|fit|fill-crop|blur-bars>`.
- MCP `hdr` + `retime` + `scale` (**128 tools**, scripted
  128/128 unique, stderr empty; ok + named refusal per new
  tool).
- Tests: core **2346 passed / 0 failed** (2334 + 12:
  render_util 1, hdr 3, retime 3, scale 2 unit, 3
  integration), UI 6, cargo check --all-targets 0 warnings.
  Demo 16 verified outputs (640x360 3 s source: HDR PQ/HLG
  10-bit, tonemapped SDR, scopes, slowmo 12 s, interp 60 fps,
  blend, timelapse/hyperlapse 0.5 s, upscale 1280x720,
  superres 1920x1080, downscale, fit/fill/blur-bars
  540x960). GUI fa-dark Xvfb screenshots verified
  (HDR/Retime/Scale tabs).
- Windows zip + NSIS installer rebuilt at end of round
  (sizes/hashes in work/multi-round-4/REPORT.md). Unsigned,
  ffmpeg not bundled, not run-tested on Windows — owner test
  owed. 73/82 shapes real, 9 plan-only; weights/licence
  owner decisions unchanged.

## Multi-round-3 (2026-12-16): tracker + object removal + green screen
- **G Point tracker** (core `tracker.rs` + shared
  `frameio.rs`): native Rust template matching — NCC search
  with integral images, velocity prediction, parabolic
  subpixel refinement, occlusion confidence (peak below
  threshold reports predicted position, search widens for
  re-acquire, template not updated), optional slow template
  update, up to 8 points. `attach` pins overlay image /
  Persian text (Vazirmatn, shaped) / marker to the track,
  hidden while occluded unless asked; `stabilise` smooths
  the trajectory (moving average) with bilinear zoom-crop,
  clamped frames counted. Caller track accepted. Translation
  only — no scale/rotation invariance, labelled; flat patch
  refused by name. Working size default <=960x540, whole clip
  in RAM with named caps (3600 frames / 768 MiB). GUI Tracker
  tab (tab 28). CLI `tracker <track|attach|stabilise>`.
  Demo mean confidence 0.99998 on a moving noise patch.
- **H Object removal** (core `inpaint.rs`): caller
  rect/ellipse/image mask, static or following a tracked
  point (own tracker) or caller track. Classical inpaint
  labelled: temporal neighbour fill first (same pixel from
  nearest unmasked frame; demo tracked removal 100%
  temporal), fast-marching diffusion fill for the rest,
  feathered composite. `delogo` (ffmpeg delogo/removelogo)
  at full source resolution for static logos, box must sit
  inside frame; `wire` thin-mask mode. No model — texture
  smears where no temporal source exists. GUI Remove tab
  (tab 29). CLI `object-remove <remove|delogo|wire>`.
- **I Green-screen studio** (core `greenscreen.rs`): chroma
  key in yuva444p (prep-lane proof: 420 fringe, similarity
  0.01 does not key exact green — default 0.10), matte
  choke (erosion cancels the 1px alpha expansion) + feather
  (gblur), despill after key (before destroys the key),
  light wrap from inner edge band (alpha minus eroded
  alpha; alphamerge+overlay — maskedmerge mixed the whole
  frame in testing), virtual background replace / blur-bg
  from caller plate (image or looping video), matte
  PNG/video, transparent qtrle `.mov`, `sample`/`auto` key
  colour, subject % measured frame 0 (demo 17.4%). Key to
  MP4 without plate refused (no alpha). GUI Green screen
  tab (tab 30). CLI `green-screen <key|blur-bg|matte|sample>`.
- MCP `tracker` + `object-remove` + `green-screen`
  (**125 tools**, scripted 125/125 unique, stderr empty;
  ok + named refusal per new tool).
- Tests: core **2334 passed / 0 failed** (2319 + 15:
  frameio 2, tracker 4, inpaint 3, greenscreen 3 unit,
  3 integration), UI 6, 0 warnings both crates. Demo
  verified 9 outputs + 3 refusals exit 2, frames visually
  checked. GUI fa-dark Xvfb screenshots verified
  (Tracker/Remove/Green screen tabs).
- Windows zip + NSIS installer rebuilt at end of round
  (sizes/hashes in work/multi-round-3/REPORT.md). Unsigned,
  ffmpeg not bundled, not run-tested on Windows — owner test
  owed. 73/82 shapes real, 9 plan-only; weights/licence
  owner decisions unchanged.
## Multi-round-2 (2026-12-16): grade + restore + 360
- **D Colour grading** (core `grade.rs`): lift/gamma/gain
  wheels per RGB channel (ASC-CDL-style formula), master +
  R/G/B curves (Fritsch-Carlson PCHIP in Rust), saturation,
  HSL secondary qualifier approximation (hue band, smoothstep
  falloff, no spatial matte — labelled), all composed in Rust
  into a generated 33^3 `.cube` LUT applied via lut3d
  tetrahedral. `curves` action uses ffmpeg curves (pchip).
  Shot `match` measures source/reference frame mean/std in
  Rust, bakes clamped affine match into the LUT, re-measures
  output (demo mean-delta 0.168 -> 0.006). `lut-export`,
  `stats` (mean/std + 16-bucket luma histogram). GUI Grade
  tab (tab 25). CLI `grade <grade|curves|match|lut-export|stats>`.
- **E Audio restoration** (core `restore.rs`): declip
  (adeclip), declick (adeclick), mains hum 50/60 Hz
  (bandreject fundamental + harmonics 2-4), wind (highpass +
  EQ + afftdn), denoise, dialogue presets clarity/warm/
  podcast/broadcast (EQ/comp/de-esser approx + loudnorm),
  composable `chain` (<=8 steps, one pass). Before/after
  measured in Rust: peak/RMS/clipped %/click estimate/
  Goertzel hum/LUFS (demo clipped 62% -> 0%, hum50
  -19.2 -> -63.2 dB). Classic DSP, no model. GUI Restore
  tab (tab 26). CLI `restore <...|chain|analyze>`.
- **F 360 video** (core `video360.rs`): equirect/hequirect
  reframe to flat with yaw/pitch/roll/h_fov keyframes
  (smoothstep, shortest-path yaw, per-frame sendcmd deltas
  — v360 commands are additive, prep-lane proof), little
  planet / tunnel (stereographic pitch -90/+90, h_fov 180),
  VR180 equirect->hequirect and hequirect->flat, horizon
  `stabilise` counter-rotating a caller roll track (no
  horizon model — refuses without data), `info` spherical
  metadata probe. Mono only; metadata not written (labelled).
  GUI 360 tab (tab 27). CLI `video360 <reframe|planet|vr180|stabilise|info>`.
- MCP `grade` + `restore` + `video360` (**122 tools**,
  scripted 122/122 unique, stderr empty; ok + named refusal
  per new tool).
- Tests: core **2319 passed / 0 failed** (2305 + 14: grade
  5 unit, restore 3 unit, video360 3 unit, 3 integration),
  UI 6, 0 warnings. Demo script verified 12 outputs +
  3 refusals exit 2. GUI fa-dark Xvfb screenshots verified
  (Grade/Restore/360 tabs).
- Windows zip + NSIS installer rebuilt at end of round
  (sizes/hashes in work/multi-round-2/REPORT.md). Unsigned,
  ffmpeg not bundled, not run-tested on Windows — owner test
  owed. 73/82 shapes real, 9 plan-only; weights/licence
  owner decisions unchanged.
## Multi-round (2026-12-16): draw + node graph + scripting
- **A Drawing/animation** (core `draw_anim.rs`): frame-by-frame
  vector drawing model (brush/eraser/line/rect/ellipse/polygon,
  normalised coords, per-frame holds), CPU distance-field
  rasteriser (2x supersample, straight alpha, eraser =
  destination-out), onion skin (prev red / next green ghosts,
  exports clean), PNG-sequence export -> MP4 via shared
  `render_frames`, and `shape-render` through the 13 existing
  animation shapes (pencil2d keyframes derived from exported
  frames; non-animation shapes refuse by name). GUI Draw tab
  (tab 22, fa/en): canvas, tools, colour/swatches, frame strip,
  play preview, undo/redo, export MP4/PNG/frame/shape.
  CLI `draw-anim <render|frames|frame-png|shape-render|validate|demo>`.
  Demo: 24-frame bouncing ball 960x540 12fps -> MP4 1.992s
  verified, same via pencil2d shape-render 1.992s.
  Limit: hand-rolled PNG encoder is uncompressed (frames are
  large on disk; scratch sequence removed unless kept).
- **B Node graph** (core `node_graph.rs`): DAG of
  source/effect/shape/decorate/merge/output nodes, validated
  (arity, cycles named, dead ends refused, output!=source,
  plan-only shapes named with blocker). Effect runs collapse
  into ONE ffmpeg pass per segment; fan-out materialises once;
  fan-in only via merge (transitions); shape nodes dispatch
  `execute_real` (upstream overrides source keys/real_clips);
  no-effect output is a labelled copy. Persisted in
  `.aliproject` (`node_graph`, additive, old files load, empty
  omitted; broken graphs still open for fixing). GUI Nodes tab
  (tab 23): centre canvas replaces preview, drag/pan/zoom,
  port-click wiring with live validation log, palette for all
  20 effect kinds + shape/decorate/merge, params JSON editor,
  validate/execute, per-node status badges; autosave/save/load
  wired (timeline undo does not cover the graph — labelled).
  CLI `node-graph <validate|run>`. Demo: src->eq->blur->
  baocut->fade_out->out 640x360 2.000s verified, -14.54 LUFS.
  Limit: archive `.alipack` path rewriting does not yet cover
  node-graph source paths.
- **C Scripting** (core `script.rs`, docs/SCRIPTING.md):
  sandboxed **Rhai 1.27** (pure Rust; mlua/Lua also builds on
  MSRV but vendored Lua is C — rejected to stay all-Rust).
  Host API only (clips/media/rename_clip/trim/move/split/
  delete/set_enabled/set_speed/add_marker/set_media_path/
  batch_add/log/pad/frames/seconds); no file/process/network.
  Transactional on a project clone, dry-run default, apply
  only to a different output project; caps: 256 KiB source,
  operations, wall-clock 5s/30s, log/mutation/return caps.
  GUI Script tab (tab 24): editor, examples, dry-run/apply
  (undo snapshot on apply). CLI `script <file.rhai> ...`.
  Demo: batch rename scene_01..03 dry-run + apply, input
  untouched, overwrite-onto-input refused exit 2.
- MCP `draw-anim` + `node-graph` + `script` (**119 tools**,
  scripted 119/119 unique, stderr empty; ok + refusal per new
  tool: non-animation shape `input`, cycle `input` naming
  nodes, sandbox `open_file` not found).
- Tests: core **2305 passed / 0 failed** (2289 + 16: draw
  7 unit + 1 integration, node-graph 4 unit + 1 integration,
  script 3 unit; one full-suite run hit /tmp-full from
  uncompressed draw frames — cleaned, test now cleans up,
  remaining binaries rerun green), UI 6, 0 warnings both
  crates (`cargo check --all-targets`). GUI fa-dark Xvfb
  screenshots verified (Draw/Nodes/Script tabs).
- Windows zip + NSIS installer rebuilt at end of round
  (sizes/hashes in work/multi-round/REPORT.md). Unsigned,
  ffmpeg not bundled, not run-tested on Windows — owner test
  owed. 73/82 shapes real, 9 plan-only; weights/licence
  owner decisions unchanged.
## Archive round (2026-12-16)
- Project archive bundle `.alipack` (core `archive.rs`, NO
  weights): deterministic uncompressed ustar written/read in
  native Rust (no zip/tar dependency), SHA-256 manifest
  (streaming hash implemented in-tree, test-vector verified).
  Pack collects timeline/sequence clip sources, media bin
  (+proxy/thumbnail), pipeline source/SRT, and font/LUT/
  caption/media paths referenced from shape specs and clip
  metadata; identical content dedupes; project paths rewritten
  bundle-relative (`media/`, `fonts/`, `luts/`, `captions/`).
  Missing assets refuse pack unless `allow_missing` (named in
  manifest + result, paths left untouched).
- Verify/list/checksum re-hash every entry (verdict pass|fail,
  mismatches/missing named, unlisted entries flagged).
  Unpack verifies first, extracts traversal-safe (absolute,
  `..`, duplicate and non-regular entries refused), relinks
  project paths to the restore dir and reports still-missing.
- Snapshots/version history (content hash in filename),
  clip diff between two projects (added/removed/changed;
  identity = track kind+name + clip name + source basename,
  rename reads as remove+add), media consolidation (only
  used media; trim to used span + handles re-encoded and
  labelled, whole-file use copies losslessly, clip in-points
  shifted, unused bin entries dropped and named, saved bytes
  measured).
- CLI `archive <pack|unpack|verify|list|snapshot|snapshots|diff|consolidate|checksum>`;
  GUI Archive tab (tab 21, fa/en, env seeds
  ALI_STUDIO_ARCHIVE_*; empty project field packs the current
  editor project); MCP `ali-studio/archive` (**116 tools**,
  scripted 116/116 unique, stderr empty, verify ok,
  bogus-action isError `input`).
- Demo verified (exit 0): pack 5 entries (project + main.mp4
  + subs.srt + fake.ttf + look.cube), verify pass, one flipped
  byte -> verdict fail with the media entry named, unpack
  relinked clip/SRT/font paths exist, snapshot
  before-export-<hash>, diff added outro + in-point change,
  consolidate 8s source used 2..4s + 500ms handles -> 3.04s
  file, saved 410505 B; bogus action refusal exit 2.
  Tests: core **2289 passed / 0 failed** (2284 + 4 archive
  unit + 1 integration), UI 6, 0 warnings both crates.
  GUI fa-dark Xvfb screenshot verified (Archive tab).
- Windows zip rebuilt: ali-studio.exe 35,282,432 B +
  ali-studio-ui.exe 23,789,568 B, zip 20,195,226 B sha256
  7e0ab237...a422, testzip clean; NSIS installer rebuilt
  13,825,661 B. Unsigned, ffmpeg not bundled, not run-tested
  on Windows — owner test owed.
- Limits: bundle is uncompressed (media dominates size;
  zip the .alipack externally if needed); consolidation span
  is min..max used (gaps inside the span are kept, not
  segment-exact); diff has no clip IDs to match on;
  snapshot stores the .aliproject only, not media;
  9 shapes plan-only; weights/licence owner decisions unchanged.
## QC round (2026-12-16)
- Delivery QC checker (core `qc.rs`, measured, NO weights,
  NOT AI): blackdetect/freezedetect/silencedetect ranges in
  one decode pass (black head/tail fail, freeze warn,
  silence gaps warn; freeze deduped against black, EOF
  freeze/silence clamped), loudnorm integrated LUFS + true
  peak + LRA, codec/pix_fmt/aspect/fps/VFR/container,
  caller SRT caption overlaps + invalid cues + reading
  speed (fa 15/20, en 20/25 chars/s warn/fail, labelled
  rules of thumb) + line length + approximate safe-zone
  caption position (social fractions). Verdict pass|warn|fail
  per check with measured vs expected; fail verdict is a
  result (CLI exit 0), refusals exit 2. JSON + HTML reports.
- Broadcast presets: youtube -14 LUFS, tv -23 (EBU R128,
  16:9), podcast -16, social -14 9:16; target/true-peak
  overridable. Auto-fix: trim head/tail black+silence +
  two-pass loudnorm (measured on source), re-check written
  file and report fixed verdict.
- CLI `qc <check|fix> --source clip.mp4 [--out report.html|fixed.mp4] [--preset ...] [--srt subs.srt]`;
  GUI QC tab (tab 20, fa/en, env seeds ALI_STUDIO_QC_*);
  MCP `ali-studio/qc` (**115 tools**, scripted 115/115
  unique, stderr empty, check ok, bad-preset isError `input`).
- Demo verified (exit 0): synthetic 8s clip check verdict
  fail (7 pass/5 warn/3 fail, -12.37 LUFS, black 0-1000 +
  7000-7960 ms), HTML+JSON reports, caption overlap fail +
  safe-zone warn; fix kept 1000-7000 ms + loudnorm ->
  fixed verdict warn, 6000 ms, -13.66 LUFS; cinema preset
  refusal exit 2. Tests: core **2284 passed / 0 failed**
  (2277 + 6 qc unit + 1 integration), UI 6, 0 warnings both
  crates. GUI fa-dark Xvfb screenshot verified (QC tab;
  libxkbcommon-x11-0 apt-reinstalled after VM restart).
- Windows zip rebuilt: ali-studio.exe 34,891,776 B +
  ali-studio-ui.exe 23,486,976 B, zip 19,959,867 B sha256
  c50b2c7c...f3786, testzip clean; NSIS installer rebuilt
  13,653,249 B sha256 815be1ed...d83f. Unsigned, ffmpeg not
  bundled, not run-tested on Windows — owner test owed.
- Limits: blackdetect pix_th=0.10 flags near-black;
  freezedetect n=-30dB can flag slow/static content
  (testsrc2 segments read as freeze in demo, warn only);
  loudnorm fix measurement is on the untrimmed source
  (re-check verifies, demo -13.66 vs -14 target);
  reading-speed/safe-zone labelled approximations;
  9 shapes plan-only; weights/licence owner decisions unchanged.
## Social round (2026-12-16)
- Social tools (core `social.rs`, NO weights, NOT AI):
  approximate TikTok/Reels/Shorts safe-zone overlays (GUI
  preview overlay from core fractions + burned still/video/
  blank canvas; format=rgba so drawbox alpha blends),
  caption style pack hormozi (word-pop uppercase) / karaoke
  (\\kf fill) / minimal (small boxed) / bold from caller
  SRT/cues/word timings (even word split labelled when no
  timings), libass ASS burn with labelled drawtext fallback,
  hook headline templates fa/en (question/number/warning/
  curiosity/pov/mistake/before-after/plain), burned progress
  bar (lavfi colour bar scale eval=frame + overlay — drawbox
  `t` is thickness, not time, prep-lane disproof), loop-point
  detection (dHash first-frame similarity scan over last 50%,
  best point + optional trimmed copy), thumbnail A/B variants
  (frame times x colour grades x headline positions), and
  title/hashtag/description draft from caller transcript by
  deterministic keyword frequency (labelled not AI).
- CLI `social <safe-zone|captions|hook|progress-bar|loop-detect|thumbnails|draft> ...`;
  GUI Social tab (tab 19, fa/en, env seeds ALI_STUDIO_TAB=social /
  ALI_STUDIO_SOCIAL_*); MCP `ali-studio/social` (**114 tools**,
  scripted 114/114 unique, stderr empty, draft ok, bad-platform
  isError `input`).
- Demo verified (exit 0, frames visually checked): safe-zone
  still + blank canvas, 4 caption styles, fa hook, progress
  bar, 4 thumbnail variants, loop point 2500 ms similarity
  1.0 on synthetic loop + trimmed copy, fa/en drafts;
  myspace platform refusal exit 2.
- Tests: core **2277 passed / 0 failed** (2269 + 6 social unit
  + 2 integration), UI 6, 0 warnings both crates. GUI fa-dark
  Xvfb screenshot verified (Social tab, safe-zone overlay on
  preview).
- Windows zip rebuilt: ali-studio.exe 34,679,296 B +
  ali-studio-ui.exe 23,324,160 B, zip 19,829,885 B sha256
  2ee0fab4…bd39b7, testzip clean; NSIS installer rebuilt
  13,577,693 B. Unsigned, ffmpeg not bundled, not run-tested
  on Windows — owner test owed.
- Limits: safe zones approximate (platforms move UI); caption
  word timing even-split without caller timings; dHash loop
  similarity coarse (flat frames hash alike); draft is
  keyword frequency + templates, edit before posting;
  9 shapes plan-only; weights/licence owner decisions unchanged.
## Photo round (2026-12-16)
- Photo tools (core `photo.rs`, NO weights): Ken Burns slideshow
  (per-photo pan/zoom on 2x supersampled canvas, xfade
  transitions landing on screen-time boundaries, optional
  music trimmed/faded, LUFS measured), collage grids (xstack,
  auto grid, gaps/background fill, per-cell Ken Burns, still
  PNG or video), before/after animated slider (geq alpha mask
  + white divider, ping-pong/forward/reverse, horizontal/
  vertical, optional labels via textfile), photo beat-sync
  (cuts on measured music beats — deterministic onset-flux,
  beats-per-photo, photo cycling, transition clamped to the
  shortest beat interval with a note), parallax from a caller
  grayscale depth map (native Rust per-pixel depth
  displacement, bilinear, bright = near; depth edges smear —
  named), EXIF orientation parsed in Rust (JPEG APP1 / PNG
  eXIf / TIFF IFD0 tag 0x0112, both endians) and applied with
  explicit transpose/flip on -noautorotate decode in every
  action, reported per photo (stored -> display dims).
- CLI `photo <slideshow|collage|before-after|beat-sync|parallax|orient> --out ... [photos...]`;
  GUI Photo tab (tab 18, fa/en, env seeds ALI_STUDIO_TAB=photo /
  ALI_STUDIO_PHOTO_*); MCP `ali-studio/photo` (**113 tools**,
  scripted 113/113 unique, stderr empty, parallax-without-depth
  isError `input`). Also fixed: GUI emit() source guard now
  exempts Photo and the previously-missing AudioSynth/RenderVfx
  commands (source-less music/VFX were silently refused).
- Demo verified (exit 0, frames visually checked): slideshow
  4 photos incl. EXIF-6 phone photo 10000 ms, collage video
  3000 ms + still PNG, before/after 4000 ms with labels,
  beat-sync 8000 ms at measured 120.0 BPM, parallax 4000 ms,
  orient 800x400 stored -> 400x800 display (red top/blue
  bottom pixel-checked); parallax-without-depth refusal named.
- Tests: core **2269 passed / 0 failed** (2259 + 8 photo unit
  + 2 integration), UI 6, 0 warnings both crates. GUI fa-dark
  Xvfb screenshot verified (Photo tab, slideshow seeded).
- Windows zip rebuilt: ali-studio.exe 34,373,632 B +
  ali-studio-ui.exe 23,102,464 B, zip 19,650,861 B sha256
  04a48027…80047, testzip clean; NSIS installer rebuilt
  13,452,387 B. Unsigned, ffmpeg not bundled, not run-tested
  on Windows — owner test owed.
- Limits: EXIF search bounded to first 1 MiB / JPEG+PNG+TIFF
  (WebP EXIF not parsed, reported as none); parallax needs a
  caller depth map (no depth model), clamp sampling smears at
  depth edges; beat detection is onset-flux, not a trained
  tracker; Ken Burns is zoompan (2x supersample mitigates
  jitter, not eliminated); 9 shapes plan-only; weights/licence
  owner decisions unchanged.
## Audio-synth round (2026-12-16)
- Native Rust DSP audio synthesis (core `audio_synth.rs`, NO
  weights/samples): procedural music (calm/epic/happy/dark
  moods, chord progressions, detuned pad + bass + arpeggio +
  seeded pentatonic motif + synth kick/snare/hats, BPM/key/
  duration/seed, deterministic), SFX (whoosh/pop/click/riser/
  impact/notification via oscillators + state-variable
  filtered noise), metronome with count-in bars (distinct
  pitch) and count-in-only mode. 44.1 kHz stereo; WAV written
  by Rust, MP3/M4A/OGG/FLAC piped to ffmpeg.
- Voice effects via ffmpeg filter chains: pitch
  (aresample+asetrate+atempo, semitones -12..12, duration
  preserved), robot (afftfilt phase-zeroing), echo (aecho,
  tail extends duration, measured), telephone (300-3400 Hz
  band + compressor). Video stream copied for mp4/mov/mkv.
- Every output ffprobe-verified; integrated LUFS measured on
  the written file (loudnorm analysis); very short SFX
  (pop/click) honestly report lufs null (gating), peak/RMS
  from the synth buffer / volumedetect.
- CLI `audio-synth <music|sfx|voice|metronome> --out ...
  [--mood ...] [--preset ...] [--source ...] [--bpm N]
  [--key Am] [--duration <s>] [--semitones N] [--bars N]
  [--count-in-bars N]`; GUI Audio tab (tab 17, fa/en, env
  seeds ALI_STUDIO_TAB=audio / ALI_STUDIO_AUDIO_*); MCP
  `ali-studio/audio-synth` (**112 tools**, scripted 112/112
  unique, stderr empty, bogus preset isError `input`).
- Demo verified (exit 0): 4 moods 8-10 s (LUFS -10.8..-12.3),
  6 SFX, metronome 4 bars + count-in-only, voice
  pitch/robot/echo/telephone on synthetic source; unknown
  mood refusal named in demo log.
- Tests: core **2259 passed / 0 failed** (2250 + 8 audio unit
  + 1 integration), UI 6, 0 warnings both crates. GUI fa-dark
  Xvfb screenshot verified (Audio tab, epic mood seeded).
- Windows zip rebuilt: ali-studio.exe 34,029,056 B +
  ali-studio-ui.exe 22,891,520 B, zip 19,474,984 B sha256
  e61780cd…6236b4, testzip clean; NSIS installer rebuilt
  13,344,549 B sha256 12b4fc8f…4b560. Unsigned, ffmpeg not
  bundled, not run-tested on Windows — owner test owed.
- Limits: procedural music is simple synthesis (no samples,
  no humanisation beyond seeded motif; peak-normalised, not
  loudness-targeted — duck under voice with existing tools);
  robot/telephone are stylised approximations; 9 shapes
  plan-only; weights/licence owner decisions unchanged.
## Particles/VFX round (2026-12-16)
- Native Rust CPU particles + VFX (core `vfx.rs`, NO GPU/
  browser, deterministic seeded RNG — same seed, same render):
  particle simulator (prewarmed, drag, turbulence, terminal
  velocity) with fire / sparkles / snow / confetti presets,
  emitter keyframes (normalised x/y + rate), gravity + wind
  overrides, tint override, peak-particle count reported.
- Procedural light leak (drifting warm/magenta screen gradients)
  and lens flare (core, halo, anamorphic streak, ghost discs);
  glitch (bursty slice offsets, RGB shift, block corruption),
  RGB split, scanlines (rolling bar), VHS (chroma smear,
  desaturate, line jitter, tracking band, grain), film grain,
  anime speed lines. Pixel effects without a clip run over a
  labelled test pattern.
- Bases: caller clip (ffmpeg rawvideo decode, centre-crop to
  canvas, looped, source audio kept in MP4), gradient
  background, or transparent alpha. Alpha out: .mov qtrle
  (measured argb) / .png / PNG sequence; .webm VP9 alpha is
  runtime-probed and refused `unsupported` when the installed
  ffmpeg drops it (measured yuv420p here — never faked);
  transparent+MP4 and transparent+source refused `input`.
- CLI `vfx <action> --out ... [--preset ...] [--source clip]
  [--transparent] [--emitter-keys keys.json] [--seed N] ...`;
  GUI VFX tab (tab 16, fa/en, 27 strings, env seeds
  ALI_STUDIO_TAB=vfx / ALI_STUDIO_VFX_*); MCP `ali-studio/vfx`
  (**111 tools**, scripted 111/111 unique, stderr empty,
  bogus action isError `input`).
- Demo verified (960x540, exit 0, frames visually checked):
  fire/sparkles/light-leak/flare/glitch/vhs/film-grain over
  synthetic clip 3.000s, confetti on background 3.000s, snow
  transparent .mov argb 3.000s, speed-lines transparent .mov
  argb 3.000s; transparent-MP4 refusal named in demo log.
- Tests: core **2250 passed / 0 failed** (2243 + 6 vfx unit +
  1 integration), UI 6, 0 warnings both crates. GUI fa-dark
  Xvfb screenshot verified (VFX tab, fire preset seeded;
  libxkbcommon-x11-0 + nsis reinstalled after VM restart).
- Windows zip rebuilt: ali-studio.exe 33,847,808 B +
  ali-studio-ui.exe 22,746,112 B, zip 19,372,692 B sha256
  bebc28cf…acc56, testzip clean; NSIS installer rebuilt
  explicitly 13,293,130 B sha256 bd39a526…3d40. Unsigned,
  ffmpeg not bundled, not run-tested on Windows — owner
  test owed.
- Limits: CPU sprites (soft radial, no textures/motion blur),
  fire can blow out to white at high intensity over bright
  clips, glitch/VHS are stylised approximations, no particle
  collision/attractors, alpha MOV is qtrle (large files);
  9 shapes plan-only; weights/licence owner decisions
  unchanged.
## 3D round (2026-12-16)
- Native Rust software 3D renderer (core `scene3d.rs`, NO GPU/
  browser): original z-buffer rasteriser (near-plane clipping,
  backface culling, flat/Lambert shading, Blinn specular, ground
  shadow, wireframe overlay, 2x supersampling, gradient
  background) -> MP4 (ffmpeg rawvideo pipe, ffprobe-verified),
  PNG still, or PNG sequence.
- OBJ: v/vn/f (negative indices, polygon fan), .mtl diffuse Kd;
  texture coords/maps and freeform elements named unsupported.
- glTF 2.0 subset: .gltf JSON (external .bin + data-URI buffers)
  and .glb container; meshes/primitives (triangles), node
  TRS/matrix hierarchy, baseColorFactor. Skins, animations,
  cameras, textures/samplers, morph targets, sparse accessors and
  non-triangle modes named unsupported, never faked.
- Extruded text: real glyph outlines (bundled Vazirmatn OFL,
  Persian reshape/bidi), curve flattening, hole-aware
  triangulation (hole bridging + ear clipping), side walls.
  Built-in coloured cube primitive.
- Camera: orbit keyframes (azimuth/elevation/distance/target/fov,
  smoothstep) or default 360 orbit; model spin; auto-fit distance.
- CLI `render-3d` / `text-3d` / `cube-3d`; GUI 3D tab (fa/en,
  model/text/cube, shading/orbit/spin/colour/wireframe/shadow,
  result lines + media-bin import); MCP `ali-studio/scene-3d`
  (**110 tools**, scripted 110/110 unique, stderr empty).
- Demo verified (960x540, release binary): OBJ pyramid orbit
  3.000s, glTF cube 3.000s, GLB cube PNG, extruded Persian text
  3.000s (5732 tris), Latin text PNG, spinning wireframe cube
  3.000s — all verified=true, frames visually checked.
- Tests: core **2243 passed / 0 failed** (2235 + 7 scene3d unit +
  1 integration), UI 6, 0 warnings both crates. GUI fa-dark Xvfb
  screenshot verified (3D tab, text-extrude seeded).
- Windows zip rebuilt: ali-studio.exe 32,742,912 B +
  ali-studio-ui.exe 22,643,712 B, zip 19,163,524 B sha256
  7c4edc02…b18e4, testzip clean; NSIS installer rebuilt
  13,125,475 B sha256 60409cee…d503. Unsigned, ffmpeg not
  bundled, not run-tested on Windows — owner test owed.
- Limits: no textures/PBR beyond base colour, no skeletal/morph
  animation, Lambert normals screen-linear interpolated, shadow
  is a projected silhouette (no soft shadow/ambient occlusion),
  text triangulation is simple ear clipping (very complex glyphs
  may triangulate partially); 9 shapes plan-only; weights/licence
  owner decisions unchanged.
## Vector-motion round (2026-12-16)
- Native Rust vector/motion renderer (core `vector_motion.rs`, NO
  browser/JS): original scanline rasteriser (2x supersampling,
  nonzero/even-odd fill, round-join stroke, linear/radial
  gradients, own PNG encoder) -> MP4 via ffmpeg rawvideo pipe,
  single PNG, or PNG sequence.
- SVG subset: rect/circle/ellipse/line/polyline/polygon/path
  (M/L/H/V/C/S/Q/T/Z; arc approximated as line, named), groups,
  transforms (translate/scale/rotate/matrix/skew), fill/stroke/
  opacity/fill-rule, gradients, `<text>` (Vazirmatn), SMIL
  `<animate>` numeric attrs + `<animateTransform>` (values/from-to,
  dur/begin/repeat/freeze). Named unsupported: filter, clip-path,
  mask, image, use, pattern, animateMotion, animate fill colour,
  spline calcMode (linear used).
- Lottie JSON subset: shape/solid/null/text/precomp layers (parent
  chains, ip/op/st, depth cap), groups, rect/ellipse/path (animated
  vertices)/polystar, fill/stroke (animated colour/width), animated
  transforms with cubic-bezier easing + hold keyframes. Named
  unsupported: gradient fill/stroke, trim, repeater, merge, rounded
  corners, dashed stroke, masks, mattes, effects, image layers.
- Text animation: bundled Vazirmatn (OFL, copied to core assets)
  via ab_glyph outlines, Persian reshape+bidi display order,
  effects fade/slide/typewriter/pop/wave, caller font override.
  Deps ab_glyph/arabic_reshaper/unicode-bidi already in lock.
- CLI `svg-render` / `lottie-render-native` / `text-anim`; MCP
  `ali-studio/vector-motion` (**109 tools**, scripted 109/109
  unique, stderr empty).
- Demo (prep-assets scene, same in SVG + Lottie): both 640x360
  3.000s verified MP4s, frames visually near-identical; Persian
  text pop 2.000s verified, joined glyphs confirmed in frame.
- Tests: core 2235 passed / 0 failed (2227 + 6 vector unit + 1
  integration; one stale MCP-count assert updated 108->109),
  UI 6, 0 warnings both crates.
## Hardening round (2026-12-16)
- Security audit (prep lanes work/hardening/prep-security +
  prep-deps) + fixes: bounded parser reads everywhere
  (project/batch/plugin/template/preset/settings/interchange/
  cube/SRT/spec caps), XML depth/token caps, plugin placeholder
  single-pass (self-referential value looped forever), cache
  kind/key/ext validation + no symlink walk/delete, batch job-id
  slug, overlay font-colour/fontfile + unquoted filter-path
  escaping, drawtext expansion=none, ASS font_name allowlist,
  leading-dash path guard, canonical input==output.
- MCP HTTP: Windows token via BCryptGenRandom (was predictable
  time/pid xorshift; import verified in exe), empty/short token
  refused, exact loopback Origin check, session/batch caps.
- Subprocess: run_with_timeout drains pipes on threads with
  capture cap (was pipe deadlock >64 KiB); plugin stdin threaded,
  bounded drain join, no placeholder in argv[0], file args must
  exist. RationalTime checked math + project time validation.
- Fuzz-ish tests tests/hardening.rs: 3000 deterministic mutated
  docs x XML/EDL/OTIO/SRT/VTT/ASS/cube/project/batch/plugin
  parsers, never panic (found+fixed subtitle timestamp panic).
- Installer: NSIS ali-studio-setup.exe (per-user, shortcuts,
  uninstaller) + install-shortcuts.bat fallback +
  THIRD-PARTY-NOTICES.md in zip; dependency audit: direct deps
  MIT/Apache only, no copyleft; UI crate licence field added.
- Tests: core 2227 passed / 0 failed (was 2218: +9 hardening),
  UI 6, 0 warnings both crates; MCP scripted 108/108 unique,
  stderr empty.
- Windows zip rebuilt: ali-studio.exe 32,586,752 B +
  ali-studio-ui.exe 22,319,616 B, zip 18,661,872 B sha256
  d2565cb6…a2a35d, testzip clean; setup exe 12,787,823 B
  sha256 60acf1b9…ba1df9, PE32 NSIS. Unsigned, ffmpeg not
  bundled, not run-tested on Windows — owner test owed.
- Limits: consent still caller bool (labelled), Chrome
  --no-sandbox in Lane A shapes unchanged, ffmpeg protocol
  surface unrestricted, 9 shapes plan-only; weights/licence
  owner decisions unchanged.
## Smart-local round (2026-12-15)
- Deterministic local smart tools (core `smart_local.rs`): NO AI
  model, no weights — fixed rules over measured signals (ffmpeg
  scene scores, silencedetect, waveform RMS, frame pixels) and
  caller data; every result labelled deterministic.
- Contact sheet + scene thumbnail strip (interval/scenes, grid or
  single-row strip, burned timestamps when a font is found,
  measured grid dims verified).
- Duplicate/similar detection: 64-bit dHash perceptual hashes of
  sampled frames computed in Rust, mean Hamming distance,
  duplicate (<=2 bits) / similar verdicts, union-find groups.
- Auto chapters: scene cut within 1.5s of a silence end (scene-only
  when no audio), min chapter length, positional titles (semantics
  never invented); CLI `--project/--out-project` writes markers,
  GUI Smart tab adds timeline markers with undo+autosave.
- Highlight reel: fixed weights loudness RMS 0.45 + scene-change
  density 0.30 + caller face-box presence 0.25 (redistributed
  0.60/0.40 and labelled without boxes), greedy non-overlapping
  selection to target, optional verified render.
- Filler/silence removal from caller word timings: conservative
  en (um/uh/erm/...) + fa (ام/اه/اوم/...) lists, ambiguous words
  kept, over-long gap cutting, cleaned text + re-timed words;
  no timings = unsupported refusal, never invented.
- CLI `contact-sheet`/`duplicates`/`auto-chapters`/`highlight`/
  `filler-remove`; GUI Smart tab (fa/en, tab 14); MCP
  `ali-studio/smart-local` (**108 tools**).
- Tests: core 2218 passed / 0 failed (was 2210: +7 smart_local unit,
  +1 tests/smart_local.rs end-to-end), UI 6, 0 warnings both crates;
  MCP stdio scripted 108/108 unique, auto-chapters + duplicates ok,
  empty-words unsupported + unknown action input isError, stderr
  empty. Demo work/smart-local/demo/run_demo.sh exit 0 (sheet
  960x360, strip 3 tiles, duplicate pair distance 0.0, chapters
  0:00/0:08, highlight reel 4000ms measured, filler kept 5040ms,
  refusal). Screenshot fa-dark Xvfb
  work/smart-local/gui/screenshot-smart.png.
- Windows zip rebuilt: ali-studio.exe 32,504,320 B +
  ali-studio-ui.exe 22,244,864 B + libunwind.dll + guides/sample,
  zip 18,603,760 B sha256 0c2dd7d0…e21436, testzip clean, PE32+
  x86-64. Unsigned, ffmpeg not bundled, not run-tested on Windows
  — owner test owed.
- Limits: dHash is coarse (solid-colour clips hash alike; threshold
  is caller's), chapters are positional not semantic, highlight
  weights fixed not learned, face boxes caller-supplied (no
  detector), filler list conservative; 9 shapes plan-only;
  weights/licence owner decisions unchanged.

## Capture round (2026-12-15)
- Live capture (core `capture.rs`): screen/webcam/mic/screen+mic/
  webcam+mic via ffmpeg indevs — Linux x11grab/v4l2/pulse
  (Xvfb-measured 2.000s 1280x720 verified), Windows gdigrab/dshow
  and macOS avfoundation argv unit-tested only (untested in VM).
  Duration-limited, consent-gated in core (exact argv first,
  refusal writes nothing), device probe, measured verify,
  labelled "Ali Studio ffmpeg capture (not OBS)". Wayland native
  capture refused by name (portal/PipeWire not an ffmpeg indev).
  CLI `capture`/`capture-devices`; MCP `ali-studio/capture`
  (**107 tools**).
- `obs` shape real-capable (**73/82 real, 9 plan-only**):
  execute_real records one live-source scene (display/webcam/
  audio_in combos) with consent+duration; file/composite scenes
  and streaming refuse unsupported, never mislabelled. Plan mode
  unchanged. OBS MCP schema drift fixed.
- GUI Record tab (fa/en): kind/device/duration/fps/countdown,
  device probe, consent arming (edit disarms), [REC]+stop,
  live preview stills ~5fps (no audio), auto-import recording;
  preview playback frame refresh 3rd frame + waveform sync strip
  (still no audio output). Screenshot fa-dark Xvfb
  work/capture/gui/screenshot-record.png.
- Animated WebP preset (`webp` 640x360@15, libwebp_anim loop 0),
  verified by RIFF/ANIM/ANMF container parse (ffprobe cannot
  decode animated WebP). 10 export presets.
- Tests: core 2210 passed / 0 failed (was 2202), UI 6, 0 warnings
  both crates; MCP stdio scripted 107/107 unique, capture
  devices/plan ok, no-consent + unknown action isError input,
  stderr empty. Demo work/capture/demo/run_demo.sh exit 0
  (devices, consent refusal, Xvfb capture, OBS execute_real,
  webp export verified).
- Windows zip rebuilt: ali-studio.exe 32,044,544 B + ali-studio-ui.exe 22,004,736 B + libunwind.dll + guides/sample, zip 18,405,867 B sha256 b8723360…99668, testzip clean, PE32+ x86-64. Unsigned, ffmpeg not bundled, not run-tested on Windows — owner test owed.
- Limits: Windows/macOS capture + webcam/mic hardware untested;
  no window/game capture, streaming, virtual camera or
  graceful-stop (cancel kills ffmpeg, mkv recommended); live
  preview stills only; 9 shapes plan-only; weights/licence owner
  decisions unchanged.

## Interchange round (2026-12-15)
- Timeline interchange (core `interchange.rs`): real writers +
  readers, round-trip tested, for CMX3600 EDL (channels V/V2/A/A2,
  BL gaps, D/W001 transitions, M2 speed, comment-carried
  markers/effects/disabled), FCPXML 1.10 (spine + connected lanes,
  rational times, linear timeMap speed, filter-video names),
  XMEML v5 (clipitems/transitionitems, file id refs, timeremap
  speed, sequence markers), expanded OTIO (multi-track incl.
  audio/adjustment, markers, any transition kind, effects +
  real_effects metadata, speed/mask/sequence/group + track state
  in ali_studio metadata; minimal subset unchanged), CSV shot
  list (clip + marker rows, transition column).
- Subtitle conversion SRT/WebVTT/ASS: NOTE/STYLE blocks, cue
  settings, inline/override tags and style loss named as
  warnings; ASS centisecond rounding warned; Persian round-trips.
- Every lossy field named in the report (nested sequences, masks,
  mixer, track state, relative paths, ...); garbage input refuses
  `input` with line/element named. CLI `interchange-export` /
  `interchange-import` (EDL `--fps`, default 30) /
  `subtitle-convert`; GUI Interchange tab (fa/en); MCP
  `ali-studio/interchange` (**106 tools**).
- Tests: core 2202 passed / 0 failed (was 2192: +8 interchange
  unit, +2 tests/interchange.rs), UI 6, 0 warnings both crates;
  MCP stdio scripted 106/106 unique, export/import/subtitle calls
  ok, unknown action isError `input`, stderr empty. Demo
  work/interchange/demo/run_demo.sh exit 0 (all five formats
  export+re-import 4 clips/2 tracks/2 markers/7.500s, subtitle
  round-trip, garbage refusal exit 2). Screenshot fa-dark Xvfb
  work/interchange/gui/screenshot-interchange.png.
- Windows zip rebuilt: ali-studio.exe 31,867,904 B + ali-studio-ui.exe 21,859,328 B + guides/sample, zip 18,297,968 B sha256 04bdd4ad..., unsigned, ffmpeg not
  bundled, not run-tested on Windows.
- Limits: effect names only (no parameters/keyframes), FCPXML
  format resource fixed 1920x1080, EDL non-drop-frame only,
  readers cover writer output + common editor variants (exotic
  elements warned/refused); 10 shapes plan-only; weights/licence
  owner decisions unchanged.

## Perf/cache round (2026-12-15)
- Disk cache (core `cache.rs`): `~/.ali-studio/cache/<kind>/`
  (`ALI_STUDIO_CACHE` root override, `=off` disables;
  `ALI_STUDIO_CACHE_CAP_MB` default 512 MiB, LRU eviction after
  each store, hits touch entries). Keys = stable FNV-1a hash of
  kind + canonical source path + size + mtime-nanos + params, so
  edited media never serves stale entries. Wired: thumbnails
  (import_media), waveform peaks JSON, scope PNGs+stats
  (`cache_hit` labelled), preview-frame RGBA (GUI worker, hit
  skips probe+ffmpeg), 540p proxy (labelled cache hit, re-probed),
  nested-sequence render cache (key = full serialized project +
  every clip source fingerprint; hit reported via render
  progress, unchanged sequence not re-rendered).
- CLI `cache` / `cache-clear [kind]` / `cache-path` (unknown kind
  refuses input naming kinds); MCP `ali-studio/cache`
  action=stats|clear|path (**105 tools**).
- Background jobs GUI: Jobs tab (fa/en) lists import/proxy/
  waveform/scopes/sync/beats jobs Queued/Running/Done/Failed
  with measured progress (import per-file percent; single ffmpeg
  runs indeterminate spinner, never a fake percent), bounded
  pool MAX_BG_JOBS=3 (extra jobs queue instead of spawning
  unbounded ffmpeg), cache stats + clear buttons. UI thread
  never blocks on generation.
- Large-project stress (tests/perf_cache.rs): 500 clips
  (200V+100V+100A+100A) / 100 media — save 19 ms, load 26 ms,
  render-plan (duration+sequence graph+render-cache key) 15 ms
  measured; regression ceilings 5 s labelled. Cache timings
  measured: thumbnail cold 161 ms warm 68 ms (probe still runs),
  waveform cold 149 ms warm 0.7 ms, scopes warm 68 ms,
  nested render cold 738 ms warm 364 ms (outer render remains).
- Tests: core 2192 passed / 0 failed (was 2188: +3 cache unit
  +1 perf_cache integration), UI 6, 0 warnings both crates
  (`cargo check --all-targets`); MCP stdio scripted 105/105
  unique, cache stats + bogus-kind refusal verified, stderr
  empty. Demo work/perf-cache/demo/run_demo.sh exit 0 (cold vs
  warm CLI timings, clear per-kind/all, refusal). Screenshot
  fa-dark Xvfb work/perf-cache/gui/screenshot-jobs.png (Jobs tab,
  import+waveform jobs Done 100%, cache controls).
- Windows zip rebuilt: ali-studio.exe 31,170,048 B +
  ali-studio-ui.exe 21,268,480 B + guides/sample, zip
  17,820,082 B sha256 f2b5a7b8..., unsigned, ffmpeg not bundled,
  not run-tested on Windows.
- Limits: render cache covers nested sequences only (segment-
  level cache not built — invalidation risk, prep-lane order);
  thumbnail/scope warm path still probes; preview cache keyed
  per timestamp (scrubbing many frames fills cap, LRU evicts);
  job cancel is the existing pipeline flag, not per-job;
  10 shapes plan-only; weights/licence owner decisions unchanged.

## Mixer/keyframe round (2026-12-15)
- Audio mixer: Track.volume_db (-60..=12)/pan (-1..=1) persisted
  (serde-default, out-of-range refused, OTIO export refuses
  non-default); render constant-power balance + gain in stereo
  on base + audio tracks, pre-loudnorm balance when audio tracks
  mix in, base-only mixer does not loudnorm, mixer-without-audio
  refuses Unsupported. GUI Mixer tab fa/en sliders + reset +
  master meter from measured waveform peaks at playhead (no
  peaks = says so). Measured: -20 dB hard-right R>20xL with gain
  surviving; music hard-left L>20xR (tests/mixer_keyframe.rs).
- Keyframes: new volume_keyframes effect (dB, eval=frame); clip
  real_effects render on base clips (video kinds pre-PiP,
  volume kinds gated on base audio) and audio clips (volume
  only); unsupported/PiP clip effects refuse by name;
  opacity-over-black fixed (geq blend, was dropped alpha).
  GUI Keyframes tab: brightness/zoom/opacity/volume, curve
  preview, add-at-playhead/move/delete, writes real_effects.
  Measured brightness+opacity start R<40 end R>200; volume keys
  late RMS >8x early. Demo work/mixer-keyframe/demo/run_demo.sh
  exit 0 (4.000s, pixel (1,0,0)->(235,0,0)).
- Cross-track drag same-kind (red ghost kind-mismatch/locked,
  multi-select cross-track refused); core roll_trim/slip_clip
  atomic + GUI Normal/Roll/Slip trim modes and +/-1s buttons.
- Markers shift under ripple delete/trim/insert; markers in
  removed content removed; moved-clip markers travel.
- Tests: core 2188 passed / 0 failed (was 2182: +3 unit +3
  integration), UI 6, 0 warnings both crates; MCP scripted
  104/104 unique. Screenshots fa-dark Xvfb:
  work/mixer-keyframe/gui/screenshot-{mixer,keyframes,cross}.png.
- Windows zip rebuilt: ali-studio.exe 30,995,968 B +
  ali-studio-ui.exe 21,149,184 B + guides/sample, zip
  17,735,485 B sha256 5ad3db86..., unsigned, ffmpeg not bundled,
  not run-tested on Windows.
- Limits: PiP clip effects refused; master meter is playhead
  measured peaks, not live; 10 shapes plan-only; weights/
  licence owner decisions unchanged, no download.

## Timeline-UX round (2026-12-15)
- Zoom/scroll: px/sec slider (1–600, log) + Fit + Ctrl+wheel zoom,
  horizontal scrollbar + wheel scroll, fixed label column, lane
  clipping, adaptive ruler (0.1s–600s steps, minor ticks, playhead
  handle, ruler scrubbing).
- Drag move/trim: body drag moves, 7px edge zones trim (speed-
  corrected), ghost preview + green snap line, snap to
  playhead/markers/clip edges (8px threshold, Alt disables, Esc
  cancels). Ripple toggle: ON = core Insert (split straddling
  clip/gap, shift later items), OFF = Overwrite into gaps only
  (overlap refused atomically, never destroys clips); non-ripple
  trim leaves coalesced gaps (extension still ripples, labelled).
  Core: `move_clip`/`move_clips`/`delete_clips`/`trim_clip_mode`/
  `snap_points`/`snap_frame` in timeline_edit, all atomic,
  locked/kind-mismatch refused.
- Multi-select: Shift+click toggle, accent highlight + edge
  handles, bulk delete/move one undo snapshot; `Clip.group`
  (serde-default) group/ungroup, grouped clips select together,
  [GRP] badge; `UiState.selected_clips` persisted.
- Sequence editor: breadcrumb (Main › seq › …), Open sequence /
  Back, core enter/exit_sequence swap model (existing edit ops
  work inside), project_snapshot for save/autosave/render, undo
  cleared on enter/exit, parent playhead/selection restored.
- Tests: core 2182 passed / 0 failed (2117 lib + 65 integration;
  was 2175: +7 timeline_edit unit), UI 6, 0 warnings both crates
  (`cargo check --all-targets`); MCP stdio scripted 104/104
  unique, stderr empty. Demo work/timeline-ux/demo/run_demo.sh
  exit 0. Screenshots fa-dark Xvfb-verified
  (work/timeline-ux/gui/screenshot-zoom.png zoom 120px/s +
  scroll + drag ghost + multi-select,
  screenshot-sequence.png breadcrumb + outro-inner).
- Windows zip rebuilt: ali-studio.exe 30,936,576 B +
  ali-studio-ui.exe 20,974,592 B + guides/sample, zip
  17,640,704 B sha256 61cade0a..., unsigned, ffmpeg not bundled,
  not run-tested on Windows.
- Limits: drag within one track only (no cross-track drag yet;
  core move_clip supports it), no roll/slip trim modes, group
  move item indices best-effort on shared tracks, sequence
  duration drift does not resize the parent clip.
## Timeline-Pro round (2026-12-15)
- Nested sequences (core `timeline_pro`): `Project.sequences`
  named timelines + `Clip.sequence_ref`; render resolves each
  referenced sequence recursively (depth cap 4, cycles and
  unknown refs refused by name, trim beyond sequence duration
  refused), substituting the rendered file as clip source.
  Serde-default fields: older project files load unchanged.
- Adjustment layers: `TrackKind::Adjustment`; clips carry
  `real_effects` metadata (execute_real effect JSON) applied to
  the composite below during their time range
  (split/trim/concat pass; audio effects, chromakey plate and
  dimension-changing effects refused on adjustment layers).
- Clip masks: `Clip.mask` rectangle/ellipse, normalised
  geometry, feather, invert; base-track masks black out outside
  the shape during the clip range, PiP masks cut alpha over the
  base (ffmpeg geq factor expressions, exact per-pixel, slower
  than a shader — labelled).
- Track lock/mute/solo/hide + clip enable/disable in render and
  GUI: locked tracks refuse split/trim/delete/add-media;
  hidden/muted/solo-excluded tracks do not render; disabled
  clips skipped (already honoured, now GUI-toggleable). GUI
  L/M/S/H header toggles, enable/mask/adjustment toolbar
  buttons, [OFF]/[ADJ]/[SEQ]/[MASK] badges, click-to-select on
  any track. OTIO export refuses adjustment/mask/sequence/
  hidden-muted-solo (not expressible in the subset).
- Tests: core 2175 passed / 0 failed (2110 lib + 65
  integration; was 2165: +4 timeline_pro unit, +6
  tests/timeline_pro.rs real-ffmpeg pixel/volume checks), UI 6,
  0 warnings both crates; MCP stdio scripted 104/104 unique,
  stderr empty. Demo work/timeline-pro/demo/run_demo.sh exit 0
  (nested+masked+adjustment+hidden+muted, 4.043s). Screenshot
  fa-dark Xvfb-verified (work/timeline-pro/gui/screenshot.png).
- Windows zip rebuilt: ali-studio.exe 30,956,544 B +
  ali-studio-ui.exe 20,828,672 B + guides/sample, zip
  17,588,932 B sha256 c9c13b73..., unsigned, ffmpeg not bundled,
  not run-tested on Windows.
- Still: 10 shapes plan-only, transcribe/TTS weights +
  distribution licence owner decisions; masks are geq
  (CPU per-pixel), adjustment is one pass per clip.
## Plugin/MCP round (2026-12-15)
- MCP over HTTP: `ali-studio mcp-http [--port 8765] [--token T]`
  (core `mcp_http`, std TcpListener, no new crates) serves the
  same JSON-RPC dispatch as stdio on **127.0.0.1 only** (no
  --host flag), Bearer-token auth (generated 32-hex per run,
  printed once; constant-time compare), `Mcp-Session-Id`
  sessions (initialize mints, later requests must present it;
  ping sessionless), JSON-RPC batches, notifications 202,
  401/404/405/413/431 handling, 64 KiB header / 16 MiB body
  caps, 30 s read timeout. Plain HTTP loopback only, no SSE
  (GET 405). Real-HTTP-client tests (unit + integration) and a
  curl demo (401 -> initialize -> 104 tools -> plugins call).
- User plugins (core `plugins`): JSON manifests in
  `~/.ali-studio/plugins` (ALI_STUDIO_PLUGINS overrides;
  `*.aliplugin.json` + `<dir>/plugin.json`), discovery reports
  invalid manifests by name (never half-loaded), duplicate
  names refused. Consent prompt data = exact resolved argv +
  timeout + warning; run refuses without explicit consent.
  Execution argv-only, **no shell** (`{arg}`/`{plugin_dir}`
  whole-element substitution, file args absolutised), timeout
  kill (1..=3600 s), 1 MiB stdout/stderr caps (truncation
  labelled), minimal env, stdin JSON, cwd = plugin dir.
  Example `probe-json` (ffprobe) via `plugin-example`
  (never overwrites). **Not an OS sandbox** — plugins run with
  user rights, labelled in CLI/GUI/docs. GUI Plugins tab
  (8th inspector tab): list, arg fields, show-consent ->
  confirm-run flow (arg edit disarms). MCP `ali-studio/plugins`
  action=list|consent|run|example.
- Review comments (core `review`): timecoded notes in
  `.aliproject` (`comments`, serde-default, older files load;
  frame/range, author, text, open/resolved, replies, caller
  timestamp label — core invents no wall clock). CLI
  `review-list/add/resolve/reopen/reply/delete/export`; GUI
  Review tab (9th): add at playhead, click seeks, reply,
  resolve/reopen/delete, autosave on change, HTML export.
  Review sheet = one self-contained HTML file (inline CSS, no
  scripts, user text escaped). MCP `ali-studio/review`
  action=list|add|resolve|reopen|reply|delete|export-html
  (**104 tools**).
- Tests: core 2165 passed / 0 failed (2106 lib + 59
  integration; was 2157: +7 lib, +1 plugin_mcp integration), UI 6, 0 warnings both crates;
  MCP stdio scripted 104/104 unique, plugins+review calls ok,
  refusals isError input, stderr empty. Demo
  work/plugin-mcp/demo/run_demo.sh exit 0. Screenshots fa-dark
  Plugins + Review tabs Xvfb-verified
  (work/plugin-mcp/gui/screenshot-*.png).
- Windows zip rebuilt: ali-studio.exe 31,008,256 B +
  ali-studio-ui.exe 20,746,752 B + guides/sample, zip
  17,566,716 B sha256 8c423417..., unsigned, ffmpeg not bundled,
  not run-tested on Windows.
- Still: 10 shapes plan-only, transcribe/TTS weights +
  distribution licence owner decisions; plugins are not
  sandboxed; MCP HTTP is plain-HTTP loopback only.

## I18n/theme round (2026-12-15)
- Full UI language toggle fa/en: 219 strings in one i18n table
  (crates/ali-studio-ui/src/i18n.rs, from prep inventory of 185
  UI-chrome keys + dynamic frames + settings keys); fa shaped
  display-only (fa_display), en never shaped; user/data text
  shaped only in fa mode; log lines stay English monospace by
  design (paths/error kinds/diagnostics). Demo names localize.
- Themes: dark cinematic / light palettes, five accents
  (amber/sky/green/violet/rose, light variants darkened for
  contrast), high-contrast palette; palette contrast unit-tested
  (text >=4.5:1, muted/accent >=3:1 on panel, all combos).
  Strong-text colour bug fixed (headings were near-invisible).
- Accessibility: UI scale slider 75-175% (egui zoom factor,
  applied on change only), high contrast, keyboard focus order
  documented in Settings tab + guides.
- RTL panel order (experimental, labelled): swaps media-bin /
  inspector sides; egui has no true RTL layout.
- Settings file ~/.ali-studio/settings.json (ALI_STUDIO_SETTINGS
  override; language/theme/accent/ui_scale/high_contrast/
  rtl_panels/encoder/loudness_preset): core settings module,
  validated + atomic save, corrupt/bad values refuse input and
  never silently reset; GUI Settings tab (7th inspector tab),
  CLI settings/settings-path/settings-set, MCP
  ali-studio/settings (102 tools). Env overrides
  ALI_STUDIO_LANG/THEME/ACCENT/SCALE/HIGH_CONTRAST/RTL for
  screenshots/CI, logged. Projects snapshot language/theme/
  accent in .aliproject UiState (older files still load).
- Tests: core 2157 passed / 0 failed (2099 lib + 58 integration;
  was 2153: +4 settings), UI 6 (was 2: +2 i18n, +2 theme),
  0 warnings both crates; MCP scripted 102 unique, settings
  get/set verified, bad value/unknown action isError input,
  stderr empty. Screenshots fa/en x dark/light (Settings tab)
  Xvfb-verified: work/i18n-theme/gui/screenshot-*.png.
- Windows zip rebuilt: ali-studio.exe 27,116,544 B +
  ali-studio-ui.exe 20,428,800 B + guides/sample, zip
  16,432,958 B sha256 673fa42c..., unsigned, ffmpeg not bundled,
  not run-tested on Windows.
- Still: 10 shapes plan-only, transcribe/TTS weights +
  distribution licence owner decisions.

## Release-readiness round (2026-12-14)
- Guides: docs/USER-GUIDE-FA.md (Persian) + docs/QUICKSTART-EN.md +
  root CHANGELOG.md (0.1.0); all three ship in the Windows zip.
- Sample bundle work/release-readiness/sample/ (synthetic 6.000s
  1280x720 clip + fa/en SRT + sample.aliproject + pipeline.json),
  render-proven end-to-end: delivered verified, 1920x1080 6.016s,
  loudness -14.04 LUFS; ships in the zip under sample/ (rendered
  sample-out.mp4 + PROOF.md stay in the work dir only). Caption stage
  validated the SRT but did not burn it (plan-only, labelled).
- Doctor expanded (core `doctor` module): ffmpeg/ffprobe path+version,
  10 required filters, libx264/aac/libmp3lame, GPU probe lines, fonts,
  disk free, temp writable — [OK]/[WARN]/[FAIL] + fix hints; exit 0
  only when ffmpeg+ffprobe present. GUI Doctor tab (6th inspector tab).
- Crash hook (core `crash` module): CLI+GUI panics append to
  ali-studio-crash.log (ALI_STUDIO_CRASH_LOG override), no telemetry;
  GUI worker Done/Failed also show toasts (8s, click dismiss).
- Version single source: workspace Cargo.toml 0.1.0 -> core VERSION
  via CARGO_PKG_VERSION, UI crate version.workspace, `ali-studio
  version`, MCP serverInfo, GUI title. Stale help text fixed (101 MCP).
- Tests: core 2153 passed / 0 failed, UI 2, 0 warnings; MCP 101 unique.
- Still: 10 shapes plan-only, transcribe/TTS weights + distribution
  licence owner decisions, Windows exe unsigned/not run-tested.

## Templates/perf round (2026-12-14)
- Templates: core `templates` module; 6 built-ins (reels-hook,
  talking-head, product-promo, explainer, podcast-clip,
  travel-montage) instantiate to .aliproject timeline skeletons
  with labelled placeholder slots + markers + pipeline
  goal/preset + shape-spec bundles (nothing renders until real
  media replaces slots). User templates
  `<slug>.alitemplate.json` (format ali-studio-template v1,
  embedded AliProject, machine paths stripped on save, never
  silently overwrites). CLI templates/template-new/template-save;
  GUI 5th inspector tab Templates (picker, Use template,
  Save as template).
- Hardware encoders: core `hwaccel`; ffmpeg -encoders listing is
  only a candidate filter — nvenc/qsv/amf/videotoolbox are
  usable only after a tiny probe encode succeeds (VM proof:
  nvenc listed, probe exit 255 no CUDA; qsv listed, exit 171;
  amf/videotoolbox absent). Preference software (default) |
  auto | family via ALI_STUDIO_ENCODER or GUI toggle; export +
  generic real render + decorate use the chosen encoder with
  per-encoder quality args and label it in the result
  (probe-verified hardware, or libx264 software fallback with
  reason). CLI encoders + doctor lines.
- Parallel batch: run_batch_parallel, workers clamped to core
  count (CPU cap), status persisted under lock after every job
  (resume identical), progress events carry measured ETA
  (mean job time x remaining / workers, only after first job
  finishes). Per-job work_dir injection + unique decorate
  scratch dirs so parallel jobs cannot collide. CLI
  batch-run --workers N; GUI Queue workers slider; MCP batch
  workers.
- User presets: core `presets`; one JSON store
  (ali-studio-presets v1) bundling export preset + loudness
  preset + validated real_effects + optional decorate spec;
  save validates all parts first, apply merges into a spec
  leaving media fields untouched. CLI
  preset-save/list/show/delete/apply; GUI Templates-tab preset
  manager (save/apply/delete export+loudness; effects via
  CLI/MCP apply).
- MCP 101 unique (new ali-studio/templates, ali-studio/presets,
  ali-studio/encoders; scripted session verified, unknown
  action isError input, stderr empty).
- Core 2148 tests (2090 lib + 58 integration; was 2140), UI 2,
  0 warnings both crates. Demo work/templates-perf/demo/
  run_demo.sh exit 0: 6 templates + user template, preset
  save/apply, encoders listed-not-usable with fallback label on
  auto export (1920x1080 verified), parallel batch 4/4 jobs
  2 workers 12.7s with eta_s events, resume ran 0. GUI
  screenshot work/templates-perf/gui/screenshot.png (Xvfb,
  Templates tab).
- Windows zip rebuilt: ali-studio.exe 26,971,648 B +
  ali-studio-ui.exe 20,156,416 B + libunwind.dll, zip
  15,459,376 B sha256 73066324..., unsigned, ffmpeg not
  bundled, NOT run-tested on Windows. README templates/perf
  section.
- Still NOT complete: 10 shapes plan-only (weights/consent/
  licence/generation/external app/live capture), no GPU in VM
  so hardware encode success/speed unproven here (fallback
  proven), template slots are placeholders, GUI preset effects
  editing is CLI/MCP-only, transcribe weights + licence
  undecided, Windows exe not run-tested on real Windows.
## Color/audio round (2026-12-14)
- LUT: core `color_audio` module; caller .cube validated in Rust
  (LUT_3D_SIZE 2..=256, exactly size^3 rows, values in
  [-0.5,1.5]; 1D-only refuses unsupported, corrupt refuses
  input) then ffmpeg lut3d tetrahedral, intensity 0..1 via
  split+blend; CLI lut-apply. Output duration re-probed.
- Scopes: histogram (parade/log) / waveform (parade, graticule)
  / vectorscope (color, intensity 0.1 for stills) PNGs +
  signalstats Y/U/V min/avg/max + saturation (format pinned
  yuv420p); CLI scopes; GUI Color tab shows textures + stats.
- Audio: duck_music sidechaincompress (voice = sidechain key,
  music gain-staged + looped, amix, loudnorm), clean_voice
  agate noise gate + deesser approximation (labelled) +
  loudnorm; loudness presets streaming -14 / podcast -16 /
  broadcast -23 LUFS selectable (CLI --loudness, GUI chips),
  measured on written file. CLI duck / voice-clean.
- Multicam: waveform RMS cross-correlation sync (offset_ms,
  correlation, ambiguity; corr < 0.30 refuses not_measured,
  silence refuses) + angle-switch render (1280x720 canvas,
  reference audio, segment range validated); CLI
  multicam-sync / multicam-render --switches at:angle,...
- Beats: deterministic onset-flux detection over RMS buckets
  (median+MAD threshold, min spacing, median-interval BPM;
  labelled, no model; near-silence refuses not_measured) ->
  Beat cut markers in project/GUI timeline (undo + autosave);
  CLI beats [--project].
- GUI: 4th inspector tab Color (LUT path/intensity/apply,
  scopes, loudness chips, music duck, voice clean, other-camera
  sync, beats->markers), scrollable, background events polled.
  Screenshot work/color-audio/gui/screenshot.png (Xvfb, scopes
  visible). ALI_STUDIO_TAB=color / ALI_STUDIO_LUT /
  ALI_STUDIO_SCOPES seeding.
- MCP 98 unique (new ali-studio/color-audio action=lut-apply|
  scopes|duck|voice-clean|multicam-sync|multicam-render|beats;
  sync/beats calls + bad-cube/unknown-action input refusals
  verified, stderr empty).
- Core 2140 tests (2083 lib + 57 integration; was 2134), UI 2,
  0 warnings both crates. Demo work/color-audio/demo/run_demo.sh
  exit 0: graded, scopes, ducked -15.82 LUFS (podcast),
  cleaned -22.82 LUFS (broadcast), sync offset 710 ms corr
  0.96 (cam-b 700 ms late), multicam 3 segments verified,
  beats 120 BPM, refusals exit 2.
- Still NOT complete: 10 shapes plan-only (weights/consent/
  licence/generation/external app/live capture), LUT colour
  space/range is caller's responsibility (no auto conversion),
  multicam canvas fixed 1280x720 and 2 cameras only, beat
  detector is onset-flux (periodic music can alias sync lag —
  ambiguity reported), transcribe weights + licence undecided,
  Windows exe not run-tested on real Windows.
- Windows zip rebuilt: ali-studio.exe 25,733,632 B +
  ali-studio-ui.exe 19,870,720 B + libunwind.dll, zip
  15,132,892 B sha256 ed76ade4..., unsigned, ffmpeg not bundled,
  NOT run-tested on Windows. README color/audio section.
## Media round (2026-12-14)
- Real media bin (core `media` module, CLI media-import/waveform/
  proxy/chapters-youtube/chapters-embed/relink, MCP
  `ali-studio/media` action=import|waveform|proxy|chapters-youtube|
  chapters-embed|relink): ffprobe-measured import (kind/duration/
  resolution/fps/codecs) + thumbnail PNG (video frame, image scaled,
  audio showwavespic), add-to-timeline (video->V track, audio->A
  track, image 5s still labelled), missing-media badge + relink by
  file name in a dir (bin + clip sources updated, still-missing
  listed, never guessed). MediaEntry gained proxy_path/
  thumbnail_path (serde-default, .aliproject v1 compatible).
  Still-image probe fixed: no format.duration = 0.0, no streams
  still refuses.
- Waveform peaks: ffmpeg decode to mono s16le 8kHz, bucketed in
  Rust (peak+RMS per bucket, peak/RMS dBFS); no audio stream
  refuses unsupported. GUI draws peaks inside audio clips (mapped
  through source_range) + measured level meter at playhead
  (decode-measured, not live playback metering).
- Markers/chapters: timeline markers row (diamonds+labels, click
  seeks), M key / Add marker, YouTube chapter text (0:00 rule,
  labelled Intro prepend), MP4 chapter embed via ffmetadata +
  stream copy, verified by ffprobe -show_chapters count.
- Proxy workflow: verified 540p proxy (scale -2:540, veryfast
  crf28, AAC 96k); GUI Make proxy + Use proxy toggle; preview/
  export/pipeline source labelled proxy-540p when proxy used,
  original otherwise (missing proxy falls back labelled original).
- Autosave restore prompt on launch when a recovery .aliproject
  exists: Restore / Discard (rename, never delete) / Later.
- Demo work/media-round/demo/run_demo.sh exit 0: import+thumbs,
  waveform, proxy 960x540, youtube chapters, embedded 3 chapters
  verified, relink after move, audio proxy refused unsupported.
  GUI screenshots work/media-round/gui/screenshot.png (imported
  bin + thumbnails + [WAVE] + markers row + level meter) and
  screenshot-recovery.png (restore prompt), Xvfb.
- MCP 97 unique (media import/waveform/chapters calls verified,
  unknown action isError input, stderr empty).
- Core 2134 tests (2078 lib + 56 integration; was 2129), UI 2,
  0 warnings both crates.
- Windows zip rebuilt: ali-studio.exe 25,366,016 B +
  ali-studio-ui.exe 19,584,000 B + libunwind.dll, zip
  14,923,531 B sha256 7459049b..., unsigned, ffmpeg not bundled,
  NOT run-tested on Windows. README media section.
- Still NOT complete: 10 shapes plan-only (weights/consent/
  licence/generation/external app/live capture), waveform only
  for imported/bin media (demo clips have none), relink is
  non-recursive same-name only, proxy toggle is per-source not
  per-clip in render, transcribe weights + licence undecided,
  Windows exe not run-tested on real Windows.
## Titles/subtitles/batch round (2026-12-14)
- Decorate stage (core `decorate` module, CLI `decorate
  <spec.json>`, MCP `ali-studio/decorate`, GUI Queue tab, and
  `real_decorate` opt-in after generic execute_real renders):
  title templates lower-third / intro / outro cards / animated
  text (drawtext fade/slide expressions, textfile + expansion=
  none, caller font_path e.g. bundled Vazirmatn), watermark/logo
  overlay (5 positions, opacity, width fraction), subtitle
  styles SRT->ASS outline/boxed/karaoke (caller word timings or
  labelled whole-cue fill; libass `subtitles` burn with fontsdir
  when present, labelled drawtext fallback when not),
  stabilization (vidstab two-pass when the ffmpeg build has
  libvidstab, else deshake; method named in applied[]; explicit
  vidstab without the filter refuses missing_tool), speed-ramp
  keyframes (piecewise-constant segment speeds + atempo chain,
  labelled). Filter-path escaping proven for Windows paths
  (unquoted double-escape for subtitles/vidstab options).
  Planned duration verified vs ffprobe; main audio loudnorm
  -14 LUFS, cards silent (labelled).
- Batch queue (core `batch` module, CLI batch-add/batch-run/
  batch-status, MCP `ali-studio/batch`, GUI Queue tab): persisted
  JSON queue of pipeline|shape|decorate|project jobs run
  sequentially with progress events, cooperative cancel (between
  jobs + into pipeline stages), resume (status saved atomically
  after every job; done skipped, failed retried only with
  --retry-failed), project jobs resume from .aliproject pipeline
  state. batch-run exits 2 on partial failure, never fake success.
- GUI autosave: recovery .aliproject written after every
  successful timeline edit/undo/redo (never overwrites project).
- Demo work/titles-batch/demo/run_demo.sh exit 0: decorated
  6100ms (1s intro + 4s main + 1s outro) karaoke ASS + watermark
  + slide lower-third verified; stabilized+speed-ramp 2333ms
  planned vidstab; batch 2/2 done then resume ran 0. MCP 96
  unique, decorate + batch calls verified, unknown title kind
  isError input, stderr empty. GUI Queue tab screenshot
  work/titles-batch/gui/screenshot-queue.png (Xvfb).
- Core 2129 tests (2074 lib + 55 integration), UI 2, 0 warnings.
- Windows zip rebuilt: ali-studio.exe 25,177,600 B +
  ali-studio-ui.exe 19,329,024 B + libunwind.dll, zip
  14,751,301 B sha256 9d988643..., unsigned, ffmpeg not bundled,
  NOT run-tested on Windows. README titles/batch section.
- Still NOT complete: 10 shapes plan-only (weights/consent/
  licence/generation/external app/live capture), title box does
  not fade with glyphs (drawtext alpha), speed ramp is
  piecewise-constant not continuous, transcribe weights +
  licence undecided, Windows exe not run-tested on real Windows.
## Polish round (2026-12-14)
- Keyframed effects in execute_real `real_effects` (opt-in,
  validated, piecewise-linear, hold outside range):
  brightness_keyframes (eq eval=frame), zoom_keyframes +
  animated zoompan (from/to, centre x/y), opacity_keyframes
  (geq alpha, exact interpolation, labelled slower), chromakey
  with `background_path` plate image/clip composited via
  scale2ref+overlay (opacity multiplies keyed alpha), audio
  effects before loudnorm: eq_bands (100/1k/8k Hz), compressor
  (acompressor), reverb (aecho multi-tap APPROXIMATION,
  labelled reverb-approx), denoise (afftdn, noise floor exposed).
  Silent frame sequences skip loudnorm (NaN guard).
- Export presets native ffmpeg (no ffmpeg-skill Python):
  reels/shorts/tiktok 1080x1920, youtube 1920x1080, square
  1080x1080, portrait 1080x1350, gif 640x360@15 palette,
  mp3 192k, wav pcm_s16le; aliases youtube-16x9/square-1x1/
  portrait-4x5/audio-mp3/wav; extension must match kind;
  wired engine + pipeline (aspect/stage text, default output
  extension) + GUI combo (all 9) + MCP schema.
- Project save/load `.aliproject` v1 JSON (timeline + media +
  pipeline state + shape specs + UI state, atomic save, wrong
  format/future version refuse): core project_file module,
  CLI project-save/project-load/project-info, GUI Open/Save
  (rfd) + Ctrl+O/Ctrl+S.
- GUI undo/redo snapshot stack (cap 50, push only on successful
  split/trim/delete; split offset now speed-corrected) +
  keyboard: Space play/pause, S split, Delete ripple, arrows
  frame-step, Ctrl+Z/Y/S/O; ignored while text field focused.
- Demo work/polish-round/demo/run_demo.sh exit 0: 8 effects in
  one render (4200ms incl. reverb tail, 640x360, -14.57 LUFS,
  verified), youtube/square/portrait/gif/mp3/wav exports
  verified, project save/load round-trip. MCP 94 unique,
  baocut+polish-effects and youtube export calls verified,
  prores export isError unsupported, stderr empty.
- Core 2120 tests, UI 2, 0 warnings. GUI screenshot
  work/polish-round/gui/screenshot.png (Open/Save/Undo/Redo +
  timeline shortcuts visible).
- Windows zip rebuilt: ali-studio.exe 18,792,960 B +
  ali-studio-ui.exe 18,869,248 B + libunwind.dll, zip
  12,702,915 B sha256 44510400..., unsigned, ffmpeg not
  bundled, NOT run-tested on Windows. README polish section.
- Still NOT complete: 10 shapes plan-only (weights/consent/
  licence/generation/external app/live capture), opacity geq
  is slow at large sizes, reverb is an aecho approximation,
  transcribe weights + licence undecided, Windows exe not
  run-tested on real Windows, rfd dialogs untested headless.
## Effects round + all-shapes demo + Windows rebuild (2026-12-14)
- Real effects in execute_real via `real_effects` (opt-in, default
  plan unchanged): eq (brightness/contrast/saturation/gamma), hue,
  blur (gblur), sharpen (unsharp), vignette, chromakey (keyed to
  black in yuv420p), crop (normalised), zoom (centre crop + scale
  back), fade_in/fade_out (video+audio), volume (gain_db after
  loudnorm). Shared validated filter chain in real_render.rs;
  unknown kind / out-of-range / missing param refuses `input`;
  video effects before captions/overlay, fades after. Wired into
  generic renderer (55 MCP schemas + davinci) and RealRenderFields
  + 26 flat-field shapes; lossless stream-copy refuses effects.
  Results carry `effects_applied` labels.
- DaVinci starter tree renders as labelled ffmpeg approximation
  (exposure->eq brightness, balance neutral, contrast/saturation
  ->eq, power window->vignette, look temp->hue), reported in
  `color_approx`; `color_approx:false` ungraded; curves/LUT/FX/
  qualifiers/non-serial refuse unsupported. NOT a Resolve grade.
- All 72 real-capable shapes now individually demoed: the 42 not
  demoed in rounds 1-4 rendered this round (demo_all.py, 42/42
  verified, 640x360, -13.99..-14.05 LUFS; piskel 333ms loudness
  unmeasured). 10 shapes whose delivery check verifies measured
  vs planned duration render plan-length caller media.
- GUI: text badges [REAL]/[PLAN]/[CLI ONLY], [DONE]/[RUN]/[WAIT]/
  [REFUSED] strip, QUEUED/RUNNING/... inspector chips, [AS] logo
  (circle glyphs were tofu); Persian fa_display now on inspector
  stage labels/decisions, project/media/track/clip names.
  Screenshots work/effects-round/gui/ (Xvfb).
- Core 2112 tests, UI 1, 0 warnings, MCP 94 unique (real_effects
  on 56 schemas; baocut+effects and davinci approx MCP calls
  verified, unknown effect isError input). Evidence
  work/effects-round/REPORT.md.
- Windows zip rebuilt: ali-studio.exe 18,624,512 B +
  ali-studio-ui.exe 18,527,232 B + libunwind.dll, zip 12,530,897 B
  sha256 de7a6d01..., unsigned, ffmpeg not bundled, NOT run-tested
  on Windows. README-WINDOWS.md effects-round section.
- Still NOT complete: 10 shapes plan-only (weights/consent/
  licence/generation/external app/live capture), effects inside
  shape plans (node graphs/keyframes) still plan-only beyond the
  labelled approximation, transcribe weights + licence undecided,
  Windows exe not run on real Windows.
## Real-render round 4 + shape browser + Windows rebuild (2026-12-14)
- execute_real (opt-in, default plan unchanged) now renders the
  last renderable batch (30 shapes): baocut, diffusion-editor,
  explainroo, gsap-timeline, herk-edit, html-anim, hyperframes,
  hypit-clone, kinetograph, makemyclip, explainer-canvas,
  motion-plan, motion-skills, motlab, natron, chatcut, openmotion,
  opentake, oxframe, picasso-suite, pireel, ripclips, rive,
  stickman (Code Engine styles only; Model Engine refuses),
  take-one, threejs, uncut-edit, vedit-edit, yap-studio via shared
  RealRenderFields/execute_generic (real_frames / real_clips +
  real_transitions / source_path, loudnorm -14); lossless-cut via
  dedicated stream-copy renderer (no re-encode/loudnorm, keyframe
  snap, measured duration reported).
- Shape counts: 82 shapes, 72 real-capable, 10 plan-only with
  named blockers refusing execute_real unsupported: eyes-index
  (analysis-only, transcribe/OCR weights), transcribe-fast +
  transcribe-cpp + whisperx (weights), kokoro-tts (TTS weights),
  musetalk (consent + weights), obs (live capture/streaming),
  openvideogen (generation), remotion-render (licence gate),
  resolve-adapter (external Resolve app, routes only).
- Core shape catalog (rust_form/catalog.rs): SHAPE_CATALOG +
  run_shape(name, spec JSON) dispatch for all 82 shapes.
- GUI shape browser: Shapes tab in inspector listing all 82 with
  REAL/PLAN badges from core catalog, search, All/Real/Plan
  filter, spec-JSON editor, execute_real checkbox (disabled for
  plan-only), Run via worker; openvideogen CLI-only, Run disabled.
  Screenshot work/real-render-4/gui/screenshot.png (Xvfb).
- Demo work/real-render-4/demo/run_demo.sh exit 0: 7 MP4s verified
  (baocut/hypit-clone/picasso-suite 4000ms, kinetograph/gsap/
  stickman 2000ms, lossless-cut stream-copy 4231ms; -14.03..-14.05
  LUFS except lossless un-normalised -21.81) + kokoro refusal.
- Core 2110 tests, UI 1, 0 warnings, MCP 94 unique (execute_real
  props on round-4 shapes; baocut MCP render + kokoro refusal in
  session). Evidence work/real-render-4/REPORT.md.
- Windows zip rebuilt: ali-studio.exe 18,368,512 B +
  ali-studio-ui.exe 18,404,352 B (grew: catalog dispatch pulls all
  shapes into UI) + libunwind.dll, zip 12,417,690 B sha256
  d620e569..., unsigned, ffmpeg not bundled, NOT run-tested on
  Windows. README-WINDOWS.md round-4 section.
- Still NOT complete: 10 shapes plan-only (blockers above),
  effects/colour/graphs plan-only in real render, transcribe
  weights + licence undecided, Windows exe not run on real Windows.
## Real-render round 3 + Windows rebuild (2026-12-14)
- execute_real (opt-in, default plan unchanged) now also renders
  25 more shapes via shared execute_generic/render_frames:
  animation frame sequences (pencil2d, krita-animation, opentoonz,
  tahoma2d, synfig, grease-pencil, tupitube, wick, enve,
  glaxnimate, aseprite, piskel, libresprite — caller PNG frames
  + optional caller audio loudnorm -14), editor timelines (olive,
  flowblade, pitivi, openshot, blender-vse, avid, vsdc) and motion
  shapes (motion, lottie-author, lottie-render, manim, animejs —
  caller/Lane-A frames; no rasteriser bundled, frames not drawn).
  Generic fields: real_frames / real_clips / real_transitions /
  audio_path / real_width / real_height / real_vertical.
- Transitions render via xfade+acrossfade in render_clips
  (cross_dissolve/wipe/slide/fade_black/..., overlap shortens
  output to plan math); opencut spec transitions (wipe/slide now
  accepted), shotcut + davinci-resolve cross-dissolves wired.
  Kdenlive stays concat (plan duration does not subtract overlap).
- Shape counts: 82 shapes, 42 real-capable (39 execute_real + 3
  inherent), 40 plan-only (several by design: weights/consent/
  licence). No final-cut/premiere shapes exist in the crate.
- Demo work/real-render-3/demo/run_demo.sh exit 0: 7 MP4s verified
  (pencil2d 2000ms, aseprite 500ms, olive 4000ms, vsdc slide
  3500ms, opencut wipe 3500ms 1080x1920, motion 2000ms, manim
  3000ms; -13.98..-14.05 LUFS). Representative per group.
- Core 2107 tests, 0 warnings, MCP 94 unique (execute_real props
  on all 25 round-3 shapes). Evidence work/real-render-3/REPORT.md.
- Windows zip rebuilt: ali-studio.exe 18,086,912 B +
  ali-studio-ui.exe 8,519,168 B + libunwind.dll, zip 9,150,654 B
  sha256 64f85a7e..., unsigned, ffmpeg not bundled, NOT run-tested
  on Windows. README-WINDOWS.md updated with round-3 notes.
- Still NOT complete: 40 shapes plan-only, effects/colour/graphs
  plan-only in real render, transcribe weights + licence
  undecided, Windows exe not run on real Windows.
## Real-render round 2 + Windows rebuild (2026-12-14)
- execute_real (opt-in, default plan unchanged) now also renders:
  autosubs (caller SRT burn, karaoke word highlight, vertical
  face-track crop from caller boxes — NO face detector),
  concat-project, storyline, promo-film, montage (real_clips),
  thumbnail (real 1280x720 PNG), opencut, shotcut, kdenlive,
  davinci-resolve deliver preset. Shorts gained karaoke_words +
  face_track. Shared render_clips in real_render.rs (multi-file,
  overlay, karaoke, face crop, loudnorm -14, measured verify).
- Demo work/real-render-2/demo/run_demo.sh exit 0: 10 MP4s verified
  (autosubs 8.000s 1080x1920 -13.97 LUFS; concat/promo/montage
  4.000s 640x360; storyline/opencut/shotcut/kdenlive/davinci/shorts
  4.000s 1080x1920; all -13.95..-13.99 LUFS) + thumbnail.png
  1280x720. Transitions in timeline shapes stay plan-only in the
  real render (concat cuts); measured duration from rendered file.
- Core 2104 tests, 0 warnings, MCP 94 unique (execute_real schema
  props on all 10 shapes). Evidence work/real-render-2/REPORT.md.
- Windows zip rebuilt: ali-studio.exe 17,406,464 B +
  ali-studio-ui.exe 8,519,680 B + libunwind.dll, zip 8,937,021 B
  sha256 2e96ccd4..., unsigned, ffmpeg not bundled, NOT run-tested
  on Windows. README-WINDOWS.md updated with round-2 notes.
- Still NOT complete: most other shapes plan-only, transcribe
  weights + licence undecided, Windows exe not run on real Windows.
## Real-render wiring + Windows package (2026-12-13)
- execute_real opt-in renders real MP4s: shorts (2x 3.000s 1080x1920
  -14.0 LUFS), talking-head (3.400s reel), transcript-edit (4.000s
  EDL concat+captions), rank-clips micro profile (2x 4.000s vertical).
  Default plan behaviour unchanged. Demo work/real-render/demo/.
- Already-real verified: declarative 4.043s, vawe 1.000s,
  frame-motion 1.000s, scene-detect 3 exact, silence-trim fallback
  only (VAD speech path NOT proven).
- Windows: cross-built release x86_64-pc-windows-gnullvm (llvm-mingw)
  ali-studio.exe 17.2MB + ali-studio-ui.exe 8.5MB + libunwind.dll,
  zip work/windows-package/ali-studio-windows.zip (8.8MB), unsigned,
  needs ffmpeg/ffprobe on PATH. gnu/msvc linkers absent in VM initially.
- Core 2100 tests, 0 warnings, MCP 94. Evidence work/real-render/REPORT.md.
- Still NOT complete: most shapes plan-only, transcribe weights +
  licence undecided, Windows exe not run on real Windows yet.
## UI completion + engine gaps (2026-12-13)
- Engine: 2 video tracks (PiP/image overlay) + 2 audio tracks, speed
  0.1..=10 retime, wipe/slide xfade transitions — real tests
  (tests/engine_gaps.rs), demo gaps-demo.mp4 3.540s. >2 tracks,
  unknown transition kinds, out-of-range speed refused.
- UI: real ffmpeg preview frame texture on seek (screenshot verified
  Xvfb), rfd file dialogs + drag-drop, timeline split/trim/delete
  wired to core timeline_edit, cooperative pipeline cancel (stage
  boundary, Skip-policy bypass), `ali-studio ui` launcher
  (missing = missing_tool exit 2), Persian shaping via
  arabic_reshaper 0.4 + unicode-bidi on labels (screenshot: titles
  joined; inspector stage labels still unshaped).
- Core 2096 tests, UI 1, 0 warnings, MCP 94. Evidence:
  work/ui-engine-gaps/REPORT.md.
- Still NOT complete: most shapes plan-only, transcribe weights +
  licence undecided, rfd dialog untested headless.
## Frontend integration + pipeline real runner (2026-12-13)
- Pipeline executes for real: `EngineRunner` (pipeline/engine_runner.rs)
  runs probe/scene-detect/silence-trim/caption-from-SRT/overlay/loudness/
  export/verify/deliver via VideoEngine when `execute_real: true`
  (CLI/MCP/GUI); edit-plan + alignment + Lane A caption tools stay
  plan-only labelled; transcribe without transcript/weights =
  missing_tool. Demo: synthetic 4 s clip + SRT -> verified reels
  1080x1920 4.017 s MP4. Core tests 2083 passed / 0 failed, 0 warnings.
- GUI integrated: `crates/ali-studio-ui` (egui/eframe 0.32) depends on
  core, real Project/Timeline types, worker thread + mpsc, buttons run
  real engine/pipeline on caller paths, refusals logged with kinds,
  Vazirmatn OFL bundled. Workspace member with default-members=core;
  checks on rustc 1.85.1 via MSRV-fallback resolver + committed lock
  (core MSRV not raised). GUI visually verified under Xvfb after
  installing libxkbcommon-x11-0 (screenshot in
  work/frontend-integration/gui-smoke/); Persian shaping still broken
  (egui limit). Full evidence: work/frontend-integration/REPORT.md.
- Still NOT complete: most shapes plan-only, preview placeholder,
  cancel unwired, no file dialogs/trim/split, transcribe weights +
  licence undecided, multi-track/speed refused.

- Name chosen: Ali Studio (user, 2026-12-02)
- Deep research completed: no automatic reverse-and-rebuild tool exists
- Master Prompt v3 built 2026-12-02: `Master_Prompt_v3_Ali_Studio.md` (7 v2 flaws fixed, A–D evidence merged)
- User's list received: 33 tools/skills (not 20), saved in `TOOLS-LIST-2026-12-02.md`
- Inventory of all 33 done (`INVENTORY-33.md`, 2026-12-02): 20 MIT, 3 Apache-2.0,
  2 BSD, 2 Unlicense, 1 LGPL (FFmpeg), 1 source-available (Remotion),
  3 with no LICENSE file. No GPL tool in the list — nothing forces Ali Studio GPL.
- Agent A — engine v0.1 done (`work/engine-v01/REPORT.md`): FFmpeg 8.1.2,
  probe → cut → verify loop, full run 2.94 s, exit 0. Re-encode cut exactly
  2.000 s / 60 frames; stream-copy 2.133 s (13x faster, not frame-accurate).
  Rust std-only CLI, zero dependencies, built offline.
- Agent B — skills port done (`work/skills-port/`): Ali Studio SKILL.md +
  10 MCP tool drafts from ffmpeg-skill (v4.39.0, MIT); 32 tools not yet ported.
  Nothing executes yet — MCP server and `doctor` not implemented.
- Agent C — caption/audio done (`work/caption-audio/`): WhisperX as caption
  source (word timestamps + diarization), Silero VAD for silence mapping,
  PySceneDetect for scene candidates, auto-editor last with a keep-list.
  No model weights downloaded; not tested on real audio yet.
- Agent D — timeline/motion done (`work/timeline-motion/`): v0.2 timeline
  model proposed on OpenTimelineIO (Track/Clip/Gap/Transition, frame-based);
  HyperFrames (Apache-2.0) as default motion path via subprocess, Remotion
  optional/gated (source-available licence).
- Top 5 for v0.1: ffmpeg-skill, silero-vad, auto-editor, PySceneDetect,
  claude-motion-design. Excluded first: MotionClone (no licence, generation
  model), davinci-resolve-mcp (needs paid Resolve), uncut/yap-studio (macOS-only).
- Agent G — MERGE done (`work/merge-main/MERGE-REPORT.md`): Timeline v0.2
  (RationalTime/TimeRange, tracks, Clip/Gap/Transition) + async
  `VideoEngine` with a real FFmpeg-subprocess driver + CLI
  (`doctor`, `inspect`/`probe`, `cut`, `verify`, `render`) in the main
  crate. `cargo build --offline` exit 0 (0 warnings), `cargo test
  --offline` 8 passed / 0 failed, release build exit 0. Real loop on a
  synthetic 5 s clip: probe 5.000 s → re-encode cut 1.5–3.5 s = exactly
  2.000 s → verify PASS; `render` of a single-clip project.json =
  2.000 s; two-clip render correctly refused (exit 2). Stream-copy cut
  reproduced at 2.133 s (keyframe snap). `PRODUCT_NAME = "Ali Studio"`
  defined in one place in lib.rs (provisional/changeable).
- Agent K — DRIVERS MERGE done (`work/merge-drivers/MERGE-REPORT-3.md`,
  2026-12-02): Agent J's scene-detect + silence-trim drivers moved into
  the main crate (`driver_common.rs`, `scene_detect.rs`,
  `silence_trim.rs` as modules) and wired into `VideoEngine` + CLI
  (`scene-detect`, `silence-trim`). `VideoError` gained dedicated
  `Timeout` / `NotMeasured` variants (no more TODO mapping). `cargo
  test --offline` 32 passed / 0 failed (12 existing + 20 moved-in
  driver tests, incl. 3 real-tool integrations). Real CLI run on the
  6 s synthetic clip (2 s tone + 4 s silence): scene-detect = 1 scene,
  0–6 s, verified:true; silence-trim = 6.000 s → 2.200 s, ffprobe-verified,
  guard `vad-empty-fallback-loudness` (sine tone is not speech — correct).
  `doctor` now reports both drivers AVAILABLE. Missing input and
  output==input both correctly refused (exit 2). The Silero ONNX model
  (~2.2 MB) is NOT vendored into the crate — resolved from
  `work/drivers-scene-silence/` or `ALI_STUDIO_VAD_MODEL`; its own
  terms were not separately checked.
- Agent I — MULTI-CLIP MERGE done (`work/merge-multiclip/MERGE-REPORT-2.md`,
  2026-12-02): `render` now handles 2-3+ clips on one video track
  (cut each clip, gaps as black+silence, concat segments); new CLI
  `concat` (3 files → 6.043 s, verify PASS at tol 0.15) and
  `import-otio` (minimal OTIO JSON subset; a 3-clip .otio imports and
  renders to 6.043 s; unknown transition type and missing file both
  correctly refused, exit 2). Fixed a real bug found by the first
  concat test: Agent G's concat list used relative paths, which ffmpeg
  resolves relative to the list file — now absolute paths. `cargo
  test --offline` 12 passed / 0 failed, 0 warnings; release build exit
  0 (1,489,960 bytes) and renders the 3-clip project to 6.043 s.
  Single-clip render still exact (2.000 s). Transitions, audio tracks,
  multiple video tracks and speed != 1.0 are refused with clear errors.
  OTIO export NOT implemented. The +0.043 s multi-clip offset is
  recorded (concat-path only, tol 0.15), not hidden.
- Agent M — TOOLS MERGE done (`work/merge-tools-2/MERGE-REPORT-4.md`,
  2026-12-02): Agent L's caption / overlay / loudness / export drivers
  moved into the main crate (`src/tools/` module) and wired into
  `VideoEngine` + CLI (`caption`, `overlay`, `loudness`, `export`).
  L's `driver_common.rs` was NOT copied — the crate already has the
  newer copy (Agent K, `to_video_error()` returns `VideoError`); one
  copy only. ffmpeg-skill dir is a configured path
  (`ALI_STUDIO_FFMPEG_SKILL_DIR`, dev default
  `work/install-ffmpeg-skill/repo`). `cargo test --offline` 49 lib
  tests passed / 0 failed (32 existing + 17 moved-in unit tests) +
  7 moved-in integration tests passed (90.87 s); `cargo build
  --offline --all-targets` 0 warnings; release build exit 0
  (1,900,568 bytes). Demo chain via the CLI on a synthetic 5 s clip:
  caption burn (2 cues, 5.015 s) → overlay (5.015 s) → loudness
  (-14.01 LUFS) → export reels (1080x1920, 5.015 s), every step
  ffprobe-verified. Negatives correctly refused (exit 2): caption
  `--transcribe`, export preset `youtube`, overlay `--image`.
  `doctor` now reports all four tools AVAILABLE.
- Agent N — MCP SERVER done (`work/mcp-server/MERGE-REPORT-5.md`,
  2026-12-02): minimal JSON-RPC MCP server (`src/mcp.rs`, protocol
  `2024-11-05`, stdio, serde_json only, no new crates) exposing all
  10 tools from `mcp-tools.json`, dispatching only to existing
  `VideoEngine` methods — no ffmpeg logic re-implemented. New CLI
  `ali-studio mcp` (runs until stdin EOF, exit 0). `cargo build
  --offline` exit 0, 0 warnings; `cargo test --offline --lib`
  58 passed / 0 failed (49 existing + 9 new MCP tests, incl. a
  compile-time cross-check of tool names/required fields against the
  draft file). Real stdio session on a synthetic 5 s clip:
  initialize → 2024-11-05; tools/list → 10 tools; probe → 5.0 s,
  h264 1280x720, verified; verify → verified true; cut 1.5–3.5 →
  exactly 2.000 s, ffprobe-verified; scene-detect → 1 scene, 0–5 s;
  caption transcribe → isError, kind `unsupported` (no engine, no
  weights, never invents dialogue). Negatives over stdio: call
  before initialize → -32002; malformed JSON → -32700; unknown
  method → -32601; unknown tool → isError `unsupported`;
  notifications get no response. Relative paths resolve against
  the server's cwd (recorded: first session run with a relative
  path correctly failed `input not found`). Server is stdio-only,
  single client, no auth — a local agent tool, not a network service.

- Agent R — RUST-FORM MERGE done (`work/merge-rust-form/MERGE-REPORT-6.md`,
  2026-12-02): Agent P's Rust-form shorts / transcript-edit /
  talking-head state machines moved into the main crate (`src/rust_form/`
  module) and wired into `VideoEngine` + CLI (`shorts`,
  `transcript-edit`, `talking-head`, all on caller-supplied transcript/
  word JSON). Dedup: P's `ErrorKind`/`RustFormError`/`ExportPreset`
  dropped — errors are the crate's single `DriverError`, presets are
  the crate's single `tools::export::Preset` (added `Serialize` to it);
  shared `TranscriptSegment`/`VerticalCrop`/`vertical_crop_plan` live
  once in `rust_form/mod.rs`. `shorts` is the GENERIC shorts shape
  only — NOT a port of claude-shorts' workflow (labelled so in code,
  help and report). `cargo test --offline` 77 lib passed / 0 failed
  (58 existing + 19 moved-in) + 7 integration passed; `cargo build
  --offline --all-targets` 0 warnings; release build exit 0 (49.69 s,
  2,523,048 bytes). Real CLI demo on synthetic JSON: shorts export
  2 clips / 80,000 ms; transcript-edit EDL 2 entries, cut plan
  [(0,20000),(30000,90000)], rendered 80,000 ms, self-evaluate
  passed; talking-head without `--approve` refuses exit 2 with an
  explicit "approval required" message, with `--approve` renders
  1080x1920 / 1,500 ms / -14 LUFS, bad style refused exit 2.
  `demo_rust_form` example runs all three pipelines + both refusals
  (transcribe, HyperFrames) exit 0. Transcribe, HyperFrames render,
  face-track, colour grading and natural-pause cutting still refuse
  `Unsupported`, honestly. No 33 tools merged; nothing converted to
  Rust beyond these original Rust-form modules.
- Agent S — RUST-FORM MERGE ROUND 2 done (`work/merge-rust-form-2/MERGE-REPORT-7.md`,
  2026-12-02): five more Rust-form modules moved into the main crate
  (`src/rust_form/`): Agent Q's take-one / herk-edit / motion-skills,
  Mort1d promo-film, the davinci-resolve-mcp adapter, uncut, and the
  editly JSON5 driver — wired into `VideoEngine` + CLI (`take-one`,
  `herk-edit`, `motion-skills`, `promo-film`, `resolve-adapter`,
  `uncut-edit`, `declarative-edit`). Dedup: Q's `ToolError` (incl.
  never-constructed `ToolFailed`), Mort1d's `ErrorKind`/`RustFormError`/
  `ReviewGate`, the adapter's `ErrorKind`/`AdapterError` + whole
  Timeline v0.2 mirror, and Uncut's `UncutError`/`Word` all dropped;
  errors are the crate's single `DriverError`; `TimeRangeMs`,
  `Word` (moved from `talking_head`), `AxisScore`, `ReviewGate`,
  `PaidService` and one shared `SceneSpec` live once in
  `rust_form/mod.rs`; herk export uses the crate's single
  `tools::export::Preset`. `cargo test --offline` 140 lib passed /
  0 failed (77 after round 1 + 63) + 8 integration passed (7 tools +
  1 new declarative-edit render test); `cargo build --offline` 0
  warnings; release build exit 0 (73 s, 3,309,456 bytes). Real CLI
  demos on synthetic JSON: take-one Delivered 2,000 ms / 1920x1080;
  herk-edit Exported 2,000 ms kept / reels; motion-skills Rendered
  60 frames / kinetic-typography / HtmlLaneA; promo-film Delivered,
  best concept "kinetic type"; resolve-adapter routes
  `timeline list` -> TimelineList, refuses grade/Fusion/AI as
  unsupported (capabilities: 55 tools, 21 routed, 34 refused);
  uncut-edit Delivered, render plan 3 clips / 8,000 ms, transcript
  cut kept 2 ranges (fillers + long pause removed); declarative-edit
  rendered a REAL 2+2 s spec to 4.043 s MP4, verified:true (known
  +0.043 s concat offset, tol 0.15). Refusals verified on the CLI:
  `--request-paid elevenlabs` exit 2 unsupported, manim pack exit 2
  unsupported. All seven modules are re-expressions of each
  workflow's shape in Rust, NOT ports of the original tools' code;
  herk-edit covers only the 4-step shape from the inventory summary,
  not the 15 skills / 406 style cards. No 33 tools merged.
- Agent T — RUST-FORM MERGE ROUND 3 done (`work/merge-rust-form-3/MERGE-REPORT-8.md`,
  2026-12-02): six more Rust-form modules moved into the main crate
  (`src/rust_form/`): motion-design (LottieFiles motion-design skill:
  brief -> plan -> quality -> Lane A scene -> frame check),
  yap-studio (talking-head trim/caption/phone review), whisper-cpp
  (whisper.cpp subprocess transcribe driver, draft timing), vawe
  (HTML-to-MP4 Lane A driver), frame-motion (deterministic render
  shape), remotion (Remotion Lane B adapter, licence-gated) — wired
  into `VideoEngine` + CLI (`motion-plan`, `yap-studio`,
  `transcribe-cpp`, `vawe-render`, `frame-motion`,
  `remotion-render`). Dedup: motion-design's `MotionError` + own
  `SceneSpec`, yap's `ErrorKind`/`RustFormError`/`TimeRangeMs`/`Word`/
  `PaidService`, whisper-cpp's `ErrorKind`/`WhisperCppError`/`Word`,
  vawe's `VaweError`, frame-motion's `ErrorKind`/`FrameMotionError`/
  `ReviewGate`/`SceneSpec`, Remotion's `LaneBError` (incl.
  `RendererError` -> `FfmpegError` with a `renderer_error:` prefix)
  all dropped; errors are the crate's single `DriverError`. Shared
  `Word` gained `is_filler`/`is_restart` (yap story cut); shared
  `SceneSpec` gained optional `width`/`height`/`html_path` +
  `transform_only_primary`/`reduced_motion_alternative`/
  `animated_elements` (one `SceneSpec` only); whisper's segment is
  renamed `WhisperSegment` (words + `timing: "word"|"rough"`).
  `cargo test --offline` 206 lib passed / 0 failed (140 after round
  2 + 66) + 8 integration passed (7 tools + 1 rust-form); `cargo
  build --offline` 0 warnings; tokio gained the `time` feature
  (transcribe-cpp timeout); release build exit 0 (2m14s, 3,901,616
  bytes). Real CLI demos (`work/merge-rust-form-3/demo/`):
  motion-plan 385 ms EaseOut, quality passed, scene validated;
  yap-studio Delivered, kept 3,000 ms, all 5 verify checks passed;
  vawe-render 10 frames -> 1.000 s MP4 640x360 verified:true, full
  decode OK, frames differ (seek works); frame-motion plan 10
  frames + beats [0.0, 0.5] + Lane A render 1920x1080 1.000 s
  verified:true, full decode OK; transcribe-cpp refuses MissingTool
  exit 2 (no whisper-cli, no model — nothing downloaded) and
  `.en` model + fa refuses Input exit 2; remotion-render refuses
  Unsupported exit 2 with no eligibility declared, and MissingTool
  exit 2 once declared (Remotion not installed). No 33 tools merged;
  all six modules are re-expressions of each workflow's shape in
  Rust, NOT ports of the original tools' code. Timing from
  transcribe-cpp is DRAFT and Persian word timing is UNPROVEN; no
  model weights downloaded; no real Remotion render has run.
- Agent U — RUST-FORM MERGE ROUND 4 done (`work/merge-rust-form-4/MERGE-REPORT-9.md`,
  2026-12-02): nine more Rust-form modules moved into the main crate
  (`src/rust_form/`): thumbforge (thumbnail plans + header-only
  compliance), motion-canvas (explainer project, tween steps),
  vedit (EDL, autocut, shorts, thumbs, render), ripclips (shorts
  pipeline, centre-crop reframe), explainroo (explainer film,
  word-cut), makemyclip (editor with undo/redo, reframe, cut-check),
  autoclip (local clip ranking), html-animation (HTML animation job,
  motion languages), faster-whisper (faster-whisper transcribe
  driver, timing rough) — wired into `VideoEngine` + CLI
  (`thumbnail`, `explainer-canvas`, `vedit-edit`, `ripclips`,
  `explainroo`, `makemyclip`, `rank-clips`, `html-anim`,
  `transcribe-fast`). Dedup: thumbforge's `ThumbError`, motion-canvas's
  `ToolError`/`TimeRangeMs`/`SceneSpec`, vedit's `ErrorKind`/`VeditError`/
  `TimeRangeMs` (its `Word` kept as `VeditWord`), ripclips's
  `ErrorKind`/`RustFormError`/`TranscriptSegment`/`ExportPreset`,
  explainroo's `ErrorKind`/`ExplainrooError`/`ReviewGate`/`SceneSpec`,
  makemyclip's `ErrorKind`/`McError`/`TimeRangeMs` (its `Word` kept as
  `McWord`), autoclip's `ErrorKind`/`ClipError`/`TimeRangeMs`,
  html-animation's `HtmlAnimError` enum + helpers (its seconds-based
  `SceneSpec` kept, module-scoped), faster-whisper's local `DriverError`
  enum (its `Word` kept as `FwWord`) all dropped; errors are the
  crate's single `DriverError`. Shared `TimeRangeMs` gained
  `contains()` (motion-canvas) and `contains_ms()` (makemyclip);
  shared `SceneSpec::validate()` now also enforces the Lane A limits
  (at most 20 animated elements, known dimensions non-zero).
  `cargo test --offline` 324 lib passed / 0 failed (206 after round
  3 + 118) + 16 rust-form integration passed (7 tools + 1 declarative
  + 15 vedit, ported from the work-dir test) + 7 tools integration
  passed; `cargo build --offline --all-targets` 0 warnings; release
  build exit 0 (2m06s, 5,132,784 bytes). Real CLI demos
  (`work/merge-rust-form-4/demo/`): thumbnail 2 plans, hero ordinal
  1, compliance None (no image supplied — unmeasured, never faked);
  explainer-canvas Delivered, 60 frames, frame_verified true;
  vedit-edit 3 clips / 19,940 ms, shorts 1, thumbnail at 1,000 ms,
  render_verified None (no measurement supplied); ripclips
  Delivered, 2 moments / 2 clips 1080x1920; explainroo Delivered,
  render plan 400 ms / 12 frames (first run failed exit 2 on the
  demo's size name `16:9` — valid names are youtube/vertical/4:5/
  square; fixed in the demo spec, not in code); makemyclip Exported,
  kept 4,500 ms, 1 caption, op_count 8; rank-clips 3 candidates /
  3 selected, all `score_source: "local"` (NOT LLM scores);
  html-anim Delivered, plan 60 frames, frame check passed;
  transcribe-fast refuses MissingTool exit 2 with no model (nothing
  downloaded), and with a non-model path the sidecar runs and fails
  honestly exit 2 (proving the subprocess path); missing input
  refuses exit 2 (ffmpeg error). Extra refusals verified exit 2:
  makemyclip fcpxml + cover reframe (unsupported, with the fix),
  rank-clips with no kept intervals (NotMeasured). No 33 tools
  merged; all nine modules are re-expressions of each workflow's
  shape in Rust, NOT ports of the original tools' code.
- Agent V — MCP RUST-FORM EXPOSURE done (`work/mcp-rust-form/MERGE-REPORT-10.md`,
  2026-12-02): the MCP server (`src/mcp.rs`) now exposes all 25
  rust_form pipelines as MCP tools over stdio, in addition to the
  original 10 — 35 tools total (`shorts`, `transcript-edit`,
  `talking-head`, `take-one`, `herk-edit`, `motion-skills`,
  `promo-film`, `resolve-adapter`, `uncut-edit`, `declarative-edit`,
  `motion-plan`, `yap-studio`, `transcribe-cpp`, `vawe-render`,
  `frame-motion`, `remotion-render`, `thumbnail`, `explainer-canvas`,
  `vedit-edit`, `ripclips`, `explainroo`, `makemyclip`, `rank-clips`,
  `html-anim`, `transcribe-fast`). Each dispatches to the existing
  `VideoEngine` method — no ffmpeg logic re-implemented. Arguments
  are the request fields flat, or one `spec` object, or `spec_file`
  (path to a JSON file holding the request; `declarative-edit` takes
  `spec_file`/`spec_text` JSON5 instead). Failures return MCP
  `isError: true` with structured `{kind, message}`. `cargo test
  --offline` 333 lib passed / 0 failed (324 after round 4 + 9 new
  MCP tests) + 16 rust-form integration + 7 tools integration
  passed (356 total); `cargo build --offline --all-targets` 0
  warnings; release build exit 0 (3m38s, 5,644,600 bytes) and the
  release binary lists 35 tools. Real stdio session
  (`work/mcp-rust-form/session.jsonl`, 14 responses, exit 0, stderr
  empty): call before initialize -> -32002; initialize -> 2024-11-05;
  tools/list -> 35 tools, all unique; rank-clips -> ok,
  `score_source: "local"`; shorts -> ok, 2 clips / 80,000 ms;
  resolve-adapter `timeline list` -> Routed TimelineList;
  remotion-render -> isError `unsupported` (licence gate);
  transcribe-cpp -> isError `missing_tool` (no binary/model, nothing
  downloaded); declarative-edit with no spec -> isError `input`;
  unknown tool -> isError `unsupported`; vawe-render -> REAL render,
  10 frames -> 1.000 s MP4 640x360, verified:true, ffprobe-verified
  and full decode OK; unknown method -> -32601; malformed JSON ->
  -32700; ping -> {}; notification -> no response. No 33 tools
  merged; the 25 tools are Rust-form re-expressions of workflow
  shapes, NOT ports of the originals. Server is still stdio-only,
  single client, no auth — a local agent tool, not a network service.
- Agent W — RUST-FORM MERGE ROUND 5 done (`work/merge-rust-form-5/MERGE-REPORT-11.md`,
  2026-12-02): merged 7 more Rust-form workflow shapes into
  `crates/ali-studio/src/rust_form/` (32 total now), each with a CLI
  command and an MCP tool: `montage` (OpenMontage orchestration —
  12 pipelines, budget, provider scoring, approvals, tool routing;
  AGPLv3, original re-expression only, never copied/invoked),
  `openmotion` (Motion.md recreate — shots -> brand kit -> Lane A
  scenes -> frame check -> review -> render plan; licence Apache-2.0
  per secondary sources only, NOT verified from the LICENSE file),
  `chatcut` (OpenChatCut conversational edit sessions — draft ->
  review -> apply as one undo step -> multitrack timeline ->
  transcript cut -> captions -> publish with explicit confirmation;
  AGPL-3.0-or-later, original re-expression only), `motlab`
  (video-as-code — `renderAt(t)` scene pages -> frame check ->
  review notes -> revise -> render plan; depth/matte refused),
  `hypit-clone` (Hypit clone shape — word-anchored script ->
  storyboard -> 8-lens variants -> render plan -> verify; face-swap /
  identity generation and copying reference footage refused;
  modified Apache-2.0), `baocut` (BaoCut shape — transcript ->
  subtitles -> talking-head cut -> style -> review max 3 rounds ->
  export; source-available Community License, original re-expression
  only), `kinetograph` (Lane K, third render lane — init -> select
  composition -> render/track/still PLANS only, no GPU compositor
  here; real render stays `Unsupported`). `oxframe/rust-form/` did
  NOT exist when checked, so oxframe was skipped per the task and is
  NOT merged. Dedup: all local error types / `TimeRangeMs` /
  `AxisScore` / `ReviewGate` / `SceneSpec` / `PaidService` duplicates
  dropped for the single `DriverError` + shared `rust_form` types
  (kept module-local by precedent: `FrameCheck` in several modules,
  `ChatWord`/`BaoWord` speaker/range-shaped words, the openchatcut
  multitrack timeline, motlab's notes-based `ReviewGate`, baocut's
  approval `ReviewGate`, openmontage's flattened `route_tool`).
  Two real bugs found and fixed during the merge: the chatcut wrapper
  called `cut_fillers()`/`compress_pauses()` as if they mutated in
  place (both return new values — fixed to use them), and it read
  `session.state` after `undo_last_apply()` had reset it to
  SessionBegun (Applied state is now captured first). Measured:
  `cargo test --offline` 470 lib passed / 0 failed (333 after Agent V
  + 135 from the 7 modules + 2 new MCP tests) + 16 rust-form
  integration + 7 tools integration passed (493 total); `cargo build
  --offline --all-targets` exit 0 with 4 warnings (unused-import
  warnings on test-only glob/import lines that are load-bearing for
  the cfg(test) modules — see MERGE-REPORT-11.md); release build exit
  0 (1m46s, 6,734,552 bytes). All 7 CLIs run exit 0 on synthetic
  demo specs (`work/merge-rust-form-5/demo/`): montage delivered 7
  stages, routed scene_detect, refused tts_selector, spent $0.00;
  openmotion delivered, 2 scenes, review passed, render plan 150
  frames 1080x1920; chatcut delivered, 3 ops applied, AddTransition
  honestly refused by the timeline and recorded, 2 words kept, 1
  caption, publish receipt; motlab delivered, 270 frames / 9.000 s,
  render plan v2; hypit-clone delivered, 2 variants, render plan
  2,600 ms / 78 frames, verify passed; baocut delivered, kept
  0–1,000 + 4,000–10,000 ms, export mp4+srt 7,000 ms; kinetograph
  delivered, plan `npx kinetograph render src/index.tsx --out
  out/renders/Main.mp4`, 60 frames / 2.000 s. Refusals verified exit
  2: montage unknown tool `teleport` (Input); chatcut unconfirmed
  publish (Cancelled). MCP now exposes 42 tools: real stdio session
  (`work/merge-rust-form-5/session.jsonl`, 9 responses, exit 0,
  stderr empty): call before initialize -> -32002; initialize ->
  2024-11-05; tools/list -> 42 tools, all unique, all 7 new present;
  montage -> ok, delivered; kinetograph -> ok; remotion-render with
  empty spec -> isError; unknown method -> -32601; malformed JSON ->
  -32700; ping -> {}; notification -> no response. No 33 tools merged;
  all 32 Rust-form modules are re-expressions of workflow shapes,
  NOT ports of the originals.
- Agent X — RUST-FORM MERGE ROUND 6 done (`work/merge-rust-form-6/MERGE-REPORT-12.md`,
  2026-12-02): merged 6 more Rust-form workflow shapes into
  `crates/ali-studio/src/rust_form/` (38 total now), each with a CLI
  command and an MCP tool: `storyline` (FireRed-OpenStoryline
  intention-driven editing — intention -> caller-supplied analysis ->
  script -> edit plan -> review gate -> render plan -> deliver, plus
  rough cut / skill / refine sections; Apache-2.0, LLM generation
  refused), `pireel` (Pireel editor workbench — import -> transcript
  -> rough cut -> fillers -> captions -> graphics -> review -> export
  -> deliver, 63 tools routed; AGPL-3.0, original re-expression only),
  `gsap-timeline` (GSAP timeline/tween/ease shape as pure functions
  of frame, rendered by Lane A; the GSAP runtime is never vendored or
  executed — proprietary licence, refused), `opentake` (OpenTake
  project flow — import -> genre analysis -> command-based edits ->
  review -> export -> deliver, plus capability-filtered tool routing;
  GPL-3.0, original re-expression only; unauthenticated timeline
  edits refused Cancelled, interchange writers refused),
  `lossless-cut` (LosslessCut stream-copy cut plans from segments +
  keyframes, verified against measured durations; GPL-2.0, original
  re-expression only; smart cut and effects refused), `oxframe`
  (**Lane C**, the Rust-native render lane — brief -> script -> scenes
  (ordered steps, tweens as pure functions of frame) -> check ->
  render plan -> mark rendered only with caller-supplied ffprobe
  measurements -> verify -> deliver; MIT OR Apache-2.0; actual
  render, voice synthesis and GPU/3D refused). `lottie-diffusionstudio`
  and `stickman` had NO `rust-form/` dir (only `repo/` / `repo.json`),
  so they were skipped per the task and are NOT merged. Dedup: all
  local error types / `TimeRangeMs` / `Word` / `ReviewGate` /
  `SceneSpec` duplicates dropped for the single `DriverError` + shared
  `rust_form` types (shared `Word` gained `is_repeat` for firered's
  rough cut; kept module-local by precedent: pireel's word-carrying
  `TranscriptSegment`, opentake's own multitrack `Timeline`/`Fps`,
  gsap's `GsapSceneSpec`/`GsapFrameCheck`, oxframe's `OxSceneSpec`,
  losslesscut's `Segment`/`CutPlan`/`TrackPlan`). Fixed the 4
  unused-import warnings Agent W left: the openmontage `mod tests`
  lacked `#[cfg(test)]` and its test-only imports lived at module
  level — they now live inside the test module, and the openchatcut
  `TimeRangeMs` import was dropped. `cargo check --offline
  --all-targets` exit 0 with 0 warnings. Two real bugs found and
  fixed during the merge: the firered rough cut bridges gaps under
  the pause threshold (test expectation corrected 1,200 -> 1,500 ms
  from the code's own merge rule, not by weakening the rule), and
  the opentake wrapper built no tracks before `AddClip` (tracks are
  now created from the clip specs, in 0, 1, 2, ... order). Measured:
  `cargo test --offline` 627 lib passed / 0 failed (470 after round
  5 + 157 from the 6 modules + wrapper tests) + 16 rust-form
  integration + 7 tools integration passed (650 total); release
  build exit 0 (2m11s, 7,837,472 bytes). All 6 CLIs run exit 0 on
  synthetic demo specs (`work/merge-rust-form-6/demo/`): storyline
  delivered, total 1,000 ms, rough cut kept 1,500 ms, 1 filler
  removed, refine swapped [2,000, 3,000] -> [3,000, 2,000]; pireel
  delivered, kept 10,000 ms, 1 filler removed, 1 caption line,
  reels export, 3 beats, 3 routes (probe / transcribe refused /
  unknown tool error); gsap-timeline delivered, 45 frames /
  1,500 ms, sampled y at frame 15 = 25.0 (power2.out); opentake
  delivered, talking-head, 2 clips after a split, export 5,000 ms /
  150 frames, 3 routes (ProjectInfo / generate refused /
  unknown tool error); lossless-cut exported, 2 plans (keep1
  2,100 -> 2,000 snap, overshoot 100 ms; keep2 exact), verified
  true, snapshot + remux args; oxframe delivered, Lane C, 60
  frames / 2.000 s, check passed, verified true. Refusals verified
  exit 2: opentake unauthenticated edits (Cancelled); lossless-cut
  smart_cut (Unsupported); gsap-timeline unknown ease `wiggle`
  (Input). MCP now exposes 48 tools: real stdio session
  (`work/merge-rust-form-6/session.jsonl`, 12 responses, exit 0,
  stderr empty): call before initialize -> -32002; initialize ->
  2024-11-05; tools/list -> 48 tools, all unique, all 6 new
  present; all 6 new tools -> ok; opentake unauthenticated ->
  isError cancelled; unknown tool -> isError unsupported; empty
  storyline spec -> isError input. No 33 tools merged; all 38
  Rust-form modules are re-expressions of workflow shapes, NOT
  ports of the originals.
- Agent Y — OTIO EXPORT + TRANSITIONS + AUDIO MIX done
  (`work/engine-otio-transitions/MERGE-REPORT-13.md`, 2026-12-02):
  the three remaining engine gaps from the Next step list are now
  closed in the main crate (`src/lib.rs`, `src/main.rs`,
  `src/mcp.rs`). (1) OTIO export: `Project::to_otio_json` writes
  the minimal OTIO JSON subset `import-otio` reads (Timeline.1 /
  Stack.1 / Track.1 / Clip.2 / Gap.1 / Transition.1 SMPTE_Dissolve,
  markers, clip metadata/effects verbatim), so export -> import
  round-trips; what the subset cannot express is refused with ONE
  error listing every unsupported item (multiple video tracks,
  audio tracks, speed != 1.0, non-cross_dissolve transitions).
  New CLI `ali-studio export-otio <project.json> <out.otio.json>`
  and `VideoEngine::export_otio`. (2) Transitions: a
  `cross_dissolve` between two clips now renders as a real
  dissolve (one ffmpeg filter_complex run chaining xfade `fade` +
  acrossfade, offsets from PROBED segment durations, segments
  normalised to first-clip WxH/fps/yuv420p and stereo 44.1 kHz);
  other kinds, zero duration, track-end / back-to-back
  transitions and dissolves longer than a neighbour are refused
  with clear errors. (3) Audio-track mixing: exactly ONE audio
  track is allowed; its clips (volume from clip metadata
  `"volume"`, default 0.5, range 0.0..=1.0) are delayed to their
  derived timeline positions and mixed under the video audio with
  `amix` + single-pass `loudnorm` to -14 LUFS; video is
  stream-copied, output cut to the video duration. Multiple audio
  tracks, audio transitions and speed != 1.0 are refused. MCP now
  exposes 50 tools: `render` and `export-otio` added (project as
  `spec` / `spec_file` / `project_file`, output defaulted next to
  the project file). Measured: `cargo test --offline` 639 lib
  passed / 0 failed (627 after round 6 + 10 new OTIO/transition/
  audio unit tests + 2 new MCP tests) + 6 new engine integration
  + 16 rust-form + 7 tools integration passed (668 total);
  `cargo check --offline --all-targets` exit 0, 0 warnings;
  release build exit 0 (2m09s, 8,145,616 bytes). Real CLI demos
  (`work/engine-otio-transitions/demo/`, synthetic 640x360 clips):
  crossfade 2+2 s - 0.5 s = 3.540 s, verified:true (tol 0.15);
  export-otio -> import-otio -> render gives the same 3.540 s;
  music mix 2+2 s + 4 s music at volume 0.5 = 4.043 s, AAC stereo,
  decodes cleanly, measured **-14.0 LUFS integrated** (ebur128).
  Refusals verified exit 2: wipe transition, two audio tracks,
  export-otio of a project with an audio track (writes no file).
  Real MCP stdio session (`session.jsonl`, 8 responses, exit 0,
  stderr empty): call before initialize -> -32002; initialize ->
  2024-11-05; tools/list -> 50 tools, render + export-otio
  present; render -> ok 3.54 s verified:true; export-otio -> ok
  2 clips / 1 track; unknown tool -> isError unsupported;
  export-otio with audio track -> isError unsupported; ping ->
  {}; notification -> no response. No 33 tools merged; the engine
  is the original FFmpeg-subprocess driver, not a port.
- Agent Z — MERGE ROUND 7 done
  (`work/merge-rust-form-7/MERGE-REPORT-14.md`, 2026-12-02):
  three Rust-form workflow shapes merged into the main crate
  (`src/rust_form/concat.rs`, `src/rust_form/picasso/`,
  `src/rust_form/autosubs/`, wired into `VideoEngine` + CLI +
  MCP). (1) `concat-project` (Concat, AGPL-3.0-or-later, shape
  only): import clips -> validated commands (split/trim/ripple/
  merge, frame-boundary rule, keyframes, effects, transitions) ->
  review bar 8 max 3 rounds -> render plan (exact ffmpeg command
  as data, via Agent Y's concat filter) -> export -> deliver
  (measured only, ±150 ms). The CLI/MCP name is
  `concat-project`, NOT `concat`: plain `concat` is already the
  engine multi-file concat command/tool and shadowing it would
  break existing users. (2) `picasso-suite` (Picasso Suite,
  GPL-3.0-or-later, shape only): eight-page walk
  (Media/Photo/Cut/Edit/Fusion/Color/Fairlight/Deliver, forward
  order enforced) over a millisecond multitrack timeline
  (blade/trim/ripple/roll/slip/slide, snapshot undo), grade and
  Fairlight mix as data, render queue (reels/shorts/tiktok/
  prores caps), interchange plans (OTIO is a plan; EDL/FCP XML/
  AAF refused, `.drp` import refused). (3) `autosubs`
  (AutoSubs, MIT): model selection from the published 19-model
  table (route_model: ru->GigaAM, CJK->SenseVoice, fa->Whisper
  multilingual "small", word timings stay `timing:"rough"`) ->
  caller-supplied transcript -> optional free-form edit with
  auto re-time -> SRT/VTT/JSON/text export -> deliver. MCP now
  exposes 53 tools. Measured: `cargo test --offline` 746 lib
  passed / 0 failed (639 after Agent Y + 107 new: 25 concat +
  36 picasso + 34 autosubs unit + 11 wrapper + 1 retime
  regression) + 21 rust-form + 6 engine + 7 tools
  integration passed (780 total); `cargo check --offline
  --all-targets` exit 0, 0 warnings; release build exit 0
  (2m42s, 8,870,528 bytes). Real CLI demos
  (`work/merge-rust-form-7/demo/`, synthetic specs): all three
  exit 0 — concat-project Delivered (2 clips, 6000 ms, route
  "ali-studio: cut / concat"), picasso-suite Delivered (reels
  8000 ms / 240 frames, verified:true, OTIO plan), autosubs
  Delivered (SRT with speaker prefixes, fa -> Whisper "small").
  Refusals verified exit 2: concat speed 2.0 render plan,
  picasso EDL export, autosubs `align: true` (MMS CC BY-NC).
  Real MCP stdio session (`session.jsonl`, 11 responses, exit 0,
  stderr empty): call before initialize -> -32002; initialize ->
  2024-11-05; tools/list -> 53 tools, all 3 new present, all
  unique; concat-project -> ok delivered:true; picasso-suite ->
  ok; autosubs -> ok; autosubs align -> isError unsupported;
  unknown tool -> isError unsupported; unknown method -> -32601;
  ping -> {}; malformed JSON -> -32700; notification -> no
  response. One real bug found and fixed at merge:
  `retime_after_edit` kept ALL original words on a shortened
  cue, so the retimed segment failed its own validation on
  export — it now keeps only words fully inside the new range
  (regression test added). DEDUP: work-dir error types dropped
  for the single `DriverError`; concat's local `Word` dropped
  for the shared `Word`; autosubs' seconds-based `Word`/`Segment`
  and both tools' millisecond timeline types stay module-local
  (genuinely different shapes, opentake precedent). No 33 tools
  merged; these are Rust-form shapes, not ports.
- Agent AA — MERGE ROUND 8 done
  (`work/merge-rust-form-8/MERGE-REPORT-15.md`, 2026-12-02):
  five Rust-form workflow shapes merged into the main crate
  (`src/rust_form/lottie_author/`, `stickman/`, `musetalk/`,
  `eyes/`, `whisperx/`, wired into `VideoEngine` + CLI + MCP).
  (1) `lottie-author` (diffusionstudio/lottie, MIT, shape only):
  brief -> author Lottie JSON -> scan for expressions / remote
  assets -> frame check on caller-measured frames -> review bar
  8/10 -> deliver -> export zip plan + Lane A render plan
  (LIGHT player build only; full build refused). (2) `stickman`
  (stickman-video-director, MIT, shape only): 18 styles as data
  (B10 unreleased, refused) -> script with the 3-second hook
  first -> storyboard tiles the timeline exactly -> Code Engine
  20 s sample gate -> render plan (Lane A) -> review bar 8/10
  every axis, max 3 rounds -> verify from caller measurements
  -> deliver; Model Engine delivers per-scene prompts instead.
  Voiceover / image / video-model generation and the SFX
  library stay Unsupported. (3) `musetalk` (MuseTalk, MIT code,
  shape only): Lane D (model-inference lane) — consent hard gate
  first (a real person without valid written consent is refused
  Cancelled) -> preprocess plan (30 fps -> 25 fps, 48 kHz ->
  16 kHz) -> render plan -> model pass refused Unsupported
  (recorded as a plan) -> sync check on caller-supplied
  measurements -> deliver. Inference, training, face detection
  and realtime stay Unsupported; unmeasured sync is NotMeasured.
  (4) `eyes-index` (claude-eyes v0.2.0, MIT, shape only): load a
  local file -> build the five tracks from caller-supplied
  measurements (scene scores, words said, words shown, sound +
  colour) -> optional search (words said AND shown) -> editing
  DNA (cuts/min, median shot, caps %, words/min, loudness) ->
  optional reference-vs-candidate comparison. Transcribe and OCR
  stay Unsupported; URL indexing stays Unsupported (yt-dlp
  invoke-only). (5) `whisperx` (WhisperX, BSD-2-Clause, shape
  only): caller-supplied VAD intervals + segments -> forced
  alignment (or `--no_align`, segment-level rough timing) ->
  optional diarization (gated on token + agreement) -> deliver
  -> export SRT/VTT/JSON. transcribe stays Unsupported (no
  engine, no weights); fa word timings are refused NotMeasured
  until the listed HF candidate
  (jonatasgrosman/wav2vec2-large-xlsr-53-persian, LISTED only,
  never downloaded/tested) is tested on real Persian speech.
  MCP now exposes 58 tools (namespaced `ali-studio/<name>`).
  Measured: `cargo test --offline` 885 lib passed / 0 failed
  (746 after Agent Z + 139 new) + 21 rust-form + 6 engine + 7
  tools integration passed (919 total); `cargo check --offline
  --all-targets` exit 0, 0 warnings; release build exit 0
  (2m42s, 9,572,080 bytes). Real CLI demos
  (`work/merge-rust-form-8/demo/`, synthetic specs): all five
  exit 0 — lottie-author Delivered (60 frames, 2.000 s, zip of
  2 files, Light player), stickman Delivered (code engine,
  1800 frames, 60.000 s, verify_passed true), musetalk
  Delivered (200 frames, sync_verified true, −14.0 LUFS,
  ffmpeg plan 2 commands), eyes-index Delivered (2 shots,
  240 frame samples, 2 search hits, DNA cuts/min 1.0),
  whisperx Delivered (timing "rough", SRT export "hello
  world"). Refusals verified exit 2: musetalk without consent
  (cancelled), lottie JSON with an `"x"` expression
  (unsupported), whisperx fa segment without words and
  no_align false (input); fa word-timing NotMeasured is
  covered by passing unit tests. Real MCP stdio session
  (`mcp_session.py`, 8 responses, exit 0, stderr empty): call
  before initialize -> -32002; initialize -> 2024-11-05;
  tools/list -> 58 tools, all 5 new present as
  `ali-studio/<name>`, all unique; eyes-index call -> ok
  delivered; musetalk without consent -> isError cancelled;
  unknown method -> -32601; malformed JSON -> -32700; ping ->
  {}. Real bugs found and fixed at merge: `MetricVerdict.name`
  was `&'static str`, which cannot be deserialized (now
  `String`); five wrapper imports were load-bearing for test
  modules and were moved into the test modules instead of
  deleted (Agent W precedent); `DriverError::Cancelled` is a
  unit variant, not a tuple. DEDUP: all five work-dir error
  types dropped for the single `DriverError`; shared `Word`,
  `TimeRangeMs`, `SceneSpec` (Lane A) kept single-copy; the
  work dirs' own `SceneSpec` (lottie), `Word`/`Segment`
  (whisperx) and `ExportPreset` stay module-local (genuinely
  different shapes). No 33 tools merged; these are Rust-form
  shapes, not ports.
- Agent AB — merge round 9 DONE (`work/merge-rust-form-9/MERGE-REPORT-16.md`,
  2026-12-02): six Rust-form workflow shapes merged, all as plans /
  state machines over the existing engine, NOT ports of the originals:
  (1) `hyperframes` (heygen-com/hyperframes, Apache-2.0, shape only):
  brief -> HTML composition with `data-*` timing -> seek adapters ->
  lint -> preview -> frame check -> review (7 axes, bar 8/10) -> Lane
  A render plan -> deliver; wall-clock adapters and CDN fetches are
  refused by lint as input errors; cloud/Lambda render, Studio Pro
  and `share` stay Unsupported. (2) `shotcut` (Shotcut, GPL-3.0,
  original re-expression only): playlist -> multitrack timeline (edit
  verbs, filter catalog, keyframes as a pure function of time) ->
  cross-dissolve only -> review (bar 8/10, max 3 rounds) -> export
  plan (exact ffmpeg command as data) -> CMX3600 EDL -> verify ->
  deliver; speed != 1.0, MLT render, GPU effects, wipes and multicam
  stay Unsupported. (3) `kdenlive` (Kdenlive, GPL-3.0, original
  re-expression only): bin -> proxy plan -> multitrack timeline ->
  3-point edit -> effects -> transitions -> SRT subtitles from a
  caller-supplied transcript -> review (bar 8/10, max 3 rounds) ->
  render plan -> verify -> deliver; speed != 1.0, MLT render, wipes,
  multicam and transcribe stay Unsupported (no weights). (4) `motion`
  (motiondivision/motion MIT core, shape only): paused timeline,
  springs time-integrated at 240 Hz, seek contract `controls.time =
  frame / fps` -> frame check (0 differing frames = deterministic)
  -> review (bar 8/10, max 3 rounds) -> render plan -> seek ->
  deliver; wall-clock sources are refused `Input` by SceneSpec
  validation; Motion+ stays Unsupported. (5) `lottie-render`
  (airbnb/lottie-web, MIT, player shape only — authoring is the
  separate `lottie-author` module): load a Lottie JSON -> seekable
  player (`goToAndStop`, light build only) -> frame check on
  caller-measured frames -> Lane A render plan -> review (bar 8/10,
  max 3 rounds) -> deliver; the full build is refused Unsupported
  (it contains one `eval(`, the light build zero); expressions and
  remote assets are refused; a failed frame check delivers nothing
  (`verified: false`, `delivered: false`). (6) `threejs`
  (CloudAI-X/threejs-skills, MIT, shape only): 13 skills as data ->
  seekable scene spec (three@0.186, vendored locally) -> source scan
  for wall-clock patterns -> frame check on caller-measured frames
  -> Lane A render plan -> review (bar 8/10, max 3 rounds) ->
  deliver; the real WebGL2 render stays in the work dir (no GPU /
  SwiftShader here) — the crate produces the plan only. MCP now
  exposes 64 tools (namespaced `ali-studio/<name>`). Measured:
  `cargo test --offline` 1097 lib passed / 0 failed (885 lib after Agent
  AA + 212 new) + 6 engine + 21 rust-form + 7 tools integration
  passed (1131 total); `cargo check --offline --all-targets` exit 0,
  0 warnings; release build exit 0 (3m09s, 10,711,240 bytes). Real
  CLI runs (synthetic specs, `/tmp/ab_cli/`): all six exit 0 —
  hyperframes Delivered (3 clips, 180 frames, 6.000 s, review
  passed), shotcut Delivered (2 clips, 30.000 s, keyframe value
  0.5 at 5 s, EDL with dissolve), kdenlive Delivered (20.000 s,
  verified, SRT "Hello"), motion Delivered (60 frames, 2.000 s,
  seek(30) = 1.000 s), lottie-render Delivered (60 frames, 2.000 s,
  light build, SVG), threejs Delivered (60 frames, 2.000 s, 1 draw
  call, 12 triangles). Real MCP stdio session (scripted, exit 0,
  stderr empty): tools/list -> 64 tools, all 6 new present as
  `ali-studio/<name>`, all unique; threejs call -> ok delivered;
  motion with a bad scene -> isError input; unknown tool ->
  isError unsupported. Real bugs found and fixed at merge: the
  work-dir error types took `&str` literals where `DriverError`
  takes `String` (44 sites); the wrapper's kdenlive frame helpers
  used the wrong formula (`(1000+fps-1)/fps` + round-to-nearest —
  the work dir is `1000/fps` + floor, 33 ms at 30 fps); motion's
  `frames_differing` is vs a reference run (0 = deterministic,
  review needs 0); hyperframes wall-clock adapters surface as lint
  `input`, not `unsupported`; shotcut's EDL title line is fixed
  text, not the project name. DEDUP: all six work-dir error types
  dropped for the single `DriverError`; the four local `ReviewGate`
  structs dropped for the shared gate (each module's rescue/cancel
  rule preserved on top, documented in code); shotcut's +
  kdenlive's `KeyframeTrack`, motion's `SceneSpec`, lottie-web's
  player types, threejs' `ThreeScene`/`FrameCheck` stay
  module-local (genuinely different shapes). No 33 tools merged;
  these are Rust-form shapes, not ports.
- Agent AC — merge round 10 DONE (`work/merge-rust-form-10/MERGE-REPORT-17.md`,
  2026-12-02): seven Rust-form workflow shapes merged, all as plans /
  state machines over the existing engine, NOT ports of the originals:
  (1) `olive` (Olive, GPL-3.0, original re-expression only): media ->
  timeline -> razor / ripple / slide / slip -> node graph (flat subset:
  Read/Transform/Colour/Blend/Text/Watermark) -> audio mix -> review
  (bar 8/10, max 3 rounds) -> export plan (ffmpeg command as data) ->
  verify -> deliver; audio and VST stay Unsupported. (2) `natron`
  (Natron, GPL-2.0, original re-expression only): node graph (Kahn topo
  order, exactly one Write node) -> keyframe curves (pure function of
  frame) -> review (bar 8/10, max 3 rounds) -> render plan (ffmpeg mux
  command as data, or headless `Natron -w` as data, never executed) ->
  deliver; OpenFx and keyer nodes stay Unsupported. (3) `blender-vse`
  (Blender VSE, GPL-3.0, original re-expression only): strips on
  channels -> soft / hard cut -> effect strips routed (Cross ->
  cross_dissolve; Transform -> overlay; Text -> overlay drawtext;
  Color -> render colour clip; speed != 1.0 refused) -> proxy plan ->
  review (bar 8/10, max 3 rounds) -> render plan -> verify -> deliver.
  (4) `obs` (OBS Studio, GPL-2.0, original re-expression only): scene
  collection -> sources (12 kinds) -> filter chain
  (expressible-in-ffmpeg filters only) -> session (Studio Mode,
  preview, transition, hotkeys, replay buffer) -> recording plan
  (exact ffmpeg argv as data) -> verify -> stream plan recorded as
  refused; streaming / go_live and live capture stay Unsupported.
  (5) `openshot` (OpenShot, GPL-3.0, original re-expression only):
  media -> frame-accurate razor cuts -> curve-based keyframes (Bezier)
  -> effects -> titles + SRT subtitles -> review (bar 8/10, max 3
  rounds) -> export plan (ffmpeg command as data) -> audio mix plan ->
  deliver; speed != 1.0, chroma key, 3D animated titles and hardware
  encoding stay Unsupported; transcribe stays Unsupported (no weights).
  (6) `flowblade` (Flowblade, GPL-3.0, original re-expression only):
  insert editing (Insert / Overwrite / Append / Lift) -> Range Log ->
  compositors (19 blend modes) / wipes / filters (catalog as data) ->
  batch queue -> review (bar 8/10, max 3 rounds) -> render plan
  (ffmpeg argv as data, never executed) -> deliver; MLT render, GPU
  encoding, generators and G'Mic stay Unsupported. (7) `pitivi`
  (Pitivi, LGPL-2.1, original re-expression only): media -> layers ->
  linked clips -> magnetic snap -> frame-exact split -> transitions
  (CrossDissolve only renders) -> titles -> Ken Burns -> audio curves
  -> review (bar 8/10, max 3 rounds) -> render preset -> render plan
  (steps as data) -> verify -> deliver; object tracking, beat
  detection, auto-align, nested timelines and GES render stay
  Unsupported. MCP now exposes 71 tools (namespaced
  `ali-studio/<name>`). Measured: `cargo test --offline` 1346 lib
  passed / 0 failed + 6 engine + 21 rust-form + 7 tools integration
  passed (1380 total; round 9 was 1131); `cargo check --offline
  --all-targets` exit 0, 0 warnings; release build exit 0 (3m52s,
  12,315,152 bytes). Real CLI runs (synthetic specs,
  `work/merge-rust-form-10/demo/`): all seven exit 0 — olive
  Delivered (3 clips, 8.000 s, razor new clip 2, verified), natron
  Delivered (48 frames, 2.000 s, gain 1.129 at frame 24), blender-vse
  Delivered (3 strips, 3.600 s, cross_dissolve route), obs Live
  (program Main, recording verified, go_live refused, 1 unexpressible
  VST filter), openshot Delivered (3 clips, 8.000 s, keyframe 0.5 at
  500 ms, SRT "Hello"/"World"), flowblade Delivered (7.000 s, render
  refused recorded — MLT compositor — then planned), pitivi Delivered
  (3 steps, 6.000 s, split c1-a/c1-b, 5 refusals all unsupported).
  Eight refusal specs all exit 2 with the kind named (olive VST,
  natron keyer, blender-vse scene strip, obs webcam live capture,
  openshot speed 0.5, openshot chroma key, pitivi off-frame split at
  2010 ms, pitivi SMPTE wipe). Real MCP stdio session (scripted,
  exit 0, stderr empty, `work/merge-rust-form-10/session.jsonl`):
  pre-init call -> -32002, initialize -> 2024-11-05, tools/list -> 71
  tools, all 7 new present, all unique; olive call -> ok delivered;
  pitivi call -> ok delivered; unknown method -> -32601; malformed
  JSON -> -32700; ping -> {}. Real bugs found and fixed at merge: the
  transform left trailing-comma 1-tuples (`("...",).into()` — 27
  sites across 6 modules); the hand-edits script had deleted
  openshot's `TitleKind` / `Title` / `SubtitleLine` / `EdlEvent`
  definitions along with the dropped `Preset` enum (restored, and the
  two `Preset` type annotations now use the shared
  `tools::export::Preset`); openshot's `ExportPlan` lost `Eq` (the
  shared `Preset` holds an f64); the MCP tool list grew past the
  default `json!` macro recursion limit — fixed with
  `#![recursion_limit = "256"]` on the crate root; the olive wrapper
  test expected razor new clip 3, the timeline assigns the next free
  id 2. DEDUP: all seven work-dir error types dropped for the single
  `DriverError`; five local `ReviewGate` structs dropped for the
  shared gate (olive/natron/blender-vse/pitivi 3rd failed round is
  `Cancelled`, score 0 recorded as axis 1; openshot 4th round is
  `Cancelled` as its work dir's gate did; flowblade's inline
  single-score counter kept); olive's local `TimeRangeMs` and
  openshot's local `Preset` dropped for the shared types; natron's
  `Frame`/`Fps` and blender-vse's `Frame`/frame helpers moved into
  the wrapper `mod.rs` files; the shared `ReviewGate` gained a
  `Default` impl (bar 8, max 3) for olive's derived `Default`. No 33
  tools merged; these are Rust-form shapes, not ports.
- Agent AD — merge round 11 DONE (`work/merge-rust-form-11/MERGE-REPORT-18.md`,
  2026-12-02): six Rust-form workflow shapes merged, all as plans /
  state machines over the existing engine, NOT ports of the originals:
  (1) `manim` (Manim Community Edition, MIT): Scene -> construct
  (play / wait) -> review (bar 8/10, max 3 rounds) -> Lane A render
  plan (exact ffmpeg command as data) -> deliver, verified only from a
  caller-supplied measurement; Tex / MathTex and 3-D / OpenGL stay
  Unsupported (no TeX, no GPU here). (2) `animejs` (Anime.js v5, MIT,
  namespaced under `animejs` so it cannot clash with the GSAP module):
  tweens (31 easings, stagger, loops) on a timeline, every value a pure
  function of frame -> frame check -> Lane A render plan -> deliver;
  wall-clock playback, draggable, scroll observers and live randomness
  stay Unsupported. (3) `rive` (rive-app/rive-runtime, MIT — the
  editor/CLI are closed-source and were never used): artboard + state
  machine frozen into an ahead-of-time input schedule, a pure function
  of frame -> frame check -> Lane A render plan -> review -> deliver;
  live inputs, `.riv` decoding and GPU vector rendering stay
  Unsupported. (4) `kokoro-tts` (hexgrad/kokoro, Apache-2.0 code +
  weights): text -> chunks -> synthesis plan -> audio plan (24 kHz
  mono, mix under video at -14 LUFS); `synthesize()` stays Unsupported
  (no ~325 MB kokoro-v1_0.pth weights downloaded, no model runs) and
  the result is honestly `Planned`, not `Delivered`; Persian (fa) is
  refused `Input` (Kokoro has no fa language). (5) `openvideogen`
  (ParisNeo/OpenVideoGen, Apache-2.0 code — video GENERATION, out of
  scope): ONLY the job-queue shape merged (submit -> status -> download
  with retention 86,400 s / unload timeout 3,600 s), as a CLI plan;
  `generate()` stays Unsupported, weights licences are Unverified by
  construction (an unverified job fails honestly with state `failed`,
  not a crash), and there is deliberately NO MCP tool for it.
  (6) `diffusion-editor` (diffusionstudio/editor, MPL-2.0 — the actual
  repo is diffusionstudio/editor, NOT diffusion-studio which 404s):
  JSX stage/scene/element model -> canvas write-back edits ->
  structural check -> review (bar 8/10, max 3 rounds) -> export plan
  (container-codec swap rules) -> deliver; the running app,
  transcribe, generate / job, listen, segment and fonts stay
  Unsupported. MCP now exposes 76 tools (namespaced
  `ali-studio/<name>`). Measured: `cargo test --offline` 1540 lib
  passed / 0 failed + 6 engine + 21 rust-form + 7 tools integration
  passed (1574 total; round 10 was 1380); `cargo check --offline
  --all-targets` exit 0, 0 warnings; release build exit 0 (3m20s,
  13,206,952 bytes). Real CLI runs (synthetic specs,
  `work/merge-rust-form-11/demo/`): all six exit 0 — manim Delivered
  (SquareToCircle, 3000 ms, 180 frames, 1920x1080@60), animejs
  Delivered (readme-example, 2630 ms, 79 frames, probe x 206.68),
  rive Delivered (Badge, 61 frames, 2000 ms, states Idle+Bump),
  kokoro-tts Planned (2 chunks, 24 kHz, synthesis_refused names
  kokoro-v1_0.pth), openvideogen unverified -> state `failed` exit 0
  (not a crash), diffusion-editor Delivered (intro, Mp4/Avc, route
  to:Inspect). Four refusal specs all exit 2 with the kind named
  (manim mathtex, kokoro fa, openvideogen unknown model, animejs
  unknown ease). Real MCP stdio session (scripted, exit 0,
  `work/merge-rust-form-11/mcp-session/session.jsonl`): pre-init call
  -> -32002, malformed JSON -> -32700, unknown method -> -32601,
  tools/list -> 76 tools, all 5 new present, all unique, openvideogen
  absent; manim call -> ok delivered; kokoro-tts fa call -> isError
  kind input; openvideogen call -> isError kind unsupported; ping ->
  {}. Real bugs found and fixed at merge: the transform left
  `Error::new("not_measured", ...)` (multi-line form, missed by the
  single-line rewrite), three `DriverError::X("...")` sites with &str
  literals (needs `.into()`), a duplicate `ReviewGate` import in
  manim scene.rs, a missing `outcome_to_result` import in diffusion
  export.rs, and the MCP test `tool_list_has_all_seventy_one` (now
  `tool_list_has_all_seventy_six`). DEDUP: all six work-dir error
  types dropped for the single `DriverError` (openvideogen's
  `ErrorKind` carried a `NotFound` kind the crate has no variant for
  — an unknown model is an `Input` error here); manim's and rive's
  local `ReviewGate` structs dropped for the shared gate (score 0
  recorded as axis 1; 3rd failed round is `Cancelled`; rive 4th round
  is `Cancelled`, the shared gate's `Unsupported` mapped back);
  rive's local `TimeRangeMs` dropped for the shared type;
  diffusion-editor's `Outcome` KEPT as the module's operation outcome
  but converted to `DriverError` at the wrapper boundary wherever it
  was used as an error type. Kept module-local (genuinely different):
  manim's `Fps` (1..=240) / `Ms`, rive's `Fps` (1..=120), animejs'
  `SceneSpec`, kokoro's `Voice` / `LangCode`, openvideogen's `Job` /
  `ModelEntry` / `WeightsLicence`, diffusion-editor's `DsProject` /
  `Scene` / `ExportPlan`. No 33 tools merged; these are Rust-form
  shapes, not ports.
- Agent AE — merge round 12 DONE (`work/merge-rust-form-12/MERGE-REPORT-19.md`,
  2026-12-02): one Rust-form workflow shape merged, as a plan / state
  machine over the existing engine, NOT a port of the original:
  `opencut` (OpenCut-app/OpenCut, MIT): project -> media import ->
  multitrack timeline edit (split/trim/ripple, text overlays,
  cross-dissolve transitions) -> review (bar 8/10, max 3 rounds) ->
  export plan (reels/shorts/tiktok) -> deliver, verified only from a
  caller-supplied measured duration; plugins are declarations (id +
  capabilities) routed to Ali Studio ops or refused, never executed.
  Transcribe and AI generation (paid fal.ai) stay Unsupported; other
  transition kinds and clip speed != 1.0 stay Unsupported. MCP now
  exposes 77 tools (namespaced `ali-studio/<name>`). Measured:
  `cargo test --offline` 1569 lib passed / 0 failed + 6 engine + 21
  rust-form + 7 tools integration passed (1603 total; round 11 was
  1574); `cargo check --offline --all-targets` exit 0, 0 warnings;
  release build exit 0 (3m29s, 13,385,456 bytes). Real CLI run
  (synthetic spec, `work/merge-rust-form-12/demo/opencut-demo.json`):
  exit 0 — Delivered, 3500 ms timeline (3000 ms rendered after the
  500 ms cross-dissolve), 3 clips, 1 text, 1 transition, plugins
  routed 2 / refused 2. Two refusal specs exit 2 with the kind named
  (wipe transition -> unsupported, review 5/10 -> input). Real MCP
  stdio session (scripted, exit 0, stderr empty,
  `work/merge-rust-form-12/session.jsonl`): pre-init call -> -32002,
  initialize -> 2024-11-05, tools/list -> 77 tools, opencut present,
  all unique, opencut call -> ok delivered, unknown tool -> isError
  kind unsupported, ping -> {}. Real bugs found and fixed at merge:
  `TOOL_NAMES` array length 76 -> 77, the MCP test
  `tool_list_has_all_seventy_six` (now
  `tool_list_has_all_seventy_seven`), and `ExportPlan` deriving `Eq`
  on a struct holding `tools::export::Preset` (which has an f64
  field, so no `Eq` — `PartialEq` only). DEDUP: the work dir's
  `OcError` / `OcErrorKind` and its local `Result` alias dropped for
  the single `DriverError`; its local `ExportPreset` dropped for the
  crate's single `tools::export::Preset` (kind change documented in
  `opencut/export.rs`: an unknown preset is `Unsupported` from
  `lookup_preset`, not `Input` as the work dir had it); its inline
  review gate dropped for the shared `rust_form::ReviewGate` (score 0
  recorded as axis 1; 3rd failed round is `Cancelled`; 4th review
  call is `Cancelled`). Kept module-local (genuinely different):
  opencut's millisecond command-model `Timeline` / `Track` / `Clip` /
  `TextOverlay` / `TransitionKind`, its `Plugin` / `PluginRegistry` /
  `Capability` / `Route`, and its `ExportPlan`. No 33 tools merged;
  this is a Rust-form shape, not a port.

- Merge round 13 DONE 2026-12-13 (`work/merge-rust-form-13/MERGE-REPORT-20.md`):
  16 Rust-form workflow shapes merged (82 total) + the smart pipeline
  orchestrator, each CLI + MCP, NOT ports: vsdc, davinci-resolve (beside
  resolve-adapter), avid, grease-pencil, krita-animation, opentoonz,
  synfig, pencil2d, tupitube, wick, enve, glaxnimate, tahoma2d
  (delta only over the shared opentoonz xsheet core — no duplication),
  aseprite, piskel, libresprite, pipeline (deterministic route() ->
  stage DAG -> checkpoints/events -> review gate -> receipt; PlanRunner
  only, no fake AI scoring). MCP now exposes 94 tools. Measured:
  `cargo test --offline` 2047 lib + 6 engine + 21 rust-form + 7 tools
  = 2081 passed / 0 failed, 0 warnings; release build exit 0 (5m17s,
  16,991,856 bytes). All 17 CLI demos exit 0, all 17 refusal specs
  exit 2 with kind named. Scripted MCP session: pre-init -32002,
  tools/list 94 unique, pipeline + tahoma2d calls ok, vsdc refusal
  isError unsupported, unknown tool isError unsupported, ping {},
  malformed -32700. Honest limits unchanged: shapes are plans/state
  machines over caller-supplied JSON (only declarative-edit,
  vawe-render, frame-motion render real media); transcribe/generation
  refused without weights/owner decision; MCP stdio-only, single
  client, no auth; licence undecided. NOT all tools merged/complete.

> **Superseded-history banner (2026-12-17):** the three sections
> below ("In progress", "Not done", "Next step") date from
> 2026-12-13 and earlier. Statements there about 94 MCP tools,
> stdio-only MCP, no GUI, refused multi-track/speed/transitions,
> and export presets beyond reels/shorts/tiktok are **no longer
> true** — see the round sections above and docs/INDEX-EN.md.
> Still true: no model weights downloaded (owner decision),
> licence undecided, not run-tested on real Windows.

## In progress — do not report as done
- Craft Anything pilot: COMPLETE (see `~/workspace/craft-anything-pilot/PILOT-REPORT.md`) —
  Rust 1.97.1, Craft Anything 0.7.0 built release exit 0, CLI runs,
  doctor healthy:true, 332 commands; REA 7.0.0 CLI runs but doctor
  exit 1 (no Ghidra/IDA engine). One-target clean-room test NOT
  runnable here as-is: blocker is a signed-in Claude Code builder,
  not Ghidra.

## Not done — do not claim otherwise
- No original tool's code has been converted to Rust, and no 33 tools
  merged into one binary. What IS merged (Agents R + S + T + U + V/W
  + X + Z + AA + AB + AC + AD + AE) are original Rust-form re-expressions of 82 workflow shapes + the smart pipeline
  (shorts, transcript-edit, talking-head, take-one, herk-edit,
  motion-skills, promo-film, resolve-adapter, uncut-edit,
  declarative-edit, motion-plan, yap-studio, transcribe-cpp,
  vawe-render, frame-motion, remotion-render, thumbnail,
  explainer-canvas, vedit-edit, ripclips, explainroo, makemyclip,
  rank-clips, html-anim, transcribe-fast, montage, openmotion,
  chatcut, motlab, hypit-clone, baocut, kinetograph, storyline,
  pireel, gsap-timeline, opentake, lossless-cut, oxframe,
  concat-project, picasso-suite, autosubs, lottie-author, stickman,
  musetalk, eyes-index, whisperx, hyperframes, shotcut, kdenlive,
  motion, lottie-render, threejs, olive, natron, blender-vse, obs,
  openshot, flowblade, pitivi, manim, animejs, rive, kokoro-tts,
  openvideogen, diffusion-editor) — plans
  and state machines over the existing engine, not ports of the
  originals. Only `declarative-edit`, `vawe-render` and
  `frame-motion` (with `render_out`) render real media among them.
- The main crate now has a WORKING engine (probe/cut/verify/render,
  multi-clip, crossfade transitions, one audio-track mix, scene-detect,
  silence-trim, caption, overlay, loudness, export, OTIO import AND
  export) — it is no longer a stub, but it is still v0.1,
  not the finished unified tool
- Still refused by render (no renderer/mixing/retiming yet):
  multiple video tracks, multiple audio tracks, transition kinds
  other than cross_dissolve, clip speed != 1.0
- OTIO export is implemented (Agent Y, minimal subset, round-trips);
  `.otioz`/`.otiod` are still not implemented
- Caption / overlay / loudness / export ARE merged (Agent M, above);
  overlay image/video PiP + chromakey NOT implemented (refused as
  unsupported); export presets beyond reels/shorts/tiktok NOT
  implemented (refused as unsupported)
- Transcription drivers exist but are unproven: `transcribe-cpp`
  (whisper.cpp subprocess driver, Agent T) is merged, but no
  `whisper-cli` binary and no ggml model weights exist in this VM —
  both need owner approval to obtain. Its timing is DRAFT and
  Persian (fa) word timing is UNPROVEN until hand-checked on a real
  Persian clip. The plain `transcribe()` stays refused until then.
  `transcribe-fast` (faster-whisper sidecar driver, Agent U) is also
  merged; faster-whisper 1.2.1 IS installed in the work-dir venv and
  the sidecar runs (proven by the honest exit-2 failure on a
  non-model path), but no model weights exist — the model is a local
  path only and is never downloaded. Its timing is "rough" on every
  segment (decoder word timestamps, NOT WhisperX alignment).
  VAD keep-list enforcement on REAL speech not yet run end-to-end
  (only the synthetic `--keep 4s,6s` proof from Agent J)
- MCP server exists and exposes all 94 tools (Agents N + V + W + X + Y + Z + AA + AB + AC + AD + AE + round 13, above) — still
  stdio-only, single client, no auth; no GStreamer/GES backend, no GUI
- No licence decision made by the owner

## Next step
1. Test the MCP server against a real MCP client (e.g. Claude Code /
   MCP Inspector) instead of only the scripted stdio session
2. Owner approves model-weight downloads if transcription is wanted
   in v0.1 (caption transcribe stays refused until then)
4. Motion/code-render Skill layer (HyperFrames install is BLOCKED —
   repo file failed a safety check; owner decision pending)
