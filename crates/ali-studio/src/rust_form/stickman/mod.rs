//! stickman-video-director wrapper (Agent AA, round 8).
//!
//! Rust-form workflow shape only — NOT a port of the repo's code
//! (kaomei/stickman-video-director, MIT). Built from the public README
//! and SKILL.md read as page text; the repo itself was never cloned,
//! run, or installed here.
//!
//! DEDUP at merge: the work dir's own `StickmanError` (7 kinds),
//! `TimeRangeMs` and `Word` were dropped for the crate's single
//! `driver_common::DriverError` and the shared `rust_form::TimeRangeMs`
//! / `rust_form::Word` (the shared `Word` already carries `is_filler`,
//! added by Agent T for yap). `StickmanError::Cancelled` carried a
//! message; `DriverError::Cancelled` is a unit variant (motion-design
//! precedent) — the review round count is in `review_rounds`.
//!
//! Workflow: brief -> script (3-second hook first) -> storyboard
//! (scenes tile the timeline exactly) -> approve -> Code Engine: 20 s
//! sample with audio, approve, render locally (Lane A) -> review (bar
//! 8/10 on every axis, max 3 rounds) -> deliver -> optional Thumbnail
//! & Publishing Kit. Model Engine: approve -> deliver standalone
//! per-scene prompts (a complete stopping point); clip generation
//! itself is a paid video-model call and is refused `Unsupported`.
//! Voiceover, image generation, the bundled SFX/music library and the
//! thumbnail image are refused `Unsupported` — no TTS engine, no image
//! model, no video-model credits, and the library was never vendored.

pub mod project;
pub mod render;
pub mod styles;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use project::{AxisScores, Brief, ChecklistInput, Measured, Scene, ScriptLine, StickmanProject};
use render::{AspectRatio, RenderPlan};
use styles::{Engine, StyleId};

/// Caller-supplied publishing kit text (never invented by this module).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PublishingInput {
    /// Exactly 5 title variants.
    pub titles: Vec<String>,
    pub description: String,
    pub tags: Vec<String>,
    pub pinned_question: String,
    pub checklist: ChecklistInput,
}

/// One stickman run.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StickmanRequest {
    pub topic: String,
    /// Style id: "A1"–"A9" (Model Engine) or "B1"–"B9" (Code Engine).
    /// "B10" is not released and is refused.
    pub style: String,
    /// "16:9" | "landscape" | "9:16" | "portrait".
    pub aspect: String,
    pub duration_ms: u64,
    pub fps: u32,
    #[serde(default)]
    pub voiceover: bool,
    #[serde(default)]
    pub captions: bool,
    #[serde(default)]
    pub sfx: bool,
    /// Script lines; the first must be the 3-second hook at 0 ms.
    pub script: Vec<ScriptLine>,
    /// Storyboard scenes; must tile [0, duration_ms) exactly.
    pub scenes: Vec<Scene>,
    /// Review scores (hook / metaphor / pacing / captions / sound).
    pub review: AxisScores,
    /// Caller-measured verify values for delivery (Code Engine only).
    pub measured: Measured,
    /// Optional Thumbnail & Publishing Kit (after delivery / prompts).
    #[serde(default)]
    pub publishing: Option<PublishingInput>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StickmanResult {
    pub state: String,
    pub engine: String,
    pub style: String,
    pub aspect: String,
    /// Code Engine sample plan (20 s opening, Lane A).
    #[serde(default)]
    pub sample_frames: Option<u64>,
    /// Code Engine full render plan.
    #[serde(default)]
    pub frames: Option<u64>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// Model Engine: one standalone prompt per scene.
    #[serde(default)]
    pub prompts: Option<Vec<String>>,
    /// Code Engine: verify passed on caller-supplied measurements.
    #[serde(default)]
    pub verify_passed: Option<bool>,
    #[serde(default)]
    pub verify_failures: Option<Vec<String>>,
    /// Publishing kit titles, when requested.
    #[serde(default)]
    pub kit_titles: Option<Vec<String>>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_stickman(req: StickmanRequest) -> Result<StickmanResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    // Model Engine styles (A*) deliver generation prompts:
    // execute_real is refused there; Code Engine (B*) renders
    // caller frames/clips for real.
    crate::rust_form::real_render::refuse_blocked(
        "stickman",
        req.real.execute_real && req.style.starts_with('A'),
        "Model Engine style delivers generation prompts; only Code Engine styles render caller media")?;
    let real_output = req.real.execute("stickman")?;
    let style = StyleId::parse(&req.style)?;
    let aspect = AspectRatio::parse(&req.aspect)?;
    let brief = Brief {
        topic: req.topic,
        style,
        aspect,
        duration_ms: req.duration_ms,
        fps: req.fps,
        voiceover: req.voiceover,
        captions: req.captions,
        sfx: req.sfx,
    };
    let mut project = StickmanProject::new();
    project.brief(brief)?;
    project.script(req.script)?;
    project.storyboard(req.scenes)?;
    project.approve()?;
    let kit_titles = |project: &StickmanProject, publishing: Option<PublishingInput>| {
        publishing.map(|kit| {
            project
                .publishing_kit(
                    kit.titles,
                    kit.description,
                    kit.tags,
                    kit.pinned_question,
                    kit.checklist,
                )
                .map(|k| k.titles)
        })
        .transpose()
    };
    match style.engine() {
        Engine::Code => {
            let sample = project.sample_20s()?;
            let plan: RenderPlan = project.render_plan()?;
            let passed = project.review(req.review)?;
            if !passed {
                return Err(DriverError::Input(
                    "review failed: not every axis reached 8/10; project sent back to the storyboard".to_string(),
                ));
            }
            let delivery = project.deliver(&req.measured)?;
            let kit_titles = kit_titles(&project, req.publishing)?;
            Ok(StickmanResult {
            real_output: real_output.clone(),
                state: "Delivered".to_string(),
                engine: "code".to_string(),
                style: style.id().to_string(),
                aspect: aspect.label().to_string(),
                sample_frames: Some(sample.frames),
                frames: Some(plan.frames),
                duration_ms: Some(delivery.duration_ms),
                prompts: None,
                verify_passed: Some(delivery.verify.passed()),
                verify_failures: Some(delivery.verify.failures()),
                kit_titles,
            })
        }
        Engine::Model => {
            let prompts = project.deliver_prompts()?;
            let kit_titles = kit_titles(&project, req.publishing)?;
            Ok(StickmanResult {
            real_output: real_output.clone(),
                state: "Prompted".to_string(),
                engine: "model".to_string(),
                style: style.id().to_string(),
                aspect: aspect.label().to_string(),
                sample_frames: None,
                frames: None,
                duration_ms: Some(req.duration_ms),
                prompts: Some(prompts),
                verify_passed: None,
                verify_failures: None,
                kit_titles,
            })
        }
    }
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> StickmanRequest {
        StickmanRequest {
            real: Default::default(),
            topic: "Why do we procrastinate?".to_string(),
            style: "B1".to_string(),
            aspect: "16:9".to_string(),
            duration_ms: 60_000,
            fps: 30,
            voiceover: true,
            captions: true,
            sfx: true,
            script: vec![
                ScriptLine::new(
                    "Your brain is lying to you about the deadline.",
                    0,
                    3000,
                    true,
                )
                .unwrap(),
                ScriptLine::new(
                    "Procrastination is not laziness, it is fear.",
                    3000,
                    8000,
                    false,
                )
                .unwrap(),
            ],
            scenes: vec![
                Scene::new(
                    0,
                    0,
                    20_000,
                    "Hook scene: a shrinking deadline clock.",
                    "clock asset, tick tween",
                )
                .unwrap(),
                Scene::new(
                    1,
                    20_000,
                    40_000,
                    "Fear scene: a stickman hiding from a task list.",
                    "task-list asset, peek tween",
                )
                .unwrap(),
                Scene::new(
                    2,
                    40_000,
                    60_000,
                    "Payoff scene: one small step, then momentum.",
                    "step asset, rise tween",
                )
                .unwrap(),
            ],
            review: AxisScores {
                hook: 9,
                metaphor: 8,
                pacing: 9,
                captions: 8,
                sound: 8,
            },
            measured: Measured {
                duration_ms: Some(60_000),
                frames: Some(1800),
                loudness_lufs: Some(-14.0),
                peak_db: Some(-1.0),
                caption_words: Some(20),
            },
            publishing: None,
        }
    }

    #[test]
    fn stickman_code_engine_delivers() {
        let r = run_stickman(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.engine, "code");
        assert_eq!(r.sample_frames, Some(600));
        assert_eq!(r.frames, Some(1800));
        assert_eq!(r.verify_passed, Some(true));
    }

    #[test]
    fn stickman_model_engine_delivers_prompts() {
        let mut req = sample_request();
        req.style = "A3".to_string();
        let r = run_stickman(req).unwrap();
        assert_eq!(r.state, "Prompted");
        assert_eq!(r.engine, "model");
        assert_eq!(r.prompts.unwrap().len(), 3);
    }

    #[test]
    fn stickman_b10_is_refused() {
        let mut req = sample_request();
        req.style = "B10".to_string();
        assert_eq!(run_stickman(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn stickman_hook_rule_enforced() {
        let mut req = sample_request();
        req.script[0].is_hook = false;
        assert_eq!(run_stickman(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn stickman_publishing_kit_needs_five_titles() {
        let mut req = sample_request();
        req.publishing = Some(PublishingInput {
            titles: vec!["only one".to_string()],
            description: "desc".to_string(),
            tags: vec!["tag".to_string()],
            pinned_question: "What do you think?".to_string(),
            checklist: ChecklistInput {
                mobile_safe: true,
                contrast_ok: true,
                accuracy_ok: true,
                rights_reviewed: false,
            },
        });
        assert_eq!(run_stickman(req).unwrap_err().mcp_kind(), "input");
    }
}
