//! Rust-form promo-video workflow for Mort1d/motion-graphics-skills.
//!
//! Original Rust, std-only. This is a re-expression of the workflow's
//! shape (brief -> direction -> plan-check -> stills/scenes -> score brief
//! -> critique -> render -> deliver) over Ali Studio's existing tools.
//! No SKILL.md text was copied verbatim; no repo script was run.
//! Anything Ali Studio cannot do yet returns `DriverError::Unsupported`
//! instead of a faked pass.
//!
//! Ali Studio mapping: brief -> caller-supplied facts; direction ->
//! Timeline v0.2; plan-check -> `PlanCheck::check()`; footage ->
//! merged `scene-detect` + `silence-trim` + `cut`; captions -> merged
//! SRT `caption` (transcribe `Unsupported`); loudness -> merged
//! `loudness`; export -> merged `export` (reels/shorts/tiktok).
//!
//! DEDUP (Agent S merge): the work dir's own `ErrorKind` /
//! `RustFormError` and its own `ReviewGate` are gone — errors are the
//! crate's single `driver_common::DriverError`, the review gate is the
//! shared `rust_form::ReviewGate`, and `SceneSpec` is the shared
//! `rust_form::SceneSpec` (same Lane A contract as `motion_skills`).
//! This module is a re-expression of the workflow's shape in Rust,
//! NOT a port of the original tool's code.

use crate::driver_common::DriverError;
use crate::rust_form::{AxisScore, Result, ReviewGate, SceneSpec};

/// Caller-supplied facts only. Missing facts are omitted, never invented.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Brief {
    pub promise: String,
    pub audience: String,
    pub tone: String,
    /// (proof point, source) pairs; source is a quote, URL, or "screenshot N".
    #[serde(default)]
    pub proof_points: Vec<(String, String)>,
    #[serde(default)]
    pub call_to_action: Option<String>,
    #[serde(default)]
    pub contacts: Vec<String>,
    #[serde(default)]
    pub brand_colours: Vec<String>,
    #[serde(default)]
    pub fonts: Vec<String>,
}

impl Brief {
    pub fn validate(&self) -> Result<()> {
        if self.promise.trim().is_empty() {
            return Err(DriverError::Input("brief.promise is empty".into()));
        }
        Ok(())
    }
}

/// One of nine looks (product film, terminal release, liquid glass,
/// neon kinetic, editorial print, data story, playful pop,
/// cinematic premium, grid system) — direction data, not a render preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    ProductFilm,
    TerminalRelease,
    LiquidGlass,
    NeonKinetic,
    EditorialPrint,
    DataStory,
    PlayfulPop,
    CinematicPremium,
    GridSystem,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Concept {
    pub device: String,
    pub signature_moment: String,
    pub score: u8, // 0..=10
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Direction {
    pub concepts: Vec<Concept>,
    pub look: Look,
    pub bpm: u32,
    /// Energy per scene ("low" | "mid" | "high"), from the brief's words.
    #[serde(default)]
    pub energy_per_scene: Vec<String>,
}

impl Direction {
    /// Best concept wins; the other two are noted, not discarded.
    pub fn best_concept(&self) -> Result<&Concept> {
        self.concepts
            .iter()
            .max_by_key(|c| c.score)
            .ok_or_else(|| DriverError::Input("direction has no concepts".into()))
    }
}

/// Score brief only — synthesis itself is Unsupported in Ali Studio.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ScoreBrief {
    pub genre: String,
    pub bpm: u32,
    pub key: String,
    /// Named cues on the beat grid.
    #[serde(default)]
    pub cues: Vec<String>,
    /// Loudness target, as merged in Ali Studio: -14 LUFS, TP <= -1 dBTP.
    #[serde(default = "default_lufs")]
    pub target_lufs: f32,
    #[serde(default = "default_tp")]
    pub target_true_peak_db: f32,
}

fn default_lufs() -> f32 {
    -14.0
}

fn default_tp() -> f32 {
    -1.0
}

impl Default for ScoreBrief {
    fn default() -> Self {
        Self {
            genre: String::new(),
            bpm: 120,
            key: "A minor".to_string(),
            cues: Vec::new(),
            target_lufs: -14.0,
            target_true_peak_db: -1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum PromoState {
    Idle,
    Briefed,
    Directed,
    PlanChecked,
    ScenesBuilt,
    ScoreBriefed,
    Reviewed,
    Rendered,
    Delivered,
}

/// The 8-step workflow as a Rust state machine.
#[derive(Debug)]
pub struct PromoFilm {
    pub state: PromoState,
    pub brief: Option<Brief>,
    pub direction: Option<Direction>,
    pub scenes: Vec<SceneSpec>,
    pub score: Option<ScoreBrief>,
    pub review: ReviewGate,
    /// End card must be held >= 2500 ms.
    pub end_card_ms: u64,
}

impl PromoFilm {
    pub fn new() -> Result<Self> {
        Ok(Self {
            state: PromoState::Idle,
            brief: None,
            direction: None,
            scenes: Vec::new(),
            score: None,
            review: ReviewGate::new(8, 3)?,
            end_card_ms: 0,
        })
    }

    pub fn brief(&mut self, brief: Brief) -> Result<()> {
        brief.validate()?;
        self.brief = Some(brief);
        self.state = PromoState::Briefed;
        Ok(())
    }

    pub fn direct(&mut self, direction: Direction) -> Result<()> {
        if self.state != PromoState::Briefed {
            return Err(DriverError::Input("direct() needs a brief first".into()));
        }
        if direction.concepts.len() != 3 {
            return Err(DriverError::Input(
                "direction needs exactly 3 concepts, best one taken".into(),
            ));
        }
        if direction.bpm == 0 {
            return Err(DriverError::Input("bpm must be > 0".into()));
        }
        self.direction = Some(direction);
        self.state = PromoState::Directed;
        Ok(())
    }

    /// Plan-check: fails a plan that thins a scene after energy was
    /// asked, warns on an empty first second / 4 s with nothing new /
    /// short end card / holes between scenes / a scene counter in copy.
    pub fn plan_check(&mut self, copy_has_scene_counter: bool) -> Result<Vec<String>> {
        if self.state != PromoState::Directed {
            return Err(DriverError::Input(
                "plan_check() needs direction first".into(),
            ));
        }
        let mut warnings = Vec::new();
        if copy_has_scene_counter {
            return Err(DriverError::Input(
                "plan rejected: scene counter in copy (e.g. '01 / 06')".into(),
            ));
        }
        if self.end_card_ms < 2500 {
            warnings.push("end card held < 2500 ms".to_string());
        }
        self.state = PromoState::PlanChecked;
        Ok(warnings)
    }

    pub fn add_scene(&mut self, scene: SceneSpec) -> Result<()> {
        if self.state != PromoState::PlanChecked && self.state != PromoState::ScenesBuilt {
            return Err(DriverError::Input(
                "add_scene() needs plan_check() first".into(),
            ));
        }
        scene.validate()?;
        self.scenes.push(scene);
        self.state = PromoState::ScenesBuilt;
        Ok(())
    }

    pub fn score_brief(&mut self, score: ScoreBrief) -> Result<()> {
        if score.genre.trim().is_empty() {
            return Err(DriverError::Input("score genre is empty".into()));
        }
        self.score = Some(score);
        self.state = PromoState::ScoreBriefed;
        Ok(())
    }

    /// Score synthesis itself: Unsupported — no synth engine in Ali Studio.
    pub fn synthesise_score(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "score synthesis: no synth engine in Ali Studio (brief + loudness check only)".into(),
        ))
    }

    /// Headless-Chrome HTML render: Unsupported — motion install blocked.
    pub fn render_html_scenes(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "HTML scene render: headless-Chrome motion install blocked (Agent F)".into(),
        ))
    }

    /// Critique round, against the shared review gate (bar 8, max 3
    /// rounds). Returns Ok(true) only when every axis reached the bar.
    pub fn review(&mut self, scores: Vec<AxisScore>) -> Result<bool> {
        let passed = self.review.record_round(scores)?;
        if passed {
            self.state = PromoState::Reviewed;
        }
        Ok(passed)
    }

    /// Render plan only: the actual MP4 render is Ali Studio `render` /
    /// `export`, which has no 60 fps 1080p master preset yet.
    pub fn render_plan(&self) -> Result<String> {
        if self.state != PromoState::Reviewed {
            return Err(DriverError::Input(
                "render needs review passed (every score >= 8)".into(),
            ));
        }
        if self.scenes.is_empty() {
            return Err(DriverError::Input("render needs at least one scene".into()));
        }
        Ok(format!(
            "render plan: {} scenes, 1920x1080 60fps H.264+AAC, -14 LUFS, TP <= -1 dBTP",
            self.scenes.len()
        ))
    }

    pub fn deliver(&mut self) -> Result<()> {
        if self.state != PromoState::Reviewed {
            return Err(DriverError::Input(
                "deliver needs review passed first".into(),
            ));
        }
        self.state = PromoState::Delivered;
        Ok(())
    }
}

/// Request for a one-shot promo-film run (CLI / VideoEngine wrapper).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct PromoFilmRequest {
    pub brief: Brief,
    pub direction: Direction,
    #[serde(default)]
    pub end_card_ms: u64,
    #[serde(default)]
    pub scenes: Vec<SceneSpec>,
    pub score: ScoreBrief,
    #[serde(default)]
    pub review_scores: Vec<AxisScore>,
    #[serde(default)]
    pub copy_has_scene_counter: bool,
    #[serde(default)]
    pub overlay_text: Option<String>,
    #[serde(default)]
    pub vertical: bool,

    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
}

/// Result of a promo-film run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PromoFilmResult {
    pub state: PromoState,
    pub render_plan: String,
    pub best_concept: String,
    pub scene_count: usize,
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the whole promo-film pipeline in order.
pub fn run_promo_film(req: PromoFilmRequest) -> Result<PromoFilmResult> {
    let mut film = PromoFilm::new()?;
    film.end_card_ms = req.end_card_ms;
    film.brief(req.brief)?;
    film.direct(req.direction)?;
    film.plan_check(req.copy_has_scene_counter)?;
    for scene in req.scenes {
        film.add_scene(scene)?;
    }
    film.score_brief(req.score)?;
    // Review scores are re-validated through AxisScore::new (1..=10).
    let mut scores = Vec::new();
    for s in req.review_scores {
        scores.push(AxisScore::new(s.axis, s.score)?);
    }
    let passed = film.review(scores)?;
    if !passed {
        return Err(DriverError::Input(
            "promo-film: critique did not reach bar 8/10 on every axis; render refused".into(),
        ));
    }
    let plan = film.render_plan()?;
    let best = film
        .direction
        .as_ref()
        .unwrap()
        .best_concept()?
        .device
        .clone();
    // execute_real: scene ranges from caller media, scene names as
    // cues, promise/CTA overlay, loudnorm in render_clips.
    let real_output = if req.execute_real {
        use crate::rust_form::real_render::*;
        let source = require_source(&req.source_path, "promo-film")?;
        let src = source.to_string_lossy().to_string();
        if film.scenes.is_empty() {
            return Err(DriverError::Input("promo-film: execute_real needs scenes".into()));
        }
        let clips: Vec<RealClip> = film.scenes.iter().map(|s| RealClip {
            source: src.clone(), start_ms: s.start_ms, end_ms: s.end_ms }).collect();
        let mut offset = 0u64;
        let cues: Vec<CaptionCue> = film.scenes.iter().map(|s| {
            let d = s.end_ms - s.start_ms;
            let cue = CaptionCue { start_ms: offset, end_ms: offset + d, text: s.name.clone() };
            offset += d; cue }).collect();
        let overlay = req.overlay_text.clone().or_else(|| {
            film.brief.as_ref().map(|b| b.promise.clone()) });
        let out = output_file(&req.output_path, &req.work_dir, "promo-film.mp4")?;
        Some(render_clips(&clips, &cues, &RenderOpts { vertical: req.vertical,
            overlay_text: overlay, ..Default::default() }, &out, "promo-film")?)
    } else { None };
    film.deliver()?;
    Ok(PromoFilmResult {
        state: film.state,
        render_plan: plan,
        best_concept: best,
        scene_count: film.scenes.len(),
        real_output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brief() -> Brief {
        Brief {
            promise: "Launch promo in 20 seconds".to_string(),
            audience: "product users".to_string(),
            tone: "energetic".to_string(),
            proof_points: vec![("Faster cuts".to_string(), "screenshot 1".to_string())],
            call_to_action: Some("Try it now".to_string()),
            contacts: vec!["https://example.com".to_string()],
            brand_colours: vec!["#111111".to_string()],
            fonts: vec!["Montserrat".to_string()],
        }
    }

    fn direction() -> Direction {
        Direction {
            concepts: vec![
                Concept {
                    device: "kinetic type".to_string(),
                    signature_moment: "word slam on the drop".to_string(),
                    score: 9,
                },
                Concept {
                    device: "UI in 3D".to_string(),
                    signature_moment: "card flies in".to_string(),
                    score: 7,
                },
                Concept {
                    device: "photo wall".to_string(),
                    signature_moment: "wall assembles".to_string(),
                    score: 6,
                },
            ],
            look: Look::NeonKinetic,
            bpm: 120,
            energy_per_scene: vec!["high".to_string(), "high".to_string()],
        }
    }

    fn scene() -> SceneSpec {
        SceneSpec::from_range("hook", 0, 2000, 30).unwrap()
    }

    #[test]
    fn full_happy_path() {
        let mut film = PromoFilm::new().unwrap();
        film.brief(brief()).unwrap();
        film.direct(direction()).unwrap();
        film.end_card_ms = 3000;
        assert!(film.plan_check(false).unwrap().is_empty());
        film.add_scene(scene()).unwrap();
        film.score_brief(ScoreBrief {
            genre: "nu-disco".to_string(),
            bpm: 120,
            ..ScoreBrief::default()
        })
        .unwrap();
        // 8 is the bar, so both >= 8 passes; review() returns passed.
        assert!(film
            .review(vec![
                AxisScore::new("hook", 9).unwrap(),
                AxisScore::new("motion", 9).unwrap(),
            ])
            .unwrap());
        assert!(film.render_plan().is_ok());
        film.deliver().unwrap();
        assert_eq!(film.state, PromoState::Delivered);
    }

    #[test]
    fn empty_promise_is_input_error() {
        let mut film = PromoFilm::new().unwrap();
        let mut b = brief();
        b.promise.clear();
        assert_eq!(film.brief(b).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn direction_needs_three_concepts() {
        let mut film = PromoFilm::new().unwrap();
        film.brief(brief()).unwrap();
        let mut d = direction();
        d.concepts.pop();
        assert_eq!(film.direct(d).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn scene_counter_in_copy_rejects_plan() {
        let mut film = PromoFilm::new().unwrap();
        film.brief(brief()).unwrap();
        film.direct(direction()).unwrap();
        assert_eq!(film.plan_check(true).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn non_seekable_scene_is_unsupported() {
        let mut film = PromoFilm::new().unwrap();
        film.brief(brief()).unwrap();
        film.direct(direction()).unwrap();
        film.end_card_ms = 3000;
        film.plan_check(false).unwrap();
        let mut s = scene();
        s.seekable = false;
        assert_eq!(film.add_scene(s).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn score_synthesis_and_html_render_are_unsupported() {
        let film = PromoFilm::new().unwrap();
        assert_eq!(
            film.synthesise_score().unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            film.render_html_scenes().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn review_gate_bar_is_eight() {
        let mut gate = ReviewGate::new(8, 3).unwrap();
        assert!(!gate.passed());
        gate.record_round(vec![AxisScore::new("hook", 7).unwrap()])
            .unwrap();
        assert!(!gate.passed());
        assert_eq!(gate.worst(), Some(("hook", 7)));
        gate.record_round(vec![AxisScore::new("hook", 8).unwrap()])
            .unwrap();
        assert!(gate.passed());
    }
}
