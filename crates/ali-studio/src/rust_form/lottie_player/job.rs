//! Job state machine: brief -> load -> frame-check -> render -> deliver.
//!
//! Mirrors the review-gate shape used by the other Ali Studio Rust-form
//! modules: a render is delivered only after a frame check passes on
//! measured values, and a review below 8/10 blocks delivery (max 3 rounds).

use super::doc::LottieDoc;
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use super::player::{Build, Player, Renderer};
use super::render::{FrameCheck, RenderPlan};

/// Job stages, in order. Skipping a stage is an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LottieJobStage {
    Briefed,
    Loaded,
    FrameChecked,
    Rendered,
    Delivered,
}

/// One Lottie render job.
#[derive(Debug)]
pub struct LottieJob {
    pub doc: Option<LottieDoc>,
    pub player: Option<Player>,
    pub plan: Option<RenderPlan>,
    pub stage: LottieJobStage,
    pub review: ReviewGate,
    pub renderer: Renderer,
}

impl LottieJob {
    pub fn new(renderer: Renderer) -> LottieJob {
        LottieJob {
            doc: None,
            player: None,
            plan: None,
            stage: LottieJobStage::Briefed,
            review: ReviewGate::new(8, 3).unwrap(),
            renderer,
        }
    }

    fn require_stage(&self, stage: LottieJobStage, what: &str) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input(format!(
                "cannot {what} from stage {:?}; expected {:?}",
                self.stage, stage
            )));
        }
        Ok(())
    }

    /// Load the document (light build only; see `Player::load`).
    pub fn load(&mut self, json_text: &str) -> Result<()> {
        self.require_stage(LottieJobStage::Briefed, "load a document")?;
        let doc = LottieDoc::parse(json_text)?;
        let player = Player::load(doc.clone(), Build::Light, self.renderer)?;
        self.doc = Some(doc);
        self.player = Some(player);
        self.stage = LottieJobStage::Loaded;
        Ok(())
    }

    /// Build the render plan and check the first/last frames are seekable.
    pub fn frame_check(&mut self, output_path: &str, frame_pattern: &str) -> Result<()> {
        self.require_stage(LottieJobStage::Loaded, "run the frame check")?;
        let doc = self.doc.as_ref().unwrap();
        let plan = RenderPlan::for_document(doc, self.renderer, output_path, frame_pattern)?;
        // Prove the seek contract at both ends of the range.
        let player = self.player.as_mut().unwrap();
        player.go_to_and_stop(doc.in_point, true)?;
        player.go_to_and_stop(doc.out_point - 1.0, true)?;
        self.plan = Some(plan);
        self.stage = LottieJobStage::FrameChecked;
        Ok(())
    }

    /// Mark the render done (the real Chrome + ffmpeg render happens
    /// outside this module; this records the plan as executed).
    pub fn rendered(&mut self) -> Result<()> {
        self.require_stage(LottieJobStage::FrameChecked, "mark the render done")?;
        if let Some(player) = self.player.as_mut() {
            player.mark_rendered();
        }
        self.stage = LottieJobStage::Rendered;
        Ok(())
    }

    /// Record one review round on the shared gate, preserving the work
    /// dir's lottie gate rule: a pass consumes no round; the third failed
    /// round cancels the job (`Unsupported`). A score of 0 is recorded as
    /// axis 1 (still below the bar of 8, so pass/fail is unchanged — the
    /// shared gate scores axes 1..=10).
    fn review_round(&mut self, score: u8) -> Result<bool> {
        if score > 10 {
            return Err(DriverError::Input(format!(
                "review score {score} is out of range 0..=10"
            )));
        }
        if score >= self.review.bar {
            return Ok(true);
        }
        if self.review.rounds_used >= self.review.max_rounds {
            return Err(DriverError::Unsupported(format!(
                "review failed {}/{} rounds (bar {}/10); job cancelled",
                self.review.rounds_used, self.review.max_rounds, self.review.bar
            )));
        }
        let axis = AxisScore::new("review", score.max(1))?;
        let passed = self.review.record_round(vec![axis])?;
        debug_assert!(!passed);
        if self.review.rounds_used >= self.review.max_rounds {
            return Err(DriverError::Unsupported(format!(
                "review failed {}/{} rounds (bar {}/10); job cancelled",
                self.review.rounds_used, self.review.max_rounds, self.review.bar
            )));
        }
        Ok(false)
    }

    /// Deliver: review gate first, then verify from measurements only.
    pub fn deliver(&mut self, review_score: u8, check: &FrameCheck) -> Result<bool> {
        self.require_stage(LottieJobStage::Rendered, "deliver")?;
        if !self.review_round(review_score)? {
            return Ok(false);
        }
        if !check.verified()? {
            return Ok(false);
        }
        self.stage = LottieJobStage::Delivered;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::render::FrameCheck;

    const JSON: &str = super::super::doc::MINIMAL_JSON;

    #[test]
    fn full_job_delivers() {
        let mut job = LottieJob::new(Renderer::Svg);
        job.load(JSON).unwrap();
        job.frame_check("out.mp4", "frame_%04d.png").unwrap();
        job.rendered().unwrap();
        let check = FrameCheck::new(60, 2000.0).with_measurements(60, 2000.0);
        assert_eq!(job.deliver(9, &check).unwrap(), true);
        assert_eq!(job.stage, LottieJobStage::Delivered);
    }

    #[test]
    fn stages_cannot_be_skipped() {
        let mut job = LottieJob::new(Renderer::Svg);
        assert!(job.frame_check("o.mp4", "f.png").is_err());
        assert!(job.rendered().is_err());
        assert!(job.deliver(9, &FrameCheck::new(60, 2000.0)).is_err());
    }

    #[test]
    fn low_review_blocks_delivery_but_keeps_job() {
        let mut job = LottieJob::new(Renderer::Canvas);
        job.load(JSON).unwrap();
        job.frame_check("out.mp4", "frame_%04d.png").unwrap();
        job.rendered().unwrap();
        let check = FrameCheck::new(60, 2000.0).with_measurements(60, 2000.0);
        assert_eq!(job.deliver(5, &check).unwrap(), false);
        assert_eq!(job.stage, LottieJobStage::Rendered);
        assert_eq!(job.review.rounds_used, 1);
    }

    #[test]
    fn third_failed_review_cancels() {
        // The local gate is gone (shared rust_form::ReviewGate stores the
        // rounds); the job-level rule is tested instead: the third failed
        // deliver is the cancelling error, and earlier failures keep the job.
        let mut job = LottieJob::new(Renderer::Svg);
        job.load(JSON).unwrap();
        job.frame_check("out.mp4", "frame_%04d.png").unwrap();
        job.rendered().unwrap();
        let check = FrameCheck::new(60, 2000.0).with_measurements(60, 2000.0);
        assert_eq!(job.deliver(5, &check).unwrap(), false);
        assert_eq!(job.deliver(6, &check).unwrap(), false);
        assert_eq!(job.deliver(4, &check).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn failed_frame_check_blocks_delivery() {
        let mut job = LottieJob::new(Renderer::Html);
        job.load(JSON).unwrap();
        job.frame_check("out.mp4", "frame_%04d.png").unwrap();
        job.rendered().unwrap();
        let check = FrameCheck::new(60, 2000.0).with_measurements(59, 2000.0);
        assert_eq!(job.deliver(9, &check).unwrap(), false);
        assert_eq!(job.stage, LottieJobStage::Rendered);
    }

    #[test]
    fn expression_document_fails_at_load() {
        let json = r#"{"v": "5.7.4", "fr": 30, "ip": 0, "op": 60, "w": 640, "h": 360,
            "layers": [{"ks": {"o": {"a": 1, "k": [{"t": 0, "s": [100], "x": "effect('Slider')"}]}}}]}"#;
        let mut job = LottieJob::new(Renderer::Svg);
        assert_eq!(job.load(json).unwrap_err().mcp_kind(), "unsupported");
    }
}
