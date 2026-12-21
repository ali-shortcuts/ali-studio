//! Blender Grease Pencil wrapper (merge round 13).
//!
//! Rust-form workflow shape only — NOT a port of Blender's code
//! (Blender/Grease Pencil is GPL-3.0-or-later, reference only). No
//! Blender code, documentation text, or asset was copied, vendored,
//! installed, or run. The public workflow shape is re-expressed as
//! data: layers -> keyframes -> drawings of strokes, evaluated by
//! `frame_state(frame)`, a pure function of frame (Lane A seek
//! contract; hold, never interpolated).
//!
//! Shape modelled here:
//! - project (canvas, fps, frame range, layer stack, materials,
//!   onion skin) -> optional reference guide (caller-supplied path,
//!   never fetched) -> drawn -> keyframed (>= 2 keyframes on one
//!   layer) -> review gate (bar 8/10, max 3 rounds, 3rd failure
//!   cancels) -> export plan (reels/shorts/tiktok caps, 1080x1920,
//!   -14 LUFS, ffmpeg command as data, never executed) -> deliver
//!   (verified only from a caller-supplied measured duration).
//!
//! DEDUP at merge: the work dir's `GpError` / `GpErrorKind` were
//! dropped for the crate's single `driver_common::DriverError` and
//! `rust_form::Result` (`Cancelled` is a unit variant, so a
//! cancelled message is not preserved). The work dir's local
//! review-round counter was dropped for the shared
//! `rust_form::ReviewGate` / `AxisScore` (score 0 -> axis 1). The
//! work dir's `ExportPreset` was dropped for the crate's single
//! `tools::export::Preset` (`lookup_preset`; reels 90 s / shorts
//! 180 s / tiktok 600 s). `GpProject` / `GpLayer` / `GpStroke` and
//! friends stay module-local: they are Grease Pencil's own
//! command-model shapes, with no shared-type equivalent.
//!
//! Honest refusals (`Unsupported`, never faked): rendering a
//! Grease Pencil project (no Blender, no stroke rasteriser — a
//! user-rendered MP4 enters Ali Studio as ordinary media),
//! `.blend` import/export, interpolate / stroke morphing,
//! modifiers, gradient/texture fills at frame evaluation (solid
//! only), and `transcribe` (no weights).

pub mod project;
pub mod workflow;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use workflow::Stage;

pub use project::{
    apply_modifier, export_blend, frame_state, import_blend, interpolate, on_frame_boundary,
    render, transcribe, validate, FillStyle, FrameState, GpDrawing, GpLayer, GpMaterial, GpPoint,
    GpProject, GpStroke, OnionSkin, ResolvedStroke, Rgba,
};
pub use workflow::{
    DeliveryReceipt, ExportPlan, GpWorkflow, Stage as GpStage, MAX_REVIEW_ROUNDS, REVIEW_BAR,
};

/// One Grease Pencil run: project -> (reference) -> drawn ->
/// keyframed -> review -> export plan -> deliver. Layers and
/// materials are the module's own data shapes (`project::GpLayer` /
/// `project::GpMaterial`); omitted fields take the data-model
/// defaults (opacity 1.0, visible, unlocked, pressure/strength 1.0).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GreasePencilRequest {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// 1..=120.
    pub fps: u32,
    pub start_frame: u32,
    pub end_frame: u32,
    /// Optional reference image/video path, a drawing guide only
    /// (caller-supplied, never fetched or rendered).
    #[serde(default)]
    pub reference: Option<String>,
    /// Layer stack, bottom to top.
    #[serde(default)]
    pub layers: Vec<GpLayer>,
    #[serde(default)]
    pub materials: Vec<GpMaterial>,
    #[serde(default)]
    pub onion_skin: OnionSkin,
    /// Frames to evaluate with `frame_state` and report (hold rule;
    /// a gradient/texture fill at a sampled frame is `unsupported`).
    #[serde(default)]
    pub sample_frames: Vec<u32>,
    /// Review scores 0..=10, one per round; a pass needs >= 8 and
    /// ends the loop, the 3rd failed round cancels.
    #[serde(default)]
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

/// One evaluated sample frame, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GreasePencilFrameSample {
    pub frame: u32,
    pub strokes: usize,
    /// Y of the first resolved stroke's first point, if any.
    pub first_y: Option<f32>,
}

/// The export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GreasePencilExport {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub loudness_lufs: f32,
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GreasePencilResult {
    pub state: String,
    pub name: String,
    pub duration_ms: u64,
    pub frame_count: u32,
    pub layers: usize,
    pub keyframes: usize,
    pub max_keyframes_on_a_layer: usize,
    pub strokes: usize,
    pub sample_frames: Vec<GreasePencilFrameSample>,
    pub review_rounds: u8,
    pub export: GreasePencilExport,
    pub measured_ms: u64,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_grease_pencil(mut req: GreasePencilRequest) -> Result<GreasePencilResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "grease-pencil", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    let project = GpProject {
        name: req.name.clone(),
        width: req.width,
        height: req.height,
        fps: req.fps,
        start_frame: req.start_frame,
        end_frame: req.end_frame,
        layers: req.layers,
        materials: req.materials,
        onion_skin: req.onion_skin,
    };
    let mut workflow = GpWorkflow::new(project)?;
    if let Some(reference) = &req.reference {
        workflow.import_reference(reference.clone())?;
    }
    workflow.mark_drawn()?;
    workflow.mark_keyframed()?;

    // Evaluate the sampled frames before review: hold rule, pure
    // function of frame; gradient/texture fills refuse here.
    let mut sample_frames = Vec::new();
    for frame in &req.sample_frames {
        let state = frame_state(&workflow.project, *frame)?;
        sample_frames.push(GreasePencilFrameSample {
            frame: *frame,
            strokes: state.strokes.len(),
            first_y: state
                .strokes
                .first()
                .and_then(|s| s.points.first())
                .map(|p| p.y),
        });
    }

    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "review_scores needs at least one score (0..=10, pass needs >= 8)".into(),
        ));
    }
    let mut passed = false;
    for score in &req.review_scores {
        if workflow.review(*score)? {
            passed = true;
            break;
        }
    }
    if !passed {
        return Err(DriverError::Input(format!(
            "review did not pass in {} round(s) (bar {REVIEW_BAR}/10)",
            workflow.gate.rounds_used
        )));
    }

    let preset = lookup_preset(&req.preset)?;
    let plan = workflow.export_plan(preset)?;
    let receipt = workflow.deliver(req.measured_ms)?;
    Ok(GreasePencilResult {
        state: format!("{:?}", Stage::Delivered),
        name: req.name,
        duration_ms: workflow.project.duration_ms(),
        frame_count: workflow.project.frame_count(),
        layers: workflow.project.layers.len(),
        keyframes: workflow.project.total_keyframes(),
        max_keyframes_on_a_layer: workflow.project.max_keyframes_on_a_layer(),
        strokes: workflow.project.total_strokes(),
        sample_frames,
        review_rounds: workflow.gate.rounds_used,
        export: GreasePencilExport {
            preset: plan.preset.name.to_string(),
            width: plan.width,
            height: plan.height,
            duration_ms: plan.duration_ms,
            loudness_lufs: plan.loudness_lufs,
            ffmpeg_command: plan.ffmpeg_command,
        },
        measured_ms: receipt.measured_ms,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;
    use project::{FillStyle, GpDrawing, GpPoint, GpStroke, Rgba};
    use std::collections::BTreeMap;

    /// The work dir's demo, as a CLI spec: one layer, keyframes at
    /// frames 1 (y=10) and 13 (y=50), review 6/10 fails then 9/10
    /// passes, reels plan, delivered from a measured 1000 ms.
    fn demo_request() -> GreasePencilRequest {
        let line = |y: f32| GpDrawing {
            strokes: vec![GpStroke {
                points: vec![GpPoint::new(0.0, y), GpPoint::new(100.0, y)],
                material: 0,
                fill: None,
                closed: false,
            }],
        };
        let mut keyframes = BTreeMap::new();
        keyframes.insert(1, line(10.0));
        keyframes.insert(13, line(50.0));
        let mut layer = GpLayer::new("character");
        layer.keyframes = keyframes;
        GreasePencilRequest {
            name: "demo".to_string(),
            width: 1920,
            height: 1080,
            fps: 24,
            start_frame: 1,
            end_frame: 24,
            reference: None,
            layers: vec![layer],
            materials: vec![GpMaterial {
                name: "ink".to_string(),
                stroke_color: Rgba::new(0, 0, 0, 255),
                fill: None,
            }],
            onion_skin: OnionSkin::default(),
            sample_frames: vec![1, 12, 13, 24],
            review_scores: vec![6, 9],
            preset: "reels".to_string(),
            measured_ms: Some(1000),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn grease_pencil_demo_delivers() {
        let r = run_grease_pencil(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.duration_ms, 1000); // 24 frames @ 24 fps
        assert_eq!(r.frame_count, 24);
        assert_eq!((r.layers, r.keyframes, r.strokes), (1, 2, 2));
        // Hold: frames 1/12 show y=10, frames 13/24 show y=50.
        let ys: Vec<Option<f32>> = r.sample_frames.iter().map(|s| s.first_y).collect();
        assert_eq!(ys, vec![Some(10.0), Some(10.0), Some(50.0), Some(50.0)]);
        assert_eq!(r.review_rounds, 2);
        assert_eq!(r.export.preset, "reels");
        assert_eq!((r.export.width, r.export.height), (1080, 1920));
        assert_eq!(r.export.duration_ms, 1000);
        assert_eq!(r.export.loudness_lufs, -14.0);
        assert_eq!(r.measured_ms, 1000);
    }

    #[test]
    fn grease_pencil_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_scores = vec![5];
        assert_eq!(run_grease_pencil(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn grease_pencil_three_failed_reviews_cancel() {
        let mut req = demo_request();
        req.review_scores = vec![5, 5, 5];
        assert_eq!(run_grease_pencil(req).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn grease_pencil_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(
            run_grease_pencil(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn grease_pencil_wrong_measurement_fails_delivery() {
        let mut req = demo_request();
        req.measured_ms = Some(5000);
        assert_eq!(run_grease_pencil(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn grease_pencil_gradient_fill_is_unsupported() {
        let mut req = demo_request();
        req.layers[0].keyframes.insert(
            13,
            GpDrawing {
                strokes: vec![GpStroke {
                    points: vec![GpPoint::new(0.0, 50.0), GpPoint::new(100.0, 50.0)],
                    material: 0,
                    fill: Some(FillStyle::Gradient {
                        from: Rgba::new(0, 0, 0, 255),
                        to: Rgba::new(9, 9, 9, 255),
                    }),
                    closed: true,
                }],
            },
        );
        assert_eq!(
            run_grease_pencil(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn grease_pencil_unknown_preset_is_unsupported() {
        let mut req = demo_request();
        req.preset = "4k".to_string();
        assert_eq!(
            run_grease_pencil(req).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn grease_pencil_single_keyframe_is_not_an_animation() {
        let mut req = demo_request();
        req.layers[0].keyframes.remove(&13);
        assert_eq!(run_grease_pencil(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn grease_pencil_render_and_transcribe_stay_refused() {
        let req = demo_request();
        let project = GpProject {
            name: req.name,
            width: req.width,
            height: req.height,
            fps: req.fps,
            start_frame: req.start_frame,
            end_frame: req.end_frame,
            layers: req.layers,
            materials: req.materials,
            onion_skin: req.onion_skin,
        };
        assert_eq!(
            project::render(&project).unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(project::transcribe().unwrap_err().mcp_kind(), "unsupported");
    }
}
