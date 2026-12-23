# Skills depth wave 12 (lane 3)

Local only, v0.1, no GitHub. Owned scope: `crates/skills/**`,
`crates/engines/**`, this document. English-only product strings.

Goal: depth toward 10x without fake counts. Three moves, all
measured the same way as wave 11:

1. Convert engine-driven seeds to native where the work is a pure
   function this crate can really do standalone.
2. Add new hand-written native skills and new variant families
   whose artifacts are computed (keyframes, spring samples,
   palettes, rectangles, cut times, delays, note sets), not
   renamed copies.
3. Move a slice of media work from the FFmpeg subprocess into
   native Rust in `crates/engines` (uncompressed WAV, PPM/BMP),
   labelled with its format limits. Blender and the rest of
   FFmpeg stay engine-driven and are never disguised as native.

## Counts: before / after, and how counted

How counted: `Registry::count_report()` over
`seed::default_registry()` (no adapters bound), printed by
`cargo run -p unified-skills --bin skills-count -- --json`.
`tested` means this crate's suite executes the skill with its
canonical `example_input`; every variant family is additionally
proven all-distinct on output. Engine-driven seeds are never
counted as tested here.

| measure | wave 11 | wave 12 | change |
|---|---:|---:|---:|
| total skills | 7,283 | 9,640 | +2,357 |
| native (coded in Rust, runs standalone) | 7,081 | 9,467 | +2,386 |
| engine-driven (routed to another section) | 202 | 173 | -29 |
| executable, no adapters bound | 7,081 | 9,467 | +2,386 |
| descriptor-only, no adapters bound | 202 | 173 | -29 |
| tested by this crate's suite | 7,081 | 9,467 | +2,386 |
| hand-written native | 48 | 146 | +98 (69 new + 29 converted) |
| templated variants | 7,033 | 9,321 | +2,288 in 15 new families |

Integrated-product arithmetic (coordinator binds the media
adapter, as in wave 11): media engine seeds drop 181 -> 155
because 26 converted to native, so executable becomes
9,467 + 155 = 9,622 and descriptor-only drops 21 -> 18
(gateway 2, website 3, news.fetch 1, scanner 1, telegram 8,
orchestration 2, core 1). The 18 that remain descriptor-only
need a browser, network, account, stored state, or a section
the coordinator has not bound yet; converting them would be
faking, so they stay honestly labelled.

Native by category after (top): media/speech-captions and
media/effects-color-audio remain the largest; new depth lands in
text (6 -> 12), data (9 -> 15 plus data/stats 4), timing (4),
gateway (2 -> 6), scanner (1 -> 3), telegram (9 -> 12),
news (2 -> 4), orchestration (4 -> 79, mostly retry-backoff
variants), core (1 -> 3). Full per-category and per-family
numbers are in the `skills-count --json` output.

## Converted engine-driven -> native (29)

Conversion rule: only when the native implementation performs
the named job for its documented `args` contract. Converted
skills keep their wave-11 id and the `args` -> `result` port
shape, so pipelines keep working; the descriptor now says
native because they are. List is `depth::CONVERTED_TO_NATIVE`;
`seed.rs` filters these ids out of the engine seed list.

Media (26): `export-otio` (OpenTimelineIO JSON timeline),
`subtitle-edit` (cue ops + SRT), `rank-clips` (metric scoring),
`transcript-edit` (keep segments from delete ranges),
`declarative-edit` (EDL validation), `motion-plan`,
`storyline`, `qc` (platform rules over caller metadata),
`privacy` (metadata strip plan), `archive` (manifest +
fingerprint), `library` (ranked search), `cache` (deterministic
key), `batch` (template expansion), `presets`, `templates`,
`encoders` (container/codec compatibility), `settings`
(validation/normalization), `review` (comment summary),
`color-match` (channel gains + filter), `interchange`
(format fidelity plan), `pipeline` (stage DAG order), `social`
(platform spec check), `verify` (metadata vs expected),
`concat-project` (stream-copy compatibility + concat list),
`lossless-cut` (keyframe snap plan), `subtitle-pipeline`
(cue reflow emitting SRT/WebVTT/ASS; voice dubbing explicitly
stays engine-driven).

Non-media (3): `news.parse` (RSS/Atom parsing; fetching stays
`news.fetch` engine-driven), `orchestration.verify`
(criteria with dotted paths and operators),
`telegram.automation-dry-run` (rule evaluation, sends nothing).

Not converted, on purpose: gateway chat/models, website
chat/sites/snapshot, news fetch, scanner scan, Telegram
state/account tools, orchestration memory, core status, and
the remaining 155 media tools (rendering, transcription, TTS,
external-editor interop such as Blender VSE / Shotcut /
Kdenlive / Resolve, and every tool needing pixels, audio
decode of compressed formats, or a provider). Those remain
engine-driven; Blender work remains labelled
engine-driven/unproven exactly as in wave 11.

## New hand-written native skills (69, `crates/skills/src/depth.rs`)

Text: readability (Flesch / Flesch-Kincaid), keyword extraction,
extractive summary, LCS line diff, Levenshtein similarity,
dedupe lines. Data: JSON path, flatten, deep merge, schema
inference, CSV column stats, Markdown table parse. Statistics:
summary/quartiles, linear regression with R-squared, moving
average, IQR outliers. Colour: hex/RGB/HSL/HSV conversion,
WCAG contrast, colour mixing. Time: duration parse/format,
timecode conversion, schedule slots. Subtitles: merge cues,
split long cues, repair overlaps, karaoke ASS from word
timings, gap statistics. Audio/image: dB conversion, pan law,
BPM delay times, note frequency, plus native WAV analysis and
editing and native PPM/BMP analysis/thumbnail/editing through
`unified-engines` (base64 in/out, format limits stated in the
descriptor). Video planning: safe areas, crop-rectangle
calculator, GOP plan, frame cadence, shutter plan. Animation:
easing sampler, keyframe interpolation, spring simulation.
Pipeline: pacing analysis, title scoring, thumbnail-text
scoring, asset dedupe, scene continuity check. News: headline
scoring, near-duplicate headline removal. Telegram: scam
pattern scoring for human review (never reports or bans),
template rendering, posting schedule. Scanner: CIDR
calculation, port service lookup. Gateway: token estimate
(labelled heuristic), cost estimate, context budget, pure
route decision over caller candidates. Orchestration: memory
recall ranking over caller facts, critical path, retry plan.
Core: version comparison, config validation. Music: scale and
chord notes. Layout: grid rectangles.

## New variant families (15 families, 2,288 variants)

`crates/skills/src/variants_depth.rs`. Every cell computes its
artifact; where two parameter sets could compute the same
artifact (for example a beat grid reached from two tempos),
the output also carries an `applied` object naming the preset
parameters, as the wave-11 subtitle-timing family does.

| family | grid | count |
|---|---|---:|
| audio-compressor | 6 thresholds x 5 ratios x 3 attacks x 3 releases | 270 |
| crop-rect | 8 aspects x 9 anchors x 4 source sizes | 288 |
| beat-grid | 10 tempos x 4 beats/cut x 3 bars x 2 swing | 240 |
| layout-grid | 5 columns x 4 rows x 4 gaps x 3 canvases | 240 |
| color-palette | 6 harmonies x 12 hues x 3 schemes | 216 |
| easing-keyframes | 12 easings x 5 durations x 3 frame rates | 180 |
| music-theory | 12 roots x (6 scales + 8 chords) | 168 |
| ken-burns | 8 moves x 4 zooms x 4 durations | 128 |
| audio-filter | 4 types x 10 frequencies x 3 Q | 120 |
| storyboard-grid | 3 cols x 3 rows x 4 palettes x 3 gaps | 108 |
| spring-motion | 6 stiffness x 5 damping x 3 mass | 90 |
| video-restore-filter | 48 denoise + 24 sharpen | 72 |
| retry-backoff | 4 bases x 3 multipliers x 3 caps x 2 jitter | 72 |
| hue-rotate | 12 hues x 4 saturations | 48 |
| karaoke-style | 4 words/line x 4 colours x 3 sizes | 48 |

## Engines: native WAV and image slice (`crates/engines`)

New modules `wav.rs` and `image.rs`, wired into
`capability_table()` as native rows with stated limits:

- WAV (PCM 8/16/24/32 and IEEE float, including extensible
  wrapper): parse, analyse (peak, RMS dBFS, DC offset, clipping
  count, silence segments, waveform peak buckets), trim, gain
  with clamped-sample reporting, fades, peak-normalize, concat
  (format mismatch refused), mix, mono mixdown, linear
  resample (labelled preview quality). Compressed WAV codecs
  are refused with an engine-driven message. LUFS loudness and
  mastering resampling stay with the FFmpeg loudnorm/aresample
  engine path.
- Still images: PPM P6/P3 and uncompressed BMP 24/32 decode;
  resize (nearest/bilinear), thumbnail fit, crop, flip,
  rotate 90, grayscale, brightness/contrast; PPM/BMP encode.
  JPEG/PNG/WebP and video frame extraction stay engine-driven
  and are refused natively with that label.

`crates/skills` now depends on `unified-engines` by path so
the WAV/image skills execute the same native code; no engine
binary is involved in those paths. FFmpeg/Blender subprocess
labelling, detection, licence classification and the safe
runner are unchanged.

## Licence map (new aligned research this wave)

Engineering summary, not legal advice. No third-party code was
copied in; everything below was implemented clean-room in Rust
from format facts and published formulas.

| source | licence | how used here |
|---|---|---|
| OpenMontage (pipeline-stage pattern) | AGPL-3.0 | Pattern only, as in wave 11: stage names/order concept. No code, text, or assets copied. Clean-room native implementation. |
| OpenTimelineIO (ASWF) | Apache-2.0 | Emits OTIO-shaped JSON (`OTIO_SCHEMA` fields) from our own code; the OTIO library is not linked or copied. |
| FFmpeg filter names/options (acompressor, hqdn3d, unsharp, hue, zoompan, highpass family) | LGPL-2.1+ / GPL for some builds (per-binary, wave-11 notes) | Filter-graph strings generated natively; execution remains the detected FFmpeg subprocess, labelled engine-driven. No FFmpeg source copied. |
| Blender | GPL-2.0-or-later | Unchanged: separate headless subprocess only, script generation native, rendering engine-driven/unproven without a binary. |
| WAV/RIFF, BMP, PPM format layouts | Public format specifications | Clean-room parsers/encoders written from the layouts. |
| ASS/SRT/WebVTT subtitle formats | Public format specifications | Clean-room emitters/parsers, as in wave 11. |
| Flesch / Flesch-Kincaid, WCAG contrast, HSL/HSV, easing/spring math, IQR, least squares | Published formulas / W3C recommendation | Implemented from the formulas; no code copied. |
| RSS 2.0 / Atom | Public syndication specifications | Clean-room tag parser for title/link/date/summary. |

## Proof

- `CARGO_BUILD_JOBS=1 cargo test -p unified-skills -p unified-engines`
  (package names checked in each `Cargo.toml`): all green.
  Skills: 11 registry tests (executes all 9,467 tested skills,
  proves all 28 variant families all-distinct, count arithmetic,
  make-video pipeline, adapter routing/refusal) + 3 wave-12
  tests (29 converted seeds native/tested/executable, engine
  work still refuses unbound, spot checks including native WAV
  peak and image thumbnail dimensions, JPEG refusal labelled
  engine-driven). Engines: 29 unit tests (including 5 new
  WAV/image tests), 1 live-ffmpeg test ignored by design.
- Representative new filter graphs (acompressor, highpass,
  bandreject, hqdn3d, unsharp, hue, zoompan) run through the
  real FFmpeg 9.1 binary on lavfi sources: all accepted.
  The other generated graphs are parameter-valid by
  construction but were not each fed to FFmpeg.

## Coordinator integration notes

1. Exact-count assertions elsewhere need the new numbers:
   total 9,640, native/tested/executable (unbound) 9,467,
   engine-driven/descriptor-only (unbound) 173,
   `by_engine`: ali-studio 150, unified-media 5, gateway 2,
   website 3, news 1, scanner 1, telegram 8, orchestration 2,
   core 1. With the media adapter bound: executable 9,622,
   descriptor-only 18.
2. The media adapter now routes 155 tools, not 181; the 26
   converted media ids execute natively even with no adapter
   and no longer reach `dispatch_media_tool`. Their documented
   `args` contract is in each descriptor; if a caller depended
   on the old section-side behaviour for one of those ids,
   that is the one behavioural change to review.
3. `crates/skills/Cargo.toml` gains one path dependency:
   `unified-engines = { path = "../engines" }`. No new external
   crates; still serde/serde_json only beyond the workspace.
4. MCP/CLI exposure is unchanged in shape: search/describe/
   call meta-tools, never list 9,640 tools. Converted skills
   keep `args`/`result` ports; new depth skills have typed
   ports as declared.

## Unproven / honest limits

- The 173 engine-driven skills still have no proof in this
  crate; with adapters bound their proof belongs to the owning
  sections. Blender rendering remains unproven on this machine
  (no binary), exactly as wave 11.
- Native WAV/image work covers uncompressed formats only.
  Compressed audio, JPEG/PNG/WebP, LUFS loudness, high-quality
  resampling and all video pixel work remain FFmpeg
  engine-driven.
- Token estimation is a labelled heuristic, not a tokenizer.
  Scam scoring is a heuristic for human review; it never
  reports, bans, or messages anyone.
- Variant filter graphs: representatives per new filter family
  ran through real FFmpeg; the full grid was executed natively
  and proven distinct, not each rendered.
