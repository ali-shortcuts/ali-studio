# Skills depth wave 13 (lane B)

Local only, v0.1, no GitHub. Owned scope: `crates/skills/**`,
`crates/engines/**`, this document, `evidence/skills-wave13/`.
English-only product strings.

Goal: convert more engine-driven skills to native where feasible
(targeting the largest remaining feasible family) and add new
native families by user value, with every counted skill real,
tested and executable. No fake/generated padding: variant
families are preset grids whose artifacts are computed (SVG
charts, CSS, icons, patterns, synthesized WAV tones, formatted
tables), executed by the suite and proven all-distinct per
family, exactly as waves 11/12.

## Counts: before / after, and how counted

How counted: `Registry::count_report()` over
`seed::default_registry()` (no adapters bound), printed by
`cargo run -p unified-skills --bin skills-count -- --json`
(evidence in `evidence/skills-wave13/`). `tested` means this
crate's suite executes the skill with its canonical
`example_input`; every variant family is additionally proven
all-distinct on output. Engine-driven seeds are never counted
as tested here.

| measure | wave 12 | wave 13 | change |
|---|---:|---:|---:|
| total skills | 9,640 | 10,636 | +996 |
| native (coded in Rust, runs standalone) | 9,467 | 10,487 | +1,020 |
| engine-driven (routed to another section) | 173 | 149 | -24 |
| executable, no adapters bound | 9,467 | 10,487 | +1,020 |
| descriptor-only, no adapters bound | 173 | 149 | -24 |
| tested by this crate's suite | 9,467 | 10,487 | +1,020 |
| hand-written native | 146 | 210 | +64 (40 new + 24 converted) |
| templated variants | 9,321 | 10,277 | +956 in 6 new families |

Integrated-product arithmetic (coordinator binds the media
adapter, as in waves 11/12): media engine seeds drop 155 -> 131
because 24 converted to native, so executable becomes
10,487 + 131 = 10,618 and descriptor-only stays 18 (gateway 2,
website 3, news.fetch 1, scanner 1, telegram 8, orchestration
2, core 1). The 18 still need a browser, network, account,
stored state, or a section the coordinator has not bound yet;
converting them would be faking, so they stay honestly
labelled.

## Converted engine-driven -> native (24)

Target family: `media/animation-motion` was the largest
remaining engine-driven family after wave 12 (42 of 155 media
seeds; content-generator 38, effects-color-audio 20,
editing-pipeline and editor-interop 15 each, core-engine 10,
speech-captions 8, media-management 6, plus ingest).

Conversion rule (unchanged): only when the native
implementation performs the named job for its documented
`args` contract. Converted skills keep their id and the
`args` -> `result` port shape; the descriptor now says native
because they are, and states the limit (rendering the artifact
to video stays engine-driven). List is
`depth13::CONVERTED_TO_NATIVE_WAVE13`; `seed.rs` filters these
ids (and the wave-12 list) out of the engine seed list.

Animation-motion authoring tools (20 of 42): `motion-skills`
(named motion preset keyframes), `frame-motion` (per-frame
transform interpolation), `explainer-canvas` (standalone HTML
canvas explainer), `html-anim` (HTML/CSS title card),
`lottie-author` (Lottie JSON with animated text/shape layers),
`stickman` (joint coordinates + SVG frames for walk/wave/jump),
`hyperframes` (timed HTML scene composition), `gsap-timeline`
(generated GSAP JS; library caller-supplied), `vector-motion`
(SVG/SMIL animated shapes), `scene-3d` (scene layout +
isometric SVG preview; photoreal rendering stays Blender),
`threejs` (generated Three.js JS; library caller-supplied),
`manim` (generated Manim Python; rendering stays Manim),
`animejs` (generated Anime.js JS; library caller-supplied),
`dataviz` (bar/line/pie SVG chart), `map-route` (SVG route,
haversine distances, no tiles downloaded), `whiteboard`
(panel sequence SVG + timing), `stopmotion` (timing manifest
with onion-skin pairs), `comic` (panel grid SVG),
`weather-cards` (card SVG from caller-supplied forecast data;
nothing fetched or invented), `draw-anim` (draw-on SVG path
animation).

Media-management pure functions (4): `media` (catalogue
filter/sort/summary over caller assets), `plugins` (manifest
validation; nothing installed/executed), `smart-local`
(local-vs-cloud routing decision with reasons; nothing run),
`family-archive` (grouping manifest + duplicate detection over
caller file metadata; nothing read or moved).

Not converted, on purpose: the other 22 animation-motion
seeds are renderers or external editors (remotion-render,
lottie-render, rive, vawe-render, openmotion, motlab,
kinetograph, motion, grease-pencil, krita-animation,
opentoonz, synfig, pencil2d, tupitube, wick, enve, glaxnimate,
tahoma2d, aseprite, piskel, libresprite, anim-studio) whose
named job is rendering or driving that editor; plus everything
wave 12 already left engine-driven (gateway/website/news
fetch/scanner/Telegram state/orchestration memory/core status
and the remaining media rendering, transcription, TTS and
editor-interop tools). Blender work remains labelled
engine-driven/unproven exactly as before.

## New hand-written native skills (40, `crates/skills/src/depth13.rs`)

Text: case conversion (snake/kebab/camel/Pascal/upper-snake/
title), email/URL/hashtag extraction, Markdown stripping, HTML
escape/unescape, word n-gram frequencies, smart truncate.
Code: cron describe + next runs (5-field, steps/ranges/lists,
weekday and dom/dow OR rule), .env parse, INI parse, source
line statistics, indentation conversion, regex escape, UUID
inspect, semver range check (^, ~, comparisons, AND terms).
Data: JSON deep diff, canonical JSON (sorted keys), table
group-aggregate, table join (inner/left), table filter/sort/
limit, table pivot, unit conversion (length/mass/temperature/
data/time), date arithmetic (civil calendar, weekday), hex
codec, base32 codec. Time: business-day arithmetic with
holidays. Math/finance/geo/stats: safe expression evaluator
(no code execution), loan amortization, compound growth,
haversine distance/bearing/midpoint, coordinate DMS
conversion, z-scores/percentiles. Media (native engines
slice): PNG encode, image histogram, image palette, tone
synthesis, WAV spectrum peaks, subtitle reading-rate check.
Sections: headline clustering (news), subnet splitting
(scanner), log parsing (core).

## New variant families (6 families, 956 variants)

`crates/skills/src/variants13.rs`. Every cell computes its
artifact; outputs also carry an `applied` object naming the
preset parameters, as in waves 11/12.

| family | grid | count |
|---|---|---:|
| chart-svg | 3 chart types x 8 datasets x 4 palettes x 3 sizes | 288 |
| css-animation | 8 effects x 4 durations x 3 easings x 2 iterations | 192 |
| icon-svg | 8 shapes x 6 colours x 3 sizes | 144 |
| pattern-svg | 6 patterns x 6 colour pairs x 4 tile sizes | 144 |
| tone-wav | 12 notes x 3 octaves x 3 waveforms | 108 |
| table-format | 5 formats x 8 datasets x 2 header styles | 80 |

## Engines: native PNG encode, histogram/palette, tone/spectrum

`crates/engines`, wired into `capability_table()` as native
rows with stated limits:

- `image::encode_png`: valid 8-bit RGB PNG with a stored
  (uncompressed) DEFLATE zlib stream - correct everywhere,
  larger files than filtered/compressed PNG. PNG *decoding*
  stays engine-driven, as do JPEG/WebP.
- `image::histogram` (per-channel 256 bins) and
  `image::palette` (dominant colours by 4-bit quantization).
- `wav::synthesize_tone` (sine/square/triangle/sawtooth with
  click-free edge fades) and `wav::spectrum_peaks`
  (Hann-windowed DFT over the mono mixdown, first 16384
  frames). Compressed audio and LUFS stay engine-driven.

FFmpeg/Blender subprocess labelling, detection, licence
classification and the safe runner are unchanged.

## Licence map (new aligned research this wave)

Engineering summary, not legal advice. No third-party code was
copied in; everything below was implemented clean-room in Rust
from format facts and published formulas. OpenMontage /
aligned-tool patterns are pattern-only, as in waves 11/12.

| source | licence | how used here |
|---|---|---|
| OpenMontage (pipeline-stage pattern) | AGPL-3.0 | Pattern only, unchanged. No code, text, or assets copied. |
| Lottie JSON format | Public format specification (Airbnb Lottie, Apache-2.0 implementations) | Emits Lottie-shaped JSON from our own code; no Lottie library linked or copied. |
| SVG / SMIL / HTML / CSS | W3C recommendations | Clean-room emitters. |
| GSAP / Anime.js / Three.js / Manim | GSAP standard licence; Anime.js MIT; Three.js MIT; Manim MIT | Generated call-site code text from our own templates only; no library code bundled or copied, descriptors say the library is caller-supplied. |
| PNG format + DEFLATE/zlib stored blocks | Public specifications (ISO/IEC 15948, RFC 1950/1951) | Clean-room encoder (stored blocks, CRC32/Adler32 from the specs). |
| Cron expression syntax | Public convention (Vixie cron) | Clean-room parser including dom/dow OR rule. |
| Base32 | RFC 4648 | Clean-room codec. |
| Haversine, civil-date algorithms, DFT, amortization/compound formulas | Published formulas | Implemented from the formulas; no code copied. |
| FFmpeg / Blender | LGPL/GPL per build; GPL-2.0-or-later | Unchanged: subprocess only, engine-driven labelling. |

## Proof

- `CARGO_BUILD_JOBS=1 cargo test -j1 -p unified-skills
  -p unified-engines` (package names checked in each
  `Cargo.toml`): see `evidence/skills-wave13/test-output.txt`.
  Skills: 11 registry tests (executes all 10,487 tested
  skills, proves all 34 variant families all-distinct, count
  arithmetic, adapter routing/refusal) + 3 wave-12 tests
  (counts updated for wave-13 conversions) + 3 wave-13 tests
  (24 converted seeds native/tested/executable with exact
  counts, renderer/editor work still refuses unbound, spot
  checks: Lottie structure, pie percentages, Kabul-Jalalabad
  distance, cron next-run over a weekend, expression/loan/
  date/join arithmetic, PNG magic bytes, 440 Hz spectrum peak).
  Engines: 31 unit tests (2 new: PNG/histogram/palette,
  tone/spectrum incl. square-wave third harmonic), 1
  live-ffmpeg test ignored by design.
- `skills-count -- --json` output in
  `evidence/skills-wave13/skills-count.json`.

## Coordinator integration notes

1. Exact-count assertions elsewhere need the new numbers:
   total 10,636, native/tested/executable (unbound) 10,487,
   engine-driven/descriptor-only (unbound) 149, `by_engine`:
   ali-studio 126, unified-media 5, gateway 2, website 3,
   news 1, scanner 1, telegram 8, orchestration 2, core 1.
   With the media adapter bound: executable 10,618,
   descriptor-only 18.
2. The media adapter now routes 131 tools, not 155; the 24
   converted ids execute natively even with no adapter and no
   longer reach `dispatch_media_tool`. Their documented `args`
   contract is in each descriptor; several produce an artifact
   (HTML/SVG/Lottie/code/manifest) where the section tool
   rendered video - rendering remains available through the
   engine-driven render tools. If a caller depended on the old
   section-side behaviour for one of those ids, that is the
   behavioural change to review.
3. No new dependencies. `crates/skills` still depends only on
   `unified-engines` (path) + serde/serde_json.
4. MCP/CLI exposure unchanged in shape: search/describe/call
   meta-tools, never list 10,636 tools.

## Unproven / honest limits

- The 149 engine-driven skills still have no proof in this
  crate; with adapters bound their proof belongs to the owning
  sections. Blender rendering remains unproven on this machine
  (no binary), exactly as waves 11/12.
- Converted authoring tools produce artifacts, not rendered
  video; generated GSAP/Anime.js/Three.js/Manim code was not
  executed against those libraries here (they are not bundled),
  so library-version compatibility is the caller's check.
- Native PNG encoding is stored-deflate (larger files); PNG
  decoding, JPEG/WebP and compressed audio remain FFmpeg
  engine-driven. Spectrum analysis is a plain DFT over at most
  16384 frames, not a mastering-grade analyser.
- Weather cards and map routes use caller-supplied data only;
  no forecast or map tiles are fetched.
