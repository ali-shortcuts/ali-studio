//! The stickman director workflow as a Rust state machine.
//!
//! Code Engine (B): Idle -> Briefed -> Scripted -> Storyboarded ->
//! Approved -> Sampled -> Rendered -> Reviewed -> Delivered.
//! Model Engine (A): Idle -> Briefed -> Scripted -> Storyboarded ->
//! Approved -> Prompted (prompt delivery is a complete stopping point).
//!
//! Rules enforced here, from the README + SKILL.md:
//! - The 3-second hook: the first script line must be the hook and start
//!   at 0 ms (README Q5: visual storytelling psychology).
//! - The storyboard must tile the timeline exactly: scenes ordered,
//!   contiguous, covering [0, duration_ms) with no gaps or overlaps.
//! - Code Engine: a 20 s opening sample with audio must be approved before
//!   the full render (README step B).
//! - Review gate: bar 8/10 on every axis, max 3 rounds (same gate as the
//!   other Ali Studio Rust-form modules).
//! - Voiceover, image generation, video-model clip generation, and the
//!   bundled SFX/music library are refused as Unsupported — no TTS engine,
//!   no image model, no video-model credits, and the library was never
//!   vendored here, so it must never be claimed as available.

use super::render::{AspectRatio, FrameCheck, RenderPlan};
use super::styles::{Engine, StyleId};
use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs};

/// Review bar: every axis must score >= 8/10; at most 3 rounds.
pub const REVIEW_BAR: u8 = 8;
pub const MAX_REVIEW_ROUNDS: u8 = 3;
/// Code Engine sample length: the opening 20 seconds, with audio.
pub const SAMPLE_MS: u64 = 20_000;
/// Ali Studio verify tolerances.
pub const DURATION_TOLERANCE_MS: u64 = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Idle,
    Briefed,
    Scripted,
    Storyboarded,
    Approved,
    Sampled,
    Rendered,
    Reviewed,
    Delivered,
    Prompted,
}

/// What the user asks for. Voiceover/captions/SFX are flags of intent;
/// the engines that produce them are separate and may refuse.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Brief {
    pub topic: String,
    pub style: StyleId,
    pub aspect: AspectRatio,
    pub duration_ms: u64,
    pub fps: u32,
    pub voiceover: bool,
    pub captions: bool,
    pub sfx: bool,
}

/// One narration line. The first line must be the 3-second hook.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScriptLine {
    pub text: String,
    pub range: TimeRangeMs,
    pub is_hook: bool,
}

impl ScriptLine {
    pub fn new(text: &str, start_ms: u64, end_ms: u64, is_hook: bool) -> Result<Self> {
        Ok(Self {
            text: text.to_string(),
            range: TimeRangeMs::new(start_ms, end_ms)?,
            is_hook,
        })
    }
}

/// One storyboard scene. For Model Engine the `prompt` is the standalone
/// video-generation prompt; for Code Engine the `asset_plan` is the layered
/// asset + animation plan (Lane A scene spec).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Scene {
    pub index: usize,
    pub range: TimeRangeMs,
    pub prompt: String,
    pub asset_plan: String,
}

impl Scene {
    pub fn new(index: usize, start_ms: u64, end_ms: u64, prompt: &str, asset_plan: &str) -> Result<Self> {
        Ok(Self {
            index,
            range: TimeRangeMs::new(start_ms, end_ms)?,
            prompt: prompt.to_string(),
            asset_plan: asset_plan.to_string(),
        })
    }
}

/// Per-axis review scores, 0..=10 each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AxisScores {
    pub hook: u8,
    pub metaphor: u8,
    pub pacing: u8,
    pub captions: u8,
    pub sound: u8,
}

impl AxisScores {
    pub fn passed(&self) -> bool {
        [self.hook, self.metaphor, self.pacing, self.captions, self.sound]
            .iter()
            .all(|s| *s >= REVIEW_BAR)
    }
}

/// Caller-supplied measurements for the final verify. Every field is
/// optional; a missing one is `NotMeasured`, never a fake pass.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Measured {
    pub duration_ms: Option<u64>,
    pub frames: Option<u64>,
    pub loudness_lufs: Option<f64>,
    pub peak_db: Option<f64>,
    pub caption_words: Option<u64>,
}

/// One verify check result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckItem {
    pub name: String,
    pub passed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerifyReport {
    pub checks: Vec<CheckItem>,
}

impl VerifyReport {
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|c| c.passed)
    }

    pub fn failures(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| !c.passed)
            .map(|c| c.name.clone())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    pub style: StyleId,
    pub aspect: AspectRatio,
    pub duration_ms: u64,
    pub frames: u64,
    pub verify: VerifyReport,
}

/// The Thumbnail & Publishing Kit (README §Thumbnail & Publishing Kit).
/// Titles, description, tags and the pinned question are caller-supplied
/// text — never invented by this module. The thumbnail *image* needs an
/// image tool, so it stays `Unsupported`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishingKit {
    pub titles: Vec<String>,
    pub description: String,
    pub tags: Vec<String>,
    pub pinned_question: String,
    pub checklist: Vec<CheckItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChecklistInput {
    pub mobile_safe: bool,
    pub contrast_ok: bool,
    pub accuracy_ok: bool,
    pub rights_reviewed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StickmanProject {
    pub stage: Stage,
    pub brief: Option<Brief>,
    pub script: Vec<ScriptLine>,
    pub scenes: Vec<Scene>,
    pub review_rounds: u8,
    pub sample_approved: bool,
    pub review_passed: bool,
}

impl StickmanProject {
    pub fn new() -> Self {
        Self {
            stage: Stage::Idle,
            brief: None,
            script: Vec::new(),
            scenes: Vec::new(),
            review_rounds: 0,
            sample_approved: false,
            review_passed: false,
        }
    }

    fn require_stage(&self, stage: Stage, action: &str) -> Result<()> {
        if self.stage != stage {
            return Err(DriverError::Input(format!(
                "cannot {action} in stage {:?} (needs {stage:?})",
                self.stage
            )));
        }
        Ok(())
    }

    pub fn brief(&mut self, brief: Brief) -> Result<()> {
        self.require_stage(Stage::Idle, "brief")?;
        if brief.topic.trim().is_empty() {
            return Err(DriverError::Input("topic must not be empty".to_string()));
        }
        if brief.duration_ms == 0 {
            return Err(DriverError::Input(
                "duration must be > 0 ms".to_string(),
            ));
        }
        if !matches!(brief.fps, 24 | 25 | 30 | 60) {
            return Err(DriverError::Input(format!(
                "unsupported fps {} (24, 25, 30, 60)",
                brief.fps
            )));
        }
        self.brief = Some(brief);
        self.stage = Stage::Briefed;
        Ok(())
    }

    /// Script with the 3-second hook first: line 0 must start at 0 ms and
    /// be flagged as the hook; lines must be ordered and non-overlapping.
    pub fn script(&mut self, lines: Vec<ScriptLine>) -> Result<()> {
        self.require_stage(Stage::Briefed, "script")?;
        if lines.is_empty() {
            return Err(DriverError::Input("script must not be empty".to_string()));
        }
        if !lines[0].is_hook || lines[0].range.start_ms != 0 {
            return Err(DriverError::Input(
                "first script line must be the 3-second hook starting at 0 ms".to_string(),
            ));
        }
        for pair in lines.windows(2) {
            if pair[0].range.end_ms > pair[1].range.start_ms {
                return Err(DriverError::Input(format!(
                    "script lines overlap: {:?} and {:?}",
                    pair[0].range, pair[1].range
                )));
            }
        }
        self.script = lines;
        self.stage = Stage::Scripted;
        Ok(())
    }

    /// Storyboard must tile the timeline exactly: scenes ordered,
    /// contiguous, covering [0, duration_ms). Allowed from Scripted (first
    /// board) and from Storyboarded (re-board after a failed review).
    pub fn storyboard(&mut self, scenes: Vec<Scene>) -> Result<()> {
        if !matches!(self.stage, Stage::Scripted | Stage::Storyboarded) {
            return Err(DriverError::Input(format!(
                "cannot storyboard in stage {:?} (needs Scripted or Storyboarded)",
                self.stage
            )));
        }
        let brief = self.brief.as_ref().unwrap();
        if scenes.is_empty() {
            return Err(DriverError::Input(
                "storyboard must not be empty".to_string(),
            ));
        }
        let mut cursor = 0u64;
        for (i, scene) in scenes.iter().enumerate() {
            if scene.index != i {
                return Err(DriverError::Input(format!(
                    "scene index {} out of order (expected {})",
                    scene.index, i
                )));
            }
            if scene.range.start_ms != cursor {
                return Err(DriverError::Input(format!(
                    "storyboard gap/overlap at scene {}: starts at {} ms, expected {} ms",
                    i, scene.range.start_ms, cursor
                )));
            }
            cursor = scene.range.end_ms;
        }
        if cursor != brief.duration_ms {
            return Err(DriverError::Input(format!(
                "storyboard covers {} ms but the brief is {} ms",
                cursor, brief.duration_ms
            )));
        }
        self.scenes = scenes;
        self.stage = Stage::Storyboarded;
        Ok(())
    }

    pub fn approve(&mut self) -> Result<()> {
        self.require_stage(Stage::Storyboarded, "approve")?;
        self.stage = Stage::Approved;
        Ok(())
    }

    /// Code Engine only: the opening 20 s sample with audio, approved
    /// before the full render. Model Engine has no local sample.
    pub fn sample_20s(&mut self) -> Result<RenderPlan> {
        self.require_stage(Stage::Approved, "sample")?;
        let brief = self.brief.as_ref().unwrap();
        if brief.style.engine() != Engine::Code {
            return Err(DriverError::Unsupported(
                "Model Engine has no local 20 s sample; it delivers prompts instead".to_string(),
            ));
        }
        let sample_ms = SAMPLE_MS.min(brief.duration_ms);
        let plan = RenderPlan::new(brief.aspect, sample_ms, brief.fps)?;
        self.sample_approved = true;
        self.stage = Stage::Sampled;
        Ok(plan)
    }

    /// Model Engine only: deliver one standalone video-generation prompt
    /// per scene. Prompt delivery is a complete stopping point (SKILL.md).
    pub fn deliver_prompts(&mut self) -> Result<Vec<String>> {
        self.require_stage(Stage::Approved, "deliver prompts")?;
        let brief = self.brief.as_ref().unwrap();
        if brief.style.engine() != Engine::Model {
            return Err(DriverError::Unsupported(
                "Code Engine renders locally; it does not deliver generation prompts".to_string(),
            ));
        }
        let prompts: Vec<String> = self
            .scenes
            .iter()
            .map(|s| {
                format!(
                    "Style {} ({}), {}: {}. Scene {} of {} ({}-{} ms).",
                    brief.style.id(),
                    brief.style.name(),
                    brief.aspect.label(),
                    s.prompt,
                    s.index + 1,
                    self.scenes.len(),
                    s.range.start_ms,
                    s.range.end_ms
                )
            })
            .collect();
        self.stage = Stage::Prompted;
        Ok(prompts)
    }

    /// Code Engine only, after the sample was approved: the full render
    /// plan (Lane A). Nothing is executed here.
    pub fn render_plan(&mut self) -> Result<RenderPlan> {
        self.require_stage(Stage::Sampled, "render")?;
        let brief = self.brief.as_ref().unwrap();
        let plan = RenderPlan::new(brief.aspect, brief.duration_ms, brief.fps)?;
        self.stage = Stage::Rendered;
        Ok(plan)
    }

    /// Review gate: bar 8/10 on every axis, max 3 rounds. A failed review
    /// sends the project back to the storyboard; after 3 failed rounds the
    /// project is cancelled.
    pub fn review(&mut self, scores: AxisScores) -> Result<bool> {
        self.require_stage(Stage::Rendered, "review")?;
        self.review_rounds += 1;
        if scores.passed() {
            self.review_passed = true;
            self.stage = Stage::Reviewed;
            return Ok(true);
        }
        if self.review_rounds >= MAX_REVIEW_ROUNDS {
            // DriverError::Cancelled is a unit variant (motion-design
            // precedent): the round count is in review_rounds.
            return Err(DriverError::Cancelled);
        }
        self.stage = Stage::Storyboarded;
        Ok(false)
    }

    /// Verify the finished render from caller-supplied measurements.
    /// Any missing measurement is `NotMeasured`, never a fake pass.
    pub fn verify(&self, measured: &Measured) -> Result<VerifyReport> {
        let brief = self.brief.as_ref().ok_or_else(|| {
            DriverError::Input("no brief; nothing to verify".to_string())
        })?;
        let plan = RenderPlan::new(brief.aspect, brief.duration_ms, brief.fps)?;
        let duration = measured.duration_ms.ok_or_else(|| {
            DriverError::NotMeasured("no measured duration supplied".to_string())
        })?;
        let frames = measured.frames.ok_or_else(|| {
            DriverError::NotMeasured("no measured frame count supplied".to_string())
        })?;
        let loudness = measured.loudness_lufs.ok_or_else(|| {
            DriverError::NotMeasured("no measured loudness supplied".to_string())
        })?;
        let peak = measured.peak_db.ok_or_else(|| {
            DriverError::NotMeasured("no measured true peak supplied".to_string())
        })?;
        let caption_words = measured.caption_words.ok_or_else(|| {
            DriverError::NotMeasured("no measured caption word count supplied".to_string())
        })?;
        let script_words: u64 = self
            .script
            .iter()
            .map(|l| l.text.split_whitespace().count() as u64)
            .sum();
        Ok(VerifyReport {
            checks: vec![
                CheckItem {
                    name: "duration".to_string(),
                    passed: duration.abs_diff(brief.duration_ms) <= DURATION_TOLERANCE_MS,
                },
                CheckItem {
                    name: "frames".to_string(),
                    passed: frames == plan.frames,
                },
                CheckItem {
                    name: "loudness".to_string(),
                    passed: (loudness - -14.0).abs() <= 0.5,
                },
                CheckItem {
                    name: "true_peak".to_string(),
                    passed: peak <= -1.0,
                },
                CheckItem {
                    name: "captions_cover_script".to_string(),
                    passed: caption_words >= script_words,
                },
            ],
        })
    }

    pub fn deliver(&mut self, measured: &Measured) -> Result<Delivery> {
        self.require_stage(Stage::Reviewed, "deliver")?;
        let report = self.verify(measured)?;
        if !report.passed() {
            return Err(DriverError::Input(format!(
                "verify failed: {}",
                report.failures().join(", ")
            )));
        }
        let brief = self.brief.as_ref().unwrap();
        let plan = RenderPlan::new(brief.aspect, brief.duration_ms, brief.fps)?;
        self.stage = Stage::Delivered;
        Ok(Delivery {
            style: brief.style,
            aspect: brief.aspect,
            duration_ms: brief.duration_ms,
            frames: plan.frames,
            verify: report,
        })
    }

    /// Thumbnail & Publishing Kit, after delivery (or after prompt
    /// delivery for Model Engine). Exactly 5 title variants, caller
    /// supplied. The thumbnail image itself is refused (needs an image
    /// tool); the text pack is delivered.
    pub fn publishing_kit(
        &self,
        titles: Vec<String>,
        description: String,
        tags: Vec<String>,
        pinned_question: String,
        checklist: ChecklistInput,
    ) -> Result<PublishingKit> {
        if !matches!(self.stage, Stage::Delivered | Stage::Prompted) {
            return Err(DriverError::Input(format!(
                "publishing kit needs a delivered video or delivered prompts (stage {:?})",
                self.stage
            )));
        }
        if titles.len() != 5 {
            return Err(DriverError::Input(format!(
                "publishing kit needs exactly 5 title variants, got {}",
                titles.len()
            )));
        }
        if titles.iter().any(|t| t.trim().is_empty()) {
            return Err(DriverError::Input(
                "title variants must not be empty".to_string(),
            ));
        }
        if pinned_question.trim().is_empty() {
            return Err(DriverError::Input(
                "pinned comment question must not be empty".to_string(),
            ));
        }
        Ok(PublishingKit {
            titles,
            description,
            tags,
            pinned_question,
            checklist: vec![
                CheckItem {
                    name: "mobile_safe_zones".to_string(),
                    passed: checklist.mobile_safe,
                },
                CheckItem {
                    name: "contrast".to_string(),
                    passed: checklist.contrast_ok,
                },
                CheckItem {
                    name: "content_accuracy".to_string(),
                    passed: checklist.accuracy_ok,
                },
                CheckItem {
                    name: "media_rights_review".to_string(),
                    passed: checklist.rights_reviewed,
                },
            ],
        })
    }

    /// The thumbnail image needs an image-generation tool. Refused.
    pub fn thumbnail_image(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "thumbnail image needs an image-generation tool (none configured here)".to_string(),
        ))
    }

    /// Voiceover needs a TTS engine. Refused — never synthesised here.
    pub fn voiceover(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "voiceover needs a TTS engine (none configured here)".to_string(),
        ))
    }

    /// Code Engine asset images need an image-generation model. Refused.
    pub fn generate_image(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "asset images need an image-generation model (none configured here)".to_string(),
        ))
    }

    /// Model Engine clips need a video-generation model + credits. Refused.
    pub fn generate_clip(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "Model Engine clips need a video-generation model and credits (e.g. Google Flow)".to_string(),
        ))
    }

    /// The bundled SFX/music library was never vendored here. Refused.
    pub fn sfx_library(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "the B audio library (774 SFX, 31 tracks, 85 stingers) was not vendored here".to_string(),
        ))
    }

    /// FrameCheck helper for the current brief's render plan.
    pub fn frame_check(&self, measured_frames: Option<u64>) -> Result<FrameCheck> {
        let brief = self.brief.as_ref().ok_or_else(|| {
            DriverError::Input("no brief; nothing to check".to_string())
        })?;
        let plan = RenderPlan::new(brief.aspect, brief.duration_ms, brief.fps)?;
        Ok(FrameCheck {
            expected_frames: plan.frames,
            measured_frames,
        })
    }
}

impl Default for StickmanProject {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::render::AspectRatio;
    use super::super::styles::StyleId;

    fn brief_b1() -> Brief {
        Brief {
            topic: "Why do we procrastinate?".to_string(),
            style: StyleId::B1,
            aspect: AspectRatio::Landscape,
            duration_ms: 60_000,
            fps: 30,
            voiceover: true,
            captions: true,
            sfx: true,
        }
    }

    fn script_lines() -> Vec<ScriptLine> {
        vec![
            ScriptLine::new("Your brain is lying to you about the deadline.", 0, 3000, true)
                .unwrap(),
            ScriptLine::new("Procrastination is not laziness, it is fear.", 3000, 8000, false)
                .unwrap(),
        ]
    }

    fn scenes_3() -> Vec<Scene> {
        vec![
            Scene::new(0, 0, 20_000, "Hook scene: a shrinking deadline clock.", "clock asset, tick tween").unwrap(),
            Scene::new(1, 20_000, 40_000, "Fear scene: a stickman hiding from a task list.", "task-list asset, peek tween").unwrap(),
            Scene::new(2, 40_000, 60_000, "Payoff scene: one small step, then momentum.", "step asset, rise tween").unwrap(),
        ]
    }

    fn measured_ok() -> Measured {
        Measured {
            duration_ms: Some(60_000),
            frames: Some(1800),
            loudness_lufs: Some(-14.0),
            peak_db: Some(-1.0),
            caption_words: Some(20),
        }
    }

    fn code_project_to_approved() -> StickmanProject {
        let mut p = StickmanProject::new();
        p.brief(brief_b1()).unwrap();
        p.script(script_lines()).unwrap();
        p.storyboard(scenes_3()).unwrap();
        p.approve().unwrap();
        p
    }

    #[test]
    fn brief_validation() {
        let mut p = StickmanProject::new();
        let mut bad = brief_b1();
        bad.duration_ms = 0;
        assert!(p.brief(bad).is_err());
        let mut bad2 = brief_b1();
        bad2.fps = 29;
        assert!(p.brief(bad2).is_err());
        let mut bad3 = brief_b1();
        bad3.topic = "   ".to_string();
        assert!(p.brief(bad3).is_err());
        assert_eq!(p.stage, Stage::Idle);
    }

    #[test]
    fn hook_is_required_first_line() {
        let mut p = StickmanProject::new();
        p.brief(brief_b1()).unwrap();
        let no_hook = vec![ScriptLine::new("Just a line.", 0, 3000, false).unwrap()];
        assert!(p.script(no_hook).is_err());
        let late_hook = vec![ScriptLine::new("Hook.", 1000, 3000, true).unwrap()];
        assert!(p.script(late_hook).is_err());
        let overlap = vec![
            ScriptLine::new("Hook.", 0, 5000, true).unwrap(),
            ScriptLine::new("Next.", 4000, 8000, false).unwrap(),
        ];
        assert!(p.script(overlap).is_err());
        assert!(p.script(script_lines()).is_ok());
        assert_eq!(p.stage, Stage::Scripted);
    }

    #[test]
    fn storyboard_must_tile_exactly() {
        let mut p = StickmanProject::new();
        p.brief(brief_b1()).unwrap();
        p.script(script_lines()).unwrap();
        let gap = vec![
            Scene::new(0, 0, 20_000, "a", "a").unwrap(),
            Scene::new(1, 30_000, 60_000, "b", "b").unwrap(),
        ];
        assert!(p.storyboard(gap).is_err());
        let short = vec![Scene::new(0, 0, 30_000, "a", "a").unwrap()];
        assert!(p.storyboard(short).is_err());
        assert!(p.storyboard(scenes_3()).is_ok());
        assert_eq!(p.stage, Stage::Storyboarded);
    }

    #[test]
    fn code_engine_full_flow() {
        let mut p = code_project_to_approved();
        let sample = p.sample_20s().unwrap();
        assert_eq!(sample.duration_ms, 20_000);
        assert_eq!(sample.frames, 600);
        assert_eq!(p.stage, Stage::Sampled);
        let plan = p.render_plan().unwrap();
        assert_eq!(plan.frames, 1800);
        assert_eq!(plan.duration_ms, 60_000);
        assert_eq!(p.stage, Stage::Rendered);
        let passed = p
            .review(AxisScores {
                hook: 9,
                metaphor: 8,
                pacing: 9,
                captions: 8,
                sound: 8,
            })
            .unwrap();
        assert!(passed);
        let delivery = p.deliver(&measured_ok()).unwrap();
        assert_eq!(delivery.frames, 1800);
        assert!(delivery.verify.passed());
        assert_eq!(p.stage, Stage::Delivered);
    }

    #[test]
    fn render_before_sample_is_refused() {
        let mut p = code_project_to_approved();
        assert!(p.render_plan().is_err());
    }

    #[test]
    fn review_failure_goes_back_and_third_fails() {
        let mut p = code_project_to_approved();
        p.sample_20s().unwrap();
        p.render_plan().unwrap();
        let low = AxisScores {
            hook: 5,
            metaphor: 8,
            pacing: 8,
            captions: 8,
            sound: 8,
        };
        assert_eq!(p.review(low).unwrap(), false);
        assert_eq!(p.stage, Stage::Storyboarded);
        // Rebuild: storyboard -> approve -> sample -> render -> review x2 more.
        p.storyboard(scenes_3()).unwrap();
        p.approve().unwrap();
        p.sample_20s().unwrap();
        p.render_plan().unwrap();
        assert_eq!(p.review(low).unwrap(), false);
        p.storyboard(scenes_3()).unwrap();
        p.approve().unwrap();
        p.sample_20s().unwrap();
        p.render_plan().unwrap();
        assert!(matches!(
            p.review(low),
            Err(DriverError::Cancelled)
        ));
    }

    #[test]
    fn model_engine_delivers_prompts_and_stops() {
        let mut p = StickmanProject::new();
        let mut b = brief_b1();
        b.style = StyleId::A3;
        p.brief(b).unwrap();
        p.script(script_lines()).unwrap();
        p.storyboard(scenes_3()).unwrap();
        p.approve().unwrap();
        assert!(p.sample_20s().is_err());
        let prompts = p.deliver_prompts().unwrap();
        assert_eq!(prompts.len(), 3);
        assert!(prompts[0].contains("A3"));
        assert!(prompts[0].contains("Prehistoric Cave"));
        assert_eq!(p.stage, Stage::Prompted);
        // Code Engine never delivers prompts.
        let mut q = code_project_to_approved();
        assert!(matches!(
            q.deliver_prompts(),
            Err(DriverError::Unsupported(_))
        ));
    }

    #[test]
    fn verify_never_fakes_a_pass() {
        let mut p = code_project_to_approved();
        p.sample_20s().unwrap();
        p.render_plan().unwrap();
        p.review(AxisScores {
            hook: 9,
            metaphor: 9,
            pacing: 9,
            captions: 9,
            sound: 9,
        })
        .unwrap();
        let mut m = measured_ok();
        m.frames = None;
        assert!(matches!(
            p.verify(&m),
            Err(DriverError::NotMeasured(_))
        ));
        let mut m2 = measured_ok();
        m2.frames = Some(1799);
        let report = p.verify(&m2).unwrap();
        assert!(!report.passed());
        assert!(report.failures().contains(&"frames".to_string()));
        assert!(p.deliver(&m2).is_err());
    }

    #[test]
    fn paid_and_missing_engines_are_refused() {
        let p = StickmanProject::new();
        assert!(matches!(p.voiceover(), Err(DriverError::Unsupported(_))));
        assert!(matches!(
            p.generate_image(),
            Err(DriverError::Unsupported(_))
        ));
        assert!(matches!(
            p.generate_clip(),
            Err(DriverError::Unsupported(_))
        ));
        assert!(matches!(
            p.sfx_library(),
            Err(DriverError::Unsupported(_))
        ));
        assert!(matches!(
            p.thumbnail_image(),
            Err(DriverError::Unsupported(_))
        ));
    }

    #[test]
    fn publishing_kit_needs_five_titles_and_delivery() {
        let mut p = code_project_to_approved();
        let kit_args = (
            vec!["t1".to_string()],
            "desc".to_string(),
            vec!["tag".to_string()],
            "What do you think?".to_string(),
            ChecklistInput {
                mobile_safe: true,
                contrast_ok: true,
                accuracy_ok: true,
                rights_reviewed: false,
            },
        );
        assert!(p
            .publishing_kit(
                kit_args.0.clone(),
                kit_args.1.clone(),
                kit_args.2.clone(),
                kit_args.3.clone(),
                kit_args.4
            )
            .is_err());
        p.sample_20s().unwrap();
        p.render_plan().unwrap();
        p.review(AxisScores {
            hook: 9,
            metaphor: 9,
            pacing: 9,
            captions: 9,
            sound: 9,
        })
        .unwrap();
        p.deliver(&measured_ok()).unwrap();
        let titles = vec![
            "Why Your Brain Lies About Deadlines".to_string(),
            "Procrastination Is Not Laziness".to_string(),
            "The 3-Second Trick to Start Anything".to_string(),
            "Stop Waiting, Start Small".to_string(),
            "Your Deadline Is Lying to You".to_string(),
        ];
        let kit = p
            .publishing_kit(
                titles,
                "A stickman explainer about procrastination.".to_string(),
                vec!["procrastination".to_string(), "psychology".to_string()],
                "What task are you avoiding right now?".to_string(),
                ChecklistInput {
                    mobile_safe: true,
                    contrast_ok: true,
                    accuracy_ok: true,
                    rights_reviewed: false,
                },
            )
            .unwrap();
        assert_eq!(kit.titles.len(), 5);
        assert_eq!(kit.checklist.len(), 4);
        let rights = kit
            .checklist
            .iter()
            .find(|c| c.name == "media_rights_review")
            .unwrap();
        assert!(!rights.passed);
    }

    #[test]
    fn frame_check_uses_plan_frames() {
        let p = code_project_to_approved();
        let check = p.frame_check(Some(1800)).unwrap();
        assert_eq!(check.verified().unwrap(), true);
        let missing = p.frame_check(None).unwrap();
        assert!(matches!(
            missing.verified(),
            Err(DriverError::NotMeasured(_))
        ));
    }
}
