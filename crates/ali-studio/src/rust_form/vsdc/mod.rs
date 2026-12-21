//! VSDC wrapper (merge round 13 prep; NOT merged yet).
//!
//! Rust-form workflow shape, NOT a port of VSDC. VSDC
//! (Flash-Integro LLC) is proprietary, closed-source software; its
//! EULA forbids reverse engineering and derivative works. Nothing
//! here is copied from VSDC code, presets, templates, effects, or
//! documentation. This module re-expresses only the publicly
//! described workflow shape: free placement of objects at arbitrary
//! (x, y, start, duration) on one canvas, parameters as pure
//! functions of frame (Lane A `seek(t)` contract), a review gate,
//! and an export plan as data. Never label it a port, clone, or
//! importer of VSDC.
//!
//! Shape modelled here:
//! - canvas -> media import -> freely placed objects (video / image /
//!   audio / text / shape; chart and masked objects are refused) ->
//!   style (every effect id routed: plan-only / crossfade / refused)
//!   -> review gate (shared `rust_form::ReviewGate`, bar 8/10, max 3
//!   rounds, 3rd failure cancels) -> export plan (shared
//!   `tools::export::Preset` via `lookup_preset`: reels 90 s /
//!   shorts 180 s / tiktok 600 s, 1080x1920, -14 LUFS, ffmpeg
//!   command as data, never executed) -> deliver (verified only
//!   from a caller-supplied measured duration, +/-150 ms).
//!
//! Honest refusals (`Unsupported`, never faked): rendering (no
//! free-placement compositor exists in Ali Studio; the export is a
//! Lane A *plan* until a real compositor exists), chroma key,
//! masking, motion tracking, stabilisation, special FX, Pro-only
//! features (hardware acceleration, audio waveform, voiceover, GPX
//! telemetry, 360-degree), capture/converter tools, direct upload,
//! charts and multicam (gaps — no such shapes yet), speed != 1.0,
//! non-cross-dissolve transitions, VSDC project-file import, and
//! `transcribe()` (no speech weights). A refused effect blocks
//! styling; the project stays unstyled rather than silently
//! dropping the effect. Unknown effect ids, object kinds, and mask
//! kinds are `Input`; an unknown export preset is `Unsupported`
//! (that is `lookup_preset`'s kind — see `project.rs` header).

pub mod project;
pub mod scene;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use project::{ProjectStage, VsdcProject};
use scene::{Canvas, KeyframeTrack, MaskKind, ObjectKind, PlacedObject};

pub use project::{
    ExportPlan as VsdcExportPlan, ProjectStage as VsdcProjectStage, VsdcProject as VsdcProjectState,
};
pub use scene::{
    route_effect as vsdc_route_effect, Canvas as VsdcCanvas, EffectRoute as VsdcEffectRoute,
    KeyframeTrack as VsdcKeyframeTrack, MaskKind as VsdcMaskKind, ObjectKind as VsdcObjectKind,
    ObjectState as VsdcObjectState, PlacedObject as VsdcPlacedObject,
};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;
/// Delivery verification tolerance against a caller-supplied measured
/// duration, in milliseconds (same rule as the merged `opencut` shape).
pub const DELIVER_TOLERANCE_MS: u64 = 150;

/// The canvas, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VsdcCanvasSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// One freely placed object, as written in the CLI spec. `kind` is
/// `video` | `image` | `audio` | `text` | `shape` | `chart` (chart
/// is refused `unsupported` at placement — no chart shape exists).
/// `mask` is `hide` | `blur` | `highlight` (refused `unsupported`
/// at placement — no masking exists). `opacity_keyframes` are
/// `[frame, value]` pairs; absent/empty means constant opacity 1.0.
/// `effects` are effect ids routed by `scene::route_effect`
/// (plan-only / crossfade / refused; unknown id is `input`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VsdcObjectSpec {
    pub kind: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub width: f32,
    #[serde(default)]
    pub height: f32,
    #[serde(default)]
    pub opacity_keyframes: Vec<(u64, f32)>,
    #[serde(default)]
    pub effects: Vec<String>,
    #[serde(default)]
    pub mask: Option<String>,
}

/// One VSDC-shape project run: import -> place -> style -> review
/// -> export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VsdcRequest {
    pub canvas: VsdcCanvasSpec,
    /// Imported media count (absent: the number of placed objects).
    #[serde(default)]
    pub media_count: Option<usize>,
    pub objects: Vec<VsdcObjectSpec>,
    /// Playback speed (absent: 1.0). Anything != 1.0 is refused
    /// `unsupported`.
    #[serde(default)]
    pub speed: Option<f32>,
    /// Review scores 0..=10, one per round, in order (pass needs
    /// >= 8; the 3rd failed round cancels the project).
    pub review_scores: Vec<u8>,
    /// Export preset: reels | shorts | tiktok.
    pub preset: String,
    /// Caller-measured export duration in ms (absent: not_measured).
    #[serde(default)]
    pub measured_ms: Option<u64>,
    /// Frame to sample `scene_state_at` for the report (absent: no
    /// sample).
    #[serde(default)]
    pub sample_frame: Option<u64>,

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

/// The export plan, as reported. Data only — nothing was rendered.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VsdcExport {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: u64,
    pub loudness_lufs: f32,
    pub object_count: usize,
    pub ffmpeg_command: String,
}

/// One active object in the sampled scene state.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VsdcSceneObject {
    pub index: usize,
    pub kind: String,
    pub x: f32,
    pub y: f32,
    pub opacity: f32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VsdcResult {
    pub state: String,
    pub duration_ms: u64,
    pub objects: usize,
    pub review_rounds: u8,
    pub export: VsdcExport,
    #[serde(default)]
    pub sample_frame: Option<u64>,
    /// Objects active at `sample_frame` (empty when no sample was
    /// requested, or when nothing is active at that frame).
    pub scene_at_sample: Vec<VsdcSceneObject>,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_object_kind(kind: &str) -> Result<ObjectKind> {
    match kind {
        "video" | "Video" => Ok(ObjectKind::Video),
        "image" | "Image" => Ok(ObjectKind::Image),
        "audio" | "Audio" => Ok(ObjectKind::Audio),
        "text" | "Text" => Ok(ObjectKind::Text),
        "shape" | "Shape" => Ok(ObjectKind::Shape),
        "chart" | "Chart" => Ok(ObjectKind::Chart),
        other => Err(DriverError::Input(format!(
            "unknown object kind {other:?} (video | image | audio | text | shape | chart)"
        ))),
    }
}

fn parse_mask_kind(mask: &str) -> Result<MaskKind> {
    match mask {
        "hide" | "Hide" => Ok(MaskKind::Hide),
        "blur" | "Blur" => Ok(MaskKind::Blur),
        "highlight" | "Highlight" => Ok(MaskKind::Highlight),
        other => Err(DriverError::Input(format!(
            "unknown mask kind {other:?} (hide | blur | highlight)"
        ))),
    }
}

fn object_kind_name(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Video => "video",
        ObjectKind::Image => "image",
        ObjectKind::Audio => "audio",
        ObjectKind::Text => "text",
        ObjectKind::Shape => "shape",
        ObjectKind::Chart => "chart",
    }
}

pub fn run_vsdc(mut req: VsdcRequest) -> Result<VsdcResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "vsdc", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    let canvas = Canvas::new(req.canvas.width, req.canvas.height, req.canvas.fps)?;
    let mut project = VsdcProject::new(canvas)?;
    project.import_media(req.media_count.unwrap_or(req.objects.len()))?;
    for spec in &req.objects {
        let mut object = PlacedObject::new(
            parse_object_kind(&spec.kind)?,
            spec.start_ms,
            spec.duration_ms,
        );
        object.x = spec.x;
        object.y = spec.y;
        object.width = spec.width;
        object.height = spec.height;
        if !spec.opacity_keyframes.is_empty() {
            object.opacity = KeyframeTrack::new(spec.opacity_keyframes.clone())?;
        }
        object.effects = spec.effects.clone();
        if let Some(mask) = &spec.mask {
            object.mask = Some(parse_mask_kind(mask)?);
        }
        project.place_object(object)?;
    }
    if let Some(speed) = req.speed {
        project.set_speed(speed)?;
    }
    // A refused effect blocks styling (`Unsupported`); an unknown
    // effect id is `Input`. The project is never silently unstyled.
    project.style()?;
    // Review rounds in order until one passes. A 3rd failure
    // cancels (`Cancelled`); scores that never pass leave the
    // project Styled, so planning the export below is `Input`.
    for score in &req.review_scores {
        if project.review(*score)? {
            break;
        }
    }
    let preset = lookup_preset(&req.preset)?;
    let plan = project.export_plan(preset)?;
    let scene_at_sample = match req.sample_frame {
        Some(frame) => project
            .scene_state_at(frame)
            .iter()
            .map(|o| VsdcSceneObject {
                index: o.index,
                kind: object_kind_name(o.kind).to_string(),
                x: o.x,
                y: o.y,
                opacity: o.opacity,
            })
            .collect(),
        None => Vec::new(),
    };
    project.deliver(req.measured_ms)?;
    Ok(VsdcResult {
        state: format!("{:?}", ProjectStage::Delivered),
        duration_ms: project.duration_ms(),
        objects: project.object_count(),
        review_rounds: project.review_rounds(),
        export: VsdcExport {
            preset: plan.preset.name.to_string(),
            width: plan.width,
            height: plan.height,
            fps: plan.fps,
            duration_ms: plan.duration_ms,
            loudness_lufs: plan.loudness_lufs,
            object_count: plan.object_count,
            ffmpeg_command: plan.ffmpeg_command,
        },
        sample_frame: req.sample_frame,
        scene_at_sample,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: a video object plus a
    /// fading text object, review 6/10 fails then 9/10 passes,
    /// reels export plan (3000 ms), delivered at measured 3050 ms.
    fn demo_request() -> VsdcRequest {
        VsdcRequest {
            canvas: VsdcCanvasSpec {
                width: 1920,
                height: 1080,
                fps: 30,
            },
            media_count: Some(2),
            objects: vec![
                VsdcObjectSpec {
                    kind: "video".to_string(),
                    start_ms: 0,
                    duration_ms: 2000,
                    x: 0.0,
                    y: 0.0,
                    width: 1920.0,
                    height: 1080.0,
                    opacity_keyframes: Vec::new(),
                    effects: vec!["transition-cross-dissolve".to_string()],
                    mask: None,
                },
                VsdcObjectSpec {
                    kind: "text".to_string(),
                    start_ms: 1000,
                    duration_ms: 2000,
                    x: 100.5,
                    y: 900.25,
                    width: 800.0,
                    height: 80.0,
                    opacity_keyframes: vec![(30, 0.0), (60, 1.0)],
                    effects: vec!["object-transformation".to_string()],
                    mask: None,
                },
            ],
            speed: None,
            review_scores: vec![6, 9],
            preset: "reels".to_string(),
            measured_ms: Some(3050),
            sample_frame: Some(45),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn vsdc_demo_delivers() {
        let r = run_vsdc(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.duration_ms, 3000);
        assert_eq!(r.objects, 2);
        assert_eq!(r.review_rounds, 2);
        assert_eq!(r.export.preset, "reels");
        assert_eq!((r.export.width, r.export.height), (1080, 1920));
        assert_eq!(r.export.duration_ms, 3000);
        assert_eq!(r.export.loudness_lufs, -14.0);
        assert!(r.export.ffmpeg_command.contains("loudnorm=I=-14"));
        // Frame 45 (1500 ms): video + text, text opacity halfway.
        assert_eq!(r.scene_at_sample.len(), 2);
        assert_eq!(r.scene_at_sample[1].kind, "text");
        assert_eq!(r.scene_at_sample[1].opacity, 0.5);
    }

    #[test]
    fn vsdc_refused_effect_is_unsupported() {
        let mut req = demo_request();
        req.objects[0].effects = vec!["chroma-key-basic".to_string()];
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn vsdc_unknown_effect_and_kind_are_input() {
        let mut req = demo_request();
        req.objects[0].effects = vec!["bogus".to_string()];
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "input");

        let mut req = demo_request();
        req.objects[0].kind = "hologram".to_string();
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn vsdc_chart_and_mask_are_unsupported() {
        let mut req = demo_request();
        req.objects[1].kind = "chart".to_string();
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "unsupported");

        let mut req = demo_request();
        req.objects[1].mask = Some("blur".to_string());
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn vsdc_speed_not_one_is_unsupported() {
        let mut req = demo_request();
        req.speed = Some(2.0);
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn vsdc_review_three_failures_cancel() {
        let mut req = demo_request();
        req.review_scores = vec![5, 5, 5];
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "cancelled");

        // Scores that never pass (but do not cancel) cannot export.
        let mut req = demo_request();
        req.review_scores = vec![6];
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn vsdc_unmeasured_and_unknown_preset() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "not_measured");

        let mut req = demo_request();
        req.preset = "4k".to_string();
        assert_eq!(run_vsdc(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn vsdc_render_and_transcribe_stay_refused() {
        let p = VsdcProject::new(Canvas::new(1920, 1080, 30).unwrap()).unwrap();
        assert_eq!(p.render().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            p.import_project_file("x.vsd").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(p.multicam().unwrap_err().mcp_kind(), "unsupported");
    }
}
