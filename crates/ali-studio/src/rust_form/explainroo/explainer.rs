//! Explainer-film state machine: the explainroo workflow shape in Rust.
//!
//! Briefed -> Scripted -> VoicePlanned -> ScenesBuilt -> Checked ->
//! StillsChecked -> Rendered -> Verified -> Delivered.
//!
//! The narration comes first because it sets the timing for everything
//! else. Each drawing appears on a spoken word (or a `[#marker]`). The
//! camera moves in on what the voice talks about when there is time and
//! pulls back at the end so the last frame shows the whole idea.
//!
//! Voice synthesis is refused as `Unsupported`: no Kokoro / ElevenLabs /
//! Cartesia engine exists here. The caller supplies narration audio or
//! word timings; nothing is invented.

pub use super::FrameCheck;
use super::{ExplainrooError, Language, Look, Pace, Result, SceneSpec, Size, WordTiming};
use crate::rust_form::{AxisScore, ReviewGate};

/// One line of the script: the words the voice says.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScriptLine {
    pub text: String,
    /// Optional `[#marker]` the scene can cue on.
    pub marker: Option<String>,
}

impl ScriptLine {
    pub fn new(text: impl Into<String>) -> Result<Self> {
        let text = text.into();
        if text.trim().is_empty() {
            return Err(ExplainrooError::Input("script line is empty".to_string()));
        }
        Ok(Self { text, marker: None })
    }

    pub fn with_marker(text: impl Into<String>, marker: impl Into<String>) -> Result<Self> {
        let mut line = Self::new(text)?;
        line.marker = Some(marker.into());
        Ok(line)
    }

    pub fn word_count(&self) -> usize {
        self.text.split_whitespace().count()
    }
}

/// The voice plan. Synthesis is never performed here.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct VoicePlan {
    pub language: Language,
    /// "kokoro" (free), "elevenlabs", "cartesia", or "recording".
    pub provider: String,
    /// Caller-supplied narration audio path, when the voice is a recording.
    pub narration_audio: Option<String>,
    /// Caller-supplied word timings (from Whisper / WhisperX).
    pub word_timings: Vec<WordTiming>,
}

impl VoicePlan {
    /// Plan a voice. Refuses paid providers without a key and refuses
    /// synthesis itself: there is no voice engine in this module.
    pub fn plan(language: Language, provider: &str) -> Result<Self> {
        match provider {
            "kokoro" => {
                if !language.free_voice_available() {
                    return Err(ExplainrooError::Unsupported(
                        "Kokoro has no German voice; use elevenlabs, cartesia or a recording"
                            .to_string(),
                    ));
                }
            }
            "elevenlabs" | "cartesia" => {
                return Err(ExplainrooError::Unsupported("paid voice provider: needs the owner's key and spend approval; never called here".to_string()));
            }
            "recording" => {}
            other => {
                return Err(ExplainrooError::Input(format!(
                    "unknown voice provider '{other}'"
                )))
            }
        }
        Ok(Self {
            language,
            provider: provider.to_string(),
            narration_audio: None,
            word_timings: Vec::new(),
        })
    }

    /// Synthesise the narration. Always refused: no voice engine.
    pub fn synthesise(&self) -> Result<()> {
        Err(ExplainrooError::Unsupported("voice synthesis: no Kokoro / ElevenLabs / Cartesia engine here; supply narration audio or word timings".to_string()))
    }

    pub fn with_narration_audio(mut self, path: impl Into<String>) -> Self {
        self.narration_audio = Some(path.into());
        self
    }

    pub fn with_word_timings(mut self, timings: Vec<WordTiming>) -> Self {
        self.word_timings = timings;
        self
    }

    /// Word timings are trustworthy only when measured as "word".
    pub fn has_word_timings(&self) -> bool {
        self.word_timings.iter().any(|w| w.timing == "word")
    }
}

/// One scene: a drawing tied to spoken words.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Scene {
    /// The words (or marker) this scene's drawings appear on.
    pub cue_word: String,
    pub spec: SceneSpec,
    /// Camera zooms to this cue while the voice talks about it.
    pub camera_zoom: bool,
}

impl Scene {
    pub fn new(cue_word: impl Into<String>, spec: SceneSpec) -> Result<Self> {
        spec.validate()?;
        Ok(Self {
            cue_word: cue_word.into(),
            spec,
            camera_zoom: true,
        })
    }
}

/// Camera plan: zoom in on the cue, pull back at the end.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CameraPlan {
    pub zoom_cues: Vec<String>,
    pub pull_back_at_end: bool,
}

impl CameraPlan {
    pub fn from_scenes(scenes: &[Scene]) -> Self {
        Self {
            zoom_cues: scenes
                .iter()
                .filter(|s| s.camera_zoom)
                .map(|s| s.cue_word.clone())
                .collect(),
            pull_back_at_end: true,
        }
    }
}

/// Layout check result. Without measured frames it is `NotMeasured`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LayoutCheck {
    pub text_cut_off: bool,
    pub text_overlap: bool,
    pub measured: bool,
}

impl LayoutCheck {
    pub fn unmeasured() -> Self {
        Self {
            text_cut_off: false,
            text_overlap: false,
            measured: false,
        }
    }

    pub fn measured(text_cut_off: bool, text_overlap: bool) -> Self {
        Self {
            text_cut_off,
            text_overlap,
            measured: true,
        }
    }

    pub fn passed(&self) -> Result<bool> {
        if !self.measured {
            return Err(ExplainrooError::NotMeasured(
                "layout check: no frames measured yet".to_string(),
            ));
        }
        Ok(!self.text_cut_off && !self.text_overlap)
    }
}

/// The render plan: what the Lane A driver + ffmpeg must produce.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RenderPlan {
    pub size: Size,
    pub fps: u32,
    pub duration_ms: u64,
    pub frame_count: u64,
    pub look: Look,
    pub pace: Pace,
    /// Target loudness, Ali Studio standard.
    pub loudness_lufs: f64,
    pub loudness_tp_db: f64,
    pub captions_srt: bool,
    pub chapters: bool,
    pub cover_image: bool,
    pub watermark: bool,
}

impl RenderPlan {
    pub fn new(size: Size, fps: u32, duration_ms: u64, look: Look, pace: Pace) -> Result<Self> {
        if fps == 0 || fps > 60 {
            return Err(ExplainrooError::Input("fps must be 1..=60".to_string()));
        }
        if duration_ms == 0 {
            return Err(ExplainrooError::Input("duration must be > 0".to_string()));
        }
        let frame_count = duration_ms * fps as u64 / 1000;
        Ok(Self {
            size,
            fps,
            duration_ms,
            frame_count,
            look,
            pace,
            loudness_lufs: -14.0,
            loudness_tp_db: -1.0,
            captions_srt: true,
            chapters: true,
            cover_image: true,
            watermark: true,
        })
    }

    pub fn frame_check(&self) -> FrameCheck {
        FrameCheck::new(self.frame_count, self.pace.scale_ms(self.duration_ms))
    }
}

/// Verify result: loudness, black frames, voice clarity. All computed
/// from caller-supplied measurements; unmeasured = `NotMeasured`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VerifyReport {
    pub loudness_lufs: Option<f64>,
    pub black_frames: Option<u64>,
    pub voice_clear: Option<bool>,
}

impl VerifyReport {
    pub fn unmeasured() -> Self {
        Self {
            loudness_lufs: None,
            black_frames: None,
            voice_clear: None,
        }
    }

    pub fn passed(&self) -> Result<bool> {
        let loudness = self
            .loudness_lufs
            .ok_or_else(|| ExplainrooError::NotMeasured("loudness not measured".to_string()))?;
        let black = self
            .black_frames
            .ok_or_else(|| ExplainrooError::NotMeasured("black frames not measured".to_string()))?;
        let clear = self.voice_clear.ok_or_else(|| {
            ExplainrooError::NotMeasured("voice clarity not measured".to_string())
        })?;
        Ok((loudness - (-14.0)).abs() <= 1.0 && black == 0 && clear)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum FilmState {
    Briefed,
    Scripted,
    VoicePlanned,
    ScenesBuilt,
    Checked,
    StillsChecked,
    Rendered,
    Verified,
    Delivered,
}

/// An explainer film, built step by step in explainroo's order.
#[derive(Debug, Clone)]
pub struct ExplainerFilm {
    pub title: String,
    pub language: Language,
    pub look: Look,
    pub size: Size,
    pub pace: Pace,
    pub target_seconds: Option<u64>,
    pub state: FilmState,
    pub script: Vec<ScriptLine>,
    pub voice: Option<VoicePlan>,
    pub scenes: Vec<Scene>,
    pub layout: LayoutCheck,
    pub review: ReviewGate,
    pub render_plan: Option<RenderPlan>,
    pub verify: VerifyReport,
}

impl ExplainerFilm {
    pub fn brief(
        title: impl Into<String>,
        language: Language,
        look: Look,
        size: Size,
        pace: Pace,
    ) -> Self {
        Self {
            title: title.into(),
            language,
            look,
            size,
            pace,
            target_seconds: None,
            state: FilmState::Briefed,
            script: Vec::new(),
            voice: None,
            scenes: Vec::new(),
            layout: LayoutCheck::unmeasured(),
            review: ReviewGate::new(8, 3).expect("valid gate"),
            render_plan: None,
            verify: VerifyReport::unmeasured(),
        }
    }

    pub fn with_target_seconds(mut self, seconds: u64) -> Result<Self> {
        if seconds == 0 {
            return Err(ExplainrooError::Input(
                "targetSeconds must be > 0".to_string(),
            ));
        }
        self.target_seconds = Some(seconds);
        Ok(self)
    }

    fn require(&self, state: FilmState, step: &str) -> Result<()> {
        if self.state != state {
            return Err(ExplainrooError::Input(format!(
                "cannot {step} in state {:?} (needs {:?})",
                self.state, state
            )));
        }
        Ok(())
    }

    /// The narration comes first: it sets the timing for everything else.
    pub fn write_script(&mut self, lines: Vec<ScriptLine>) -> Result<()> {
        self.require(FilmState::Briefed, "write script")?;
        if lines.is_empty() {
            return Err(ExplainrooError::Input("script is empty".to_string()));
        }
        self.script = lines;
        self.state = FilmState::Scripted;
        Ok(())
    }

    pub fn plan_voice(&mut self, voice: VoicePlan) -> Result<()> {
        self.require(FilmState::Scripted, "plan voice")?;
        if voice.language != self.language {
            return Err(ExplainrooError::Input(
                "voice language does not match the film language".to_string(),
            ));
        }
        self.voice = Some(voice);
        self.state = FilmState::VoicePlanned;
        Ok(())
    }

    /// Every scene cue must be a word (or marker) in the script.
    pub fn build_scenes(&mut self, scenes: Vec<Scene>) -> Result<()> {
        self.require(FilmState::VoicePlanned, "build scenes")?;
        if scenes.is_empty() {
            return Err(ExplainrooError::Input("no scenes".to_string()));
        }
        let script_text = self
            .script
            .iter()
            .map(|l| l.text.clone())
            .collect::<Vec<_>>()
            .join(" ");
        let markers: Vec<&str> = self
            .script
            .iter()
            .filter_map(|l| l.marker.as_deref())
            .collect();
        for scene in &scenes {
            let in_script = script_text
                .split_whitespace()
                .any(|w| w.trim_matches(|c: char| !c.is_alphanumeric()) == scene.cue_word);
            let is_marker = markers.contains(&scene.cue_word.as_str());
            if !in_script && !is_marker {
                return Err(ExplainrooError::Input(format!(
                    "scene cue '{}' is not a word or marker in the script",
                    scene.cue_word
                )));
            }
        }
        self.scenes = scenes;
        self.state = FilmState::ScenesBuilt;
        Ok(())
    }

    pub fn camera_plan(&self) -> CameraPlan {
        CameraPlan::from_scenes(&self.scenes)
    }

    /// Check: layout (needs measured frames) + review gate.
    pub fn check(&mut self, layout: LayoutCheck, scores: Vec<u8>) -> Result<()> {
        self.require(FilmState::ScenesBuilt, "check")?;
        if !layout.passed()? {
            return Err(ExplainrooError::Input(
                "layout check failed: text cut off or overlapping".to_string(),
            ));
        }
        self.layout = layout;
        let axis_scores: Vec<AxisScore> = scores
            .iter()
            .enumerate()
            .map(|(i, s)| AxisScore::new(format!("axis {}", i + 1), *s))
            .collect::<Result<Vec<_>>>()?;
        if !self.review.record_round(axis_scores)? {
            return Err(ExplainrooError::Input(
                "review gate failed: every axis must score >= 8/10".to_string(),
            ));
        }
        self.state = FilmState::Checked;
        Ok(())
    }

    /// Stills check: the agent looks at the frames like a viewer.
    pub fn stills_checked(&mut self) -> Result<()> {
        self.require(FilmState::Checked, "stills check")?;
        self.state = FilmState::StillsChecked;
        Ok(())
    }

    /// Render plan only — the Lane A driver + ffmpeg do the real render.
    /// Duration comes from the voice timings when present, else the target.
    pub fn render(&mut self, fps: u32) -> Result<RenderPlan> {
        self.require(FilmState::StillsChecked, "render")?;
        let duration_ms = match &self.voice {
            Some(v) if !v.word_timings.is_empty() => {
                v.word_timings.iter().map(|w| w.end_ms).max().unwrap_or(0)
            }
            _ => match self.target_seconds {
                Some(s) => s * 1000,
                None => {
                    return Err(ExplainrooError::NotMeasured(
                        "no word timings and no targetSeconds: duration unknown".to_string(),
                    ))
                }
            },
        };
        if duration_ms == 0 {
            return Err(ExplainrooError::Input("duration is 0".to_string()));
        }
        let plan = RenderPlan::new(self.size, fps, duration_ms, self.look, self.pace)?;
        self.render_plan = Some(plan.clone());
        self.state = FilmState::Rendered;
        Ok(plan)
    }

    pub fn verify(&mut self, report: VerifyReport) -> Result<()> {
        self.require(FilmState::Rendered, "verify")?;
        if !report.passed()? {
            return Err(ExplainrooError::Input(
                "verify failed: loudness, black frames or voice clarity".to_string(),
            ));
        }
        self.verify = report;
        self.state = FilmState::Verified;
        Ok(())
    }

    pub fn deliver(&mut self) -> Result<()> {
        self.require(FilmState::Verified, "deliver")?;
        self.state = FilmState::Delivered;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::scene_spec;
    use super::*;

    fn film() -> ExplainerFilm {
        ExplainerFilm::brief(
            "How HTTPS works",
            Language::En,
            Look::Studio,
            Size::Youtube,
            Pace::normal(),
        )
        .with_target_seconds(60)
        .unwrap()
    }

    fn scripted() -> ExplainerFilm {
        let mut f = film();
        f.write_script(vec![
            ScriptLine::new("A password travels over the internet.").unwrap(),
            ScriptLine::with_marker("HTTPS locks it in a box.", "#lock").unwrap(),
        ])
        .unwrap();
        f
    }

    #[test]
    fn full_flow_with_target_seconds() {
        let mut f = scripted();
        f.plan_voice(VoicePlan::plan(Language::En, "kokoro").unwrap())
            .unwrap();
        f.build_scenes(vec![
            Scene::new("password", scene_spec("intro")).unwrap(),
            Scene::new("#lock", scene_spec("lock")).unwrap(),
        ])
        .unwrap();
        let camera = f.camera_plan();
        assert_eq!(camera.zoom_cues.len(), 2);
        assert!(camera.pull_back_at_end);
        f.check(LayoutCheck::measured(false, false), vec![9, 8, 10])
            .unwrap();
        f.stills_checked().unwrap();
        let plan = f.render(30).unwrap();
        assert_eq!(plan.duration_ms, 60_000);
        assert_eq!(plan.frame_count, 1800);
        assert_eq!(plan.loudness_lufs, -14.0);
        f.verify(VerifyReport {
            loudness_lufs: Some(-14.0),
            black_frames: Some(0),
            voice_clear: Some(true),
        })
        .unwrap();
        f.deliver().unwrap();
        assert_eq!(f.state, FilmState::Delivered);
    }

    #[test]
    fn voice_synthesis_refused() {
        let voice = VoicePlan::plan(Language::En, "kokoro").unwrap();
        assert_eq!(voice.synthesise().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn paid_voice_refused() {
        assert!(VoicePlan::plan(Language::En, "elevenlabs").is_err());
        assert!(VoicePlan::plan(Language::En, "cartesia").is_err());
    }

    #[test]
    fn german_kokoro_refused() {
        assert!(VoicePlan::plan(Language::De, "kokoro").is_err());
        assert!(VoicePlan::plan(Language::De, "recording").is_ok());
    }

    #[test]
    fn scene_cue_must_be_in_script() {
        let mut f = scripted();
        f.plan_voice(VoicePlan::plan(Language::En, "kokoro").unwrap())
            .unwrap();
        let err = f
            .build_scenes(vec![Scene::new("banana", scene_spec("x")).unwrap()])
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn render_duration_from_word_timings() {
        let mut f = scripted();
        let voice = VoicePlan::plan(Language::En, "kokoro")
            .unwrap()
            .with_word_timings(vec![
                WordTiming::new("A", 0, 400, "word").unwrap(),
                WordTiming::new("password", 400, 1200, "word").unwrap(),
            ]);
        f.plan_voice(voice).unwrap();
        f.build_scenes(vec![Scene::new("password", scene_spec("intro")).unwrap()])
            .unwrap();
        f.check(LayoutCheck::measured(false, false), vec![8, 8])
            .unwrap();
        f.stills_checked().unwrap();
        let plan = f.render(30).unwrap();
        assert_eq!(plan.duration_ms, 1200);
        assert_eq!(plan.frame_count, 36);
    }

    #[test]
    fn layout_unmeasured_is_not_a_pass() {
        let err = LayoutCheck::unmeasured().passed().unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn verify_unmeasured_is_not_a_pass() {
        let err = VerifyReport::unmeasured().passed().unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn wrong_order_refused() {
        let mut f = film();
        assert!(f
            .plan_voice(VoicePlan::plan(Language::En, "kokoro").unwrap())
            .is_err());
    }
}
