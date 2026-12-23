# Skills + engines native conversion wave 16 (lane A)

Local only, v0.1, no GitHub. Owned scope: `crates/skills/**`,
`crates/engines/**`, this document. English-only shipped
surfaces (Persian only as external data, none added here).
Native Rust only, no wrappers around external editors; engines
stay labelled; clean-room format authoring; monitor events
carry operation codes only, no secrets.

## Counts: before / after, and how counted

Skills counted by `Registry::count_report()` over
`seed::default_registry()` (no adapters bound), printed by
`cargo run -p unified-skills --bin skills-count -- --json`.
`tested` means this crate's suite executes the skill with its
canonical `example_input`. Engine-driven seeds are never
counted as tested here.

| measure | wave 15 | wave 16 | change |
|---|---:|---:|---:|
| total skills | 12,202 | 12,227 | +25 |
| native (coded in Rust, runs standalone) | 12,129 | 12,194 | +65 |
| engine-driven (routed to another section) | 73 | 33 | -40 |
| executable, no adapters bound | 12,129 | 12,194 | +65 |
| descriptor-only, no adapters bound | 73 | 33 | -40 |
| tested by this crate's suite | 12,129 | 12,194 | +65 |
| hand-written native | 358 | 423 | +65 (40 converted + 25 new) |
| templated variants | 11,771 | 11,771 | 0 (none added this wave) |

Remaining engine-driven by engine: ali-studio 22,
unified-media 1 (ingest), gateway 2, website 3, telegram 2,
news 1, scanner 1, core 1. These need decoding/rendering,
speech recognition/TTS, external editors, browser/network,
accounts or stored state; converting them would be faking, so
they stay honestly labelled and refuse descriptor-only until
the coordinator binds an adapter.

Engines counted by `unified_engines::inventory::counts`
(capability-table rows, ffmpeg present / blender absent):
native rows 13 -> 16 (+3 timeline rows), FFmpeg engine-driven
rows 8 (unchanged), Blender row 1 engine-absent-unproven
(unchanged; no blender binary on this machine, rendering
unproven). Known engines inventoried 10 (incl. licence-gated Remotion, never invoked), used by the crate 3
(ffmpeg, ffprobe, blender - subprocess only, never linked).

## Converted engine-driven -> native (40)

Conversion rule (unchanged from waves 12-15): only the honest
pure-function core over caller-supplied data is converted.
Converted skills keep their id and `args` -> `result` shape,
carry the `converted-native` tag, state the remaining engine
step in the descriptor, and return `rendered: false` (and
`launched: false` for editor authoring). No result claims a
frame was decoded, an editor opened the document, or a file
was written.

- Core-engine / speech planning and analysis (8): `media.cut`
  (EDL), `media.concat` (codec/stream-copy check + concat
  list), `media.caption` (SRT/WebVTT parse/shift/validate via
  native subtitles; burn-in stays libass), `media.overlay`
  (layout + SVG), `media.loudness` (gain decision from
  supplied measurements), `media.export` (preset/bitrate
  estimate, labelled heuristic), `media.scene-detect` (over
  supplied frame scores), `media.silence-trim` (over supplied
  levels/silences).
- Editing-pipeline selection/planning (8): `media.herk-edit`,
  `media.yap-studio`, `media.vedit-edit`, `media.explainroo`,
  `media.makemyclip`, `media.hypit-clone`, `media.baocut`
  (filler-word cuts over supplied word timings),
  `media.pireel`. Each states its selection rule; none
  transcribes, decodes or renders.
- Editor-interop document authoring (12):
  `media.resolve-adapter` (FCPXML+EDL), `media.opentake`
  (OTIO JSON), `media.shotcut` / `media.kdenlive` /
  `media.flowblade` (MLT XML), `media.olive`,
  `media.natron` (node graph), `media.blender-vse`
  (generated Python, strings JSON-encoded; running/rendering
  is Blender's), `media.obs` (scene collection),
  `media.openshot`, `media.pitivi`, `media.opencut`.
  Documents are authored from supplied clip lists; no editor
  is launched and acceptance by the real editor is unproven.
- Animation authoring math (8): `media.grease-pencil`
  (stroke timing), `media.krita-animation` /
  `media.opentoonz` / `media.pencil2d` (exposure sheets),
  `media.synfig` / `media.glaxnimate` (eased tween
  sampling), `media.aseprite` / `media.piskel`
  (sprite-sheet layout).
- Effects / media-management (4): `media.diffusion-editor`
  (plan only, `generated: false`), `media.capture` (data-rate
  /storage plan, `recorded: false`), `media.repair`
  (diagnosis from supplied probe facts, `repaired: false`),
  `media.virtual-bg` (chroma-key colour math).

## New hand-written native skills (25)

`text.levenshtein-distance`, `text.word-frequency`,
`text.initials-extract`, `data.csv-parse`,
`data.base64-codec`, `finance.compound-interest`,
`finance.loan-payment`, `finance.discount-price`,
`finance.vat-calculate`, `geo.haversine-distance`,
`geo.bearing-between`, `geo.coordinate-format`,
`time.date-add-days`, `color.hex-rgb-convert`,
`color.contrast-ratio`, `image.palette-svg`,
`video.aspect-ratio-fit`, `video.storage-estimate`,
`timing.frame-count`, `audio.bpm-to-ms`,
`code.semver-compare`, `code.cron-next`,
`stats.zscore-normalize`, `stats.linear-regression`,
`science.unit-convert`. All wired in the registry
(`depth16::wave16_skills`) with example inputs executed by
the suite and known-answer spot checks in
`crates/skills/tests/wave16.rs`.

## Engines: native timeline slice

New `crates/engines/src/timeline.rs`: clip validation and
timeline offsets; CMX3600 EDL, OTIO-shaped JSON, MLT XML,
FCPXML, OBS scene-collection JSON and Blender VSE script
authoring (public format shapes, implemented from scratch,
XML/JSON escaping); interval merge/complement; scene
detection over supplied scores; silence spans over supplied
levels; loudness gain decision; easing/keyframe sampling;
exposure sheets; sprite-sheet layout. Capability table gains
3 native rows; conversion roadmap gains a done-native entry.
FFmpeg (transcode/filter/mix/loudnorm/thumbnail/burn-in) and
Blender (3D rendering) rows are unchanged and labelled.

## Tests

- `cargo test -p unified-engines` (CARGO_BUILD_JOBS=2):
  unit + integration green, including new
  `crates/engines/tests/wave16.rs` count/timeline proof;
  2 live-ffmpeg tests remain `#[ignore]`d by design.
- `cargo test -p unified-skills` (CARGO_BUILD_JOBS=2):
  registry + wave12-16 suites green, including every tested
  skill executed on its example input (12,194 skills) and
  the wave-16 conversion/hand-written spot checks.
- Live sample: `skills-count --json` prints the table above;
  converted skills execute standalone with no adapters.

Exact test totals are in the lane report; this document does
not invent numbers beyond the count tables above.

## Unproven / limits

- Interchange documents are authored to public format shapes
  but not yet opened in real Resolve/Shotcut/Kdenlive/OBS/
  Blender etc.; editor acceptance is unproven.
- Scene/silence/loudness conversions analyse supplied
  measurements; producing those measurements from real media
  stays engine work.
- Blender rendering remains unproven (no blender binary);
  FFmpeg paths unchanged from wave 15.
- No GitHub, dist or other-crate changes in this lane.
