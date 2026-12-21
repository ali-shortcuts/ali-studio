//! Explainer project state machine — the motion-canvas workflow shape.
//!
//! Motion Canvas workflow (from the repo README, plain reading):
//! write a project in TypeScript (`makeProject` with scenes built by
//! generator functions) → preview in the editor → synchronise with a
//! voice-over → export frames to FFmpeg (`packages/ffmpeg`).
//!
//! Rust form: Briefed → Scripted → ScenesBuilt → VoiceoverSynced →
//! FrameChecked → Rendered → Delivered. A scene is an ordered list of
//! timed steps; each step is a pure function of the frame number, so the
//! whole project is deterministic and seekable — the Lane A contract.

use super::export::ExportPlan;
use super::scene::FrameCheck;
use super::{CanvasReviewGate, Fps, Result, ToolError};
use crate::rust_form::{SceneSpec, TimeRangeMs};

/// What a narration cue says, and when it is spoken.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NarrationCue {
    pub text: String,
    pub range: TimeRangeMs,
}

impl NarrationCue {
    pub fn new(text: &str, start_ms: u64, end_ms: u64) -> Result<Self> {
        if text.trim().is_empty() {
            return Err(ToolError::Input("narration cue text is empty".into()));
        }
        Ok(Self {
            text: text.to_string(),
            range: TimeRangeMs::new(start_ms, end_ms)?,
        })
    }
}

/// The project brief: what the explainer must teach, and its budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    pub title: String,
    pub audience: String,
    pub duration_ms: u64,
    pub fps: Fps,
    pub width: u32,
    pub height: u32,
}

impl Brief {
    pub fn new(
        title: &str,
        audience: &str,
        duration_ms: u64,
        fps: u32,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        if title.trim().is_empty() {
            return Err(ToolError::Input("brief title is empty".into()));
        }
        if duration_ms == 0 || duration_ms > 600_000 {
            return Err(ToolError::Input(format!(
                "brief duration {} ms out of range (1..600000)",
                duration_ms
            )));
        }
        if width == 0 || height == 0 {
            return Err(ToolError::Input("brief dimensions must be non-zero".into()));
        }
        Ok(Self {
            title: title.to_string(),
            audience: audience.to_string(),
            duration_ms,
            fps: Fps::new(fps)?,
            width,
            height,
        })
    }
}

/// One timed step inside a scene — the Rust form of a generator `yield*`.
///
/// A step is a pure function of the frame: a Tween interpolates one value
/// between `from` and `to` over its frame range; a Wait holds; a
/// Transition cross-fades between two visuals; a Call marks an instant
/// event (e.g. a sound cue) at one frame.
#[derive(Debug, Clone, PartialEq)]
pub enum StepKind {
    /// Linear interpolation of one value over the step's frames.
    Tween { from: f64, to: f64 },
    /// Hold the current state (no change).
    Wait,
    /// Cross-fade from one visual to the next.
    Transition { duration_frames: u64 },
    /// Instant event at the step's first frame (e.g. play a sound cue).
    Call { label: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub name: String,
    pub range: TimeRangeMs,
    pub kind: StepKind,
}

impl Step {
    pub fn new(name: &str, start_ms: u64, end_ms: u64, kind: StepKind) -> Result<Self> {
        if name.trim().is_empty() {
            return Err(ToolError::Input("step name is empty".into()));
        }
        Ok(Self {
            name: name.to_string(),
            range: TimeRangeMs::new(start_ms, end_ms)?,
            kind,
        })
    }

    /// Value of a Tween step at a frame inside its range, clamped to
    /// [from, to]. Non-tween steps have no value — they are not faked.
    pub fn value_at_frame(&self, frame: u64, fps: Fps) -> Option<f64> {
        let (from, to) = match self.kind {
            StepKind::Tween { from, to } => (from, to),
            _ => return None,
        };
        let first = fps.frame_at_ms(self.range.start_ms);
        let last = fps.frame_at_ms(self.range.end_ms);
        if frame < first || frame > last {
            return None;
        }
        if last == first {
            return Some(to);
        }
        let t = (frame - first) as f64 / (last - first) as f64;
        Some(from + (to - from) * t)
    }
}

/// One scene of the explainer: an ordered, non-overlapping list of steps
/// covering the scene's duration, plus its Lane A scene spec.
#[derive(Debug, Clone)]
pub struct Scene {
    pub name: String,
    pub duration_ms: u64,
    pub steps: Vec<Step>,
    pub spec: SceneSpec,
}

impl Scene {
    pub fn new(name: &str, duration_ms: u64, spec: SceneSpec) -> Result<Self> {
        if name.trim().is_empty() {
            return Err(ToolError::Input("scene name is empty".into()));
        }
        if duration_ms == 0 {
            return Err(ToolError::Input("scene duration must be non-zero".into()));
        }
        Ok(Self {
            name: name.to_string(),
            duration_ms,
            steps: Vec::new(),
            spec,
        })
    }

    /// Add a step. Steps must not overlap and must fit inside the scene.
    pub fn add_step(&mut self, step: Step) -> Result<()> {
        let scene_range = TimeRangeMs::new(0, self.duration_ms)?;
        if !scene_range.contains(&step.range) {
            return Err(ToolError::Input(format!(
                "step '{}' ({}..{} ms) does not fit scene '{}' ({} ms)",
                step.name, step.range.start_ms, step.range.end_ms, self.name, self.duration_ms
            )));
        }
        if self.steps.iter().any(|s| s.range.overlaps(&step.range)) {
            return Err(ToolError::Input(format!(
                "step '{}' overlaps an existing step in scene '{}'",
                step.name, self.name
            )));
        }
        self.steps.push(step);
        self.steps.sort_by_key(|s| s.range.start_ms);
        Ok(())
    }

    /// Total frames of this scene at the project fps.
    pub fn frames(&self, fps: Fps) -> u64 {
        fps.frames_for_ms(self.duration_ms)
    }
}

/// The explainer project, moving through the workflow one state at a time.
/// States are enforced: a step cannot run before its prerequisites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectState {
    Idle,
    Briefed,
    Scripted,
    ScenesBuilt,
    VoiceoverSynced,
    FrameChecked,
    Rendered,
    Delivered,
}

#[derive(Debug)]
pub struct ExplainerProject {
    pub state: ProjectState,
    pub brief: Option<Brief>,
    pub narration: Vec<NarrationCue>,
    pub scenes: Vec<Scene>,
    pub review: CanvasReviewGate,
    pub export_plan: Option<ExportPlan>,
}

impl ExplainerProject {
    pub fn new() -> Self {
        Self {
            state: ProjectState::Idle,
            brief: None,
            narration: Vec::new(),
            scenes: Vec::new(),
            review: CanvasReviewGate::new(8, 3).expect("valid gate"),
            export_plan: None,
        }
    }

    fn require(&self, state: ProjectState, what: &str) -> Result<()> {
        if self.state != state {
            return Err(ToolError::Input(format!(
                "cannot {} while project is {:?} (needs {:?})",
                what, self.state, state
            )));
        }
        Ok(())
    }

    pub fn brief(&mut self, brief: Brief) -> Result<()> {
        self.require(ProjectState::Idle, "brief a project")?;
        self.brief = Some(brief);
        self.state = ProjectState::Briefed;
        Ok(())
    }

    /// Script = narration cues. Cues must not overlap and must fit the
    /// brief duration. Voice-over audio itself is NOT synthesised here.
    pub fn script(&mut self, cues: Vec<NarrationCue>) -> Result<()> {
        self.require(ProjectState::Briefed, "script a project")?;
        let brief = self.brief.as_ref().unwrap();
        let total = TimeRangeMs::new(0, brief.duration_ms)?;
        for cue in &cues {
            if !total.contains(&cue.range) {
                return Err(ToolError::Input(format!(
                    "narration cue '{}' ({}..{} ms) exceeds brief duration {} ms",
                    cue.text, cue.range.start_ms, cue.range.end_ms, brief.duration_ms
                )));
            }
        }
        for (i, a) in cues.iter().enumerate() {
            for b in &cues[i + 1..] {
                if a.range.overlaps(&b.range) {
                    return Err(ToolError::Input(format!(
                        "narration cues '{}' and '{}' overlap",
                        a.text, b.text
                    )));
                }
            }
        }
        self.narration = cues;
        self.state = ProjectState::Scripted;
        Ok(())
    }

    /// Scenes must cover the brief duration exactly (no gaps, no overlap).
    pub fn build_scenes(&mut self, scenes: Vec<Scene>) -> Result<()> {
        self.require(ProjectState::Scripted, "build scenes")?;
        let brief = self.brief.as_ref().unwrap();
        let mut covered: u64 = 0;
        for scene in &scenes {
            if scene.duration_ms == 0 {
                return Err(ToolError::Input("scene with zero duration".into()));
            }
            covered += scene.duration_ms;
        }
        if covered != brief.duration_ms {
            return Err(ToolError::Input(format!(
                "scenes cover {} ms but brief is {} ms",
                covered, brief.duration_ms
            )));
        }
        for scene in &scenes {
            scene.spec.validate()?;
        }
        self.scenes = scenes;
        self.state = ProjectState::ScenesBuilt;
        Ok(())
    }

    /// Voice-over sync: every narration cue must fall inside some scene.
    /// The audio file itself is caller-supplied; no TTS is run here.
    pub fn sync_voiceover(&mut self) -> Result<()> {
        self.require(ProjectState::ScenesBuilt, "sync the voice-over")?;
        let brief = self.brief.as_ref().unwrap();
        let mut offset: u64 = 0;
        let mut scene_ranges: Vec<TimeRangeMs> = Vec::new();
        for scene in &self.scenes {
            scene_ranges.push(TimeRangeMs::new(offset, offset + scene.duration_ms)?);
            offset += scene.duration_ms;
        }
        let _ = brief;
        for cue in &self.narration {
            if !scene_ranges.iter().any(|r| r.contains(&cue.range)) {
                return Err(ToolError::Input(format!(
                    "narration cue '{}' ({}..{} ms) crosses a scene boundary",
                    cue.text, cue.range.start_ms, cue.range.end_ms
                )));
            }
        }
        self.state = ProjectState::VoiceoverSynced;
        Ok(())
    }

    /// Frame check: the caller supplies measured frame counts; the check
    /// passes only if every scene produced exactly its expected frames.
    /// No measurement means NotMeasured, never a fake pass.
    pub fn frame_check(&mut self, measured: &[u64]) -> Result<FrameCheck> {
        self.require(ProjectState::VoiceoverSynced, "check frames")?;
        let brief = self.brief.as_ref().unwrap();
        let expected: Vec<u64> = self.scenes.iter().map(|s| s.frames(brief.fps)).collect();
        if measured.len() != expected.len() {
            return Err(ToolError::NotMeasured(format!(
                "frame counts for {} of {} scenes supplied",
                measured.len(),
                expected.len()
            )));
        }
        let check = FrameCheck::from_counts(&expected, measured);
        if check.verified() {
            self.state = ProjectState::FrameChecked;
        }
        Ok(check)
    }

    /// Build the export plan (frames → FFmpeg MP4). The plan is real;
    /// the actual render is refused here — the Motion Canvas runtime is
    /// not installed in this environment.
    pub fn render_plan(&mut self) -> Result<ExportPlan> {
        self.require(ProjectState::FrameChecked, "plan the render")?;
        let brief = self.brief.as_ref().unwrap();
        let plan = ExportPlan::new(brief, self.scenes.len())?;
        self.export_plan = Some(plan.clone());
        self.state = ProjectState::Rendered;
        Ok(plan)
    }

    /// Deliver only after a passing review (bar 8/10, max 3 rounds).
    pub fn deliver(&mut self, scores: &[u8]) -> Result<()> {
        self.require(ProjectState::Rendered, "deliver the project")?;
        if !self.review.passed(scores) {
            self.review.next_round()?;
            return Err(ToolError::Input(format!(
                "review failed: scores {:?} below bar {} (round {})",
                scores, self.review.bar, self.review.rounds
            )));
        }
        self.state = ProjectState::Delivered;
        Ok(())
    }
}

impl Default for ExplainerProject {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::super::scene::seekable_spec;
    use super::*;

    fn brief() -> Brief {
        Brief::new("How Ali Studio works", "new users", 4000, 30, 1920, 1080).unwrap()
    }

    fn two_scenes() -> Vec<Scene> {
        let mut a = Scene::new("intro", 2000, seekable_spec(1920, 1080).unwrap()).unwrap();
        a.add_step(
            Step::new(
                "fade in title",
                0,
                1000,
                StepKind::Tween { from: 0.0, to: 1.0 },
            )
            .unwrap(),
        )
        .unwrap();
        a.add_step(Step::new("hold", 1000, 2000, StepKind::Wait).unwrap())
            .unwrap();
        let mut b = Scene::new("demo", 2000, seekable_spec(1920, 1080).unwrap()).unwrap();
        b.add_step(
            Step::new(
                "slide in",
                0,
                2000,
                StepKind::Tween {
                    from: -100.0,
                    to: 0.0,
                },
            )
            .unwrap(),
        )
        .unwrap();
        vec![a, b]
    }

    fn scripted_project() -> ExplainerProject {
        let mut p = ExplainerProject::new();
        p.brief(brief()).unwrap();
        p.script(vec![
            NarrationCue::new("Welcome.", 0, 1500).unwrap(),
            NarrationCue::new("This is the demo.", 2000, 3500).unwrap(),
        ])
        .unwrap();
        p
    }

    #[test]
    fn state_order_is_enforced() {
        let mut p = ExplainerProject::new();
        assert!(p.script(vec![]).is_err());
        p.brief(brief()).unwrap();
        assert_eq!(p.state, ProjectState::Briefed);
    }

    #[test]
    fn bad_brief_is_refused() {
        assert!(Brief::new("", "x", 1000, 30, 1920, 1080).is_err());
        assert!(Brief::new("t", "x", 0, 30, 1920, 1080).is_err());
        assert!(Brief::new("t", "x", 1000, 29, 1920, 1080).is_err());
    }

    #[test]
    fn overlapping_narration_is_refused() {
        let mut p = ExplainerProject::new();
        p.brief(brief()).unwrap();
        let r = p.script(vec![
            NarrationCue::new("one", 0, 2000).unwrap(),
            NarrationCue::new("two", 1500, 3000).unwrap(),
        ]);
        assert!(r.is_err());
    }

    #[test]
    fn scenes_must_cover_brief_exactly() {
        let mut p = scripted_project();
        let mut short = Scene::new("only", 1000, seekable_spec(1920, 1080).unwrap()).unwrap();
        short
            .add_step(Step::new("w", 0, 1000, StepKind::Wait).unwrap())
            .unwrap();
        assert!(p.build_scenes(vec![short]).is_err());
        p.build_scenes(two_scenes()).unwrap();
        assert_eq!(p.state, ProjectState::ScenesBuilt);
    }

    #[test]
    fn overlapping_steps_are_refused() {
        let mut s = Scene::new("x", 2000, seekable_spec(1920, 1080).unwrap()).unwrap();
        s.add_step(Step::new("a", 0, 1500, StepKind::Wait).unwrap())
            .unwrap();
        assert!(s
            .add_step(Step::new("b", 1000, 2000, StepKind::Wait).unwrap())
            .is_err());
    }

    #[test]
    fn tween_value_is_deterministic() {
        let fps = Fps::new(30).unwrap();
        let step = Step::new("t", 0, 1000, StepKind::Tween { from: 0.0, to: 1.0 }).unwrap();
        assert_eq!(step.value_at_frame(0, fps), Some(0.0));
        assert_eq!(step.value_at_frame(15, fps), Some(0.5));
        assert_eq!(step.value_at_frame(30, fps), Some(1.0));
        assert_eq!(step.value_at_frame(31, fps), None);
        let wait = Step::new("w", 0, 1000, StepKind::Wait).unwrap();
        assert_eq!(wait.value_at_frame(15, fps), None);
    }

    #[test]
    fn voiceover_must_not_cross_scene_boundary() {
        let mut p = scripted_project();
        p.build_scenes(two_scenes()).unwrap();
        // Cue 1500..2500 would cross the 2000 ms scene boundary.
        let mut q = ExplainerProject::new();
        q.brief(brief()).unwrap();
        q.script(vec![NarrationCue::new("cross", 1500, 2500).unwrap()])
            .unwrap();
        q.build_scenes(two_scenes()).unwrap();
        assert!(q.sync_voiceover().is_err());
        p.sync_voiceover().unwrap();
        assert_eq!(p.state, ProjectState::VoiceoverSynced);
    }

    #[test]
    fn frame_check_needs_measured_counts() {
        let mut p = scripted_project();
        p.build_scenes(two_scenes()).unwrap();
        p.sync_voiceover().unwrap();
        assert!(p.frame_check(&[60]).is_err()); // 2 scenes, 1 count
        let check = p.frame_check(&[60, 60]).unwrap();
        assert!(check.verified());
        assert_eq!(p.state, ProjectState::FrameChecked);
        // Wrong count fails the check without advancing the state.
        let mut q = scripted_project();
        q.build_scenes(two_scenes()).unwrap();
        q.sync_voiceover().unwrap();
        let bad = q.frame_check(&[60, 59]).unwrap();
        assert!(!bad.verified());
        assert_eq!(q.state, ProjectState::VoiceoverSynced);
    }

    #[test]
    fn full_happy_path_delivers() {
        let mut p = scripted_project();
        p.build_scenes(two_scenes()).unwrap();
        p.sync_voiceover().unwrap();
        p.frame_check(&[60, 60]).unwrap();
        let plan = p.render_plan().unwrap();
        assert_eq!(plan.total_frames, 120);
        assert_eq!(plan.loudness_lufs, -14);
        p.deliver(&[9, 8]).unwrap();
        assert_eq!(p.state, ProjectState::Delivered);
    }

    #[test]
    fn low_review_score_blocks_delivery() {
        let mut p = scripted_project();
        p.build_scenes(two_scenes()).unwrap();
        p.sync_voiceover().unwrap();
        p.frame_check(&[60, 60]).unwrap();
        p.render_plan().unwrap();
        assert!(p.deliver(&[9, 5]).is_err());
        assert_eq!(p.state, ProjectState::Rendered);
    }
}
