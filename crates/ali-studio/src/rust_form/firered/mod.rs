//! FireRed-OpenStoryline wrapper (Agent X, round 6).
//!
//! Rust-form workflow shape only — NOT a port of FireRed-OpenStoryline's
//! code (Apache-2.0). Runs the full intention-driven flow end to end:
//! intention -> media understanding (caller-supplied analysis) -> script
//! -> edit plan -> review gate -> render plan -> deliver, plus the three
//! optional sections from the work-dir demo (rough cut, skill archive,
//! refine session), each of which runs only when the request carries it.
//! LLM script generation, visual/emotion understanding, few-shot style
//! transfer, online media search, AI transitions, voice/music
//! recommendation and voice cloning stay `Unsupported` — no model or
//! provider is connected here.

pub mod intention;
pub mod refine;
pub mod rough_cut;
pub mod skill_archive;

use crate::driver_common::DriverError;
use crate::rust_form::{Result, Word};
use intention::{Intention, MediaAnalysis, ScriptLine, StorylineProject};
use refine::{parse_intent, RefineOp, RefineSession};
use rough_cut::rough_cut;
use skill_archive::{EditStep, Skill, SkillArchive};

/// One storyline run. `analysis` is `None` only when the caller wants
/// the run to stop at `NotMeasured` on the understand step.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StorylineRequest {
    pub intention: Intention,
    pub source_duration_ms: u64,
    #[serde(default)]
    pub analysis: Option<MediaAnalysis>,
    pub script_lines: Vec<ScriptLine>,
    pub preset: String,
    pub review_scores: Vec<u8>,
    /// Optional rough cut over caller-supplied words (transcribe stays
    /// `Unsupported`: no Whisper/WhisperX weights).
    #[serde(default)]
    pub rough_cut_words: Option<Vec<Word>>,
    #[serde(default)]
    pub rough_cut_max_pause_ms: Option<u64>,
    /// Optional skill (name + steps) to save in an archive and apply.
    #[serde(default)]
    pub skill: Option<Skill>,
    /// Optional refine session: clip durations + ops (RefineOp values,
    /// or intent strings parsed by `parse_intent`).
    #[serde(default)]
    pub refine_clips_ms: Option<Vec<u64>>,
    #[serde(default)]
    pub refine_ops: Option<Vec<RefineOp>>,
    #[serde(default)]
    pub refine_intents: Option<Vec<String>>,
    #[serde(default)]
    pub overlay_text: Option<String>,

    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StorylineResult {
    pub state: String,
    pub total_ms: u64,
    pub review_passed: bool,
    #[serde(default)]
    pub rough_cut_kept_ms: Option<u64>,
    #[serde(default)]
    pub rough_cut_removed_fillers: Option<usize>,
    #[serde(default)]
    pub rough_cut_removed_repeats: Option<usize>,
    #[serde(default)]
    pub rough_cut_removed_pauses: Option<usize>,
    #[serde(default)]
    pub skill_applied_steps: Option<Vec<EditStep>>,
    #[serde(default)]
    pub refine_clips_ms: Option<Vec<u64>>,
    #[serde(default)]
    pub refine_log: Option<Vec<RefineOp>>,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_storyline(req: StorylineRequest) -> Result<StorylineResult> {
    // Re-validate the deserialised shapes through their constructors.
    let intention = Intention::new(
        &req.intention.theme,
        &req.intention.style,
        &req.intention.mood,
        &req.intention.language,
    )?;
    let analysis = match req.analysis {
        Some(a) => Some(MediaAnalysis::new(a.duration_ms, a.scenes, a.words)?),
        None => None,
    };
    let mut project = StorylineProject::new(intention);
    project.load_media(req.source_duration_ms)?;
    project.understand(analysis)?;
    project.write_script(req.script_lines.clone())?;
    project.build_edit(&req.preset)?;
    let review_passed = project.review(req.review_scores)?;
    let total_ms = project.render()?;
    project.deliver()?;

    // Optional sections, each only when the request carries it.
    let mut rough_cut_kept_ms = None;
    let mut rough_cut_removed_fillers = None;
    let mut rough_cut_removed_repeats = None;
    let mut rough_cut_removed_pauses = None;
    if let Some(words) = req.rough_cut_words {
        let max_pause_ms = req.rough_cut_max_pause_ms.ok_or_else(|| {
            DriverError::Input(
                "rough_cut_words supplied without rough_cut_max_pause_ms".to_string(),
            )
        })?;
        let cut = rough_cut(&words, req.source_duration_ms, max_pause_ms)?;
        rough_cut_kept_ms = Some(cut.kept_ms());
        rough_cut_removed_fillers = Some(cut.removed_fillers.len());
        rough_cut_removed_repeats = Some(cut.removed_repeats.len());
        rough_cut_removed_pauses = Some(cut.removed_pauses.len());
    }
    let mut skill_applied_steps = None;
    if let Some(skill) = req.skill {
        let skill = Skill::new(&skill.name, skill.steps)?;
        let name = skill.name.clone();
        let mut archive = SkillArchive::new();
        archive.save(skill)?;
        skill_applied_steps = Some(archive.get(&name)?.apply(req.source_duration_ms)?);
    }
    let mut refine_clips_ms = None;
    let mut refine_log = None;
    if let Some(clips_ms) = req.refine_clips_ms {
        let mut session = RefineSession::new(clips_ms)?;
        if let Some(ops) = req.refine_ops {
            for op in ops {
                session.apply(op)?;
            }
        }
        if let Some(intents) = req.refine_intents {
            for text in intents {
                let op = parse_intent(&text)?;
                session.apply(op)?;
            }
        }
        refine_clips_ms = Some(session.clips_ms.clone());
        refine_log = Some(session.log.clone());
    }

    // execute_real: render script-line ranges from caller media,
    // lines burned as cues, overlay on top; vertical for reel presets.
    let real_output = if req.execute_real {
        use crate::rust_form::real_render::*;
        let source = require_source(&req.source_path, "storyline")?;
        let src = source.to_string_lossy().to_string();
        let clips: Vec<RealClip> = req.script_lines.iter().map(|l| RealClip {
            source: src.clone(), start_ms: l.range.start_ms, end_ms: l.range.end_ms,
        }).collect();
        let mut offset = 0u64;
        let cues: Vec<CaptionCue> = req.script_lines.iter().map(|l| {
            let d = l.range.end_ms - l.range.start_ms;
            let cue = CaptionCue { start_ms: offset, end_ms: offset + d, text: l.text.clone() };
            offset += d; cue
        }).collect();
        let vertical = matches!(req.preset.as_str(), "reels" | "shorts" | "tiktok");
        let out = output_file(&req.output_path, &req.work_dir, "storyline.mp4")?;
        Some(render_clips(&clips, &cues, &RenderOpts { vertical,
            overlay_text: req.overlay_text.clone(), ..Default::default() },
            &out, "storyline")?)
    } else { None };
    Ok(StorylineResult {
        state: format!("{:?}", project.state),
        total_ms,
        review_passed,
        rough_cut_kept_ms,
        rough_cut_removed_fillers,
        rough_cut_removed_repeats,
        rough_cut_removed_pauses,
        skill_applied_steps,
        refine_clips_ms,
        refine_log,
        real_output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::{TimeRangeMs, Word};

    fn sample_request() -> StorylineRequest {
        StorylineRequest {
            intention: Intention::new("travel vlog", "humorous", "restrained", "en").unwrap(),
            source_duration_ms: 10_000,
            analysis: Some(
                MediaAnalysis::new(
                    10_000,
                    vec![TimeRangeMs::new(0, 10_000).unwrap()],
                    vec![Word::new(0, 1_000, "hello").unwrap()],
                )
                .unwrap(),
            ),
            script_lines: vec![
                ScriptLine::new("hello", TimeRangeMs::new(0, 1_000).unwrap(), 0).unwrap(),
            ],
            preset: "shorts".to_string(),
            review_scores: vec![9, 9, 8],
            rough_cut_words: Some(vec![
                Word::new(0, 500, "hello").unwrap(),
                {
                    let mut w = Word::new(500, 800, "um").unwrap();
                    w.is_filler = true;
                    w
                },
                Word::new(800, 1_500, "world").unwrap(),
            ]),
            rough_cut_max_pause_ms: Some(1_000),
            skill: Some(
                Skill::new(
                    "quick-cut",
                    vec![EditStep::SilenceTrim { max_pause_ms: 500 }],
                )
                .unwrap(),
            ),
            refine_clips_ms: Some(vec![2_000, 3_000]),
            refine_ops: Some(vec![RefineOp::SwapClips { a: 0, b: 1 }]),
            refine_intents: None, overlay_text: None, execute_real: false,
            source_path: None, output_path: None, work_dir: None,
        }
    }

    #[test]
    fn storyline_delivers_with_all_sections() {
        let r = run_storyline(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.total_ms, 1_000);
        assert!(r.review_passed);
        // The 300 ms gap between the kept words is under the 1,000 ms
        // pause threshold, so the rough cut bridges it: [0, 1500].
        assert_eq!(r.rough_cut_kept_ms, Some(1_500));
        assert_eq!(r.rough_cut_removed_fillers, Some(1));
        assert_eq!(r.refine_clips_ms, Some(vec![3_000, 2_000]));
        assert_eq!(r.skill_applied_steps.unwrap().len(), 1);
    }

    #[test]
    fn storyline_without_analysis_is_not_measured() {
        let mut req = sample_request();
        req.analysis = None;
        assert_eq!(run_storyline(req).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn storyline_llm_generation_stays_unsupported() {
        let p = StorylineProject::new(Intention::new("t", "s", "m", "en").unwrap());
        assert_eq!(
            p.generate_script_llm().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}
