//! Piskel wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port of Piskel's code
//! (Piskel, Apache-2.0). No Piskel code, text, asset or preset was
//! copied, vendored, installed or run, and this module must never
//! be labelled a port, clone, or importer. Frames are
//! caller-supplied stills; nothing here draws pixels or encodes a
//! GIF/PNG — exports are plans (data).
//!
//! Shape modelled here:
//! - sprite document (canvas + fps + ordered layers, top first,
//!   every layer holding the same frames) -> frame/layer list
//!   arithmetic -> preview timing plan (hidden frames skipped in
//!   preview, included in export) -> review gate (shared gate,
//!   bar 8/10, max 3 rounds, 3rd failure -> Cancelled) -> export
//!   plan (GIF / PNG spritesheet / PixiJS movie / single-frame
//!   PNG) -> deliver (verified only from a caller-supplied
//!   measured duration +-150 ms).
//!
//! Honest refusals (`Unsupported`, never faked): pixel drawing /
//! rasterisation, transforms, GIF encoding, spritesheet
//! rendering, `.piskel` import/export (a `.piskel` frame path or
//! an export kind of `piskel` refuses), onion-skin rendering,
//! preview playback, and `transcribe`.
//!
//! DEDUP at merge (see submodule docs): local `Error`/`Result`
//! dropped for the single `DriverError` (String variants,
//! `Cancelled` unit) via `crate::rust_form::Result`; inline review
//! counter dropped for the shared `ReviewGate`/`AxisScore`. No
//! export preset exists in this shape and the merge checklist
//! names none, so `lookup_preset` is not used.

pub mod project;
pub mod sprite;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use project::{PiskelProject, State};
use sprite::{ExportKind, ExportPlan, Frame, FrameImage, Layer};

pub use project::{
    PiskelProject as PiskelWorkflow, Receipt as PiskelReceipt, State as PiskelState,
    DELIVERY_TOLERANCE_MS, MAX_REVIEW_ROUNDS, REVIEW_BAR,
};
pub use sprite::{
    ExportKind as PiskelExportKind, ExportPlan as PiskelExportPlan, Frame as PiskelFrame,
    FrameImage as PiskelFrameImage, Layer as PiskelLayer, PiskelSprite, MAX_FPS, MAX_SHEET_SCALE,
};

fn default_true() -> bool {
    true
}
fn default_opacity() -> f32 {
    1.0
}
fn default_scale() -> u32 {
    1
}
fn default_export_kind() -> String {
    "gif".to_string()
}

/// One frame cell, as written in the CLI spec. `path: null` (or
/// absent) is an empty cell — the shape never invents pixels, and
/// an empty cell blocks delivery as `not_measured`. Declared
/// `width`/`height` default to the canvas and are checked against
/// it. A `.piskel` path refuses `unsupported` (never imported).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PiskelFrameSpec {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// Preview-only visibility; export still includes the frame.
    #[serde(default = "default_true")]
    pub visible_in_preview: bool,
}

/// One layer, as written in the CLI spec. Layers are ordered top
/// first in request order; every layer holds the same frame count.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PiskelLayerSpec {
    pub name: String,
    /// 0.0..=1.0; out of range refuses `input`, never clamped.
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub frames: Vec<PiskelFrameSpec>,
}

/// The export plan request. `kind` is `gif` | `spritesheet` |
/// `pixi` | `single_png`; `piskel` refuses `unsupported`
/// (`.piskel` export is never written). `colours` is required for
/// `gif` (it decides the transparency rule); `columns` defaults
/// to the best-fit grid; `scale` is 1..=32, pixels replicated,
/// never smoothed; `frame` (0-based) selects the single PNG.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PiskelExportSpec {
    #[serde(default = "default_export_kind")]
    pub kind: String,
    #[serde(default)]
    pub colours: Option<u32>,
    #[serde(default = "default_true")]
    pub looping: bool,
    #[serde(default)]
    pub columns: Option<u32>,
    #[serde(default = "default_scale")]
    pub scale: u32,
    #[serde(default)]
    pub frame: Option<usize>,
}

impl Default for PiskelExportSpec {
    fn default() -> Self {
        Self {
            kind: default_export_kind(),
            colours: None,
            looping: true,
            columns: None,
            scale: 1,
            frame: None,
        }
    }
}

/// One Piskel sprite run: document -> preview -> review -> export
/// plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PiskelRequest {
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub width: u32,
    pub height: u32,
    /// Stored frame rate, 1..=120.
    pub fps: u32,
    /// Authoring-only onion-skin flag; never rendered or exported.
    #[serde(default)]
    pub onion_skin: bool,
    pub layers: Vec<PiskelLayerSpec>,
    /// Preview sample times in ms; each resolves to the frame the
    /// preview shows then (hidden frames skipped, looping).
    #[serde(default)]
    pub preview_at_ms: Vec<u64>,
    /// Review scores 0..=10, one per round, in order (pass needs
    /// >= 8; the 3rd failed round cancels). At least one required.
    pub review_scores: Vec<u8>,
    #[serde(default)]
    pub export: PiskelExportSpec,
    /// Caller-measured duration in ms (absent: not_measured).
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

/// The export plan, as reported. Kind-specific fields are `None`
/// for the other kinds. No file is produced.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PiskelExport {
    pub kind: String,
    pub filename: String,
    /// Frames included in the export — hidden frames included.
    pub frame_count: usize,
    pub fps: u32,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looping: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colours: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transparent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub white_background: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour_warning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<usize>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PiskelResult {
    pub state: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub layers: usize,
    pub frames: usize,
    /// Frame indexes hidden from preview (still exported).
    pub hidden_frames: Vec<usize>,
    pub visible_frames: Vec<usize>,
    /// Frame shown at each requested `preview_at_ms`, in order.
    pub preview_frames: Vec<usize>,
    pub duration_ms: u64,
    pub review_score: u8,
    pub review_rounds: u8,
    pub export: PiskelExport,
    pub planned_ms: u64,
    pub measured_ms: u64,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn build_sprite(req: &PiskelRequest) -> Result<PiskelSprite> {
    let mut layers = Vec::with_capacity(req.layers.len());
    for spec in &req.layers {
        let mut frames = Vec::with_capacity(spec.frames.len());
        for frame in &spec.frames {
            let image = match &frame.path {
                None => None,
                Some(path) => {
                    if path.to_ascii_lowercase().ends_with(".piskel") {
                        return Err(DriverError::Unsupported(format!(
                            ".piskel import is not implemented in this Rust-form shape; {path:?} is never read — frames are caller-supplied stills"
                        )));
                    }
                    Some(FrameImage::new(
                        path.clone(),
                        frame.width.unwrap_or(req.width),
                        frame.height.unwrap_or(req.height),
                    ))
                }
            };
            frames.push(Frame {
                image,
                visible_in_preview: frame.visible_in_preview,
            });
        }
        layers.push(Layer {
            name: spec.name.clone(),
            opacity: spec.opacity,
            frames,
        });
    }
    let sprite = PiskelSprite {
        width: req.width,
        height: req.height,
        fps: req.fps,
        title: req.title.clone(),
        description: req.description.clone(),
        layers,
        onion_skin: req.onion_skin,
        current_layer: 0,
        current_frame: 0,
    };
    sprite.validate()?;
    Ok(sprite)
}

fn plan_export(
    sprite: &PiskelSprite,
    spec: &PiskelExportSpec,
) -> Result<(ExportPlan, PiskelExport)> {
    let plan = match spec.kind.as_str() {
        "gif" | "GIF" => {
            let colours = spec.colours.ok_or_else(|| {
                DriverError::Input(
                    "gif export needs `colours` (it decides the transparency rule)".into(),
                )
            })?;
            sprite.plan_gif(colours, spec.looping)?
        }
        "spritesheet" | "sprite_sheet" | "sheet" => {
            sprite.plan_spritesheet(spec.columns, spec.scale)?
        }
        "pixi" | "pixijs" | "PixiJS" => sprite.plan_pixi(spec.columns, spec.scale)?,
        "single_png" | "single-png" | "png" => sprite.plan_single_png(spec.frame.unwrap_or(0))?,
        // Known workflow operations this shape refuses honestly.
        "piskel" | ".piskel" => return sprite.export_piskel().map(|()| unreachable!()),
        other => {
            return Err(DriverError::Input(format!(
                "unknown export kind {other:?} (gif | spritesheet | pixi | single_png)"
            )))
        }
    };
    let mut out = PiskelExport {
        kind: String::new(),
        filename: plan.filename.clone(),
        frame_count: plan.frame_count,
        fps: plan.fps,
        duration_ms: plan.duration_ms,
        width: plan.width,
        height: plan.height,
        looping: None,
        colours: None,
        transparent: None,
        white_background: None,
        colour_warning: None,
        columns: None,
        rows: None,
        scale: None,
        frame: None,
    };
    match plan.kind.clone() {
        ExportKind::Gif {
            looping,
            colours,
            transparent,
            white_background,
            colour_warning,
        } => {
            out.kind = "gif".to_string();
            out.looping = Some(looping);
            out.colours = Some(colours);
            out.transparent = Some(transparent);
            out.white_background = Some(white_background);
            out.colour_warning = Some(colour_warning);
        }
        ExportKind::Spritesheet {
            columns,
            rows,
            scale,
        } => {
            out.kind = "spritesheet".to_string();
            out.columns = Some(columns);
            out.rows = Some(rows);
            out.scale = Some(scale);
        }
        ExportKind::PixiMovie {
            columns,
            rows,
            scale,
        } => {
            out.kind = "pixi".to_string();
            out.columns = Some(columns);
            out.rows = Some(rows);
            out.scale = Some(scale);
        }
        ExportKind::SinglePng { frame } => {
            out.kind = "single_png".to_string();
            out.frame = Some(frame);
        }
    }
    Ok((plan, out))
}

pub fn run_piskel(mut req: PiskelRequest) -> Result<PiskelResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "piskel", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    let sprite = build_sprite(&req)?;
    let mut preview_frames = Vec::with_capacity(req.preview_at_ms.len());
    for t in &req.preview_at_ms {
        preview_frames.push(sprite.preview_frame_at_ms(*t)?);
    }
    let hidden_frames = sprite.hidden_frames();
    let visible_frames = sprite.visible_frames();
    let duration_ms = sprite.duration_ms();
    let layers = sprite.layers.len();
    let frames = sprite.frame_count();

    let mut project = PiskelProject::new(sprite)?;
    project.mark_layers_drawn()?;
    project.time_preview()?;
    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "review_scores needs at least one score (pass needs >= 8/10)".into(),
        ));
    }
    for score in &req.review_scores {
        project.review(*score)?;
    }
    if project.state != State::Reviewed {
        return Err(DriverError::Input(format!(
            "review score {:?} is below the {REVIEW_BAR}/10 bar after {} round(s); delivery blocked",
            project.review_score(),
            project.review_rounds()
        )));
    }
    let (plan, export) = plan_export(&project.sprite, &req.export)?;
    project.plan_export(plan)?;
    let receipt = project.deliver(req.measured_ms)?;
    Ok(PiskelResult {
        state: format!("{:?}", project.state),
        title: req.title,
        width: req.width,
        height: req.height,
        fps: req.fps,
        layers,
        frames,
        hidden_frames,
        visible_frames,
        preview_frames,
        duration_ms,
        review_score: project.review_score().unwrap_or(0),
        review_rounds: project.review_rounds(),
        export,
        planned_ms: receipt.planned_ms,
        measured_ms: receipt.measured_ms,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn frame(path: &str) -> PiskelFrameSpec {
        PiskelFrameSpec {
            path: Some(path.to_string()),
            width: Some(16),
            height: Some(16),
            visible_in_preview: true,
        }
    }

    /// The work dir's demo, as a CLI spec: 16x16 @12fps, 1 layer,
    /// 4 frames, frame 2 hidden from preview, review 6 then 9,
    /// GIF plan, measured 333 ms.
    fn demo_request() -> PiskelRequest {
        let mut frames = vec![
            frame("f0.png"),
            frame("f1.png"),
            frame("f2.png"),
            frame("f3.png"),
        ];
        frames[2].visible_in_preview = false;
        PiskelRequest {
            title: "hero".to_string(),
            description: String::new(),
            width: 16,
            height: 16,
            fps: 12,
            onion_skin: false,
            layers: vec![PiskelLayerSpec {
                name: "Layer 1".to_string(),
                opacity: 1.0,
                frames,
            }],
            preview_at_ms: vec![0, 100, 200, 300],
            review_scores: vec![6, 9],
            export: PiskelExportSpec {
                kind: "gif".to_string(),
                colours: Some(16),
                looping: true,
                columns: None,
                scale: 1,
                frame: None,
            },
            measured_ms: Some(333),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn piskel_demo_delivers() {
        let r = run_piskel(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!((r.width, r.height, r.fps), (16, 16, 12));
        assert_eq!((r.layers, r.frames), (1, 4));
        assert_eq!(r.hidden_frames, vec![2]);
        assert_eq!(r.visible_frames, vec![0, 1, 3]);
        assert_eq!(r.preview_frames, vec![0, 1, 3, 0]);
        assert_eq!(r.duration_ms, 333);
        assert_eq!((r.review_score, r.review_rounds), (9, 2));
        assert_eq!(r.export.kind, "gif");
        assert_eq!(r.export.filename, "hero.gif");
        assert_eq!(r.export.frame_count, 4); // hidden frame exported
        assert_eq!(r.export.transparent, Some(true));
        assert_eq!(r.export.white_background, Some(false));
        assert_eq!(r.export.colour_warning, Some(false));
        assert_eq!((r.planned_ms, r.measured_ms), (333, 333));
    }

    #[test]
    fn piskel_spritesheet_plan_delivers() {
        let mut req = demo_request();
        req.export.kind = "spritesheet".to_string();
        req.export.colours = None;
        req.export.scale = 2;
        let r = run_piskel(req).unwrap();
        assert_eq!(r.export.kind, "spritesheet");
        assert_eq!(r.export.filename, "hero.png");
        assert_eq!(
            (r.export.columns, r.export.rows, r.export.scale),
            (Some(2), Some(2), Some(2))
        );
        assert_eq!((r.export.width, r.export.height), (64, 64));
    }

    #[test]
    fn piskel_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_scores = vec![6];
        assert_eq!(run_piskel(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn piskel_third_failed_review_cancels() {
        let mut req = demo_request();
        req.review_scores = vec![5, 5, 5];
        assert_eq!(run_piskel(req).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn piskel_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_piskel(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn piskel_empty_cell_is_not_measured() {
        let mut req = demo_request();
        req.layers[0].frames[1].path = None;
        assert_eq!(run_piskel(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn piskel_file_import_and_export_are_unsupported() {
        let mut req = demo_request();
        req.layers[0].frames[0].path = Some("hero.piskel".to_string());
        assert_eq!(run_piskel(req).unwrap_err().mcp_kind(), "unsupported");

        let mut req = demo_request();
        req.export.kind = "piskel".to_string();
        assert_eq!(run_piskel(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn piskel_unknown_export_kind_is_input() {
        let mut req = demo_request();
        req.export.kind = "mp4".to_string();
        assert_eq!(run_piskel(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn piskel_gif_without_colours_is_input() {
        let mut req = demo_request();
        req.export.colours = None;
        assert_eq!(run_piskel(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn piskel_refusals_stay_unsupported() {
        let sprite = build_sprite(&demo_request()).unwrap();
        for err in [
            sprite.draw().unwrap_err(),
            sprite.encode_gif().unwrap_err(),
            sprite.import_piskel().unwrap_err(),
            sprite.export_piskel().unwrap_err(),
            sprite.transcribe().unwrap_err(),
        ] {
            assert_eq!(err.mcp_kind(), "unsupported");
        }
    }
}
