# Changelog

All notable changes to Ali Studio are recorded here. Entries state what
was actually built and verified; plan-only and unproven items are named
as such, never dressed up as done.

## [Unreleased] — multi-round-21: virtual-bg + product-spin + event-promo (2026-12-17)

- Virtual background: plate|blur|relight|full over caller
  plate + green/blue screen (chroma key only, no
  segmentation model); blurred plate/source, relight
  presets labelled approximation. GUI Virtual background
  tab (پس‌زمینه مجازی). CLI/MCP `virtual-bg`.
- Product spin: spin|unboxing|specs|full over caller
  turntable frames/chapters/specs/price; single photo is
  labelled pseudo-spin. GUI Product spin tab (چرخش محصول).
  CLI/MCP `product-spin`.
- Event promo: countdown|tickets|schedule|full over caller
  event/ticket/schedule data; nothing fetched or sold.
  GUI Event promo tab (تبلیغ رویداد). CLI/MCP `event-promo`
  (179 tools, 86 tabs, 232 CLI).
- 2471 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-20: code-tutorial + finance + health (2026-12-17)

- Code tutorial: typing|highlight|terminal|full over caller
  code/terminal lines (nothing executed); typing reveal,
  simple deterministic syntax tokenizer, highlighted lines,
  terminal replay. GUI Code tutorial tab (آموزش کد).
  CLI/MCP `code-tutorial`.
- Finance: chart|ticker|portfolio|full over caller assets
  only; animated chart, ticker tape, portfolio allocation.
  Not financial advice. GUI Finance tab (مالی). CLI/MCP
  `finance`.
- Health: charts|meditation|breathing|full over caller
  metrics; goal bars, meditation ring timer, breathing
  phases. Not medical advice. GUI Health tab (سلامت و
  مدیتیشن). CLI/MCP `health` (176 tools, 83 tabs, 229 CLI).
- 2467 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-19: karaoke-party + weather-cards + family-archive (2026-12-17)

- Karaoke party: dual|score|countdown|full over caller dual
  lyrics/translations/singers; karaoke wipe fill (RTL-aware),
  caller-score ranking + winner, countdown ring. GUI Karaoke
  party tab (کارائوکه مهمانی). CLI/MCP `karaoke-party`.
- Weather cards: today|forecast|news|full over caller
  forecast/news values only (nothing fetched); drawn icons,
  range bars, news cards. GUI Weather cards tab (کارت‌های
  هواشناسی). CLI/MCP `weather-cards`.
- Family archive: chapters|restore|slideshow|full; classical
  median+percentile photo restore (measured, no AI), caller
  year chapters, Ken Burns slideshow. GUI Family archive tab
  (آلبوم خانواده). CLI/MCP `family-archive` (173 tools,
  80 tabs, 226 CLI).
- 2463 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-18: shop-live + sermon + security-cam (2026-12-17)

- Shop live: product|countdown|ticker|recipe|full over
  caller products/prices/stock/code; LIVE badge, countdown,
  discount badge, stock bar, ticker, recipe steps. GUI Shop
  live tab (فروش زنده). CLI/MCP `shop-live`.
- Sermon: quote|chapters|audio-clean|full over caller
  quotes/chapters; chapters embedded + YouTube text, audio
  clean with measured LUFS. GUI Sermon tab (خطبه و
  سخنرانی). CLI/MCP `sermon`.
- Security cam: events|timelapse|privacy|full; deterministic
  frame-diff motion events (blurred gray, global-change
  excluded), timelapse, privacy pixelate. No person/object
  detection. GUI Security cam tab (دوربین امنیتی). CLI/MCP
  `security-cam` (170 tools, 77 tabs, 223 CLI).
- 2459 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-17: documentary + music practice + language (2026-12-17)

- Documentary: narration|archive|map|timeline|credits|full
  over caller archival scenes (sepia treatment), caller
  narration with music sidechain-ducked under it, drawn map
  from caller coordinates (no tiles), caller history timeline,
  scrolling credits. GUI Documentary tab (مستند). CLI/MCP
  `documentary`.
- Music practice: loop|metronome|chords|tuner|full; slow
  pitch-preserved loops of caller sections, synthesised
  metronome, caller chord cards with drawn piano keyboard,
  tuner pitch by classical autocorrelation (refuses
  silent/unvoiced). GUI Music practice tab (تمرین موسیقی).
  CLI/MCP `music-practice`.
- Language: shadowing|dual-subtitles|vocab|pronunciation|full
  over caller sentences/translations/recordings; silent
  shadowing gaps, dual subtitle lines, vocab cards,
  pronunciation waveform/pitch comparison. Never transcribed
  or translated by a model. GUI Language tab (آموزش زبان).
  CLI/MCP `language` (167 tools, 74 tabs, 220 CLI).
- 2455 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-16: presentation + kids story + ad/product (2026-12-17)

- Presentation: slides|speaker|pointer|chapters|full over
  caller slide images/PDF pages (optional pdftoppm, named
  refusal when absent), speaker picture-in-picture, caller
  pointer annotations, chapter marks + YouTube chapters
  text. GUI Presentation tab (ارائه). CLI/MCP
  `presentation`.
- Kids story: pages|narration|highlight|sfx|full over
  caller pages and narration, word-by-word highlight
  (caller timings, or evenly estimated and labelled),
  synthesised page SFX, music ducked under narration. GUI
  Kids story tab (قصه کودک). CLI/MCP `kids-story`.
- Ad/product: variants|price-cta|logo|crops|full; 15/30 s
  variants re-rendered per platform aspect, caller
  price/CTA end card and logo; prices and claims are never
  invented. GUI Ad / product tab (تبلیغ محصول). CLI/MCP
  `ad-product` (164 tools, 71 tabs, 217 CLI).
- 2451 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-15: live stream + repair + library (2026-12-17)

- Live stream studio: scenes|overlays|countdown|rtmp-plan|
  record|full over caller scenes (camera/screen/media/title/
  countdown/brb) and overlays, local record MP4 with LIVE
  bug/lower-third/ticker, RTMP command plan with
  `<STREAM_KEY>` placeholder. Nothing is streamed; stream
  keys are never accepted, stored, or printed, and URLs with
  an embedded key are refused. GUI Live stream tab
  (پخش زنده). CLI/MCP `live-stream`.
- Video repair: probe|remux|sync|deinterlace|fps|full;
  MP4 box scan + tolerant ffprobe diagnosis, stream-copy
  remux with re-encode fallback, audio offset (adelay/setpts)
  and drift (asetpts rescale + aresample async) fix,
  yadif/bwdif/w3fdif deinterlace, fps/minterpolate/blend
  convert. An MP4 whose moov index is gone is honestly
  refused — ffmpeg alone cannot repair it. GUI Video repair
  tab (تعمیر ویدیو). CLI/MCP `repair`.
- Media library: scan|rename-plan|rename|organize|
  duplicates|catalog|full; date/camera from EXIF (native
  JPEG parser) > ffprobe creation_time > file mtime,
  pattern batch rename and YYYY/YYYY-MM/camera organize
  (confirm-gated, never overwrites), exact-duplicate groups
  by size+SHA-256, HTML catalog with thumbnails. GUI Media
  library tab (کتابخانهٔ رسانه). CLI/MCP `library`
  (161 tools, 68 tabs, 214 CLI).
- 2445 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-14: animation studio + comic/manga + audiobook (2026-12-17)

- Animation studio pro: rig|lip-sync|walk|full over caller
  2D bones/pose keys (forward kinematics), labelled
  template rig fallback, lip-sync mouth shapes from caller
  cue timings, walk cycle. GUI Animation studio tab
  (استودیوی انیمیشن). CLI/MCP `anim-studio`.
- Comic/manga video: panels|bubbles|page-turn|full over
  caller pages/panels/bubbles; comic/manga reading-order
  panel reveal, speech/thought/shout/caption bubbles,
  page turn. GUI Comic & manga tab (کمیک و مانگا).
  CLI/MCP `comic`.
- Audiobook: build|waveform|info|full; caller chapters,
  cover and metadata into m4b/m4a/mp3 with speed and
  measured loudness, read-back verification, waveform
  audiogram. GUI Audiobook tab (کتاب صوتی).
  CLI/MCP `audiobook` (158 tools, 65 tabs, 211 CLI).
- 2435 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-13: music video + interview + travel vlog (2026-12-17)

- Music video: beat-cuts|lyric|visualizer|colour-pulse|full
  over caller clips + caller song; deterministic onset-flux
  beats (caller BPM grid fallback), caller lyric lines/SRT/LRC
  with word highlight, native FFT spectrum, colour pulse.
  GUI Music video tab (موزیک‌ویدیو). CLI/MCP `music-video`.
- Interview: auto-switch|lower-thirds|quote-cards|full;
  two caller cameras switched by measured audio level
  (RMS + hold/hysteresis, PiP), lower thirds, quote cards
  from caller transcript; nobody identified/transcribed.
  GUI Interview tab (مصاحبه). CLI/MCP `interview`.
- Travel vlog: map|chapters|speed-ramp|photos|budget|full;
  drawn caller-route map (no tiles), day chapter cards +
  YouTube chapter text, integrated speed-ramp keys, photo
  inserts, caller budget cards/totals. GUI Travel vlog tab
  (ولاگ سفر). CLI/MCP `travel-vlog`
  (155 tools, 62 tabs, 208 CLI).
- 2426 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-12: stop-motion + timelapse + doc scan (2026-12-17)

- Stop-motion studio: caller capture sequence (frames[] or
  directory, natural sort), onion-skin ghosts (tinted),
  frame holds (on twos / per-capture), smoothstep camera
  pan/zoom keys. GUI Stop motion tab (استاپ‌موشن).
  CLI/MCP `stopmotion`.
- Timelapse: measured-luma deflicker (moving-average gains,
  std reported before/after), day-night exposure/warmth
  ramp, astro average stacking + star-trails lighten blend
  from caller frames (caller shifts or centroid align).
  GUI Timelapse tab (تایم‌لپس). CLI/MCP `timelapse`.
- Document scan video: perspective correction from caller
  corners (native homography warp), page-flip transitions,
  caller OCR-text overlay — no OCR model run. GUI Doc scan
  tab (اسکن سند). CLI/MCP `docscan`
  (152 tools, 59 tabs, 205 CLI).
- 2417 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-11: privacy + visualizer + intro/outro (2026-12-17)

- Privacy: blur/pixelate/blackout/spotlight/punch-in over
  caller tracked boxes and markers; nothing detected.
  GUI Privacy tab (حریم خصوصی). CLI/MCP `privacy`.
- Visualizer: bars/circle/waveform/reactive particles from
  caller audio (native FFT), caller lyric sync. GUI
  Visualizer tab (طیف‌سنج صدا). CLI/MCP `visualizer`.
- Intro/outro: logo reveal styles, drawn subscribe + bell
  animation, end-screen cards. GUI Intro/outro tab
  (اینترو و اوترو). CLI/MCP `intro-outro`
  (149 tools, 56 tabs, 202 CLI).
- 2411 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-10: subtitle editor + colour match + export farm (2026-12-17)

- Subtitle editor: cue list edit/split/merge/shift/retime,
  waveform-onset snap, basic fa/en spellcheck, caller-
  dictionary translate (untranslated reported). GUI
  Subtitles tab (ویرایش زیرنویس). CLI/MCP `subtitle-edit`.
- Colour match + white balance: multi-frame measured
  gray-world WB (highlight cap, soft shoulder), match to
  reference with corrective pass, skin-hue protect
  (labelled approximation, no detection), kelvin.
  GUI Color match tab (تطابق رنگ). CLI/MCP `color-match`.
- Export farm: per-platform (youtube/shorts/reels/tiktok/
  x/square/podcast) upload-ready packages — media +
  thumbnail + captions + description + QC auto-check +
  manifest. GUI Export farm tab (مزرعه خروجی).
  CLI/MCP `export-farm` (146 tools, 53 tabs, 199 CLI).
- 2398 core tests, UI 8, 0 warnings.

## [Unreleased] — consolidation: nav + Home + palette + docs index (2026-12-17)

- GUI reorganised: Home dashboard (recent projects, templates,
  quick pipeline, doctor status) + 49 inspector tabs grouped in
  Edit/Color/Audio/Shapes/Social/Tools/Settings categories
  (50 tabs total), fa/en tool search with Persian folding,
  favourites/recent tools persisted in settings, Ctrl+K
  command palette.
- Docs: complete index `docs/INDEX-EN.md` + `docs/INDEX-FA.md`
  (counts single source of truth: 50 tabs, 143 MCP tools,
  82 shapes 73 real / 9 plan-only, 196 CLI commands); stale
  counts fixed in guides; README rewritten as landing page.
- Full MCP regression demo: representative call per tool
  category (13 calls, 1 named refusal), tools/list name-set
  asserted. 2391 core tests, UI 8, 0 warnings.

## [Unreleased] — multi-round-9: gaming + cooking + fitness (2026-12-17)

- Gaming montage: caller kill/highlight markers (never
  detected) cut into segments with intro/outro cards,
  facecam PiP layouts, kill counter, and beat sync — cuts
  snapped to beats detected in caller music (deterministic
  onset-flux, labelled). GUI Gaming tab (بازی). CLI `gaming`.
- Cooking pack: caller recipe step cards over a clip or
  board, ingredient list card, per-step timer overlay,
  top-down crop guide (thirds/safe margins/centre).
  GUI Cooking tab (آشپزی). CLI `cooking`.
- Fitness pack: caller exercises, interval work/rest timer
  with progress counter, synthesized cue beeps (beeps, not
  voice) sidechain-ducking caller music.
  GUI Fitness tab (ورزش). CLI `fitness`.
- MCP `ali-studio/gaming`, `ali-studio/cooking`,
  `ali-studio/fitness` (143 tools).

## [Unreleased] — multi-round-8: event + news + education (2026-12-17)

- Event/wedding pack: elegant intro titles, Ken Burns photo
  film with captions, speech-over-music sidechain ducking,
  deterministic highlight reel, credits roll; `full` composes
  intro + photo film + credits with ducked audio padded/
  trimmed to film length. GUI Event tab. CLI `event`.
- News broadcast pack: lower thirds, scrolling ticker,
  split-screen interview, weather/map caller-data cards
  (drawn map panel, caller pins — nothing fetched), breaking
  banner. GUI News tab. CLI `news`.
- Education pack: quiz with countdown ring + answer reveal,
  flashcards with flip animation, lesson chapter cards,
  printable worksheet HTML with separate answer-key page.
  GUI Education tab (درس). CLI `education`.
- MCP `ali-studio/event`, `ali-studio/news`,
  `ali-studio/education` (140 tools).

## [Unreleased] — multi-round-7: whiteboard + meme + tour (2026-12-17)

- Whiteboard: caller SVG strokes (arc-length reveal) / PNG
  line art (ink-pixel reading order, labelled not a tracing
  model) / text (per character), drawn hand+marker following
  the frontier, white/chalk/paper/dark boards, scene
  sequencing + keep-previous grid, captions. GUI Whiteboard
  tab. CLI `whiteboard`.
- Meme/short pack: top/bottom impact text, reaction PiP
  pop-in, duet side-by-side, stitch sequence with countdown
  bar + concatenated audio, caption styles
  classic/subtitle/bold/karaoke (caller words). GUI Meme
  tab. CLI `meme`.
- Tour: caller photo walkthrough (Ken Burns, crossfade,
  label cards, progress segments), intro/outro price +
  feature + contact cards, floorplan markers lighting in
  caller order with connecting path. GUI Tour tab.
  CLI `tour`.
- MCP `ali-studio/whiteboard`, `ali-studio/meme`,
  `ali-studio/tour` (137 tools).

## [Unreleased] — multi-round-6: map route + lyric video + sports (2026-12-16)

- Map route: caller GPX (trkpt/rtept/wpt) / GeoJSON
  (LineString/Multi/Feature, [lon,lat]) / inline coords on a
  native drawn-map style (dark/light/terrain/blueprint,
  graticule, compass, scale bar) — no tiles downloaded, not
  real cartography. Animated reveal by distance, travelling
  head, pins, haversine distance + elevation counters,
  follow camera. GUI Map tab. CLI `map-route`.
- Lyric video: caller lines / SRT / LRC with timings (word
  timings caller or proportional-labelled; lyrics never
  invented), kinetic/karaoke/minimal/bold typography,
  Persian shaping, native radix-2 FFT spectrum bars and
  beat pulse (deterministic onset-flux or caller BPM).
  GUI Lyrics tab. CLI `lyric-video`.
- Sports: caller annotations (arrow/circle/ellipse/
  spotlight/line/zone/label) with interpolated track points
  — never detected — freeze + draw-on segments (audio
  silence-padded), scorebug templates classic/minimal/
  broadcast with score events and running clock.
  GUI Sports tab. CLI `sports`.
- MCP `ali-studio/map-route`, `ali-studio/lyric-video`,
  `ali-studio/sports` (134 tools).

## [Unreleased] — multi-round-5: podcast + tutorial + dataviz (2026-12-16)

- Podcast: multitrack voice alignment by waveform
  cross-correlation (shared audio required, uncorrelated
  tracks refused `not_measured`), mixdown with per-track
  offset/gain/pan, loudnorm to -16 LUFS with a measured
  correction pass, chapters embedded via ffmetadata
  (ffprobe-verified, Persian titles) + YouTube chapter text,
  filler/silence clean and transcript editing from caller
  word timings / cut ranges (chapters remapped through cuts;
  no transcript = refused, timings never invented),
  audiogram video (cover/gradient + animated waveform +
  Persian-shaped title). GUI Podcast tab. CLI `podcast`.
- Tutorial: screencast annotation from caller events only —
  cursor highlight ring with click pulse, smooth
  zoom-to-region keyframes, keystroke label bar
  (Persian-shaped), tracked sensitive-region blur;
  annotations mapped through the zoom crop. Native Rust
  raster; cursor/keys never detected or invented.
  GUI Tutorial tab. CLI `tutorial`.
- Dataviz: animated bar/line/pie(donut)/counter charts
  rendered natively in Rust from caller CSV/JSON/inline
  data, Persian labels and digits, MP4/WebM or transparent
  MOV (qtrle/ProRes 4444 alpha re-probed after encode;
  transparent WebM refused because this ffmpeg drops
  VP9/AV1 alpha — measured, never faked).
  GUI Charts tab. CLI `dataviz`.
- MCP `ali-studio/podcast`, `ali-studio/tutorial`,
  `ali-studio/dataviz` (131 tools).

## [Unreleased] — multi-round-4: HDR + retime + scale (2026-12-16)

- HDR: colour-metadata probe (primaries/transfer/matrix/range,
  pix_fmt/bit depth, mastering-display + MaxCLL/MaxFALL SEI read
  from frame side data); PQ/HLG tonemap to SDR BT.709 via
  zscale linearisation + ffmpeg tonemap operators
  (hable/mobius/reinhard/gamma/linear/clip, peak from metadata
  or explicit, SDR input refused unless forced); SDR expansion
  to 10-bit BT.2020 PQ (mastering/CLL SEI written and re-probed)
  or HLG, labelled HDR-ish — no highlight detail invented;
  histogram/waveform/vectorscope + signalstats on native
  bit-depth planes (no 8-bit down-conversion). Dolby Vision /
  HDR10+ dynamic metadata not handled. GUI HDR tab. CLI `hdr`.
- Retime: motion-interpolated slow motion and frame-rate
  conversion via ffmpeg minterpolate (mci/blend/dup modes,
  mc/me/search/scene-detect controls) or the framerate linear
  interpolator; tmix frame blending (ghosting, labelled);
  timelapse (speed-up or every-Nth-frame) and hyperlapse
  (speed-up + vidstab/deshake stabilise + crop zoom); atempo
  audio stretch or labelled drop; duration/fps measured.
  Classic block motion estimation — no AI, no weights.
  GUI Retime tab. CLI `retime`.
- Scale: upscale/downscale/resize with lanczos/spline/bicubic/
  bilinear/area/gauss/sinc/neighbor resampling, optional
  denoise-before-scale (hqdn3d/nlmeans) and unsharp post
  sharpen; classical super-resolution chain labelled NOT AI;
  fit letterbox with pad colour, fill-crop centre-crop, and
  blurred aspect-fill bars (blurred darkened copy behind the
  fitted video). GUI Scale tab. CLI `scale`.
- MCP `ali-studio/hdr`, `ali-studio/retime`, `ali-studio/scale`
  (128 tools).

## [Unreleased] — multi-round-3: tracker + object removal + green screen (2026-12-16)

- Point tracker: native Rust template matching (normalised
  cross-correlation search, integral images, velocity
  prediction, parabolic subpixel refinement, occlusion
  confidence with re-acquire), up to 8 points; `attach`
  overlay image / Persian text / marker follows the track,
  `stabilise` smooths the trajectory with zoom-crop.
  Translation only — no scale/rotation invariance, labelled.
  GUI Tracker tab. CLI `tracker`.
- Object removal: caller rect/ellipse/image mask, optionally
  following a tracked point; classical inpaint labelled as
  such — temporal neighbour fill first (same pixel from the
  nearest unmasked frame), fast-marching diffusion fill for
  the rest, feathered composite; `delogo`/`removelogo` at
  full resolution for static logos; `wire` thin-mask mode.
  No model; texture smears where no temporal source exists.
  GUI Remove tab. CLI `object-remove`.
- Green-screen studio: chroma key in yuva444p (no
  chroma-subsampled fringe), matte choke (erosion) + feather
  (blur), despill after key, light wrap from the inner edge
  band, virtual background replace / blur from a caller
  plate, matte PNG/video, transparent qtrle `.mov`, key
  colour sampling / auto. GUI Green screen tab.
  CLI `green-screen`.
- MCP `ali-studio/tracker`, `ali-studio/object-remove`,
  `ali-studio/green-screen` (125 tools).

## [Unreleased] — multi-round-2: grade + restore + 360 (2026-12-16)

- Colour grading: lift/gamma/gain wheels per channel, master +
  RGB curves, saturation and an HSL secondary qualifier
  approximation composed in Rust into a generated 3D LUT
  (lut3d tetrahedral); `curves` action via ffmpeg curves
  (pchip); shot matching from measured frame mean/std with
  re-measured after-stats; `.cube` export; frame stats.
  GUI Grade tab. CLI `grade`.
- Audio restoration: declip, declick, mains-hum removal
  (50/60 Hz bandreject harmonics), wind reduction, FFT
  denoise, dialogue EQ presets (clarity/warm/podcast/
  broadcast) and composable chains; before/after measured
  in Rust (peak/RMS/clipped %/click estimate/hum/LUFS).
  GUI Restore tab. CLI `restore`.
- 360 video: equirect reframe with yaw/pitch/roll/h_fov
  keyframes (per-frame sendcmd deltas), little planet /
  tunnel (stereographic), VR180 both directions, horizon
  stabilisation from a caller roll track, spherical-metadata
  info. GUI 360 tab. CLI `video360`.
- MCP `ali-studio/grade`, `ali-studio/restore`,
  `ali-studio/video360` (122 tools).

## [Unreleased] — multi-round: draw + node graph + scripting (2026-12-16)

- Drawing/animation: frame-by-frame canvas (brush, eraser,
  shapes, onion skin, frame timeline with holds) in the GUI
  Draw tab; PNG-sequence export to MP4 and rendering through
  the 13 existing animation shapes. CLI `draw-anim`.
- Node graph editor: source/effect/shape/decorate/merge/output
  DAG on a centre canvas (drag, wire ports, pan/zoom), effect
  runs collapse into one render pass per segment, graph
  persisted in `.aliproject`. CLI `node-graph`.
- Scripting: sandboxed Rhai automation (pure Rust; batch
  rename, timeline ops, batch_add), transactional, dry-run by
  default. CLI `script`, reference in docs/SCRIPTING.md.
- MCP `ali-studio/draw-anim`, `ali-studio/node-graph`,
  `ali-studio/script` (119 tools).

## [Unreleased] — archive round (2026-12-16)

- Project archive bundle `.alipack`: deterministic uncompressed
  ustar written/read in native Rust (no zip/tar dependency) with
  a SHA-256 manifest (streaming hash implemented in-tree);
  project + used media/fonts/LUTs/captions, paths rewritten
  bundle-relative, identical content deduped. Missing assets
  refuse pack unless `allow_missing` (named in manifest).
  Verify/list/checksum re-hash the bundle (verdict pass|fail,
  mismatches named); unpack verifies first, extracts
  traversal-safe (absolute/`..`/duplicate/non-regular entries
  refused), relinks project paths and reports still-missing.
- Snapshots/version history (`snapshot`/`snapshots`, content
  hash in the filename), clip diff between two projects
  (added/removed/changed; identity = track+clip name+source
  basename, rename reads as remove+add), and media
  consolidation (only used media copied; trim to used span +
  handles with re-encode labelled; whole-file use copies
  losslessly; unused bin entries dropped and named).
- CLI `archive <pack|unpack|verify|list|snapshot|snapshots|diff|consolidate|checksum> ...`;
  GUI Archive tab (tab 21, fa/en); MCP `ali-studio/archive`
  (116 tools).

## [Unreleased] — qc round (2026-12-16)

- Delivery QC checker (measured, no AI, no weights):
  blackdetect/freezedetect/silencedetect ranges in one decode
  pass, loudnorm integrated LUFS + true peak + LRA, codec /
  aspect / fps / VFR, caller SRT caption overlaps + reading
  speed (fa/en rules of thumb) + approximate safe-zone
  position; verdict pass|warn|fail with per-check measured vs
  expected, JSON + HTML reports. Broadcast presets youtube
  -14 LUFS / tv -23 EBU R128 / podcast -16 / social -14 9:16.
  Optional auto-fix: trim head/tail black+silence + two-pass
  loudnorm, then re-check the written file.
- CLI `qc <check|fix> --source clip.mp4 [--out report.html|fixed.mp4] [--preset ...] [--srt subs.srt]`;
  GUI QC tab (tab 20, fa/en); MCP `ali-studio/qc` (115 tools).

## [Unreleased] — social round (2026-12-16)

- Social tools (no weights, not AI): approximate TikTok/Reels/
  Shorts safe-zone overlays (preview overlay in GUI + burned
  still/video/blank canvas), caption style pack (hormozi
  word-pop, karaoke fill, minimal boxed, bold — caller
  SRT/cues/word timings, libass ASS burn, labelled drawtext
  fallback), hook headline templates fa/en, burned progress
  bar (scale eval=frame recipe; drawbox `t` is thickness, not
  time), loop-point detection (dHash first/last similarity +
  best loop point + optional trimmed copy), thumbnail A/B
  variants (frame times x grades x headline positions), and
  title/hashtag/description draft from caller transcript by
  deterministic keyword frequency (labelled not AI).
- CLI `social <safe-zone|captions|hook|progress-bar|loop-detect|thumbnails|draft> ...`;
  GUI Social tab (tab 19, fa/en, safe-zone preview overlay);
  MCP `ali-studio/social` (114 tools).

## [Unreleased] — photo round (2026-12-16)

- Photo tools (no weights): Ken Burns slideshow (pan/zoom per
  photo, xfade transitions, optional music), collage grids
  (gaps/background, still PNG or video), before/after animated
  slider with labels, photo beat-sync (cuts on measured music
  beats, deterministic onset-flux), parallax from a caller
  grayscale depth map (native Rust depth displacement), and
  EXIF orientation parsed in Rust (JPEG APP1/PNG eXIf/TIFF)
  applied in every action and reported per photo.
- CLI `photo <slideshow|collage|before-after|beat-sync|parallax|orient> --out ...`;
  GUI Photo tab (fa/en); MCP `ali-studio/photo` (113 tools).

## [Unreleased] — audio-synth round (2026-12-16)

- Native Rust DSP audio synthesis (no weights/samples):
  procedural music (calm/epic/happy/dark moods, chord
  progressions, pad/bass/arpeggio/seeded motif/synth drums,
  BPM/key/duration/seed), SFX (whoosh/pop/click/riser/impact/
  notification), metronome with count-in bars.
- Voice effects via ffmpeg filters: pitch (asetrate+atempo,
  semitones), robot (afftfilt), echo, telephone; video copied
  for mp4/mov/mkv outputs.
- WAV written by Rust; MP3/M4A/OGG/FLAC via ffmpeg; outputs
  ffprobe-verified with LUFS measured on the written file.
- CLI `audio-synth <music|sfx|voice|metronome> --out ...`;
  GUI Audio tab (fa/en); MCP `ali-studio/audio-synth`
  (112 tools).

## [Unreleased] — particles/VFX round (2026-12-16)

- Native Rust CPU particles (no GPU/browser, deterministic seed):
  fire / sparkles / snow / confetti presets with emitter
  keyframes, gravity, wind, turbulence; over a caller clip
  (audio kept), background, or transparent alpha (.mov qtrle /
  .png; VP9 alpha runtime-probed and refused by name when the
  installed ffmpeg drops it; MP4 alpha refused).
- Procedural light leak + lens flare; glitch (slice offsets, RGB
  shift, block corruption), RGB split, scanlines, VHS (chroma
  smear, tracking band, jitter), film grain, anime speed lines.
- CLI `vfx <action> --out ...`; GUI VFX tab (fa/en);
  MCP `ali-studio/vfx` (111 tools).

## [Unreleased] — 3D round (2026-12-16)

- Native Rust software 3D renderer (no GPU/browser): original
  z-buffer rasteriser (near-plane clipping, backface culling,
  flat/Lambert shading, specular, ground shadow, wireframe, 2x
  supersampling) to MP4/PNG/PNG-sequence.
- OBJ (+.mtl diffuse; textures named unsupported), glTF 2.0 subset
  (.gltf/.glb meshes, node hierarchy, baseColorFactor; skins/
  animations/textures named unsupported), extruded text from glyph
  outlines (bundled Vazirmatn, Persian shaping, hole-aware
  triangulation), built-in coloured cube.
- Orbit camera keyframes (azimuth/elevation/distance/target/fov,
  smoothstep) or default 360 orbit; model spin.
- CLI `render-3d` / `text-3d` / `cube-3d`; GUI 3D tab;
  MCP `ali-studio/scene-3d` (110 tools).

## [Unreleased] — vector-motion round (2026-12-16)

- Native Rust vector/motion renderer (no browser): SVG subset
  (shapes/path/gradients/text/SMIL animate) and Lottie JSON subset
  (shape/solid/null/text/precomp layers, animated transforms/paths/
  colours, bezier easing) rasterised by an original scanline
  rasteriser to MP4/PNG/PNG-sequence; unsupported features named.
- Animated text (fade/slide/typewriter/pop/wave) with bundled
  Vazirmatn (OFL) glyph outlines + Persian reshape/bidi.
- CLI `svg-render` / `lottie-render-native` / `text-anim`;
  MCP `ali-studio/vector-motion` (109 tools).

## [Unreleased] — hardening round (2026-12-16)

- Security hardening from a full audit: bounded parser inputs,
  XML depth caps, plugin placeholder loop fix, cache/batch
  traversal guards, ffmpeg filter-injection fixes, drawtext
  expansion=none, MCP HTTP BCrypt token on Windows + empty-token
  refusal + Origin check, subprocess pipe-deadlock fix.
- Fuzz-style mutated-input parser tests (3000 rounds).
- NSIS installer `ali-studio-setup.exe` (per-user, shortcuts,
  uninstaller), zip shortcut fallback, third-party notices.
- Dependency/licence audit: direct deps MIT/Apache only.

## [Unreleased] — smart-local round (2026-12-15)

- Deterministic local "smart" tools (core `smart_local.rs`): NO AI
  model, no weights — fixed rules over measured signals (ffmpeg
  scene scores, silence detection, waveform RMS, frame pixels) and
  caller data, every result labelled deterministic.
- Contact sheet + scene thumbnail strip (interval/scenes grid or
  strip, burned timestamps when a font is found).
- Duplicate/similar clip detection via 64-bit dHash perceptual
  hashes of sampled frames, computed in Rust (mean Hamming
  distance, duplicate/similar verdicts, groups).
- Auto chapters: boundaries where a scene cut lands near a silence
  end; positional titles only (semantics never invented); CLI can
  write chapters as markers into an `.aliproject`, GUI adds them to
  the timeline.
- Highlight reel: fixed-weight scoring (loudness RMS 0.45 +
  scene-change density 0.30 + caller face-box presence 0.25; face
  weight redistributed and labelled when no boxes supplied),
  greedy non-overlapping selection, optional verified render.
- Silence/filler removal from caller word timings (conservative
  en/fa filler lists; ambiguous words kept), over-long gap cutting,
  cleaned text + re-timed words; no timings = named refusal.
- CLI `contact-sheet`/`duplicates`/`auto-chapters`/`highlight`/
  `filler-remove`; GUI Smart tab (fa/en); MCP
  `ali-studio/smart-local` (108 tools).

## [Unreleased] — capture round (2026-12-15)

- Live capture (core `capture.rs`): screen/webcam/mic (and
  screen+mic, webcam+mic) via ffmpeg input devices — Linux
  x11grab/v4l2/pulse (Xvfb-measured), Windows gdigrab/dshow and
  macOS avfoundation argv (untested in VM). Duration-limited,
  consent-gated in core (exact argv shown first), device probe,
  measured verify. Labelled "Ali Studio ffmpeg capture (not OBS)".
  Wayland native capture refused by name (portal/PipeWire).
- `obs` shape is now real-capable (73/82): `execute_real` records
  one live-source scene through the capture module; file/composite
  scenes and streaming still refuse, never mislabelled.
- GUI Record tab (fa/en): kind/device/duration/countdown, device
  probe, consent prompt with exact argv, live preview stills
  (no audio), stop; preview playback refresh + waveform sync strip.
- Animated WebP export preset (`webp`, libwebp_anim, loop 0),
  verified by RIFF/ANIM/ANMF container parse (ffprobe cannot
  decode animated WebP).
- CLI `capture`/`capture-devices`; MCP `ali-studio/capture`
  (107 tools); OBS MCP schema drift fixed.

## [Unreleased] — interchange round (2026-12-15)

- Timeline interchange (core `interchange.rs`): real writers and
  readers, round-trip tested, for CMX3600 EDL, FCPXML (Final Cut),
  XMEML (Premiere), expanded OTIO (multi-track, markers, any
  transition kind, effects + Ali Studio metadata; the older minimal
  OTIO subset is unchanged) and CSV shot list. CLI
  `interchange-export`/`interchange-import`, GUI Interchange tab,
  MCP `ali-studio/interchange` (106 tools).
- Subtitle conversion SRT/WebVTT/ASS (`subtitle-convert`): tags,
  styles and centisecond rounding named as lossy warnings.
- Lossy fields per format are named in every report; garbage input
  refuses `input` with the offending line/element.

## [Unreleased] — perf/cache round (2026-12-15)

- Disk cache (`~/.ali-studio/cache`, `ALI_STUDIO_CACHE` override,
  `=off` disables; cap `ALI_STUDIO_CACHE_CAP_MB` default 512 MiB,
  LRU eviction) for thumbnails, waveform peaks, scope PNGs+stats,
  preview frames, 540p proxies and unchanged nested-sequence
  renders. Keys hash source path+size+mtime+params; hits labelled.
  CLI `cache`/`cache-clear [kind]`/`cache-path`, MCP
  `ali-studio/cache` (105 tools), GUI Jobs tab cache stats/clear.
- Background job system GUI: import/proxy/waveform/scopes/sync/
  beats tracked in the Jobs tab with measured progress (import
  per-file percent; single ffmpeg runs indeterminate), bounded
  pool of 3 concurrent background jobs, rest queued.
- Large-project stress test: 500 clips / 100 media save/load/
  render-plan timings measured in `tests/perf_cache.rs`.
- Tests: core 2192 passed / 0 failed, UI 6, 0 warnings;
  MCP 105 tools.

## [Unreleased] — mixer-keyframe round (2026-12-15)

- Audio mixer: `Track.volume_db`/`pan` persisted, render applies
  constant-power balance + gain in stereo (base + audio tracks,
  pre-loudnorm balance; base-only mixer does not loudnorm);
  GUI Mixer tab with sliders and master meter from measured
  waveform peaks at the playhead.
- Keyframe editor tab: brightness/zoom/opacity/volume keyframes
  on the selected clip, curve preview, writes clip
  `real_effects`; clip effects now render on base/audio clips;
  new `volume_keyframes` effect; opacity-over-black fixed
  (alpha was dropped by yuv420p).
- Cross-track drag (same-kind, red ghost when refused),
  roll/slip trim core + GUI trim modes, markers shift under
  ripple edits (removed with deleted content).
- Tests: core 2188 passed / 0 failed, UI 6, 0 warnings;
  MCP 104 tools unchanged.

## [Unreleased] — timeline-ux round (2026-12-15)

- Timeline zoom/scroll: px/sec slider + Fit + Ctrl+wheel zoom,
  horizontal scrollbar/wheel, adaptive ruler (0.1s–600s steps),
  playhead handle on ruler, ruler scrubbing.
- Drag move/trim with snapping (playhead/markers/edges, Alt off,
  Esc cancel, ghost + snap line); core `move_clip` Insert vs
  Overwrite (gap-only, atomic refusal), `trim_clip_mode`
  non-ripple gaps, `snap_points`/`snap_frame`.
- Multi-select (Shift+click), `Clip.group` + group/ungroup,
  group move/delete, selection highlight + edge handles,
  `UiState.selected_clips` persisted.
- Sequence editor tab strip + breadcrumb (core
  enter/exit_sequence swap model + project_snapshot for
  save/render), undo cleared on enter/exit.
- Tests: core 2182 passed / 0 failed, UI 6, 0 warnings;
  MCP 104 tools unchanged.

## [Unreleased] — timeline-pro round (2026-12-15)

- Nested sequences: `Project.sequences` + `Clip.sequence_ref`,
  recursive render, depth cap 4, cycle/unknown refusal.
- Adjustment layers (`TrackKind::Adjustment`) applying
  `real_effects` to the composite during the clip range.
- Clip masks: rectangle/ellipse, feather, invert; base masks
  black out, PiP masks cut alpha (ffmpeg geq).
- Track lock/mute/solo/hide + clip enable/disable in render
  and GUI (L/M/S/H toggles, badges); locked tracks refuse edits.
- Tests: core 2175 passed / 0 failed, UI 6, 0 warnings;
  MCP 104 tools unchanged.

## [Unreleased] — plugin/MCP round (2026-12-15)

- MCP over HTTP: `ali-studio mcp-http [--port 8765] [--token T]`
  serves the same tools on 127.0.0.1 only (std TcpListener, no
  new crates), Bearer-token auth (generated per run, printed
  once), `Mcp-Session-Id` sessions, JSON-RPC batches, 401/404/
  405/413 handling, header/body caps. Plain HTTP loopback only;
  no SSE stream (GET 405).
- User plugins: JSON manifests in `~/.ali-studio/plugins`
  (`*.aliplugin.json` or `<dir>/plugin.json`), discovery with
  invalid manifests reported by name, consent prompt with exact
  resolved argv, argv-only execution (no shell), timeout kill,
  1 MiB output caps, minimal env, stdin JSON. Example
  `probe-json` plugin via `plugin-example`. Labelled honestly:
  not an OS sandbox. GUI Plugins tab; MCP `ali-studio/plugins`.
- Review comments: timecoded notes (frame/range, author, text,
  open/resolved, replies) stored in `.aliproject`
  (serde-default, older files load), CLI `review-*`, GUI Review
  tab (add at playhead, seek on click, reply/resolve/delete),
  self-contained HTML review-sheet export (escaped, no scripts).
  MCP `ali-studio/review` (104 tools).

## [Unreleased] — i18n/theme round (2026-12-15)

- Full UI language toggle Persian/English: 219 strings in one
  i18n table (fa shaped display-only, en never shaped); log
  lines stay English monospace by design.
- Light/dark themes, five accent colours, high-contrast
  palette (contrast-tested), UI scale slider 75–175%,
  experimental RTL panel-order swap (egui has no true RTL).
- Settings file `~/.ali-studio/settings.json` (language,
  theme, accent, scale, high contrast, RTL, encoder,
  loudness) via GUI Settings tab, CLI
  `settings`/`settings-path`/`settings-set`, and MCP
  `ali-studio/settings` (102 tools). Corrupt/bad values refuse
  `input`, never silently reset. Projects snapshot
  language/theme/accent.

## [0.1.0] — 2026-12-14

First packaged release: a native Rust video tool (egui GUI + CLI + MCP
server) that does its media work locally through ffmpeg/ffprobe.
82 workflow shapes, 72 real-capable and 10 plan-only; 101 MCP tools;
core test suite 2153 tests, UI 2, 0 warnings at packaging time.
Windows zip is cross-built and unsigned, ffmpeg is not bundled, and the
Windows binaries have not yet been run-tested on real Windows.

### Release readiness (2026-12-14)

- Persian user guide + English quickstart + this changelog, shipped
  in the Windows zip; render-proven sample project bundle included.
- Expanded `doctor` (filters/encoders/fonts/disk/GPU + fix hints) in
  CLI and a GUI Doctor tab; crash log file + GUI error toasts.
- Version 0.1.0 from one place (workspace Cargo.toml).

### Foundation (2026-12-02)

- Project named **Ali Studio** (provisional/changeable, defined in one
  place). Direction set: combine many open-source video tools into one
  native Rust tool — not AI video-generation models.
- Inventory of the owner's 33 tools/skills with licences checked
  (20 MIT, 3 Apache-2.0, 2 BSD, 2 Unlicense, 1 LGPL, 1 source-available,
  3 without a LICENSE file). No GPL tool in the list.
- Core engine: probe → cut → verify loop over real ffmpeg subprocesses,
  timeline model (tracks/clips/gaps/transitions), multi-clip render,
  concat, minimal OTIO import/export subset, scene-detect and
  silence-trim drivers, caption/overlay/loudness/export tools.
- MCP server over stdio (JSON-RPC, protocol 2024-11-05), dispatching
  only to existing engine methods; unsupported requests return
  structured errors, never invented output.
- Rust-form workflow shapes merged in rounds: each is an original Rust
  re-expression of a tool's workflow shape, not a port of its code.
  Transcription, face-tracking, colour grading and other unbuilt paths
  refuse `unsupported` honestly; no model weights downloaded.

### Smart pipeline + GUI (2026-12-13)

- One pipeline executes for real: probe / scene / silence /
  caption-from-SRT / overlay / loudness / export / verify / deliver.
  Edit-plan, alignment and Lane A caption tools stay plan-only and
  labelled; transcribe without transcript/weights is `missing_tool`.
  Demo: synthetic 4 s clip + SRT → verified reels 1080×1920 MP4.
- Native egui frontend integrated as its own crate (Vazirmatn font
  bundled, Persian shaping), real preview frame texture, file dialogs
  and drag-drop, timeline split/trim/delete, pipeline cancel at stage
  boundaries, `ali-studio ui` launcher.
- Engine: 2 video tracks (2nd as PiP) + 2 audio tracks, clip speed
  0.1–10×, wipe/slide xfade transitions. More tracks and out-of-range
  values are refused with clear errors.

### Real renders (2026-12-13 – 2026-12-14)

- `execute_real` opt-in rendering (default plan behaviour unchanged),
  in four rounds: shorts / talking-head / transcript-edit / rank-clips;
  then autosubs (caller SRT, karaoke word highlight, face-track crop
  from caller boxes — no face detector), concat-project, storyline,
  promo-film, montage, thumbnail PNG, opencut, shotcut, kdenlive,
  davinci-resolve; then 25 animation-frame / editor-timeline / motion
  shapes with xfade transitions; then the last renderable batch of 30,
  plus lossless-cut via stream-copy.
- Result: **72 of 82 shapes real-capable**, each individually demoed
  with a verified render (duration/resolution/loudness measured on the
  written file). **10 remain plan-only** with named blockers refusing
  `execute_real`: eyes-index, transcribe-fast, transcribe-cpp, whisperx
  and kokoro-tts (model weights), musetalk (consent + weights), obs
  (live capture), openvideogen (generation), remotion-render (licence
  gate), resolve-adapter (external Resolve app).
- GUI shape browser: all 82 shapes with REAL/PLAN badges, search,
  filter, spec-JSON editor and Run.

### Effects, presets, projects (2026-12-14)

- Real effects chain in `execute_real` specs: eq, hue, blur, sharpen,
  vignette, chromakey (with background plate), crop, zoom, fades,
  volume; keyframed brightness/zoom/opacity, animated zoompan; audio
  eq bands, compressor, reverb (labelled aecho approximation), denoise.
  All values range-validated; results carry `effects_applied` labels.
- DaVinci starter colour tree renders as a labelled ffmpeg
  approximation (`color_approx`), explicitly not a Resolve grade.
- Native export presets: reels/shorts/tiktok 1080×1920, youtube
  1920×1080, square 1080×1080, portrait 1080×1350, gif 640×360@15,
  mp3, wav — wired through engine, pipeline, GUI and MCP.
- `.aliproject` project save/load (timeline + media + pipeline state +
  shape specs + UI state, atomic save, wrong format/future version
  refused); GUI undo/redo and keyboard shortcuts.

### Titles, batch, media (2026-12-14)

- Decorate stage: title templates (lower-third, intro/outro cards,
  animated text), watermark/logo overlay, subtitle styles
  (SRT→ASS outline/boxed/karaoke, libass burn with labelled fallback),
  stabilization (vidstab when available, else deshake — method named),
  speed-ramp keyframes.
- Batch queue: persisted JSON queue of pipeline/shape/decorate/project
  jobs, progress events, cooperative cancel, resume (done skipped,
  failed retried only on request), partial failure exits 2.
- Real media bin: ffprobe-measured import with thumbnails, waveform
  peaks drawn in audio clips, markers/chapters (YouTube text + MP4
  chapter embed verified by ffprobe), verified 540p proxy workflow,
  missing-media relink by file name, autosave restore prompt.

### Colour, audio, templates, performance (2026-12-14)

- LUT `.cube` validation in Rust + ffmpeg lut3d with intensity blend;
  scopes (histogram/waveform/vectorscope PNGs + signalstats); music
  ducking (sidechain), voice clean (gate + labelled de-esser
  approximation); loudness presets streaming −14 / podcast −16 /
  broadcast −23 LUFS measured on the written file.
- Multicam sync by waveform cross-correlation (uncorrelated audio
  refuses, never guessed) and angle-switch render; deterministic
  onset-flux beat detection (labelled, no model) writing cut markers.
- Six built-in templates plus user templates (`.alitemplate.json`,
  machine paths stripped, never silently overwrites); user presets
  bundling export + loudness + effects + decorate.
- Hardware encoders (NVENC/QSV/AMF/VideoToolbox) used only after a
  probe encode succeeds, otherwise labelled libx264 fallback with the
  reason; parallel batch with CPU-capped workers and measured ETA.
- MCP surface reached 101 unique tools; scripted sessions verified
  with empty stderr.

### Windows package

- Cross-built on Linux for `x86_64-pc-windows-gnullvm` (llvm-mingw,
  UCRT): `ali-studio.exe`, `ali-studio-ui.exe`, `libunwind.dll`,
  `README-WINDOWS.md`. No installer; unzip and run.
- **Unsigned** — SmartScreen will warn on first run. **ffmpeg/ffprobe
  not bundled** — install separately (`winget install Gyan.FFmpeg`).
  **Not run-tested on real Windows yet.**

### Known limitations in 0.1.0

- Transcription and TTS do not work: no Whisper/Kokoro (or other) model
  weights are bundled or downloaded. The decision to download weights
  is the owner's and is still pending. Captions come from caller
  SRT/JSON only.
- Distribution licence undecided; product name provisional.
- 9 of 82 shapes plan-only (73 real-capable) (listed above); effects/colour/graphs
  inside shape plans remain plan-only beyond the labelled
  approximations.
- Timeline limited to 2 video + 2 audio tracks; no PiP opacity.
- No face detector, no video generation, no live capture/streaming.
- Multicam render is 2 cameras on a fixed 1280×720 canvas; beat
  detection is onset-flux and can alias on periodic music (ambiguity
  reported); LUT colour space/range is the caller's responsibility.
- Hardware-encode success/speed unproven on a real GPU (the build VM
  has none); only the probe-and-fallback path is proven.
