//! Krita animation wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port of Krita's code
//! (Krita is GPL-3.0-only, reference only; no Krita code, manual
//! text, icon, brush, or asset was copied, vendored, installed, or
//! run). This is an original re-expression of the workflow shape:
//! frame-by-frame raster 2D animation planned with a storyboard,
//! animated paint layers of caller-supplied stills, onion-skin
//! settings as data, a transform-mask scalar curve (pure function
//! of frame), a review gate (bar 8/10, max 3 rounds), and a
//! PNG-sequence-first render plan with a memory guard, delivered
//! as a frame-sequence clip (ordered stills + fps). The shape
//! plans; it never draws or renders.
//!
//! Honest refusals (`Unsupported`, never faked): drawing /
//! inbetweening, onion-skin rendering, `.kra` import,
//! transform-mask render, real encode (existing engine only, on
//! caller-supplied frames), transcribe/audio, and montage inside
//! the shape. Oversize video (>1920px / >30fps) and transparent
//! video are refused `Input`, never silently downgraded; a render
//! plan without a caller memory budget is `NotMeasured`.
//!
//! DEDUP at merge: the work dir's local `Error` / `ErrorKind` /
//! `Result` (its `error.rs`) are dropped; the crate's single
//! `driver_common::DriverError` is used via `crate::rust_form::Result`
//! (`Cancelled` is a unit variant, so cancelled messages are not
//! preserved). The inline review counter is dropped for the shared
//! `rust_form::ReviewGate` / `AxisScore` (see `project.rs`).
//! `ScalarCurve` stays module-local (frame-indexed `f32` diamond
//! keys — a different shape from gsap's millisecond tweens and
//! oxframe's easing; see `curves.rs`). No `lookup_preset`: the
//! merge checklist names no export preset for this shape — the
//! render plan's own video caps are the contract.

pub mod curves;
pub mod onion;
pub mod project;
pub mod render;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use curves::{Interp, ScalarCurve, ScalarKey, TransformProperty};
use onion::{OnionSkin, Rgb};
use project::{
    AnimLayer, Background, Frame, FrameKind, KritaDoc, KritaProject, Label, ProjectState,
    StoryboardShot,
};
use render::{Filter, RenderPlan, VideoFormat};

pub use curves::{
    Interp as KaInterp, ScalarCurve as KaScalarCurve, ScalarKey as KaScalarKey,
    TransformProperty as KaTransformProperty,
};
pub use onion::{OnionSkin as KaOnionSkin, Rgb as KaRgb};
pub use project::{
    AnimLayer as KaAnimLayer, Background as KaBackground, ClipFrame as KaClipFrame,
    Frame as KaFrame, FrameKind as KaFrameKind, FrameSequenceClip as KaFrameSequenceClip,
    KritaDoc as KaKritaDoc, KritaProject as KaKritaProject, Label as KaLabel,
    ProjectState as KaProjectState, StoryboardShot as KaStoryboardShot,
};
pub use render::{Filter as KaFilter, RenderPlan as KaRenderPlan, VideoFormat as KaVideoFormat};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

/// One storyboard shot, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KritaShotSpec {
    pub index: u32,
    pub note: String,
    #[serde(default)]
    pub frame_ref: Option<u32>,
}

/// One frame on an animated layer, as written in the CLI spec.
/// `kind` is `blank` | `duplicate` | `hold`; `label` is `blue` |
/// `green` | `yellow` | `orange` | `red` | `violet` (absent: none).
/// `image` is the caller-supplied raster still (path/id), never
/// generated here.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KritaFrameSpec {
    pub index: u32,
    pub kind: String,
    #[serde(default)]
    pub keyframe: bool,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
}

/// One animated paint layer, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KritaLayerSpec {
    pub name: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub onion_skin: bool,
    /// Caller attestation: the layer is semi-transparent in its
    /// empty bits (required when `onion_skin` is on).
    #[serde(default)]
    pub semi_transparent: bool,
    pub frames: Vec<KritaFrameSpec>,
}

/// Onion-skin settings, as written in the CLI spec. Colours are
/// `[r, g, b]`; absent colours keep the red-prev / green-next
/// defaults.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KritaOnionSpec {
    pub prev_offsets: Vec<u32>,
    pub next_offsets: Vec<u32>,
    pub prev_opacity: Vec<f32>,
    pub next_opacity: Vec<f32>,
    #[serde(default)]
    pub prev_colour: Option<[u8; 3]>,
    #[serde(default)]
    pub next_colour: Option<[u8; 3]>,
    pub tint: f32,
}

/// One transform-mask scalar key, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KritaCurveKeySpec {
    pub frame: u32,
    pub value: f32,
}

/// One transform-mask curve, as written in the CLI spec.
/// `property` is `translate_x` | `translate_y` | `scale` |
/// `rotate` | `opacity`; `interp` is `hold` | `linear` | `bezier`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KritaCurveSpec {
    pub property: String,
    pub interp: String,
    pub keys: Vec<KritaCurveKeySpec>,
}

fn default_video_format() -> String {
    "mp4".to_string()
}

fn default_scaling_filter() -> String {
    "bicubic".to_string()
}

/// The render plan, as written in the CLI spec. `video_format` is
/// `gif` | `mp4` | `mkv` | `webm`; `scaling_filter` is `bicubic` |
/// `nearest_neighbour`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KritaRenderSpec {
    pub first_frame: u32,
    pub last_frame: u32,
    pub width_px: u32,
    pub height_px: u32,
    pub fps: u32,
    #[serde(default)]
    pub sequence_only: bool,
    #[serde(default)]
    pub only_unique_frames: bool,
    #[serde(default = "default_video_format")]
    pub video_format: String,
    #[serde(default = "default_scaling_filter")]
    pub scaling_filter: String,
    #[serde(default)]
    pub include_audio: bool,
    #[serde(default)]
    pub delete_sequence_after: bool,
    #[serde(default)]
    pub transparent_video: bool,
}

fn default_background() -> String {
    "canvas_colour".to_string()
}

/// One Krita-animation project run: document -> storyboard ->
/// layers -> review -> render plan -> deliver (frame-sequence
/// clip). `background` is `canvas_colour` | `transparent`.
/// `review_scores` are tried in order until one passes the bar
/// (at most 3 rounds; the 3rd failure cancels).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KritaAnimationRequest {
    pub name: String,
    pub width_px: u32,
    pub height_px: u32,
    /// 1..=120 (Krita default 24, beginner advice 12).
    pub fps: u32,
    #[serde(default)]
    pub clip_start_frame: u32,
    pub clip_end_frame: u32,
    #[serde(default = "default_background")]
    pub background: String,
    pub storyboard: Vec<KritaShotSpec>,
    pub layers: Vec<KritaLayerSpec>,
    /// Absent: the red-prev / green-next default onion skin.
    #[serde(default)]
    pub onion: Option<KritaOnionSpec>,
    /// Frame to report onion ghost indices around (absent: none).
    #[serde(default)]
    pub onion_ghost_frame: Option<u32>,
    /// Optional transform-mask curve, sampled at `curve_sample_frame`.
    #[serde(default)]
    pub curve: Option<KritaCurveSpec>,
    #[serde(default)]
    pub curve_sample_frame: Option<u32>,
    pub review_scores: Vec<u8>,
    pub render: KritaRenderSpec,
    /// Caller memory budget in bytes for the render plan's guard
    /// (absent: not_measured).
    #[serde(default)]
    pub memory_budget_bytes: Option<u64>,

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

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KritaAnimationResult {
    pub name: String,
    pub state: String,
    pub width_px: u32,
    pub height_px: u32,
    pub fps: u32,
    pub clip_frames: u32,
    pub duration_ms: u64,
    pub storyboard_shots: usize,
    pub layers: usize,
    /// Onion ghost frame indices around `onion_ghost_frame`.
    pub onion_ghosts_prev: Vec<u32>,
    pub onion_ghosts_next: Vec<u32>,
    /// Transform-mask property sampled, if a curve was given.
    pub curve_property: Option<String>,
    /// Curve value at `curve_sample_frame`, if sampled.
    pub curve_value: Option<f32>,
    /// The review score that passed the bar.
    pub review_score: u8,
    pub review_rounds: u8,
    pub render_frames: u32,
    pub render_duration_ms: u64,
    pub video_format: String,
    pub sequence_only: bool,
    /// Plan-level memory estimate: frames x W x H x 4 x layers.
    pub memory_estimate_bytes: u64,
    /// Delivered frame-sequence clip: one entry per clip frame.
    pub delivered_frames: usize,
    pub delivered_duration_ms: u64,
    /// Unique caller-supplied stills, in order.
    pub unique_stills: Vec<String>,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_background(background: &str) -> Result<Background> {
    match background {
        "canvas_colour" | "canvas_color" | "CanvasColour" => Ok(Background::CanvasColour),
        "transparent" | "Transparent" => Ok(Background::Transparent),
        other => Err(DriverError::Input(format!(
            "unknown background {other:?} (canvas_colour | transparent)"
        ))),
    }
}

fn parse_frame_kind(kind: &str) -> Result<FrameKind> {
    match kind {
        "blank" | "Blank" => Ok(FrameKind::Blank),
        "duplicate" | "Duplicate" => Ok(FrameKind::Duplicate),
        "hold" | "Hold" => Ok(FrameKind::Hold),
        other => Err(DriverError::Input(format!(
            "unknown frame kind {other:?} (blank | duplicate | hold)"
        ))),
    }
}

fn parse_label(label: &str) -> Result<Label> {
    match label {
        "blue" | "Blue" => Ok(Label::Blue),
        "green" | "Green" => Ok(Label::Green),
        "yellow" | "Yellow" => Ok(Label::Yellow),
        "orange" | "Orange" => Ok(Label::Orange),
        "red" | "Red" => Ok(Label::Red),
        "violet" | "Violet" => Ok(Label::Violet),
        other => Err(DriverError::Input(format!(
            "unknown frame label {other:?} (blue | green | yellow | orange | red | violet)"
        ))),
    }
}

fn parse_property(property: &str) -> Result<TransformProperty> {
    match property {
        "translate_x" | "TranslateX" => Ok(TransformProperty::TranslateX),
        "translate_y" | "TranslateY" => Ok(TransformProperty::TranslateY),
        "scale" | "Scale" => Ok(TransformProperty::Scale),
        "rotate" | "Rotate" => Ok(TransformProperty::Rotate),
        "opacity" | "Opacity" => Ok(TransformProperty::Opacity),
        other => Err(DriverError::Input(format!(
            "unknown transform property {other:?} (translate_x | translate_y | scale | rotate | opacity)"
        ))),
    }
}

fn parse_interp(interp: &str) -> Result<Interp> {
    match interp {
        "hold" | "Hold" => Ok(Interp::Hold),
        "linear" | "Linear" => Ok(Interp::Linear),
        "bezier" | "Bezier" => Ok(Interp::Bezier),
        other => Err(DriverError::Input(format!(
            "unknown curve interpolation {other:?} (hold | linear | bezier)"
        ))),
    }
}

fn parse_video_format(format: &str) -> Result<VideoFormat> {
    match format {
        "gif" | "Gif" => Ok(VideoFormat::Gif),
        "mp4" | "Mp4" => Ok(VideoFormat::Mp4),
        "mkv" | "Mkv" => Ok(VideoFormat::Mkv),
        "webm" | "WebM" => Ok(VideoFormat::WebM),
        other => Err(DriverError::Input(format!(
            "unknown video format {other:?} (gif | mp4 | mkv | webm)"
        ))),
    }
}

fn parse_filter(filter: &str) -> Result<Filter> {
    match filter {
        "bicubic" | "Bicubic" => Ok(Filter::Bicubic),
        "nearest_neighbour" | "nearest_neighbor" | "NearestNeighbour" => {
            Ok(Filter::NearestNeighbour)
        }
        other => Err(DriverError::Input(format!(
            "unknown scaling filter {other:?} (bicubic | nearest_neighbour)"
        ))),
    }
}

pub fn run_krita_animation(req: KritaAnimationRequest) -> Result<KritaAnimationResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "krita-animation", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if req.name.trim().is_empty() {
        return Err(DriverError::Input(
            "project name must not be empty".to_string(),
        ));
    }
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "review_scores needs at least one score".to_string(),
        ));
    }
    let doc = KritaDoc {
        width_px: req.width_px,
        height_px: req.height_px,
        fps: req.fps,
        clip_start_frame: req.clip_start_frame,
        clip_end_frame: req.clip_end_frame,
        background: parse_background(&req.background)?,
    };
    let clip_frames = doc.clip_frames();
    let duration_ms = doc.duration_ms();

    let mut project = KritaProject::new();
    project.create_document(doc)?;
    project.add_storyboard(
        req.storyboard
            .iter()
            .map(|s| StoryboardShot {
                index: s.index,
                note: s.note.clone(),
                frame_ref: s.frame_ref,
            })
            .collect(),
    )?;
    if let Some(onion) = &req.onion {
        let default = OnionSkin::default();
        project.onion = OnionSkin {
            prev_offsets: onion.prev_offsets.clone(),
            next_offsets: onion.next_offsets.clone(),
            prev_opacity: onion.prev_opacity.clone(),
            next_opacity: onion.next_opacity.clone(),
            prev_colour: onion
                .prev_colour
                .map(|[r, g, b]| Rgb { r, g, b })
                .unwrap_or(default.prev_colour),
            next_colour: onion
                .next_colour
                .map(|[r, g, b]| Rgb { r, g, b })
                .unwrap_or(default.next_colour),
            tint: onion.tint,
        };
    }
    let mut layers = Vec::new();
    for spec in &req.layers {
        let mut frames = Vec::new();
        for f in &spec.frames {
            frames.push(Frame {
                index: f.index,
                kind: parse_frame_kind(&f.kind)?,
                keyframe: f.keyframe,
                label: f.label.as_deref().map(parse_label).transpose()?,
                image: f.image.clone(),
            });
        }
        layers.push(AnimLayer {
            name: spec.name.clone(),
            pinned: spec.pinned,
            onion_skin: spec.onion_skin,
            semi_transparent: spec.semi_transparent,
            frames,
        });
    }
    let layer_count = layers.len();
    project.add_layers(layers)?;
    let (onion_ghosts_prev, onion_ghosts_next) = match req.onion_ghost_frame {
        Some(frame) => project.onion.ghost_frames(frame),
        None => (Vec::new(), Vec::new()),
    };

    // Transform-mask curve: a plan sampled as a pure function of
    // frame; applying it to pixels stays refused.
    let (curve_property, curve_value) = match &req.curve {
        Some(spec) => {
            let curve = ScalarCurve::new(
                parse_property(&spec.property)?,
                spec.keys
                    .iter()
                    .map(|k| ScalarKey {
                        frame: k.frame,
                        value: k.value,
                    })
                    .collect(),
                parse_interp(&spec.interp)?,
            )?;
            (
                Some(spec.property.clone()),
                req.curve_sample_frame.map(|f| curve.value_at(f)),
            )
        }
        None => (None, None),
    };

    // Review scores in order until one passes; a failed round's
    // error is reported only when no score remains (or the project
    // cancelled on the 3rd failure).
    let mut review_score = 0u8;
    for (i, &score) in req.review_scores.iter().enumerate() {
        match project.review(score) {
            Ok(()) => {
                review_score = score;
                break;
            }
            Err(e) => {
                if project.state == ProjectState::Cancelled || i + 1 == req.review_scores.len() {
                    return Err(e);
                }
            }
        }
    }

    let plan = RenderPlan {
        first_frame: req.render.first_frame,
        last_frame: req.render.last_frame,
        width_px: req.render.width_px,
        height_px: req.render.height_px,
        fps: req.render.fps,
        sequence_only: req.render.sequence_only,
        only_unique_frames: req.render.only_unique_frames,
        video_format: parse_video_format(&req.render.video_format)?,
        scaling_filter: parse_filter(&req.render.scaling_filter)?,
        include_audio: req.render.include_audio,
        delete_sequence_after: req.render.delete_sequence_after,
        transparent_video: req.render.transparent_video,
    };
    let render_frames = plan.frame_count();
    let render_duration_ms = plan.duration_ms();
    let memory_estimate_bytes = plan.estimate_ram_bytes(layer_count as u32);
    project.plan_render(plan, req.memory_budget_bytes)?;
    let clip = project.deliver()?;

    Ok(KritaAnimationResult {
        name: req.name.clone(),
        state: format!("{:?}", ProjectState::Delivered),
        width_px: req.width_px,
        height_px: req.height_px,
        fps: req.fps,
        clip_frames,
        duration_ms,
        storyboard_shots: req.storyboard.len(),
        layers: layer_count,
        onion_ghosts_prev,
        onion_ghosts_next,
        curve_property,
        curve_value,
        review_score,
        review_rounds: project.review_rounds,
        render_frames,
        render_duration_ms,
        video_format: req.render.video_format.clone(),
        sequence_only: req.render.sequence_only,
        memory_estimate_bytes,
        delivered_frames: clip.frames.len(),
        delivered_duration_ms: clip.duration_ms(),
        unique_stills: clip.unique_stills(),
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: 1280x720 @12fps walk
    /// cycle, frames 0..=11, review 6 refused then 9 passes,
    /// transform-mask translate_x sampled at frame 5, onion ghosts
    /// around frame 6.
    fn demo_request() -> KritaAnimationRequest {
        KritaAnimationRequest {
            name: "krita-animation-demo".to_string(),
            width_px: 1280,
            height_px: 720,
            fps: 12,
            clip_start_frame: 0,
            clip_end_frame: 11,
            background: "canvas_colour".to_string(),
            storyboard: vec![KritaShotSpec {
                index: 0,
                note: "walk cycle, camera static".to_string(),
                frame_ref: Some(0),
            }],
            layers: vec![KritaLayerSpec {
                name: "walk".to_string(),
                pinned: true,
                onion_skin: true,
                semi_transparent: true,
                frames: vec![
                    KritaFrameSpec {
                        index: 0,
                        kind: "blank".to_string(),
                        keyframe: true,
                        label: Some("blue".to_string()),
                        image: Some("f0.png".to_string()),
                    },
                    KritaFrameSpec {
                        index: 3,
                        kind: "hold".to_string(),
                        keyframe: false,
                        label: None,
                        image: None,
                    },
                    KritaFrameSpec {
                        index: 6,
                        kind: "duplicate".to_string(),
                        keyframe: true,
                        label: Some("green".to_string()),
                        image: Some("f6.png".to_string()),
                    },
                ],
            }],
            onion: None,
            onion_ghost_frame: Some(6),
            curve: Some(KritaCurveSpec {
                property: "translate_x".to_string(),
                interp: "bezier".to_string(),
                keys: vec![
                    KritaCurveKeySpec {
                        frame: 0,
                        value: 0.0,
                    },
                    KritaCurveKeySpec {
                        frame: 11,
                        value: 110.0,
                    },
                ],
            }),
            curve_sample_frame: Some(5),
            review_scores: vec![6, 9],
            render: KritaRenderSpec {
                first_frame: 0,
                last_frame: 11,
                width_px: 1280,
                height_px: 720,
                fps: 12,
                sequence_only: false,
                only_unique_frames: false,
                video_format: "mp4".to_string(),
                scaling_filter: "bicubic".to_string(),
                include_audio: false,
                delete_sequence_after: false,
                transparent_video: false,
            },
            memory_budget_bytes: Some(1 << 30),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn krita_animation_demo_delivers() {
        let r = run_krita_animation(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.clip_frames, 12);
        assert_eq!(r.duration_ms, 1000);
        assert_eq!(r.delivered_frames, 12);
        assert_eq!(r.delivered_duration_ms, 1000);
        assert_eq!(
            r.unique_stills,
            vec!["f0.png".to_string(), "f6.png".to_string()]
        );
        assert_eq!(r.onion_ghosts_prev, vec![5]);
        assert_eq!(r.onion_ghosts_next, vec![7]);
        assert_eq!(r.curve_property.as_deref(), Some("translate_x"));
        // Bezier ease at frame 5 of 0..=11, 0 -> 110: ~47.5.
        assert!((r.curve_value.unwrap() - 47.5).abs() < 0.1);
        assert_eq!((r.review_score, r.review_rounds), (9, 2));
        assert_eq!(r.memory_estimate_bytes, 44_236_800);
        assert_eq!(r.render_frames, 12);
    }

    #[test]
    fn krita_animation_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_scores = vec![6];
        assert_eq!(run_krita_animation(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn krita_animation_three_failed_reviews_cancel() {
        let mut req = demo_request();
        req.review_scores = vec![5, 5, 5];
        assert_eq!(
            run_krita_animation(req).unwrap_err().mcp_kind(),
            "cancelled"
        );
    }

    #[test]
    fn krita_animation_no_memory_budget_is_not_measured() {
        let mut req = demo_request();
        req.memory_budget_bytes = None;
        assert_eq!(
            run_krita_animation(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn krita_animation_oversize_and_transparent_video_are_input() {
        let mut req = demo_request();
        req.render.width_px = 3840;
        assert_eq!(run_krita_animation(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request();
        req.render.transparent_video = true;
        assert_eq!(run_krita_animation(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn krita_animation_unknown_names_are_input() {
        let mut req = demo_request();
        req.layers[0].frames[0].kind = "tween".to_string();
        assert_eq!(run_krita_animation(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request();
        req.render.video_format = "avi".to_string();
        assert_eq!(run_krita_animation(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request();
        req.curve.as_mut().unwrap().property = "skew".to_string();
        assert_eq!(run_krita_animation(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn krita_animation_draw_and_kra_stay_refused() {
        let p = KritaProject::new();
        assert_eq!(p.draw().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            p.import_kra("scene.kra").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            OnionSkin::default().render().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}
