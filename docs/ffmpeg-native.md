# FFmpeg-native layer (waves 17–18) — `crates/engines`

Ali's direction: FFmpeg's most-used capabilities coded natively
inside the tool, very powerful/deep, pattern-learned and
licence-mapped clean-room, no copied code. This lane implements
that in `unified-engines` only (plus this doc and evidence). No
GitHub/dist/main changes.

## Headline, honestly

A large native media layer now exists in Rust. The FFmpeg binary
remains only as a **labelled fallback** for work that is not
reimplemented — above all compressed-codec decode/encode
(H.264/HEVC/VP9/AV1/AAC/Opus/JPEG...). `native_media::route()`
decides per operation/format/codec, after a capability probe of
the detected build (version, build licence, `minterpolate` and
other filter/encoder presence). Native is preferred wherever it
exists; engine work is labelled `engine-driven (ffmpeg
subprocess, not native)`, and `UNPROVEN` when no ffmpeg exists.

## Native vs engine table

| Capability | Execution | Where / notes |
|---|---|---|
| Probe MP4/MOV, WebM/Matroska, WAV, MP3 (+ AVI/PNG/JPEG/GIF headers, SRT/VTT) | **native Rust** | `native_media::probe_media` — brands/DocType, streams, codec, size, rate/channels, language, duration, bitrate, ID3 metadata |
| Demux packets (offset/size/PTS/DTS/keyframe) MP4/MOV, WebM, MP3, WAV | **native Rust** | `native_media::demux`; MP4 sample tables (stts/ctts/stss/stsc/stsz/stco/co64, edit lists), EBML clusters incl. Xiph/fixed/EBML lacing, MP3 frame table |
| Mux/remux MP4/MOV (faststart) + WebM/Matroska | **native Rust** | `native_mp4::remux_mp4`, `native_webm::remux_webm`; codec payloads copied from the user's file, stsd/CodecPrivate preserved, edit list written for B-frame CTS |
| Trim (packet level) MP4/MOV, WebM, MP3, WAV, decoded frames | **native Rust** | video pre-rolls to the keyframe at/before start (packet trim cannot invent frames); MP3 frame-exact; frame trim exact |
| Concat MP4/MOV, WebM, MP3, WAV, decoded clips | **native Rust** | matching tracks required; mismatches refused with a pointer to engine re-encode |
| Filter-graph model (parse/validate/render/execute) | **native Rust** | `native_graph`; FFmpeg-style syntax incl. labels, expressions (`iw/2`), registry labels each node native vs engine, renders back to ffmpeg syntax for fallback |
| Video filters on decoded frames: scale/crop/pad/flip/transpose/rotate-90/format/fps/trim/setpts/eq/hue/negate/boxblur/gblur/unsharp/fade/drawbox/drawtext/vignette/overlay/xfade/hstack/vstack/concat/split/blend/reverse/thumbnail | **native Rust** | `native_frames` + `native_graph` execution |
| Frame interpolation (`minterpolate`-equivalent) | **native Rust** | `native_frames::interpolate_clip`: blend, duplicate, and block-matching motion-compensated synthesis (own algorithm; equivalent operation, not FFmpeg's code or a quality-parity claim) |
| Retime (`setpts`), fps conversion, scene cuts, best thumbnail | **native Rust** | `native_frames` |
| Subtitles: SRT/WebVTT parse/convert/shift/validate + burn-in | **native Rust** | `subtitles` + native 3×5 bitmap-font burn-in; styled ASS stays libass/engine |
| Audio mix/ducking/acrossfade/atempo (WSOLA)/echo/EQ (RBJ biquads)/pan/reverse/silence trim/RMS gain | **native Rust** | `native_audio` + `wav` on decoded PCM |
| Transcode to PNG/PPM sequence, raw RGB24, YUV420P, uncompressed AVI (DIB+PCM), PCM WAV | **native Rust** | `native_frames` / `wav`; targets needing no compressed codec |
| PNG decode/encode, PPM/BMP, WAV PCM, tone/spectrum | **native Rust** | earlier waves (`image`, `inflate`, `wav`) |
| Compressed codec decode/encode (H.264, HEVC, VP9, AV1, AAC, Opus, MP3 encode, JPEG/WebP) | engine-driven (ffmpeg) | not reimplemented; capability-probed fallback |
| LUFS loudnorm measurement/processing | engine-driven (ffmpeg) | linear-vs-dynamic decision is native |
| Wave-18 filters: curves (presets + r/g/b points), chromakey (alpha mask + composite), lut3d (.cube trilinear), hqdn3d + nlmeans denoise equivalents, deshake (translation trajectory), zscale subset (scale + Reinhard tonemap), dynaudnorm, afftdn (own-FFT spectral gate), rubberband subset (WSOLA tempo + pitch) | **native Rust equivalents** | `native_frames`/`native_audio` + graph execution; approximations labelled in registry notes (linear vs spline curves, trilinear vs tetrahedral LUT, translation-only deshake, no zimg primaries conversion) |
| Styled ASS burn-in, vidstab two-pass stabilisation, LUFS loudnorm | engine-driven (ffmpeg) | registry marks these engine-only; native execution refuses with a label |
| Fragmented MP4 (moof/mvex) demux | engine-driven (ffmpeg) | refused natively with a clear error |
| 3D rendering | engine-driven (blender) — UNPROVEN here | unchanged from earlier waves |

Filter registry counts and the full per-filter list are in
`native_graph::filter_registry()` and in the evidence JSON.

## Clean-room / licence map

Implemented from public format specifications and observed CLI
behaviour; **no FFmpeg source was copied or translated**
(`native_media::licence_map()`, also emitted by
`engines_probe --json`):

- ISO-BMFF box layout (ISO/IEC 14496-12) → `native_mp4`
- EBML RFC 8794 + Matroska/WebM element registry → `native_webm`
- RIFF/WAVE/AVI chunk layout → `wav`, AVI probe/mux
- MPEG-audio frame headers + ID3v2 layout → MP3 demux/trim/concat
  (no MP3 decoder implemented)
- PNG spec + RFC 1950/1951 → PNG codec / inflate (earlier waves)
- Filter names/graph syntax are an interface pattern; the filter
  math is our own. FFmpeg itself is LGPL/GPL per build —
  detection classifies the actual binary, and it is only ever a
  separate subprocess for codec work (no linking).
- Motion interpolation is textbook block-matching, own tuning.
- Codec payloads during remux/trim/concat are the user's own
  file bytes copied into a rebuilt container.

This is an engineering summary, not legal advice; bundling an
ffmpeg binary still follows `license.rs` rules.

## Engines API (what integration wires)

All entry points are in `unified-engines`; CLI/MCP wiring lives
outside this crate (integration lane), suggested mapping:

| Suggested CLI / MCP tool | Engines API |
|---|---|
| `media probe <file>` / `media_probe` | `native_media::probe_media` (fallback: `ffmpeg::probe` via `route`) |
| `media demux <file>` / `media_demux` | `native_media::demux` |
| `media remux|trim|concat` / `media_remux` etc. | `native_mp4::{remux,trim,concat}_mp4`, `native_webm::*`, `native_media::{mp3_trim,mp3_concat}` |
| `media filter --graph '<graph>'` / `media_filter_graph` | `native_graph::{parse_filter_graph, validate, execute_video_graph, execute_audio_graph}`; if `!graph.all_native()`, render `to_ffmpeg_string()` into the labelled ffmpeg plan |
| `media interpolate --fps 60` / `media_minterpolate` | `native_frames::interpolate_clip` (Motion default) |
| `media thumbnail|burn-subtitles` | `native_frames::{best_thumbnail,burn_subtitles}` |
| `media transcode --to png-seq|raw|yuv420p|avi|wav` | `native_frames::{encode_png_sequence,encode_raw_rgb24,encode_yuv420p,mux_avi}`, `wav::encode_wav_pcm16` |
| `media route ...` / capability report | `native_media::{route, ffmpeg_capabilities, licence_map}`, `capability_table`, `engines_probe --json` |

Decoded-frame boundary: to filter/interpolate a compressed
video today, frames come from the engine decode step (labelled)
or from native PNG/PPM/raw/YUV sources; results leave as native
PNG sequence/raw/YUV/AVI, or re-enter the engine encode step
(labelled). That boundary is explicit in `route()` decisions.

## Live proof (real media, this machine)

`cargo test -p unified-engines --test live_ffmpeg_native -- --ignored --nocapture`

Fixtures generated once with FFmpeg lavfi; every operation under
test is native; ffprobe/ffmpeg only referee validity.
Evidence: `evidence/wave17-ffmpeg-native/evidence.json` (+
`work/` outputs). Proven 2026-12-23, ffmpeg 9.1 (GPL build,
`minterpolate` present but not used for the native path):

- MP4 + MOV native probe/demux agrees with ffprobe (221 packets,
  avc1+mp4a, duration within 0.05 s)
- MP4 native remux / trim 1.0–2.5 s (→1.51 s) / concat (→3.02 s),
  all valid per ffprobe
- WebM (VP9+Opus) native probe/demux (161 packets), remux, trim,
  concat — valid per ffprobe
- MP3 native probe (ID3 title read), frame trim, concat — valid
- WAV native ducking (6.17 dB reduction) + audio graph
  `volume=-3dB,atempo=0.5` (2 s → 4.0 s) — valid
- Filter graph with labels/scale/overlay/xfade executes natively
- Motion interpolation 10→20 fps on real decoded frames
  (12 → 23 frames, PNG sequence written)
- Subtitle burn-in changes caption pixels; best-thumbnail PNG
  valid per ffprobe
- Native uncompressed AVI (rawvideo+PCM) and raw RGB24/YUV420P
  outputs decode in FFmpeg

Unit tests: `cargo test -p unified-engines` (see report for
counts). Unproven / not claimed: compressed-codec native
decode/encode, fragmented MP4, styled ASS, LUFS, interpolation
quality parity with FFmpeg's `minterpolate`, Windows paths.

## CLI / MCP surface (wave 17 wiring)

- CLI: `unified engines probe [--json]` (detection + 34-row
  capability table with counts) and
  `unified engines ffmpeg-native [--json]` (native vs engine rows
  and filter-registry split).
- MCP: `ffmpeg_native_status` (no arguments) alongside the existing
  `engines_status`, listed in every profile, strict arguments.

## Wave 18 filter conversion

Registry: **64 filters, 62 native (96.9%), 2 engine-only**
(`vidstabdetect`, `loudnorm`) — up from 52/64 native (81.3%) in
wave 17. Converted in wave 18 (10): `curves`, `chromakey`,
`lut3d`, `hqdn3d`, `nlmeans`, `deshake`, `zscale` (subset),
`dynaudnorm`, `afftdn`, `rubberband` (subset). Each executes
through `native_graph::apply_video_chain` / `apply_audio_chain`
and is unit-tested (`wave18_tests` in `native_graph.rs`:
registry split, preset/points curves, keying, denoise variance
reduction, identity LUT roundtrip, deshake crop, dynaudnorm
lift, afftdn finiteness, rubberband tempo/pitch duration).
Compressed-codec decode/encode (H.264/HEVC/VP9/AV1/AAC/Opus)
remains labelled ffmpeg engine work; no native codec claim is
made. Real-MP4 proof for the media lane is in
`evidence/wave18-media/` (see `docs/traceability-media.md`).

## Wave 20 filter conversion (64/64)

Registry: **64 filters, 64 native equivalents, 0 engine-only** —
wave 18's 62/64 plus the last two: `loudnorm` (native
BS.1770-style gated measure + peak-safe linear/dynamic gain in
`engines::wave20::loudnorm_native`; graph execution honours
`I/TP/LRA/linear` and second-pass `measured_*`; ffmpeg loudnorm
remains the labelled reference meter, exact R128 is not claimed)
and `vidstabdetect` (native block-matching translation
trajectory + smoothed correction transforms in
`engines::wave20::vidstab_detect`; graph node passes frames
through and writes transforms to `result=path` in our documented
text format, deliberately not vid.stab `.trf`; rotation/zoom/
rolling-shutter stay labelled engine work). Per Ali's wave-20
rule the GPL vid.stab code and exact loudnorm processing are
dropped-by-design, replaced by these compatible equivalents —
not deletion blockers. Compressed-codec decode/encode remains
labelled ffmpeg engine work. Evidence: `evidence/wave20-media/`.
