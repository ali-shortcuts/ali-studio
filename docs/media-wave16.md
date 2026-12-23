# Media / studio depth — wave 16, lane I

Local only, version v0.1, no GitHub work. Ownership: `crates/media/**`
plus this doc and `evidence/wave16-studio/`. English-only product
surface. FFmpeg/libass and the local TTS engine are engines, labelled
as such everywhere; everything listed as native below is pure Rust
over PCM/RGB buffers and text, with no subprocess. Blender is not
installed and is not used or claimed.

## Counts before -> after

| Surface | Wave 15 | Wave 16 |
|---|---|---|
| Templates | 22 | 28 |
| Render presets | 10 | 13 |
| Caption styles | 11 | 14 |
| Native ops in registry | 29 | 51 |
| Engine ops labelled | 6 | 6 |
| QC checks catalogued | 76 | 100 (76 + 24 wave-16) |
| Recipes | 10 | 16 (9 native + 7 render) |
| Native probe formats | wav/png/ppm/mp4 | + gif/bmp/jpeg/webp/flac/mp3/ogg |

Counts are read from the code (`all_templates()`, `OP_REGISTRY`,
`QC_CATALOGUE` + `QC16_CATALOGUE`, `all_recipes()`), not hard-coded in
the doctor output; `media_doctor()` carries a `wave16` block with the
live numbers.

## What was added

### Templates, presets, caption styles

- Templates (+6, `studio_render.rs`): `podcast-clip`,
  `language-lesson`, `charity-appeal`, `health-tips`,
  `history-story`, `tech-review` — each with palette, intro/outro
  cards, scene hints, a default preset and a suggested caption style;
  the gallery test builds a valid project from every template.
- Presets (+3): `cinema-2560` (2560x1080, 24 fps), `portrait-3x4`
  (1080x1440), `draft-wide-640` (640x360 draft).
- Caption styles (+3, `studio_subtitle.rs`): `highlighter` (karaoke
  sweep into yellow, for podcast clips), `documentary-lower` (quiet
  serif, bottom-left), `kids-bubble` (extra-large boxed, soft blue).

### Native ops (`wave16.rs`, registered in `native_ops::OP_REGISTRY`)

Audio, replacing the named ffmpeg filters for WAV/PCM:

- RBJ biquads (low/high-pass, peaking, low/high shelf) and a
  three-band EQ (200 Hz shelf / 1 kHz peak / 6 kHz shelf).
- De-esser: 5 kHz split, dynamic high-band attenuation with a
  measured max-reduction report. Simple and labelled as such.
- Stereo width (mid/side) and mono-compatibility correlation.
- True-peak approximation (4x Catmull-Rom oversampling) — catches
  inter-sample overshoot; labelled an approximation, not a certified
  BS.1770 meter.
- Loudness range estimate (gated 400 ms block 10th–95th percentile
  spread, EBU LRA shape without K-weighting) — estimate, not LUFS.
- Waveform min/max peak buckets for UI drawing, Goertzel band
  energies at eight log-spaced centres, autocorrelation pitch with
  confidence, energy-flux onset detection, shaped fade curves
  (linear / equal-power / logarithmic).

Image, replacing the named ffmpeg filters for RGB buffers:

- Saturation, hue rotation (luma-preserving matrix approximation),
  vignette, per-channel histogram equalisation, Sobel edge magnitude,
  palette extraction with shares, saliency centroid and
  saliency-centred smart crop to aspect, border frame,
  warm/cool temperature tint.

Captions:

- WebVTT parse/format (NOTE/STYLE blocks, cue settings and markup
  tags handled) and ASS `Dialogue:` parse (override tags stripped).
- Editorial caption lint: double spaces, shouting, unbalanced
  brackets, over-long words, missing terminal punctuation, plus
  reading-speed and flash-cue checks against audience profiles
  (kids 12 chars/s, adult 20, fast-reader 25).
- Two-anchor linear drift fitting and application; proportional
  cue splitting by spoken weight.

Probe (`native_ops::probe_bytes`): header-only GIF, BMP, JPEG
(start-of-frame walk), WebP (VP8/VP8L/VP8X canvas), FLAC STREAMINFO
(rate/channels/duration), MP3 (ID3v2 skip + frame header) and OGG
(Vorbis/Opus identification). No codec decode; dimensions and stream
facts only, exactly like the existing WAV/PNG/PPM/MP4 probe.

### QC (`wave16::QC16_CATALOGUE`, 24 checks, native only)

`qc16_audio` (8: true-peak, loudness range, mono compatibility, band
balance, pitch, onset density, waveform peaks, sibilance band),
`qc16_image` (6: palette size/share, saliency, edges, saturation and
vignette invariants), `qc16_captions` (6: VTT round-trip, lint,
audience CPS, shouting, brackets, punctuation) and `qc16_recipe`
(4: output exists, engine labelled, measurements present, QC
attached). Wave-15 QC is unchanged at 76 checks; the total is 100.

### Recipes (+6, `recipes.rs` catalogue, runners in `wave16.rs`)

Native, each returning measurements plus merged wave-15 + wave-16 QC:

- `voice-polish` — high-pass, three-band EQ, de-ess, equal-power
  fades, true-peak-safe gain; reports pitch/onsets/band energies.
- `audio-master` — EQ, stereo width, gated-RMS target gain under a
  true-peak ceiling; loudness figures labelled estimates.
- `caption-repair` — parse SRT/WebVTT/ASS, lint, fix spacing and
  shouting, add terminal punctuation, split long cues, optional
  drift correction; writes repaired SRT + WebVTT.
- `poster-grade` — saliency smart-crop, histogram-equalise blend,
  saturation, warm tint, vignette, border; graded PNG + palette.

Render (real MP4 through the existing renderer, engines labelled):

- `podcast-clip-render` — podcast-clip template, `shorts-540`,
  `highlighter` karaoke captions burned in + soft track, deep-pad
  music ducked under speech.
- `language-lesson-render` — language-lesson template,
  `square-540`, `kids-bubble` captions, calm-pad music.

## Native vs engine (wave-16 additions)

| Operation | Native Rust | Engine |
|---|---|---|
| EQ, de-ess, width, fades, analysis (pitch/onsets/bands/peaks) | yes `wave16` | — |
| Image grade (saturation/hue/vignette/histeq/Sobel/palette/crop) | yes `wave16` | — |
| VTT/ASS parse, lint, drift fit, cue split | yes `wave16` | libass rasterises burned captions |
| Header probe (gif/bmp/jpeg/webp/flac/mp3/ogg) | yes `native_ops` | ffprobe used only to cross-check evidence |
| Templates/presets/styles metadata, gallery previews | yes | — |
| Video/audio encode, caption burn-in, soft mux | — | ffmpeg libx264/AAC/libass/mov_text |
| Speech synthesis | — | local TTS engine (flite here), labelled |
| Music bed | native synthesized chord pad, ducked natively | AAC encode in final mux |

Licence notes: no external code, fonts, music or assets adopted.
Biquad coefficients are the standard RBJ cookbook formulas computed
in our own code; caption reading-speed constants are generic industry
guidance values. Music beds remain original synthesized chord pads.

## Evidence

`evidence/wave16-studio/` (runner:
`crates/media/src/bin/wave16_studio_evidence.rs`):

- Four native recipes run end to end with QC attached
  (`*-result.json`), waveform peaks, header-probe results, and
  native previews for the six new templates.
- One real MP4, `wave16-podcast-clip.mp4`: podcast-clip template at
  `shorts-540`, highlighter karaoke captions burned in (verified by
  counting yellow caption pixels in the bottom band of an extracted
  frame — extraction is ffmpeg, the pixel check is native), soft
  subtitle track muxed, SRT/ASS sidecars, deep-pad music ducked
  under flite speech. The decoded audio track (ffmpeg decode, native
  measurement) proves speech+music are present and non-silent.
- Native MP4 probe cross-checked against ffprobe (duration and
  dimensions agree); merged render QC attached in
  `render-result.json`. See `evidence/wave16-studio/EVIDENCE.md` and
  `summary.json` for the measured numbers.

## Limits, honestly

- True-peak and loudness-range figures are approximations/estimates,
  not certified BS.1770/EBU R128 measurements.
- The de-esser is a simple dynamic high-band attenuator, not a
  look-ahead mastering processor; pitch estimation assumes one
  dominant voiced pitch and reports its confidence.
- Header probes read container facts only; they do not decode.
- Speech quality is whatever the local TTS engine produces (flite);
  no neural voice is bundled or claimed.
