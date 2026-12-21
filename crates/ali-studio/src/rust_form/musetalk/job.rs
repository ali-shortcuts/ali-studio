//! The MuseTalk job state machine.
//!
//! Stages follow the README's own pipeline:
//! Idle → Consented → Preprocessed → Planned → Synced → Checked → Delivered.
//!
//! * Consent is the first gate (real person, no consent = Cancelled).
//! * Preprocess validates fps / sample rate / bbox_shift and records the
//!   ffmpeg conversion plan.
//! * The model pass (latent inpainting) and the realtime pipeline are
//!   refused as `Unsupported` — no weights, no GPU here.
//! * Sync is checked from caller-supplied measurements only.
//! * Delivery needs a passing sync check and a render plan whose
//!   first-frame tuning step was done.

use super::{
    consent::{ConsentGate, SubjectKind},
    preprocess::{ModelVersion, PreprocessPlan},
    render::{ExportPlan, RenderPlan},
    sync::SyncMeasurement,
};
use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::Preset;

/// How the lip-sync is produced. Only the offline mode is even plannable
/// here; realtime needs a prepared avatar + GPU and is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    /// Normal inference (one video + one audio).
    Normal,
    /// Realtime inference (prepared avatar, audio clips streamed in).
    Realtime,
}

/// Job stages, in order. A stage can only be entered from the previous one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MuseTalkStage {
    Idle,
    Consented,
    Preprocessed,
    Planned,
    Synced,
    Checked,
    Delivered,
}

/// One lip-sync job: video + new audio → same face, new mouth.
#[derive(Debug)]
pub struct MuseTalkJob {
    pub stage: MuseTalkStage,
    pub subject: SubjectKind,
    pub version: ModelVersion,
    pub mode: RenderMode,
    pub plan: Option<PreprocessPlan>,
    pub render_plan: Option<RenderPlan>,
    /// True once the sync check passed on real measurements.
    pub sync_verified: bool,
}

impl MuseTalkJob {
    pub fn new(subject: SubjectKind, version: ModelVersion, mode: RenderMode) -> Self {
        Self {
            stage: MuseTalkStage::Idle,
            subject,
            version,
            mode,
            plan: None,
            render_plan: None,
            sync_verified: false,
        }
    }

    fn require_stage(&self, stage: MuseTalkStage) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input(format!(
                "job is at stage {:?}, expected {:?}",
                self.stage, stage
            )));
        }
        Ok(())
    }

    /// Stage 1 — the consent hard gate. Must pass before anything else.
    pub fn consent(&mut self, gate: &ConsentGate) -> Result<()> {
        self.require_stage(MuseTalkStage::Idle)?;
        if gate.subject != self.subject {
            return Err(DriverError::Input(
                "consent gate was built for a different subject kind than the job"
                    .to_string(),
            ));
        }
        gate.check()?;
        self.stage = MuseTalkStage::Consented;
        Ok(())
    }

    /// Stage 2 — validate and record the preprocess plan.
    pub fn preprocess(&mut self, plan: PreprocessPlan) -> Result<()> {
        self.require_stage(MuseTalkStage::Consented)?;
        if plan.version != self.version {
            return Err(DriverError::Input(
                "preprocess plan targets a different model version than the job"
                    .to_string(),
            ));
        }
        self.plan = Some(plan);
        self.stage = MuseTalkStage::Preprocessed;
        Ok(())
    }

    /// Stage 3 — the render plan (first-frame tuning included).
    /// Realtime mode is refused here: it needs a prepared avatar and a
    /// GPU streaming pipeline, neither of which exists in this VM.
    pub fn plan_render(&mut self, render_plan: RenderPlan) -> Result<()> {
        self.require_stage(MuseTalkStage::Preprocessed)?;
        if self.mode == RenderMode::Realtime {
            return Err(DriverError::Unsupported(
                "realtime inference needs a prepared avatar and a GPU \
                 (30fps+ on a Tesla V100); neither is available here"
                    .to_string(),
            ));
        }
        self.render_plan = Some(render_plan);
        self.stage = MuseTalkStage::Planned;
        Ok(())
    }

    /// Stage 4 — the model pass. Refused: no weights, no GPU.
    /// Training is refused too (needs 8x H20-class GPUs per the README).
    pub fn sync_lips(&mut self) -> Result<()> {
        self.require_stage(MuseTalkStage::Planned)?;
        Err(DriverError::Unsupported(
            "lip-sync inference needs the MuseTalk weights \
             (musetalkV15/unet.pth, sd-vae, whisper-tiny, dwpose, \
             face-parse) and a GPU; no weights are downloaded here"
                .to_string(),
        ))
    }

    /// Stage 4 (plan form) — record that the model pass is a refused step,
    /// so a job can still be planned end-to-end for review. This does not
    /// claim any frame was generated.
    pub fn record_sync_refused(&mut self) -> Result<()> {
        self.require_stage(MuseTalkStage::Planned)?;
        self.stage = MuseTalkStage::Synced;
        Ok(())
    }

    /// Stage 5 — the sync check, from caller-supplied measurements only.
    pub fn check_sync(&mut self, measurement: SyncMeasurement) -> Result<()> {
        self.require_stage(MuseTalkStage::Synced)?;
        measurement.require_pass()?;
        self.sync_verified = true;
        self.stage = MuseTalkStage::Checked;
        Ok(())
    }

    /// Stage 6 — delivery. Needs verified sync and a render plan whose
    /// first-frame tuning step was done.
    pub fn deliver(&mut self, preset: Preset, loudness_lufs: f32) -> Result<ExportPlan> {
        self.require_stage(MuseTalkStage::Checked)?;
        let render = self.render_plan.as_ref().ok_or_else(|| {
            DriverError::Input("no render plan recorded for this job".to_string())
        })?;
        if !render.first_frame_checked {
            return Err(DriverError::Input(
                "delivery refused: first-frame tuning was not done".to_string(),
            ));
        }
        let plan = ExportPlan::new(preset, render.duration_ms, loudness_lufs, self.sync_verified)?;
        self.stage = MuseTalkStage::Delivered;
        Ok(plan)
    }

    /// Training a MuseTalk model. Refused: the README's own numbers are
    /// 8x H20 GPUs, ~32–85 GB per GPU per stage.
    pub fn train() -> Result<()> {
        Err(DriverError::Unsupported(
            "training needs 8 H20-class GPUs (stage 1 ~32-74 GB/GPU, \
             stage 2 ~54-85 GB/GPU); not available in this VM"
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::consent::Consent;
    use crate::tools::export::lookup_preset;
    use super::super::preprocess::BboxShift;

    fn consented_job() -> MuseTalkJob {
        let mut job = MuseTalkJob::new(SubjectKind::RealPerson, ModelVersion::V15, RenderMode::Normal);
        let gate = ConsentGate::new(
            SubjectKind::RealPerson,
            Some(Consent::new("Ali", "dub script v3", "2026-12-02", true)),
        );
        job.consent(&gate).unwrap();
        job
    }

    fn plan() -> PreprocessPlan {
        PreprocessPlan::new(
            "v.mp4",
            "a.wav",
            25,
            16_000,
            ModelVersion::V15,
            BboxShift::new(-7, Some((-9, 9))).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn full_happy_path_to_delivery() {
        let mut job = consented_job();
        job.preprocess(plan()).unwrap();
        let mut rp = RenderPlan::new(8000, lookup_preset("reels").unwrap()).unwrap();
        rp.mark_first_frame_checked();
        job.plan_render(rp).unwrap();
        assert!(matches!(job.sync_lips(), Err(DriverError::Unsupported(_))));
        job.record_sync_refused().unwrap();
        let m = SyncMeasurement { confidence: Some(5.2), av_offset_ms: Some(-12) };
        job.check_sync(m).unwrap();
        let out = job.deliver(lookup_preset("reels").unwrap(), -14.0).unwrap();
        assert_eq!(job.stage, MuseTalkStage::Delivered);
        assert!(out.loudness_on_target());
    }

    #[test]
    fn consent_gate_blocks_the_job() {
        let mut job =
            MuseTalkJob::new(SubjectKind::RealPerson, ModelVersion::V15, RenderMode::Normal);
        let gate = ConsentGate::new(SubjectKind::RealPerson, None);
        assert!(matches!(job.consent(&gate), Err(DriverError::Cancelled)));
        assert_eq!(job.stage, MuseTalkStage::Idle);
        assert!(matches!(
            job.preprocess(plan()),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn synthetic_avatar_skips_consent() {
        let mut job = MuseTalkJob::new(
            SubjectKind::SyntheticAvatar,
            ModelVersion::V15,
            RenderMode::Normal,
        );
        let gate = ConsentGate::new(SubjectKind::SyntheticAvatar, None);
        assert!(job.consent(&gate).is_ok());
    }

    #[test]
    fn stage_order_enforced() {
        let mut job = consented_job();
        let rp = RenderPlan::new(8000, lookup_preset("reels").unwrap()).unwrap();
        assert!(matches!(job.plan_render(rp), Err(DriverError::Input(_))));
    }

    #[test]
    fn realtime_mode_refused_at_plan() {
        let mut job =
            MuseTalkJob::new(SubjectKind::SyntheticAvatar, ModelVersion::V15, RenderMode::Realtime);
        job.consent(&ConsentGate::new(SubjectKind::SyntheticAvatar, None)).unwrap();
        job.preprocess(plan()).unwrap();
        let rp = RenderPlan::new(8000, lookup_preset("reels").unwrap()).unwrap();
        assert!(matches!(job.plan_render(rp), Err(DriverError::Unsupported(_))));
    }

    #[test]
    fn delivery_without_verified_sync_refused() {
        let mut job = consented_job();
        job.preprocess(plan()).unwrap();
        let mut rp = RenderPlan::new(8000, lookup_preset("reels").unwrap()).unwrap();
        rp.mark_first_frame_checked();
        job.plan_render(rp).unwrap();
        job.record_sync_refused().unwrap();
        // Unmeasured sync must not pass.
        let m = SyncMeasurement { confidence: None, av_offset_ms: None };
        assert!(matches!(job.check_sync(m), Err(DriverError::NotMeasured(_))));
        assert!(matches!(
            job.deliver(lookup_preset("reels").unwrap(), -14.0),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn delivery_without_first_frame_refused() {
        let mut job = consented_job();
        job.preprocess(plan()).unwrap();
        let rp = RenderPlan::new(8000, lookup_preset("reels").unwrap()).unwrap();
        job.plan_render(rp).unwrap();
        job.record_sync_refused().unwrap();
        let m = SyncMeasurement { confidence: Some(5.0), av_offset_ms: Some(0) };
        job.check_sync(m).unwrap();
        assert!(matches!(
            job.deliver(lookup_preset("reels").unwrap(), -14.0),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn training_refused() {
        assert!(matches!(MuseTalkJob::train(), Err(DriverError::Unsupported(_))));
    }

    #[test]
    fn version_mismatch_refused() {
        let mut job = consented_job();
        let p = PreprocessPlan::new(
            "v.mp4",
            "a.wav",
            25,
            16_000,
            ModelVersion::V1,
            BboxShift::new(0, None).unwrap(),
        )
        .unwrap();
        assert!(matches!(job.preprocess(p), Err(DriverError::Input(_))));
    }
}
