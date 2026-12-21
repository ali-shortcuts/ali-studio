//! Tahoma2D wrapper (merge round 13 prep) — DELTA ONLY.
//!
//! Rust-form workflow shape only — NOT a port of Tahoma2D's code
//! (Tahoma2D, BSD-3-Clause; `thirdparty/` and the bundled MyPaint
//! brushes carry their own licences and are never reused, vendored,
//! or loaded — only a caller-supplied brush *name* appears as data).
//! No Tahoma2D code, asset, brush, or preset was copied. It must
//! never be labelled a port, clone, or importer of Tahoma2D.
//!
//! DEDUP (the point of this module): the xsheet / levels / pegbar /
//! FX-DAG core is shared with OpenToonz and lives ONCE in
//! `crate::rust_form::opentoonz`. This module imports those shared
//! types (`Xsheet`, `XsheetColumn`, `XsheetCell`, `DrawingLevel`,
//! `ColumnKind`, `LevelKind`, `Pegbar`, `FrameTransform`,
//! `TransformKeyframe`, `TransformTrack`, `validate_pegbars`,
//! `pegbar_world_transform`, `FxGraph`, `FxNode`, `FxKind`, `FxLink`,
//! `ParamTrack`) and contains only the Tahoma2D delta: its own scene
//! wrapper (`scene`), stop-motion plan (`stop_motion`), MyPaint
//! brush data (`brush`), and lipsync plan (`lipsync`). There is no
//! second xsheet core here, and no `SharedCoreRef`/`Flavour`
//! placeholder — the pre-merge work dir's reference type is replaced
//! by the real shared core types.
//!
//! Shape modelled: scene (name/fps/canvas) + delta attachments ->
//! levels loaded (shared xsheet) -> timing -> animation (pegbar /
//! stop-motion / lipsync) -> FX DAG plan (shared core) -> shared
//! review gate (bar 8/10, max 3 rounds) -> output-format plan ->
//! delivery receipt (plan + frame checks only, no media produced).
//!
//! Honest refusals (`Unsupported`, never faked): `render_scene`,
//! `draw`, `load_tnz`, `load_level` (`.pli`/`.tlv`), `execute_fx`,
//! `export_writers` (OCA/TVPaint/xsheet-PDF/video), `transcribe`,
//! stop-motion `capture`/`calibrate`/`live_view` (no camera
//! control), brush `paint`/`load_brush_file` (no MyPaint engine,
//! bundled brushes never vendored), lipsync `generate_script`.
//! Delivery with unsupplied drawings or incomplete stop-motion
//! stills is `NotMeasured`, never blank frames.

pub mod brush;
pub mod lipsync;
pub mod scene;
pub mod stop_motion;

use crate::driver_common::DriverError;
use crate::rust_form::opentoonz::{
    ColumnKind, DrawingLevel, FrameTransform, FxGraph, FxLink, FxNode, LevelKind, ParamTrack,
    Pegbar, TransformKeyframe, TransformTrack, XsheetCell, XsheetColumn,
};
use crate::rust_form::Result;
pub use brush::{BrushPoint, BrushStroke};
pub use lipsync::{LipsyncCue, LipsyncPlan, ScriptEncoding};
pub use scene::{Tahoma2dDeliveryReceipt, Tahoma2dLayerState, Tahoma2dScene, Tahoma2dStage};
pub use stop_motion::StopMotionPlan;

/// Review bar: delivery needs a review score of at least 8/10, with
/// at most 3 review rounds (shared `ReviewGate`).
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_width() -> u32 {
    1920
}
fn default_height() -> u32 {
    1080
}
fn default_format() -> String {
    "png".to_string()
}
fn default_one_f64() -> f64 {
    1.0
}
fn default_out_port() -> String {
    "out".to_string()
}
fn default_in_port() -> String {
    "in".to_string()
}
fn default_column_kind() -> String {
    "level".to_string()
}
fn default_level_kind() -> String {
    "raster".to_string()
}
fn default_encoding() -> String {
    "utf8".to_string()
}

/// One keyframe, as written in the CLI spec (shared-core transform).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dKeySpec {
    pub frame: u32,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub rotation_deg: f64,
    #[serde(default = "default_one_f64")]
    pub scale_x: f64,
    #[serde(default = "default_one_f64")]
    pub scale_y: f64,
    #[serde(default = "default_one_f64")]
    pub opacity: f64,
}

impl Tahoma2dKeySpec {
    fn to_keyframe(&self) -> TransformKeyframe {
        TransformKeyframe {
            frame: self.frame,
            transform: FrameTransform {
                x: self.x,
                y: self.y,
                rotation_deg: self.rotation_deg,
                scale_x: self.scale_x,
                scale_y: self.scale_y,
                opacity: self.opacity,
            },
        }
    }
}

/// One exposure cell, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dCellSpec {
    pub drawing: String,
    pub start_frame: u32,
    pub hold_frames: u32,
}

/// One Xsheet column, as written in the CLI spec. `kind` is
/// `level` | `image` | `clip` | `sub_xsheet` | `sound`;
/// `level_kind` is `toonz_vector` | `toonz_raster` | `raster`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dColumnSpec {
    pub name: String,
    #[serde(default = "default_column_kind")]
    pub kind: String,
    #[serde(default = "default_level_kind")]
    pub level_kind: String,
    #[serde(default)]
    pub drawings: Vec<String>,
    #[serde(default)]
    pub cells: Vec<Tahoma2dCellSpec>,
    #[serde(default)]
    pub pegbar: Option<String>,
    #[serde(default)]
    pub transform_keys: Vec<Tahoma2dKeySpec>,
    /// Sound columns only: caller-supplied file reference (data only).
    #[serde(default)]
    pub sound_file: Option<String>,
    #[serde(default)]
    pub sound_offset_frame: u32,
}

/// One pegbar (motion parent), as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dPegbarSpec {
    pub id: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub keys: Vec<Tahoma2dKeySpec>,
}

/// One keyframed FX parameter, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dParamSpec {
    pub name: String,
    #[serde(default)]
    pub keys: Vec<Tahoma2dParamKeySpec>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dParamKeySpec {
    pub frame: u32,
    pub value: f64,
}

/// One FX node, as written in the CLI spec. `kind` is
/// `column_source` (needs `column`) | `effect` (needs `effect`) |
/// `xsheet_output`. Effects are named plan nodes, never executed.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dFxNodeSpec {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub column: Option<String>,
    #[serde(default)]
    pub effect: Option<String>,
    #[serde(default)]
    pub params: Vec<Tahoma2dParamSpec>,
}

/// One FX link, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dFxLinkSpec {
    pub from: String,
    #[serde(default = "default_out_port")]
    pub from_port: String,
    pub to: String,
    #[serde(default = "default_in_port")]
    pub to_port: String,
}

/// Stop-motion plan, as written in the CLI spec (delta). Stills are
/// caller-supplied; capture itself is refused.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dStopMotionSpec {
    pub camera_label: String,
    pub interval_ms: u32,
    pub frames: u32,
    #[serde(default)]
    pub onion_skin: bool,
    #[serde(default)]
    pub stills: Vec<String>,
}

/// One lipsync cue, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dLipsyncCueSpec {
    pub frame: u32,
    pub mouth_shape: String,
}

/// Lipsync plan, as written in the CLI spec (delta). `encoding`
/// must be `utf8`; anything else is refused `input`, not transcoded.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dLipsyncSpec {
    pub audio_path: String,
    pub script_path: String,
    #[serde(default = "default_encoding")]
    pub encoding: String,
    #[serde(default)]
    pub cues: Vec<Tahoma2dLipsyncCueSpec>,
}

/// One brush point, as written in the CLI spec (delta data only).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dBrushPointSpec {
    pub x: f64,
    pub y: f64,
    pub pressure: f64,
    #[serde(default)]
    pub tilt_deg: f64,
}

/// One brush stroke, as written in the CLI spec. `brush_name` is a
/// caller-supplied name only — never a bundled brush asset.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dBrushStrokeSpec {
    pub brush_name: String,
    pub points: Vec<Tahoma2dBrushPointSpec>,
    #[serde(default)]
    pub smoothing: f64,
}

/// One Tahoma2D scene run: delta attachments + shared xsheet core
/// -> timing -> animation -> FX plan -> review -> output plan ->
/// delivery receipt.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dRequest {
    pub name: String,
    pub fps: u32,
    pub frame_count: u32,
    #[serde(default = "default_width")]
    pub canvas_width: u32,
    #[serde(default = "default_height")]
    pub canvas_height: u32,
    /// Shared-core xsheet columns; empty only for stop-motion-only.
    #[serde(default)]
    pub columns: Vec<Tahoma2dColumnSpec>,
    #[serde(default)]
    pub pegbars: Vec<Tahoma2dPegbarSpec>,
    /// Empty = passthrough graph (every column into the output).
    #[serde(default)]
    pub fx_nodes: Vec<Tahoma2dFxNodeSpec>,
    #[serde(default)]
    pub fx_links: Vec<Tahoma2dFxLinkSpec>,
    #[serde(default)]
    pub stop_motion: Option<Tahoma2dStopMotionSpec>,
    #[serde(default)]
    pub lipsync: Option<Tahoma2dLipsyncSpec>,
    #[serde(default)]
    pub brush_strokes: Vec<Tahoma2dBrushStrokeSpec>,
    /// Review score 0..=10 (pass needs >= 8; 0 maps to axis 1).
    pub review_score: u8,
    /// Output format plan: png | tif | tga | mov | avi | gif | mp4 | webm.
    #[serde(default = "default_format")]
    pub output_format: String,
    /// Drawings the caller actually supplied frames for. Delivery
    /// with a referenced-but-unsupplied drawing is `not_measured`.
    #[serde(default)]
    pub supplied_drawings: Vec<String>,
    /// Frames to frame-check in the result (pure function of frame).
    #[serde(default)]
    pub check_frames: Vec<u32>,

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

/// One layer at one checked frame, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dLayerCheck {
    pub column: String,
    pub drawing: Option<String>,
    pub x: f64,
    pub y: f64,
    pub visible_render: bool,
}

/// One checked frame, as reported (shared-core layers + delta state).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dFrameCheck {
    pub frame: u32,
    pub ms: u64,
    pub layers: Vec<Tahoma2dLayerCheck>,
    /// Lipsync mouth shape holding at this frame, if a plan exists.
    pub mouth: Option<String>,
    /// Stop-motion still captured for this frame, if supplied.
    pub still: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tahoma2dResult {
    pub state: String,
    pub name: String,
    pub fps: u32,
    pub frame_count: u32,
    pub duration_ms: u64,
    pub columns: usize,
    pub drawings_referenced: usize,
    pub review_score: u8,
    pub review_rounds: u8,
    pub output_format: String,
    pub assets_used: usize,
    /// Delta summaries (0 / None when the plan is absent).
    pub stop_motion_frames: u32,
    pub stop_motion_capture_span_ms: Option<u64>,
    pub stop_motion_playback_ms: Option<u64>,
    pub lipsync_cues: usize,
    pub brush_strokes: usize,
    pub brush_total_length: f64,
    pub frame_checks: Vec<Tahoma2dFrameCheck>,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_level_kind(kind: &str) -> Result<LevelKind> {
    match kind {
        "toonz_vector" | "ToonzVector" => Ok(LevelKind::ToonzVector),
        "toonz_raster" | "ToonzRaster" => Ok(LevelKind::ToonzRaster),
        "raster" | "Raster" => Ok(LevelKind::Raster),
        other => Err(DriverError::Input(format!(
            "unknown level_kind {other:?} (toonz_vector | toonz_raster | raster)"
        ))),
    }
}

fn track(keys: &[Tahoma2dKeySpec]) -> Result<TransformTrack> {
    TransformTrack::new(keys.iter().map(Tahoma2dKeySpec::to_keyframe).collect())
}

fn build_column(spec: &Tahoma2dColumnSpec) -> Result<XsheetColumn> {
    let cells: Vec<XsheetCell> = spec
        .cells
        .iter()
        .map(|c| XsheetCell::new(&c.drawing, c.start_frame, c.hold_frames))
        .collect();
    let mut column = match spec.kind.as_str() {
        "level" => XsheetColumn::level(
            &spec.name,
            DrawingLevel::new(parse_level_kind(&spec.level_kind)?, spec.drawings.clone()),
            cells,
        ),
        "sound" => {
            let file = spec.sound_file.as_deref().ok_or_else(|| {
                DriverError::Input(format!("sound column '{}' needs sound_file", spec.name))
            })?;
            XsheetColumn::sound(&spec.name, file, spec.sound_offset_frame)
        }
        "image" | "clip" | "sub_xsheet" => {
            // Data columns with an exposure table but no level; the
            // drawings are still caller-supplied references.
            let mut c = XsheetColumn::level(
                &spec.name,
                DrawingLevel::new(parse_level_kind(&spec.level_kind)?, spec.drawings.clone()),
                cells,
            );
            c.kind = match spec.kind.as_str() {
                "image" => ColumnKind::Image,
                "clip" => ColumnKind::Clip,
                _ => ColumnKind::SubXsheet,
            };
            c
        }
        other => {
            return Err(DriverError::Input(format!(
                "unknown column kind {other:?} (level | image | clip | sub_xsheet | sound)"
            )))
        }
    };
    if let Some(pegbar) = &spec.pegbar {
        column = column.parented_to(pegbar);
    }
    if !spec.transform_keys.is_empty() {
        column = column.animated(track(&spec.transform_keys)?);
    }
    Ok(column)
}

fn build_fx(req: &Tahoma2dRequest, column_names: &[String]) -> Result<FxGraph> {
    if req.fx_nodes.is_empty() {
        return Ok(FxGraph::passthrough(column_names));
    }
    let mut nodes = Vec::new();
    for spec in &req.fx_nodes {
        let mut node = match spec.kind.as_str() {
            "column_source" => {
                let column = spec.column.as_deref().ok_or_else(|| {
                    DriverError::Input(format!("FX node '{}' needs column", spec.id))
                })?;
                FxNode::column_source(&spec.id, column)
            }
            "effect" => {
                let effect = spec.effect.as_deref().ok_or_else(|| {
                    DriverError::Input(format!("FX node '{}' needs effect", spec.id))
                })?;
                FxNode::effect(&spec.id, effect)
            }
            "xsheet_output" => FxNode::output(&spec.id),
            other => {
                return Err(DriverError::Input(format!(
                    "unknown FX node kind {other:?} (column_source | effect | xsheet_output)"
                )))
            }
        };
        for param in &spec.params {
            let keys: Vec<(u32, f64)> = param.keys.iter().map(|k| (k.frame, k.value)).collect();
            node = node.with_param(&param.name, ParamTrack::new(keys)?);
        }
        nodes.push(node);
    }
    let links: Vec<FxLink> = req
        .fx_links
        .iter()
        .map(|l| {
            (
                l.from.clone(),
                l.from_port.clone(),
                l.to.clone(),
                l.to_port.clone(),
            )
        })
        .collect();
    Ok(FxGraph { nodes, links })
}

pub fn run_tahoma2d(req: Tahoma2dRequest) -> Result<Tahoma2dResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "tahoma2d", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    let mut scene = Tahoma2dScene::new(
        &req.name,
        req.fps,
        req.frame_count,
        req.canvas_width,
        req.canvas_height,
    )?;

    // Delta first, so a stop-motion-only scene can load with no columns.
    if let Some(sm) = &req.stop_motion {
        scene.attach_stop_motion(StopMotionPlan::new(
            &sm.camera_label,
            sm.interval_ms,
            sm.frames,
            sm.onion_skin,
            sm.stills.clone(),
        )?)?;
    }
    if let Some(lip) = &req.lipsync {
        let encoding = match lip.encoding.to_ascii_lowercase().as_str() {
            "utf8" | "utf-8" => ScriptEncoding::Utf8,
            _ => ScriptEncoding::Other,
        };
        scene.attach_lipsync(LipsyncPlan::new(
            &lip.audio_path,
            &lip.script_path,
            encoding,
            lip.cues
                .iter()
                .map(|c| LipsyncCue {
                    frame: c.frame,
                    mouth_shape: c.mouth_shape.clone(),
                })
                .collect(),
            req.frame_count,
        )?)?;
    }
    for stroke in &req.brush_strokes {
        scene.add_brush_stroke(BrushStroke::new(
            &stroke.brush_name,
            stroke
                .points
                .iter()
                .map(|p| BrushPoint {
                    x: p.x,
                    y: p.y,
                    pressure: p.pressure,
                    tilt_deg: p.tilt_deg,
                })
                .collect(),
            stroke.smoothing,
        )?)?;
    }

    // Shared core: columns + pegbars from the OpenToonz module.
    let mut columns = Vec::new();
    for spec in &req.columns {
        columns.push(build_column(spec)?);
    }
    let column_names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
    let mut pegbars = Vec::new();
    for spec in &req.pegbars {
        let mut pegbar = Pegbar::new(&spec.id, track(&spec.keys)?);
        if let Some(parent) = &spec.parent {
            pegbar = pegbar.parented_to(parent);
        }
        pegbars.push(pegbar);
    }

    scene.load_levels(columns, pegbars)?;
    scene.time()?;
    scene.animate()?;
    scene.plan_effects(build_fx(&req, &column_names)?)?;

    // Frame checks before review/delivery: pure function of frame.
    let mut frame_checks = Vec::new();
    for &frame in &req.check_frames {
        let layers = scene
            .frame_state(frame)?
            .into_iter()
            .map(|l| Tahoma2dLayerCheck {
                column: l.column,
                drawing: l.drawing,
                x: l.transform.x,
                y: l.transform.y,
                visible_render: l.visible_render,
            })
            .collect();
        frame_checks.push(Tahoma2dFrameCheck {
            frame,
            ms: scene.frame_ms(frame),
            layers,
            mouth: scene
                .lipsync
                .as_ref()
                .and_then(|l| l.mouth_at(frame).map(str::to_string)),
            still: scene
                .stop_motion
                .as_ref()
                .and_then(|s| s.still_at(frame).map(str::to_string)),
        });
    }

    scene.review(req.review_score)?;
    scene.plan_render(&req.output_format)?;
    let receipt = scene.deliver(&req.supplied_drawings)?;

    Ok(Tahoma2dResult {
        state: format!("{:?}", Tahoma2dStage::Delivered),
        name: receipt.scene_name,
        fps: receipt.fps,
        frame_count: receipt.frame_count,
        duration_ms: receipt.duration_ms,
        columns: receipt.columns,
        drawings_referenced: receipt.drawings_referenced,
        review_score: req.review_score,
        review_rounds: scene.review_rounds(),
        output_format: receipt.output_format,
        assets_used: receipt.assets_used.len(),
        stop_motion_frames: receipt.stop_motion_frames,
        stop_motion_capture_span_ms: scene.stop_motion.as_ref().map(|s| s.capture_span_ms()),
        stop_motion_playback_ms: scene
            .stop_motion
            .as_ref()
            .map(|s| s.playback_ms(req.fps))
            .transpose()?,
        lipsync_cues: receipt.lipsync_cues,
        brush_strokes: receipt.brush_strokes,
        brush_total_length: scene.brush_strokes.iter().map(BrushStroke::length).sum(),
        frame_checks,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: 48 frames at 24 fps over
    /// the shared xsheet core (held BG, character column on a sliding
    /// pegbar, sound column as data, named blur FX node never
    /// executed) plus the Tahoma2D delta — 48-frame stop-motion plan
    /// with caller stills, lipsync cues rest→A→O, one brush stroke —
    /// review 9/10, PNG-sequence plan.
    fn demo_request() -> Tahoma2dRequest {
        let cell = |drawing: &str, start_frame: u32, hold_frames: u32| Tahoma2dCellSpec {
            drawing: drawing.to_string(),
            start_frame,
            hold_frames,
        };
        let key = |frame: u32, x: f64| Tahoma2dKeySpec {
            frame,
            x,
            y: 0.0,
            rotation_deg: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            opacity: 1.0,
        };
        let column = |name: &str, kind: &str| Tahoma2dColumnSpec {
            name: name.to_string(),
            kind: kind.to_string(),
            level_kind: "raster".to_string(),
            drawings: Vec::new(),
            cells: Vec::new(),
            pegbar: None,
            transform_keys: Vec::new(),
            sound_file: None,
            sound_offset_frame: 0,
        };
        let mut bg = column("BG", "level");
        bg.drawings = vec!["BG-001".to_string()];
        bg.cells = vec![cell("BG-001", 0, 48)];
        let mut a = column("A", "level");
        a.level_kind = "toonz_raster".to_string();
        a.drawings = vec!["A-001".into(), "A-002".into(), "A-003".into()];
        a.cells = vec![
            cell("A-001", 0, 12),
            cell("A-002", 12, 12),
            cell("A-001", 24, 12),
            cell("A-003", 36, 12),
        ];
        a.pegbar = Some("pegA".to_string());
        let mut voice = column("voice", "sound");
        voice.sound_file = Some("voice.wav".to_string());
        Tahoma2dRequest {
            name: "tahoma2d-demo".to_string(),
            fps: 24,
            frame_count: 48,
            canvas_width: 1920,
            canvas_height: 1080,
            columns: vec![bg, a, voice],
            pegbars: vec![Tahoma2dPegbarSpec {
                id: "pegA".to_string(),
                parent: None,
                keys: vec![key(0, -200.0), key(47, 200.0)],
            }],
            fx_nodes: vec![
                Tahoma2dFxNodeSpec {
                    id: "col:BG".into(),
                    kind: "column_source".into(),
                    column: Some("BG".into()),
                    effect: None,
                    params: Vec::new(),
                },
                Tahoma2dFxNodeSpec {
                    id: "col:A".into(),
                    kind: "column_source".into(),
                    column: Some("A".into()),
                    effect: None,
                    params: Vec::new(),
                },
                Tahoma2dFxNodeSpec {
                    id: "blur1".into(),
                    kind: "effect".into(),
                    column: None,
                    effect: Some("blur".into()),
                    params: vec![Tahoma2dParamSpec {
                        name: "radius".into(),
                        keys: vec![
                            Tahoma2dParamKeySpec {
                                frame: 0,
                                value: 0.0,
                            },
                            Tahoma2dParamKeySpec {
                                frame: 47,
                                value: 2.0,
                            },
                        ],
                    }],
                },
                Tahoma2dFxNodeSpec {
                    id: "xsheet".into(),
                    kind: "xsheet_output".into(),
                    column: None,
                    effect: None,
                    params: Vec::new(),
                },
            ],
            fx_links: vec![
                Tahoma2dFxLinkSpec {
                    from: "col:BG".into(),
                    from_port: "out".into(),
                    to: "xsheet".into(),
                    to_port: "in".into(),
                },
                Tahoma2dFxLinkSpec {
                    from: "col:A".into(),
                    from_port: "out".into(),
                    to: "blur1".into(),
                    to_port: "in".into(),
                },
                Tahoma2dFxLinkSpec {
                    from: "blur1".into(),
                    from_port: "out".into(),
                    to: "xsheet".into(),
                    to_port: "in2".into(),
                },
            ],
            stop_motion: Some(Tahoma2dStopMotionSpec {
                camera_label: "caller camera".to_string(),
                interval_ms: 500,
                frames: 48,
                onion_skin: true,
                stills: (0..48).map(|i| format!("still-{i:03}.png")).collect(),
            }),
            lipsync: Some(Tahoma2dLipsyncSpec {
                audio_path: "voice.wav".to_string(),
                script_path: "lipsync.txt".to_string(),
                encoding: "utf8".to_string(),
                cues: vec![
                    Tahoma2dLipsyncCueSpec {
                        frame: 0,
                        mouth_shape: "rest".into(),
                    },
                    Tahoma2dLipsyncCueSpec {
                        frame: 12,
                        mouth_shape: "A".into(),
                    },
                    Tahoma2dLipsyncCueSpec {
                        frame: 24,
                        mouth_shape: "O".into(),
                    },
                ],
            }),
            brush_strokes: vec![Tahoma2dBrushStrokeSpec {
                brush_name: "caller brush".to_string(),
                points: vec![
                    Tahoma2dBrushPointSpec {
                        x: 0.0,
                        y: 0.0,
                        pressure: 0.5,
                        tilt_deg: 10.0,
                    },
                    Tahoma2dBrushPointSpec {
                        x: 3.0,
                        y: 4.0,
                        pressure: 1.0,
                        tilt_deg: -20.0,
                    },
                ],
                smoothing: 0.25,
            }],
            review_score: 9,
            output_format: "png".to_string(),
            supplied_drawings: vec![
                "BG-001".into(),
                "A-001".into(),
                "A-002".into(),
                "A-003".into(),
            ],
            check_frames: vec![0, 12, 24, 47],
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn tahoma2d_demo_delivers() {
        let r = run_tahoma2d(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!((r.fps, r.frame_count, r.duration_ms), (24, 48, 2000));
        assert_eq!((r.columns, r.drawings_referenced), (3, 4));
        assert_eq!((r.review_score, r.review_rounds), (9, 1));
        assert_eq!(r.assets_used, 52); // 4 drawings + 48 stills
                                       // Delta summaries.
        assert_eq!(r.stop_motion_frames, 48);
        assert_eq!(r.stop_motion_capture_span_ms, Some(23_500));
        assert_eq!(r.stop_motion_playback_ms, Some(2000));
        assert_eq!(r.lipsync_cues, 3);
        assert_eq!(r.brush_strokes, 1);
        assert_eq!(r.brush_total_length, 5.0);
        // Shared-core frame checks.
        let a_at = |i: usize| r.frame_checks[i].layers[1].drawing.as_deref();
        assert_eq!(a_at(0), Some("A-001"));
        assert_eq!(a_at(1), Some("A-002"));
        assert_eq!(a_at(2), Some("A-001")); // repeat
        assert_eq!(a_at(3), Some("A-003"));
        assert_eq!(r.frame_checks[0].layers[1].x, -200.0);
        assert_eq!(r.frame_checks[3].layers[1].x, 200.0);
        assert_eq!(r.frame_checks[3].ms, 1958);
        // Delta frame checks.
        assert_eq!(r.frame_checks[0].mouth.as_deref(), Some("rest"));
        assert_eq!(r.frame_checks[1].mouth.as_deref(), Some("A"));
        assert_eq!(r.frame_checks[3].mouth.as_deref(), Some("O"));
        assert_eq!(r.frame_checks[1].still.as_deref(), Some("still-012.png"));
    }

    #[test]
    fn tahoma2d_incomplete_stills_are_not_measured() {
        let mut req = demo_request();
        req.stop_motion.as_mut().unwrap().stills = vec!["still-000.png".to_string()];
        assert_eq!(run_tahoma2d(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn tahoma2d_review_below_bar_and_zero_score_are_input() {
        let mut req = demo_request();
        req.review_score = 5;
        assert_eq!(run_tahoma2d(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request();
        req.review_score = 0;
        assert_eq!(run_tahoma2d(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn tahoma2d_unsupplied_drawings_are_not_measured() {
        let mut req = demo_request();
        req.supplied_drawings = vec!["BG-001".to_string()];
        assert_eq!(run_tahoma2d(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn tahoma2d_non_utf8_lipsync_is_input() {
        let mut req = demo_request();
        req.lipsync.as_mut().unwrap().encoding = "shift_jis".to_string();
        assert_eq!(run_tahoma2d(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn tahoma2d_unknown_column_kind_is_input() {
        let mut req = demo_request();
        req.columns[0].kind = "hologram".to_string();
        assert_eq!(run_tahoma2d(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn tahoma2d_refusals_stay_unsupported() {
        let scene = Tahoma2dScene::new("x", 24, 48, 1920, 1080).unwrap();
        for err in [
            scene.render_scene().unwrap_err(),
            scene.draw().unwrap_err(),
            scene.execute_fx("blur").unwrap_err(),
            scene.load_tnz("scene.tnz").unwrap_err(),
            scene.export_writers("oca").unwrap_err(),
            scene.transcribe().unwrap_err(),
        ] {
            assert_eq!(err.mcp_kind(), "unsupported");
        }
    }
}
