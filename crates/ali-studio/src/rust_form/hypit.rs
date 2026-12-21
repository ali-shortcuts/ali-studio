//! Hypit workflow shape in Rust: clone a viral video's *structure* —
//! never its footage — then re-render it with new words, subject, product,
//! language, or aspect.
//!
//! Pipeline (state order enforced):
//! `Idle -> ReferenceAnalysed -> Briefed -> Scripted -> Storyboarded
//!  -> RenderPlanned -> Verified -> Delivered`
//!
//! Core rule, taken from the workflow description: every event keeps what
//! it *responds to* — a word index in the script, or an absolute time when
//! the interval itself is part of the design. A new wording moves the
//! presentation with its meaning; the relationship survives, the seconds
//! change.

// DEDUP (Agent W merge, round 5): the local `ErrorKind` enum, the
// `HypitError` struct (+ `Display` / `Error` impls), the local
// `Result<T>` alias and the local `Word` are DROPPED. Errors are the
// crate's single `driver_common::DriverError`; `Word` is the shared
// `rust_form::Word` (same fields; constructor arg order is
// `Word::new(start_ms, end_ms, text)`). The local `ExportPreset` is
// also dropped — export presets are the crate's single
// `tools::export::Preset` via `lookup_preset`. This module is a
// re-expression of Hypit's workflow shape in Rust (lawful parts
// only: structure, never footage; no face-based identity insertion),
// NOT a port of its code. Hypit is modified Apache-2.0: no
// multi-tenant SaaS use, no commercial redistribution of Hypit or a
// derivative without a commercial licence.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, Word};
use crate::tools::export::lookup_preset;

fn check_words_sorted(words: &[Word]) -> Result<()> {
    for pair in words.windows(2) {
        if pair[0].end_ms > pair[1].start_ms {
            return Err(DriverError::Input(format!(
                "words overlap: '{}' ends at {} but '{}' starts at {}",
                pair[0].text, pair[0].end_ms, pair[1].text, pair[1].start_ms
            )));
        }
    }
    Ok(())
}

/// What a timed event in the video responds to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EventKind {
    Reveal,
    Cut,
    Caption,
    Broll,
    Effect,
    Beat,
    Cta,
}

/// A word-anchored event: the event happens *because of* a word (or an
/// absolute time when the interval itself is the design).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Event {
    pub kind: EventKind,
    pub at_ms: u64,
    /// Index into the script/reference word list this event responds to.
    /// `None` means the absolute interval itself is the design.
    pub responds_to_word: Option<usize>,
    pub note: String,
}

impl Event {
    pub fn new(
        kind: EventKind,
        at_ms: u64,
        responds_to_word: Option<usize>,
        note: impl Into<String>,
    ) -> Self {
        Event {
            kind,
            at_ms,
            responds_to_word,
            note: note.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Aspect {
    /// 9:16 vertical, e.g. 1080x1920.
    Vertical916,
    /// 1:1 square, e.g. 1080x1080.
    Square11,
    /// 16:9 landscape, e.g. 1920x1080.
    Landscape169,
    /// 4:5, e.g. 1080x1350.
    Wide45,
}

impl Aspect {
    pub fn size(self) -> (u32, u32) {
        match self {
            Aspect::Vertical916 => (1080, 1920),
            Aspect::Square11 => (1080, 1080),
            Aspect::Landscape169 => (1920, 1080),
            Aspect::Wide45 => (1080, 1350),
        }
    }
}

/// The commission: what the new video is for.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Brief {
    pub goal: String,
    pub audience: String,
    pub product: String,
    pub language: String,
    pub aspect: Aspect,
}

impl Brief {
    pub fn new(
        goal: impl Into<String>,
        audience: impl Into<String>,
        product: impl Into<String>,
        language: impl Into<String>,
        aspect: Aspect,
    ) -> Self {
        Brief {
            goal: goal.into(),
            audience: audience.into(),
            product: product.into(),
            language: language.into(),
            aspect: aspect.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScriptLine {
    pub text: String,
    pub words: Vec<Word>,
}

impl ScriptLine {
    pub fn new(text: impl Into<String>, words: Vec<Word>) -> Result<Self> {
        check_words_sorted(&words)?;
        Ok(ScriptLine {
            text: text.into(),
            words,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SceneKind {
    /// The performance carrying the passage.
    Aroll,
    Broll,
    /// Motion-graphics system.
    MotionGraphics,
    /// Code-rendered visuals (HTML seek(t) scene, Lane A).
    CodeRendered,
}

/// One scene of the storyboard. Scenes must tile the timeline exactly:
/// contiguous, non-overlapping, covering [0, duration_ms].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Scene {
    pub name: String,
    pub kind: SceneKind,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Word indices (into the script) this scene's events respond to.
    pub anchored_words: Vec<usize>,
}

impl Scene {
    pub fn new(
        name: impl Into<String>,
        kind: SceneKind,
        start_ms: u64,
        end_ms: u64,
        anchored_words: Vec<usize>,
    ) -> Result<Self> {
        if start_ms >= end_ms {
            return Err(DriverError::Input(format!(
                "scene '{}' has empty or reversed range {start_ms}..{end_ms}",
                name.into()
            )));
        }
        Ok(Scene {
            name: name.into(),
            kind,
            start_ms,
            end_ms,
            anchored_words,
        })
    }
}

/// A transformation lens: which function of the reference the variant
/// changes. One lens per transform; conflicts are resolved in the
/// treatment, never by blending every surface detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Lens {
    Subject,
    Product,
    Script,
    Language,
    Platform,
    Style,
    AddSystem,
    RemoveSystem,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VariantTransform {
    pub lens: Lens,
    pub from: String,
    pub to: String,
}

impl VariantTransform {
    pub fn new(lens: Lens, from: impl Into<String>, to: impl Into<String>) -> Self {
        VariantTransform {
            lens,
            from: from.into(),
            to: to.into(),
        }
    }
}

/// A variant of the base project: same structure, different subject /
/// product / language / aspect. The variant keeps the base duration and
/// event relationships; only the lens values change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantPlan {
    pub name: String,
    pub transforms: Vec<VariantTransform>,
    pub base_duration_ms: u64,
    pub aspect: Aspect,
}

/// The render plan: what Ali Studio's engine would render. No media is
/// generated here; scenes are plans (Lane A code-rendered scenes or
/// caller-supplied clips), captions are SRT, loudness is -14 LUFS.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RenderPlan {
    pub duration_ms: u64,
    pub aspect: Aspect,
    pub fps: u32,
    pub frames_expected: u64,
    pub scenes: Vec<Scene>,
    pub captions_srt: bool,
    pub loudness_lufs: f32,
    pub preset: &'static str,
}

impl RenderPlan {
    pub fn ffmpeg_command(&self, out_path: &str) -> String {
        let (w, h) = self.aspect.size();
        format!(
            "ffmpeg -y -f lavfi -i color=c=black:s={w}x{h}:r={} -t {} -c:v libx264 -pix_fmt yuv420p -c:a aac -b:a 128k -ar 48000 -af loudnorm=I=-14:TP=-1:LRA=11 {out_path}",
            self.fps,
            self.duration_ms as f64 / 1000.0
        )
    }
}

/// Caller-supplied measurements for verification. `None` means unmeasured:
/// verification refuses with `NotMeasured` instead of passing a fake check.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VerifyMeasurements {
    pub duration_ms: Option<u64>,
    pub loudness_lufs: Option<f32>,
    pub frames_rendered: Option<u64>,
}

impl VerifyMeasurements {
    pub fn all(duration_ms: u64, loudness_lufs: f32, frames_rendered: u64) -> Self {
        VerifyMeasurements {
            duration_ms: Some(duration_ms),
            loudness_lufs: Some(loudness_lufs),
            frames_rendered: Some(frames_rendered),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct VerifyReport {
    pub checks: Vec<(String, bool)>,
    pub passed: bool,
}

impl VerifyReport {
    fn from(checks: Vec<(String, bool)>) -> Self {
        let passed = checks.iter().all(|(_, ok)| *ok);
        VerifyReport { checks, passed }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    ReferenceAnalysed,
    Briefed,
    Scripted,
    Storyboarded,
    RenderPlanned,
    Verified,
    Delivered,
}

/// A Hypit-style clone project, as a Rust state machine.
///
/// Only the lawful structural parts are implemented:
/// - reference analysis (frames + words read as *evidence*)
/// - brief / treatment / script / storyboard (word-anchored events)
/// - render plan over Ali Studio tools (Lane A scenes, SRT captions,
///   -14 LUFS loudness, export presets)
/// - variants (same structure, new subject/product/language/aspect)
///
/// Refused, never faked:
/// - paid generation models (image / video / audio / voice)
/// - face-based identity insertion ("make this with my face")
/// - copying the reference's actual footage or audio
/// - transcription (no Whisper/WhisperX engine or weights here)
#[derive(Debug, Clone)]
pub struct CloneProject {
    state: State,
    duration_ms: u64,
    reference_words: Vec<Word>,
    reference_events: Vec<Event>,
    brief: Option<Brief>,
    script: Vec<ScriptLine>,
    scenes: Vec<Scene>,
    plan: Option<RenderPlan>,
}

impl CloneProject {
    pub fn new() -> Self {
        CloneProject {
            state: State::Idle,
            duration_ms: 0,
            reference_words: Vec::new(),
            reference_events: Vec::new(),
            brief: None,
            script: Vec::new(),
            scenes: Vec::new(),
            plan: None,
        }
    }

    fn require(&self, state: State, what: &str) -> Result<()> {
        if self.state != state {
            return Err(DriverError::Input(format!(
                "cannot {what} in state {:?} (needs {:?})",
                self.state, state
            )));
        }
        Ok(())
    }

    /// Analyse a reference video as *evidence*: its duration, its words
    /// (caller-supplied transcript), and the events that make it work.
    /// The reference's footage and audio are never copied; they are read
    /// only to discover why it holds attention.
    pub fn analyse_reference(
        &mut self,
        duration_ms: u64,
        words: Vec<Word>,
        events: Vec<Event>,
    ) -> Result<()> {
        self.require(State::Idle, "analyse a reference")?;
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "reference duration must be > 0".to_string(),
            ));
        }
        check_words_sorted(&words)?;
        for w in &words {
            if w.end_ms > duration_ms {
                return Err(DriverError::Input(format!(
                    "word '{}' ends at {} but the reference is only {duration_ms} ms",
                    w.text, w.end_ms
                )));
            }
        }
        for e in &events {
            if e.at_ms > duration_ms {
                return Err(DriverError::Input(format!(
                    "event '{}' at {} ms is past the reference duration {duration_ms} ms",
                    e.note, e.at_ms
                )));
            }
            if let Some(i) = e.responds_to_word {
                if i >= words.len() {
                    return Err(DriverError::Input(format!(
                        "event '{}' responds to word index {i} but there are only {} words",
                        e.note,
                        words.len()
                    )));
                }
            }
        }
        self.duration_ms = duration_ms;
        self.reference_words = words;
        self.reference_events = events;
        self.state = State::ReferenceAnalysed;
        Ok(())
    }

    pub fn set_brief(&mut self, brief: Brief) -> Result<()> {
        self.require(State::ReferenceAnalysed, "set the brief")?;
        self.brief = Some(brief);
        self.state = State::Briefed;
        Ok(())
    }

    /// The new script. Its words carry the new timing: a rewritten
    /// argument moves the presentation with its meaning.
    pub fn set_script(&mut self, lines: Vec<ScriptLine>) -> Result<()> {
        self.require(State::Briefed, "set the script")?;
        if lines.is_empty() {
            return Err(DriverError::Input(
                "script must have at least one line".to_string(),
            ));
        }
        let mut last_end = 0u64;
        for line in &lines {
            for w in &line.words {
                if w.start_ms < last_end {
                    return Err(DriverError::Input(format!(
                        "script word '{}' starts at {} before the previous word ends at {last_end}",
                        w.text, w.start_ms
                    )));
                }
                last_end = w.end_ms;
            }
        }
        if last_end > self.duration_ms {
            // The new script may be shorter than the reference; it may not
            // run longer than the reference timeline it replaces.
            return Err(DriverError::Input(format!(
                "script runs to {last_end} ms but the timeline is only {} ms",
                self.duration_ms
            )));
        }
        self.script = lines;
        self.state = State::Scripted;
        Ok(())
    }

    /// Storyboard: scenes must tile the timeline exactly — contiguous,
    /// non-overlapping, covering [0, duration_ms]. Anchored words must
    /// exist in the script.
    pub fn build_storyboard(&mut self, scenes: Vec<Scene>) -> Result<()> {
        self.require(State::Scripted, "build the storyboard")?;
        if scenes.is_empty() {
            return Err(DriverError::Input(
                "storyboard must have at least one scene".to_string(),
            ));
        }
        let script_words: usize = self.script.iter().map(|l| l.words.len()).sum();
        let mut cursor = 0u64;
        for s in &scenes {
            if s.start_ms != cursor {
                return Err(DriverError::Input(format!(
                    "scene '{}' starts at {} ms but the timeline cursor is at {cursor} ms (gap or overlap)",
                    s.name, s.start_ms
                )));
            }
            for &i in &s.anchored_words {
                if i >= script_words {
                    return Err(DriverError::Input(format!(
                        "scene '{}' anchors word index {i} but the script has only {script_words} words",
                        s.name
                    )));
                }
            }
            cursor = s.end_ms;
        }
        if cursor != self.duration_ms {
            return Err(DriverError::Input(format!(
                "storyboard ends at {cursor} ms but the timeline is {} ms",
                self.duration_ms
            )));
        }
        self.scenes = scenes;
        self.state = State::Storyboarded;
        Ok(())
    }

    /// Build the render plan. Generation is never part of the plan: scenes
    /// are Lane A code-rendered scenes or caller-supplied clips.
    pub fn plan_render(&mut self, preset: &str, fps: u32) -> Result<RenderPlan> {
        let preset = lookup_preset(preset)?;
        let cap_ms = (preset.duration_cap_s * 1000.0) as u64;
        self.require(State::Storyboarded, "plan the render")?;
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input(format!(
                "fps {fps} is out of range 1..=120"
            )));
        }
        if self.duration_ms > cap_ms {
            return Err(DriverError::Input(format!(
                "duration {} ms exceeds the {} preset cap of {} ms; refused, never silently trimmed",
                self.duration_ms,
                preset.name,
                cap_ms
            )));
        }
        let frames_expected = self.duration_ms * u64::from(fps) / 1000;
        let plan = RenderPlan {
            duration_ms: self.duration_ms,
            aspect: self.brief.as_ref().expect("brief set").aspect,
            fps,
            frames_expected,
            scenes: self.scenes.clone(),
            captions_srt: true,
            loudness_lufs: -14.0,
            preset: preset.name,
        };
        self.plan = Some(plan.clone());
        self.state = State::RenderPlanned;
        Ok(plan)
    }

    /// Verify the rendered output from caller-supplied measurements.
    /// Any unmeasured value refuses with `NotMeasured` — never a fake pass.
    pub fn verify(&mut self, m: &VerifyMeasurements) -> Result<VerifyReport> {
        self.require(State::RenderPlanned, "verify the render")?;
        let plan = self.plan.as_ref().expect("plan set");
        let duration_ms = m
            .duration_ms
            .ok_or_else(|| DriverError::NotMeasured("duration was not measured".to_string()))?;
        let loudness = m
            .loudness_lufs
            .ok_or_else(|| DriverError::NotMeasured("loudness was not measured".to_string()))?;
        let frames = m
            .frames_rendered
            .ok_or_else(|| DriverError::NotMeasured("frame count was not measured".to_string()))?;
        let duration_ok = duration_ms.abs_diff(plan.duration_ms) <= 150;
        let loudness_ok = (loudness - plan.loudness_lufs).abs() <= 1.0;
        let frames_ok = frames == plan.frames_expected;
        let report = VerifyReport::from(vec![
            (
                format!(
                    "duration {duration_ms} ms within 150 ms of {} ms",
                    plan.duration_ms
                ),
                duration_ok,
            ),
            (
                format!("loudness {loudness} LUFS within 1 dB of -14 LUFS"),
                loudness_ok,
            ),
            (
                format!("frames {frames} == expected {}", plan.frames_expected),
                frames_ok,
            ),
        ]);
        self.state = State::Verified;
        Ok(report)
    }

    pub fn deliver(&mut self, report: &VerifyReport) -> Result<()> {
        self.require(State::Verified, "deliver")?;
        if !report.passed {
            return Err(DriverError::Input(
                "cannot deliver: verification did not pass".to_string(),
            ));
        }
        self.state = State::Delivered;
        Ok(())
    }

    /// One workflow, many variants: same structure, new subject / product /
    /// language / aspect. A variant never changes the event relationships.
    pub fn variant(
        &self,
        name: impl Into<String>,
        transforms: Vec<VariantTransform>,
        aspect: Aspect,
    ) -> Result<VariantPlan> {
        if self.state == State::Idle {
            return Err(DriverError::Input(
                "cannot make a variant before a reference is analysed".to_string(),
            ));
        }
        if transforms.is_empty() {
            return Err(DriverError::Input(
                "a variant needs at least one transformation lens".to_string(),
            ));
        }
        Ok(VariantPlan {
            name: name.into(),
            transforms,
            base_duration_ms: self.duration_ms,
            aspect,
        })
    }

    // ---- Honest refusals: never faked, never called. ----

    /// Paid generation models (Seedance / Veo / Kling / GPT Image / TTS
    /// voices / music). A workflow can be built from code-rendered
    /// visuals and supplied material without them.
    pub fn generate_media(&self, kind: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "generation model for {kind} is a paid third-party service; not called, no key, no spend cap"
        )))
    }

    /// "Make this with my face": rendering a supplied portrait as the
    /// presenter is identity-bearing generation. Not implemented here —
    /// the face is never used as a generation input.
    pub fn insert_face(&self, _portrait_path: &str) -> Result<()> {
        Err(DriverError::Unsupported(
            "face-based identity insertion ('make this with my face') is not implemented; a supplied portrait is never used as a generation input".to_string(),
        ))
    }

    /// The reference's footage and audio are analysis evidence only.
    /// Copying a third-party viral video's actual footage or audio into
    /// a clone is refused; only its structure is reused.
    pub fn copy_reference_footage(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "reference footage/audio is evidence only; copying third-party footage into a clone is refused".to_string(),
        ))
    }

    /// No speech engine or weights here. Transcripts are caller-supplied.
    pub fn transcribe(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "transcribe is unsupported: no Whisper/WhisperX engine or weights".to_string(),
        ))
    }

    // ---- Accessors (for tests / merge). ----

    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    pub fn reference_events(&self) -> &[Event] {
        &self.reference_events
    }

    pub fn is_delivered(&self) -> bool {
        self.state == State::Delivered
    }
}

impl Default for CloneProject {
    fn default() -> Self {
        Self::new()
    }
}

/// Request for the `hypit-clone` CLI / MCP tool.
///
/// Lawful parts only: the reference's structure (words + events) is
/// caller-supplied evidence; its footage/audio is never copied, and
/// face-based identity insertion is refused. No generation model is
/// called; variants only re-lens the same structure.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HypitRequest {
    pub reference_duration_ms: u64,
    pub words: Vec<Word>,
    pub events: Vec<Event>,
    pub brief: Brief,
    pub script: Vec<ScriptLine>,
    pub scenes: Vec<Scene>,
    #[serde(default)]
    pub variants: Vec<HypitVariantRequest>,
    pub preset: String,
    pub fps: u32,
    pub measurements: VerifyMeasurements,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; reference footage is never a render source and
    /// identity generation stays refused. Result carries
    /// measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

/// One variant of a clone project: same structure, new lens.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HypitVariantRequest {
    pub name: String,
    pub transforms: Vec<VariantTransform>,
    pub aspect: Aspect,
}

/// Result of a hypit-clone run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HypitResult {
    pub delivered: bool,
    pub variants: Vec<String>,
    pub render_plan: RenderPlan,
    pub verify_passed: bool,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_hypit_clone(req: HypitRequest) -> Result<HypitResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("hypit-clone")?;
    let mut p = CloneProject::new();
    p.analyse_reference(req.reference_duration_ms, req.words, req.events)?;
    p.set_brief(req.brief)?;
    p.set_script(req.script)?;
    p.build_storyboard(req.scenes)?;
    let mut variants = Vec::new();
    for v in req.variants {
        variants.push(p.variant(&v.name, v.transforms, v.aspect)?.name);
    }
    let plan = p.plan_render(&req.preset, req.fps)?;
    let report = p.verify(&req.measurements)?;
    p.deliver(&report)?;
    Ok(HypitResult {
            real_output,
        delivered: p.is_delivered(),
        variants,
        render_plan: plan,
        verify_passed: report.passed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Vec<Word> {
        vec![
            Word::new(0, 500, "Ronaldo").unwrap(),
            Word::new(500, 700, "is").unwrap(),
            Word::new(700, 1200, "D").unwrap(),
            Word::new(1200, 1800, "Messi").unwrap(),
            Word::new(1800, 2000, "is").unwrap(),
            Word::new(2000, 2600, "S").unwrap(),
        ]
    }

    fn events() -> Vec<Event> {
        vec![
            Event::new(EventKind::Reveal, 700, Some(2), "ranking board shows D"),
            Event::new(EventKind::Reveal, 2600, Some(5), "ranking board shows S"),
            Event::new(EventKind::Beat, 1300, None, "music drop"),
        ]
    }

    fn brief() -> Brief {
        Brief::new(
            "ranking video",
            "football fans",
            "Ali Studio",
            "en",
            Aspect::Vertical916,
        )
    }

    fn script_lines() -> Vec<ScriptLine> {
        vec![ScriptLine::new("Ronaldo is D, Messi is S", words()).unwrap()]
    }

    fn scenes() -> Vec<Scene> {
        vec![
            Scene::new("hook", SceneKind::Aroll, 0, 1300, vec![0, 1, 2]).unwrap(),
            Scene::new(
                "payoff",
                SceneKind::MotionGraphics,
                1300,
                2600,
                vec![3, 4, 5],
            )
            .unwrap(),
        ]
    }

    fn built() -> CloneProject {
        let mut p = CloneProject::new();
        p.analyse_reference(2600, words(), events()).unwrap();
        p.set_brief(brief()).unwrap();
        p.set_script(script_lines()).unwrap();
        p.build_storyboard(scenes()).unwrap();
        p
    }

    #[test]
    fn full_path_delivers() {
        let mut p = built();
        let plan = p.plan_render("reels", 30).unwrap();
        assert_eq!(plan.frames_expected, 78);
        assert_eq!(plan.loudness_lufs, -14.0);
        assert!(plan.captions_srt);
        let report = p.verify(&VerifyMeasurements::all(2600, -14.0, 78)).unwrap();
        assert!(report.passed);
        p.deliver(&report).unwrap();
        assert!(p.is_delivered());
    }

    #[test]
    fn event_past_duration_refused() {
        let mut p = CloneProject::new();
        let bad = vec![Event::new(EventKind::Cut, 9999, None, "too late")];
        let err = p.analyse_reference(2600, words(), bad).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn event_bad_word_index_refused() {
        let mut p = CloneProject::new();
        let bad = vec![Event::new(EventKind::Reveal, 100, Some(99), "no such word")];
        let err = p.analyse_reference(2600, words(), bad).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn overlapping_words_refused() {
        let bad = vec![
            Word::new(0, 600, "a").unwrap(),
            Word::new(500, 900, "b").unwrap(),
        ];
        let mut p = CloneProject::new();
        let err = p.analyse_reference(1000, bad, vec![]).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn storyboard_gap_refused() {
        let mut p = CloneProject::new();
        p.analyse_reference(2600, words(), events()).unwrap();
        p.set_brief(brief()).unwrap();
        p.set_script(script_lines()).unwrap();
        let gap = vec![
            Scene::new("a", SceneKind::Aroll, 0, 1000, vec![]).unwrap(),
            Scene::new("b", SceneKind::Aroll, 1500, 2600, vec![]).unwrap(),
        ];
        let err = p.build_storyboard(gap).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn storyboard_bad_anchor_refused() {
        let mut p = CloneProject::new();
        p.analyse_reference(2600, words(), events()).unwrap();
        p.set_brief(brief()).unwrap();
        p.set_script(script_lines()).unwrap();
        let bad = vec![Scene::new("a", SceneKind::Aroll, 0, 2600, vec![99]).unwrap()];
        let err = p.build_storyboard(bad).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn state_order_enforced() {
        let mut p = CloneProject::new();
        let err = p.set_brief(brief()).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        let err = p.plan_render("reels", 30).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn over_cap_refused_not_trimmed() {
        let mut p = CloneProject::new();
        p.analyse_reference(100_000, vec![Word::new(0, 500, "hi").unwrap()], vec![])
            .unwrap();
        p.set_brief(brief()).unwrap();
        p.set_script(vec![ScriptLine::new(
            "hi",
            vec![Word::new(0, 500, "hi").unwrap()],
        )
        .unwrap()])
            .unwrap();
        p.build_storyboard(vec![Scene::new(
            "only",
            SceneKind::Aroll,
            0,
            100_000,
            vec![],
        )
        .unwrap()])
            .unwrap();
        let err = p.plan_render("reels", 30).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn variant_keeps_structure() {
        let p = built();
        let v = p
            .variant(
                "tech founders",
                vec![VariantTransform::new(
                    Lens::Subject,
                    "football players",
                    "tech founders",
                )],
                Aspect::Vertical916,
            )
            .unwrap();
        assert_eq!(v.base_duration_ms, 2600);
        assert_eq!(v.transforms.len(), 1);
    }

    #[test]
    fn variant_needs_a_lens() {
        let p = built();
        let err = p.variant("empty", vec![], Aspect::Vertical916).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn generate_media_refused() {
        let p = built();
        for kind in ["video", "image", "audio", "voice"] {
            let err = p.generate_media(kind).unwrap_err();
            assert_eq!(err.mcp_kind(), "unsupported");
        }
    }

    #[test]
    fn insert_face_refused() {
        let p = built();
        let err = p.insert_face("portrait.jpg").unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn copy_reference_footage_refused() {
        let p = built();
        let err = p.copy_reference_footage().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn transcribe_refused() {
        let p = built();
        let err = p.transcribe().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn verify_unmeasured_is_not_measured() {
        let mut p = built();
        p.plan_render("reels", 30).unwrap();
        let m = VerifyMeasurements {
            duration_ms: Some(2600),
            loudness_lufs: None,
            frames_rendered: Some(78),
        };
        let err = p.verify(&m).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn verify_failed_blocks_delivery() {
        let mut p = built();
        p.plan_render("reels", 30).unwrap();
        let report = p.verify(&VerifyMeasurements::all(3000, -14.0, 78)).unwrap();
        assert!(!report.passed);
        let err = p.deliver(&report).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn render_plan_command_has_loudness() {
        let mut p = built();
        let plan = p.plan_render("shorts", 30).unwrap();
        let cmd = plan.ffmpeg_command("out.mp4");
        assert!(cmd.contains("loudnorm=I=-14"));
        assert!(cmd.contains("1080x1920"));
        assert!(cmd.contains("out.mp4"));
    }
}
