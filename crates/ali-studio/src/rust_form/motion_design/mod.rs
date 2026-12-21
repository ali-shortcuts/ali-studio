//! Rust-form re-expression of the LottieFiles motion-design skill.
//!
//! ORIGINAL work, rebuilt as Rust from a high-level reading of the
//! skill's workflow (8-step checklist, three pillars, personality
//! archetypes, duration/easing tables, choreography rules, quality
//! checklist). It is NOT a port of the repo's code and contains NO
//! copied SKILL.md text: the skill is a Markdown instruction pack,
//! not a program, so there is no code to port.
//!
//! Shape: brief -> motion plan -> Lane A scene spec -> frame check.
//!
//! DEDUP (Agent T merge): the work dir's `MotionError` is gone —
//! errors are the crate's single `driver_common::DriverError` — and
//! its `SceneSpec` is gone — the shared `rust_form::SceneSpec` is
//! the only one. The skill's own render path (Creator MCP, a remote
//! hosted service needing sign-in) is refused as `Unsupported`:
//! Ali Studio renders motion locally through Lane A instead.

pub mod plan;
pub mod quality;
pub mod scene;

pub use plan::{
    Direction, Easing, ElementKind, Emotion, MotionBrief, MotionPlan, MotionPlanState, Personality,
    PlannedMotion,
};
pub use quality::{QualityReport, Severity};
pub use scene::{validate_motion_scene, FrameCheck};

use crate::driver_common::DriverError;
use crate::rust_form::{Result, SceneSpec};

/// Creator MCP is the skill's own render path: a remote hosted service
/// that needs a browser sign-in and an account. Ali Studio never
/// calls it. Returns the refusal so callers see the reason instead
/// of a fake render.
pub fn creator_mcp_export(_format: &str) -> Result<()> {
    Err(DriverError::Unsupported(
        "Creator MCP is a remote hosted service requiring sign-in; \
         Ali Studio renders motion locally through Lane A (seekable scene + ffmpeg), \
         never through a remote account"
            .to_string(),
    ))
}

/// Request for a one-shot motion-plan run (CLI / VideoEngine wrapper).
/// All input is caller-supplied; nothing is invented.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct MotionPlanRequest {
    pub brief: MotionBrief,
    /// Container width in px, for the 1/3 distance rule.
    pub screen_width_px: u32,
    #[serde(default)]
    pub has_follow_through: bool,
    /// The Lane A scene this plan is for (shared `SceneSpec`).
    pub scene: SceneSpec,
    /// Measured frame check, if a render already exists. Without it
    /// the frame check is reported as not measured, never faked.
    #[serde(default)]
    pub frame_check: Option<FrameCheck>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// Result of a motion-plan run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MotionPlanResult {
    pub plan: PlannedMotion,
    pub quality_passed: bool,
    pub quality: QualityReport,
    pub scene_validated: bool,
    /// Frame-check outcome, if measurements were supplied.
    pub frame_verified: Option<bool>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the whole motion-plan pipeline in order: brief -> plan ->
/// quality check -> scene validation -> frame check (if measured).
/// A quality report with CRITICAL findings does NOT fail the run:
/// the findings are returned for the caller to fix, not hidden —
/// the skill's checklist is advisory, the plan itself is computed.
pub fn run_motion_plan(req: MotionPlanRequest) -> Result<MotionPlanResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("motion-plan")?;
    let mut machine = MotionPlan::new();
    machine.brief(req.brief.clone())?;
    let planned = machine.plan()?.clone();
    let mut planned = planned;
    // The 1/3-distance rule can force a mid keyframe; the quality
    // check reports it, and the plan records it.
    if req.screen_width_px > 0 && req.brief.distance_px * 3 > req.screen_width_px {
        planned.needs_mid_keyframe = true;
    }
    let quality = quality::check(
        &req.brief,
        &planned,
        req.screen_width_px,
        req.has_follow_through,
    );
    let quality_passed = quality.passed();
    validate_motion_scene(&req.scene)?;
    machine.scene_specified()?;
    let frame_verified = match &req.frame_check {
        Some(check) => {
            let v = check.verified(&req.scene)?;
            machine.frame_checked()?;
            Some(v)
        }
        None => None,
    };
    Ok(MotionPlanResult {
            real_output,
        plan: planned,
        quality_passed,
        quality,
        scene_validated: true,
        frame_verified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creator_mcp_is_refused() {
        let err = creator_mcp_export("mp4").unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }
}
