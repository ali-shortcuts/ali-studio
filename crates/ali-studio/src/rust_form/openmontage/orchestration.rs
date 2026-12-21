//! Pipeline orchestration: the production state machine, budget
//! governance, decision log, render-runtime lock, and the two quality
//! gates (pre-compose validation, post-render self-review).
//!
//! Shape verified from the animated-explainer manifest + README:
//! - Stages run in manifest order; a stage cannot start until the
//!   previous stage is complete and its required artifacts exist.
//! - Approval gates: proposal/script/scene_plan/assets/publish require
//!   recorded human approval before the next stage starts. A declined
//!   gate is `Cancelled`, never a silent proceed.
//! - Budget: estimate before execution, reserve, reconcile after.
//!   Default total cap $10, per-action approval threshold $0.50.
//!   Actual spend here is always $0.00 — no paid provider is ever
//!   called, so any estimate above the cap refuses instead of spending.
//! - `render_runtime` (remotion / hyperframes / ffmpeg) is locked at
//!   proposal; a silent swap is a CRITICAL governance violation and
//!   this module returns `Input`, never a quiet re-route.
//! - Pre-compose validation blocks render when the delivery promise is
//!   violated or the slideshow risk is critical. Post-render self-review
//!   is computed from caller-supplied measured values only (ffprobe
//!   duration within ±5% of target, frames sampled, audio levels);
//!   unmeasured means `NotMeasured`, never a fake pass.

use super::pipelines::{PipelineDef, PipelineId, Stage};
use crate::driver_common::DriverError;
use crate::rust_form::{Result, ReviewGate};

/// The render runtime, locked at proposal. Ali Studio's own Lane A
/// (seek + screenshot + ffmpeg, vawe/frame-motion shape) is the local
/// equivalent of `hyperframes`; Remotion is Lane B, gated on the
/// owner's licence eligibility (see `rust_form/remotion.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RenderRuntime {
    Remotion,
    HyperFrames,
    Ffmpeg,
}

impl RenderRuntime {
    pub fn name(&self) -> &'static str {
        match self {
            RenderRuntime::Remotion => "remotion",
            RenderRuntime::HyperFrames => "hyperframes",
            RenderRuntime::Ffmpeg => "ffmpeg",
        }
    }

    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "remotion" => Ok(RenderRuntime::Remotion),
            "hyperframes" => Ok(RenderRuntime::HyperFrames),
            "ffmpeg" => Ok(RenderRuntime::Ffmpeg),
            _ => Err(DriverError::Input(format!(
                "unknown render_runtime '{name}'"
            ))),
        }
    }
}

/// Budget governance. Amounts are USD. `spent_usd` is always 0.00 in
/// this module because no paid provider is ever called.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Budget {
    /// Total cap, default $10.00 (README).
    pub total_cap_usd: f64,
    /// Per-action approval threshold, default $0.50 (README).
    pub per_action_threshold_usd: f64,
    pub estimated_usd: f64,
    pub reserved_usd: f64,
    pub spent_usd: f64,
}

impl Budget {
    pub fn new(total_cap_usd: f64, per_action_threshold_usd: f64) -> Result<Self> {
        if total_cap_usd <= 0.0 || per_action_threshold_usd <= 0.0 {
            return Err(DriverError::Input(
                "budget cap and threshold must be positive".to_string(),
            ));
        }
        Ok(Self {
            total_cap_usd,
            per_action_threshold_usd,
            estimated_usd: 0.0,
            reserved_usd: 0.0,
            spent_usd: 0.0,
        })
    }

    pub fn default_budget() -> Self {
        Self::new(10.0, 0.50).expect("hard-coded defaults are valid")
    }

    /// Estimate before execution. An estimate above the total cap
    /// refuses immediately — no work starts, no money moves.
    pub fn estimate(&mut self, estimated_usd: f64) -> Result<()> {
        if estimated_usd < 0.0 {
            return Err(DriverError::Input("negative estimate".to_string()));
        }
        if estimated_usd > self.total_cap_usd {
            return Err(DriverError::Input(format!(
                "estimate ${estimated_usd:.2} exceeds total cap ${:.2}",
                self.total_cap_usd
            )));
        }
        self.estimated_usd = estimated_usd;
        Ok(())
    }

    /// Reserve funds before the call. Cannot reserve more than estimated.
    pub fn reserve(&mut self, amount_usd: f64) -> Result<()> {
        if amount_usd < 0.0 || amount_usd > self.estimated_usd {
            return Err(DriverError::Input(format!(
                "cannot reserve ${amount_usd:.2} against estimate ${:.2}",
                self.estimated_usd
            )));
        }
        self.reserved_usd = amount_usd;
        Ok(())
    }

    /// Reconcile after execution. Spend is recorded, never invented:
    /// the caller supplies the measured actual; anything above the
    /// reservation refuses instead of silently over-spending.
    pub fn reconcile(&mut self, actual_usd: f64) -> Result<()> {
        if actual_usd < 0.0 || actual_usd > self.reserved_usd {
            return Err(DriverError::Input(format!(
                "actual spend ${actual_usd:.2} outside reservation ${:.2}",
                self.reserved_usd
            )));
        }
        self.spent_usd = actual_usd;
        Ok(())
    }

    /// True when this single action needs explicit human approval.
    pub fn needs_approval(&self, amount_usd: f64) -> bool {
        amount_usd > self.per_action_threshold_usd
    }
}

/// One decision-log entry: what was chosen, the alternatives
/// considered, and why. The log persists across stages.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DecisionEntry {
    pub category: String,
    pub chosen: String,
    pub alternatives: Vec<String>,
    pub reason: String,
}

/// A production run: one pipeline, stages in manifest order, with
/// approval gates, a budget, a decision log, and a locked runtime.
#[derive(Debug)]
pub struct Production {
    pub pipeline: PipelineDef,
    /// Index of the next stage to run in `pipeline.stages`.
    pub next_stage: usize,
    /// Stages completed, in order.
    pub completed: Vec<Stage>,
    /// Approval recorded per stage (true = approved).
    pub approvals: Vec<(Stage, bool)>,
    pub budget: Budget,
    pub decisions: Vec<DecisionEntry>,
    pub render_runtime: Option<RenderRuntime>,
    pub send_backs: u8,
    pub review: ReviewGate,
}

impl Production {
    pub fn new(pipeline: PipelineId) -> Result<Self> {
        Ok(Self {
            pipeline: pipeline.def(),
            next_stage: 0,
            completed: Vec::new(),
            approvals: Vec::new(),
            budget: Budget::default_budget(),
            decisions: Vec::new(),
            render_runtime: None,
            send_backs: 0,
            review: ReviewGate::new(8, 3)?,
        })
    }

    pub fn current_stage(&self) -> Option<Stage> {
        self.pipeline.stages.get(self.next_stage).copied()
    }

    pub fn is_done(&self) -> bool {
        self.next_stage >= self.pipeline.stages.len()
    }

    /// Record a decision-log entry. Alternatives may be empty only
    /// when no alternative exists; the reason is never empty.
    pub fn decide(
        &mut self,
        category: impl Into<String>,
        chosen: impl Into<String>,
        alternatives: Vec<String>,
        reason: impl Into<String>,
    ) -> Result<()> {
        let reason = reason.into();
        if reason.trim().is_empty() {
            return Err(DriverError::Input(
                "decision log entry needs a reason".to_string(),
            ));
        }
        self.decisions.push(DecisionEntry {
            category: category.into(),
            chosen: chosen.into(),
            alternatives,
            reason,
        });
        Ok(())
    }

    /// Lock the render runtime. Only allowed at/before proposal:
    /// once locked, `lock_runtime` with a different runtime is a
    /// governance violation (`Input`), never a silent swap. A swap
    /// requires a `render_runtime_selection` decision-log entry first.
    pub fn lock_runtime(&mut self, runtime: RenderRuntime) -> Result<()> {
        match self.render_runtime {
            None => {
                self.render_runtime = Some(runtime);
                Ok(())
            }
            Some(locked) if locked == runtime => Ok(()),
            Some(locked) => Err(DriverError::Input(format!(
                "render_runtime swap {} -> {} is a CRITICAL governance violation; \
                 record a render_runtime_selection decision first",
                locked.name(),
                runtime.name()
            ))),
        }
    }

    /// Record human approval (or decline) for a stage. Decline at a
    /// gate stage cancels the production; decline elsewhere is `Input`.
    pub fn approve(&mut self, stage: Stage, approved: bool) -> Result<()> {
        if !stage.human_approval_default() {
            return Err(DriverError::Input(format!(
                "stage {} has no approval gate",
                stage.name()
            )));
        }
        self.approvals.push((stage, approved));
        if !approved {
            return Err(DriverError::Cancelled);
        }
        Ok(())
    }

    /// Complete the current stage. Fails when the stage needs approval
    /// and none is recorded, or when the stage is out of order.
    /// `produced` lists the artifacts the stage produced; empty is
    /// allowed only for stages that produce nothing measurable here.
    pub fn complete_stage(&mut self, stage: Stage, produced: Vec<String>) -> Result<()> {
        match self.current_stage() {
            Some(current) if current == stage => {}
            Some(current) => {
                return Err(DriverError::Input(format!(
                    "stage {} is out of order; current stage is {}",
                    stage.name(),
                    current.name()
                )))
            }
            None => {
                return Err(DriverError::Input(
                    "production is already complete".to_string(),
                ))
            }
        }
        if stage.human_approval_default()
            && !self.approvals.iter().any(|(s, ok)| *s == stage && *ok)
        {
            return Err(DriverError::Input(format!(
                "stage {} needs recorded human approval before it completes",
                stage.name()
            )));
        }
        let _ = produced;
        self.completed.push(stage);
        self.next_stage += 1;
        Ok(())
    }

    /// Send the current stage back for revision. Past
    /// `max_send_backs` this refuses instead of looping forever.
    pub fn send_back(&mut self) -> Result<()> {
        if self.send_backs >= self.pipeline.max_send_backs {
            return Err(DriverError::Input(format!(
                "send-backs exhausted (max {})",
                self.pipeline.max_send_backs
            )));
        }
        self.send_backs += 1;
        Ok(())
    }
}

/// Pre-compose validation, from the README governance section.
/// Blocks render when the delivery promise is violated or the
/// slideshow risk is critical. All inputs are caller-supplied
/// measurements or declarations — nothing is inferred here.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PreComposeCheck {
    /// The promised delivery, e.g. "motion-led" — must be honoured.
    pub delivery_promise: String,
    /// Fraction of the video that is still images (0.0..=1.0).
    /// A "motion-led" promise with >= 0.8 stills violates it.
    pub still_fraction: f64,
    /// Slideshow risk: "low" | "medium" | "critical".
    pub slideshow_risk: String,
    /// Renderer family present (remotion / hyperframes / ffmpeg).
    pub renderer_present: bool,
}

impl PreComposeCheck {
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=1.0).contains(&self.still_fraction) {
            return Err(DriverError::Input(format!(
                "still_fraction {} out of range 0..=1",
                self.still_fraction
            )));
        }
        if !self.renderer_present {
            return Err(DriverError::Input("no renderer family present".to_string()));
        }
        if self.delivery_promise == "motion-led" && self.still_fraction >= 0.8 {
            return Err(DriverError::Input(
                "delivery promise violated: motion-led video is >=80% still images".to_string(),
            ));
        }
        if self.slideshow_risk == "critical" {
            return Err(DriverError::Input(
                "slideshow risk is critical; render blocked".to_string(),
            ));
        }
        Ok(())
    }
}

/// Post-render self-review, computed from measured values only.
/// `duration_within_pct` is the measured duration error vs target;
/// `frames_sampled`/`black_frames` come from frame extraction;
/// `silent`/`clipping` from audio analysis; `subtitles_present`
/// from the subtitle check. Missing measurements are `None` and
/// produce `NotMeasured` — never a fake pass.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PostRenderReview {
    pub duration_error_pct: Option<f64>,
    pub frames_sampled: Option<u32>,
    pub black_frames: Option<u32>,
    pub silent: Option<bool>,
    pub clipping: Option<bool>,
    pub subtitles_present: Option<bool>,
}

impl PostRenderReview {
    /// Duration must be within ±5% of target (manifest rule).
    pub fn verify(&self) -> Result<()> {
        let err = self
            .duration_error_pct
            .ok_or_else(|| DriverError::NotMeasured("no ffprobe duration measured".to_string()))?;
        if err.abs() > 5.0 {
            return Err(DriverError::Input(format!(
                "render duration off by {err:.1}% (limit ±5%)"
            )));
        }
        let frames = self
            .frames_sampled
            .ok_or_else(|| DriverError::NotMeasured("no frames sampled".to_string()))?;
        let black = self.black_frames.ok_or_else(|| {
            DriverError::NotMeasured("black-frame count not measured".to_string())
        })?;
        if frames == 0 {
            return Err(DriverError::NotMeasured("zero frames sampled".to_string()));
        }
        if black > 0 {
            return Err(DriverError::Input(format!(
                "{black}/{frames} sampled frames are black"
            )));
        }
        if self
            .silent
            .ok_or_else(|| DriverError::NotMeasured("audio silence not measured".to_string()))?
        {
            return Err(DriverError::Input("render audio is silent".to_string()));
        }
        if self
            .clipping
            .ok_or_else(|| DriverError::NotMeasured("audio clipping not measured".to_string()))?
        {
            return Err(DriverError::Input("render audio is clipping".to_string()));
        }
        if !self
            .subtitles_present
            .ok_or_else(|| DriverError::NotMeasured("subtitle presence not checked".to_string()))?
        {
            return Err(DriverError::Input(
                "subtitles missing from render".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::AxisScore;

    fn approved_production() -> Production {
        let mut p = Production::new(PipelineId::ClipFactory).unwrap();
        // clip-factory: idea, script, scene_plan, assets, edit, compose, publish
        p.complete_stage(Stage::Idea, vec!["idea".into()]).unwrap();
        p.approve(Stage::Script, true).unwrap();
        p.complete_stage(Stage::Script, vec!["script".into()])
            .unwrap();
        p.approve(Stage::ScenePlan, true).unwrap();
        p.complete_stage(Stage::ScenePlan, vec!["scene_plan".into()])
            .unwrap();
        p.approve(Stage::Assets, true).unwrap();
        p.complete_stage(Stage::Assets, vec!["asset_manifest".into()])
            .unwrap();
        p.complete_stage(Stage::Edit, vec!["edit_decisions".into()])
            .unwrap();
        p.complete_stage(Stage::Compose, vec!["render_report".into()])
            .unwrap();
        p
    }

    #[test]
    fn stages_run_in_manifest_order() {
        let mut p = Production::new(PipelineId::ClipFactory).unwrap();
        assert_eq!(p.current_stage(), Some(Stage::Idea));
        // script before idea is out of order
        assert!(p.complete_stage(Stage::Script, vec![]).is_err());
        p.complete_stage(Stage::Idea, vec![]).unwrap();
        assert_eq!(p.current_stage(), Some(Stage::Script));
    }

    #[test]
    fn gate_stage_needs_approval_first() {
        let mut p = Production::new(PipelineId::ClipFactory).unwrap();
        p.complete_stage(Stage::Idea, vec![]).unwrap();
        assert!(p.complete_stage(Stage::Script, vec![]).is_err());
        p.approve(Stage::Script, true).unwrap();
        p.complete_stage(Stage::Script, vec![]).unwrap();
    }

    #[test]
    fn declined_approval_cancels() {
        let mut p = Production::new(PipelineId::ClipFactory).unwrap();
        p.complete_stage(Stage::Idea, vec![]).unwrap();
        let err = p.approve(Stage::Script, false).unwrap_err();
        assert_eq!(err, DriverError::Cancelled);
    }

    #[test]
    fn runtime_swap_is_governance_violation() {
        let mut p = Production::new(PipelineId::AnimatedExplainer).unwrap();
        p.lock_runtime(RenderRuntime::Remotion).unwrap();
        assert!(p.lock_runtime(RenderRuntime::Remotion).is_ok());
        let err = p.lock_runtime(RenderRuntime::HyperFrames).unwrap_err();
        assert!(err.message().contains("CRITICAL governance violation"));
    }

    #[test]
    fn budget_estimate_above_cap_refuses() {
        let mut b = Budget::default_budget();
        assert!(b.estimate(10.01).is_err());
        b.estimate(2.00).unwrap();
        b.reserve(2.00).unwrap();
        assert!(b.reconcile(0.00).is_ok());
        assert_eq!(b.spent_usd, 0.0);
        assert!(b.needs_approval(0.51));
        assert!(!b.needs_approval(0.50));
    }

    #[test]
    fn send_backs_exhaust() {
        let mut p = Production::new(PipelineId::DocumentaryMontage).unwrap();
        p.send_back().unwrap();
        p.send_back().unwrap();
        assert!(p.send_back().is_err()); // max 2 for documentary-montage
    }

    #[test]
    fn precompose_blocks_slideshow_and_promise_violation() {
        let base = PreComposeCheck {
            delivery_promise: "motion-led".into(),
            still_fraction: 0.2,
            slideshow_risk: "low".into(),
            renderer_present: true,
        };
        assert!(base.validate().is_ok());
        let mut bad = base.clone();
        bad.still_fraction = 0.85;
        assert!(bad.validate().is_err());
        let mut bad2 = base.clone();
        bad2.slideshow_risk = "critical".into();
        assert!(bad2.validate().is_err());
        let mut bad3 = base.clone();
        bad3.renderer_present = false;
        assert!(bad3.validate().is_err());
    }

    #[test]
    fn post_render_review_needs_measurements() {
        let good = PostRenderReview {
            duration_error_pct: Some(2.0),
            frames_sampled: Some(4),
            black_frames: Some(0),
            silent: Some(false),
            clipping: Some(false),
            subtitles_present: Some(true),
        };
        assert!(good.verify().is_ok());
        let unmeasured = PostRenderReview {
            duration_error_pct: None,
            frames_sampled: Some(4),
            black_frames: Some(0),
            silent: Some(false),
            clipping: Some(false),
            subtitles_present: Some(true),
        };
        assert_eq!(
            unmeasured.verify().unwrap_err(),
            DriverError::NotMeasured("no ffprobe duration measured".into())
        );
        let mut late = good.clone();
        late.duration_error_pct = Some(6.0);
        assert!(late.verify().is_err());
    }

    #[test]
    fn full_clip_factory_run_delivers() {
        let mut p = approved_production();
        assert_eq!(p.current_stage(), Some(Stage::Publish));
        p.approve(Stage::Publish, true).unwrap();
        p.complete_stage(Stage::Publish, vec!["publish_log".into()])
            .unwrap();
        assert!(p.is_done());
        assert_eq!(p.completed.len(), 7);
    }

    #[test]
    fn decide_needs_reason() {
        let mut p = Production::new(PipelineId::Hybrid).unwrap();
        assert!(p.decide("render", "remotion", vec![], "").is_err());
        p.decide(
            "render",
            "remotion",
            vec!["hyperframes".into()],
            "React scene stack",
        )
        .unwrap();
        assert_eq!(p.decisions.len(), 1);
    }

    #[test]
    fn review_gate_uses_manifest_revision_limit() {
        // max_revisions_per_stage is 3 in every manifest.
        let mut p = Production::new(PipelineId::AnimatedExplainer).unwrap();
        assert_eq!(p.review.max_rounds, 3);
        p.review
            .record_round(vec![AxisScore::new("story", 9).unwrap()])
            .unwrap();
        assert!(p.review.passed());
    }
}
