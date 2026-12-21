//! The VSE project: import -> edit -> review -> render -> deliver.
//!
//! Mirrors the VSE guide's workflow: load strips, create effect strips,
//! animate out the sequence (Do Sequence + Animation), check the result,
//! deliver the MP4. The review gate (bar 8/10, max 3 rounds) follows
//! the same gate other Ali Studio Rust-form modules use.

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

use super::effects::EffectStrip;
use super::render::{RenderClip, RenderPlan, RenderSettings};
use super::sequencer::Sequencer;
use super::Frame;

/// Stages of a VSE edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VseProjectStage {
    Empty,
    MediaLoaded,
    Edited,
    Reviewed,
    Rendered,
    Delivered,
}

/// One VSE edit project: a sequencer, its effect strips, and the
/// render plan it produces.
#[derive(Debug)]
pub struct VseProject {
    pub name: String,
    pub stage: VseProjectStage,
    pub sequencer: Sequencer,
    pub effects: Vec<EffectStrip>,
    pub gate: ReviewGate,
    pub render_plan: Option<RenderPlan>,
    /// Caller-supplied measured output durations (ms), used only by
    /// `verify`. Nothing here measures media itself.
    pub measured_ms: Vec<i64>,
}

impl VseProject {
    pub fn new(name: impl Into<String>, fps: u32) -> Result<Self> {
        Ok(Self {
            name: name.into(),
            stage: VseProjectStage::Empty,
            sequencer: Sequencer::new(fps)?,
            effects: Vec::new(),
            gate: ReviewGate::new(8, 3).expect("bar 8, max 3 are valid"),
            render_plan: None,
            measured_ms: Vec::new(),
        })
    }

    fn require_stage(&self, stage: VseProjectStage) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input((format!(
                "project '{}' is at stage {:?}, expected {:?}",
                self.name, self.stage, stage
            )).into()));
        }
        Ok(())
    }

    /// Media is loaded when the sequencer holds at least one strip.
    pub fn media_loaded(&mut self) -> Result<()> {
        self.require_stage(VseProjectStage::Empty)?;
        if self.sequencer.strips.is_empty() {
            return Err(DriverError::Input((
                "cannot load media: the sequencer has no strips".to_string()).into()));
        }
        self.stage = VseProjectStage::MediaLoaded;
        Ok(())
    }

    /// Add an effect strip. Its inputs must already exist in the
    /// sequencer (or be a generator with no inputs), and it must sit on
    /// a channel above its sources.
    pub fn add_effect(&mut self, effect: EffectStrip) -> Result<()> {
        if self.stage != VseProjectStage::MediaLoaded && self.stage != VseProjectStage::Edited {
            return Err(DriverError::Input((format!(
                "cannot add an effect at stage {:?}; load media first",
                self.stage
            )).into()));
        }
        for input in &effect.inputs {
            if !self.sequencer.strips.iter().any(|s| &s.id == input) {
                return Err(DriverError::Input((format!(
                    "effect '{}' input strip '{input}' is not in the sequencer",
                    effect.id
                )).into()));
            }
        }
        let lowest_input_channel = effect
            .inputs
            .iter()
            .filter_map(|id| self.sequencer.strips.iter().find(|s| &s.id == id))
            .map(|s| s.channel)
            .max();
        if let Some(ch) = lowest_input_channel {
            if effect.channel <= ch {
                return Err(DriverError::Input((format!(
                    "effect '{}' on channel {} must sit above its source strips (highest source channel {ch})",
                    effect.id, effect.channel
                )).into()));
            }
        }
        self.effects.push(effect);
        self.stage = VseProjectStage::Edited;
        Ok(())
    }

    /// Finish editing. Requires at least one strip and a frame range
    /// that does not run past the content.
    pub fn finish_edit(&mut self, settings: &RenderSettings) -> Result<()> {
        if self.stage != VseProjectStage::MediaLoaded && self.stage != VseProjectStage::Edited {
            return Err(DriverError::Input((format!(
                "cannot finish editing at stage {:?}",
                self.stage
            )).into()));
        }
        settings.check_against_content(self.sequencer.end_frame())?;
        self.stage = VseProjectStage::Edited;
        Ok(())
    }

    /// Score one review round (bar 8/10, max 3 rounds).
    pub fn review(&mut self, score: u8) -> Result<bool> {
        self.require_stage(VseProjectStage::Edited)?;
        if score > 10 {
            return Err(DriverError::Input(format!(
                "review score {score} is out of range 0..=10"
            )));
        }
        let axis = AxisScore::new("review", score.max(1))?;
        let passed = self.gate.record_round(vec![axis])?;
        if !passed && self.gate.rounds_used >= self.gate.max_rounds {
            return Err(DriverError::Cancelled);
        }
        if passed {
            self.stage = VseProjectStage::Reviewed;
        }
        Ok(passed)
    }

    /// Build the render plan from the sequencer's movie strips (channel
    /// order, bottom to top) and the Cross effects between them.
    /// Scene strips, Mask strips, and every effect kind other than Cross
    /// are refused as `Unsupported` — Ali Studio has no 3D scene, mask,
    /// or compositor driver.
    pub fn build_render(&mut self, settings: RenderSettings) -> Result<RenderPlan> {
        self.require_stage(VseProjectStage::Reviewed)?;
        let mut clips: Vec<RenderClip> = Vec::new();
        let mut movies: Vec<_> = self
            .sequencer
            .strips
            .iter()
            .filter(|s| !s.muted)
            .collect();
        movies.sort_by_key(|s| (s.start_frame, s.channel));
        for strip in &movies {
            match strip.kind {
                super::strip::StripKind::Movie => {
                    clips.push(RenderClip {
                        source: strip.name.clone(),
                        source_start: strip.source_offset + 1,
                        length_frames: strip.length_frames,
                        dissolve_frames: 0,
                    });
                }
                super::strip::StripKind::Scene => {
                    return Err(DriverError::Unsupported((
                        "Scene strips need a live 3D scene render; Ali Studio has no 3D scene driver"
                            .to_string()).into()));
                }
                super::strip::StripKind::Mask => {
                    return Err(DriverError::Unsupported((
                        "Mask strips need a mask/compositor driver; Ali Studio has none"
                            .to_string()).into()));
                }
                super::strip::StripKind::Sound => {
                    // Sound strips ride along as the audio track; they
                    // do not become video clips.
                }
                _ => {
                    return Err(DriverError::Unsupported((format!(
                        "{:?} strips cannot be rendered by Ali Studio's engine",
                        strip.kind
                    )).into()));
                }
            }
        }
        if clips.is_empty() {
            return Err(DriverError::Input((
                "no unmuted Movie strips to render".to_string()).into()));
        }
        // Cross effects between consecutive clips become dissolves.
        // A Cross effect strip spans the overlap of its two inputs: the
        // outgoing clip ends where the effect ends, so the dissolve
        // duration is the effect length, applied to that clip.
        let mut timeline: Vec<(Frame, Frame)> = Vec::new();
        for strip in &movies {
            if strip.kind == super::strip::StripKind::Movie {
                timeline.push((strip.start_frame, strip.end_frame()));
            }
        }
        for effect in &self.effects {
            if effect.kind != super::effects::EffectKind::Cross {
                return Err(DriverError::Unsupported((format!(
                    "{:?} effects cannot be rendered by Ali Studio's engine; only Cross is supported",
                    effect.kind
                )).into()));
            }
            let effect_end = effect.end_frame();
            let mut placed = false;
            for (i, (_, end)) in timeline.iter().enumerate() {
                if *end == effect_end {
                    clips[i].dissolve_frames = effect.length_frames;
                    placed = true;
                    break;
                }
            }
            if !placed {
                return Err(DriverError::Input((format!(
                    "Cross effect '{}' does not end on any clip boundary; its dissolve cannot be placed",
                    effect.id
                )).into()));
            }
        }
        let plan = RenderPlan::build(settings, clips)?;
        self.render_plan = Some(plan.clone());
        self.stage = VseProjectStage::Rendered;
        Ok(plan)
    }

    /// Record a measured output duration (ms) from the caller — this
    /// module never measures media itself.
    pub fn record_measurement(&mut self, measured_ms: i64) {
        self.measured_ms.push(measured_ms);
    }

    /// Verify the render against caller-supplied measurements only.
    /// Tolerance ±150 ms (the same tolerance Ali Studio's verify uses).
    /// No measurement -> `NotMeasured`, never a guessed pass.
    pub fn verify(&self) -> Result<bool> {
        self.require_stage(VseProjectStage::Rendered)?;
        let plan = self.render_plan.as_ref().ok_or_else(|| {
            DriverError::Input(("no render plan built yet".to_string()).into())
        })?;
        let expected = plan.settings.duration_ms();
        match self.measured_ms.first() {
            None => Err(DriverError::NotMeasured((
                "no measured output duration was supplied; verify cannot pass without a measurement"
                    .to_string()).into())),
            Some(&measured) => {
                if (measured - expected).abs() <= 150 {
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
        }
    }

    /// Deliver. Requires a verified render.
    pub fn deliver(&mut self) -> Result<()> {
        match self.verify()? {
            true => {
                self.stage = VseProjectStage::Delivered;
                Ok(())
            }
            false => Err(DriverError::Input((
                "verify failed: measured duration does not match the plan within ±150 ms"
                    .to_string()).into())),
        }
    }

    /// The MCP error kind of the last refusal, for tests/demos.
    pub fn last_error_kind(err: &DriverError) -> &'static str {
        err.mcp_kind()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::blender_vse::effects::{EffectKind, EffectStrip};
    use crate::rust_form::blender_vse::strip::{Strip, StripKind};

    fn project() -> VseProject {
        let mut p = VseProject::new("demo", 30).unwrap();
        p.sequencer
            .add_strip(Strip::new("a", "a.mp4", StripKind::Movie, 1, 1, 60, 300).unwrap())
            .unwrap();
        p.sequencer
            .add_strip(Strip::new("b", "b.mp4", StripKind::Movie, 1, 61, 60, 300).unwrap())
            .unwrap();
        p
    }

    fn settings() -> RenderSettings {
        RenderSettings::new(1920, 1080, 30, 1, 120).unwrap()
    }

    #[test]
    fn stage_machine_enforces_order() {
        let mut p = VseProject::new("x", 30).unwrap();
        assert!(p.media_loaded().is_err()); // no strips yet
        let mut p = project();
        assert!(p.review(9).is_err()); // not edited yet
        p.media_loaded().unwrap();
        assert_eq!(p.stage, VseProjectStage::MediaLoaded);
        p.finish_edit(&settings()).unwrap();
        assert!(!p.review(5).unwrap());
        assert!(p.review(9).unwrap());
        assert_eq!(p.stage, VseProjectStage::Reviewed);
    }

    #[test]
    fn review_fails_three_times_then_cancels() {
        let mut p = project();
        p.media_loaded().unwrap();
        p.finish_edit(&settings()).unwrap();
        assert!(!p.review(3).unwrap());
        assert!(!p.review(4).unwrap());
        let err = p.review(2).unwrap_err();
        assert_eq!(err.mcp_kind(), "cancelled");
        assert!(p.review(11).is_err());
    }

    #[test]
    fn effect_must_sit_above_its_sources() {
        let mut p = project();
        p.media_loaded().unwrap();
        let bad = EffectStrip::new("e", EffectKind::Cross, vec!["a".into(), "b".into()], 1, 55, 12)
            .unwrap();
        assert!(p.add_effect(bad).is_err());
        let ok = EffectStrip::new("e", EffectKind::Cross, vec!["a".into(), "b".into()], 2, 55, 12)
            .unwrap();
        assert!(p.add_effect(ok).is_ok());
        // Unknown input strip refused.
        let ghost =
            EffectStrip::new("g", EffectKind::Glow, vec!["nope".into()], 3, 1, 10).unwrap();
        assert!(p.add_effect(ghost).is_err());
    }

    #[test]
    fn scene_strips_are_refused_at_render() {
        let mut p = VseProject::new("x", 30).unwrap();
        p.sequencer
            .add_strip(Strip::new("s", "Scene", StripKind::Scene, 1, 1, 60, 60).unwrap())
            .unwrap();
        p.media_loaded().unwrap();
        p.finish_edit(&RenderSettings::new(1920, 1080, 30, 1, 60).unwrap())
            .unwrap();
        p.review(9).unwrap();
        let err = p
            .build_render(RenderSettings::new(1920, 1080, 30, 1, 60).unwrap())
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn render_verify_deliver_full_flow() {
        let mut p = project();
        p.media_loaded().unwrap();
        p.finish_edit(&settings()).unwrap();
        p.review(9).unwrap();
        let plan = p.build_render(settings()).unwrap();
        assert_eq!(plan.settings.duration_ms(), 4000);
        // No measurement -> NotMeasured, never a guessed pass.
        let err = p.verify().unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
        assert!(p.deliver().is_err());
        p.record_measurement(4043); // within ±150 ms
        assert!(p.verify().unwrap());
        p.deliver().unwrap();
        assert_eq!(p.stage, VseProjectStage::Delivered);
    }

    #[test]
    fn verify_fails_when_measured_duration_is_off() {
        let mut p = project();
        p.media_loaded().unwrap();
        p.finish_edit(&settings()).unwrap();
        p.review(9).unwrap();
        p.build_render(settings()).unwrap();
        p.record_measurement(5000);
        assert!(!p.verify().unwrap());
        assert!(p.deliver().is_err());
    }
}
