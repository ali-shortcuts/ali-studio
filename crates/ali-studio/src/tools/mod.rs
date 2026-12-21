//! Ali Studio tools — caption / overlay / loudness / export.
//!
//! Moved in from `work/tools-ffmpeg-skill-2/` (Agent L, 2026-12-02) and
//! merged by Agent M. Each tool is a Rust driver over the matching
//! ffmpeg-skill Python script (MIT, v4.39.0, read-only clone), except
//! overlay text, which calls ffmpeg `drawtext` directly. No ffmpeg-skill
//! code was copied; the drivers only invoke the scripts as subprocesses.
//!
//! Layout decision (Agent M): the four drivers live under `tools/`
//! (flat would have put four more modules at the crate root next to
//! `driver_common` / `scene_detect` / `silence_trim`). They share the
//! crate's single `crate::driver_common` — L's copy of that file was
//! NOT moved in (it predates Agent K: its `to_video_error()` returns
//! a `String`, while the crate's returns `VideoError`).
//!
//! Limits, carried over from Agent L (see each module + DRIVERS.md):
//! * caption is SRT-only; `transcribe=true` is refused `unsupported`
//!   — no Whisper/Parakeet engine, dialogue is never invented.
//! * overlay is text-only; image/video PiP and chromakey are NOT
//!   implemented — the CLI refuses them as `unsupported`.
//! * export implements only reels / shorts / tiktok presets.
//! * the ffmpeg-skill directory is a configured path
//!   (`crate::ffmpeg_skill_dir()`, env `ALI_STUDIO_FFMPEG_SKILL_DIR`),
//!   never a hard-coded work-dir path.

pub mod caption;
pub mod export;
pub mod loudness;
pub mod overlay;
