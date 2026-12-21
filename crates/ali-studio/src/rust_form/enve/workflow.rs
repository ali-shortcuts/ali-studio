//! Workflow state machine: Empty → ScenesAdded → LayersBuilt →
//! Keyframed → Reviewed (bar 8/10, max 3 rounds, 3rd failure →
//! `Cancelled`) → ExportPlanned (one clip per scene + concat ffmpeg
//! command as data, never executed) → Delivered (caller-measured
//! duration only, ±150 ms; unmeasured → `NotMeasured`).
//!
//! Rust-form workflow shape only — NOT a port of Enve's code (Enve is
//! GPL-3.0, reference only; see `mod.rs`).
//!
//! DEDUP at merge:
//! * the work dir's inline review counter is dropped for the crate's
//!   shared `rust_form::ReviewGate` / `AxisScore` (bar 8, max 3
//!   rounds). Observable semantics preserved on top of the shared
//!   gate: a score of 0 is recorded as axis 1 (round-9 precedent —
//!   the shared gate scores axes 1..=10; 0 is still below bar 8, so
//!   pass/fail is unchanged), a failed round 1–2 returns `Ok(false)`
//!   as the work dir did, and the 3rd failed round moves to
//!   `State::Cancelled` and is `DriverError::Cancelled` (a unit
//!   variant, so the cancelled message is not preserved —
//!   motion-design precedent);
//! * the work dir's local `ExportPreset` is dropped; export plans
//!   carry the crate's single `tools::export::Preset`
//!   (`lookup_preset`; reels 90 s / shorts 180 s / tiktok 600 s,
//!   1080×1920). Note the kind change: the work dir's unknown-preset
//!   error was `Input`; `lookup_preset` refuses an unknown preset as
//!   `Unsupported`, and the wrapper keeps that (opencut precedent,
//!   round 12).

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};
use crate::tools::export::Preset;

use super::project::EnveProject;
use super::{MAX_REVIEW_ROUNDS, REVIEW_BAR};

#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: Preset,
    pub width: u32,
    pub height: u32,
    pub loudness_lufs: f64,
    pub scene_names: Vec<String>,
    pub total_duration_ms: u64,
    /// Exact ffmpeg command as data — recorded, never executed here.
    pub ffmpeg_command: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Empty,
    ScenesAdded,
    LayersBuilt,
    Keyframed,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug)]
pub struct Workflow {
    state: State,
    project: Option<EnveProject>,
    /// Shared review gate (bar 8, max 3 rounds); `review_rounds`
    /// below is kept in sync with `gate.rounds_used`.
    pub gate: ReviewGate,
    pub review_rounds: u8,
    plan: Option<ExportPlan>,
}

impl Default for Workflow {
    fn default() -> Self {
        Self::new()
    }
}

impl Workflow {
    pub fn new() -> Self {
        Self {
            state: State::Empty,
            project: None,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS).expect("bar 8, max 3 are valid"),
            review_rounds: 0,
            plan: None,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    fn expect(&self, want: State, action: &str) -> Result<()> {
        if self.state != want {
            return Err(DriverError::Input(format!(
                "{action} requires state {want:?}, currently {:?}",
                self.state
            )));
        }
        Ok(())
    }

    pub fn add_scenes(&mut self, project: EnveProject) -> Result<()> {
        self.expect(State::Empty, "add_scenes")?;
        project.validate()?;
        self.project = Some(project);
        self.state = State::ScenesAdded;
        Ok(())
    }

    pub fn build_layers(&mut self) -> Result<()> {
        self.expect(State::ScenesAdded, "build_layers")?;
        let project = self.project.as_ref().expect("set in ScenesAdded");
        if project.scenes.iter().any(|s| s.layers.is_empty()) {
            return Err(DriverError::Input(
                "every scene needs at least one layer".to_string(),
            ));
        }
        self.state = State::LayersBuilt;
        Ok(())
    }

    pub fn keyframe(&mut self) -> Result<()> {
        self.expect(State::LayersBuilt, "keyframe")?;
        self.state = State::Keyframed;
        Ok(())
    }

    /// Review gate: score 0..=10, bar 8, max 3 rounds; the 3rd
    /// failed round cancels the workflow. Returns whether the
    /// review passed.
    pub fn review(&mut self, score: u8) -> Result<bool> {
        self.expect(State::Keyframed, "review")?;
        if score > 10 {
            return Err(DriverError::Input(
                "review score must be within 0..=10".to_string(),
            ));
        }
        let passed = match self
            .gate
            .record_round(vec![AxisScore::new("overall", score.max(1))?])
        {
            Ok(p) => p,
            // The shared gate refuses a round past the cap as
            // Unsupported; here that is a cancellation (see module
            // doc). Unreachable in practice: the 3rd failure already
            // moved the state to Cancelled, so `expect` refuses a
            // 4th call as Input first.
            Err(_) => {
                self.state = State::Cancelled;
                return Err(DriverError::Cancelled);
            }
        };
        self.review_rounds = self.gate.rounds_used;
        if passed {
            self.state = State::Reviewed;
            return Ok(true);
        }
        if self.review_rounds >= MAX_REVIEW_ROUNDS {
            self.state = State::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Ok(false)
    }

    pub fn plan_export(&mut self, preset: Preset) -> Result<ExportPlan> {
        self.expect(State::Reviewed, "plan_export")?;
        let project = self.project.as_ref().expect("set in ScenesAdded");
        let total = project.total_duration_ms();
        let cap_ms = (preset.duration_cap_s * 1000.0) as u64;
        if total > cap_ms {
            return Err(DriverError::Input(format!(
                "total duration {total} ms exceeds preset cap {cap_ms} ms"
            )));
        }
        let scene_names: Vec<String> = project.scenes.iter().map(|s| s.name.clone()).collect();
        // One clip per scene, then concat — command recorded as
        // data only.
        let inputs: Vec<String> = scene_names.iter().map(|n| format!("-i {n}.mp4")).collect();
        let (w, h) = (preset.width, preset.height);
        let ffmpeg_command = format!(
            "ffmpeg {} -filter_complex concat=n={}:v=1:a=1 -vf scale={w}:{h} \
             -af loudnorm=I=-14 -c:v libx264 -c:a aac out.mp4",
            inputs.join(" "),
            scene_names.len()
        );
        let plan = ExportPlan {
            preset,
            width: w,
            height: h,
            loudness_lufs: -14.0,
            scene_names,
            total_duration_ms: total,
            ffmpeg_command,
        };
        self.plan = Some(plan.clone());
        self.state = State::ExportPlanned;
        Ok(plan)
    }

    /// Deliver only against a caller-supplied measured duration
    /// (±150 ms).
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<()> {
        self.expect(State::ExportPlanned, "deliver")?;
        let plan = self.plan.as_ref().expect("set in ExportPlanned");
        let measured = measured_ms.ok_or_else(|| {
            DriverError::NotMeasured(
                "delivery needs a measured duration; none supplied".to_string(),
            )
        })?;
        if measured.abs_diff(plan.total_duration_ms) > 150 {
            return Err(DriverError::Input(format!(
                "measured {measured} ms differs from planned {} ms by more than 150 ms",
                plan.total_duration_ms
            )));
        }
        self.state = State::Delivered;
        Ok(())
    }

    // ------------------------------------------------ honest refusals

    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering an Enve project is not implemented (no vector/raster renderer in the crate)"
                .to_string(),
        ))
    }

    pub fn import_project_file(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "Enve project-file import is not implemented (no parser; format is Enve's own)"
                .to_string(),
        ))
    }

    pub fn export_project_file(&self, _path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "Enve project-file export is not implemented".to_string(),
        ))
    }

    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe: no weights".to_string(),
        ))
    }

    pub fn set_speed(&self, speed: f64) -> Result<()> {
        if (speed - 1.0).abs() > f64::EPSILON {
            return Err(DriverError::Unsupported(
                "speed != 1.0 is not supported".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::project::tests::demo_project;
    use super::super::project::{EnveScene, Layer, LayerKind};
    use super::*;
    use crate::tools::export::lookup_preset;

    fn keyframed() -> Workflow {
        let mut wf = Workflow::new();
        wf.add_scenes(demo_project()).unwrap();
        wf.build_layers().unwrap();
        wf.keyframe().unwrap();
        wf
    }

    #[test]
    fn workflow_happy_path_to_delivered() {
        let mut wf = keyframed();
        assert!(!wf.review(6).unwrap());
        assert!(wf.review(9).unwrap());
        assert_eq!(wf.review_rounds, 2);
        let plan = wf.plan_export(lookup_preset("reels").unwrap()).unwrap();
        assert_eq!(plan.total_duration_ms, 1500);
        assert_eq!(
            plan.scene_names,
            vec!["intro".to_string(), "outro".to_string()]
        );
        assert_eq!((plan.width, plan.height), (1080, 1920));
        assert!(plan.ffmpeg_command.contains("concat=n=2"));
        assert_eq!(wf.deliver(None).unwrap_err().mcp_kind(), "not_measured");
        assert!(wf.deliver(Some(2000)).is_err());
        wf.deliver(Some(1550)).unwrap();
        assert_eq!(wf.state(), State::Delivered);
    }

    #[test]
    fn review_third_failure_cancels() {
        let mut wf = keyframed();
        assert!(!wf.review(5).unwrap());
        assert!(!wf.review(0).unwrap());
        assert_eq!(wf.review(7).unwrap_err().mcp_kind(), "cancelled");
        assert_eq!(wf.state(), State::Cancelled);
        assert_eq!(wf.review_rounds, 3);
    }

    #[test]
    fn export_preset_caps_and_unknown_preset() {
        assert_eq!(lookup_preset("reels").unwrap().duration_cap_s, 90.0);
        assert_eq!(
            lookup_preset("prores").unwrap_err().mcp_kind(),
            "unsupported"
        );
        let long = EnveScene::new(
            "long",
            100_000,
            vec![Layer::new("v", LayerKind::Vector).unwrap()],
        )
        .unwrap();
        let mut wf = Workflow::new();
        wf.add_scenes(EnveProject::new(10, vec![long]).unwrap())
            .unwrap();
        wf.build_layers().unwrap();
        wf.keyframe().unwrap();
        assert!(wf.review(10).unwrap());
        assert!(wf.plan_export(lookup_preset("reels").unwrap()).is_err());
        // State is still Reviewed after the refused plan.
        assert!(wf.plan_export(lookup_preset("shorts").unwrap()).is_ok());
    }

    #[test]
    fn refusals_are_unsupported() {
        let wf = Workflow::new();
        assert_eq!(wf.render().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(
            wf.import_project_file("x.ev").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            wf.export_project_file("x.ev").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(wf.transcribe().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(wf.set_speed(2.0).unwrap_err().mcp_kind(), "unsupported");
        assert!(wf.set_speed(1.0).is_ok());
    }

    #[test]
    fn out_of_order_transitions_refused() {
        let mut wf = Workflow::new();
        assert!(wf.build_layers().is_err());
        assert!(wf.review(9).is_err());
        assert!(wf.deliver(Some(0)).is_err());
    }
}
