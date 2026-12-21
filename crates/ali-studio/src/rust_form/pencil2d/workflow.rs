//! Workflow state machine: Empty -> DrawingsAdded -> Timed ->
//! CameraSet -> Reviewed -> ExportPlanned -> Delivered, plus the
//! honest refusals. Delivery verifies only from a caller-supplied
//! measured duration (+-150 ms); unmeasured is `NotMeasured`,
//! never faked.
//!
//! Rust-form workflow shape only — NOT a port of Pencil2D's code
//! (GPL-2.0-only, reference only).
//!
//! DEDUP at merge: the work dir's local review counter is dropped
//! for the crate's shared `rust_form::ReviewGate` / `AxisScore`
//! (bar 8/10, max 3 rounds). The work dir's observable semantics
//! are preserved on top of the shared gate:
//! - a score of 0 is recorded as axis 1 (round-9/opencut
//!   precedent — the shared gate scores axes 1..=10; 0 is still
//!   below bar 8, so pass/fail is unchanged);
//! - the 3rd failed round moves the workflow to `Cancelled` and
//!   is `DriverError::Cancelled` (a unit variant, so the work
//!   dir's cancelled message is not preserved);
//! - any further transition from `Cancelled` is `Cancelled`.
//! `review_rounds` stays a public field, synced to
//! `gate.rounds_used` (shotcut/opencut precedent).

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

use super::export::{export_plan, ExportFormat, ExportPlan};
use super::project::{Layer, PencilProject};
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Empty,
    DrawingsAdded,
    Timed,
    CameraSet,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

/// Empty -> DrawingsAdded -> Timed -> CameraSet -> Reviewed ->
/// ExportPlanned -> Delivered (review bar 8/10, max 3 rounds).
#[derive(Debug, Clone)]
pub struct Workflow {
    pub project: PencilProject,
    pub state: State,
    /// Shared review gate (bar 8, max 3 rounds); `review_rounds`
    /// below is kept in sync with `gate.rounds_used`.
    pub gate: ReviewGate,
    pub review_rounds: u8,
    pub plan: Option<ExportPlan>,
}

impl Workflow {
    pub fn new(project: PencilProject) -> Self {
        Self {
            project,
            state: State::Empty,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS)
                .expect("bar 8, max 3 rounds are valid"),
            review_rounds: 0,
            plan: None,
        }
    }

    fn require(&self, allowed: &[State], action: &str) -> Result<()> {
        if self.state == State::Cancelled {
            return Err(DriverError::Cancelled);
        }
        if !allowed.contains(&self.state) {
            return Err(DriverError::Input(format!(
                "cannot {action} from state {:?}",
                self.state
            )));
        }
        Ok(())
    }

    pub fn add_drawings(&mut self) -> Result<()> {
        self.require(&[State::Empty], "add drawings")?;
        self.project.validate()?;
        let has_drawing = self.project.layers.iter().any(|l| match l {
            Layer::Drawing(d) => !d.keyframes.is_empty(),
            _ => false,
        });
        if !has_drawing {
            return Err(DriverError::Input("no drawing keyframes in the project".into()));
        }
        self.state = State::DrawingsAdded;
        Ok(())
    }

    pub fn mark_timed(&mut self) -> Result<()> {
        self.require(&[State::DrawingsAdded], "mark timed")?;
        self.project.validate()?;
        if self.project.duration_frames() == 0 {
            return Err(DriverError::Input("project has zero duration".into()));
        }
        self.state = State::Timed;
        Ok(())
    }

    pub fn set_camera(&mut self) -> Result<()> {
        self.require(&[State::Timed], "set camera")?;
        self.project.validate()?;
        self.state = State::CameraSet;
        Ok(())
    }

    /// Review gate: score >= 8/10 passes; 3rd failed round cancels.
    pub fn review(&mut self, score: u32) -> Result<()> {
        self.require(&[State::CameraSet], "review")?;
        if score > 10 {
            return Err(DriverError::Input("review score must be within 0..=10".into()));
        }
        // Score 0 records as axis 1 (see module doc); the shared
        // gate refuses a round past the cap as Unsupported, which
        // here is a cancellation.
        let passed = match self
            .gate
            .record_round(vec![AxisScore::new("overall", (score.max(1)) as u8)?])
        {
            Ok(p) => p,
            Err(_) => {
                self.state = State::Cancelled;
                return Err(DriverError::Cancelled);
            }
        };
        self.review_rounds = self.gate.rounds_used;
        if passed {
            self.state = State::Reviewed;
            return Ok(());
        }
        if self.review_rounds >= MAX_REVIEW_ROUNDS {
            self.state = State::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Err(DriverError::Input(format!(
            "review round {} scored {score}/10, below the {REVIEW_BAR}/10 bar",
            self.review_rounds
        )))
    }

    pub fn plan_export(&mut self, preset_name: &str, format: ExportFormat) -> Result<&ExportPlan> {
        self.require(&[State::Reviewed], "plan export")?;
        self.plan = Some(export_plan(&self.project, preset_name, format)?);
        self.state = State::ExportPlanned;
        Ok(self.plan.as_ref().expect("just set"))
    }

    /// Delivery verifies only from a caller-supplied measured
    /// duration (+-150 ms); unmeasured is `NotMeasured`, never faked.
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<()> {
        self.require(&[State::ExportPlanned], "deliver")?;
        let plan = self.plan.as_ref().expect("planned");
        let measured = measured_ms.ok_or_else(|| {
            DriverError::NotMeasured(
                "delivery needs a measured output duration (ffprobe); none supplied".into(),
            )
        })?;
        if measured.abs_diff(plan.duration_ms) > 150 {
            return Err(DriverError::Input(format!(
                "measured duration {measured} ms differs from planned {} ms by more than 150 ms",
                plan.duration_ms
            )));
        }
        self.state = State::Delivered;
        Ok(())
    }
}

// ---------------------------------------------------------------- refusals

/// Hand-drawn rendering/rasterisation: no drawing engine exists here.
pub fn render() -> Result<()> {
    Err(DriverError::Unsupported(
        "rendering/rasterising hand-drawn frames is unsupported; frames are caller-supplied assets and export is a Lane A plan".into(),
    ))
}

pub fn rasterise_vector() -> Result<()> {
    Err(DriverError::Unsupported(
        "vector stroke rasterisation/editing is unsupported (vector engine work-in-progress upstream; no rasteriser here)".into(),
    ))
}

pub fn import_project_file(path: &str) -> Result<()> {
    Err(DriverError::Unsupported(format!(
        "Pencil2D project import ({path}) is unsupported: .pcl/.pclx files are never read or parsed (GPL-2.0 reference only)"
    )))
}

pub fn trim_sound() -> Result<()> {
    Err(DriverError::Unsupported(
        "sound trimming, waveform display, and drift correction are unsupported; sound is timing-only".into(),
    ))
}

pub fn transcribe() -> Result<()> {
    Err(DriverError::Unsupported(
        "transcribe is unsupported: no speech model weights".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::pencil2d::project::tests::project;

    #[test]
    fn workflow_happy_path_to_delivered() {
        let mut w = Workflow::new(project());
        w.add_drawings().unwrap();
        w.mark_timed().unwrap();
        w.set_camera().unwrap();
        assert_eq!(w.review(6).unwrap_err().mcp_kind(), "input");
        w.review(9).unwrap();
        assert_eq!(w.review_rounds, 2);
        assert!(w.gate.passed());
        let planned_ms = w.plan_export("reels", ExportFormat::Mp4).unwrap().duration_ms;
        assert_eq!(w.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        w.deliver(Some(planned_ms)).unwrap();
        assert_eq!(w.state, State::Delivered);
    }

    #[test]
    fn review_third_failure_cancels() {
        let mut w = Workflow::new(project());
        w.add_drawings().unwrap();
        w.mark_timed().unwrap();
        w.set_camera().unwrap();
        let _ = w.review(5);
        let _ = w.review(0);
        assert_eq!(w.review(5).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(w.state, State::Cancelled);
        assert_eq!(w.review_rounds, 3);
        assert_eq!(w.review(10).unwrap_err().mcp_kind(), "cancelled");
    }

    #[test]
    fn out_of_order_transitions_are_input() {
        let mut w = Workflow::new(project());
        assert_eq!(w.mark_timed().unwrap_err().mcp_kind(), "input");
        assert_eq!(w.deliver(Some(0)).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn deliver_outside_tolerance_is_input() {
        let mut w = Workflow::new(project());
        w.add_drawings().unwrap();
        w.mark_timed().unwrap();
        w.set_camera().unwrap();
        w.review(8).unwrap();
        let ms = w.plan_export("camera-field", ExportFormat::Mp4).unwrap().duration_ms;
        assert_eq!(w.deliver(Some(ms + 151)).unwrap_err().mcp_kind(), "input");
        w.deliver(Some(ms + 150)).unwrap();
    }

    #[test]
    fn refusals_are_unsupported() {
        for err in [
            render().unwrap_err(),
            rasterise_vector().unwrap_err(),
            import_project_file("scene.pcl").unwrap_err(),
            trim_sound().unwrap_err(),
            transcribe().unwrap_err(),
        ] {
            assert_eq!(err.mcp_kind(), "unsupported");
        }
    }
}
