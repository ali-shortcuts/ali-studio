//! Intention-driven editing: the FireRed-OpenStoryline shape.
//!
//! Flow: intention (theme/style/mood, in the user's words) -> media
//! understanding (caller-supplied analysis: scenes + speech) -> script
//! (caller-supplied narration lines laid on scene beats) -> edit plan
//! (clips + captions, mapped onto Ali Studio tools) -> review gate ->
//! render plan -> deliver.
//!
//! The LLM parts of the original (script generation from a theme,
//! visual/emotion understanding, few-shot style transfer) are refused
//! as `Unsupported` here: no LLM is called. The caller supplies the
//! narration text and the media analysis; this module only lays them out
//! deterministically and validates them.

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate, TimeRangeMs, Word};

/// What the user wants, in their own words. No LLM parses this here.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Intention {
    /// Theme of the video, e.g. "travel vlog".
    pub theme: String,
    /// Style, e.g. "humorous", "documentary", "product review".
    pub style: String,
    /// Mood, e.g. "restrained", "emotional".
    pub mood: String,
    /// Language of the narration, e.g. "fa", "en".
    pub language: String,
}

impl Intention {
    pub fn new(theme: &str, style: &str, mood: &str, language: &str) -> Result<Self> {
        if theme.trim().is_empty() {
            return Err(DriverError::Input(
                "intention theme must not be empty".into(),
            ));
        }
        if language.trim().is_empty() {
            return Err(DriverError::Input(
                "intention language must not be empty".into(),
            ));
        }
        Ok(Self {
            theme: theme.to_string(),
            style: style.to_string(),
            mood: mood.to_string(),
            language: language.to_string(),
        })
    }
}

/// Caller-supplied media understanding. In the original this comes from
/// the agent's visual/ASR analysis; here it is data the caller provides.
/// Absent analysis is never invented: methods return `NotMeasured`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MediaAnalysis {
    pub duration_ms: u64,
    pub scenes: Vec<TimeRangeMs>,
    pub words: Vec<Word>,
}

impl MediaAnalysis {
    pub fn new(duration_ms: u64, scenes: Vec<TimeRangeMs>, words: Vec<Word>) -> Result<Self> {
        for scene in &scenes {
            if scene.end_ms > duration_ms {
                return Err(DriverError::Input(format!(
                    "scene ends at {}ms but media is only {}ms",
                    scene.end_ms, duration_ms
                )));
            }
        }
        for word in &words {
            if word.end_ms > duration_ms {
                return Err(DriverError::Input(format!(
                    "word {:?} ends at {}ms but media is only {}ms",
                    word.text, word.end_ms, duration_ms
                )));
            }
        }
        Ok(Self {
            duration_ms,
            scenes,
            words,
        })
    }

    /// Speech density: fraction of the media covered by words.
    pub fn speech_density(&self) -> f64 {
        if self.duration_ms == 0 {
            return 0.0;
        }
        let spoken: u64 = self.words.iter().map(|w| w.end_ms - w.start_ms).sum();
        spoken as f64 / self.duration_ms as f64
    }
}

/// One narration line, placed on the timeline by the caller.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScriptLine {
    pub text: String,
    pub range: TimeRangeMs,
    /// Beat index: which scene this line belongs to.
    pub beat: usize,
}

impl ScriptLine {
    pub fn new(text: &str, range: TimeRangeMs, beat: usize) -> Result<Self> {
        if text.trim().is_empty() {
            return Err(DriverError::Input(
                "script line text must not be empty".into(),
            ));
        }
        Ok(Self {
            text: text.to_string(),
            range,
            beat,
        })
    }
}

/// The script: caller-supplied narration laid on scene beats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    pub lines: Vec<ScriptLine>,
}

impl Script {
    /// Build a script from caller-supplied lines, validated against the
    /// media analysis: every line must sit inside the media and inside
    /// its beat's scene (when scenes exist), and lines must not overlap.
    pub fn build(lines: Vec<ScriptLine>, analysis: &MediaAnalysis) -> Result<Self> {
        let mut sorted = lines.clone();
        sorted.sort_by_key(|l| l.range.start_ms);
        for (i, line) in sorted.iter().enumerate() {
            if line.range.end_ms > analysis.duration_ms {
                return Err(DriverError::Input(format!(
                    "script line {:?} ends past the media duration",
                    line.text
                )));
            }
            if let Some(scene) = analysis.scenes.get(line.beat) {
                if !scene.contains_ms(line.range.start_ms) {
                    return Err(DriverError::Input(format!(
                        "script line {:?} starts outside its beat scene",
                        line.text
                    )));
                }
            }
            if i > 0 && sorted[i - 1].range.overlaps(&line.range) {
                return Err(DriverError::Input(format!(
                    "script lines overlap at {:?}",
                    line.text
                )));
            }
        }
        Ok(Self { lines: sorted })
    }

    pub fn total_ms(&self) -> u64 {
        self.lines.iter().map(|l| l.range.duration_ms()).sum()
    }
}

/// One clip in the edit plan, referencing the source media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedClip {
    pub source_range: TimeRangeMs,
    pub caption: Option<String>,
}

/// The edit plan: clips + captions, ready for Ali Studio's cut/caption/
/// render tools. BGM and voiceover are NOT planned here: no music or
/// voice engine exists in Ali Studio yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditPlan {
    pub clips: Vec<PlannedClip>,
    /// Export preset name, e.g. "reels" (90 s), "shorts" (180 s).
    pub preset: String,
}

impl EditPlan {
    pub fn total_ms(&self) -> u64 {
        self.clips
            .iter()
            .map(|c| c.source_range.duration_ms())
            .sum()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectState {
    Idle,
    MediaLoaded,
    Understood,
    Scripted,
    Edited,
    Reviewed,
    Rendered,
    Delivered,
}

/// The intention-driven project, as a state machine. Steps never run
/// out of order.
#[derive(Debug)]
pub struct StorylineProject {
    pub intention: Intention,
    pub state: ProjectState,
    pub analysis: Option<MediaAnalysis>,
    pub script: Option<Script>,
    pub plan: Option<EditPlan>,
    pub gate: ReviewGate,
}

impl StorylineProject {
    pub fn new(intention: Intention) -> Self {
        Self {
            intention,
            state: ProjectState::Idle,
            analysis: None,
            script: None,
            plan: None,
            gate: ReviewGate::new(8, 3).unwrap(),
        }
    }

    fn require(&self, state: ProjectState, what: &str) -> Result<()> {
        if self.state != state {
            return Err(DriverError::Input(format!(
                "cannot {what} in state {:?} (needs {:?})",
                self.state, state
            )));
        }
        Ok(())
    }

    pub fn load_media(&mut self, duration_ms: u64) -> Result<()> {
        self.require(ProjectState::Idle, "load media")?;
        if duration_ms == 0 {
            return Err(DriverError::Input("media duration must be > 0".into()));
        }
        self.state = ProjectState::MediaLoaded;
        Ok(())
    }

    /// Media understanding. The caller supplies the analysis; the agent
    /// does not invent it. Without analysis this is `NotMeasured`.
    pub fn understand(&mut self, analysis: Option<MediaAnalysis>) -> Result<()> {
        self.require(ProjectState::MediaLoaded, "understand media")?;
        match analysis {
            Some(a) => {
                self.analysis = Some(a);
                self.state = ProjectState::Understood;
                Ok(())
            }
            None => Err(DriverError::NotMeasured(
                "no media analysis supplied: scene/speech understanding needs an analysis engine"
                    .into(),
            )),
        }
    }

    pub fn write_script(&mut self, lines: Vec<ScriptLine>) -> Result<()> {
        self.require(ProjectState::Understood, "write script")?;
        let analysis = self.analysis.as_ref().unwrap();
        let script = Script::build(lines, analysis)?;
        self.script = Some(script);
        self.state = ProjectState::Scripted;
        Ok(())
    }

    /// Build the edit plan from the script: one clip per script line,
    /// captioned with the line text. Maps onto Ali Studio cut + caption.
    pub fn build_edit(&mut self, preset: &str) -> Result<()> {
        self.require(ProjectState::Scripted, "build edit")?;
        let script = self.script.as_ref().unwrap();
        let clips = script
            .lines
            .iter()
            .map(|l| PlannedClip {
                source_range: l.range,
                caption: Some(l.text.clone()),
            })
            .collect();
        self.plan = Some(EditPlan {
            clips,
            preset: preset.to_string(),
        });
        self.state = ProjectState::Edited;
        Ok(())
    }

    pub fn review(&mut self, scores: Vec<u8>) -> Result<bool> {
        self.require(ProjectState::Edited, "review")?;
        let axis: Vec<AxisScore> = scores
            .iter()
            .enumerate()
            .map(|(i, s)| AxisScore::new(format!("axis {}", i + 1), *s))
            .collect::<Result<Vec<_>>>()?;
        self.gate.record_round(axis)?;
        let passed = self.gate.passed();
        if passed {
            self.state = ProjectState::Reviewed;
        }
        Ok(passed)
    }

    pub fn render(&mut self) -> Result<u64> {
        self.require(ProjectState::Reviewed, "render")?;
        let total = self.plan.as_ref().unwrap().total_ms();
        self.state = ProjectState::Rendered;
        Ok(total)
    }

    pub fn deliver(&mut self) -> Result<()> {
        self.require(ProjectState::Rendered, "deliver")?;
        self.state = ProjectState::Delivered;
        Ok(())
    }

    // --- Honest refusals: LLM / paid / generation parts, never called. ---

    /// Script generation from a theme needs an LLM. Refused.
    pub fn generate_script_llm(&self) -> Result<Script> {
        Err(DriverError::Unsupported(
            "LLM script generation: no language model is connected".into(),
        ))
    }

    /// Online media search/download needs a network fetch + licence
    /// review. Refused.
    pub fn search_media_online(&self, _query: &str) -> Result<Vec<String>> {
        Err(DriverError::Unsupported(
            "online media search: no network fetch in the engine; downloads need legal review first".into(),
        ))
    }

    /// AI transition generation uses third-party AIGC video services
    /// (high cost, unpredictable). Refused.
    pub fn ai_transition(&self, _description: &str) -> Result<TimeRangeMs> {
        Err(DriverError::Unsupported(
            "AI transition generation: third-party AIGC video service, high cost, not called"
                .into(),
        ))
    }

    /// Voiceover / BGM recommendation needs a voice/music engine. Refused.
    pub fn recommend_voice_and_music(&self) -> Result<(String, String)> {
        Err(DriverError::Unsupported(
            "voiceover and BGM recommendation: no voice or music engine in Ali Studio".into(),
        ))
    }

    /// Voice cloning is on the original's TODO list and needs a voice
    /// model. Refused.
    pub fn clone_voice(&self, _sample: &str) -> Result<String> {
        Err(DriverError::Unsupported(
            "voice cloning: no voice model in Ali Studio".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn intention() -> Intention {
        Intention::new("travel vlog", "humorous", "emotional", "fa").unwrap()
    }

    fn analysis() -> MediaAnalysis {
        MediaAnalysis::new(
            10_000,
            vec![
                TimeRangeMs::new(0, 5_000).unwrap(),
                TimeRangeMs::new(5_000, 10_000).unwrap(),
            ],
            vec![Word::new(500, 900, "hello").unwrap()],
        )
        .unwrap()
    }

    fn scripted() -> StorylineProject {
        let mut p = StorylineProject::new(intention());
        p.load_media(10_000).unwrap();
        p.understand(Some(analysis())).unwrap();
        p.write_script(vec![
            ScriptLine::new("first", TimeRangeMs::new(500, 2_000).unwrap(), 0).unwrap(),
            ScriptLine::new("second", TimeRangeMs::new(5_500, 8_000).unwrap(), 1).unwrap(),
        ])
        .unwrap();
        p
    }

    #[test]
    fn empty_theme_is_input_error() {
        assert!(Intention::new("", "x", "y", "fa").is_err());
    }

    #[test]
    fn understand_without_analysis_is_not_measured() {
        let mut p = StorylineProject::new(intention());
        p.load_media(10_000).unwrap();
        let err = p.understand(None).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn script_line_outside_beat_scene_is_refused() {
        let mut p = StorylineProject::new(intention());
        p.load_media(10_000).unwrap();
        p.understand(Some(analysis())).unwrap();
        let bad = p.write_script(vec![ScriptLine::new(
            "off",
            TimeRangeMs::new(6_000, 7_000).unwrap(),
            0,
        )
        .unwrap()]);
        assert!(bad.is_err());
    }

    #[test]
    fn full_flow_delivers() {
        let mut p = scripted();
        p.build_edit("shorts").unwrap();
        assert_eq!(p.plan.as_ref().unwrap().total_ms(), 4_000);
        assert!(!p.review(vec![7, 7]).unwrap());
        assert!(p.review(vec![9, 8]).unwrap());
        assert_eq!(p.render().unwrap(), 4_000);
        p.deliver().unwrap();
        assert_eq!(p.state, ProjectState::Delivered);
    }

    #[test]
    fn review_gate_blocks_after_three_rounds() {
        let mut p = scripted();
        p.build_edit("shorts").unwrap();
        for _ in 0..3 {
            assert!(!p.review(vec![5]).unwrap());
        }
        assert!(p.review(vec![9]).is_err());
    }

    #[test]
    fn llm_and_generation_parts_are_unsupported() {
        let p = StorylineProject::new(intention());
        assert_eq!(
            p.generate_script_llm().unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            p.search_media_online("cats").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            p.ai_transition("fade").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            p.recommend_voice_and_music().unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(p.clone_voice("x").unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn speech_density_is_computed() {
        assert!((analysis().speech_density() - 0.04).abs() < 1e-9);
    }

    #[test]
    fn out_of_order_step_is_refused() {
        let mut p = StorylineProject::new(intention());
        assert!(p.render().is_err());
    }
}
