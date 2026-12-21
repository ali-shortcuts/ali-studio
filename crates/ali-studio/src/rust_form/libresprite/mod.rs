//! LibreSprite wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port, clone, or importer
//! of LibreSprite (LibreSprite/LibreSprite, GPL-2.0-only,
//! reference only). No LibreSprite code, text, asset, or
//! file-format parser was copied or consulted, and this module
//! must never be labelled a port. In particular there is NO
//! `.ase`/`.aseprite` reader or writer: `.ase` import/export is
//! refused, and a `.ase`/`.aseprite` cel path is refused
//! `Unsupported`.
//!
//! Shape modelled here:
//! - canvas (W x H, colour mode) + layers bottom->top
//!   (visible/opacity/blend, one cel slot per frame, `None` =
//!   transparent empty cell; cels are caller-supplied stills
//!   that must exist on disk) + frames with per-frame
//!   `duration_ms` (variable durations are the timeline;
//!   boundaries at cumulative sums, never an fps grid —
//!   `fps_hint` is a preview hint only) + frame tags (named,
//!   sorted, non-overlapping; forward/reverse/ping-pong, pure
//!   function of time) + palette as data (never applied);
//! - workflow Empty -> CanvasSet -> LayersAdded -> Timed ->
//!   Reviewed (shared gate, bar 8/10, max 3 rounds, 3rd failure
//!   -> `Cancelled`) -> ExportPlanned (reels/shorts/tiktok via
//!   `lookup_preset`, caller-chosen integer upscale recorded,
//!   Lane A ffmpeg command as data, optional sprite-sheet plan
//!   as data) -> Delivered (measured duration only, +-150 ms,
//!   else `NotMeasured`/`Input`).
//!
//! Honest refusals (`Unsupported`, never faked): rendering,
//! `.ase`/`.aseprite` import/export, drawing/editing pixels,
//! onion-skin rendering (authoring data only), sprite-sheet
//! import, scripting, and `transcribe`.
//!
//! DEDUP at merge (see submodule docs): local
//! `SpriteError`/`ErrorKind` dropped for the single
//! `DriverError` (String variants, `Cancelled` unit) via
//! `crate::rust_form::Result`; local review counter dropped for
//! the shared `ReviewGate`/`AxisScore`; local `ExportPreset`
//! dropped — reels/shorts/tiktok resolve via
//! `tools::export::lookup_preset` (unknown preset stays
//! `Unsupported`, as in the work dir).

pub mod export;
pub mod project;
pub mod tags;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use project::{
    BlendMode, Canvas, Cel, ColourMode, Frame, Layer, Palette, SpriteProject, State, Workflow,
};
use tags::{AniDir, FrameTag};

pub use export::{ExportPlan as LibreSpriteExportPlan, SpriteSheetPlan as LibreSpriteSheetPlan};
pub use project::{
    draw_pixels, export_ase, import_ase, import_sprite_sheet, render, render_onion_skin,
    run_script, transcribe, BlendMode as LibreSpriteBlendMode, Canvas as LibreSpriteCanvas,
    Cel as LibreSpriteCel, ColourMode as LibreSpriteColourMode, Frame as LibreSpriteFrame,
    Layer as LibreSpriteLayer, Palette as LibreSpritePalette, SpriteProject as LibreSpriteProject,
    State as LibreSpriteState, VisibleCel as LibreSpriteVisibleCel,
    Workflow as LibreSpriteWorkflow,
};
pub use tags::{AniDir as LibreSpriteAniDir, FrameTag as LibreSpriteFrameTag};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_colour_mode() -> String {
    "rgb".to_string()
}
fn default_fps_hint() -> u32 {
    12
}
fn default_true() -> bool {
    true
}
fn default_opacity() -> f32 {
    1.0
}
fn default_blend() -> String {
    "normal".to_string()
}
fn default_direction() -> String {
    "forward".to_string()
}
fn default_upscale() -> u32 {
    1
}

/// One layer, as written in the CLI spec. Layers are ordered
/// bottom -> top in request order. `cels` holds one slot per
/// frame: a caller-supplied still path, or `null` for a
/// transparent empty cell. A `.ase`/`.aseprite` path is refused
/// `unsupported`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibreSpriteLayerSpec {
    pub name: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    /// `normal` | `multiply` | `screen` | `overlay` | `darken` | `lighten`.
    #[serde(default = "default_blend")]
    pub blend: String,
    #[serde(default)]
    pub cels: Vec<Option<String>>,
}

/// One frame tag, as written in the CLI spec. Tags must be
/// sorted by `from_frame` and non-overlapping.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibreSpriteTagSpec {
    pub name: String,
    pub from_frame: usize,
    pub to_frame: usize,
    /// `forward` | `reverse` | `ping-pong`.
    #[serde(default = "default_direction")]
    pub direction: String,
    /// Absent = play once; otherwise the total cycle count (>= 1).
    #[serde(default)]
    pub loops: Option<u32>,
}

/// One tag sample: which frame tag `tag` shows at elapsed `ms`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibreSpriteTagSampleSpec {
    pub tag: String,
    pub ms: u64,
}

/// One LibreSprite project run: canvas -> layers -> timing ->
/// review -> export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibreSpriteRequest {
    pub name: String,
    pub canvas_width: u32,
    pub canvas_height: u32,
    /// `rgb` | `indexed` | `grayscale`.
    #[serde(default = "default_colour_mode")]
    pub colour_mode: String,
    /// Preview hint only (1..=120); per-frame durations rule.
    #[serde(default = "default_fps_hint")]
    pub fps_hint: u32,
    /// Per-frame durations in ms, each >= 1. Their sum is the
    /// sprite duration; boundaries sit at cumulative sums.
    pub frames_ms: Vec<u32>,
    pub layers: Vec<LibreSpriteLayerSpec>,
    #[serde(default)]
    pub tags: Vec<LibreSpriteTagSpec>,
    /// Palette colours (`#RRGGBB`, at most 256), stored as data.
    /// Empty = no palette.
    #[serde(default)]
    pub palette: Vec<String>,
    /// Milliseconds to sample `frame_at` / visible-cel count at.
    #[serde(default)]
    pub sample_ms: Vec<u64>,
    #[serde(default)]
    pub tag_samples: Vec<LibreSpriteTagSampleSpec>,
    /// Review score 0..=10 (pass needs >= 8).
    pub review_score: u8,
    /// Export preset: reels | shorts | tiktok.
    pub preset: String,
    /// Caller-chosen integer upscale, recorded in the plan.
    #[serde(default = "default_upscale")]
    pub upscale: u32,
    /// Sprite-sheet columns for the sheet plan, when wanted.
    #[serde(default)]
    pub sheet_columns: Option<usize>,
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

/// One `frame_at` sample, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibreSpriteFrameSample {
    pub ms: u64,
    pub frame: usize,
    pub visible_cels: usize,
}

/// One tag sample, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibreSpriteTagSample {
    pub tag: String,
    pub ms: u64,
    pub frame: usize,
}

/// The export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibreSpriteExport {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub upscale: u32,
    pub ffmpeg_command: String,
}

/// The sprite-sheet plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibreSpriteSheet {
    pub columns: usize,
    pub rows: usize,
    pub sheet_width: u32,
    pub sheet_height: u32,
    pub data_file: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibreSpriteResult {
    pub name: String,
    pub state: String,
    pub duration_ms: u64,
    pub frames: usize,
    pub layers: usize,
    pub tags: usize,
    pub palette_colours: usize,
    pub review_score: u8,
    pub review_rounds: u8,
    pub frame_samples: Vec<LibreSpriteFrameSample>,
    pub tag_samples: Vec<LibreSpriteTagSample>,
    pub export: LibreSpriteExport,
    pub sheet: Option<LibreSpriteSheet>,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_libresprite(mut req: LibreSpriteRequest) -> Result<LibreSpriteResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "libresprite", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    if req.name.trim().is_empty() {
        return Err(DriverError::Input(
            "project name must not be empty".to_string(),
        ));
    }
    let mut layers = Vec::new();
    for spec in &req.layers {
        layers.push(Layer {
            name: spec.name.clone(),
            visible: spec.visible,
            opacity: spec.opacity,
            blend: BlendMode::parse(&spec.blend)?,
            cels: spec
                .cels
                .iter()
                .map(|c| c.as_ref().map(|image| Cel::new(image.clone())))
                .collect(),
        });
    }
    let mut tags = Vec::new();
    for spec in &req.tags {
        tags.push(FrameTag {
            name: spec.name.clone(),
            from_frame: spec.from_frame,
            to_frame: spec.to_frame,
            direction: AniDir::parse(&spec.direction)?,
            loops: spec.loops,
        });
    }
    let project = SpriteProject {
        canvas: Canvas {
            width: req.canvas_width,
            height: req.canvas_height,
            colour_mode: ColourMode::parse(&req.colour_mode)?,
        },
        fps_hint: req.fps_hint,
        layers,
        frames: req
            .frames_ms
            .iter()
            .map(|&duration_ms| Frame { duration_ms })
            .collect(),
        tags,
        palette: if req.palette.is_empty() {
            None
        } else {
            Some(Palette {
                colours: req.palette.clone(),
            })
        },
    };
    let frames = project.frames.len();
    let layer_count = project.layers.len();
    let tag_count = project.tags.len();
    let palette_colours = project
        .palette
        .as_ref()
        .map(|p| p.colours.len())
        .unwrap_or(0);

    let mut workflow = Workflow::new();
    workflow.set_canvas(project)?;
    workflow.add_layers()?;
    // Validates the project (incl. the .ase refusal) and that
    // every cel image exists on disk.
    workflow.time_frames()?;

    let project = workflow.project().expect("canvas set");
    let duration_ms = project.total_duration_ms();
    let mut frame_samples = Vec::new();
    for &ms in &req.sample_ms {
        let frame = project.frame_at(ms)?;
        frame_samples.push(LibreSpriteFrameSample {
            ms,
            frame,
            visible_cels: project.frame_state(frame)?.len(),
        });
    }
    let mut tag_samples = Vec::new();
    for spec in &req.tag_samples {
        let tag = project.tag(&spec.tag)?.clone();
        tag_samples.push(LibreSpriteTagSample {
            tag: spec.tag.clone(),
            ms: spec.ms,
            frame: project.tag_frame_at(&tag, spec.ms)?,
        });
    }
    let sheet = match req.sheet_columns {
        Some(columns) => {
            let plan = project.sprite_sheet_plan(columns)?;
            Some(LibreSpriteSheet {
                columns: plan.columns,
                rows: plan.rows,
                sheet_width: plan.sheet_width,
                sheet_height: plan.sheet_height,
                data_file: plan.data_file,
            })
        }
        None => None,
    };

    workflow.review(req.review_score)?;
    let preset = lookup_preset(&req.preset)?;
    let plan = workflow.plan_export(preset, req.upscale)?;
    workflow.deliver(req.measured_ms)?;
    Ok(LibreSpriteResult {
        name: req.name,
        state: format!("{:?}", State::Delivered),
        duration_ms,
        frames,
        layers: layer_count,
        tags: tag_count,
        palette_colours,
        review_score: req.review_score,
        review_rounds: workflow.review_rounds,
        frame_samples,
        tag_samples,
        export: LibreSpriteExport {
            preset: plan.preset.name.to_string(),
            width: plan.width,
            height: plan.height,
            duration_ms: plan.duration_ms,
            upscale: plan.upscale,
            ffmpeg_command: plan.ffmpeg_command,
        },
        sheet,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: 4 frames with variable
    /// durations (100+500+100+200 = 900 ms), a visible body layer
    /// with one empty cell, an invisible shadow layer, idle/walk
    /// tags, and a 2-colour palette. Cel stills are real temp
    /// files because timing validates that they exist.
    fn demo_request(tag: &str) -> LibreSpriteRequest {
        let dir = std::env::temp_dir().join(format!(
            "libresprite-wrapper-test-{}-{tag}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let still = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, b"caller-supplied still").unwrap();
            Some(path.to_string_lossy().into_owned())
        };
        LibreSpriteRequest {
            name: "libresprite-demo".to_string(),
            canvas_width: 32,
            canvas_height: 32,
            colour_mode: "indexed".to_string(),
            fps_hint: 12,
            frames_ms: vec![100, 500, 100, 200],
            layers: vec![
                LibreSpriteLayerSpec {
                    name: "body".to_string(),
                    visible: true,
                    opacity: 1.0,
                    blend: "normal".to_string(),
                    cels: vec![
                        still("body0.png"),
                        still("body1.png"),
                        still("body2.png"),
                        None,
                    ],
                },
                LibreSpriteLayerSpec {
                    name: "shadow".to_string(),
                    visible: false,
                    opacity: 0.5,
                    blend: "multiply".to_string(),
                    cels: vec![still("shadow0.png"), None, None, None],
                },
            ],
            tags: vec![
                LibreSpriteTagSpec {
                    name: "idle".to_string(),
                    from_frame: 0,
                    to_frame: 1,
                    direction: "forward".to_string(),
                    loops: Some(2),
                },
                LibreSpriteTagSpec {
                    name: "walk".to_string(),
                    from_frame: 2,
                    to_frame: 3,
                    direction: "ping-pong".to_string(),
                    loops: None,
                },
            ],
            palette: vec!["#000000".to_string(), "#FFCC00".to_string()],
            sample_ms: vec![0, 99, 100, 599, 600, 899],
            tag_samples: vec![
                LibreSpriteTagSampleSpec {
                    tag: "idle".to_string(),
                    ms: 600,
                },
                LibreSpriteTagSampleSpec {
                    tag: "walk".to_string(),
                    ms: 100,
                },
            ],
            review_score: 9,
            preset: "reels".to_string(),
            upscale: 4,
            sheet_columns: Some(2),
            measured_ms: Some(950),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn libresprite_demo_delivers() {
        let r = run_libresprite(demo_request("demo")).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.duration_ms, 900);
        assert_eq!(
            (r.frames, r.layers, r.tags, r.palette_colours),
            (4, 2, 2, 2)
        );
        // Cumulative-ms boundaries: the 500 ms hold is frame 1.
        let sampled: Vec<usize> = r.frame_samples.iter().map(|s| s.frame).collect();
        assert_eq!(sampled, vec![0, 0, 1, 1, 2, 3]);
        assert_eq!(r.frame_samples[0].visible_cels, 1); // shadow invisible
        assert_eq!(r.frame_samples[5].visible_cels, 0); // empty cell
        assert_eq!(r.tag_samples[0].frame, 0); // idle second loop
        assert_eq!(r.tag_samples[1].frame, 3); // walk at 100 ms
        assert_eq!(r.export.preset, "reels");
        assert_eq!((r.export.width, r.export.height), (1080, 1920));
        assert_eq!(r.export.duration_ms, 900);
        assert_eq!(r.export.upscale, 4);
        assert!(r.export.ffmpeg_command.contains("flags=neighbor"));
        let sheet = r.sheet.unwrap();
        assert_eq!((sheet.columns, sheet.rows), (2, 2));
        assert_eq!((sheet.sheet_width, sheet.sheet_height), (64, 64));
    }

    #[test]
    fn libresprite_ase_cel_is_unsupported() {
        let mut req = demo_request("ase");
        req.layers[0].cels[0] = Some("hero.ase".to_string());
        let err = run_libresprite(req).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert!(err.message().contains(".ase"));
    }

    #[test]
    fn libresprite_review_below_bar_blocks_delivery() {
        let mut req = demo_request("review");
        req.review_score = 5;
        assert_eq!(run_libresprite(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn libresprite_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request("unmeasured");
        req.measured_ms = None;
        assert_eq!(run_libresprite(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn libresprite_wrong_measurement_fails_delivery() {
        let mut req = demo_request("wrong-measure");
        req.measured_ms = Some(5000);
        assert_eq!(run_libresprite(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn libresprite_unknown_preset_is_unsupported() {
        let mut req = demo_request("preset");
        req.preset = "prores".to_string();
        assert_eq!(run_libresprite(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn libresprite_unknown_blend_colour_direction_are_input() {
        let mut req = demo_request("blend");
        req.layers[0].blend = "vivid".to_string();
        assert_eq!(run_libresprite(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request("colour");
        req.colour_mode = "cmyk".to_string();
        assert_eq!(run_libresprite(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request("direction");
        req.tags[0].direction = "sideways".to_string();
        assert_eq!(run_libresprite(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn libresprite_ase_and_transcribe_stay_refused() {
        assert_eq!(import_ase().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(export_ase().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(render().unwrap_err().mcp_kind(), "unsupported");
    }
}
