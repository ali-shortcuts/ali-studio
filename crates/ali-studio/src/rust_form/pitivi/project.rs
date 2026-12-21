//! Pitivi project state machine: import -> edit -> review -> render
//! -> deliver. Mirrors Pitivi's project workflow (media library,
//! timeline editing, render dialog with presets) as validated plans.
//! Rendering itself is the caller's job (Ali Studio VideoEngine);
//! this module only produces and validates the plan.

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate};

use super::effects::Effect;
use super::pitivi::{AudioCurve, Clip, PitiviTimeline, TitleClip, Transition};

/// Project stages, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStage {
    Empty,
    MediaImported,
    Edited,
    Reviewed,
    Rendered,
    Delivered,
}

/// A render preset: Pitivi's render dialog offers presets plus custom
/// aspect ratio / frame rate / container choices.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPreset {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Container, e.g. "mp4".
    pub container: String,
}

impl RenderPreset {
    pub fn new(name: &str, width: u32, height: u32, fps: f64, container: &str) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(DriverError::Input(("render preset needs a non-zero size").into()));
        }
        if !(fps > 0.0) {
            return Err(DriverError::Input(("render preset fps must be positive").into()));
        }
        Ok(Self { name: name.to_string(), width, height, fps, container: container.to_string() })
    }

    /// Ali Studio's vertical presets, matching its export caps.
    pub fn reels() -> Self {
        Self::new("reels", 1080, 1920, 30.0, "mp4").unwrap()
    }
    pub fn shorts() -> Self {
        Self::new("shorts", 1080, 1920, 30.0, "mp4").unwrap()
    }
    pub fn hd_1080p() -> Self {
        Self::new("hd-1080p", 1920, 1080, 30.0, "mp4").unwrap()
    }
}

/// A Pitivi project: media list + timeline + effects + audio curves +
/// render preset, moving through the stages.
#[derive(Debug)]
pub struct PitiviProject {
    pub name: String,
    pub stage: ProjectStage,
    /// Imported media file paths (caller-supplied).
    pub media: Vec<String>,
    pub timeline: PitiviTimeline,
    /// Effects attached per clip id: (clip_id, effect).
    pub clip_effects: Vec<(String, Effect)>,
    /// Audio curves attached per clip id.
    pub audio_curves: Vec<AudioCurve>,
    pub preset: Option<RenderPreset>,
    pub gate: ReviewGate,
    /// Duration measured by the caller after a real render, if any.
    pub measured_duration_ms: Option<u64>,
}

impl PitiviProject {
    pub fn new(name: &str, fps: f64) -> Result<Self> {
        Ok(Self {
            name: name.to_string(),
            stage: ProjectStage::Empty,
            media: Vec::new(),
            timeline: PitiviTimeline::new(fps)?,
            clip_effects: Vec::new(),
            audio_curves: Vec::new(),
            preset: None,
            gate: ReviewGate::new(8, 3).expect("bar 8, max 3 are valid"),
            measured_duration_ms: None,
        })
    }

    /// Import media into the library (any format GStreamer accepts;
    /// here the paths are caller-supplied data, nothing is read).
    pub fn import_media(&mut self, paths: &[&str]) -> Result<()> {
        if self.stage != ProjectStage::Empty {
            return Err(DriverError::Input(("media can only be imported into an empty project").into()));
        }
        if paths.is_empty() {
            return Err(DriverError::Input(("import needs at least one media file").into()));
        }
        for p in paths {
            if p.trim().is_empty() {
                return Err(DriverError::Input(("media path must not be empty").into()));
            }
            self.media.push(p.to_string());
        }
        self.stage = ProjectStage::MediaImported;
        Ok(())
    }

    /// Add a clip to a layer; requires imported media.
    pub fn add_clip(&mut self, layer_id: &str, clip: Clip) -> Result<()> {
        if self.stage == ProjectStage::Empty {
            return Err(DriverError::Input(("import media before adding clips").into()));
        }
        if !self.media.iter().any(|m| m == &clip.source) {
            return Err(DriverError::Input((format!(
                "clip source '{}' is not in the media library",
                clip.source
            )).into()));
        }
        self.timeline.add_clip(layer_id, clip)?;
        if self.stage == ProjectStage::MediaImported {
            self.stage = ProjectStage::Edited;
        }
        Ok(())
    }

    pub fn add_transition(&mut self, layer_id: &str, transition: Transition) -> Result<()> {
        self.require_edited()?;
        self.timeline.add_transition(layer_id, transition)
    }

    pub fn add_title(&mut self, title: TitleClip) -> Result<()> {
        self.require_edited()?;
        self.timeline.add_title(title)
    }

    pub fn add_effect(&mut self, clip_id: &str, effect: Effect) -> Result<()> {
        self.require_edited()?;
        let found = self
            .timeline
            .layers
            .iter()
            .any(|l| l.clips.iter().any(|c| c.id == clip_id));
        if !found {
            return Err(DriverError::Input((format!("no clip '{clip_id}' in the timeline")).into()));
        }
        self.clip_effects.push((clip_id.to_string(), effect));
        Ok(())
    }

    pub fn add_audio_curve(&mut self, curve: AudioCurve) -> Result<()> {
        self.require_edited()?;
        let found = self
            .timeline
            .layers
            .iter()
            .any(|l| l.clips.iter().any(|c| c.id == curve.clip_id));
        if !found {
            return Err(DriverError::Input((format!("no clip '{}' in the timeline", curve.clip_id)).into()));
        }
        self.audio_curves.push(curve);
        Ok(())
    }

    fn require_edited(&self) -> Result<()> {
        match self.stage {
            ProjectStage::Edited | ProjectStage::Reviewed | ProjectStage::Rendered => Ok(()),
            _ => Err(DriverError::Input(("edit the timeline before this step").into())),
        }
    }

    /// Review round. A pass moves the project to Reviewed.
    pub fn review(&mut self, score: u8) -> Result<bool> {
        if self.stage != ProjectStage::Edited && self.stage != ProjectStage::Reviewed {
            return Err(DriverError::Input(("review needs an edited timeline").into()));
        }
        if score > 10 {
            return Err(DriverError::Input(
                ("review score must be 0..=10").into(),
            ));
        }
        let axis = AxisScore::new("review", score.max(1))?;
        let passed = self.gate.record_round(vec![axis])?;
        if !passed && self.gate.rounds_used >= self.gate.max_rounds {
            return Err(DriverError::Cancelled);
        }
        if passed {
            self.stage = ProjectStage::Reviewed;
        }
        Ok(passed)
    }

    /// Choose a render preset (Pitivi render dialog).
    pub fn set_preset(&mut self, preset: RenderPreset) -> Result<()> {
        if self.stage != ProjectStage::Reviewed {
            return Err(DriverError::Input(("set the render preset after review passes").into()));
        }
        self.preset = Some(preset);
        Ok(())
    }

    /// Produce the render plan: ordered video steps + titles + preset.
    /// The plan is data; the actual render is done by the caller.
    pub fn render_plan(&self) -> Result<RenderPlan> {
        if self.stage != ProjectStage::Reviewed {
            return Err(DriverError::Input(("render plan needs a reviewed project").into()));
        }
        let preset = self
            .preset
            .clone()
            .ok_or_else(|| DriverError::Input(("choose a render preset first").into()))?;
        let steps = self.timeline.render_plan()?;
        Ok(RenderPlan {
            project: self.name.clone(),
            steps,
            titles: self.timeline.titles.clone(),
            preset,
            total_ms: self.timeline.length_ms(),
        })
    }

    /// Mark the project rendered, recording the duration the caller
    /// actually measured (never invented).
    pub fn mark_rendered(&mut self, measured_duration_ms: u64) -> Result<()> {
        if self.stage != ProjectStage::Reviewed {
            return Err(DriverError::Input(("mark rendered only after review").into()));
        }
        self.measured_duration_ms = Some(measured_duration_ms);
        self.stage = ProjectStage::Rendered;
        Ok(())
    }

    /// Verify the render against the plan: measured duration must be
    /// within +-150 ms of the planned length. Unmeasured -> NotMeasured.
    pub fn verify(&self) -> Result<bool> {
        let measured = self
            .measured_duration_ms
            .ok_or_else(|| DriverError::NotMeasured(("no measured duration to verify against").into()))?;
        let planned = self.timeline.length_ms();
        Ok(measured.abs_diff(planned) <= 150)
    }

    pub fn deliver(&mut self) -> Result<()> {
        if self.stage != ProjectStage::Rendered {
            return Err(DriverError::Input(("deliver needs a rendered project").into()));
        }
        if !self.verify()? {
            return Err(DriverError::Input(("rendered duration does not match the plan").into()));
        }
        self.stage = ProjectStage::Delivered;
        Ok(())
    }

    // --- Honest refusals: Pitivi features that need GStreamer, a GPU,
    // --- OpenCV, librosa, or a real render backend. None is faked.

    /// Object tracking (OpenCV) — needs OpenCV_contrib, not available.
    pub fn track_object(&self) -> Result<()> {
        Err(DriverError::Unsupported((
            "object tracking needs OpenCV_contrib, not available here").into()))
    }

    /// Beat detection (librosa) — needs librosa, not available.
    pub fn detect_beats(&self) -> Result<()> {
        Err(DriverError::Unsupported(("beat detection needs librosa, not available here").into()))
    }

    /// Auto-aligner: align clips by audio correlation — needs audio analysis.
    pub fn auto_align(&self) -> Result<()> {
        Err(DriverError::Unsupported(("auto-align needs audio correlation analysis, not available here").into()))
    }

    /// Nested timelines: import an XGES file as a clip — needs GES.
    pub fn import_nested_timeline(&self) -> Result<()> {
        Err(DriverError::Unsupported(("nested timelines need GStreamer Editing Services, not available here").into()))
    }

    /// The GStreamer render itself — Ali Studio renders via FFmpeg, not GES.
    pub fn render_with_ges(&self) -> Result<()> {
        Err(DriverError::Unsupported((
            "GES render needs GStreamer Editing Services, not available here; use the FFmpeg render plan instead").into()))
    }
}

/// The render plan produced by a reviewed project.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    pub project: String,
    pub steps: Vec<super::pitivi::RenderStep>,
    pub titles: Vec<TitleClip>,
    pub preset: RenderPreset,
    pub total_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::pitivi::pitivi::{Clip, ClipKind, Layer, LayerKind, Transition, TransitionKind};

    fn project() -> PitiviProject {
        let mut p = PitiviProject::new("demo", 30.0).unwrap();
        p.import_media(&["a.mp4", "b.mp4"]).unwrap();
        p.timeline.add_layer(Layer::new("v1", LayerKind::Video));
        p.timeline.add_layer(Layer::new("a1", LayerKind::Audio));
        p.add_clip("v1", Clip::new("c1", ClipKind::Video, "a.mp4", 0, 4000)).unwrap();
        p.add_clip("v1", Clip::new("c2", ClipKind::Video, "b.mp4", 4000, 2000)).unwrap();
        p
    }

    #[test]
    fn full_flow_delivers() {
        let mut p = project();
        p.add_transition(
            "v1",
            Transition { kind: TransitionKind::CrossDissolve, duration_ms: 500, from_clip: "c1".into(), to_clip: "c2".into() },
        )
        .unwrap();
        p.add_title(TitleClip::new("t1", "Hello", 1000, 2000)).unwrap();
        p.add_effect("c1", Effect::ken_burns(1.0, 1.5, 4000).unwrap()).unwrap();
        p.add_audio_curve(AudioCurve::fade_in("c1", 500).unwrap()).unwrap();
        assert!(p.review(9).unwrap());
        assert_eq!(p.stage, ProjectStage::Reviewed);
        p.set_preset(RenderPreset::hd_1080p()).unwrap();
        let plan = p.render_plan().unwrap();
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.total_ms, 6000);
        assert_eq!(plan.titles.len(), 1);
        p.mark_rendered(6000).unwrap();
        assert!(p.verify().unwrap());
        p.deliver().unwrap();
        assert_eq!(p.stage, ProjectStage::Delivered);
    }

    #[test]
    fn import_twice_refused() {
        let mut p = PitiviProject::new("x", 30.0).unwrap();
        p.import_media(&["a.mp4"]).unwrap();
        assert!(p.import_media(&["b.mp4"]).is_err());
    }

    #[test]
    fn clip_source_must_be_imported() {
        let mut p = PitiviProject::new("x", 30.0).unwrap();
        p.import_media(&["a.mp4"]).unwrap();
        p.timeline.add_layer(Layer::new("v1", LayerKind::Video));
        let err = p.add_clip("v1", Clip::new("c1", ClipKind::Video, "nope.mp4", 0, 1000)).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn review_fails_three_times_cancels() {
        let mut p = project();
        assert!(!p.review(5).unwrap());
        assert!(!p.review(6).unwrap());
        let err = p.review(7).unwrap_err();
        assert_eq!(err.mcp_kind(), "cancelled");
    }

    #[test]
    fn review_score_bounds() {
        let mut p = project();
        assert!(p.review(11).is_err());
    }

    #[test]
    fn preset_before_review_refused() {
        let mut p = project();
        assert!(p.set_preset(RenderPreset::reels()).is_err());
    }

    #[test]
    fn render_plan_before_preset_refused() {
        let mut p = project();
        p.review(9).unwrap();
        assert!(p.render_plan().is_err());
    }

    #[test]
    fn verify_tolerance() {
        let mut p = project();
        p.review(9).unwrap();
        p.set_preset(RenderPreset::reels()).unwrap();
        p.mark_rendered(6100).unwrap();
        assert!(p.verify().unwrap());
        let mut p2 = project();
        p2.review(9).unwrap();
        p2.set_preset(RenderPreset::reels()).unwrap();
        p2.mark_rendered(7000).unwrap();
        assert!(!p2.verify().unwrap());
    }

    #[test]
    fn verify_unmeasured_is_not_measured() {
        let p = project();
        let err = p.verify().unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn deliver_needs_matching_render() {
        let mut p = project();
        p.review(9).unwrap();
        p.set_preset(RenderPreset::reels()).unwrap();
        p.mark_rendered(7000).unwrap();
        assert!(p.deliver().is_err());
    }

    #[test]
    fn honest_refusals() {
        let p = project();
        assert_eq!(p.track_object().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.detect_beats().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.auto_align().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.import_nested_timeline().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(p.render_with_ges().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn effect_on_unknown_clip_refused() {
        let mut p = project();
        assert!(p.add_effect("nope", Effect::ken_burns(1.0, 1.2, 1000).unwrap()).is_err());
    }

    #[test]
    fn preset_validation() {
        assert!(RenderPreset::new("x", 0, 1080, 30.0, "mp4").is_err());
        assert!(RenderPreset::new("x", 1920, 1080, 0.0, "mp4").is_err());
        assert_eq!(RenderPreset::reels().width, 1080);
        assert_eq!(RenderPreset::reels().height, 1920);
    }
}
