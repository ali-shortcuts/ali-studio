//! Rust-form re-expression of Vedit's workflow shape.
//!
//! Original Rust code, std-only, zero crates.io deps. This is NOT a port of
//! Vedit's Python code: it re-expresses the workflow (analyze -> autocut ->
//! EDL -> render -> publish kit) as Rust state machines over the same
//! concepts Ali Studio already has (Timeline v0.2, silence-trim, SRT
//! caption, loudness, export). The repo itself was never run, installed or
//! imported here (its content failed an execution-risk check); all facts
//! come from plain reading of README.md, SKILL.md and references/edl.md.

pub mod autocut;
pub mod edl;
pub mod render;
pub mod shorts;
pub mod thumbs;

pub use super::{Result, TimeRangeMs};
/// DEDUP (Agent U merge): the work-dir `ErrorKind` enum and
/// `VeditError` struct (`{kind, message}` + `new`/`input`/
/// `unsupported`/`not_measured` constructors) are dropped — errors
/// are the crate's single `driver_common::DriverError` (7 MCP kinds).
/// `VeditError` is kept as an alias so existing call sites keep
/// working after the mechanical rename below (`VeditError::Input(`
/// -> `VeditError::Input(`, etc.). The work-dir `TimeRangeMs`
/// (which allowed empty ranges) is dropped too — the shared
/// `rust_form::TimeRangeMs` is used; no vedit path builds an empty
/// range (word/range/duration clips all have end > start).
/// The work-dir `Word` (index + filler/flub flags + speaker) is a
/// genuinely different shape from the shared `Word`, so it is kept
/// under its own name, `VeditWord`.
pub use crate::driver_common::DriverError as VeditError;

/// One word of a caller-supplied transcript. Transcribe itself is
/// `Unsupported` (no speech model here); words are always supplied by the
/// caller, never invented.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VeditWord {
    /// Word index in the transcript (Vedit's `#120` numbering).
    pub index: u32,
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Hard filler (`{um}` in Vedit's transcript): always cuttable.
    #[serde(default)]
    pub hard_filler: bool,
    /// Soft filler (`(like)`): cut only where it is really filler.
    #[serde(default)]
    pub soft_filler: bool,
    /// Vedit marks a sentence that repeats soon after as a possible
    /// flubbed take; the FIRST occurrence is the flub.
    #[serde(default)]
    pub flubbed_take: bool,
    #[serde(default)]
    pub speaker: Option<String>,
}

impl VeditWord {
    pub fn new(index: u32, text: impl Into<String>, start_ms: u64, end_ms: u64) -> Self {
        Self {
            index,
            text: text.into(),
            start_ms,
            end_ms,
            hard_filler: false,
            soft_filler: false,
            flubbed_take: false,
            speaker: None,
        }
    }
}

/// A caller-supplied word-level transcript for one source.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Transcript {
    pub source: String,
    #[serde(default)]
    pub words: Vec<VeditWord>,
    /// Pauses in milliseconds, one per gap between consecutive words
    /// (index i is the pause AFTER word i). Caller-supplied.
    #[serde(default)]
    pub pauses_after_ms: Vec<u64>,
}

impl Transcript {
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            words: Vec::new(),
            pauses_after_ms: Vec::new(),
        }
    }

    pub fn word_range_ms(&self, first: u32, last: u32) -> Result<TimeRangeMs> {
        if first > last {
            return Err(VeditError::Input("word range first > last".to_string()));
        }
        let first_w = self
            .words
            .iter()
            .find(|w| w.index == first)
            .ok_or_else(|| {
                VeditError::Input(format!("word #{first} not in transcript {}", self.source))
            })?;
        let last_w = self.words.iter().find(|w| w.index == last).ok_or_else(|| {
            VeditError::Input(format!("word #{last} not in transcript {}", self.source))
        })?;
        TimeRangeMs::new(first_w.start_ms, last_w.end_ms)
    }

    /// Pause after word `index` (0 if unknown).
    pub fn pause_after_ms(&self, index: u32) -> u64 {
        let pos = self.words.iter().position(|w| w.index == index);
        match pos {
            Some(p) if p < self.pauses_after_ms.len() => self.pauses_after_ms[p],
            _ => 0,
        }
    }
}

/// Vedit platform preset (README preset table). Values are the documented
/// ones: max pause, caption style, loudness target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Preset {
    Youtube,
    Shorts,
    Tiktok,
    Reels,
    Square,
    Podcast,
    Tutorial,
    Clean,
}

impl Preset {
    pub fn name(&self) -> &'static str {
        match self {
            Preset::Youtube => "youtube",
            Preset::Shorts => "shorts",
            Preset::Tiktok => "tiktok",
            Preset::Reels => "reels",
            Preset::Square => "square",
            Preset::Podcast => "podcast",
            Preset::Tutorial => "tutorial",
            Preset::Clean => "clean",
        }
    }
    /// Output aspect; `None` means keep the source aspect.
    pub fn aspect(&self) -> Option<&'static str> {
        match self {
            Preset::Shorts | Preset::Tiktok | Preset::Reels => Some("9:16"),
            Preset::Square => Some("1:1"),
            _ => None,
        }
    }
    /// Max pause kept, in milliseconds (from the README table).
    pub fn max_pause_ms(&self) -> u64 {
        match self {
            Preset::Youtube => 450,
            Preset::Shorts => 280,
            Preset::Tiktok => 250,
            Preset::Reels => 280,
            Preset::Square => 350,
            Preset::Podcast => 800,
            Preset::Tutorial => 500,
            Preset::Clean => 450,
        }
    }
    /// Caption style; `None` = no captions.
    pub fn caption_style(&self) -> Option<&'static str> {
        match self {
            Preset::Youtube | Preset::Podcast | Preset::Tutorial => Some("clean"),
            Preset::Shorts | Preset::Tiktok | Preset::Reels => Some("pop"),
            Preset::Square => Some("box"),
            Preset::Clean => None,
        }
    }
    /// Loudness target in LUFS.
    pub fn target_lufs(&self) -> i32 {
        match self {
            Preset::Podcast => -16,
            _ => -14,
        }
    }
    /// Podcast keeps fillers; the rest cut them.
    pub fn keep_fillers(&self) -> bool {
        matches!(self, Preset::Podcast)
    }

    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "youtube" => Ok(Preset::Youtube),
            "shorts" => Ok(Preset::Shorts),
            "tiktok" => Ok(Preset::Tiktok),
            "reels" => Ok(Preset::Reels),
            "square" => Ok(Preset::Square),
            "podcast" => Ok(Preset::Podcast),
            "tutorial" => Ok(Preset::Tutorial),
            "clean" => Ok(Preset::Clean),
            other => Err(VeditError::Input(format!("unknown preset '{other}'"))),
        }
    }
}

/// Refusal for the one thing Vedit needs first and Ali Studio does not
/// have yet: a word-level transcript. No model weights are downloaded
/// here; transcribe stays Unsupported until a Whisper/WhisperX engine
/// with weights exists.
pub fn transcribe() -> Result<Transcript> {
    Err(VeditError::Unsupported(
        "transcribe: no Whisper/WhisperX engine or model weights in this VM; \
         supply a caller-provided word-level transcript instead"
            .to_string(),
    ))
}

/// CLI request for one vedit-edit run. The transcript is always
/// caller-supplied (transcribe stays `Unsupported`); the EDL is
/// either drafted by `autocut` from the first transcript or built
/// from the caller-supplied clips. Optional shorts moments and
/// thumbnail frames run the same transcript through `pick_shorts`
/// and `pick_thumbnail`.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct VeditRequest {
    pub transcripts: Vec<Transcript>,
    /// Preset name (`youtube` / `shorts` / `tiktok` / `reels` /
    /// `square` / `podcast` / `tutorial` / `clean`).
    pub preset: String,
    pub output_path: String,
    /// Draft the EDL with autocut instead of using `clips`.
    #[serde(default)]
    pub autocut: bool,
    #[serde(default)]
    pub clips: Vec<edl::Clip>,
    /// Shorts moments to pick from the first transcript, if any.
    #[serde(default)]
    pub shorts_moments: Vec<shorts::ShortMoment>,
    /// Thumbnail candidate frames, if any.
    #[serde(default)]
    pub thumb_frames: Vec<thumbs::FrameScore>,
    /// Measured render duration (ms) for verification, if a render
    /// already exists. Without it the render is unverified.
    #[serde(default)]
    pub measured_duration_ms: Option<u64>,
    /// Measured loudness (LUFS) for verification, if measured.
    #[serde(default)]
    pub measured_lufs: Option<f64>,
    /// Round 4 opt-in real render (default false = plan only);
    /// reuses the existing `output_path` as the render output.
    #[serde(default)]
    pub execute_real: bool,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default)]
    pub real_frames: Vec<crate::rust_form::real_render::RealFrame>,
    #[serde(default)]
    pub real_clips: Vec<crate::rust_form::real_render::RealClip>,
    #[serde(default)]
    pub real_transitions: Vec<crate::rust_form::real_render::RealTransition>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub real_width: Option<u32>,
    #[serde(default)]
    pub real_height: Option<u32>,
    #[serde(default)]
    pub real_vertical: bool,
    #[serde(default)]
    pub real_effects: Vec<crate::rust_form::real_render::RealEffect>,
}

/// Result of a vedit-edit run. `render_verified` is None when no
/// measurement was supplied — unmeasured, never a fake pass.
#[derive(Debug, Clone, serde::Serialize)]
pub struct VeditResult {
    pub clips: usize,
    pub output_duration_ms: u64,
    pub render_plan: render::RenderPlan,
    pub render_verified: Option<bool>,
    pub shorts: Vec<edl::Edl>,
    pub thumbnail_at_ms: Option<u64>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

/// Run the vedit shape end to end: transcript -> autocut or
/// caller-supplied clips -> EDL validate -> render plan -> verify
/// (if measured) -> optional shorts + thumbnail pick. Video/image
/// overlays are refused `Unsupported` by EDL validation (no overlay
/// image driver yet); face detection for thumbnails is refused
/// likewise — frame scores are caller-supplied measurements.
/// Rust-form workflow shape, NOT a port of Vedit's Python code.
pub fn run_vedit_edit(req: VeditRequest) -> Result<VeditResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = crate::rust_form::real_render::execute_generic(
        "vedit-edit", req.execute_real, &req.source_path,
        &Some(req.output_path.clone()), &req.work_dir,
        &req.real_frames, &req.real_clips, &req.real_transitions,
        &req.audio_path, req.real_width, req.real_height,
        req.real_vertical, &req.real_effects)?;
    if req.transcripts.is_empty() {
        return Err(VeditError::Input(
            "vedit-edit needs at least one caller-supplied transcript".to_string(),
        ));
    }
    let preset = Preset::from_name(&req.preset)?;
    let edl = if req.autocut {
        autocut::autocut(&req.transcripts[0], preset, &req.output_path)?
    } else {
        let mut edl = edl::Edl::new(&req.output_path, preset);
        edl.clips = req.clips;
        edl
    };
    let plan = render::plan(&edl, &req.transcripts)?;
    let render_verified = match req.measured_duration_ms {
        Some(dur) => {
            render::verify(&plan, Some(dur), req.measured_lufs)?;
            Some(true)
        }
        None => None,
    };
    let shorts = if req.shorts_moments.is_empty() {
        Vec::new()
    } else {
        shorts::pick_shorts(&req.transcripts[0], &req.shorts_moments, preset)?
    };
    let thumbnail_at_ms = if req.thumb_frames.is_empty() {
        None
    } else {
        Some(thumbs::pick_thumbnail(&req.thumb_frames)?)
    };
    Ok(VeditResult {
            real_output,
        clips: plan.clips.len(),
        output_duration_ms: plan.total_ms,
        render_plan: plan,
        render_verified,
        shorts,
        thumbnail_at_ms,
    })
}
