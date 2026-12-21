//! Pencil2D wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port of Pencil2D's code
//! (pencil2d/pencil, GPL-2.0-only, reference only). No Pencil2D
//! code, text, or asset was copied or consulted, and this module
//! must never be labelled a port, clone, or reimplementation.
//! Frames are caller-supplied image assets; nothing here draws,
//! rasterises, or renders — export is a plan (data).
//!
//! Shape modelled here:
//! - layered drawings (bitmap/vector) held by exposure
//!   (`[start, start+exposure)`, no-overlap, gaps transparent),
//!   ordered bottom -> top, plus one keyframed camera
//!   (translate/rotate/scale, eased, pure function of frame),
//!   timing-only sound clips, and onion skin as authoring data;
//! - `frame_state(frame)` is a pure function of frame (Lane A
//!   `seek(t)` contract): stacked visible drawings + camera;
//! - workflow Empty -> DrawingsAdded -> Timed -> CameraSet ->
//!   Reviewed (shared gate, bar 8/10, max 3 rounds, 3rd failure
//!   -> Cancelled) -> ExportPlanned -> Delivered (verified only
//!   from a caller-supplied measured duration +-150 ms).
//!
//! Honest refusals (`Unsupported`, never faked): rendering /
//! rasterising hand-drawn frames, vector stroke rasterisation
//! (a visible vector layer blocks the export plan; hidden vector
//! layers are inert data), `.pcl`/`.pclx` project import (never
//! read or parsed), GIF/APNG/AVI/WebM/image-sequence export
//! (MP4 via ffmpeg is the only claimed renderable output),
//! sound trimming/waveform/drift correction, and `transcribe`.
//!
//! DEDUP at merge (see submodule docs): local
//! `PencilError`/`ErrorKind` dropped for the single
//! `DriverError` (String variants, `Cancelled` unit) via
//! `crate::rust_form::Result`; local review counter dropped for
//! the shared `ReviewGate`/`AxisScore`; local `ExportPreset`
//! dropped — reels/shorts/tiktok resolve via
//! `tools::export::lookup_preset`, `camera-field` stays local
//! (no shared equivalent). `Ease` stays local: no shared `Ease`
//! exists in `rust_form/mod.rs`, and gsap's `Ease` lacks
//! `EaseOutIn` and is not `Copy`/`Eq` (see `project.rs`).

pub mod export;
pub mod project;
pub mod workflow;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use export::ExportFormat;
use project::{
    CameraKeyframe, CameraLayer, CameraTransform, DrawingKind, DrawingLayer, DrawingRef, Ease,
    Keyframe, Layer, OnionSkin, SoundClip, SoundLayer,
};
use workflow::{State, Workflow};

pub use export::{export_plan, resolve_preset, ExportFormat as PencilExportFormat, ExportPlan as PencilExportPlan, ResolvedPreset as PencilResolvedPreset};
pub use project::{
    CameraKeyframe as PencilCameraKeyframe, CameraLayer as PencilCameraLayer,
    CameraTransform as PencilCameraTransform, DrawingKind as PencilDrawingKind,
    DrawingLayer as PencilDrawingLayer, DrawingRef as PencilDrawingRef, Ease as PencilEase,
    FrameState as PencilFrameState, Keyframe as PencilKeyframe, Layer as PencilLayer,
    OnionSkin as PencilOnionSkin, PencilProject, SoundClip as PencilSoundClip,
    SoundLayer as PencilSoundLayer,
};
pub use workflow::{
    import_project_file, rasterise_vector, render, transcribe, trim_sound,
    State as PencilState, Workflow as PencilWorkflow,
};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_fps() -> u32 {
    12
}
fn default_camera_field() -> (u32, u32) {
    (800, 600)
}
fn default_true() -> bool {
    true
}
fn default_kind() -> String {
    "bitmap".to_string()
}
fn default_ease() -> String {
    "linear".to_string()
}
fn default_scale() -> f64 {
    1.0
}
fn default_format() -> String {
    "mp4".to_string()
}

/// One drawing keyframe, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PencilKeyframeSpec {
    pub start_frame: u32,
    /// Frames this drawing holds; must be >= 1.
    pub exposure: u32,
    /// Caller-supplied still image (png/jpg/jpeg/webp/bmp/tif/tiff).
    /// A `.pcl`/`.pclx` path is refused `unsupported`.
    pub path: String,
}

/// One drawing layer, as written in the CLI spec. Layers are
/// ordered bottom -> top in request order. `kind` is
/// `bitmap` | `vector`; a visible vector layer blocks export.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PencilDrawingLayerSpec {
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub keyframes: Vec<PencilKeyframeSpec>,
}

/// One camera keyframe, as written in the CLI spec. `ease` is
/// `linear` | `ease_in` | `ease_out` | `ease_in_out` |
/// `ease_out_in`, applied towards the next keyframe.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PencilCameraKeyframeSpec {
    pub frame: u32,
    #[serde(default)]
    pub translate: (f64, f64),
    #[serde(default)]
    pub rotate_deg: f64,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default = "default_ease")]
    pub ease: String,
}

/// One timing-only sound clip, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PencilSoundClipSpec {
    pub start_frame: u32,
    /// Caller-supplied MP3/WAV path, recorded as data.
    pub path: String,
}

/// Onion skin authoring data, as written in the CLI spec.
/// Never appears in an export plan.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PencilOnionSkinSpec {
    pub prev: u32,
    pub next: u32,
    pub opacity: f64,
}

/// One Pencil2D-shape project run:
/// drawings -> timed -> camera -> review -> export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Pencil2dRequest {
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// Visible rectangle `[width, height]`; default 800x600.
    #[serde(default = "default_camera_field")]
    pub camera_field: (u32, u32),
    /// Drawing layers, bottom -> top.
    #[serde(default)]
    pub drawing_layers: Vec<PencilDrawingLayerSpec>,
    /// Camera keyframes (empty: identity camera).
    #[serde(default)]
    pub camera_keyframes: Vec<PencilCameraKeyframeSpec>,
    #[serde(default)]
    pub sound_clips: Vec<PencilSoundClipSpec>,
    #[serde(default)]
    pub onion_skin: Option<PencilOnionSkinSpec>,
    /// Frames to sample `frame_state` for in the result.
    #[serde(default)]
    pub sample_frames: Vec<u32>,
    /// Review score 0..=10 (pass needs >= 8).
    pub review_score: u8,
    /// Export preset: camera-field | reels | shorts | tiktok.
    pub preset: String,
    /// Export format: mp4 (only claimed renderable) | gif | apng |
    /// avi | webm | image_sequence (refused `unsupported`).
    #[serde(default = "default_format")]
    pub format: String,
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

/// The export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Pencil2dExport {
    pub preset: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub duration_frames: u32,
    pub duration_ms: u64,
    pub audio_lufs: f64,
    pub sound_clips: Vec<String>,
    pub ffmpeg_command: String,
}

/// One sampled frame state, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Pencil2dFrameState {
    pub frame: u32,
    /// `"layer:path"` entries, bottom -> top.
    pub drawings: Vec<String>,
    pub camera_translate: (f64, f64),
    pub camera_rotate_deg: f64,
    pub camera_scale: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Pencil2dResult {
    pub state: String,
    pub fps: u32,
    pub duration_frames: u32,
    pub duration_ms: u64,
    pub drawing_layers: usize,
    pub keyframes: usize,
    pub camera_keyframes: usize,
    pub sound_clips: usize,
    pub review_score: u8,
    pub review_rounds: u8,
    pub export: Pencil2dExport,
    pub frame_states: Vec<Pencil2dFrameState>,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_drawing_kind(kind: &str) -> Result<DrawingKind> {
    match kind {
        "bitmap" | "Bitmap" => Ok(DrawingKind::Bitmap),
        "vector" | "Vector" => Ok(DrawingKind::Vector),
        other => Err(DriverError::Input(format!(
            "unknown drawing kind {other:?} (bitmap | vector)"
        ))),
    }
}

fn parse_ease(ease: &str) -> Result<Ease> {
    match ease {
        "linear" | "Linear" => Ok(Ease::Linear),
        "ease_in" | "ease-in" | "EaseIn" => Ok(Ease::EaseIn),
        "ease_out" | "ease-out" | "EaseOut" => Ok(Ease::EaseOut),
        "ease_in_out" | "ease-in-out" | "EaseInOut" => Ok(Ease::EaseInOut),
        "ease_out_in" | "ease-out-in" | "EaseOutIn" => Ok(Ease::EaseOutIn),
        other => Err(DriverError::Input(format!(
            "unknown camera ease {other:?} (linear | ease_in | ease_out | ease_in_out | ease_out_in)"
        ))),
    }
}

fn parse_format(format: &str) -> Result<ExportFormat> {
    match format {
        "mp4" | "Mp4" | "MP4" => Ok(ExportFormat::Mp4),
        "avi" | "Avi" | "AVI" => Ok(ExportFormat::Avi),
        "webm" | "Webm" | "WebM" => Ok(ExportFormat::Webm),
        "gif" | "Gif" | "GIF" => Ok(ExportFormat::Gif),
        "apng" | "Apng" | "APNG" => Ok(ExportFormat::Apng),
        "image_sequence" | "image-sequence" | "ImageSequence" => Ok(ExportFormat::ImageSequence),
        other => Err(DriverError::Input(format!(
            "unknown export format {other:?} (mp4 | gif | apng | avi | webm | image_sequence)"
        ))),
    }
}

pub fn run_pencil2d(mut req: Pencil2dRequest) -> Result<Pencil2dResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "pencil2d", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    // Drawing layers bottom -> top, then the camera layer, then
    // sound: frame_state only depends on drawing order plus the
    // single camera, so this preserves the work dir's semantics.
    let mut layers: Vec<Layer> = Vec::new();
    let mut keyframes = 0usize;
    for spec in &req.drawing_layers {
        let mut kfs = Vec::new();
        for kf in &spec.keyframes {
            kfs.push(Keyframe::new(
                kf.start_frame,
                kf.exposure,
                DrawingRef::new(&kf.path)?,
            )?);
        }
        keyframes += kfs.len();
        let mut layer = DrawingLayer::new(&spec.name, parse_drawing_kind(&spec.kind)?, kfs)?;
        layer.visible = spec.visible;
        layers.push(Layer::Drawing(layer));
    }
    if !req.camera_keyframes.is_empty() {
        let mut kfs = Vec::new();
        for spec in &req.camera_keyframes {
            kfs.push(CameraKeyframe {
                frame: spec.frame,
                transform: CameraTransform {
                    translate: spec.translate,
                    rotate_deg: spec.rotate_deg,
                    scale: spec.scale,
                },
                ease: parse_ease(&spec.ease)?,
            });
        }
        layers.push(Layer::Camera(CameraLayer::new(kfs)?));
    }
    if !req.sound_clips.is_empty() {
        let mut clips = Vec::new();
        for spec in &req.sound_clips {
            clips.push(SoundClip::new(spec.start_frame, &spec.path)?);
        }
        layers.push(Layer::Sound(SoundLayer { clips }));
    }
    let onion_skin = match &req.onion_skin {
        Some(spec) => Some(OnionSkin::new(spec.prev, spec.next, spec.opacity)?),
        None => None,
    };
    let project = PencilProject {
        fps: req.fps,
        camera_field: req.camera_field,
        layers,
        onion_skin,
    };

    // Sample frame states first: an out-of-range sample frame is
    // Input before any workflow transition happens.
    let mut frame_states = Vec::new();
    for &frame in &req.sample_frames {
        let s = project.frame_state(frame)?;
        frame_states.push(Pencil2dFrameState {
            frame: s.frame,
            drawings: s
                .drawings
                .iter()
                .map(|(name, path)| format!("{name}:{path}"))
                .collect(),
            camera_translate: s.camera.translate,
            camera_rotate_deg: s.camera.rotate_deg,
            camera_scale: s.camera.scale,
        });
    }

    let duration_frames = project.duration_frames();
    let duration_ms = project.duration_ms();
    let mut workflow = Workflow::new(project);
    workflow.add_drawings()?;
    workflow.mark_timed()?;
    workflow.set_camera()?;
    workflow.review(req.review_score as u32)?;
    let plan = workflow
        .plan_export(&req.preset, parse_format(&req.format)?)?
        .clone();
    workflow.deliver(req.measured_ms)?;

    Ok(Pencil2dResult {
        state: format!("{:?}", State::Delivered),
        fps: req.fps,
        duration_frames,
        duration_ms,
        drawing_layers: req.drawing_layers.len(),
        keyframes,
        camera_keyframes: req.camera_keyframes.len(),
        sound_clips: req.sound_clips.len(),
        review_score: req.review_score,
        review_rounds: workflow.review_rounds,
        export: Pencil2dExport {
            preset: plan.preset,
            format: format!("{:?}", plan.format).to_ascii_lowercase(),
            width: plan.width,
            height: plan.height,
            duration_frames: plan.duration_frames,
            duration_ms: plan.duration_ms,
            audio_lufs: plan.audio_lufs,
            sound_clips: plan.sound_clips,
            ffmpeg_command: plan.ffmpeg_command,
        },
        frame_states,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: bg held 24 frames, hero
    /// with an exposure gap at frames 12..18, eased camera push-in
    /// (scale 1 -> 2 by frame 23), one sound clip, onion skin.
    /// 24 frames at 12 fps = 2000 ms.
    fn demo_request() -> Pencil2dRequest {
        Pencil2dRequest {
            fps: 12,
            camera_field: (800, 600),
            drawing_layers: vec![
                PencilDrawingLayerSpec {
                    name: "bg".to_string(),
                    kind: "bitmap".to_string(),
                    visible: true,
                    keyframes: vec![PencilKeyframeSpec {
                        start_frame: 0,
                        exposure: 24,
                        path: "bg.png".to_string(),
                    }],
                },
                PencilDrawingLayerSpec {
                    name: "hero".to_string(),
                    kind: "bitmap".to_string(),
                    visible: true,
                    keyframes: vec![
                        PencilKeyframeSpec { start_frame: 0, exposure: 6, path: "a.png".to_string() },
                        PencilKeyframeSpec { start_frame: 6, exposure: 6, path: "b.png".to_string() },
                        PencilKeyframeSpec { start_frame: 18, exposure: 6, path: "c.png".to_string() },
                    ],
                },
            ],
            camera_keyframes: vec![
                PencilCameraKeyframeSpec {
                    frame: 0,
                    translate: (0.0, 0.0),
                    rotate_deg: 0.0,
                    scale: 1.0,
                    ease: "ease_in_out".to_string(),
                },
                PencilCameraKeyframeSpec {
                    frame: 23,
                    translate: (100.0, 0.0),
                    rotate_deg: 0.0,
                    scale: 2.0,
                    ease: "linear".to_string(),
                },
            ],
            sound_clips: vec![PencilSoundClipSpec {
                start_frame: 0,
                path: "voice.wav".to_string(),
            }],
            onion_skin: Some(PencilOnionSkinSpec { prev: 1, next: 1, opacity: 0.5 }),
            sample_frames: vec![0, 6, 13, 20],
            review_score: 9,
            preset: "reels".to_string(),
            format: "mp4".to_string(),
            measured_ms: Some(2000),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn pencil2d_demo_delivers() {
        let r = run_pencil2d(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.duration_frames, 24);
        assert_eq!(r.duration_ms, 2000);
        assert_eq!(r.drawing_layers, 2);
        assert_eq!(r.keyframes, 4);
        assert_eq!(r.camera_keyframes, 2);
        assert_eq!(r.sound_clips, 1);
        assert_eq!(r.review_rounds, 1);
        assert_eq!(r.export.preset, "reels");
        assert_eq!((r.export.width, r.export.height), (1080, 1920));
        assert_eq!(r.export.duration_ms, 2000);
        assert_eq!(r.export.audio_lufs, -14.0);
        assert_eq!(r.frame_states.len(), 4);
        assert_eq!(r.frame_states[0].drawings, vec!["bg:bg.png", "hero:a.png"]);
        assert_eq!(r.frame_states[1].drawings, vec!["bg:bg.png", "hero:b.png"]);
        // Hero gap at frame 13: only bg, not an error.
        assert_eq!(r.frame_states[2].drawings, vec!["bg:bg.png"]);
        assert!(r.frame_states[3].camera_scale > 1.9);
    }

    #[test]
    fn pencil2d_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_score = 6;
        assert_eq!(run_pencil2d(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn pencil2d_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_pencil2d(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn pencil2d_pclx_drawing_is_unsupported() {
        let mut req = demo_request();
        req.drawing_layers[1].keyframes[0].path = "scene.pclx".to_string();
        assert_eq!(run_pencil2d(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn pencil2d_gif_export_is_unsupported() {
        let mut req = demo_request();
        req.format = "gif".to_string();
        assert_eq!(run_pencil2d(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn pencil2d_unknown_preset_is_unsupported() {
        let mut req = demo_request();
        req.preset = "4k".to_string();
        assert_eq!(run_pencil2d(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn pencil2d_unknown_ease_is_input() {
        let mut req = demo_request();
        req.camera_keyframes[0].ease = "bounce".to_string();
        assert_eq!(run_pencil2d(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn pencil2d_camera_field_preset_keeps_authored_size() {
        let mut req = demo_request();
        req.preset = "camera-field".to_string();
        let r = run_pencil2d(req).unwrap();
        assert_eq!(r.export.preset, "camera-field");
        assert_eq!((r.export.width, r.export.height), (800, 600));
    }

    #[test]
    fn pencil2d_refusals_stay_unsupported() {
        assert_eq!(render().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(import_project_file("scene.pcl").unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(transcribe().unwrap_err().mcp_kind(), "unsupported");
    }
}
