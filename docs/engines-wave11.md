# Engines wave 11 — FFmpeg + Blender integration (lane 17)

Status: v0.1, local only. New standalone crate `crates/engines`
(`unified-engines`), **not yet added to the workspace** — the
coordinator integrates it. English-only strings.

## The honest headline

FFmpeg and Blender are huge C/C++ engines. They are **not rewritten
in Rust**, and this lane does not claim otherwise. What is native
Rust is the pipeline around them; what is engine-driven is the media
work itself. Every job plan and capability row carries a label:

- `native Rust` — implemented in this crate;
- `engine-driven (ffmpeg/blender subprocess, not native)` — the
  binary does the work, Rust plans/supervises/parses;
- `UNPROVEN: <engine> not installed; plan/script only` — the plan or
  script can be produced and validated, but nothing has rendered.

Engines are only ever run as **separate subprocesses via argv**.
Nothing is linked (no libav*, no Blender C API), no engine source is
copied in. That is the licence-relevant boundary (see below).

## Native vs engine-driven

| Capability | Execution | Notes |
|---|---|---|
| Engine detection, version + capability probe | native Rust | Searches env override → `UNIFIED_ENGINES_DIR` → `<exe>/engines/` → PATH; parses `-version`, `-encoders`, `-filters`; classifies the FFmpeg build licence from its own `configuration:` line |
| Safe subprocess runner | native Rust | Argv only, never a shell; program-name validation; stdin `/dev/null`; environment allowlist (secrets do not leak into engines); timeout with kill+reap; bounded tail-kept stdout/stderr with truncation flags; progress parsing (ffmpeg `frame=/time=/speed=`, Blender `Fra:`/`Saved:`) |
| Job planning + parameter validation | native Rust | Typed builders reject bad dimensions/times/codecs/gains before any process starts; plans are serializable and reviewable (exact argv + aux files) |
| ffprobe JSON / loudnorm measurement parsing, linear-vs-dynamic decision | native Rust | Engine produces data; Rust parses and decides |
| Blender Python script generation + static validation | native Rust | User text embedded as JSON (`json.loads`), never interpolated into Python source; banned-construct scan; deterministic output |
| Media probing (ffprobe) | engine-driven | Container/stream parsing is ffprobe's |
| Transcode / scale / fps | engine-driven (ffmpeg) | libx264/libx265 need a GPL build; native `mpeg4` codec option exists for LGPL builds; capability-checked at plan time |
| Trim | engine-driven (ffmpeg) | Accurate = re-encode; copy mode labelled keyframe-approximate in the plan |
| Concat | engine-driven (ffmpeg) | Demuxer stream-copy; Rust writes the escaped list file; mismatched inputs fail in ffmpeg, not silently |
| Caption burn-in | engine-driven (ffmpeg) | Needs libass (`subtitles` filter) — checked at plan time; filter-graph escaping prevents path injection; plan notes burned captions cannot be switched off |
| Audio mix / ducking | engine-driven (ffmpeg) | `amix` fixed-gain mix; `sidechaincompress` voice-keyed ducking; filter graph generated natively |
| Thumbnail | engine-driven (ffmpeg) | Single frame JPEG/PNG |
| Loudness (loudnorm) | engine-driven (ffmpeg) | Two-pass: measure → native linear/dynamic decision → apply; output pinned to 48 kHz (loudnorm upsamples internally) |
| 3D scene / 3D title render | engine-driven (blender) — **UNPROVEN on this machine** | Blender is not installed here; script generated + validated + `py_compile` syntax-checked only |

## Detection on this machine (2026-12-22)

- `ffmpeg 9.1` at `/usr/bin/ffmpeg` (system PATH), **GPL build**
  (`--enable-gpl`, libx264/libx265/libass present; `subtitles`,
  `loudnorm`, `amix`, `sidechaincompress`, `drawtext` filters all
  probed present).
- `ffprobe 9.1` at `/usr/bin/ffprobe`, same build.
- `blender`: **NOT INSTALLED** — searched env override,
  `UNIFIED_ENGINES_DIR`, `<exe>/engines/`, PATH. Blender rendering
  is unproven here; everything Blender-side is plan/script only.

Full machine-readable report: `evidence/wave11-engines/detection.json`
(regenerate with `engines_probe --json`).

## Jobs proven live (generated media, ffprobe-verified)

`tests-live/wave11-engines/run.sh` → `evidence/wave11-engines/`:

- transcode 640x360 → 320x180 h264/aac, progress events parsed
  (frame/time/speed) via callback and collected outcome;
- accurate trim 4 s → 2.000 s; keyframe-copy trim → 2.067 s
  (approximation visible, as labelled);
- concat 2 s + 2 s → 4.023 s;
- caption burn-in (SRT via libass), burned frame bytes differ from
  plain frame;
- thumbnail 160x90 mjpeg;
- audio mix (mean −8.1 dB) and ducking (mean −14.0 dB — measurably
  ducked vs the same unducked mix);
- loudnorm two-pass: −46.75 LUFS → **−16.05 LUFS** (target −16,
  linear mode), re-measured after applying;
- Blender: script generated, statically validated, Python syntax
  proven via `python3 -m py_compile`; render **UNPROVEN** (absent).

Unit tests: 24 passed (injection resistance, timeout kill, bounded
output, progress parsing, licence classification, builder
validation, filter/concat escaping, hostile Blender title text
staying inert JSON, unproven plans refusing to execute).

## Licence notes (engineering summary, not legal advice)

- **FFmpeg**: LGPL-2.1-or-later for a plain build; GPL-2.0-or-later
  when built with `--enable-gpl` components (libx264, libx265, …);
  `--enable-nonfree` builds must not be redistributed. The licence
  is a property of the specific binary — detection classifies it.
  The build on this machine is GPL; that is fine for *using* a
  system ffmpeg as a subprocess. If bundling is ever wanted: prefer
  an LGPL build (no libx264 — the `mpeg4` codec path exists for
  this) with licence text + source offer, or a GPL build with full
  GPL compliance for that binary, kept in `engines/` as a clearly
  separate program. Never bundle a nonfree build.
- **Blender**: GPL-2.0-or-later. Used only as a separate headless
  subprocess (`blender -b --factory-startup -P script.py`). Do not
  bundle it into the installer without a deliberate GPL-compliance
  decision (it is also 300 MB+). Detect a user-installed Blender;
  when absent, offer the generated script + install guidance and
  label rendering unproven. Generated scripts are plain files the
  user can inspect.
- Subprocess-only use keeps the unified tool's own licence
  (MIT OR Apache-2.0) from being forced by engine copyleft,
  provided any bundled binary's own distribution rules are honoured.
  Confirm with a human before any public release that bundles an
  engine binary.

## Integration points for the coordinator

1. Add `crates/engines` to workspace members; the crate has its own
   `[workspace]` table to stay standalone until then — remove it on
   integration. Dependencies: `serde`, `serde_json` only (already
   workspace deps).
2. `DetectionReport::detect()` for a doctor/status surface;
   `capability_table(ffmpeg_present, blender_present)` for honest UI
   labels; `license::licence_notes()` for an about/licences screen.
3. Job builders in `ffmpeg.rs` / `blender.rs` return `JobPlan`
   (serializable: kind, execution label, steps, aux files, outputs,
   notes). `JobPlan::execute(progress_callback)` runs them;
   unproven plans refuse with `missing_tool`.
4. `crates/media/src/studio_render.rs` and `native.rs` currently
   shell out to ffmpeg ad-hoc; they can migrate onto
   `runner::run` + these builders later — not done in this lane
   (read-only there).
5. CLI surface suggestion: `engines probe|transcode|trim|concat|
   burn-captions|mix|duck|thumbnail|loudnorm|blender-title`, each
   printing the plan label before running. `engines_probe` binary
   in the crate is the probe prototype.
6. Bundled-engine layout if ever approved: `<exe>/engines/ffmpeg[.exe]`
   is already searched before PATH.

## Unproven / not done

- **Blender rendering entirely** (no binary on this machine):
  Eevee/Cycles availability, script behaviour inside real Blender
  (bpy API calls), animation output naming, Windows Blender paths.
  First step when Blender exists: run the live test — it already
  renders and probes automatically if blender is present.
- Windows engine detection/execution (`.exe` handling is coded but
  untested on Windows).
- Bundled-engine distribution (licence decision + packaging) —
  detection supports the layout, nothing is bundled.
- Hardware encoding (NVENC/QSV/VideoToolbox), HDR, subtitle styling
  beyond font size, concat with re-encode for mismatched inputs,
  Blender add-on/GPU render settings — not in this lane.
- Long-render cancellation UI: runner timeout exists; interactive
  cancel would need a shared kill handle (future work).
