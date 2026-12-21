//! OpenToonz wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port of OpenToonz's code
//! (`opentoonz/opentoonz`, BSD-3-Clause, Copyright (c) 2016–2026
//! DWANGO Co., Ltd. and respective contributors; the `thirdparty/`,
//! MyPaint-brush, and Tahoma2D-portion carve-outs are NOT
//! BSD-3-Clause and nothing from them is used or re-expressed here).
//! No OpenToonz code, asset, brush, palette, effect, or documentation
//! text was copied. It must never be labelled a port, clone, or
//! importer of OpenToonz.
//!
//! Shape modelled here: scene (fps + camera) -> levels loaded ->
//! Xsheet timing (frame-exact exposure: holds, repeats, empty cells)
//! -> pegbar/camera keyframed transforms as pure functions of frame
//! -> FX node DAG plan -> shared review gate (bar 8/10, max 3 rounds)
//! -> output plan (step/shrink/channel_bits; MP4/WebM need FFmpeg)
//! -> delivery receipt (plan + frame checks only, no media produced).
//! Drawings are caller-supplied references only.
//!
//! SHARED XSHEET CORE (Tahoma2D reuses this — do not duplicate):
//! the `pub` types re-exported below from `xsheet` / `transform` /
//! `fx` are the shared core, under clear names:
//! `Xsheet`, `XsheetColumn`, `XsheetCell`, `DrawingLevel`,
//! `ColumnKind`, `LevelKind`, `Pegbar`, `FrameTransform`,
//! `TransformKeyframe`, `TransformTrack`, `validate_pegbars`,
//! `pegbar_world_transform`, `FxGraph`, `FxNode`, `FxKind`, `FxLink`,
//! `ParamTrack`. Tahoma2D should `use
//! crate::rust_form::opentoonz::{Xsheet, ...}` (or the submodules
//! directly) and add only its own scene/wrapper layer. The pre-merge
//! `Ot*` names remain as type aliases in each submodule.
//!
//! Honest refusals (`Unsupported`, never faked): `render_scene`,
//! `draw` (drawing/ink-and-paint), `cleanup`, `scan_gts`,
//! `apply_effect` (executing any FX node), `load_tnz`, `load_level`
//! (`.pli`/`.tlv`), `export_video` (MP4/WebM from the scene itself),
//! `mix_audio` (sound columns are file+offset data only),
//! `transcribe` (no weights). MP4/WebM output without FFmpeg
//! configured is `MissingTool`, never silently downgraded; delivery
//! with unsupplied drawings is `NotMeasured`, never blank frames.

pub mod fx;
pub mod scene;
pub mod transform;
pub mod xsheet;

use crate::driver_common::DriverError;
use crate::rust_form::Result;

// ---- Shared xsheet core, re-exported pub for Tahoma2D reuse ----
// Clear names (preferred for new code incl. Tahoma2D):
pub use fx::{FxGraph, FxKind, FxLink, FxNode, ParamTrack};
pub use scene::{
    DeliveryReceipt, LayerState, OpenToonzScene, OutputFormat, OutputPlan, SceneCamera, SceneStage,
};
pub use transform::{
    pegbar_world_transform, validate_pegbars, FrameTransform, Pegbar, TransformKeyframe,
    TransformTrack,
};
pub use xsheet::{ColumnKind, DrawingLevel, LevelKind, Xsheet, XsheetCell, XsheetColumn};
// Pre-merge `Ot*` aliases for the scene layer:
pub use scene::{OpenToonzScene as OtScene, OutputPlan as OtOutputPlan, SceneCamera as OtCamera};

/// Review bar: delivery needs a review score of at least 8/10, with
/// at most 3 review rounds (shared `ReviewGate`).
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_camera_id() -> String {
    "cam1".to_string()
}
fn default_width() -> u32 {
    1920
}
fn default_height() -> u32 {
    1080
}
fn default_format() -> String {
    "png".to_string()
}
fn default_one_u32() -> u32 {
    1
}
fn default_channel_bits() -> u8 {
    8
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

/// Camera, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzCameraSpec {
    #[serde(default = "default_camera_id")]
    pub id: String,
    #[serde(default = "default_width")]
    pub width_px: u32,
    #[serde(default = "default_height")]
    pub height_px: u32,
}

impl Default for OpenToonzCameraSpec {
    fn default() -> Self {
        Self {
            id: default_camera_id(),
            width_px: default_width(),
            height_px: default_height(),
        }
    }
}

/// One keyframe, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzKeySpec {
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

impl OpenToonzKeySpec {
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
pub struct OpenToonzCellSpec {
    pub drawing: String,
    pub start_frame: u32,
    pub hold_frames: u32,
}

/// One Xsheet column, as written in the CLI spec. `kind` is
/// `level` | `image` | `clip` | `sub_xsheet` | `sound`;
/// `level_kind` is `toonz_vector` | `toonz_raster` | `raster`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzColumnSpec {
    pub name: String,
    #[serde(default = "default_column_kind")]
    pub kind: String,
    #[serde(default = "default_level_kind")]
    pub level_kind: String,
    #[serde(default)]
    pub drawings: Vec<String>,
    #[serde(default)]
    pub cells: Vec<OpenToonzCellSpec>,
    #[serde(default)]
    pub pegbar: Option<String>,
    #[serde(default)]
    pub transform_keys: Vec<OpenToonzKeySpec>,
    /// Sound columns only: caller-supplied file reference (data only).
    #[serde(default)]
    pub sound_file: Option<String>,
    #[serde(default)]
    pub sound_offset_frame: u32,
}

fn default_column_kind() -> String {
    "level".to_string()
}
fn default_level_kind() -> String {
    "raster".to_string()
}

/// One pegbar (motion parent), as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzPegbarSpec {
    pub id: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub keys: Vec<OpenToonzKeySpec>,
}

/// One keyframed FX parameter, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzParamSpec {
    pub name: String,
    #[serde(default)]
    pub keys: Vec<OpenToonzParamKeySpec>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzParamKeySpec {
    pub frame: u32,
    pub value: f64,
}

/// One FX node, as written in the CLI spec. `kind` is
/// `column_source` (needs `column`) | `effect` (needs `effect`) |
/// `xsheet_output`. Effects are named plan nodes, never executed.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzFxNodeSpec {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub column: Option<String>,
    #[serde(default)]
    pub effect: Option<String>,
    #[serde(default)]
    pub params: Vec<OpenToonzParamSpec>,
}

/// One FX link, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzFxLinkSpec {
    pub from: String,
    #[serde(default = "default_out_port")]
    pub from_port: String,
    pub to: String,
    #[serde(default = "default_in_port")]
    pub to_port: String,
}

/// Output settings, as written in the CLI spec. `format` is an image
/// sequence (`png` | `tif` | `tga` | ...) or `avi` | `mov` | `gif` |
/// `mp4` | `webm` (the last two need `ffmpeg_configured: true`,
/// else `missing_tool` — never silently downgraded).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzOutputSpec {
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default)]
    pub start_frame: u32,
    /// Exclusive; absent = scene `frame_count`.
    #[serde(default)]
    pub end_frame: Option<u32>,
    #[serde(default = "default_one_u32")]
    pub step: u32,
    #[serde(default = "default_one_u32")]
    pub shrink: u32,
    #[serde(default = "default_channel_bits")]
    pub channel_bits: u8,
    #[serde(default)]
    pub ffmpeg_configured: bool,
}

impl Default for OpenToonzOutputSpec {
    fn default() -> Self {
        Self {
            format: default_format(),
            start_frame: 0,
            end_frame: None,
            step: 1,
            shrink: 1,
            channel_bits: 8,
            ffmpeg_configured: false,
        }
    }
}

/// One OpenToonz scene run: levels -> timing -> animation -> FX plan
/// -> review -> output plan -> delivery receipt.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzRequest {
    #[serde(default)]
    pub name: String,
    pub fps: u32,
    pub frame_count: u32,
    #[serde(default)]
    pub camera: OpenToonzCameraSpec,
    pub columns: Vec<OpenToonzColumnSpec>,
    #[serde(default)]
    pub pegbars: Vec<OpenToonzPegbarSpec>,
    /// Empty = passthrough graph (every column into the output).
    #[serde(default)]
    pub fx_nodes: Vec<OpenToonzFxNodeSpec>,
    #[serde(default)]
    pub fx_links: Vec<OpenToonzFxLinkSpec>,
    /// Review score 0..=10 (pass needs >= 8; 0 maps to axis 1).
    pub review_score: u8,
    #[serde(default)]
    pub output: OpenToonzOutputSpec,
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
pub struct OpenToonzLayerCheck {
    pub column: String,
    pub drawing: Option<String>,
    pub x: f64,
    pub y: f64,
    pub visible_render: bool,
}

/// One checked frame, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzFrameCheck {
    pub frame: u32,
    pub ms: u64,
    pub layers: Vec<OpenToonzLayerCheck>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenToonzResult {
    pub state: String,
    pub fps: u32,
    pub frame_count: u32,
    pub duration_ms: u64,
    pub columns: usize,
    pub drawings_referenced: usize,
    pub frames_to_render: usize,
    pub review_score: u8,
    pub review_rounds: u8,
    pub output_format: String,
    pub frame_checks: Vec<OpenToonzFrameCheck>,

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

fn track(keys: &[OpenToonzKeySpec]) -> Result<TransformTrack> {
    TransformTrack::new(keys.iter().map(OpenToonzKeySpec::to_keyframe).collect())
}

fn build_column(spec: &OpenToonzColumnSpec) -> Result<XsheetColumn> {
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

fn build_fx(req: &OpenToonzRequest, column_names: &[String]) -> Result<FxGraph> {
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
    let links = req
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

fn parse_output_format(format: &str) -> OutputFormat {
    match format.to_ascii_lowercase().as_str() {
        "avi" => OutputFormat::Avi,
        "mov" => OutputFormat::Mov,
        "gif" => OutputFormat::Gif,
        "mp4" => OutputFormat::Mp4Ffmpeg,
        "webm" => OutputFormat::WebmFfmpeg,
        other => OutputFormat::ImageSequence(other.to_string()),
    }
}

pub fn run_opentoonz(req: OpenToonzRequest) -> Result<OpenToonzResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "opentoonz", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    let camera = SceneCamera::new(&req.camera.id, req.camera.width_px, req.camera.height_px);
    let mut scene = OpenToonzScene::new(req.fps, req.frame_count, camera)?;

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
            .map(|l| OpenToonzLayerCheck {
                column: l.column,
                drawing: l.drawing,
                x: l.transform.x,
                y: l.transform.y,
                visible_render: l.visible_render,
            })
            .collect();
        frame_checks.push(OpenToonzFrameCheck {
            frame,
            ms: scene.frame_ms(frame),
            layers,
        });
    }

    scene.review(req.review_score)?;
    scene.plan_render(OutputPlan {
        camera: req.camera.id.clone(),
        start_frame: req.output.start_frame,
        end_frame: req.output.end_frame.unwrap_or(req.frame_count),
        step: req.output.step,
        shrink: req.output.shrink,
        channel_bits: req.output.channel_bits,
        format: parse_output_format(&req.output.format),
        ffmpeg_configured: req.output.ffmpeg_configured,
    })?;
    let receipt = scene.deliver(&req.supplied_drawings)?;

    Ok(OpenToonzResult {
        state: format!("{:?}", SceneStage::Delivered),
        fps: receipt.fps,
        frame_count: receipt.frame_count,
        duration_ms: receipt.duration_ms,
        columns: receipt.columns,
        drawings_referenced: receipt.drawings_referenced,
        frames_to_render: receipt.frames_to_render,
        review_score: req.review_score,
        review_rounds: scene.review_rounds(),
        output_format: req.output.format.clone(),
        frame_checks,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: 48 frames at 24 fps, held
    /// BG, character column on a sliding pegbar (A-001 -> A-002 ->
    /// A-001 repeat -> A-003), sound column as data, named blur FX
    /// node (never executed), review 9/10, PNG-sequence plan.
    fn demo_request() -> OpenToonzRequest {
        let cell = |drawing: &str, start_frame: u32, hold_frames: u32| OpenToonzCellSpec {
            drawing: drawing.to_string(),
            start_frame,
            hold_frames,
        };
        let key = |frame: u32, x: f64| OpenToonzKeySpec {
            frame,
            x,
            y: 0.0,
            rotation_deg: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            opacity: 1.0,
        };
        let column = |name: &str, kind: &str| OpenToonzColumnSpec {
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
        OpenToonzRequest {
            name: "opentoonz-demo".to_string(),
            fps: 24,
            frame_count: 48,
            camera: OpenToonzCameraSpec::default(),
            columns: vec![bg, a, voice],
            pegbars: vec![OpenToonzPegbarSpec {
                id: "pegA".to_string(),
                parent: None,
                keys: vec![key(0, -200.0), key(47, 200.0)],
            }],
            fx_nodes: vec![
                OpenToonzFxNodeSpec {
                    id: "col:BG".into(),
                    kind: "column_source".into(),
                    column: Some("BG".into()),
                    effect: None,
                    params: Vec::new(),
                },
                OpenToonzFxNodeSpec {
                    id: "col:A".into(),
                    kind: "column_source".into(),
                    column: Some("A".into()),
                    effect: None,
                    params: Vec::new(),
                },
                OpenToonzFxNodeSpec {
                    id: "blur1".into(),
                    kind: "effect".into(),
                    column: None,
                    effect: Some("blur".into()),
                    params: vec![OpenToonzParamSpec {
                        name: "radius".into(),
                        keys: vec![
                            OpenToonzParamKeySpec {
                                frame: 0,
                                value: 0.0,
                            },
                            OpenToonzParamKeySpec {
                                frame: 47,
                                value: 2.0,
                            },
                        ],
                    }],
                },
                OpenToonzFxNodeSpec {
                    id: "xsheet".into(),
                    kind: "xsheet_output".into(),
                    column: None,
                    effect: None,
                    params: Vec::new(),
                },
            ],
            fx_links: vec![
                OpenToonzFxLinkSpec {
                    from: "col:BG".into(),
                    from_port: "out".into(),
                    to: "xsheet".into(),
                    to_port: "in".into(),
                },
                OpenToonzFxLinkSpec {
                    from: "col:A".into(),
                    from_port: "out".into(),
                    to: "blur1".into(),
                    to_port: "in".into(),
                },
                OpenToonzFxLinkSpec {
                    from: "blur1".into(),
                    from_port: "out".into(),
                    to: "xsheet".into(),
                    to_port: "in2".into(),
                },
            ],
            review_score: 9,
            output: OpenToonzOutputSpec::default(),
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
    fn opentoonz_demo_delivers() {
        let r = run_opentoonz(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!((r.fps, r.frame_count, r.duration_ms), (24, 48, 2000));
        assert_eq!(
            (r.columns, r.drawings_referenced, r.frames_to_render),
            (3, 4, 48)
        );
        assert_eq!((r.review_score, r.review_rounds), (9, 1));
        let a_at = |i: usize| r.frame_checks[i].layers[1].drawing.as_deref();
        assert_eq!(a_at(0), Some("A-001"));
        assert_eq!(a_at(1), Some("A-002"));
        assert_eq!(a_at(2), Some("A-001")); // repeat
        assert_eq!(a_at(3), Some("A-003"));
        assert_eq!(r.frame_checks[0].layers[1].x, -200.0);
        assert_eq!(r.frame_checks[3].layers[1].x, 200.0);
        assert_eq!(r.frame_checks[3].ms, 1958);
    }

    #[test]
    fn opentoonz_mp4_without_ffmpeg_is_missing_tool() {
        let mut req = demo_request();
        req.output.format = "mp4".to_string();
        req.output.ffmpeg_configured = false;
        assert_eq!(run_opentoonz(req).unwrap_err().mcp_kind(), "missing_tool");
    }

    #[test]
    fn opentoonz_review_below_bar_and_zero_score_are_input() {
        let mut req = demo_request();
        req.review_score = 5;
        assert_eq!(run_opentoonz(req).unwrap_err().mcp_kind(), "input");
        // Score 0 maps to axis score 1 in the shared gate, not a panic.
        let mut req = demo_request();
        req.review_score = 0;
        assert_eq!(run_opentoonz(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn opentoonz_unsupplied_drawings_are_not_measured() {
        let mut req = demo_request();
        req.supplied_drawings = vec!["BG-001".to_string()];
        assert_eq!(run_opentoonz(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn opentoonz_overlapping_cells_are_input() {
        let mut req = demo_request();
        req.columns[1].cells.push(OpenToonzCellSpec {
            drawing: "A-002".to_string(),
            start_frame: 6,
            hold_frames: 2,
        });
        assert_eq!(run_opentoonz(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn opentoonz_unknown_column_kind_is_input() {
        let mut req = demo_request();
        req.columns[0].kind = "hologram".to_string();
        assert_eq!(run_opentoonz(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn opentoonz_refusals_stay_unsupported() {
        let scene = OpenToonzScene::new(24, 48, SceneCamera::new("cam1", 1920, 1080)).unwrap();
        for err in [
            scene.render_scene().unwrap_err(),
            scene.draw().unwrap_err(),
            scene.apply_effect("blur").unwrap_err(),
            scene.load_tnz("scene.tnz").unwrap_err(),
            scene.export_video().unwrap_err(),
            scene.mix_audio().unwrap_err(),
            scene.transcribe().unwrap_err(),
        ] {
            assert_eq!(err.mcp_kind(), "unsupported");
        }
    }
}
