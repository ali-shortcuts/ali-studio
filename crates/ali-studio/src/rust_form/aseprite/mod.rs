//! Aseprite wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port, clone, or importer
//! of Aseprite. Aseprite is proprietary (EULA, source-available):
//! no Aseprite code, text, or asset was copied, vendored, linked,
//! or re-licensed; no `.ase`/`.aseprite` reader or writer exists
//! here (read/write refused `Unsupported`); no Aseprite binary or
//! Lua script is run. Frames enter only as caller-supplied
//! exported PNGs.
//!
//! Shape modelled here:
//! - sprite clip (canvas, colour mode, palette iff Indexed ≤256,
//!   PNG frames with per-frame durations, tags, slices; linked
//!   cels as a shared image path) -> pure timing (`frame_at(t)`,
//!   tag playback forward/reverse/ping-pong) -> review gate
//!   (bar 8/10, max 3 rounds) -> export plan (reels/shorts/tiktok
//!   caps, 1080×1920, −14 LUFS, nearest-neighbour scaling note,
//!   ffmpeg command as data, never executed) -> deliver (verified
//!   only from a caller-supplied measured duration).
//!
//! Honest refusals (`Unsupported`, never faked): drawing /
//! dithering, onion-skin rendering, palette enforcement /
//! RGB→Indexed, `.ase`/`.aseprite` read/write, running the
//! Aseprite CLI/binary, Lua scripts, tilemap/tileset export, GIF
//! export, `transcribe` (no weights; a sprite has no audio).
//!
//! DEDUP at merge: the work dir's local `Error` / `ErrorKind` /
//! `Result` are dropped; the crate's single
//! `driver_common::DriverError` is used via `crate::rust_form::Result`
//! (`Cancelled` is a unit variant, so cancelled messages are not
//! preserved). The local review counter is dropped for the shared
//! `rust_form::ReviewGate` / `AxisScore` (see `workflow.rs`). The
//! local `ExportPreset` enum is dropped for the shared
//! `tools::export::Preset` via `lookup_preset` (merge checklist).

pub mod sprite;
pub mod workflow;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use sprite::{ColorMode, PlayDirection, Slice, SpriteClip, SpriteFrame, Tag};
use workflow::{State, Workflow};

pub use sprite::{
    draw as aseprite_draw, gif_export as aseprite_gif_export,
    onion_skin_render as aseprite_onion_skin_render,
    palette_enforce as aseprite_palette_enforce, read_ase as aseprite_read_ase,
    run_aseprite_cli, run_lua_script as aseprite_run_lua_script,
    tilemap_export as aseprite_tilemap_export, transcribe as aseprite_transcribe,
    write_ase as aseprite_write_ase, ColorMode as AeColorMode,
    PlayDirection as AePlayDirection, Slice as AeSlice, SpriteClip as AeSpriteClip,
    SpriteFrame as AeSpriteFrame, Tag as AeTag,
};
pub use workflow::{ExportPlan as AeExportPlan, State as AeState, Workflow as AeWorkflow};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_frame_duration_ms() -> u32 {
    100
}

/// One frame, as written in the CLI spec. `image` must be a
/// caller-supplied PNG; `.ase`/`.aseprite` is refused
/// `unsupported` (proprietary format, no reader).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AsepriteFrameSpec {
    pub image: String,
    #[serde(default = "default_frame_duration_ms")]
    pub duration_ms: u32,
}

/// One tag, as written in the CLI spec. `direction` is
/// `forward` | `reverse` | `ping_pong`; frames are 1-based,
/// inclusive.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AsepriteTagSpec {
    pub name: String,
    pub from_frame: u32,
    pub to_frame: u32,
    #[serde(default = "default_direction")]
    pub direction: String,
}

fn default_direction() -> String {
    "forward".to_string()
}

/// One slice, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AsepriteSliceSpec {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// One Aseprite sprite run: frames -> tags -> review -> export ->
/// deliver. `color_mode` is `rgb` | `grayscale` | `indexed`
/// (palette required iff indexed, 1..=256 `[r, g, b]` entries).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AsepriteRequest {
    pub name: String,
    pub width: u32,
    pub height: u32,
    #[serde(default = "default_color_mode")]
    pub color_mode: String,
    #[serde(default)]
    pub palette: Option<Vec<[u8; 3]>>,
    pub frames: Vec<AsepriteFrameSpec>,
    #[serde(default)]
    pub tags: Vec<AsepriteTagSpec>,
    #[serde(default)]
    pub slices: Vec<AsepriteSliceSpec>,
    /// Optional seek query: frame visible at this time (ms).
    #[serde(default)]
    pub frame_at_ms: Option<u64>,
    /// Review scores 0..=10 in order (pass needs >= 8, max 3 rounds).
    pub review_scores: Vec<u8>,
    /// Export preset: reels | shorts | tiktok.
    pub preset: String,
    /// Caller-measured export duration in ms (absent: not_measured).
    #[serde(default)]
    pub measured_ms: Option<u64>,

    /// Round 3 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` (animation stills) or
    /// `real_clips` (timeline ranges, with `real_transitions`)
    /// or a single `source_path` rendered whole.
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub real_frames: Vec<crate::rust_form::real_render::RealFrame>,
    #[serde(default)]
    pub real_clips: Vec<crate::rust_form::real_render::RealClip>,
    #[serde(default)]
    pub real_transitions: Vec<crate::rust_form::real_render::RealTransition>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub real_width: Option<u32>,
    #[serde(default)]
    pub real_height: Option<u32>,
    #[serde(default)]
    pub real_vertical: bool,
    #[serde(default)]
    pub real_effects: Vec<crate::rust_form::real_render::RealEffect>,
}

fn default_color_mode() -> String {
    "rgb".to_string()
}

/// One tag's playback, as reported (1-based frame order).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AsepriteTagResult {
    pub name: String,
    pub from_frame: u32,
    pub to_frame: u32,
    pub playback: Vec<u32>,
    pub duration_ms: u64,
}

/// The export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AsepriteExport {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub loudness_lufs: f64,
    pub duration_ms: u64,
    pub scaling: String,
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AsepriteResult {
    pub state: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub frames: usize,
    pub duration_ms: u64,
    pub fps: f64,
    /// 1-based frame visible at `frame_at_ms`, when queried.
    pub frame_at: Option<usize>,
    pub tags: Vec<AsepriteTagResult>,
    pub slices: usize,
    pub review_score: u8,
    pub review_rounds: u8,
    pub export: AsepriteExport,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_color_mode(mode: &str) -> Result<ColorMode> {
    match mode {
        "rgb" | "RGB" | "Rgb" => Ok(ColorMode::Rgb),
        "grayscale" | "greyscale" | "Grayscale" | "gray" => Ok(ColorMode::Grayscale),
        "indexed" | "Indexed" => Ok(ColorMode::Indexed),
        other => Err(DriverError::Input(format!(
            "unknown color_mode {other:?} (rgb | grayscale | indexed)"
        ))),
    }
}

fn parse_direction(direction: &str) -> Result<PlayDirection> {
    match direction {
        "forward" | "Forward" => Ok(PlayDirection::Forward),
        "reverse" | "Reverse" => Ok(PlayDirection::Reverse),
        "ping_pong" | "ping-pong" | "pingpong" | "PingPong" => Ok(PlayDirection::PingPong),
        other => Err(DriverError::Input(format!(
            "unknown tag direction {other:?} (forward | reverse | ping_pong)"
        ))),
    }
}

pub fn run_aseprite(mut req: AsepriteRequest) -> Result<AsepriteResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "aseprite", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    let mut tags = Vec::new();
    for spec in &req.tags {
        tags.push(Tag {
            name: spec.name.clone(),
            from_frame: spec.from_frame,
            to_frame: spec.to_frame,
            direction: parse_direction(&spec.direction)?,
        });
    }
    let clip = SpriteClip {
        name: req.name.clone(),
        width: req.width,
        height: req.height,
        color_mode: parse_color_mode(&req.color_mode)?,
        palette: req.palette.clone(),
        frames: req
            .frames
            .iter()
            .map(|f| SpriteFrame::new(f.image.clone(), f.duration_ms))
            .collect(),
        tags,
        slices: req
            .slices
            .iter()
            .map(|s| Slice {
                name: s.name.clone(),
                x: s.x,
                y: s.y,
                width: s.width,
                height: s.height,
            })
            .collect(),
    };
    // Validate (incl. the .ase/.aseprite refusal) before any query.
    clip.validate()?;
    let frame_at = match req.frame_at_ms {
        Some(t_ms) => Some(clip.frame_at(t_ms)? + 1),
        None => None,
    };
    let mut tag_results = Vec::new();
    for tag in &clip.tags {
        tag_results.push(AsepriteTagResult {
            name: tag.name.clone(),
            from_frame: tag.from_frame,
            to_frame: tag.to_frame,
            playback: clip.tag_playback(&tag.name)?,
            duration_ms: clip.tag_duration_ms(&tag.name)?,
        });
    }
    let frames = clip.frame_count();
    let duration_ms = clip.total_duration_ms();
    let fps = clip.fps();
    let slices = clip.slices.len();

    let mut workflow = Workflow::new();
    workflow.add_frames(clip)?;
    workflow.confirm_tags()?;
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "review_scores must contain at least one score".into(),
        ));
    }
    // Review scores in order until one passes; the 3rd failure
    // cancels (unit `Cancelled`), exhausting the list below the
    // bar is `Input`.
    let mut review_score = 0u8;
    let mut passed = false;
    for &score in &req.review_scores {
        if workflow.review(score)? {
            review_score = score;
            passed = true;
            break;
        }
        review_score = score;
    }
    if !passed {
        return Err(DriverError::Input(format!(
            "review {review_score}/10 below bar {REVIEW_BAR}/10 after {} round(s)",
            workflow.review_rounds()
        )));
    }
    let preset = lookup_preset(&req.preset)?;
    let plan = workflow.plan_export(preset)?;
    workflow.deliver(req.measured_ms)?;
    Ok(AsepriteResult {
        state: format!("{:?}", State::Delivered),
        name: req.name.clone(),
        width: req.width,
        height: req.height,
        frames,
        duration_ms,
        fps,
        frame_at,
        tags: tag_results,
        slices,
        review_score,
        review_rounds: workflow.review_rounds(),
        export: AsepriteExport {
            preset: plan.preset.name.to_string(),
            width: plan.width,
            height: plan.height,
            loudness_lufs: plan.loudness_lufs,
            duration_ms: plan.duration_ms,
            scaling: plan.scaling.to_string(),
            ffmpeg_command: plan.ffmpeg_command,
        },
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: hero sprite, idle
    /// ping-pong over all 4 frames, walk tag, hitbox slice,
    /// review 6 fails then 9 passes, reels plan, measured delivery.
    fn demo_request() -> AsepriteRequest {
        AsepriteRequest {
            name: "hero".to_string(),
            width: 32,
            height: 32,
            color_mode: "indexed".to_string(),
            palette: Some(vec![[0, 0, 0], [255, 255, 255], [255, 0, 0]]),
            frames: vec![
                AsepriteFrameSpec { image: "hero-0001.png".to_string(), duration_ms: 100 },
                AsepriteFrameSpec { image: "hero-0002.png".to_string(), duration_ms: 100 },
                AsepriteFrameSpec { image: "hero-0003.png".to_string(), duration_ms: 200 },
                AsepriteFrameSpec { image: "hero-0002.png".to_string(), duration_ms: 100 },
            ],
            tags: vec![
                AsepriteTagSpec {
                    name: "idle".to_string(),
                    from_frame: 1,
                    to_frame: 4,
                    direction: "ping_pong".to_string(),
                },
                AsepriteTagSpec {
                    name: "walk".to_string(),
                    from_frame: 2,
                    to_frame: 4,
                    direction: "forward".to_string(),
                },
            ],
            slices: vec![AsepriteSliceSpec {
                name: "hitbox".to_string(),
                x: 4,
                y: 4,
                width: 24,
                height: 28,
            }],
            frame_at_ms: Some(250),
            review_scores: vec![6, 9],
            preset: "reels".to_string(),
            measured_ms: Some(500),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn aseprite_demo_delivers() {
        let r = run_aseprite(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.frames, 4);
        assert_eq!(r.duration_ms, 500);
        assert!((r.fps - 8.0).abs() < 1e-9);
        assert_eq!(r.frame_at, Some(3));
        assert_eq!(r.tags[0].playback, vec![1, 2, 3, 4, 3, 2]);
        assert_eq!(r.tags[1].duration_ms, 400);
        assert_eq!(r.slices, 1);
        assert_eq!((r.review_score, r.review_rounds), (9, 2));
        assert_eq!(r.export.preset, "reels");
        assert_eq!((r.export.width, r.export.height), (1080, 1920));
        assert_eq!(r.export.scaling, "nearest-neighbour");
        assert!(r.export.ffmpeg_command.contains("flags=neighbor"));
    }

    #[test]
    fn aseprite_ase_frame_is_unsupported() {
        let mut req = demo_request();
        req.frames[0].image = "hero.aseprite".to_string();
        assert_eq!(run_aseprite(req).unwrap_err().mcp_kind(), "unsupported");
        let mut req = demo_request();
        req.frames[0].image = "hero.ase".to_string();
        assert_eq!(run_aseprite(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn aseprite_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_scores = vec![5];
        assert_eq!(run_aseprite(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn aseprite_review_third_failure_cancels() {
        let mut req = demo_request();
        req.review_scores = vec![5, 6, 7];
        assert_eq!(run_aseprite(req).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn aseprite_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_aseprite(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn aseprite_wrong_measurement_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = Some(5000);
        assert_eq!(run_aseprite(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn aseprite_unknown_preset_is_unsupported() {
        let mut req = demo_request();
        req.preset = "4k".to_string();
        assert_eq!(run_aseprite(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn aseprite_unknown_direction_and_mode_are_input() {
        let mut req = demo_request();
        req.tags[0].direction = "sideways".to_string();
        assert_eq!(run_aseprite(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request();
        req.color_mode = "cmyk".to_string();
        assert_eq!(run_aseprite(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn aseprite_refusals_stay_unsupported() {
        assert_eq!(sprite::read_ase().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(sprite::write_ase().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(sprite::run_aseprite_cli().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(sprite::transcribe().unwrap_err().mcp_kind(), "unsupported");
    }
}
