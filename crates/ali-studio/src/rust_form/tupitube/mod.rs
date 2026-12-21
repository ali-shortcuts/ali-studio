//! TupiTube wrapper (merge round 13).
//!
//! Rust-form workflow shape only — NOT a port of TupiTube's code
//! (GPL-2.0-or-later per its official docs; LICENSE file not read
//! verbatim — see RUST-FORM.md). GPL reference only: clean-room
//! re-expression of the workflow shape from RUST-FORM-SPEC.md. No
//! TupiTube code, parser, render engine, doc text, or asset was
//! copied, vendored, linked, translated, or executed. Never label
//! this a port, clone, or importer.
//!
//! Shape modelled here:
//! - canvas -> scenes -> three-mode layers (frames / static
//!   background / dynamic background) -> exposure-sheet cells
//!   (empty / hold / tween) -> camera pan/zoom -> director review
//!   (shared gate, bar 8/10, max 3 rounds) -> export plan
//!   (reels/shorts/tiktok caps via `tools::export::lookup_preset`)
//!   -> deliver (verified only from a caller-supplied measured
//!   duration, ±150 ms);
//! - drawings, library props and audio are caller-supplied assets
//!   referenced by id; lip-sync cues are caller data; onion skin is
//!   authoring-only data and never appears in a sampled frame.
//!
//! Honest refusals (`Unsupported`, never faked): rendering,
//! drawing/rasterisation, `.tup` import/export, bones/particles/
//! morphing, YouTube publish, onion-skin rendering, every export
//! format except MP4 (SWF/OGG/MPEG/AVI/MOV/image-sequence/
//! sprite-sheet), and transcribe (no speech model weights).

pub mod project;
pub mod workflow;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use project::{
    AudioTrack, Camera, Canvas, Cell, DrawingAsset, Layer, LayerKind, Library, LibraryProp,
    LipSyncCue, OnionSkin, PropKind, Rgba, Scene, Tween, TweenProperty, Value,
};
use workflow::{ExportFormat, State, Workflow};

pub use project::{
    is_frame_boundary as tupi_is_frame_boundary, AudioTrack as TupiAudioTrack,
    Camera as TupiCamera, CameraState as TupiCameraState, Canvas as TupiCanvas, Cell as TupiCell,
    DrawingAsset as TupiDrawingAsset, FrameState as TupiFrameState, Layer as TupiLayer,
    LayerKind as TupiLayerKind, LayerState as TupiLayerState, Library as TupiLibrary,
    LibraryProp as TupiLibraryProp, LipSyncCue as TupiLipSyncCue, OnionSkin as TupiOnionSkin,
    PropKind as TupiPropKind, Rgba as TupiRgba, Scene as TupiScene, TupiProject,
    Tween as TupiTween, TweenProperty as TupiTweenProperty, Value as TupiValue,
};
pub use workflow::{
    ExportFormat as TupiExportFormat, ExportPlan as TupiExportPlan, SceneClip as TupiSceneClip,
    State as TupiState, Workflow as TupiWorkflow,
};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds (the shared gate's defaults).
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_background() -> [u8; 4] {
    [255, 255, 255, 255]
}

fn default_format() -> String {
    "mp4".to_string()
}

/// Canvas, as written in the CLI spec. `background` is `[r, g, b, a]`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeCanvasSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    #[serde(default = "default_background")]
    pub background: [u8; 4],
}

/// One caller-supplied drawing image, referenced by id.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeDrawingSpec {
    pub id: String,
    pub path: String,
}

/// One library prop, as written in the CLI spec.
/// `kind` is `image` | `audio`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubePropSpec {
    pub id: String,
    pub kind: String,
    pub path: String,
}

/// A tween value: a bare number (scalar), `{"x": .., "y": ..}`
/// (vec2), or `{"r": .., "g": .., "b": .., "a": ..}` (colour).
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum TupiTubeValueSpec {
    Scalar(f64),
    Vec2 { x: f64, y: f64 },
    Colour { r: u8, g: u8, b: u8, a: u8 },
}

impl From<TupiTubeValueSpec> for Value {
    fn from(v: TupiTubeValueSpec) -> Self {
        match v {
            TupiTubeValueSpec::Scalar(s) => Value::Scalar(s),
            TupiTubeValueSpec::Vec2 { x, y } => Value::Vec2 { x, y },
            TupiTubeValueSpec::Colour { r, g, b, a } => Value::Colour(Rgba { r, g, b, a }),
        }
    }
}

/// One linear tween. `property` is `position` | `colour` |
/// `rotation` | `scale` | `shear` | `opacity`.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeTweenSpec {
    pub property: TupiTubeTweenPropertySpec,
    pub from: TupiTubeValueSpec,
    pub to: TupiTubeValueSpec,
    pub start_frame: u32,
    pub end_frame: u32,
}

/// Tween property names, as written in the CLI spec (snake_case).
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TupiTubeTweenPropertySpec {
    Position,
    Colour,
    Rotation,
    Scale,
    Shear,
    Opacity,
}

impl From<TupiTubeTweenPropertySpec> for TweenProperty {
    fn from(p: TupiTubeTweenPropertySpec) -> Self {
        match p {
            TupiTubeTweenPropertySpec::Position => TweenProperty::Position,
            TupiTubeTweenPropertySpec::Colour => TweenProperty::Colour,
            TupiTubeTweenPropertySpec::Rotation => TweenProperty::Rotation,
            TupiTubeTweenPropertySpec::Scale => TweenProperty::Scale,
            TupiTubeTweenPropertySpec::Shear => TweenProperty::Shear,
            TupiTubeTweenPropertySpec::Opacity => TweenProperty::Opacity,
        }
    }
}

impl TupiTubeTweenSpec {
    fn build(&self) -> Result<Tween> {
        Tween::new(
            self.property.into(),
            self.from.into(),
            self.to.into(),
            self.start_frame,
            self.end_frame,
        )
    }
}

/// One exposure-sheet cell. `kind` is `empty` (needs `start_frame`
/// + `frames`), `hold` (needs `start_frame`, `drawing_id`,
/// `exposure`), or `tween` (needs `tween`; `drawing_id` optional).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeCellSpec {
    pub kind: String,
    #[serde(default)]
    pub start_frame: Option<u32>,
    #[serde(default)]
    pub frames: Option<u32>,
    #[serde(default)]
    pub drawing_id: Option<String>,
    #[serde(default)]
    pub exposure: Option<u32>,
    #[serde(default)]
    pub tween: Option<TupiTubeTweenSpec>,
}

/// Authoring-only onion skin (never rendered, never sampled).
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeOnionSkinSpec {
    pub prev: u8,
    pub next: u8,
    pub opacity: f32,
}

/// One layer. `kind` is `frames` | `static_background` |
/// `dynamic_background`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeLayerSpec {
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub cells: Vec<TupiTubeCellSpec>,
    #[serde(default)]
    pub onion_skin: Option<TupiTubeOnionSkinSpec>,
}

/// Camera pan (position tween) / zoom (scale tween); either may be
/// absent (static on that axis).
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeCameraSpec {
    #[serde(default)]
    pub pan: Option<TupiTubeTweenSpec>,
    #[serde(default)]
    pub zoom: Option<TupiTubeTweenSpec>,
}

/// One scene: exposure-sheet layers (bottom = back) over `frames`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeSceneSpec {
    pub name: String,
    pub frames: u32,
    #[serde(default)]
    pub layers: Vec<TupiTubeLayerSpec>,
    #[serde(default)]
    pub camera: TupiTubeCameraSpec,
}

/// One caller-supplied lip-sync cue.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeLipSyncSpec {
    pub frame: u32,
    pub mouth_id: String,
}

/// Timing-only audio track referencing a library audio prop.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeAudioSpec {
    pub prop_id: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub lip_sync: Vec<TupiTubeLipSyncSpec>,
}

/// One TupiTube project run: canvas -> scenes -> layers timed ->
/// review -> export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeRequest {
    pub name: String,
    pub canvas: TupiTubeCanvasSpec,
    #[serde(default)]
    pub drawings: Vec<TupiTubeDrawingSpec>,
    #[serde(default)]
    pub library_props: Vec<TupiTubePropSpec>,
    pub scenes: Vec<TupiTubeSceneSpec>,
    #[serde(default)]
    pub audio: Option<TupiTubeAudioSpec>,
    /// Global frames to sample (`frame_state` + mouth) in the result.
    #[serde(default)]
    pub sample_frames: Vec<u32>,
    /// Review scores 0..=10, tried in order until one passes
    /// (>= 8) or the gate cancels on the 3rd failure.
    pub review_scores: Vec<u8>,
    /// Export preset: reels | shorts | tiktok.
    pub preset: String,
    /// Export format: only `mp4` plans; swf/ogg/mpeg/avi/mov/
    /// image_sequence/sprite_sheet/youtube refuse `unsupported`.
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

/// One sampled frame, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeSample {
    pub frame: u32,
    pub scene: String,
    pub frame_in_scene: u32,
    /// `"layer:drawing"` per layer, bottom to top (`-` = empty).
    pub layers: Vec<String>,
    pub camera_pan: [f64; 2],
    pub camera_zoom: f64,
    pub mouth: Option<String>,
}

/// One scene clip in the export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeSceneClip {
    pub scene_name: String,
    pub start_frame: u32,
    pub frames: u32,
}

/// The export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeExport {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_frames: u32,
    pub duration_ms: u64,
    pub audio_lufs: f64,
    pub scene_clips: Vec<TupiTubeSceneClip>,
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TupiTubeResult {
    pub name: String,
    pub state: String,
    pub duration_frames: u32,
    pub duration_ms: u64,
    pub scenes: usize,
    pub layers: usize,
    pub sampled: Vec<TupiTubeSample>,
    pub review_rounds: u8,
    pub export: TupiTubeExport,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_layer_kind(kind: &str) -> Result<LayerKind> {
    match kind {
        "frames" | "Frames" => Ok(LayerKind::Frames),
        "static_background" | "static-background" | "StaticBackground" => {
            Ok(LayerKind::StaticBackground)
        }
        "dynamic_background" | "dynamic-background" | "DynamicBackground" => {
            Ok(LayerKind::DynamicBackground)
        }
        other => Err(DriverError::Input(format!(
            "unknown layer kind {other:?} (frames | static_background | dynamic_background)"
        ))),
    }
}

fn parse_prop_kind(kind: &str) -> Result<PropKind> {
    match kind {
        "image" | "Image" => Ok(PropKind::Image),
        "audio" | "Audio" => Ok(PropKind::Audio),
        other => Err(DriverError::Input(format!(
            "unknown library prop kind {other:?} (image | audio)"
        ))),
    }
}

fn parse_format(format: &str) -> Result<ExportFormat> {
    match format {
        "mp4" | "Mp4" => Ok(ExportFormat::Mp4),
        "ogg" | "Ogg" => Ok(ExportFormat::Ogg),
        "mpeg" | "Mpeg" => Ok(ExportFormat::Mpeg),
        "avi" | "Avi" => Ok(ExportFormat::Avi),
        "mov" | "Mov" => Ok(ExportFormat::Mov),
        "swf" | "Swf" => Ok(ExportFormat::Swf),
        "image_sequence" | "image-sequence" | "ImageSequence" => Ok(ExportFormat::ImageSequence),
        "sprite_sheet" | "sprite-sheet" | "SpriteSheet" => Ok(ExportFormat::SpriteSheet),
        "youtube" | "Youtube" => Ok(ExportFormat::Youtube),
        other => Err(DriverError::Input(format!(
            "unknown export format {other:?} (mp4 | ogg | mpeg | avi | mov | swf | image_sequence | sprite_sheet | youtube)"
        ))),
    }
}

fn build_cell(spec: &TupiTubeCellSpec) -> Result<Cell> {
    let need = |what: &str| DriverError::Input(format!("{} cell needs {what}", spec.kind));
    match spec.kind.as_str() {
        "empty" | "Empty" => Ok(Cell::Empty {
            start_frame: spec.start_frame.ok_or_else(|| need("start_frame"))?,
            frames: spec.frames.ok_or_else(|| need("frames"))?,
        }),
        "hold" | "Hold" => Ok(Cell::Hold {
            start_frame: spec.start_frame.ok_or_else(|| need("start_frame"))?,
            drawing_id: spec.drawing_id.clone().ok_or_else(|| need("drawing_id"))?,
            exposure: spec.exposure.ok_or_else(|| need("exposure"))?,
        }),
        "tween" | "Tween" => Ok(Cell::Tween {
            drawing_id: spec.drawing_id.clone(),
            tween: spec.tween.ok_or_else(|| need("tween"))?.build()?,
        }),
        other => Err(DriverError::Input(format!(
            "unknown cell kind {other:?} (empty | hold | tween)"
        ))),
    }
}

fn build_project(req: &TupiTubeRequest) -> Result<TupiProject> {
    let [r, g, b, a] = req.canvas.background;
    let canvas = Canvas::new(
        req.canvas.width,
        req.canvas.height,
        req.canvas.fps,
        Rgba { r, g, b, a },
    )?;
    let mut drawings = Vec::new();
    for spec in &req.drawings {
        drawings.push(DrawingAsset::new(spec.id.clone(), spec.path.clone())?);
    }
    let mut props = Vec::new();
    for spec in &req.library_props {
        props.push(LibraryProp::new(
            spec.id.clone(),
            parse_prop_kind(&spec.kind)?,
            spec.path.clone(),
        )?);
    }
    let mut scenes = Vec::new();
    for spec in &req.scenes {
        let mut layers = Vec::new();
        for layer in &spec.layers {
            let mut cells = Vec::new();
            for cell in &layer.cells {
                cells.push(build_cell(cell)?);
            }
            let mut built = Layer::new(parse_layer_kind(&layer.kind)?, layer.name.clone(), cells);
            if let Some(onion) = layer.onion_skin {
                built.onion_skin = Some(OnionSkin::new(onion.prev, onion.next, onion.opacity)?);
            }
            layers.push(built);
        }
        let mut scene = Scene::new(spec.name.clone(), layers, spec.frames);
        scene.camera = Camera {
            pan: spec.camera.pan.map(|t| t.build()).transpose()?,
            zoom: spec.camera.zoom.map(|t| t.build()).transpose()?,
        };
        scenes.push(scene);
    }
    let audio = req.audio.as_ref().map(|spec| AudioTrack {
        prop_id: spec.prop_id.clone(),
        start_ms: spec.start_ms,
        duration_ms: spec.duration_ms,
        lip_sync: spec
            .lip_sync
            .iter()
            .map(|cue| LipSyncCue {
                frame: cue.frame,
                mouth_id: cue.mouth_id.clone(),
            })
            .collect(),
    });
    Ok(TupiProject {
        canvas,
        scenes,
        drawings,
        library: Library { props },
        audio,
    })
}

pub fn run_tupitube(mut req: TupiTubeRequest) -> Result<TupiTubeResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "tupitube", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    let project = build_project(&req)?;
    let scenes = project.scenes.len();
    let layers: usize = project.scenes.iter().map(|s| s.layers.len()).sum();
    let duration_frames = project.total_frames();
    let duration_ms = project.duration_ms();

    let mut workflow = Workflow::new(project);
    workflow.set_canvas()?;
    workflow.build_scenes()?;
    workflow.mark_timed()?;

    let mut sampled = Vec::new();
    for frame in &req.sample_frames {
        let state = workflow.project.frame_state(*frame)?;
        sampled.push(TupiTubeSample {
            frame: *frame,
            scene: state.scene_name,
            frame_in_scene: state.frame_in_scene,
            layers: state
                .layers
                .iter()
                .map(|l| format!("{}:{}", l.name, l.drawing_id.as_deref().unwrap_or("-")))
                .collect(),
            camera_pan: [state.camera.pan.0, state.camera.pan.1],
            camera_zoom: state.camera.zoom,
            mouth: workflow.project.mouth_at(*frame).map(str::to_string),
        });
    }

    if req.review_scores.is_empty() {
        return Err(DriverError::Input(
            "review_scores must not be empty (bar 8/10, max 3 rounds)".to_string(),
        ));
    }
    let mut last_err = None;
    let mut passed = false;
    for score in &req.review_scores {
        if *score > 10 {
            return Err(DriverError::Input(format!(
                "review score {score} outside 0..=10"
            )));
        }
        match workflow.review(*score) {
            Ok(()) => {
                passed = true;
                break;
            }
            // A below-bar round is revisable; cancellation (3rd
            // failure) and invalid scores stop the run.
            Err(e @ DriverError::Input(_)) if workflow.state == State::LayersTimed => {
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    if !passed {
        return Err(last_err.unwrap_or_else(|| {
            DriverError::Input("review never passed (bar 8/10, max 3 rounds)".to_string())
        }));
    }
    let review_rounds = workflow.gate.rounds_used;

    let preset = lookup_preset(&req.preset)?;
    let plan = workflow
        .plan_export(preset, parse_format(&req.format)?)?
        .clone();
    workflow.deliver(req.measured_ms)?;

    Ok(TupiTubeResult {
        name: req.name,
        state: format!("{:?}", workflow.state),
        duration_frames,
        duration_ms,
        scenes,
        layers,
        sampled,
        review_rounds,
        export: TupiTubeExport {
            preset: plan.preset.name.to_string(),
            width: plan.preset.width,
            height: plan.preset.height,
            fps: plan.fps,
            duration_frames: plan.duration_frames,
            duration_ms: plan.duration_ms,
            audio_lufs: plan.audio_lufs,
            scene_clips: plan
                .scene_clips
                .iter()
                .map(|c| TupiTubeSceneClip {
                    scene_name: c.scene_name.clone(),
                    start_frame: c.start_frame,
                    frames: c.frames,
                })
                .collect(),
            ffmpeg_command: plan.ffmpeg_command,
        },
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: 24 frames @24 fps, static
    /// bg + dynamic clouds switching at frame 12, hero position
    /// tween, camera pan/zoom 1.00->2.00, mouth closed->open at 12,
    /// review 6/10 refused then 9/10 passes, reels plan, measured
    /// delivery.
    fn demo_request() -> TupiTubeRequest {
        let hold = |start_frame: u32, drawing_id: &str, exposure: u32| TupiTubeCellSpec {
            kind: "hold".to_string(),
            start_frame: Some(start_frame),
            frames: None,
            drawing_id: Some(drawing_id.to_string()),
            exposure: Some(exposure),
            tween: None,
        };
        let tween = |property, from, to| TupiTubeTweenSpec {
            property,
            from,
            to,
            start_frame: 0,
            end_frame: 23,
        };
        TupiTubeRequest {
            name: "tupitube-demo".to_string(),
            canvas: TupiTubeCanvasSpec {
                width: 1920,
                height: 1080,
                fps: 24,
                background: [255, 255, 255, 255],
            },
            drawings: ["bg", "cloud-a", "cloud-b", "hero-a"]
                .iter()
                .map(|id| TupiTubeDrawingSpec {
                    id: id.to_string(),
                    path: if *id == "hero-a" {
                        "hero-a.svg".to_string()
                    } else {
                        format!("{id}.png")
                    },
                })
                .collect(),
            library_props: vec![TupiTubePropSpec {
                id: "voice".to_string(),
                kind: "audio".to_string(),
                path: "voice.wav".to_string(),
            }],
            scenes: vec![TupiTubeSceneSpec {
                name: "intro".to_string(),
                frames: 24,
                layers: vec![
                    TupiTubeLayerSpec {
                        kind: "static_background".to_string(),
                        name: "bg".to_string(),
                        cells: vec![hold(0, "bg", 24)],
                        onion_skin: None,
                    },
                    TupiTubeLayerSpec {
                        kind: "dynamic_background".to_string(),
                        name: "clouds".to_string(),
                        cells: vec![hold(0, "cloud-a", 12), hold(12, "cloud-b", 12)],
                        onion_skin: None,
                    },
                    TupiTubeLayerSpec {
                        kind: "frames".to_string(),
                        name: "hero".to_string(),
                        cells: vec![TupiTubeCellSpec {
                            kind: "tween".to_string(),
                            start_frame: None,
                            frames: None,
                            drawing_id: Some("hero-a".to_string()),
                            exposure: None,
                            tween: Some(tween(
                                TupiTubeTweenPropertySpec::Position,
                                TupiTubeValueSpec::Vec2 { x: 0.0, y: 0.0 },
                                TupiTubeValueSpec::Vec2 { x: 100.0, y: 50.0 },
                            )),
                        }],
                        onion_skin: Some(TupiTubeOnionSkinSpec {
                            prev: 1,
                            next: 1,
                            opacity: 0.5,
                        }),
                    },
                ],
                camera: TupiTubeCameraSpec {
                    pan: Some(tween(
                        TupiTubeTweenPropertySpec::Position,
                        TupiTubeValueSpec::Vec2 { x: 0.0, y: 0.0 },
                        TupiTubeValueSpec::Vec2 { x: 24.0, y: 0.0 },
                    )),
                    zoom: Some(tween(
                        TupiTubeTweenPropertySpec::Scale,
                        TupiTubeValueSpec::Scalar(1.0),
                        TupiTubeValueSpec::Scalar(2.0),
                    )),
                },
            }],
            audio: Some(TupiTubeAudioSpec {
                prop_id: "voice".to_string(),
                start_ms: 0,
                duration_ms: 1000,
                lip_sync: vec![
                    TupiTubeLipSyncSpec {
                        frame: 0,
                        mouth_id: "closed".to_string(),
                    },
                    TupiTubeLipSyncSpec {
                        frame: 12,
                        mouth_id: "open".to_string(),
                    },
                ],
            }),
            sample_frames: vec![0, 11, 12, 23],
            review_scores: vec![6, 9],
            preset: "reels".to_string(),
            format: "mp4".to_string(),
            measured_ms: Some(1000),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn tupitube_demo_delivers() {
        let r = run_tupitube(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!((r.duration_frames, r.duration_ms), (24, 1000));
        assert_eq!((r.scenes, r.layers), (1, 3));
        assert_eq!(r.review_rounds, 2);
        assert_eq!(r.sampled.len(), 4);
        assert_eq!(r.sampled[0].layers[1], "clouds:cloud-a");
        assert_eq!(r.sampled[2].layers[1], "clouds:cloud-b");
        assert_eq!(r.sampled[0].mouth.as_deref(), Some("closed"));
        assert_eq!(r.sampled[2].mouth.as_deref(), Some("open"));
        assert!((r.sampled[3].camera_zoom - 2.0).abs() < 1e-9);
        assert_eq!(r.export.preset, "reels");
        assert_eq!(
            (r.export.width, r.export.height, r.export.duration_ms),
            (1080, 1920, 1000)
        );
        assert_eq!(r.export.scene_clips.len(), 1);
        assert!(r.export.ffmpeg_command.contains("scale=1080:1920"));
    }

    #[test]
    fn tupitube_swf_export_is_unsupported() {
        let mut req = demo_request();
        req.format = "swf".to_string();
        assert_eq!(run_tupitube(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn tupitube_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_scores = vec![6];
        assert_eq!(run_tupitube(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request();
        req.review_scores = vec![5, 6, 7];
        assert_eq!(run_tupitube(req).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn tupitube_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_tupitube(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn tupitube_unknown_preset_is_unsupported() {
        let mut req = demo_request();
        req.preset = "prores".to_string();
        assert_eq!(run_tupitube(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn tupitube_project_file_drawing_is_unsupported() {
        let mut req = demo_request();
        req.drawings[0].path = "scene.tup".to_string();
        assert_eq!(run_tupitube(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn tupitube_unknown_layer_kind_is_input() {
        let mut req = demo_request();
        req.scenes[0].layers[0].kind = "bones".to_string();
        assert_eq!(run_tupitube(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn tupitube_refusals_stay_unsupported() {
        assert_eq!(workflow::render().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            workflow::transcribe().unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            workflow::import_project_file("x.tup")
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
    }
}
