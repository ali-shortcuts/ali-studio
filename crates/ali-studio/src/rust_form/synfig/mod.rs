//! Synfig wrapper (merge round 13 prep).
//!
//! Rust-form workflow shape only — NOT a port of Synfig Studio's
//! code (Synfig is GPL-3.0, reference only; no Synfig code, format
//! parser, asset, or documentation text was copied, vendored,
//! linked, or translated). This is not a clone and not an
//! importer. The shape modelled here: canvas -> ordered layer
//! stack (~45 layer kinds as data, animated opacity and named
//! parameters as waypoint values over time, group / switch-group
//! / time-loop structure) -> keyframe poses (with pose
//! duplication) -> optional bone skeleton (pose as data) ->
//! review gate (bar 8/10, max 3 rounds) -> export plan (video /
//! image sequence / Lottie, data only) -> deliver (verified only
//! from a caller-supplied measured frame count). Frame state is
//! a pure, deterministic function of frame.
//!
//! Honest refusals (`Unsupported`, never called): rendering (no
//! vector renderer or bone-deformation engine; blur / warp /
//! distort / Mandelbrot / Metaballs kinds are plan data only),
//! `.sif`/`.sifz` import (GPL project format, no reader),
//! skeleton deformation, and `transcribe` (no speech model
//! weights). A spec that asks for `render` or `import_sif` is
//! refused `unsupported` after the project itself validates, so
//! the refusal names the missing capability, not the input.
//!
//! DEDUP at merge: the work dir's `SynfigError` / `ErrorKind` and
//! its local review counter are dropped; the crate's single
//! `driver_common::DriverError` is used (`Cancelled` is a unit
//! variant, so cancelled messages are not preserved), the review
//! gate is the shared `rust_form::ReviewGate` / `AxisScore`, and
//! results use the crate's `rust_form::Result` alias. The export
//! target does not go through `tools::export::lookup_preset`
//! (see `export.rs`: canvas-resolution targets, not the vertical
//! delivery presets).

pub mod export;
pub mod param;
pub mod project;
pub mod skeleton;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use export::ExportTarget;
use param::{Interpolation, Param, Waypoint};
use project::{Canvas, Keyframe, Layer, LayerKind, ProjectState};
use skeleton::{Bone, Skeleton};

pub use export::{ExportPlan as SynfigExportPlan, ExportTarget as SynfigExportTarget};
pub use param::{
    Interpolation as SynfigInterpolation, Param as SynfigParam, Waypoint as SynfigWaypoint,
};
pub use project::{
    Canvas as SynfigCanvas, FrameState as SynfigFrameState, Keyframe as SynfigKeyframe,
    Layer as SynfigLayer, LayerKind as SynfigLayerKind, LayerState as SynfigLayerState,
    ProjectState as SynfigProjectState, SynfigProject,
};
pub use skeleton::{Bone as SynfigBone, Skeleton as SynfigSkeleton};

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

fn default_true() -> bool {
    true
}

/// One waypoint, as written in the CLI spec. `interpolation` is
/// `linear` | `clamped` | `constant` | `ease_in_out`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigWaypointSpec {
    pub frame: u32,
    pub value: f64,
    pub interpolation: String,
}

/// One parameter (a value over time), as written in the CLI spec.
/// No waypoints = static (uses `default`), recorded as static.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigParamSpec {
    pub name: String,
    pub default: f64,
    #[serde(default)]
    pub waypoints: Vec<SynfigWaypointSpec>,
}

/// One layer, as written in the CLI spec. `kind` is one of the
/// ~45 `LayerKind::label` strings; only `group` and
/// `switch_group` may carry `children`, `active_child` is
/// switch-group only, and `time_loop` is time-loop only.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigLayerSpec {
    pub kind: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    /// Animated opacity, validated to 0.0..=1.0 (never clamped).
    /// Absent: static 1.0.
    #[serde(default)]
    pub opacity: Option<SynfigParamSpec>,
    #[serde(default)]
    pub params: Vec<SynfigParamSpec>,
    #[serde(default)]
    pub children: Vec<SynfigLayerSpec>,
    #[serde(default)]
    pub active_child: Option<SynfigParamSpec>,
    /// TimeLoop only: repeated `[start, end)` segment.
    #[serde(default)]
    pub time_loop: Option<(u32, u32)>,
}

/// One keyframe pose, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigKeyframeSpec {
    pub frame: u32,
    pub length_frames: u32,
    pub description: String,
}

/// Pose reuse, as written in the CLI spec: duplicate the pose at
/// `from_frame` to `to_frame` (copies the pose, never a transition).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigDuplicateKeyframeSpec {
    pub from_frame: u32,
    pub to_frame: u32,
}

/// One bone, as written in the CLI spec. `angle_deg` is the bone
/// angle over time, in degrees.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigBoneSpec {
    pub name: String,
    #[serde(default)]
    pub parent: Option<String>,
    pub length: f64,
    pub angle_deg: SynfigParamSpec,
}

/// The optional bone skeleton, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigSkeletonSpec {
    pub bones: Vec<SynfigBoneSpec>,
}

/// One Synfig project run: canvas -> layers -> pose -> review ->
/// export plan -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigRequest {
    pub name: String,
    pub width_px: u32,
    pub height_px: u32,
    /// 1..=120.
    pub fps: u32,
    pub duration_frames: u32,
    /// Ordered layer stack, bottom -> top.
    pub layers: Vec<SynfigLayerSpec>,
    #[serde(default)]
    pub keyframes: Vec<SynfigKeyframeSpec>,
    #[serde(default)]
    pub duplicate_keyframe: Option<SynfigDuplicateKeyframeSpec>,
    #[serde(default)]
    pub skeleton: Option<SynfigSkeletonSpec>,
    /// Frames whose evaluated state is reported (pure function of
    /// frame; each must be inside `0..duration_frames`).
    #[serde(default)]
    pub sample_frames: Vec<u32>,
    /// Review scores 0..=10, one per round (pass needs >= 8;
    /// the 3rd failed round cancels). At least one is required.
    pub review_scores: Vec<u32>,
    /// Export target: `video` | `image_sequence` | `lottie`
    /// (a plan only, never a render).
    pub export_target: String,
    /// Caller-measured frame count (absent: not_measured).
    #[serde(default)]
    pub measured_frames: Option<u32>,
    /// Asking to render is refused `unsupported` (no renderer).
    #[serde(default)]
    pub render: bool,
    /// Asking to import a `.sif`/`.sifz` file is refused
    /// `unsupported` (GPL project format, no reader).
    #[serde(default)]
    pub import_sif: Option<String>,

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
pub struct SynfigExport {
    pub target: String,
    pub width_px: u32,
    pub height_px: u32,
    pub fps: u32,
    pub frame_start: u32,
    pub frame_end: u32,
    pub layer_count: usize,
    pub keyframe_count: usize,
}

/// One evaluated parameter value, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigParamValue {
    pub name: String,
    pub value: f64,
}

/// One evaluated layer, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigLayerStateReport {
    pub name: String,
    pub kind: String,
    pub visible: bool,
    pub opacity: f64,
    pub params: Vec<SynfigParamValue>,
}

/// One bone angle, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigPoseEntry {
    pub bone: String,
    pub angle_deg: f64,
}

/// The evaluated state at one sampled frame, as reported.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigFrameStateReport {
    pub frame: u32,
    pub layers: Vec<SynfigLayerStateReport>,
    pub pose: Vec<SynfigPoseEntry>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SynfigResult {
    pub name: String,
    pub state: String,
    pub width_px: u32,
    pub height_px: u32,
    pub fps: u32,
    pub duration_frames: u32,
    pub duration_ms: u64,
    /// Top-level layers in the stack.
    pub layers: usize,
    pub keyframes: usize,
    pub bones: usize,
    pub review_rounds: u8,
    pub export: SynfigExport,
    pub frame_states: Vec<SynfigFrameStateReport>,
    pub measured_frames: u32,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn build_param(spec: &SynfigParamSpec) -> Result<Param> {
    let mut waypoints = Vec::new();
    for w in &spec.waypoints {
        waypoints.push(Waypoint::new(
            w.frame,
            w.value,
            Interpolation::from_label(&w.interpolation)?,
        ));
    }
    Ok(Param::animated(&spec.name, spec.default, waypoints))
}

fn build_layer(spec: &SynfigLayerSpec) -> Result<Layer> {
    let mut layer = Layer::new(LayerKind::from_label(&spec.kind)?, &spec.name);
    layer.visible = spec.visible;
    if let Some(opacity) = &spec.opacity {
        layer = layer.with_opacity(build_param(opacity)?);
    }
    for param in &spec.params {
        layer = layer.with_param(build_param(param)?);
    }
    if !spec.children.is_empty() {
        let mut children = Vec::new();
        for child in &spec.children {
            children.push(build_layer(child)?);
        }
        layer = layer.with_children(children);
    }
    if let Some(active) = &spec.active_child {
        layer = layer.with_active_child(build_param(active)?);
    }
    if let Some((start, end)) = spec.time_loop {
        layer = layer.with_time_loop(start, end);
    }
    Ok(layer)
}

pub fn run_synfig(req: SynfigRequest) -> Result<SynfigResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "synfig", req.execute_real, &req.source_path, &req.output_path,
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
            "review_scores must name at least one review round".to_string(),
        ));
    }
    let canvas = Canvas::new(req.width_px, req.height_px, req.fps, req.duration_frames)?;
    let mut project = SynfigProject::new(canvas)?;
    for spec in &req.layers {
        project.add_layer(build_layer(spec)?)?;
    }
    if let Some(skeleton) = &req.skeleton {
        let mut bones = Vec::new();
        for bone in &skeleton.bones {
            bones.push(Bone::new(
                &bone.name,
                bone.parent.as_deref(),
                bone.length,
                build_param(&bone.angle_deg)?,
            ));
        }
        project.set_skeleton(Skeleton { bones })?;
    }
    for spec in &req.keyframes {
        project.add_keyframe(Keyframe::new(
            spec.frame,
            spec.length_frames,
            &spec.description,
        ))?;
    }
    if let Some(dup) = &req.duplicate_keyframe {
        project.duplicate_keyframe(dup.from_frame, dup.to_frame)?;
    }

    // Sampled frame states are evaluated before posing, exactly as
    // the work-dir demo did; evaluation is a pure function of frame
    // and does not depend on the state machine.
    let mut frame_states = Vec::new();
    for frame in &req.sample_frames {
        let state = project.frame_state(*frame)?;
        frame_states.push(SynfigFrameStateReport {
            frame: state.frame,
            layers: state
                .layers
                .iter()
                .map(|l| SynfigLayerStateReport {
                    name: l.name.clone(),
                    kind: l.kind.label().to_string(),
                    visible: l.visible,
                    opacity: l.opacity,
                    params: l
                        .params
                        .iter()
                        .map(|(name, value)| SynfigParamValue {
                            name: name.clone(),
                            value: *value,
                        })
                        .collect(),
                })
                .collect(),
            pose: state
                .pose
                .iter()
                .map(|(bone, angle_deg)| SynfigPoseEntry {
                    bone: bone.clone(),
                    angle_deg: *angle_deg,
                })
                .collect(),
        });
    }

    project.pose()?;
    // One score per round: a below-bar score is retried with the
    // next score; the last score's error (or a cancellation, or an
    // out-of-range score) is the run's error.
    let mut reviewed = false;
    for (i, score) in req.review_scores.iter().enumerate() {
        match project.review(*score) {
            Ok(()) => {
                reviewed = true;
                break;
            }
            Err(e) => {
                let last = i + 1 == req.review_scores.len();
                if last || *score > 10 || e.mcp_kind() == "cancelled" {
                    return Err(e);
                }
            }
        }
    }
    if !reviewed {
        // Unreachable: a non-empty score list either passes, or its
        // last error returns above. Kept honest rather than assumed.
        return Err(DriverError::Input(
            "review did not pass within the supplied scores".to_string(),
        ));
    }

    // Capability refusals, after the project itself validates.
    if let Some(path) = &req.import_sif {
        project.import_sif(path)?;
    }
    if req.render {
        project.render()?;
    }

    let plan = project.export_plan(ExportTarget::from_label(&req.export_target)?)?;
    project.deliver(req.measured_frames)?;
    Ok(SynfigResult {
        name: req.name.clone(),
        state: format!("{:?}", ProjectState::Delivered),
        width_px: canvas.width_px,
        height_px: canvas.height_px,
        fps: canvas.fps,
        duration_frames: canvas.duration_frames,
        duration_ms: canvas.duration_ms(),
        layers: project.layers.len(),
        keyframes: project.keyframes.len(),
        bones: project
            .skeleton
            .as_ref()
            .map(|s| s.bones.len())
            .unwrap_or(0),
        review_rounds: project.review_rounds,
        export: SynfigExport {
            target: plan.target.label().to_string(),
            width_px: plan.width_px,
            height_px: plan.height_px,
            fps: plan.fps,
            frame_start: plan.frame_start,
            frame_end: plan.frame_end,
            layer_count: plan.layer_count,
            keyframe_count: plan.keyframe_count,
        },
        frame_states,
        // `deliver` only succeeds against a measured count equal to
        // the plan, so this is the measured value, never assumed.
        measured_frames: req.measured_frames.unwrap_or(0),
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn param(name: &str, default: f64, waypoints: Vec<(u32, f64, &str)>) -> SynfigParamSpec {
        SynfigParamSpec {
            name: name.to_string(),
            default,
            waypoints: waypoints
                .into_iter()
                .map(|(frame, value, interpolation)| SynfigWaypointSpec {
                    frame,
                    value,
                    interpolation: interpolation.to_string(),
                })
                .collect(),
        }
    }

    fn layer(kind: &str, name: &str) -> SynfigLayerSpec {
        SynfigLayerSpec {
            kind: kind.to_string(),
            name: name.to_string(),
            visible: true,
            opacity: None,
            params: Vec::new(),
            children: Vec::new(),
            active_child: None,
            time_loop: None,
        }
    }

    /// The work dir's demo, as a CLI spec: 1920x1080@24, 48 frames;
    /// ball opacity 0->1 (ease_in_out) and x 0->100 (linear), a
    /// switch group mouth-o -> mouth-a at frame 24, an arm bone
    /// 0->90 degrees, a duplicated keyframe pose, review 6/10 then
    /// 9/10, a Lottie export plan, delivered at measured 48 frames.
    /// Mirrors `merge-ready/demo.json` exactly.
    fn demo_request() -> SynfigRequest {
        let mut ball = layer("circle", "ball");
        ball.opacity = Some(param(
            "opacity",
            1.0,
            vec![(0, 0.0, "ease_in_out"), (12, 1.0, "linear")],
        ));
        ball.params = vec![param(
            "x",
            0.0,
            vec![(0, 0.0, "linear"), (24, 100.0, "linear")],
        )];
        let mut mouth = layer("switch_group", "mouth");
        mouth.children = vec![layer("circle", "mouth-o"), layer("rectangle", "mouth-a")];
        mouth.active_child = Some(param(
            "active",
            0.0,
            vec![(0, 0.0, "constant"), (24, 1.0, "constant")],
        ));
        SynfigRequest {
            name: "synfig-demo".to_string(),
            width_px: 1920,
            height_px: 1080,
            fps: 24,
            duration_frames: 48,
            layers: vec![ball, mouth],
            keyframes: vec![
                SynfigKeyframeSpec {
                    frame: 0,
                    length_frames: 12,
                    description: "start".to_string(),
                },
                SynfigKeyframeSpec {
                    frame: 24,
                    length_frames: 12,
                    description: "end".to_string(),
                },
            ],
            duplicate_keyframe: Some(SynfigDuplicateKeyframeSpec {
                from_frame: 0,
                to_frame: 36,
            }),
            skeleton: Some(SynfigSkeletonSpec {
                bones: vec![
                    SynfigBoneSpec {
                        name: "spine".to_string(),
                        parent: None,
                        length: 10.0,
                        angle_deg: param("angle", 0.0, Vec::new()),
                    },
                    SynfigBoneSpec {
                        name: "arm".to_string(),
                        parent: Some("spine".to_string()),
                        length: 8.0,
                        angle_deg: param(
                            "angle",
                            0.0,
                            vec![(0, 0.0, "linear"), (24, 90.0, "linear")],
                        ),
                    },
                ],
            }),
            sample_frames: vec![0, 12, 24, 47],
            review_scores: vec![6, 9],
            export_target: "lottie".to_string(),
            measured_frames: Some(48),
            render: false,
            import_sif: None,
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn synfig_demo_delivers() {
        let r = run_synfig(demo_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.duration_ms, 2000);
        assert_eq!((r.layers, r.keyframes, r.bones), (2, 3, 2));
        assert_eq!(r.review_rounds, 2); // 6/10 refused, then 9/10 passes
        assert_eq!(r.export.target, "lottie");
        assert_eq!((r.export.frame_start, r.export.frame_end), (0, 48));
        assert_eq!((r.export.layer_count, r.export.keyframe_count), (2, 3));
        assert_eq!(r.measured_frames, 48);
        assert_eq!(r.frame_states.len(), 4);
        // Frame 0: ball invisible at x=0, mouth-o shown, arm at 0.
        let f0 = &r.frame_states[0];
        assert_eq!(f0.layers[0].opacity, 0.0);
        assert_eq!(f0.layers[0].params[0].value, 0.0);
        assert!(f0.layers.iter().any(|l| l.name == "mouth-o"));
        assert!(!f0.layers.iter().any(|l| l.name == "mouth-a"));
        // Frame 24: ball opaque at x=100, mouth-a shown, arm at 90.
        let f24 = &r.frame_states[2];
        assert_eq!(f24.layers[0].opacity, 1.0);
        assert_eq!(f24.layers[0].params[0].value, 100.0);
        assert!(f24.layers.iter().any(|l| l.name == "mouth-a"));
        assert_eq!(f24.pose[1].angle_deg, 90.0);
    }

    #[test]
    fn synfig_render_is_unsupported() {
        let mut req = demo_request();
        req.render = true;
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn synfig_import_sif_is_unsupported() {
        let mut req = demo_request();
        req.import_sif = Some("scene.sif".to_string());
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn synfig_review_below_bar_blocks_delivery() {
        let mut req = demo_request();
        req.review_scores = vec![5];
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn synfig_review_three_failures_cancel() {
        let mut req = demo_request();
        req.review_scores = vec![5, 6, 7];
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn synfig_unmeasured_delivery_is_not_measured() {
        let mut req = demo_request();
        req.measured_frames = None;
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn synfig_wrong_measurement_fails_delivery() {
        let mut req = demo_request();
        req.measured_frames = Some(47);
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn synfig_unknown_kind_interpolation_and_target_are_input() {
        let mut req = demo_request();
        req.layers[0].kind = "hologram".to_string();
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "input");

        let mut req = demo_request();
        req.layers[0].params[0].waypoints[0].interpolation = "bounce".to_string();
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "input");

        let mut req = demo_request();
        req.export_target = "gif".to_string();
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn synfig_opacity_out_of_range_is_input_not_clamped() {
        let mut req = demo_request();
        req.layers[0].opacity = Some(param("opacity", 1.5, Vec::new()));
        assert_eq!(run_synfig(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn synfig_transcribe_and_deform_stay_refused() {
        let p = SynfigProject::new(Canvas::new(1920, 1080, 24, 48).unwrap()).unwrap();
        assert_eq!(p.transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.render().unwrap_err().mcp_kind(), "unsupported");
    }
}
