# unified-engines (v0.1, wave 11 lane 17; waves 12-13 native slice; wave 15 inventory)

Native Rust pipeline driving detected/bundled **FFmpeg** and
**Blender** engines as subprocesses. The engines are not rewritten
in Rust and nothing is linked — see `docs/engines-wave11.md` in the
project root for the honest native vs engine-driven table, licence
notes, live proof and integration points.

Wave 12 adds a native slice: uncompressed WAV audio (`src/wav.rs`)
and PPM/BMP still images (`src/image.rs`) are processed in Rust
with stated format limits; compressed formats, LUFS loudness,
JPEG/WebP and all video/3D work stay engine-driven
(FFmpeg/Blender subprocesses, labelled honestly). Wave 13 adds
native PNG encoding, histogram/palette, tone synthesis and
spectrum peaks.

Wave 15 (this lane):

- **Native PNG decoding** (`image::parse_png` + `src/inflate.rs`,
  own DEFLATE/zlib inflate): non-interlaced, 8/16-bit,
  grey/RGB/palette/grey+alpha/RGBA, all row filters, CRC-checked,
  alpha dropped. Adam7 and sub-8-bit depths stay engine-driven.
- **Native subtitles** (`src/subtitles.rs`): SRT/WebVTT parse,
  convert, shift, validate, plain-text. Burn-in stays FFmpeg/libass.
- **Native container probe subset** (`src/container.rs`):
  MP4/MOV brands, duration, track kind/size/codec fourcc,
  faststart; PNG/JPEG/GIF header dimensions. Full probing stays
  ffprobe.
- **Engine inventory + bundling audit + conversion roadmap**
  (`src/inventory.rs`): 10 known media engines inventoried
  (FFmpeg, ffprobe, Blender, ImageMagick, SoX, Ghostscript,
  ExifTool, MKVToolNix, HandBrake CLI, licence-gated Remotion),
  only the first three used
  by this crate; a bundle is claimed only when binaries are really
  present, with a warning when licence text is missing; roadmap
  marks each capability done-native / feasible / hard /
  not-feasible (H.264-class codecs and 3D rendering stay engine).
- Counts on this machine (FFmpeg present, Blender absent):
  25 capability rows = 16 native + 8 engine-driven + 1 unproven
  (Blender 3D rendering). Roadmap: 5 done-native, 4 feasible,
  5 hard, 3 not-feasible.

```bash
export PATH="$HOME/.cargo/bin:$PATH"
CARGO_BUILD_JOBS=2 cargo test --lib          # 41 unit tests
cargo run --bin engines_probe -- --json      # detection + labels + licences + inventory + roadmap + counts
cargo test --test live_wave15 -- --ignored --nocapture   # native vs real FFmpeg cross-check
bash ../../tests-live/wave11-engines/run.sh  # live proof + evidence
```

Blender is not installed on the build machine: 3D rendering is
labelled UNPROVEN (generated/validated script only) until a real
Blender binary is detected and a render is proven.
