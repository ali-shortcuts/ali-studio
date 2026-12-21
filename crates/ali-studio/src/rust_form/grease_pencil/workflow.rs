//! Grease Pencil workflow state machine:
//! Empty -> MediaImported (reference guide only) -> Drawn ->
//! Keyframed -> Reviewed -> ExportPlanned -> Delivered.
//!
//! The export plan is data (an ffmpeg command, never executed);
//! delivery is verified only from a caller-supplied measured
//! duration (±150 ms; unmeasured -> `NotMeasured`).

use super::project::{validate, GpProject};
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use crate::tools::export::Preset;

/// Review bar: a delivery needs a review score of at least 8/10,
/// with at most 3 review rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: Preset,
    pub width: u32,
    pub height: u32,
    pub loudness_lufs: f32,
    pub duration_ms: u64,
    /// ffmpeg command as data; never executed by this module.
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Empty,
    MediaImported,
    Drawn,
    Keyframed,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryReceipt {
    pub preset: Preset,
    pub planned_ms: u64,
    pub measured_ms: u64,
}

pub struct GpWorkflow {
    pub project: GpProject,
    pub stage: Stage,
    pub reference: Option<String>,
    pub gate: ReviewGate,
    plan: Option<ExportPlan>,
}
impl GpWorkflow {
    pub fn new(project: GpProject) -> Result<Self> {
        validate(&project, false)?;
        Ok(Self {
            project,
            stage: Stage::Empty,
            reference: None,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS)?,
            plan: None,
        })
    }
    fn require(&self, allowed: &[Stage], what: &str) -> Result<()> {
        if self.stage == Stage::Cancelled {
            return Err(DriverError::Cancelled);
        }
        if allowed.contains(&self.stage) {
            Ok(())
        } else {
            Err(DriverError::Input(format!(
                "cannot {what} from stage {:?}",
                self.stage
            )))
        }
    }
    /// Reference image/video as a drawing guide only; caller-supplied
    /// path, never fetched or rendered.
    pub fn import_reference(&mut self, path: impl Into<String>) -> Result<()> {
        self.require(&[Stage::Empty], "import reference")?;
        self.reference = Some(path.into());
        self.stage = Stage::MediaImported;
        Ok(())
    }
    pub fn mark_drawn(&mut self) -> Result<()> {
        self.require(&[Stage::Empty, Stage::MediaImported], "mark drawn")?;
        validate(&self.project, false)?;
        if self.project.total_strokes() == 0 {
            return Err(DriverError::Input("no strokes drawn yet".into()));
        }
        self.stage = Stage::Drawn;
        Ok(())
    }
    pub fn mark_keyframed(&mut self) -> Result<()> {
        self.require(&[Stage::Drawn], "mark keyframed")?;
        validate(&self.project, true)?;
        self.stage = Stage::Keyframed;
        Ok(())
    }
    /// One review round against the shared gate. A score of 0 maps
    /// to axis 1 (the shared `AxisScore` range is 1..=10); the 3rd
    /// failed round cancels the workflow (`Cancelled`, unit variant).
    pub fn review(&mut self, score: u8) -> Result<bool> {
        self.require(&[Stage::Keyframed], "review")?;
        if score > 10 {
            return Err(DriverError::Input("review score must be 0..=10".into()));
        }
        let passed = self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])?;
        if passed {
            self.stage = Stage::Reviewed;
            return Ok(true);
        }
        if self.gate.rounds_used >= self.gate.max_rounds {
            self.stage = Stage::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Ok(false)
    }
    pub fn export_plan(&mut self, preset: Preset) -> Result<ExportPlan> {
        self.require(&[Stage::Reviewed], "plan export")?;
        validate(&self.project, true)?;
        let duration_ms = self.project.duration_ms();
        let cap_ms = (preset.duration_cap_s * 1000.0) as u64;
        if duration_ms > cap_ms {
            return Err(DriverError::Input(format!(
                "duration {duration_ms}ms exceeds {} cap {}s",
                preset.name, preset.duration_cap_s
            )));
        }
        let plan = ExportPlan {
            preset,
            width: preset.width,
            height: preset.height,
            loudness_lufs: -14.0,
            duration_ms,
            ffmpeg_command: format!(
                "ffmpeg -framerate {} -i frame_%04d.png -vf scale={}:{} -c:v libx264 -pix_fmt yuv420p {}.mp4",
                self.project.fps, preset.width, preset.height, preset.name
            ),
        };
        self.plan = Some(plan.clone());
        self.stage = Stage::ExportPlanned;
        Ok(plan)
    }
    /// Verified only from a caller-supplied measured duration (±150 ms).
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<DeliveryReceipt> {
        self.require(&[Stage::ExportPlanned], "deliver")?;
        let plan = self.plan.clone().expect("plan set in ExportPlanned");
        let measured = measured_ms
            .ok_or_else(|| DriverError::NotMeasured("delivery needs a measured duration".into()))?;
        if measured.abs_diff(plan.duration_ms) > 150 {
            return Err(DriverError::Input(format!(
                "measured {measured}ms differs from planned {}ms by >150ms",
                plan.duration_ms
            )));
        }
        self.stage = Stage::Delivered;
        Ok(DeliveryReceipt {
            preset: plan.preset,
            planned_ms: plan.duration_ms,
            measured_ms: measured,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::project::test_support::project;
    use super::*;
    use crate::tools::export::lookup_preset;

    #[test]
    fn workflow_review_export_deliver() {
        let mut w = GpWorkflow::new(project()).unwrap();
        w.import_reference("ref.png").unwrap();
        w.mark_drawn().unwrap();
        w.mark_keyframed().unwrap();
        assert!(!w.review(6).unwrap());
        assert!(w.review(9).unwrap());
        let plan = w.export_plan(lookup_preset("reels").unwrap()).unwrap();
        assert_eq!(plan.duration_ms, 1000); // 24 frames @ 24 fps
        assert_eq!((plan.width, plan.height), (1080, 1920));
        assert_eq!(w.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(w.deliver(Some(1000)).unwrap().measured_ms, 1000);
        assert_eq!(w.stage, Stage::Delivered);
    }
    #[test]
    fn review_three_failures_cancels() {
        let mut w = GpWorkflow::new(project()).unwrap();
        w.mark_drawn().unwrap();
        w.mark_keyframed().unwrap();
        assert!(!w.review(5).unwrap());
        assert!(!w.review(0).unwrap()); // score 0 -> axis 1, still a failed round
        assert_eq!(w.review(5).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(w.stage, Stage::Cancelled);
    }
    #[test]
    fn export_over_preset_cap_is_input() {
        let mut p = project();
        p.end_frame = 24 * 91; // 91 s at 24 fps, over the 90 s reels cap
        p.layers[0].keyframes.insert(
            24 * 91,
            super::super::project::GpDrawing {
                strokes: vec![super::super::project::test_support::stroke(None, false)],
            },
        );
        let mut w = GpWorkflow::new(p).unwrap();
        w.mark_drawn().unwrap();
        w.mark_keyframed().unwrap();
        assert!(w.review(9).unwrap());
        assert_eq!(
            w.export_plan(lookup_preset("reels").unwrap())
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }
}
