//! Motion wrapper (Agent AB, round 9).
//!
//! Rust-form workflow shape only — NOT a port of motiondivision/motion's
//! code (MIT core). Built from the Motion core workflow shape (paused
//! timeline, time-integrated springs, seek contract) re-expressed in
//! original Rust; no repo text was copied and no repo code was run,
//! installed, or built here. Motion+ (paid) content is never used.
//!
//! The shape: a scene (`width`, `height`, `fps`, `duration_ms`,
//! `source`, vendored local assets), a timeline of segments with
//! `at` / `stagger` / labels, a frame check on caller-measured frames,
//! a review gate (bar 8/10, max 3 rounds — a passing score rescues the
//! job even after 3 failed rounds, the 3rd failed round is `Cancelled`),
//! a render plan (exact ffmpeg command as data), and delivery verified
//! from caller-measured frames only. Springs are time-integrated at
//! 240 Hz so a seek is exact; `controls.time = frame / fps` is the seek
//! contract — the Lane A shape.
//!
//! DEDUP at merge: the work dir's own `MotionError` struct + `ErrorKind`
//! enum and its `Result` alias were dropped for the crate's single
//! `driver_common::DriverError` and `rust_form::Result`. The work dir's
//! local `ReviewGate` was dropped for the crate's shared
//! `rust_form::ReviewGate` (same bar-8 / 3-round semantics, with the
//! rescue rule preserved: a passing score after 3 failed rounds still
//! passes). `SceneSpec::new` still returns `Result<SceneSpec, String>`
//! (a plain message — the wrapper maps it to `DriverError::Input`);
//! `controls` / `timeline` / `ease` keep their `Result<..., String>`
//! signatures for the same reason. `Keyframe` / `Transition` / `At` /
//! `Segment` / `Timeline` / `Ease` / `Spring` gained serde derives so
//! the CLI/MCP request can carry them. The motion-local `SceneSpec`
//! (validates JS source text) is NOT the crate's shared
//! `rust_form::SceneSpec` — different shapes, both kept, both named in
//! their own module docs.
//!
//! Honest refusals, never faked: scroll / inView / gestures / wall-clock
//! loops / `Date.now()` / unseeded randomness are refused `Input` by
//! `SceneSpec::validate` (the scene is not a Lane A scene at all);
//! network fetches at render time are refused `Input` the same way;
//! Motion+ is `Unsupported`; a frame check whose counts do not match
//! the scene is `NotMeasured`; delivery needs the caller-measured
//! frame count to equal the planned frame count.

pub mod controls;
pub mod ease;
pub mod job;
pub mod scene;
pub mod timeline;

use crate::driver_common::DriverError;
use crate::rust_form::Result;

pub use controls::{AnimationControls, ControlsState};
pub use ease::{Ease, Spring};
pub use job::{JobStage, MotionJob, RenderPlan};
pub use scene::{SceneSpec, SeededRandom};
pub use timeline::{At, Keyframe, Segment, Timeline, Transition};

/// One Motion run: build scene -> frame check -> review -> render plan
/// -> seek -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MotionRequest {
    pub brief: String,
    /// Scene input {width, height, fps, duration_ms, source, assets}.
    pub scene: SceneInput,
    /// Timeline segments (with at / stagger / duration).
    pub segments: Vec<Segment>,
    /// Timeline labels ({name, at_s}).
    #[serde(default)]
    pub labels: Vec<(String, f64)>,
    /// Optional explicit timeline duration (s); absent: computed.
    #[serde(default)]
    pub duration_ms: Option<f64>,
    /// Caller-measured frame count from a probe render.
    pub frames_checked: u64,
    /// Caller-measured count of frames differing from a reference run
    /// (0 = deterministic; review needs 0).
    pub frames_differing: u64,
    /// Review score 0..=10 (pass needs >= 8).
    pub review_score: u8,
    /// Optional frame to seek to (for the seek contract check).
    #[serde(default)]
    pub seek_frame: Option<u64>,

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
pub struct SceneInput {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: f64,
    pub source: String,
    #[serde(default)]
    pub assets: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MotionResult {
    pub stage: String,
    pub frames: u64,
    pub duration_ms: f64,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    /// Segment start times in seconds (from the timeline).
    pub seek_times_s: Vec<f64>,
    pub ffmpeg_cmd: String,
    /// `controls.time` for `seek_frame`, when requested.
    #[serde(default)]
    pub seek_s: Option<f64>,
    pub delivered: bool,

    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_motion(req: MotionRequest) -> Result<MotionResult> {
    // Round 3 execute_real: caller frames/clips/source rendered
    // for real via the shared renderer; default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "motion", req.execute_real, &req.source_path, &req.output_path,
        &req.work_dir, &req.real_frames, &req.real_clips,
        &req.real_transitions, &req.audio_path, req.real_width,
        req.real_height, req.real_vertical, &req.real_effects)?;
    let asset_refs: Vec<&str> = req.scene.assets.iter().map(|s| s.as_str()).collect();
    let scene = SceneSpec::new(
        req.scene.width,
        req.scene.height,
        req.scene.fps,
        req.scene.duration_ms,
        &req.scene.source,
        &asset_refs,
    )
    .map_err(DriverError::Input)?;
    let labels: Vec<(&str, f64)> = req
        .labels
        .iter()
        .map(|(name, at)| (name.as_str(), *at))
        .collect();
    let timeline =
        Timeline::new(req.segments, &labels, req.duration_ms).map_err(DriverError::Input)?;
    let mut job = MotionJob::new(&req.brief)?;
    job.build_scene(scene, timeline)?;
    job.frame_check(req.frames_checked, req.frames_differing)?;
    job.review(req.review_score)?;
    let plan = job.render_plan()?.clone();
    let seek_s = match req.seek_frame {
        Some(frame) => Some(job.seek_for_frame(frame)?),
        None => None,
    };
    job.deliver()?;
    let delivered = job.stage == JobStage::Delivered;
    Ok(MotionResult {
        stage: format!("{:?}", job.stage),
        frames: plan.frames,
        duration_ms: plan.duration_ms,
        fps: plan.fps,
        width: plan.width,
        height: plan.height,
        seek_times_s: plan.seek_times_s,
        ffmpeg_cmd: plan.ffmpeg_cmd,
        seek_s,
        delivered,
            real_output,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> MotionRequest {
        MotionRequest {
            brief: "launch".to_string(),
            scene: SceneInput {
                width: 1920,
                height: 1080,
                fps: 30,
                duration_ms: 2_000.0,
                source: "const tl = timeline(); tl.animate(logo, {opacity: [0, 1]}); tl.pause();".to_string(),
                assets: vec!["logo.png".to_string()],
            },
            segments: vec![
                Segment::new(
                    "logo",
                    "opacity",
                    vec![Keyframe::new(0.0, 0.0), Keyframe::new(1000.0, 1.0)],
                    Transition::Keyframes(Ease::Linear),
                )
                .unwrap()
                .duration(1000.0)
                .unwrap(),
                Segment::new(
                    "title",
                    "y",
                    vec![Keyframe::new(0.0, 0.0), Keyframe::new(1000.0, 100.0)],
                    Transition::Keyframes(Ease::EaseOut),
                )
                .unwrap()
                .duration(1000.0)
                .unwrap(),
            ],
            labels: vec![("intro".to_string(), 0.0), ("main".to_string(), 1.0)],
            duration_ms: None,
            frames_checked: 60,
            frames_differing: 0,
            review_score: 9,
            seek_frame: Some(30),
                    execute_real: false, source_path: None, output_path: None,
            work_dir: None, real_frames: Vec::new(), real_clips: Vec::new(),
            real_transitions: Vec::new(), audio_path: None,
            real_width: None, real_height: None, real_vertical: false, real_effects: Vec::new(),
}
    }

    #[test]
    fn motion_delivers_sample() {
        let r = run_motion(sample_request()).unwrap();
        assert_eq!(r.stage, "Delivered");
        assert_eq!(r.frames, 60);
        assert_eq!(r.duration_ms, 2_000.0);
        // seek_times_s is one entry per frame (controls.time = frame / fps).
        assert_eq!(r.seek_times_s.len(), 60);
        assert_eq!(r.seek_times_s[0], 0.0);
        assert!((r.seek_times_s[30] - 1.0).abs() < 1e-9);
        assert!(r.ffmpeg_cmd.contains("out.mp4"));
        assert!((r.seek_s.unwrap() - 1.0).abs() < 1e-9);
        assert!(r.delivered);
    }

    #[test]
    fn motion_wall_clock_source_refused() {
        // SceneSpec::validate refuses wall-clock sources as `input`
        // (the scene is not a Lane A scene at all).
        let mut req = sample_request();
        req.scene.source = "Date.now()".to_string();
        assert_eq!(run_motion(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn motion_frame_check_mismatch_refused() {
        let mut req = sample_request();
        req.frames_checked = 59;
        assert_eq!(
            run_motion(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }
}
