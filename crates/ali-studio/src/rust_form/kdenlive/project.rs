//! Project state machine: Kdenlive's edit flow, end to end.
//!
//! Bin -> Timeline -> Effects/Titles/Subtitles -> Review -> Render ->
//! Delivered. Review bar is 8/10, max 3 rounds (the house rule used by
//! the other Rust-form modules). `verify()` only trusts caller-supplied
//! measurements; anything unmeasured is `NotMeasured`, never guessed.

use super::{
    effects::{Effect, Transition},
    render::{ExportPreset, RenderJob, RenderPlan},
    subtitles::SubtitleTrack,
    timeline::{Clip, ProxyPlan, Timeline},
};
use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

/// Project stages, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStage {
    Bin,
    Timeline,
    Effects,
    Subtitles,
    Review,
    Render,
    Delivered,
}

/// One Kdenlive project, as a state machine over the workflow shape.
#[derive(Debug)]
pub struct KdenliveProject {
    pub name: String,
    pub fps: u32,
    pub stage: ProjectStage,
    pub bin: Vec<String>,
    pub proxies: Vec<ProxyPlan>,
    pub timeline: Timeline,
    pub effects: Vec<Effect>,
    pub transitions: Vec<Transition>,
    pub subtitles: SubtitleTrack,
    pub review: ReviewGate,
    /// Measured output duration in ms, set only by `verify()`.
    pub measured_duration_ms: Option<u32>,
}

impl KdenliveProject {
    pub fn new(name: &str, fps: u32) -> Result<Self> {
        if name.is_empty() {
            return Err(DriverError::Input("project name must not be empty".to_string()));
        }
        Ok(Self {
            name: name.to_string(),
            fps,
            stage: ProjectStage::Bin,
            bin: Vec::new(),
            proxies: Vec::new(),
            timeline: Timeline::new(fps)?,
            effects: Vec::new(),
            transitions: Vec::new(),
            subtitles: SubtitleTrack::new(),
            review: ReviewGate::new(8, 3).unwrap(),
            measured_duration_ms: None,
        })
    }

    fn need_stage(&self, stage: ProjectStage) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input(format!(
                "project '{}' is at {:?}, expected {:?}",
                self.name, self.stage, stage
            )));
        }
        Ok(())
    }

    /// Import media into the bin.
    pub fn import(&mut self, source: &str) -> Result<()> {
        self.need_stage(ProjectStage::Bin)?;
        if source.is_empty() {
            return Err(DriverError::Input("import needs a source".to_string()));
        }
        self.bin.push(source.to_string());
        Ok(())
    }

    /// Plan a proxy for a binned clip (edit light, render full).
    pub fn plan_proxy(&mut self, plan: ProxyPlan) -> Result<()> {
        self.need_stage(ProjectStage::Bin)?;
        if !self.bin.iter().any(|b| b == &plan.source) {
            return Err(DriverError::Input(format!("{} is not in the bin", plan.source)));
        }
        self.proxies.push(plan);
        Ok(())
    }

    /// Move to the timeline stage and place a clip.
    pub fn place_clip(&mut self, clip: Clip) -> Result<()> {
        if self.stage == ProjectStage::Bin {
            self.stage = ProjectStage::Timeline;
        }
        self.need_stage(ProjectStage::Timeline)?;
        let track = self.timeline.tracks.first_mut().ok_or_else(|| {
            DriverError::Input("no track yet; add a track first".to_string())
        })?;
        track.add_clip(clip)
    }

    /// Add an effect (any stage from Timeline onward).
    pub fn add_effect(&mut self, effect: Effect) -> Result<()> {
        if self.stage == ProjectStage::Bin {
            return Err(DriverError::Input("add clips to the timeline before effects".to_string()));
        }
        self.stage = ProjectStage::Effects;
        self.effects.push(effect);
        Ok(())
    }

    /// Add a transition between clips.
    pub fn add_transition(&mut self, transition: Transition) -> Result<()> {
        if self.stage == ProjectStage::Bin || self.stage == ProjectStage::Timeline {
            self.stage = ProjectStage::Effects;
        }
        self.transitions.push(transition);
        Ok(())
    }

    /// Add subtitle lines (from a caller-supplied transcript only).
    pub fn add_subtitles(&mut self, track: SubtitleTrack) -> Result<()> {
        if self.stage == ProjectStage::Bin {
            return Err(DriverError::Input("timeline is empty; add clips first".to_string()));
        }
        self.stage = ProjectStage::Subtitles;
        self.subtitles = track;
        Ok(())
    }

    /// Review round; a pass moves the project to Render.
    ///
    /// The shared `rust_form::ReviewGate` stores the rounds (bar 8/10,
    /// max 3). Kdenlive's own rule is preserved: an already-passed project
    /// stays passed, and the call after 3 failed rounds is `Cancelled`
    /// (the shared gate itself would say `Unsupported` on exhaustion).
    /// A score of 0 is recorded as axis 1 (still below the bar of 8, so
    /// pass/fail is unchanged — the shared gate scores axes 1..=10).
    pub fn review(&mut self, score: u32) -> Result<bool> {
        if matches!(self.stage, ProjectStage::Bin | ProjectStage::Timeline) {
            self.stage = ProjectStage::Review;
        }
        if score > 10 {
            return Err(DriverError::Input(
                "review score must be 0..=10".to_string(),
            ));
        }
        if self.review.passed() {
            return Ok(true);
        }
        if self.review.rounds_used >= self.review.max_rounds {
            return Err(DriverError::Cancelled);
        }
        let axis = AxisScore::new("review", score.max(1) as u8)?;
        let passed = self.review.record_round(vec![axis])?;
        if passed {
            self.stage = ProjectStage::Render;
        }
        Ok(passed)
    }

    /// Build the render plan for the current timeline. Refuses anything
    /// the Ali Studio render path cannot do, naming every gap.
    pub fn render_plan(&self, preset: ExportPreset) -> Result<RenderPlan> {
        self.need_stage(ProjectStage::Render)?;
        let (v, a) = self.timeline.track_counts();
        let mut job = RenderJob::new(&self.name, preset, self.timeline.duration_ms())?;
        job.video_tracks = v.max(1);
        job.audio_tracks = a;
        job.other_transitions = self.transitions.iter().filter(|t| !t.renderable()).count();
        job.non_renderable_effects = self.effects.iter().filter(|e| !e.renderable()).count();
        RenderPlan::new(job)
    }

    /// Verify the rendered output against a caller-supplied measurement.
    /// `measured_ms` is None when nothing was measured.
    pub fn verify(&mut self, measured_ms: Option<u32>) -> Result<bool> {
        let measured = measured_ms
            .ok_or_else(|| DriverError::NotMeasured("no measured duration supplied".to_string()))?;
        let expected = self.timeline.duration_ms();
        let ok = measured.abs_diff(expected) <= 150;
        if ok {
            self.measured_duration_ms = Some(measured);
            self.stage = ProjectStage::Delivered;
        }
        Ok(ok)
    }

    /// One-line delivery receipt, only after a verified render.
    pub fn receipt(&self) -> Result<String> {
        if self.stage != ProjectStage::Delivered {
            return Err(DriverError::Input("project is not delivered yet".to_string()));
        }
        Ok(format!(
            "kdenlive project '{}': {} ms, {} tracks, {} effects, {} subtitle lines, verified",
            self.name,
            self.measured_duration_ms.unwrap_or(0),
            self.timeline.tracks.len(),
            self.effects.len(),
            self.subtitles.lines.len()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::timeline::{ClipKind, TrackKind};
    use super::super::{effects::TransitionKind, subtitles::SubtitleLine};

    fn project_with_clip() -> KdenliveProject {
        let mut p = KdenliveProject::new("demo", 30).unwrap();
        p.import("a.mp4").unwrap();
        p.timeline.add_track(TrackKind::Video, "V1");
        p.place_clip(Clip::new("a.mp4", ClipKind::Video, 0, 4000, 0).unwrap()).unwrap();
        p
    }

    #[test]
    fn full_happy_path() {
        let mut p = project_with_clip();
        let mut subs = SubtitleTrack::new();
        subs.add(SubtitleLine::new(0, 2000, "\u{633}\u{644}\u{627}\u{645}", false).unwrap()).unwrap();
        p.add_subtitles(subs).unwrap();
        assert!(!p.review(7).unwrap());
        assert!(p.review(9).unwrap());
        assert_eq!(p.stage, ProjectStage::Render);
        let plan = p.render_plan(ExportPreset::Reels).unwrap();
        assert!(plan.job.command().contains("scale=1080:1920"));
        assert!(p.verify(Some(4000)).unwrap());
        assert!(p.receipt().unwrap().contains("verified"));
    }

    #[test]
    fn review_fails_after_three_rounds() {
        let mut p = project_with_clip();
        assert!(!p.review(5).unwrap());
        assert!(!p.review(6).unwrap());
        assert!(!p.review(7).unwrap());
        assert!(matches!(p.review(9), Err(DriverError::Cancelled)));
    }

    #[test]
    fn render_plan_refuses_non_renderable_effect() {
        let mut p = project_with_clip();
        p.add_effect(Effect::new("frei0r.colorize", super::super::effects::EffectKind::Video).unwrap()).unwrap();
        p.review(9).unwrap();
        assert!(p.render_plan(ExportPreset::Reels).is_err());
    }

    #[test]
    fn render_plan_refuses_wipe_transition() {
        let mut p = project_with_clip();
        p.add_transition(Transition::new(TransitionKind::Wipe, 1000, 500).unwrap()).unwrap();
        p.review(9).unwrap();
        assert!(p.render_plan(ExportPreset::Reels).is_err());
    }

    #[test]
    fn verify_without_measurement_is_not_measured() {
        let mut p = project_with_clip();
        assert!(matches!(p.verify(None), Err(DriverError::NotMeasured(_))));
    }

    #[test]
    fn verify_wrong_duration_fails() {
        let mut p = project_with_clip();
        assert!(!p.verify(Some(9000)).unwrap());
        assert_ne!(p.stage, ProjectStage::Delivered);
    }

    #[test]
    fn proxy_for_unknown_clip_refused() {
        let mut p = KdenliveProject::new("demo", 30).unwrap();
        let plan = ProxyPlan::new("a.mp4", (640, 360), (3840, 2160)).unwrap();
        assert!(p.plan_proxy(plan).is_err());
    }

    #[test]
    fn stage_order_enforced() {
        let p = KdenliveProject::new("demo", 30).unwrap();
        assert!(p.render_plan(ExportPreset::Reels).is_err());
        assert!(p.receipt().is_err());
    }
}
