//! Wick Editor workflow shape, re-expressed (merge round 13 prep).
//!
//! Original Rust re-expression only — NOT a port of Wick Editor
//! (Wicklets/wick-editor 1.19.3, GPL-3.0, unmaintained since
//! 2021-01-20). No Wick code, text, or asset was copied, vendored,
//! installed, or run, and this is not a clone, importer, or
//! Wick-compatible layer: `.wick`/`.wickobj` files are refused.
//!
//! Shape modelled here:
//! - nested-timeline animation (720x480 / 12 fps defaults, fps
//!   carried explicitly; root clip -> layers -> frames -> paths and
//!   child clips, `synced` | `single_frame`; four tween easings
//!   `none`/`in`/`out`/`in-out`) evaluated as a pure function of
//!   frame number (Lane A `seek(t)`; onion-skin ghosts never
//!   appear; 1-indexed Wick frame `n` = `(n - 1) * 1000 / fps` ms)
//!   -> review gate (bar 8/10, max 3 rounds) -> export plan
//!   (reels/shorts/tiktok caps via `lookup_preset`, ffmpeg command
//!   as data, never executed) -> deliver (verified only from a
//!   caller-supplied measured duration, ±150 ms).
//!
//! Honest refusals (`Unsupported`, never called): scripts / `eval`
//! (a frame carrying a script fails validation; there is no
//! JavaScript engine, ever), rendering, `.wick`/`.wickobj`
//! import/export, drawing tools, HTML/ZIP player export, and
//! `transcribe` (no weights).
//!
//! DEDUP at merge: local `WickError`/`ErrorKind` dropped for
//! `driver_common::DriverError` (String variants, `Cancelled`
//! unit); `Result` is `crate::rust_form::Result`; the review gate
//! is the shared `ReviewGate`/`AxisScore`; local `ExportPreset`
//! dropped for `tools::export::lookup_preset` (unknown preset is
//! therefore `Unsupported`, not the work dir's `Input`).
//! `WickEase` stays local: exactly four easings exist here.

pub mod export;
pub mod project;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;
use project::{
    WickClip, WickClipMode, WickEase, WickFrame, WickLayer, WickPath, WickProject, WickTimeline,
    WickTransform, WickTween, WickWorkflow,
};

pub use export::WickExportPlan;
pub use project::{
    wick_frame_to_ms, WickClip as WkClip, WickClipMode as WkClipMode, WickEase as WkEase,
    WickFrame as WkFrame, WickLayer as WkLayer, WickPath as WkPath, WickProject as WkProject,
    WickSceneItem as WkSceneItem, WickSceneState as WkSceneState, WickState as WkState,
    WickTimeline as WkTimeline, WickTransform as WkTransform, WickTween as WkTween,
    WickWorkflow as WkWorkflow, MAX_NESTING_DEPTH,
};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_width() -> u32 {
    720
}
fn default_height() -> u32 {
    480
}
fn default_fps() -> u32 {
    12
}
fn default_scale() -> f64 {
    1.0
}
fn default_opacity() -> f64 {
    1.0
}
fn default_mode() -> String {
    "synced".to_string()
}

/// One transform, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickTransformSpec {
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub rotation_deg: f64,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
}

impl Default for WickTransformSpec {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, scale: 1.0, rotation_deg: 0.0, opacity: 1.0 }
    }
}

impl From<&WickTransformSpec> for WickTransform {
    fn from(s: &WickTransformSpec) -> Self {
        WickTransform {
            x: s.x,
            y: s.y,
            scale: s.scale,
            rotation_deg: s.rotation_deg,
            opacity: s.opacity,
        }
    }
}

/// One tween, as written in the CLI spec. `easing` is exactly
/// `none` | `in` | `out` | `in-out`; anything else is `input`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickTweenSpec {
    pub easing: String,
    #[serde(default)]
    pub from: WickTransformSpec,
    #[serde(default)]
    pub to: WickTransformSpec,
}

/// One caller-supplied vector path, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickPathSpec {
    pub id: String,
    pub points: Vec<(f64, f64)>,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub fill: Option<String>,
}

/// One frame, as written in the CLI spec. Frames are 0-based,
/// `start`/`end` inclusive, sorted and non-overlapping per layer.
/// A non-null `script` is refused `unsupported` — scripts/eval are
/// never executed.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickFrameSpec {
    pub start: u32,
    pub end: u32,
    #[serde(default)]
    pub paths: Vec<WickPathSpec>,
    #[serde(default)]
    pub clips: Vec<WickClipSpec>,
    #[serde(default)]
    pub tween: Option<WickTweenSpec>,
    #[serde(default)]
    pub onion_skinned: bool,
    #[serde(default)]
    pub script: Option<String>,
}

/// One layer, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickLayerSpec {
    pub name: String,
    #[serde(default)]
    pub frames: Vec<WickFrameSpec>,
}

/// One (possibly nested) clip, as written in the CLI spec. `mode`
/// is `synced` | `single_frame` (with `single_frame` naming the
/// frozen 0-based frame).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickClipSpec {
    pub name: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub single_frame: Option<u32>,
    #[serde(default)]
    pub layers: Vec<WickLayerSpec>,
}

fn build_clip(spec: &WickClipSpec) -> Result<WickClip> {
    let mode = match spec.mode.as_str() {
        "synced" => WickClipMode::Synced,
        "single_frame" => WickClipMode::SingleFrame(spec.single_frame.ok_or_else(|| {
            DriverError::Input(format!(
                "clip '{}' mode single_frame needs a single_frame value",
                spec.name
            ))
        })?),
        other => {
            return Err(DriverError::Input(format!(
                "unknown clip mode {other:?} (synced | single_frame)"
            )))
        }
    };
    let mut layers = Vec::new();
    for layer in &spec.layers {
        let mut frames = Vec::new();
        for f in &layer.frames {
            let mut frame = WickFrame::new(f.start, f.end);
            frame.paths = f
                .paths
                .iter()
                .map(|p| WickPath {
                    id: p.id.clone(),
                    points: p.points.clone(),
                    closed: p.closed,
                    fill: p.fill.clone(),
                })
                .collect();
            for child in &f.clips {
                frame.clips.push(build_clip(child)?);
            }
            if let Some(t) = &f.tween {
                frame.tween = Some(WickTween {
                    easing: WickEase::parse(&t.easing)?,
                    from: WickTransform::from(&t.from),
                    to: WickTransform::from(&t.to),
                });
            }
            frame.onion_skinned = f.onion_skinned;
            frame.script = f.script.clone();
            frames.push(frame);
        }
        layers.push(WickLayer { name: layer.name.clone(), frames });
    }
    Ok(WickClip { name: spec.name.clone(), mode, timeline: WickTimeline { layers } })
}

/// One Wick-shaped project run: canvas -> layers -> keyframe ->
/// review -> export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickRequest {
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    /// Carried explicitly; 12 is only the spec default, never
    /// inherited silently by a built project.
    #[serde(default = "default_fps")]
    pub fps: u32,
    pub root: WickClipSpec,
    #[serde(default)]
    pub onion_skin_enabled: bool,
    /// Frames to sample with the pure `frame_state` function.
    #[serde(default)]
    pub sample_frames: Vec<u32>,
    /// Review score 0..=10 (pass needs >= 8).
    pub review_score: u8,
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

/// One sampled scene item, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickSampleItem {
    pub clip: String,
    pub layer: String,
    pub path_id: String,
    pub x: f64,
    pub y: f64,
    pub depth: usize,
}

/// One sampled frame state, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickSample {
    pub frame: u32,
    pub ms: u64,
    pub items: Vec<WickSampleItem>,
}

/// The export plan, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickExport {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u32,
    pub duration_ms: u64,
    pub loudness_lufs: f64,
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WickResult {
    pub state: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u32,
    pub duration_ms: u64,
    pub review_score: u8,
    pub review_rounds: u8,
    pub samples: Vec<WickSample>,
    pub export: WickExport,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_wick(mut req: WickRequest) -> Result<WickResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "wick", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    if let Some(r) = &real_output { req.measured_ms = Some(r.duration_ms); }
    let project = WickProject {
        width: req.width,
        height: req.height,
        fps: req.fps,
        root: build_clip(&req.root)?,
        onion_skin_enabled: req.onion_skin_enabled,
    };
    // Sample first: frame_state validates (a script anywhere in the
    // tree is refused Unsupported before any workflow step).
    let mut samples = Vec::new();
    for frame in &req.sample_frames {
        let s = project.frame_state(*frame)?;
        samples.push(WickSample {
            frame: s.frame,
            ms: s.ms,
            items: s
                .items
                .iter()
                .map(|i| WickSampleItem {
                    clip: i.clip.clone(),
                    layer: i.layer.clone(),
                    path_id: i.path_id.clone(),
                    x: i.transform.x,
                    y: i.transform.y,
                    depth: i.depth,
                })
                .collect(),
        });
    }
    let (width, height, fps) = (project.width, project.height, project.fps);
    let frames = project.duration_frames();
    let duration_ms = project.duration_ms();

    let mut workflow = WickWorkflow::new();
    workflow.set_canvas(project)?;
    workflow.add_layers()?;
    workflow.keyframe()?;
    // One score per CLI run: below bar is a failed delivery (Input
    // with the numbers), not a silent pass; a 3rd-round cancellation
    // cannot happen in a single run but propagates if it ever does.
    if !workflow.review(req.review_score)? {
        return Err(DriverError::Input(format!(
            "review score {}/10 below bar {REVIEW_BAR}/10; revise and review again (round {})",
            req.review_score,
            workflow.review_rounds()
        )));
    }
    let preset = lookup_preset(&req.preset)?;
    let plan = workflow.export_plan(preset)?;
    workflow.deliver(req.measured_ms)?;
    Ok(WickResult {
        state: format!("{:?}", workflow.state),
        width,
        height,
        fps,
        frames,
        duration_ms,
        review_score: req.review_score,
        review_rounds: workflow.review_rounds(),
        samples,
        export: WickExport {
            preset: plan.preset.name.to_string(),
            width: plan.preset.width,
            height: plan.preset.height,
            fps: plan.fps,
            frames: plan.frames,
            duration_ms: plan.duration_ms,
            loudness_lufs: plan.loudness_lufs,
            ffmpeg_command: plan.ffmpeg_command,
        },
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    /// The work dir's demo, as a CLI spec: one box path on frames
    /// 0..=11 tweened x 0 -> 200 under `out` easing at 12 fps.
    fn demo_request() -> WickRequest {
        WickRequest {
            width: 720,
            height: 480,
            fps: 12,
            root: WickClipSpec {
                name: "root".to_string(),
                mode: "synced".to_string(),
                single_frame: None,
                layers: vec![WickLayerSpec {
                    name: "main".to_string(),
                    frames: vec![WickFrameSpec {
                        start: 0,
                        end: 11,
                        paths: vec![WickPathSpec {
                            id: "box".to_string(),
                            points: vec![(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)],
                            closed: true,
                            fill: Some("#3366ff".to_string()),
                        }],
                        clips: Vec::new(),
                        tween: Some(WickTweenSpec {
                            easing: "out".to_string(),
                            from: WickTransformSpec::default(),
                            to: WickTransformSpec { x: 200.0, ..Default::default() },
                        }),
                        onion_skinned: false,
                        script: None,
                    }],
                }],
            },
            onion_skin_enabled: false,
            sample_frames: vec![0, 6, 11],
            review_score: 9,
            preset: "reels".to_string(),
            measured_ms: Some(1000),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn wick_demo_delivers() {
        let r = run_wick(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!((r.width, r.height, r.fps), (720, 480, 12));
        assert_eq!(r.frames, 12);
        assert_eq!(r.duration_ms, 1000);
        assert_eq!(r.review_rounds, 1);
        assert_eq!(r.samples.len(), 3);
        assert_eq!(r.samples[0].items[0].x, 0.0);
        assert!((r.samples[1].items[0].x - 158.7).abs() < 0.1);
        assert_eq!(r.samples[2].items[0].x, 200.0);
        assert_eq!(r.export.preset, "reels");
        assert_eq!((r.export.width, r.export.height), (1080, 1920));
        assert!(r.export.ffmpeg_command.contains("loudnorm=I=-14"));
    }

    #[test]
    fn wick_script_is_unsupported() {
        let mut req = demo_request();
        req.root.layers[0].frames[0].script = Some("this.x += 1".to_string());
        assert_eq!(run_wick(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn wick_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_score = 5;
        assert_eq!(run_wick(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn wick_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_ms = None;
        assert_eq!(run_wick(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn wick_unknown_preset_is_unsupported() {
        let mut req = demo_request();
        req.preset = "4k".to_string();
        assert_eq!(run_wick(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn wick_unknown_easing_and_mode_are_input() {
        let mut req = demo_request();
        req.root.layers[0].frames[0].tween.as_mut().unwrap().easing = "bounce".to_string();
        assert_eq!(run_wick(req).unwrap_err().mcp_kind(), "input");
        let mut req = demo_request();
        req.root.mode = "loop".to_string();
        assert_eq!(run_wick(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn wick_refusals_stay_refused() {
        let w = WickWorkflow::new();
        assert_eq!(w.run_script().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(w.render().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(w.import_wick_file().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(w.transcribe().unwrap_err().mcp_kind(), "unsupported");
    }
}
