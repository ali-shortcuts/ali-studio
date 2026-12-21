//! Glaxnimate wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port of Glaxnimate's code
//! (Glaxnimate is GPL-3.0-or-later per secondary sources, LICENSE
//! not read verbatim; reference only). No Glaxnimate code, parser,
//! format, or asset was copied, vendored, linked, or translated,
//! and no `glaxnimate` binary is invoked. This is not a clone and
//! not an importer.
//!
//! Shape modelled here: canvas (fps 1..=120, duration on a frame
//! boundary) -> layer stack bottom->top (shape / text / group /
//! precomp, depth <= 8, cycle refused) with keyframe tracks and
//! tweening as a pure function of frame, motion paths, masking as
//! a layer relationship, gradient stops as data -> review gate
//! (bar 8/10, max 3 rounds) -> export plan -> deliver (verified
//! only from a caller-supplied measured duration, ±150 ms). The
//! main value is the Lottie bridge: Lottie JSON routes to the
//! existing `lottie-author` + `lottie-render` (light build) shapes,
//! animated SVG to Lane A, GIF/WebP/spritesheet to plans as data,
//! MP4 to the engine render/export under a reels/shorts/tiktok
//! preset, Rive to the existing `rive` shape. One-clip rule: the
//! animation enters Timeline v0.2 as one clip.
//!
//! Honest refusals (`Unsupported`, never called): rendering (no
//! vector rasteriser), native Glaxnimate JSON load/save,
//! `.aep`/`.aepx` import, `.riv` decoding, image tracing, mask
//! render, Python scripting/plugins, and `transcribe` (no weights).
//! A spec whose `operation` asks for one of those is refused
//! `unsupported` after the project itself validates, so the refusal
//! names the missing capability, not the input.
//!
//! DEDUP at merge: the work dir's `GlaxError` / `ErrorKind` and its
//! local review counter are dropped; the crate's single
//! `driver_common::DriverError` is used (`Cancelled` is a unit
//! variant, so cancelled messages are not preserved), the review
//! gate is the shared `rust_form::ReviewGate` / `AxisScore`
//! (scores 1..=10, so 0 is now `Input`), results use the crate's
//! `rust_form::Result` alias, and the `video_mp4` delivery preset
//! goes through `tools::export::lookup_preset` (spec §4).

pub mod export;
pub mod layers;
pub mod project;
pub mod track;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use export::ExportKind;
use layers::{GlaxLayer, GroupLayer, LayerCommon, PrecompLayer, ShapeKind, ShapeLayer, TextLayer};
use project::{GlaxCanvas, GlaxProject, State};
use track::{Color, Ease, Fill, Gradient, GradientStop, KeyTrack, Keyframe, MotionPath, Point};

pub use export::{route_export, ExportKind as GlaxExportKind, ExportPlan as GlaxExportPlan};
pub use layers::{
    GlaxLayer as GlaxnimateLayer, GroupLayer as GlaxGroupLayer, LayerCommon as GlaxLayerCommon,
    PrecompLayer as GlaxPrecompLayer, ShapeKind as GlaxShapeKind, ShapeLayer as GlaxShapeLayer,
    TextLayer as GlaxTextLayer, MAX_PRECOMP_DEPTH,
};
pub use project::{
    GlaxCanvas as GlaxnimateCanvas, GlaxProject as GlaxnimateProject, LayerState as GlaxLayerState,
    State as GlaxState,
};
pub use track::{
    Color as GlaxColor, Ease as GlaxEase, Fill as GlaxFill, Gradient as GlaxGradient,
    GradientStop as GlaxGradientStop, KeyTrack as GlaxKeyTrack, Keyframe as GlaxKeyframe,
    MotionPath as GlaxMotionPath, Point as GlaxPoint,
};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_true() -> bool {
    true
}

fn default_linear() -> String {
    "linear".to_string()
}

/// One keyframe, as written in the CLI spec. `ease` is
/// `linear` | `hold` | `bezier`; `bezier` needs `bezier: [x1,y1,x2,y2]`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxKeySpec {
    pub frame: u32,
    pub value: f64,
    #[serde(default = "default_linear")]
    pub ease: String,
    #[serde(default)]
    pub bezier: Option<[f64; 4]>,
}

/// Motion along a cubic-bezier path, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxMotionPathSpec {
    pub p0: [f64; 2],
    pub p1: [f64; 2],
    pub p2: [f64; 2],
    pub p3: [f64; 2],
    pub progress_keys: Vec<GlaxKeySpec>,
}

/// One gradient stop, as written in the CLI spec (`color` is RGB).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxGradientStopSpec {
    pub offset: f64,
    pub color: [u8; 3],
}

/// A canvas, as written in the CLI spec (also a precomp's canvas).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxCanvasSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: u64,
}

/// One layer, as written in the CLI spec. `kind` is
/// `shape` | `text` | `group` | `precomp`; shape layers name a
/// `shape` (`rect` | `ellipse` | `path` | `bezier`) plus its
/// geometry, text layers carry `text` / `font_name` / `size` (and
/// the caller-supplied `font_file`), groups carry `children`, and
/// precomps carry `reference_id` / `canvas` / `children`. Empty
/// key lists mean the constant default (opacity 1, x/y 0).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxLayerSpec {
    pub name: String,
    pub kind: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub opacity_keys: Vec<GlaxKeySpec>,
    #[serde(default)]
    pub x_keys: Vec<GlaxKeySpec>,
    #[serde(default)]
    pub y_keys: Vec<GlaxKeySpec>,
    #[serde(default)]
    pub motion_path: Option<GlaxMotionPathSpec>,
    #[serde(default)]
    pub mask_target: Option<String>,
    #[serde(default)]
    pub shape: Option<String>,
    #[serde(default)]
    pub rect_width: Option<f64>,
    #[serde(default)]
    pub rect_height: Option<f64>,
    #[serde(default)]
    pub rx: Option<f64>,
    #[serde(default)]
    pub ry: Option<f64>,
    #[serde(default)]
    pub points: Vec<[f64; 2]>,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub bezier_points: Option<[[f64; 2]; 4]>,
    /// Solid fill (RGB); mutually exclusive with `gradient_stops`.
    #[serde(default)]
    pub fill_color: Option<[u8; 3]>,
    #[serde(default)]
    pub gradient_stops: Vec<GlaxGradientStopSpec>,
    #[serde(default)]
    pub stroke_color: Option<[u8; 3]>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub font_name: Option<String>,
    #[serde(default)]
    pub font_file: Option<String>,
    #[serde(default)]
    pub size: Option<f64>,
    #[serde(default)]
    pub children: Vec<GlaxLayerSpec>,
    #[serde(default)]
    pub reference_id: Option<String>,
    #[serde(default)]
    pub canvas: Option<GlaxCanvasSpec>,
}

/// One Glaxnimate project run: canvas -> layers -> keyframed ->
/// review -> export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxnimateRequest {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: u64,
    /// Layer stack, bottom -> top.
    pub layers: Vec<GlaxLayerSpec>,
    /// Frames to report flattened layer states for (pure f(frame)).
    #[serde(default)]
    pub sample_frames: Vec<u32>,
    /// One score (1..=10) per review round, in order; pass needs
    /// >= 8, at most 3 rounds, and no rounds after a pass.
    pub review_scores: Vec<u8>,
    /// Export: lottie_json | animated_svg | gif | webp |
    /// video_mp4 | spritesheet | rive.
    pub export_kind: String,
    /// Delivery preset (reels | shorts | tiktok); `video_mp4` only.
    #[serde(default)]
    pub preset: Option<String>,
    /// Caller-measured export duration in ms (absent: not_measured).
    #[serde(default)]
    pub measured_ms: Option<u64>,
    /// `workflow` (default), or a refused operation: render |
    /// load_native_json | save_native_json | import_aep |
    /// decode_riv | image_trace | render_mask | run_python_script |
    /// transcribe.
    #[serde(default)]
    pub operation: Option<String>,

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

/// One layer's state at a sampled frame, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxLayerStateOut {
    pub name: String,
    pub kind: String,
    pub depth: usize,
    pub visible: bool,
    pub opacity: f64,
    pub x: f64,
    pub y: f64,
    pub mask_target: Option<String>,
}

/// Flattened layer states at one sampled frame, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxSample {
    pub frame: u32,
    pub layers: Vec<GlaxLayerStateOut>,
}

/// The export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxnimateExport {
    pub kind: String,
    pub route: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u32,
    pub duration_ms: u64,
    pub preset: Option<String>,
    pub ffmpeg_command: Option<String>,
    pub timeline_clips: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlaxnimateResult {
    pub name: String,
    pub state: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: u64,
    pub frames: u32,
    /// Top-level layers (bottom -> top).
    pub layers: usize,
    pub samples: Vec<GlaxSample>,
    /// Last review score submitted (the passing one).
    pub review_score: u8,
    pub review_rounds: u8,
    pub export: GlaxnimateExport,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_ease(spec: &GlaxKeySpec) -> Result<Ease> {
    match spec.ease.as_str() {
        "linear" | "Linear" if spec.bezier.is_none() => Ok(Ease::Linear),
        "hold" | "Hold" if spec.bezier.is_none() => Ok(Ease::Hold),
        "bezier" | "Bezier" => match spec.bezier {
            Some([x1, y1, x2, y2]) => Ok(Ease::Bezier { x1, y1, x2, y2 }),
            None => Err(DriverError::Input(
                "bezier ease needs bezier: [x1, y1, x2, y2]".into(),
            )),
        },
        "linear" | "Linear" | "hold" | "Hold" => Err(DriverError::Input(
            "bezier control points given for a non-bezier ease".into(),
        )),
        other => Err(DriverError::Input(format!(
            "unknown ease {other:?} (linear | hold | bezier)"
        ))),
    }
}

fn parse_track(keys: &[GlaxKeySpec], fallback: f64) -> Result<KeyTrack<f64>> {
    if keys.is_empty() {
        return Ok(KeyTrack::constant(fallback));
    }
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        if !k.value.is_finite() {
            return Err(DriverError::Input("key values must be finite".into()));
        }
        out.push(Keyframe {
            frame: k.frame,
            value: k.value,
            ease: parse_ease(k)?,
        });
    }
    KeyTrack::new(out)
}

fn point(p: [f64; 2]) -> Point {
    Point { x: p[0], y: p[1] }
}

fn parse_common(spec: &GlaxLayerSpec) -> Result<LayerCommon> {
    let mut common = LayerCommon::new(&spec.name);
    common.visible = spec.visible;
    common.opacity = parse_track(&spec.opacity_keys, 1.0)?;
    common.x = parse_track(&spec.x_keys, 0.0)?;
    common.y = parse_track(&spec.y_keys, 0.0)?;
    common.mask_target = spec.mask_target.clone();
    if let Some(mp) = &spec.motion_path {
        common.motion_path = Some(MotionPath {
            p0: point(mp.p0),
            p1: point(mp.p1),
            p2: point(mp.p2),
            p3: point(mp.p3),
            progress: parse_track(&mp.progress_keys, 0.0)?,
        });
    }
    Ok(common)
}

fn parse_fill(spec: &GlaxLayerSpec) -> Result<Fill> {
    match (spec.fill_color, spec.gradient_stops.is_empty()) {
        (Some(_), false) => Err(DriverError::Input(format!(
            "layer '{}': fill_color and gradient_stops are mutually exclusive",
            spec.name
        ))),
        (Some([r, g, b]), true) => Ok(Fill::Solid(Color::rgb(r, g, b))),
        (None, false) => Ok(Fill::Gradient(Gradient {
            stops: spec
                .gradient_stops
                .iter()
                .map(|s| GradientStop {
                    offset: s.offset,
                    color: Color::rgb(s.color[0], s.color[1], s.color[2]),
                })
                .collect(),
        })),
        (None, true) => Ok(Fill::None),
    }
}

fn parse_shape(spec: &GlaxLayerSpec) -> Result<ShapeKind> {
    let need = |v: Option<f64>, field: &str| {
        v.ok_or_else(|| DriverError::Input(format!("layer '{}': shape needs {field}", spec.name)))
    };
    match spec.shape.as_deref() {
        Some("rect") => Ok(ShapeKind::Rect {
            width: need(spec.rect_width, "rect_width")?,
            height: need(spec.rect_height, "rect_height")?,
        }),
        Some("ellipse") => Ok(ShapeKind::Ellipse {
            rx: need(spec.rx, "rx")?,
            ry: need(spec.ry, "ry")?,
        }),
        Some("path") => Ok(ShapeKind::Path {
            points: spec.points.iter().map(|p| point(*p)).collect(),
            closed: spec.closed,
        }),
        Some("bezier") => match spec.bezier_points {
            Some([p0, p1, p2, p3]) => Ok(ShapeKind::Bezier {
                p0: point(p0),
                p1: point(p1),
                p2: point(p2),
                p3: point(p3),
            }),
            None => Err(DriverError::Input(format!(
                "layer '{}': bezier shape needs bezier_points",
                spec.name
            ))),
        },
        Some(other) => Err(DriverError::Input(format!(
            "unknown shape {other:?} (rect | ellipse | path | bezier)"
        ))),
        None => Err(DriverError::Input(format!(
            "layer '{}': shape layer needs a shape",
            spec.name
        ))),
    }
}

fn parse_layer(spec: &GlaxLayerSpec) -> Result<GlaxLayer> {
    let common = parse_common(spec)?;
    match spec.kind.as_str() {
        "shape" => Ok(GlaxLayer::Shape(ShapeLayer {
            common,
            shape: parse_shape(spec)?,
            fill: parse_fill(spec)?,
            stroke: spec.stroke_color.map(|[r, g, b]| Color::rgb(r, g, b)),
        })),
        "text" => Ok(GlaxLayer::Text(TextLayer {
            common,
            text: spec.text.clone().ok_or_else(|| {
                DriverError::Input(format!("layer '{}': text layer needs text", spec.name))
            })?,
            font_name: spec.font_name.clone().ok_or_else(|| {
                DriverError::Input(format!("layer '{}': text layer needs font_name", spec.name))
            })?,
            font_file: spec.font_file.clone(),
            size: spec.size.ok_or_else(|| {
                DriverError::Input(format!("layer '{}': text layer needs size", spec.name))
            })?,
        })),
        "group" => Ok(GlaxLayer::Group(GroupLayer {
            common,
            children: spec
                .children
                .iter()
                .map(parse_layer)
                .collect::<Result<Vec<_>>>()?,
        })),
        "precomp" => {
            let canvas = spec.canvas.as_ref().ok_or_else(|| {
                DriverError::Input(format!("layer '{}': precomp needs canvas", spec.name))
            })?;
            Ok(GlaxLayer::Precomp(PrecompLayer {
                common,
                reference_id: spec.reference_id.clone().ok_or_else(|| {
                    DriverError::Input(format!("layer '{}': precomp needs reference_id", spec.name))
                })?,
                canvas: GlaxCanvas {
                    width: canvas.width,
                    height: canvas.height,
                    fps: canvas.fps,
                    duration_ms: canvas.duration_ms,
                },
                layers: spec
                    .children
                    .iter()
                    .map(parse_layer)
                    .collect::<Result<Vec<_>>>()?,
            }))
        }
        other => Err(DriverError::Input(format!(
            "unknown layer kind {other:?} (shape | text | group | precomp)"
        ))),
    }
}

fn parse_export_kind(kind: &str) -> Result<ExportKind> {
    match kind {
        "lottie_json" | "lottie" => Ok(ExportKind::LottieJson),
        "animated_svg" | "svg" => Ok(ExportKind::AnimatedSvg),
        "gif" => Ok(ExportKind::Gif),
        "webp" => Ok(ExportKind::WebP),
        "video_mp4" | "mp4" => Ok(ExportKind::VideoMp4),
        "spritesheet" => Ok(ExportKind::Spritesheet),
        "rive" => Ok(ExportKind::Rive),
        other => Err(DriverError::Input(format!(
            "unknown export kind {other:?} (lottie_json | animated_svg | gif | webp | video_mp4 | spritesheet | rive)"
        ))),
    }
}

/// A refused operation, by name; `None` for the normal workflow.
fn refused_operation(project: &GlaxProject, operation: Option<&str>) -> Option<Result<()>> {
    match operation {
        None | Some("workflow") => None,
        Some("render") => Some(project.render()),
        Some("load_native_json") => Some(project.load_native_json()),
        Some("save_native_json") => Some(project.save_native_json()),
        Some("import_aep") => Some(project.import_aep()),
        Some("decode_riv") => Some(project.decode_riv()),
        Some("image_trace") => Some(project.image_trace()),
        Some("render_mask") => Some(project.render_mask()),
        Some("run_python_script") => Some(project.run_python_script()),
        Some("transcribe") => Some(project.transcribe()),
        Some(other) => Some(Err(DriverError::Input(format!(
            "unknown operation {other:?} (workflow | render | load_native_json | save_native_json | import_aep | decode_riv | image_trace | render_mask | run_python_script | transcribe)"
        )))),
    }
}

pub fn run_glaxnimate(mut req: GlaxnimateRequest) -> Result<GlaxnimateResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "glaxnimate", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    if req.name.trim().is_empty() {
        return Err(DriverError::Input("name must not be empty".into()));
    }
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "review_scores needs at least one score".into(),
        ));
    }
    let kind = parse_export_kind(&req.export_kind)?;
    let mut project = GlaxProject::new();
    project.set_canvas(GlaxCanvas {
        width: req.width,
        height: req.height,
        fps: req.fps,
        duration_ms: req.duration_ms,
    })?;
    let layers = req
        .layers
        .iter()
        .map(parse_layer)
        .collect::<Result<Vec<_>>>()?;
    let top_layers = layers.len();
    project.add_layers(layers)?;
    project.mark_keyframed()?;

    // Refused operations are named only after the project itself
    // validates, so the refusal is about the capability.
    if let Some(refusal) = refused_operation(&project, req.operation.as_deref()) {
        refusal?;
    }

    let frames = project.canvas.as_ref().unwrap().frame_count();
    let mut samples = Vec::with_capacity(req.sample_frames.len());
    for &frame in &req.sample_frames {
        if frame > frames {
            return Err(DriverError::Input(format!(
                "sample frame {frame} is past the last frame {frames}"
            )));
        }
        samples.push(GlaxSample {
            frame,
            layers: project
                .frame_state(frame)
                .into_iter()
                .map(|s| GlaxLayerStateOut {
                    name: s.name,
                    kind: s.kind.to_string(),
                    depth: s.depth,
                    visible: s.visible,
                    opacity: s.opacity,
                    x: s.position.x,
                    y: s.position.y,
                    mask_target: s.mask_target,
                })
                .collect(),
        });
    }

    let mut review_score = 0u8;
    for (i, &score) in req.review_scores.iter().enumerate() {
        review_score = score;
        if project.review(score)? {
            if i + 1 != req.review_scores.len() {
                return Err(DriverError::Input(
                    "review_scores continue after a passing round".into(),
                ));
            }
            break;
        }
        if i + 1 == req.review_scores.len() {
            return Err(DriverError::Input(format!(
                "review score {score} is below the bar {REVIEW_BAR}/10 after {} round(s); revise and resubmit",
                project.review_rounds()
            )));
        }
    }

    let preset = match &req.preset {
        Some(name) => Some(lookup_preset(name)?),
        None => None,
    };
    let plan = project.plan_export(kind, preset)?;
    project.deliver(req.measured_ms)?;
    Ok(GlaxnimateResult {
        name: req.name,
        state: format!("{:?}", State::Delivered),
        width: req.width,
        height: req.height,
        fps: req.fps,
        duration_ms: req.duration_ms,
        frames,
        layers: top_layers,
        samples,
        review_score,
        review_rounds: project.review_rounds(),
        export: GlaxnimateExport {
            kind: plan.kind.name().to_string(),
            route: plan.route.to_string(),
            width: plan.width,
            height: plan.height,
            fps: plan.fps,
            frames: plan.frames,
            duration_ms: plan.duration_ms,
            preset: plan.preset,
            ffmpeg_command: plan.ffmpeg_command,
            timeline_clips: plan.timeline_clips,
        },
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn key(frame: u32, value: f64, ease: &str) -> GlaxKeySpec {
        GlaxKeySpec {
            frame,
            value,
            ease: ease.to_string(),
            bezier: None,
        }
    }

    fn blank_layer(name: &str, kind: &str) -> GlaxLayerSpec {
        GlaxLayerSpec {
            name: name.to_string(),
            kind: kind.to_string(),
            visible: true,
            opacity_keys: vec![],
            x_keys: vec![],
            y_keys: vec![],
            motion_path: None,
            mask_target: None,
            shape: None,
            rect_width: None,
            rect_height: None,
            rx: None,
            ry: None,
            points: vec![],
            closed: false,
            bezier_points: None,
            fill_color: None,
            gradient_stops: vec![],
            stroke_color: None,
            text: None,
            font_name: None,
            font_file: None,
            size: None,
            children: vec![],
            reference_id: None,
            canvas: None,
        }
    }

    /// The work dir's demo, as a CLI spec: 640x360@30, 60 frames;
    /// ball tweens x 0->600 with bezier ease, opacity 0->1; label
    /// follows a motion path (0,300)->(300,150)->(600,300); review
    /// 6/10 fails, 9/10 passes; Lottie export plan.
    fn demo_request() -> GlaxnimateRequest {
        let mut ball = blank_layer("ball", "shape");
        ball.shape = Some("ellipse".to_string());
        ball.rx = Some(20.0);
        ball.ry = Some(20.0);
        ball.gradient_stops = vec![
            GlaxGradientStopSpec {
                offset: 0.0,
                color: [255, 0, 0],
            },
            GlaxGradientStopSpec {
                offset: 1.0,
                color: [0, 0, 255],
            },
        ];
        ball.x_keys = vec![
            GlaxKeySpec {
                frame: 0,
                value: 0.0,
                ease: "bezier".to_string(),
                bezier: Some([0.42, 0.0, 0.58, 1.0]),
            },
            key(60, 600.0, "linear"),
        ];
        ball.opacity_keys = vec![key(0, 0.0, "linear"), key(30, 1.0, "hold")];
        let mut label = blank_layer("label", "text");
        label.text = Some("Ali Studio".to_string());
        label.font_name = Some("DejaVu Sans".to_string());
        label.font_file = Some("/caller/fonts/DejaVuSans.ttf".to_string());
        label.size = Some(32.0);
        label.motion_path = Some(GlaxMotionPathSpec {
            p0: [0.0, 300.0],
            p1: [200.0, 100.0],
            p2: [400.0, 100.0],
            p3: [600.0, 300.0],
            progress_keys: vec![key(0, 0.0, "linear"), key(60, 1.0, "linear")],
        });
        GlaxnimateRequest {
            name: "glaxnimate-demo".to_string(),
            width: 640,
            height: 360,
            fps: 30,
            duration_ms: 2000,
            layers: vec![ball, label],
            sample_frames: vec![0, 30, 60],
            review_scores: vec![6, 9],
            export_kind: "lottie_json".to_string(),
            preset: None,
            measured_ms: Some(2000),
            operation: None,
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn glaxnimate_demo_delivers() {
        let r = run_glaxnimate(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!((r.width, r.height, r.fps), (640, 360, 30));
        assert_eq!(r.duration_ms, 2000);
        assert_eq!(r.frames, 60);
        assert_eq!(r.layers, 2);
        assert_eq!(r.review_score, 9);
        assert_eq!(r.review_rounds, 2);
        assert_eq!(r.export.kind, "lottie_json");
        assert!(r.export.route.contains("lottie-author"));
        assert!(r.export.route.contains("lottie-render"));
        assert_eq!(r.export.timeline_clips, 1);
        assert_eq!(r.export.preset, None);
        // Bezier ease-in-out: ball is at the midpoint at frame 30.
        let mid = &r.samples[1];
        assert_eq!(mid.frame, 30);
        assert!((mid.layers[0].x - 300.0).abs() < 1e-6);
        assert_eq!(mid.layers[0].opacity, 1.0);
        assert!((mid.layers[1].x - 300.0).abs() < 1e-9);
        assert!((mid.layers[1].y - 150.0).abs() < 1e-9);
        assert_eq!(r.samples[2].layers[1].x, 600.0);
    }

    #[test]
    fn glaxnimate_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_scores = vec![5];
        assert_eq!(run_glaxnimate(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn glaxnimate_three_failed_rounds_cancel() {
        let mut req = demo_request();
        req.review_scores = vec![5, 7, 7];
        assert_eq!(run_glaxnimate(req).unwrap_err(), DriverError::Cancelled);
    }

    #[test]
    fn glaxnimate_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_glaxnimate(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn glaxnimate_wrong_measurement_fails_delivery() {
        let mut req = demo_request();
        req.measured_ms = Some(2600);
        assert_eq!(run_glaxnimate(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn glaxnimate_mp4_uses_lookup_preset() {
        let mut req = demo_request();
        req.export_kind = "video_mp4".to_string();
        req.preset = Some("reels".to_string());
        let r = run_glaxnimate(req).unwrap();
        assert_eq!(r.export.preset.as_deref(), Some("reels"));
        assert!(r.export.ffmpeg_command.unwrap().contains("scale=1080:1920"));
    }

    #[test]
    fn glaxnimate_unknown_preset_is_unsupported() {
        let mut req = demo_request();
        req.export_kind = "video_mp4".to_string();
        req.preset = Some("4k".to_string());
        assert_eq!(run_glaxnimate(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn glaxnimate_mp4_without_preset_is_input() {
        let mut req = demo_request();
        req.export_kind = "video_mp4".to_string();
        assert_eq!(run_glaxnimate(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn glaxnimate_missing_font_file_is_missing_tool() {
        let mut req = demo_request();
        req.layers[1].font_file = None;
        assert_eq!(run_glaxnimate(req).unwrap_err().mcp_kind(), "missing_tool");
    }

    #[test]
    fn glaxnimate_render_operation_is_unsupported() {
        let mut req = demo_request();
        req.operation = Some("render".to_string());
        assert_eq!(run_glaxnimate(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn glaxnimate_unknown_export_kind_is_input() {
        let mut req = demo_request();
        req.export_kind = "swf".to_string();
        assert_eq!(run_glaxnimate(req).unwrap_err().mcp_kind(), "input");
    }
}
