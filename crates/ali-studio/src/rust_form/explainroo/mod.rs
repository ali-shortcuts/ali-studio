//! Explainroo workflow shape, re-expressed in original Rust.
//!
//! This is NOT a port of explainroo's code. It is a re-expression of the
//! workflow's shape, from the high-level README/AGENTS.md summary only:
//! script -> voice plan -> word-timed canvas scenes -> check -> render ->
//! verify -> deliver. Voice synthesis is refused as `Unsupported` (no voice
//! engine here); the caller supplies narration audio or word timings.
//!
//! Ali Studio mapping: canvas scenes -> Lane A (`pixels = f(frame)`);
//! loudness -> merged `loudness` tool (-14 LUFS / -1 dBTP); export ->
//! merged `export` tool; word-cut -> merged `cut`/`concat`; captions ->
//! merged SRT `caption` tool (transcribe still `Unsupported`).

pub mod cut;
pub mod explainer;
pub mod formats;

pub use super::Result;
pub use super::ReviewGate;
pub use super::SceneSpec;
/// DEDUP (Agent U merge): the work-dir `ErrorKind` enum and
/// `ExplainrooError` struct (`{kind, message}` + `new`/`input`/
/// `unsupported`/`not_measured` constructors) are dropped — errors
/// are the crate's single `driver_common::DriverError` (7 MCP kinds).
/// `ExplainrooError` is kept as an alias so existing call sites keep
/// working after the mechanical rename below (`ExplainrooError::Input(`
/// -> `ExplainrooError::Input(`, etc.). The work-dir `ReviewGate`
/// (bar 8, max 3, `review(Vec<u8>)`) is dropped — the shared
/// `rust_form::ReviewGate` is used (scores become named `AxisScore`s,
/// "axis 1", "axis 2", ...). The work-dir `SceneSpec` (name /
/// seekable / render-time-fetch / assets-vendored / animated
/// elements, no time range) is dropped — the shared
/// `rust_form::SceneSpec` is the only one; its `validate()` now also
/// enforces the 20-element limit this spec used to carry itself.
pub use crate::driver_common::DriverError as ExplainrooError;

/// Build a shared Lane A spec for an explainroo scene of the given
/// name (1 s, 30 fps placeholder range; the CLI builds the real one
/// from JSON). Used by the tests and the CLI wrapper.
pub fn scene_spec(name: &str) -> SceneSpec {
    SceneSpec::from_range(name, 0, 1000, 30).expect("valid scene spec")
}

/// Languages explainroo supports. Persian (fa) is NOT one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Language {
    En,
    Es,
    Fr,
    It,
    PtBr,
    Hi,
    Ja,
    Zh,
    De,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Es => "es",
            Language::Fr => "fr",
            Language::It => "it",
            Language::PtBr => "pt-br",
            Language::Hi => "hi",
            Language::Ja => "ja",
            Language::Zh => "zh",
            Language::De => "de",
        }
    }

    /// Kokoro (the free voice) has no German voice.
    pub fn free_voice_available(self) -> bool {
        self != Language::De
    }

    pub fn from_code(code: &str) -> Result<Self> {
        match code {
            "en" => Ok(Language::En),
            "es" => Ok(Language::Es),
            "fr" => Ok(Language::Fr),
            "it" => Ok(Language::It),
            "pt-br" => Ok(Language::PtBr),
            "hi" => Ok(Language::Hi),
            "ja" => Ok(Language::Ja),
            "zh" => Ok(Language::Zh),
            "de" => Ok(Language::De),
            other => Err(ExplainrooError::Input(format!(
                "unsupported language '{other}': explainroo supports only en/es/fr/it/pt-br/hi/ja/zh/de"
            ))),
        }
    }
}

/// The seven built-in looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Look {
    Studio,
    Paper,
    Clean,
    Chalk,
    Blueprint,
    Midnight,
    Editorial,
}

impl Look {
    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "studio" => Ok(Look::Studio),
            "paper" => Ok(Look::Paper),
            "clean" => Ok(Look::Clean),
            "chalk" => Ok(Look::Chalk),
            "blueprint" => Ok(Look::Blueprint),
            "midnight" => Ok(Look::Midnight),
            "editorial" => Ok(Look::Editorial),
            other => Err(ExplainrooError::Input(format!("unknown look '{other}'"))),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Look::Studio => "studio",
            Look::Paper => "paper",
            Look::Clean => "clean",
            Look::Chalk => "chalk",
            Look::Blueprint => "blueprint",
            Look::Midnight => "midnight",
            Look::Editorial => "editorial",
        }
    }
}

/// Output size / platform. Maps onto Ali Studio export presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Size {
    /// 16:9, YouTube wide.
    Youtube,
    /// 9:16, Shorts / TikTok / Reels.
    Vertical,
    /// 4:5, Instagram / LinkedIn posts.
    FourFive,
    /// 1:1 square.
    Square,
}

impl Size {
    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "youtube" => Ok(Size::Youtube),
            "vertical" => Ok(Size::Vertical),
            "4:5" => Ok(Size::FourFive),
            "square" => Ok(Size::Square),
            other => Err(ExplainrooError::Input(format!("unknown size '{other}'"))),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Size::Youtube => "youtube",
            Size::Vertical => "vertical",
            Size::FourFive => "4:5",
            Size::Square => "square",
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Size::Youtube => (1920, 1080),
            Size::Vertical => (1080, 1920),
            Size::FourFive => (1080, 1350),
            Size::Square => (1080, 1080),
        }
    }

    /// Ali Studio export preset name, when one exists.
    pub fn export_preset(self) -> Option<&'static str> {
        match self {
            Size::Vertical => Some("reels"),
            _ => None,
        }
    }

    /// Vertical / 4:5 / square videos get word-by-word captions.
    pub fn word_captions(self) -> bool {
        self != Size::Youtube
    }
}

/// Narration pace, 0.7 ..= 1.6, 1.0 is normal.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pace(pub f64);

impl Pace {
    pub fn new(value: f64) -> Result<Self> {
        if !(0.7..=1.6).contains(&value) {
            return Err(ExplainrooError::Input(format!(
                "pace {value} out of range 0.7..=1.6"
            )));
        }
        Ok(Pace(value))
    }

    pub fn normal() -> Self {
        Pace(1.0)
    }

    /// Scale a duration by the pace (faster pace = shorter duration).
    pub fn scale_ms(&self, ms: u64) -> u64 {
        ((ms as f64) / self.0).round() as u64
    }
}

/// One spoken word with its timing. `timing` is "word" only when a real
/// word-timing source measured it; plain-Whisper segment timing is "rough".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WordTiming {
    pub word: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub timing: &'static str,
}

impl WordTiming {
    pub fn new(
        word: impl Into<String>,
        start_ms: u64,
        end_ms: u64,
        timing: &'static str,
    ) -> Result<Self> {
        if end_ms < start_ms {
            return Err(ExplainrooError::Input("word end before start".to_string()));
        }
        if timing != "word" && timing != "rough" {
            return Err(ExplainrooError::Input(
                "timing must be 'word' or 'rough'".to_string(),
            ));
        }
        Ok(Self {
            word: word.into(),
            start_ms,
            end_ms,
            timing,
        })
    }
}

/// Frame check: verified only from measured ffprobe values.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct FrameCheck {
    pub expected_frames: u64,
    pub measured_frames: Option<u64>,
    pub expected_duration_ms: u64,
    pub measured_duration_ms: Option<u64>,
}

impl FrameCheck {
    pub fn new(expected_frames: u64, expected_duration_ms: u64) -> Self {
        Self {
            expected_frames,
            measured_frames: None,
            expected_duration_ms,
            measured_duration_ms: None,
        }
    }

    pub fn record(&mut self, measured_frames: u64, measured_duration_ms: u64) {
        self.measured_frames = Some(measured_frames);
        self.measured_duration_ms = Some(measured_duration_ms);
    }

    pub fn verified(&self) -> Result<bool> {
        let frames = self
            .measured_frames
            .ok_or_else(|| ExplainrooError::NotMeasured("frame count not measured".to_string()))?;
        let duration = self
            .measured_duration_ms
            .ok_or_else(|| ExplainrooError::NotMeasured("duration not measured".to_string()))?;
        let duration_ok = duration.abs_diff(self.expected_duration_ms) <= 150;
        Ok(frames == self.expected_frames && duration_ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_codes() {
        assert_eq!(Language::from_code("en").unwrap(), Language::En);
        assert_eq!(Language::from_code("pt-br").unwrap(), Language::PtBr);
        assert!(Language::from_code("fa").is_err());
        assert!(Language::from_code("ar").is_err());
        assert!(!Language::De.free_voice_available());
        assert!(Language::En.free_voice_available());
    }

    #[test]
    fn pace_range() {
        assert!(Pace::new(0.7).is_ok());
        assert!(Pace::new(1.6).is_ok());
        assert!(Pace::new(0.6).is_err());
        assert!(Pace::new(1.7).is_err());
        assert_eq!(Pace::new(1.2).unwrap().scale_ms(2000), 1667);
    }

    #[test]
    fn word_timing_validation() {
        assert!(WordTiming::new("hello", 0, 400, "word").is_ok());
        assert!(WordTiming::new("hello", 400, 0, "word").is_err());
        assert!(WordTiming::new("hello", 0, 400, "guess").is_err());
    }

    #[test]
    fn review_gate() {
        use crate::rust_form::AxisScore;
        let mut gate = ReviewGate::new(8, 3).unwrap();
        assert!(!gate.passed());
        let round1: Vec<AxisScore> = [9, 7]
            .iter()
            .enumerate()
            .map(|(i, s)| AxisScore::new(format!("axis {}", i + 1), *s).unwrap())
            .collect();
        assert!(!gate.record_round(round1).unwrap());
        let round2: Vec<AxisScore> = [8, 9, 10]
            .iter()
            .enumerate()
            .map(|(i, s)| AxisScore::new(format!("axis {}", i + 1), *s).unwrap())
            .collect();
        assert!(gate.record_round(round2).unwrap());
        assert_eq!(gate.rounds_used, 2);
    }

    #[test]
    fn scene_spec_validation() {
        let ok = scene_spec("intro");
        assert!(ok.validate().is_ok());
        let mut bad = scene_spec("bad");
        bad.fetches_at_render = true;
        assert!(bad.validate().is_err());
        let mut many = scene_spec("many");
        many.animated_elements = 21;
        assert!(many.validate().is_err());
    }

    #[test]
    fn frame_check_needs_measurement() {
        let check = FrameCheck::new(60, 2000);
        assert_eq!(check.verified().unwrap_err().mcp_kind(), "not_measured");
        let mut check = FrameCheck::new(60, 2000);
        check.record(60, 2000);
        assert!(check.verified().unwrap());
        check.record(59, 2000);
        assert!(!check.verified().unwrap());
    }

    #[test]
    fn size_mapping() {
        assert_eq!(Size::Vertical.dimensions(), (1080, 1920));
        assert_eq!(Size::Vertical.export_preset(), Some("reels"));
        assert_eq!(Size::Youtube.export_preset(), None);
        assert!(Size::Vertical.word_captions());
        assert!(!Size::Youtube.word_captions());
    }
}

/// One word timing as JSON (the `timing` field is "word" only when a
/// real word-timing source measured it; plain-Whisper segment timing
/// is "rough").
#[derive(Debug, Clone, serde::Deserialize)]
pub struct WordTimingInput {
    pub word: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub timing: String,
}

/// CLI request for one explainroo run: brief -> script -> voice plan
/// -> scenes -> check -> stills -> render plan -> verify -> deliver.
/// All input is caller-supplied; voice synthesis is refused
/// `Unsupported` (no voice engine), so the voice is a recording or
/// a plan with caller-supplied word timings.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ExplainrooRequest {
    pub title: String,
    /// Language code: en/es/fr/it/pt-br/hi/ja/zh/de. Persian (fa)
    /// is NOT supported by explainroo and is refused.
    pub language: String,
    pub look: String,
    pub size: String,
    /// Optional format name (product-launch / narrated-explainer /
    /// vertical-short / product-ad). A format overrides the size
    /// and target seconds below.
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub target_seconds: Option<u64>,
    pub script: Vec<explainer::ScriptLine>,
    /// Voice provider: kokoro / recording. elevenlabs / cartesia
    /// are refused (paid, no key); synthesis itself is refused.
    pub voice_provider: String,
    #[serde(default)]
    pub narration_audio: Option<String>,
    #[serde(default)]
    pub word_timings: Vec<WordTimingInput>,
    /// Scenes: cue word + Lane A spec (shared `SceneSpec` JSON).
    pub scenes: Vec<SceneInput>,
    /// Layout check, if frames were measured. Without it the run
    /// stops after the scenes are built (unmeasured, never faked).
    #[serde(default)]
    pub layout: Option<explainer::LayoutCheck>,
    #[serde(default)]
    pub review_scores: Vec<u8>,
    /// Verify report, if a render was measured.
    #[serde(default)]
    pub verify: Option<explainer::VerifyReport>,
    /// Optional word-cut on the voice timings.
    #[serde(default)]
    pub word_cut: Option<WordCutInput>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct SceneInput {
    pub cue_word: String,
    pub spec: crate::rust_form::SceneSpec,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct WordCutInput {
    #[serde(default)]
    pub deleted_words: Vec<usize>,
    #[serde(default = "default_pause_cut_ms")]
    pub pause_cut_ms: u64,
    #[serde(default)]
    pub pad_before_ms: u64,
    #[serde(default)]
    pub pad_after_ms: u64,
}

fn default_pause_cut_ms() -> u64 {
    1500
}

/// Result of an explainroo run. `render_plan` is None until the
/// render step; `word_cut` is None unless one was requested.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ExplainrooResult {
    pub state: explainer::FilmState,
    pub camera_plan: explainer::CameraPlan,
    pub render_plan: Option<explainer::RenderPlan>,
    pub word_cut: Option<cut::WordCut>,
    pub frame_check: Option<explainer::FrameCheck>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the explainroo shape end to end. The run stops at the first
/// stage it cannot complete and reports the state it reached (no
/// layout measurement -> stops after scenes; no verify measurement
/// -> stops after the render plan). Voice synthesis, paid voices
/// and Persian (fa) are refused. Rust-form workflow shape, NOT a
/// port of explainroo's code.
pub fn run_explainroo(req: ExplainrooRequest) -> Result<ExplainrooResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("explainroo")?;
    use explainer::{ExplainerFilm, Scene, VoicePlan};
    let mut film = ExplainerFilm::brief(
        &req.title,
        Language::from_code(&req.language)?,
        Look::from_name(&req.look)?,
        Size::from_name(&req.size)?,
        Pace::normal(),
    );
    if let Some(format) = &req.format {
        let f = formats::Format::from_name(format)?;
        film.size = f.size();
        let (lo, _hi) = f.target_seconds();
        film.target_seconds = Some(lo);
    }
    if let Some(seconds) = req.target_seconds {
        film = film.with_target_seconds(seconds)?;
    }
    film.write_script(req.script)?;
    let mut voice = VoicePlan::plan(film.language, &req.voice_provider)?;
    if let Some(audio) = req.narration_audio {
        voice = voice.with_narration_audio(audio);
    }
    let mut timings = Vec::new();
    for w in &req.word_timings {
        let timing: &'static str = if w.timing == "word" { "word" } else { "rough" };
        timings.push(WordTiming::new(&w.word, w.start_ms, w.end_ms, timing)?);
    }
    voice = voice.with_word_timings(timings);
    film.plan_voice(voice)?;
    let mut scenes = Vec::new();
    for s in &req.scenes {
        scenes.push(Scene::new(&s.cue_word, s.spec.clone())?);
    }
    film.build_scenes(scenes)?;
    let camera_plan = film.camera_plan();
    let word_cut = match &req.word_cut {
        Some(wc) => {
            let timings = film
                .voice
                .as_ref()
                .map(|v| v.word_timings.clone())
                .unwrap_or_default();
            Some(cut::WordCut::from_words(
                &timings,
                &wc.deleted_words,
                wc.pause_cut_ms,
                wc.pad_before_ms,
                wc.pad_after_ms,
            )?)
        }
        None => None,
    };
    // Without a measured layout the film cannot leave ScenesBuilt.
    let layout = match req.layout {
        Some(l) => l,
        None => {
            return Ok(ExplainrooResult {
            real_output: real_output.clone(),
                state: film.state,
                camera_plan,
                render_plan: None,
                word_cut,
                frame_check: None,
            });
        }
    };
    film.check(layout, req.review_scores)?;
    film.stills_checked()?;
    let plan = film.render(30)?;
    let frame_check = plan.frame_check();
    let frame_check = Some(frame_check);
    match req.verify {
        Some(report) => {
            film.verify(report)?;
            film.deliver()?;
        }
        None => {}
    }
    Ok(ExplainrooResult {
            real_output: real_output.clone(),
        state: film.state,
        camera_plan,
        render_plan: film.render_plan.clone(),
        word_cut,
        frame_check,
    })
}
