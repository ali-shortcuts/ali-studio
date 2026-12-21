//! Workflow state machine: Empty -> CanvasSet -> LayersDrawn ->
//! Timed -> Reviewed -> ExportPlanned -> Delivered (3rd failed
//! review round -> Cancelled). Delivery requires a caller-supplied
//! measured duration within +-150 ms of plan; unmeasured refuses
//! `NotMeasured`, never a guessed pass.
//!
//! DEDUP at merge: the work dir's inline `review_rounds` counter is
//! dropped for the shared `rust_form::ReviewGate` / `AxisScore`
//! (bar 8, max 3 rounds), preserving the observable semantics —
//! see `review`.

use super::sprite::{ExportPlan, PiskelSprite};
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

/// Review bar, same shape as the other merged Rust forms.
pub const REVIEW_BAR: u8 = 8;
/// Maximum review rounds before the project is cancelled.
pub const MAX_REVIEW_ROUNDS: u8 = 3;
/// Delivery tolerance against the planned duration, in milliseconds.
pub const DELIVERY_TOLERANCE_MS: u64 = 150;

fn input<T>(msg: impl Into<String>) -> Result<T> {
    Err(DriverError::Input(msg.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Empty,
    CanvasSet,
    LayersDrawn,
    Timed,
    Reviewed,
    ExportPlanned,
    Delivered,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub filename: String,
    pub frame_count: usize,
    pub planned_ms: u64,
    pub measured_ms: u64,
}

/// Workflow state machine:
/// Empty → CanvasSet → LayersDrawn → Timed → Reviewed → ExportPlanned →
/// Delivered (3rd failed review round → Cancelled).
#[derive(Debug, Clone)]
pub struct PiskelProject {
    pub sprite: PiskelSprite,
    pub state: State,
    gate: ReviewGate,
    plan: Option<ExportPlan>,
}

impl PiskelProject {
    pub fn new(sprite: PiskelSprite) -> Result<Self> {
        sprite.validate()?;
        Ok(Self {
            sprite,
            state: State::CanvasSet,
            gate: ReviewGate::new(REVIEW_BAR, MAX_REVIEW_ROUNDS)?,
            plan: None,
        })
    }

    fn expect(&self, state: State, action: &str) -> Result<()> {
        if self.state != state {
            return input(format!(
                "cannot {action} from state {:?}; expected {state:?}",
                self.state
            ));
        }
        Ok(())
    }

    /// All layers share the frame count and every cell image is
    /// caller-supplied and dimension-checked.
    pub fn mark_layers_drawn(&mut self) -> Result<()> {
        self.expect(State::CanvasSet, "mark layers drawn")?;
        self.sprite.validate()?;
        for layer in &self.sprite.layers {
            for (i, frame) in layer.frames.iter().enumerate() {
                if frame.image.is_none() {
                    return Err(DriverError::NotMeasured(format!(
                        "layer {:?} frame {i} has no caller-supplied image",
                        layer.name
                    )));
                }
            }
        }
        self.state = State::LayersDrawn;
        Ok(())
    }

    /// Resolve the preview plan: visible frames in order, looping, fps.
    pub fn time_preview(&mut self) -> Result<Vec<usize>> {
        self.expect(State::LayersDrawn, "time the preview")?;
        let visible = self.sprite.visible_frames();
        if visible.is_empty() {
            return input("preview has no visible frames (all frames hidden)");
        }
        self.state = State::Timed;
        Ok(visible)
    }

    /// Review gate (shared `ReviewGate`/`AxisScore`): bar 8/10, max
    /// 3 rounds; 3rd failed round -> Cancelled (`DriverError::Cancelled`
    /// is a unit variant, so the work dir's message is lost — round-9
    /// precedent). A score of 0 is recorded as axis 1, since
    /// `AxisScore` is 1..=10 (round-9 precedent); it still fails.
    pub fn review(&mut self, score: u8) -> Result<()> {
        self.expect(State::Timed, "review")?;
        if score > 10 {
            return input("review score must be in 0..=10");
        }
        let passed = self
            .gate
            .record_round(vec![AxisScore::new("sprite", score.max(1))?])?;
        if passed {
            self.state = State::Reviewed;
            return Ok(());
        }
        if self.gate.rounds_used >= MAX_REVIEW_ROUNDS {
            self.state = State::Cancelled;
            return Err(DriverError::Cancelled);
        }
        Ok(())
    }

    /// Review rounds recorded on the shared gate so far.
    pub fn review_rounds(&self) -> u8 {
        self.gate.rounds_used
    }

    /// Last recorded review score, if any round was recorded. (A
    /// supplied 0 reads back as the recorded axis value 1.)
    pub fn review_score(&self) -> Option<u8> {
        self.gate.scores.first().map(|s| s.score)
    }

    pub fn plan_export(&mut self, plan: ExportPlan) -> Result<()> {
        self.expect(State::Reviewed, "plan the export")?;
        self.plan = Some(plan);
        self.state = State::ExportPlanned;
        Ok(())
    }

    /// Deliver plan + receipt only. A caller-supplied measured duration is
    /// required and checked against the plan (±150 ms); unmeasured
    /// delivery refuses `NotMeasured`, never a guessed pass.
    pub fn deliver(&mut self, measured_ms: Option<u64>) -> Result<Receipt> {
        self.expect(State::ExportPlanned, "deliver")?;
        let plan = self.plan.clone().expect("plan set in ExportPlanned");
        let measured = measured_ms.ok_or_else(|| {
            DriverError::NotMeasured("delivery requires a caller-supplied measured duration".into())
        })?;
        if measured.abs_diff(plan.duration_ms) > DELIVERY_TOLERANCE_MS {
            return input(format!(
                "measured {measured} ms differs from planned {} ms by more than {DELIVERY_TOLERANCE_MS} ms",
                plan.duration_ms
            ));
        }
        self.state = State::Delivered;
        Ok(Receipt {
            filename: plan.filename,
            frame_count: plan.frame_count,
            planned_ms: plan.duration_ms,
            measured_ms: measured,
        })
    }
}
