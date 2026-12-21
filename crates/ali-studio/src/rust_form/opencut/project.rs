//! Project state machine: import -> edit -> review -> export -> deliver
//! (Agent AE, round 12).
//!
//! Mirrors OpenCut's editor flow (media pool -> timeline -> review ->
//! deliver) and its planned headless mode: a batch of projects can be
//! planned and exported without opening the editor UI.
//!
//! Rust-form workflow shape only — NOT a port of OpenCut's code (MIT).
//!
//! DEDUP at merge: the work dir's `OcError` / `OcErrorKind` and its
//! local review constants are dropped; the crate's single
//! `driver_common::DriverError` is used, and the review gate is the
//! crate's shared `rust_form::ReviewGate` (bar 8, max 3 rounds).
//! The work dir's observable semantics are preserved on top of the
//! shared gate and are documented here:
//! - a score of 0 is recorded as axis 1 (round-9 precedent — the
//!   shared gate scores axes 1..=10; 0 is still below bar 8, so
//!   pass/fail is unchanged);
//! - the 3rd failed round is `Cancelled` (the shared gate refuses a
//!   4th round as `Unsupported`, mapped back to `Cancelled`);
//! - a 4th review call after 3 failed rounds is `Cancelled` (the
//!   work dir checked the round cap before validating the score, and
//!   so does this code).
//! `review_rounds` / `review_score` stay public fields, synced to the
//! gate (shotcut precedent, round 9). `DriverError::Cancelled` is a
//! unit variant, so the cancelled message is not preserved
//! (motion-design precedent).

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use super::export::ExportPlan;
use super::timeline::Timeline;
use crate::tools::export::Preset;
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStage {
    Empty,
    MediaImported,
    Edited,
    Reviewed,
    Exported,
    Delivered,
}

/// One OpenCut project in Rust form.
#[derive(Debug)]
pub struct OpenCutProject {
    pub name: String,
    pub stage: ProjectStage,
    pub timeline: Timeline,
    pub review_rounds: u8,
    pub review_score: Option<u8>,
    pub export_plan: Option<ExportPlan>,
    /// Shared review gate (bar 8, max 3 rounds); `review_rounds`
    /// above is kept in sync with `gate.rounds_used`.
    pub gate: ReviewGate,
}

impl OpenCutProject {
    pub fn new(name: impl Into<String>) -> Result<Self> {
        let name = name.into();
        if name.is_empty() {
            return Err(DriverError::Input(
                "project name must not be empty".to_string(),
            ));
        }
        Ok(Self {
            name,
            stage: ProjectStage::Empty,
            timeline: Timeline::new(),
            review_rounds: 0,
            review_score: None,
            export_plan: None,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS)?,
        })
    }

    fn require(&self, stage: ProjectStage, action: &str) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input(format!(
                "cannot {action} in stage {:?} (needs {:?})",
                self.stage, stage
            )));
        }
        Ok(())
    }

    /// Import media: at least one video clip on the timeline.
    pub fn import_media(&mut self) -> Result<()> {
        self.require(ProjectStage::Empty, "import media")?;
        if self.timeline.video.clips.is_empty() {
            return Err(DriverError::Input(
                "import needs at least one video clip on the timeline first".to_string(),
            ));
        }
        self.stage = ProjectStage::MediaImported;
        Ok(())
    }

    /// Finish editing (clips/text/transitions already placed on the timeline).
    pub fn finish_edit(&mut self) -> Result<()> {
        self.require(ProjectStage::MediaImported, "finish edit")?;
        if self.timeline.duration_ms() == 0 {
            return Err(DriverError::Input(
                "timeline is empty; nothing to edit".to_string(),
            ));
        }
        self.stage = ProjectStage::Edited;
        Ok(())
    }

    /// Review gate: score >= 8/10, at most 3 rounds; a third failure cancels.
    pub fn review(&mut self, score: u8) -> Result<()> {
        self.require(ProjectStage::Edited, "review")?;
        // Round cap first, as the work dir did: a 4th call is
        // Cancelled even if the score would also be invalid.
        if self.gate.rounds_used >= MAX_REVIEW_ROUNDS {
            return Err(DriverError::Cancelled);
        }
        if score > 10 {
            return Err(DriverError::Input(
                "review score must be 0-10".to_string(),
            ));
        }
        let passed = match self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])
        {
            Ok(p) => p,
            // The shared gate refuses a round past the cap as
            // Unsupported; here that is a cancellation (see module doc).
            Err(_) => return Err(DriverError::Cancelled),
        };
        self.review_rounds = self.gate.rounds_used;
        self.review_score = Some(score);
        if passed {
            self.stage = ProjectStage::Reviewed;
            Ok(())
        } else if self.review_rounds >= MAX_REVIEW_ROUNDS {
            Err(DriverError::Cancelled)
        } else {
            Err(DriverError::Input(format!(
                "review score {score}/10 below bar {REVIEW_BAR}/10; revise and review again (round {})",
                self.review_rounds
            )))
        }
    }

    /// Build the export plan (headless-mode shape: plan now, render later).
    pub fn export(&mut self, preset: Preset) -> Result<ExportPlan> {
        self.require(ProjectStage::Reviewed, "export")?;
        let sources: Vec<String> = self.timeline.video.clips.iter().map(|c| c.source.clone()).collect();
        let plan = ExportPlan::new(preset, &sources, self.timeline.rendered_duration_ms())?;
        self.export_plan = Some(plan.clone());
        self.stage = ProjectStage::Exported;
        Ok(plan)
    }

    /// Deliver: verify from a caller-supplied measured duration only.
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<bool> {
        self.require(ProjectStage::Exported, "deliver")?;
        let plan = self.export_plan.as_ref().ok_or_else(|| DriverError::Input(
            "no export plan".to_string(),
        ))?;
        let ok = plan.verify(measured_ms)?;
        if ok {
            self.stage = ProjectStage::Delivered;
        }
        Ok(ok)
    }

    /// Transcribe: refused — no speech model/weights in this VM.
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe needs Whisper/WhisperX weights; none downloaded here".to_string(),
        ))
    }

    /// AI generation: refused — OpenCut's sponsor fal.ai is a paid service.
    pub fn generate(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "AI generation needs a paid fal.ai account; not available here".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::opencut::timeline::Clip;
    use crate::tools::export::lookup_preset;

    fn edited_project() -> OpenCutProject {
        let mut p = OpenCutProject::new("demo").unwrap();
        p.timeline.video.add_clip(Clip::new("c1", "a.mp4", 0, 2000).unwrap()).unwrap();
        p.timeline.video.add_clip(Clip::new("c2", "b.mp4", 2000, 4000).unwrap()).unwrap();
        p.import_media().unwrap();
        p.finish_edit().unwrap();
        p
    }

    #[test]
    fn full_flow_delivers() {
        let mut p = edited_project();
        p.review(9).unwrap();
        let plan = p.export(lookup_preset("reels").unwrap()).unwrap();
        assert_eq!(plan.duration_ms, 4000);
        assert!(p.deliver(Some(4050)).unwrap());
        assert_eq!(p.stage, ProjectStage::Delivered);
    }

    #[test]
    fn review_bar_and_cancel() {
        let mut p = edited_project();
        assert!(p.review(5).is_err());
        assert!(p.review(6).is_err());
        assert!(p.review(7).is_err()); // third failure cancels
        assert_eq!(p.review_rounds, 3);
        // After cancellation the stage is still Edited, but a 4th review is
        // blocked by the round cap via the cancelled error path.
        assert!(p.review(9).is_err());
    }

    #[test]
    fn stage_order_enforced() {
        let mut p = OpenCutProject::new("x").unwrap();
        assert!(p.finish_edit().is_err());
        assert!(p.export(lookup_preset("reels").unwrap()).is_err());
        assert!(p.deliver(Some(1000)).is_err());
    }

    #[test]
    fn import_without_clips_refused() {
        let mut p = OpenCutProject::new("x").unwrap();
        assert!(p.import_media().is_err());
    }

    #[test]
    fn transcribe_and_generate_refused() {
        let p = edited_project();
        assert!(p.transcribe().is_err());
        assert!(p.generate().is_err());
    }

    #[test]
    fn deliver_without_measurement_refused() {
        let mut p = edited_project();
        p.review(9).unwrap();
        p.export(lookup_preset("shorts").unwrap()).unwrap();
        assert!(p.deliver(None).is_err());
        assert_eq!(p.stage, ProjectStage::Exported);
    }
}
