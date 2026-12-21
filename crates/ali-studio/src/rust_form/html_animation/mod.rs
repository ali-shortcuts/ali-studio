//! html-animation, Rust form (original re-expression of the workflow's shape).
//!
//! Source: acelera-agency/html-animation, MIT. One HTML file, one paused
//! Web Animations timeline, deterministic export to MP4 in 1:1, 4:5, 9:16.
//! This module is NOT a port of the repo's code: no repo script was run,
//! installed, or copied (the cloned content failed an execution-risk check).
//! It re-expresses the workflow shape in Rust over Ali Studio's Lane A
//! contract: `pixels = f(frame)`, seek + screenshot, never real-time play.

pub mod error;
pub mod plan;
pub mod scene;
pub mod verify;

pub use error::{HtmlAnimError, Result};
pub use plan::{AspectRatio, HtmlAnimJob, JobState, MotionLanguage, RenderPlan};
pub use scene::SceneSpec;
pub use verify::{FrameCheck, VerifyReport};

/// CLI request for one HTML-animation job. The scene is caller
/// supplied; the render itself is done by the Lane A driver
/// (seek + screenshot + ffmpeg) — this job plans, verifies and
/// records delivery, never fakes a render.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct HtmlAnimRequest {
    #[serde(default = "default_language")]
    pub language: String,
    pub scene: SceneSpec,
    #[serde(default = "default_aspect")]
    pub aspect: String,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default)]
    pub longest_still_s: f64,
    #[serde(default)]
    pub measured_duration_s: Option<f64>,
    #[serde(default)]
    pub frame_check: Option<FrameCheck>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

fn default_language() -> String {
    "rise".to_string()
}

fn default_aspect() -> String {
    "9x16".to_string()
}

fn default_fps() -> u32 {
    30
}

/// Result of one HTML-animation job.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HtmlAnimResult {
    pub state: JobState,
    pub plan: RenderPlan,
    pub verify_report: Option<VerifyReport>,
    pub delivered: bool,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the HTML-animation shape end to end: brief -> build scene
/// (Lane A contract enforced) -> verify (a motionless hold >= 2 s
/// blocks the render) -> plan the export -> optional frame check
/// (measured values only; missing measurement is `NotMeasured`,
/// never a fake pass) -> deliver (needs a measured duration within
/// 0.15 s of the plan). The repo's Playwright export is refused
/// `Unsupported` by `HtmlAnimJob::export_with_playwright`.
/// Rust-form workflow shape, NOT a port of html-animation's code.
pub fn run_html_anim(req: HtmlAnimRequest) -> Result<HtmlAnimResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("html-anim")?;
    let mut job = HtmlAnimJob::new(MotionLanguage::from_name(&req.language)?);
    job.build_scene(req.scene)?;
    job.verify(req.longest_still_s)?;
    let plan = job.plan_render(AspectRatio::from_name(&req.aspect)?, req.fps)?;
    let mut verify_report = None;
    if let Some(fc) = req.frame_check {
        let report = fc.verified()?;
        report.require_pass()?;
        verify_report = Some(report);
    }
    job.deliver(req.measured_duration_s)?;
    Ok(HtmlAnimResult {
            real_output,
        state: job.state,
        plan,
        verify_report,
        delivered: true,
    })
}
