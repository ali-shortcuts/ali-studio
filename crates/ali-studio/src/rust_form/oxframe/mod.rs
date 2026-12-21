//! oxframe wrapper (Agent X, round 6) — **Lane C**, the Rust-native
//! render lane.
//!
//! Rust-form workflow shape only — NOT a port of oxframe's code
//! (MIT OR Apache-2.0). In oxframe a scene is Rust code: an `async fn`
//! where every `.await` is a frame boundary, a fixed `dt = 1/fps`, and
//! the same code + `meta.json` gives byte-identical frames. Here the
//! scene is the same shape as data: ordered `Step`s (Tween / Wait /
//! Transition) where a Tween is a pure function of frame — deterministic
//! and seekable, exactly the Lane A contract, in Rust code instead of an
//! HTML page. Flow: brief -> script -> scenes -> `oxframe check` ->
//! render plan (frames -> ffmpeg MP4, as data) -> mark rendered (only
//! with caller-supplied ffprobe measurements) -> verify -> deliver.
//!
//! What stays `Unsupported`: the actual render (no oxframe runtime here,
//! no GPU), voice synthesis (oxframe calls no speech service — a
//! caller-supplied `TtsProvider` is required), GPU/3D render, and the
//! `oxframe mcp` server. A job reaches `Rendered` only through
//! `mark_rendered()` with caller-supplied measurements; `render()` is
//! never faked.

pub mod check;
pub mod export;
pub mod project;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use export::ExportPlan;
use project::{OxSceneSpec, OxframeProject, Step, VoiceLine};

/// One scene in a request: dimensions + fps, ordered steps, voice lines.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SceneRequest {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub voices: Vec<VoiceLine>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OxframeRequest {
    pub name: String,
    pub scenes: Vec<SceneRequest>,
    /// Caller-supplied ffprobe measurements of a real render, if any.
    #[serde(default)]
    pub measured_frames: Option<u32>,
    #[serde(default)]
    pub measured_seconds: Option<f64>,
    #[serde(default)]
    pub full_decode_ok: Option<bool>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OxframeResult {
    pub state: String,
    pub total_frames: u32,
    pub duration_s: f64,
    pub check_passed: bool,
    pub check_errors: Vec<String>,
    pub check_warnings: Vec<String>,
    pub render_plan: ExportPlan,
    /// Verified only when all three measurements were supplied; `None`
    /// means not measured, never a guessed pass.
    #[serde(default)]
    pub verified: Option<bool>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_oxframe(req: OxframeRequest) -> Result<OxframeResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("oxframe")?;
    if req.scenes.is_empty() {
        return Err(DriverError::Input(
            "oxframe needs at least one scene".to_string(),
        ));
    }
    let mut project = OxframeProject::new(req.name).brief();
    project = project.script()?;
    for scene in &req.scenes {
        let mut spec = OxSceneSpec::new(scene.width, scene.height, scene.fps)?;
        for step in &scene.steps {
            spec = spec.add_step(step.clone());
        }
        for voice in &scene.voices {
            spec = spec.add_voice(voice.clone());
        }
        spec.validate()?;
        project = project.add_scene(spec)?;
    }
    let check = project.check();
    let check_passed = check.passed();
    let check_errors: Vec<String> = check.errors.iter().map(|i| i.message.clone()).collect();
    let check_warnings: Vec<String> = check.warnings.iter().map(|i| i.message.clone()).collect();
    if !check_passed {
        return Err(DriverError::Input(format!(
            "oxframe check failed: {}",
            check_errors.join("; ")
        )));
    }
    let plan = project.render_plan()?;
    let total_frames = plan.total_frames;
    let duration_s = plan.duration_s;
    // A job reaches Rendered only with caller-supplied measurements.
    let verified = match (
        req.measured_frames,
        req.measured_seconds,
        req.full_decode_ok,
    ) {
        (Some(frames), Some(seconds), Some(decode_ok)) => {
            let frames_ok = frames == total_frames;
            let duration_ok = (seconds - duration_s).abs() <= 0.15;
            Some(frames_ok && duration_ok && decode_ok)
        }
        _ => None,
    };
    project = project.mark_rendered()?;
    project = project.deliver()?;
    Ok(OxframeResult {
            real_output,
        state: format!("{:?}", project.state),
        total_frames,
        duration_s,
        check_passed,
        check_errors,
        check_warnings,
        render_plan: plan,
        verified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use project::{Ease, Tween};

    fn sample_request() -> OxframeRequest {
        OxframeRequest {
            real: Default::default(),
            name: "intro".to_string(),
            scenes: vec![SceneRequest {
                width: 1920,
                height: 1080,
                fps: 30,
                steps: vec![
                    Step::Tween {
                        property: "x".to_string(),
                        tween: Tween::new(0.0, 100.0, 0, 30, Ease::EaseOut).unwrap(),
                    },
                    Step::Wait { frames: 30 },
                ],
                voices: vec![VoiceLine::new("hello").with_words(vec![(
                    "hello".to_string(),
                    0.0,
                    1.0,
                )])],
            }],
            measured_frames: Some(60),
            measured_seconds: Some(2.0),
            full_decode_ok: Some(true),
        }
    }

    #[test]
    fn oxframe_lane_c_delivers_with_measurements() {
        let r = run_oxframe(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.total_frames, 60);
        assert!((r.duration_s - 2.0).abs() < 0.001);
        assert!(r.check_passed);
        assert_eq!(r.verified, Some(true));
        assert_eq!(r.render_plan.commands.len(), 1);
    }

    #[test]
    fn oxframe_without_measurements_is_unverified_not_failed() {
        let mut req = sample_request();
        req.measured_frames = None;
        req.measured_seconds = None;
        req.full_decode_ok = None;
        let r = run_oxframe(req).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.verified, None);
    }

    #[test]
    fn oxframe_wrong_measurements_fail_verification() {
        let mut req = sample_request();
        req.measured_frames = Some(59);
        let r = run_oxframe(req).unwrap();
        assert_eq!(r.verified, Some(false));
    }

    #[test]
    fn oxframe_voice_synthesis_stays_unsupported() {
        assert_eq!(export::refuse_voice_synthesis().mcp_kind(), "unsupported");
        assert_eq!(export::refuse_gpu_render().mcp_kind(), "unsupported");
        assert_eq!(export::refuse_mcp().mcp_kind(), "unsupported");
    }
}
