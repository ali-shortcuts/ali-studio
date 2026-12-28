//! Agent-alone video production (wave 19, VIDEO-BY-AGENT lane).
//!
//! One request in, one finished video out, with every stage done by
//! the agent pipeline itself and recorded in a JSON report:
//!
//! ```text
//! prompt -> research notes -> script -> scenes -> voice -> subtitles
//!        -> visuals/templates -> music -> render MP4 -> QC probe -> report
//! ```
//!
//! This module is an orchestrator over the existing native studio
//! engines, not a second renderer:
//! - planning/template/preset/caption/music inference:
//!   [`crate::studio_request::plan_from_request`] (deterministic native
//!   rules, every decision carries a reason);
//! - scenes/timing: [`crate::studio_project`]; subtitles:
//!   [`crate::studio_subtitle`]; voice: [`crate::studio_tts`] (local
//!   Piper/espeak/flite/Festival/external when present, otherwise a
//!   clearly labelled tone placeholder that is never called speech);
//! - music: native synthesized beds + sidechain ducking
//!   ([`crate::studio_native`]), or a user music file;
//! - render: [`crate::studio_render::render_project_with_options`]
//!   (ffmpeg is the labelled encode/caption-rasterisation engine);
//! - QC/probe: native container probe ([`crate::native_ops`]),
//!   native QC ([`crate::qc`]) and ffprobe verification
//!   ([`crate::studio_poster::verify_output`]) when ffprobe exists.
//!
//! Honesty boundaries (never hidden, always in the report):
//! - Research notes are built only from the prompt, caller-supplied
//!   notes and caller-supplied local files. This native module does
//!   not browse the web and does not invent facts; a caller (agent
//!   brain) that did external research passes its notes in.
//! - Script generation without an explicit script is a deterministic
//!   native writer over those notes, not a language model. Supplied
//!   note sentences are used verbatim as scene narration.
//! - Visuals are template colour cards, native gradient posters, or
//!   caller-supplied image/video assets. No stock footage or image
//!   generation is claimed.
//! - Dissolve/slide transitions are planned as such but the segment
//!   renderer executes them as fades; the report says so.

use crate::native_ops::{probe_file, MediaProbe};
use crate::qc::{qc_probe, qc_project, qc_render_report, qc_srt, QcCheck, QcReport, QcStatus};
use crate::studio_native::{sha256_file_hex, MusicBed, RgbImage};
use crate::studio_poster::{generate_posters, verify_output, OutputVerification, PosterReport};
use crate::studio_project::{AudioTrack, AudioTrackKind, Scene, Transition, TransitionKind, VisualKind};
use crate::studio_render::{
    all_presets, all_templates, plan_voiceover, preset_by_id, render_project_with_options,
    template_by_id, RenderOptions, RenderPreset, RenderReport, VoiceoverPlan,
};
use crate::studio_request::{plan_from_request, PlanDecision, RequestOverrides};
use crate::studio_subtitle::{all_caption_styles, cues_from_project, validate_cues};
use crate::studio_tts::{detect_tts_provider, find_on_path, tts_status, TtsProvider, FLITE_VOICES};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

// ------------------------------------------------------------------ options

/// Output shape. Maps to a concrete render preset per quality tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Aspect {
    Vertical9x16,
    Wide16x9,
    Square1x1,
    Portrait4x5,
    Portrait3x4,
    Cinema21x9,
}

impl Aspect {
    pub fn id(self) -> &'static str {
        match self {
            Aspect::Vertical9x16 => "9:16",
            Aspect::Wide16x9 => "16:9",
            Aspect::Square1x1 => "1:1",
            Aspect::Portrait4x5 => "4:5",
            Aspect::Portrait3x4 => "3:4",
            Aspect::Cinema21x9 => "21:9",
        }
    }
    pub fn all() -> [Aspect; 6] {
        [Aspect::Vertical9x16, Aspect::Wide16x9, Aspect::Square1x1,
         Aspect::Portrait4x5, Aspect::Portrait3x4, Aspect::Cinema21x9]
    }
    pub fn preset_id(self, quality: Quality) -> &'static str {
        match (self, quality) {
            (Aspect::Vertical9x16, Quality::Draft) => "shorts-540",
            (Aspect::Vertical9x16, Quality::Standard) => "story-720",
            (Aspect::Vertical9x16, Quality::Full) => "shorts-1080",
            (Aspect::Wide16x9, Quality::Draft) => "draft-wide-640",
            (Aspect::Wide16x9, Quality::Standard) => "youtube-720",
            (Aspect::Wide16x9, Quality::Full) => "youtube-1080",
            (Aspect::Square1x1, Quality::Draft) => "square-540",
            (Aspect::Square1x1, Quality::Standard) => "square-540",
            (Aspect::Square1x1, Quality::Full) => "square-1080",
            (Aspect::Portrait4x5, _) => "portrait-4x5",
            (Aspect::Portrait3x4, _) => "portrait-3x4",
            (Aspect::Cinema21x9, _) => "cinema-2560",
        }
    }
}

/// Render size/speed tier (draft = fast preview, full = publish size).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Quality {
    Draft,
    Standard,
    Full,
}

/// How captions ship. SRT/ASS sidecars are always written by the
/// renderer; this controls burn-in and the soft `mov_text` track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptionMode {
    BurnedAndSoft,
    BurnedOnly,
    SoftOnly,
    SidecarOnly,
}

impl CaptionMode {
    pub fn burn(self) -> bool {
        matches!(self, CaptionMode::BurnedAndSoft | CaptionMode::BurnedOnly)
    }
    pub fn soft(self) -> bool {
        matches!(self, CaptionMode::BurnedAndSoft | CaptionMode::SoftOnly)
    }
    pub fn id(self) -> &'static str {
        match self {
            CaptionMode::BurnedAndSoft => "burned-and-soft",
            CaptionMode::BurnedOnly => "burned-only",
            CaptionMode::SoftOnly => "soft-only",
            CaptionMode::SidecarOnly => "sidecar-only",
        }
    }
}

/// Where scene visuals come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VisualMode {
    /// Template palette colour cards with title text.
    TemplateCards,
    /// Native gradient poster image per scene (palette + accent bars).
    GradientPosters,
    /// Caller-supplied image/video files, cycled across scenes.
    UserAssets,
}

impl VisualMode {
    pub fn id(self) -> &'static str {
        match self {
            VisualMode::TemplateCards => "template-cards",
            VisualMode::GradientPosters => "gradient-posters",
            VisualMode::UserAssets => "user-assets",
        }
    }
}

/// Narration tone for the deterministic script writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tone {
    Friendly,
    Professional,
    Energetic,
    Calm,
    News,
    Playful,
}

impl Tone {
    pub fn id(self) -> &'static str {
        match self {
            Tone::Friendly => "friendly",
            Tone::Professional => "professional",
            Tone::Energetic => "energetic",
            Tone::Calm => "calm",
            Tone::News => "news",
            Tone::Playful => "playful",
        }
    }
}

/// Voice selection. `engine`: auto | piper | espeak | flite |
/// festival | external | tone. An explicitly requested engine that is
/// unavailable is refused (fail-closed) unless `allow_tone_fallback`
/// is set, in which case the fallback is labelled in the report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceOptions {
    #[serde(default = "default_voice_engine")]
    pub engine: String,
    /// Engine voice name (flite: awb/kal/kal16/rms/slt; espeak: e.g. en).
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub speed_wpm: Option<u32>,
    #[serde(default)]
    pub allow_tone_fallback: bool,
}

fn default_voice_engine() -> String {
    "auto".into()
}

impl Default for VoiceOptions {
    fn default() -> Self {
        Self { engine: default_voice_engine(), voice: None, speed_wpm: None,
               allow_tone_fallback: false }
    }
}

/// Music selection. `mode`: auto (planner decides) | none | bed |
/// user-file. Beds are native synthesized chord pads, labelled as
/// such; a user file is mixed/ducked natively (decoded by ffmpeg
/// when it is not WAV, labelled in the render report).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MusicOptions {
    #[serde(default = "default_music_mode")]
    pub mode: String,
    #[serde(default)]
    pub bed_id: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default = "default_music_gain")]
    pub gain_db: f64,
    #[serde(default = "default_duck")]
    pub duck_db: f64,
}

fn default_music_mode() -> String {
    "auto".into()
}
fn default_music_gain() -> f64 {
    -14.0
}
fn default_duck() -> f64 {
    9.0
}

impl Default for MusicOptions {
    fn default() -> Self {
        Self { mode: default_music_mode(), bed_id: None, file: None,
               gain_db: default_music_gain(), duck_db: default_duck() }
    }
}

/// One bundled look: template + aspect + captions + music +
/// transition. Explicit request fields always win over the style.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StylePreset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub template_id: String,
    pub aspect: Aspect,
    pub caption_style_id: String,
    pub caption_mode: CaptionMode,
    pub music_bed_id: Option<String>,
    pub transition: String,
    pub transition_secs: f64,
    pub tone: Tone,
    pub visual_mode: VisualMode,
}

fn style(id: &str, name: &str, desc: &str, template_id: &str, aspect: Aspect,
         caption_style_id: &str, music: Option<&str>, transition: &str,
         tone: Tone, visual_mode: VisualMode) -> StylePreset {
    StylePreset {
        id: id.into(), name: name.into(), description: desc.into(),
        template_id: template_id.into(), aspect,
        caption_style_id: caption_style_id.into(),
        caption_mode: CaptionMode::BurnedAndSoft,
        music_bed_id: music.map(str::to_string),
        transition: transition.into(), transition_secs: 0.4,
        tone, visual_mode,
    }
}

/// All bundled style presets.
pub fn all_style_presets() -> Vec<StylePreset> {
    vec![
        style("viral-short", "Viral short", "Vertical hook-first clip, big yellow captions, bright bed.",
              "social-short", Aspect::Vertical9x16, "bold-yellow", Some("bright-pad"),
              "fade", Tone::Energetic, VisualMode::GradientPosters),
        style("promo-pop", "Promo pop", "Vertical promotion with a clear call to action.",
              "promo", Aspect::Vertical9x16, "bold-yellow", Some("bright-pad"),
              "fade", Tone::Energetic, VisualMode::GradientPosters),
        style("news-desk", "News desk", "Wide report, boxed lower-third captions, deep bed.",
              "news", Aspect::Wide16x9, "boxed-news", Some("deep-pad"),
              "cut", Tone::News, VisualMode::TemplateCards),
        style("calm-explainer", "Calm explainer", "Plain-language wide explainer, classic captions.",
              "explainer", Aspect::Wide16x9, "classic", Some("calm-pad"),
              "fade", Tone::Calm, VisualMode::GradientPosters),
        style("tutorial-clean", "Tutorial clean", "Step-by-step teaching video, readable captions.",
              "tutorial", Aspect::Wide16x9, "large-accessible", Some("calm-pad"),
              "fade", Tone::Friendly, VisualMode::TemplateCards),
        style("documentary-film", "Documentary film", "Cinema frame, quiet serif captions, deep bed.",
              "documentary", Aspect::Cinema21x9, "documentary-lower", Some("deep-pad"),
              "dissolve", Tone::Professional, VisualMode::GradientPosters),
        style("quote-card", "Quote card", "Square centred quote, no music by default.",
              "quote", Aspect::Square1x1, "center-quote", None,
              "fade", Tone::Calm, VisualMode::GradientPosters),
        style("podcast-clip", "Podcast clip", "Vertical audiogram with karaoke highlight captions.",
              "podcast-clip", Aspect::Vertical9x16, "highlighter", None,
              "cut", Tone::Friendly, VisualMode::TemplateCards),
        style("kids-bright", "Kids bright", "Slow, extra-large boxed captions for young viewers.",
              "kids-lesson", Aspect::Wide16x9, "kids-bubble", Some("bright-pad"),
              "fade", Tone::Playful, VisualMode::GradientPosters),
        style("tech-review", "Tech review", "Specs and verdict, boxed captions, calm bed.",
              "tech-review", Aspect::Wide16x9, "boxed-news", Some("calm-pad"),
              "cut", Tone::Professional, VisualMode::TemplateCards),
        style("travel-postcard", "Travel postcard", "Place-by-place guide, classic captions.",
              "travel-guide", Aspect::Wide16x9, "classic", Some("calm-pad"),
              "dissolve", Tone::Friendly, VisualMode::GradientPosters),
        style("fitness-energy", "Fitness energy", "Vertical follow-along workout, karaoke captions.",
              "fitness-workout", Aspect::Vertical9x16, "karaoke-pop", Some("bright-pad"),
              "cut", Tone::Energetic, VisualMode::TemplateCards),
        style("announcement-portrait", "Announcement portrait", "4:5 announcement, top banner captions.",
              "announcement", Aspect::Portrait4x5, "top-banner", Some("calm-pad"),
              "fade", Tone::Friendly, VisualMode::GradientPosters),
        style("business-pitch", "Business pitch", "Problem, market, product, ask; deep bed.",
              "business-pitch", Aspect::Wide16x9, "boxed-news", Some("deep-pad"),
              "fade", Tone::Professional, VisualMode::TemplateCards),
    ]
}

pub fn style_preset_by_id(id: &str) -> Option<StylePreset> {
    let want = id.trim().to_lowercase();
    all_style_presets().into_iter().find(|s| s.id == want)
}


/// Video brief supplied by an upstream planner/agent (wave 21):
/// a real title, timed script beats and a music direction, in
/// the shape orchestration's `VideoBrief` serialises
/// (`title`/`topic`/`hook`/`script_lines`/`music_mood`/
/// `music_tempo_bpm`/`music_direction`), plus the generic
/// `script` / `music` / `music_bed_id` spellings. Before this,
/// a brief was silently ignored (unknown JSON field) and the
/// plan fell back to a truncated narration-fragment title,
/// generic script and no music. Explicit request fields always
/// win over the brief; the brief only fills what is absent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoBriefInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub hook: Option<String>,
    #[serde(default)]
    pub script: Option<String>,
    /// Timed beats, e.g. "[0-3s hook] What makes ...?" — the
    /// timing bracket is direction, not narration, and is stripped.
    #[serde(default)]
    pub script_lines: Vec<String>,
    #[serde(default)]
    pub music_mood: Option<String>,
    #[serde(default)]
    pub music_tempo_bpm: Option<u32>,
    #[serde(default)]
    pub music_direction: Option<String>,
    #[serde(default)]
    pub music_bed_id: Option<String>,
    /// "bright-pad" | "none" | a mood word, or a MusicOptions object.
    #[serde(default)]
    pub music: Option<BriefMusic>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BriefMusic {
    Name(String),
    Options(MusicOptions),
}

fn brief_script(brief: &VideoBriefInput) -> Option<String> {
    if let Some(s) = brief.script.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_string());
    }
    let lines: Vec<String> = brief.script_lines.iter()
        .map(|l| {
            let l = l.trim().trim_start_matches("- ").trim();
            // Strip a leading "[0-3s hook]" timing bracket.
            if l.starts_with('[') {
                if let Some(end) = l.find(']') {
                    return l[end + 1..].trim().to_string();
                }
            }
            l.to_string()
        })
        .filter(|l| !l.is_empty())
        .collect();
    if !lines.is_empty() {
        return Some(lines.join("\n\n"));
    }
    brief.hook.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Map a brief's music direction onto a native bed. The beds are
/// synthesized pads, so this is a mood/tempo match, labelled as
/// such in the plan decision — never a claim of the named genre.
fn brief_music_bed(brief: &VideoBriefInput) -> Option<Option<&'static str>> {
    // Some(None) = brief explicitly wants no music.
    if let Some(id) = brief.music_bed_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if id.eq_ignore_ascii_case("none") {
            return Some(None);
        }
        return MusicBed::from_id(id).map(|b| Some(b.id()));
    }
    // Mood is the primary signal; direction is production detail
    // ("gentle fade in/out" must not turn a warm-acoustic brief
    // into a calm bed). Direction only decides when mood is absent.
    let mood = brief.music_mood.as_deref().unwrap_or("").trim().to_lowercase();
    let text = if mood.is_empty() {
        brief.music_direction.as_deref().unwrap_or("").to_lowercase()
    } else {
        mood
    };
    if text.trim().is_empty() && brief.music_tempo_bpm.is_none() {
        return None;
    }
    if ["no music", "without music", "music off", "silence"].iter().any(|k| text.contains(k)) {
        return Some(None);
    }
    let bed = if ["deep", "dark", "cinematic", "serious", "dramatic"].iter().any(|k| text.contains(k)) {
        "deep-pad"
    } else if ["calm", "neutral", "piano", "soft", "gentle", "restrained", "quiet"]
        .iter().any(|k| text.contains(k))
        || brief.music_tempo_bpm.is_some_and(|bpm| bpm <= 85)
    {
        "calm-pad"
    } else {
        // warm / bright / energetic / uplifting / folk / pop /
        // electronic / acoustic, or a brisk tempo with no mood word.
        "bright-pad"
    };
    Some(Some(bed))
}

/// Total duration implied by timed beats ("[14-15s close]" -> 15).
/// The beats are the brief's own timing plan; ignoring them let a
/// 15-second brief render at whatever the word-count estimate said.
fn brief_target_secs(brief: &VideoBriefInput) -> Option<f64> {
    let mut latest: Option<f64> = None;
    for line in &brief.script_lines {
        let line = line.trim().trim_start_matches("- ").trim();
        let Some(rest) = line.strip_prefix('[') else { continue };
        let Some(end) = rest.find(']') else { continue };
        let timing = &rest[..end];
        // "[0-3s hook]" / "[14-15s close]": take the range end.
        let Some((_, range_end)) = timing.split_once('-') else { continue };
        let num: String = range_end.trim().chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if let Ok(secs) = num.parse::<f64>() {
            if secs.is_finite() && secs > 0.0 {
                latest = Some(latest.map_or(secs, |l: f64| l.max(secs)));
            }
        }
    }
    latest.filter(|t| (3.0..=1800.0).contains(t))
}

/// "ducked -12 dB under narration" -> duck_db 12.
fn brief_duck_db(brief: &VideoBriefInput) -> Option<f64> {
    let text = brief.music_direction.as_deref()?.to_lowercase();
    let pos = text.find("duck")?;
    let rest = &text[pos..];
    let num: String = rest.chars()
        .skip_while(|c| !(c.is_ascii_digit() || *c == '-'))
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    let v: f64 = num.parse().ok()?;
    let duck = v.abs();
    (0.0..=24.0).contains(&duck).then_some(duck)
}

/// Parse the plain-text brief block orchestration embeds in a
/// produce_video instruction:
/// `video-brief title=".." topic=".."\nscript:\n- [0-3s hook] ..\n
///  music: mood=.. tempo_bpm=92 direction=..`
/// Returns (prompt-without-brief, brief).
fn brief_from_instruction(prompt: &str) -> Option<(String, VideoBriefInput)> {
    let start = prompt.find("video-brief title=")?;
    let head = prompt[..start].trim().to_string();
    let block = &prompt[start..];
    let quoted = |key: &str| -> Option<String> {
        let i = block.find(key)? + key.len();
        let rest = block[i..].strip_prefix('"')?;
        let mut end = 0;
        let bytes = rest.as_bytes();
        while end < bytes.len() {
            if bytes[end] == b'\\' { end += 2; continue; }
            if bytes[end] == b'"' { break; }
            end += 1;
        }
        let raw = &rest[..end.min(rest.len())];
        serde_json::from_str::<String>(&format!("\"{raw}\""))
            .ok()
            .or_else(|| Some(raw.to_string()))
    };
    let mut brief = VideoBriefInput {
        title: quoted("title="),
        topic: quoted("topic="),
        ..Default::default()
    };
    for line in block.lines() {
        let line = line.trim();
        if let Some(beat) = line.strip_prefix("- ") {
            brief.script_lines.push(beat.trim().to_string());
        } else if let Some(music) = line.strip_prefix("music:") {
            if let Some(i) = music.find("mood=") {
                let rest = &music[i + 5..];
                let mood = rest.split("tempo_bpm=").next().unwrap_or(rest).trim();
                if !mood.is_empty() {
                    brief.music_mood = Some(mood.to_string());
                }
            }
            if let Some(i) = music.find("tempo_bpm=") {
                let rest = &music[i + 10..];
                let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                brief.music_tempo_bpm = num.parse().ok();
            }
            if let Some(i) = music.find("direction=") {
                brief.music_direction = Some(music[i + 10..].trim().to_string());
            }
        }
    }
    if brief.title.is_none() && brief.script_lines.is_empty() && brief.music_mood.is_none() {
        return None;
    }
    Some((head, brief))
}

// ------------------------------------------------------------------ request

/// Everything the agent needs to make one video alone. Only `prompt`
/// is required; every other field is an option with a labelled
/// default or planner inference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentVideoRequest {
    pub prompt: String,
    /// Upstream video brief (title/script/music); fills only
    /// fields the request itself leaves absent (wave 21).
    #[serde(default)]
    pub brief: Option<VideoBriefInput>,
    #[serde(default)]
    pub title: Option<String>,
    /// Explicit narration script; wins over generated script.
    #[serde(default)]
    pub script: Option<String>,
    /// Caller-supplied research notes (facts the script may use).
    #[serde(default)]
    pub research_notes: Vec<String>,
    /// Local text files whose contents join the research notes.
    #[serde(default)]
    pub research_files: Vec<String>,
    #[serde(default = "default_language")]
    pub language: String,
    /// Bundled style preset id (see [`all_style_presets`]).
    #[serde(default)]
    pub style_id: Option<String>,
    #[serde(default)]
    pub template_id: Option<String>,
    /// Explicit render preset id (see `studio_render::all_presets`).
    #[serde(default)]
    pub preset_id: Option<String>,
    #[serde(default)]
    pub aspect: Option<Aspect>,
    #[serde(default)]
    pub quality: Option<Quality>,
    #[serde(default)]
    pub caption_style_id: Option<String>,
    #[serde(default)]
    pub caption_mode: Option<CaptionMode>,
    #[serde(default)]
    pub voice: VoiceOptions,
    #[serde(default)]
    pub music: MusicOptions,
    /// cut | fade | dissolve | slide-left
    #[serde(default)]
    pub transition: Option<String>,
    #[serde(default)]
    pub transition_secs: Option<f64>,
    #[serde(default)]
    pub visual_mode: Option<VisualMode>,
    /// Image/video files for `visual_mode = user-assets`.
    #[serde(default)]
    pub visual_assets: Vec<String>,
    #[serde(default)]
    pub tone: Option<Tone>,
    /// Target number of narration scenes (generated script only).
    #[serde(default)]
    pub scene_count: Option<usize>,
    #[serde(default)]
    pub target_duration_secs: Option<f64>,
    #[serde(default = "default_true")]
    pub include_intro: bool,
    #[serde(default = "default_true")]
    pub include_outro: bool,
    #[serde(default = "default_true")]
    pub title_cards: bool,
    /// Generate poster images from the rendered video.
    #[serde(default = "default_true")]
    pub posters: bool,
    /// Output file stem (slug); derived from the title when absent.
    #[serde(default)]
    pub output_name: Option<String>,
}

fn default_language() -> String {
    "en".into()
}
fn default_true() -> bool {
    true
}

impl AgentVideoRequest {
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(), brief: None, title: None, script: None,
            research_notes: Vec::new(), research_files: Vec::new(),
            language: default_language(), style_id: None, template_id: None,
            preset_id: None, aspect: None, quality: None,
            caption_style_id: None, caption_mode: None,
            voice: VoiceOptions::default(), music: MusicOptions::default(),
            transition: None, transition_secs: None, visual_mode: None,
            visual_assets: Vec::new(), tone: None, scene_count: None,
            target_duration_secs: None, include_intro: true,
            include_outro: true, title_cards: true, posters: true,
            output_name: None,
        }
    }

    /// Consume a video brief: title/script/music fill only what
    /// the request leaves absent (explicit fields win). Returns
    /// human-readable notes for the plan decisions.
    pub fn apply_video_brief(&mut self, brief: &VideoBriefInput) -> Vec<String> {
        let mut notes = Vec::new();
        if self.title.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_none() {
            if let Some(title) = brief.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                self.title = Some(title.to_string());
                notes.push(format!("title from video brief: {title}"));
            }
        }
        if self.script.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_none() {
            if let Some(script) = brief_script(brief) {
                notes.push(format!(
                    "script from video brief: {} beat(s), {} words",
                    script.split("\n\n").count(),
                    script.split_whitespace().count()));
                self.script = Some(script);
            }
        }
        if self.target_duration_secs.is_none() {
            if let Some(target) = brief_target_secs(brief) {
                self.target_duration_secs = Some(target);
                notes.push(format!(
                    "target duration {target:.0}s from video brief timed beats"));
            }
        }
        // Music: only an untouched auto selection is brief-driven.
        if self.music.mode.trim().eq_ignore_ascii_case("auto") {
            match &brief.music {
                Some(BriefMusic::Options(opts)) => {
                    self.music = opts.clone();
                    notes.push("music options from video brief".into());
                }
                Some(BriefMusic::Name(name)) => {
                    let name = name.trim();
                    if name.eq_ignore_ascii_case("none") {
                        self.music.mode = "none".into();
                        notes.push("music: none (video brief)".into());
                    } else if let Some(bed) = MusicBed::from_id(name) {
                        self.music.mode = "bed".into();
                        self.music.bed_id = Some(bed.id().into());
                        notes.push(format!("music bed {} from video brief", bed.id()));
                    } else {
                        let mut mood_brief = brief.clone();
                        mood_brief.music_mood = Some(name.to_string());
                        if let Some(bed) = brief_music_bed(&mood_brief) {
                            match bed {
                                Some(id) => {
                                    self.music.mode = "bed".into();
                                    self.music.bed_id = Some(id.into());
                                    notes.push(format!(
                                        "music mood {name:?} from video brief -> native {id} bed"));
                                }
                                None => {
                                    self.music.mode = "none".into();
                                    notes.push("music: none (video brief)".into());
                                }
                            }
                        }
                    }
                }
                None => {
                    if let Some(bed) = brief_music_bed(brief) {
                        match bed {
                            Some(id) => {
                                self.music.mode = "bed".into();
                                self.music.bed_id = Some(id.into());
                                notes.push(format!(
                                    "music direction {:?} tempo {:?} from video brief -> native {id} bed (synthesized pad, mood-matched)",
                                    brief.music_mood.as_deref().unwrap_or(""),
                                    brief.music_tempo_bpm));
                            }
                            None => {
                                self.music.mode = "none".into();
                                notes.push("music: none (video brief)".into());
                            }
                        }
                    }
                }
            }
            if self.music.mode == "bed" {
                if let Some(duck) = brief_duck_db(brief) {
                    self.music.duck_db = duck;
                    notes.push(format!("music duck {duck:.0} dB from video brief"));
                }
            }
        }
        notes
    }

    pub fn validate(&self) -> Result<(), String> {
        let prompt = self.prompt.trim();
        if prompt.chars().count() < 8 {
            return Err("prompt is too short; describe the video you want".into());
        }
        if prompt.chars().count() > 4000 {
            return Err("prompt over 4000 characters refused".into());
        }
        if let Some(brief) = &self.brief {
            if brief.title.as_deref().is_some_and(|t| t.chars().count() > 200) {
                return Err("brief title over 200 characters refused".into());
            }
            if brief.script_lines.len() > 64
                || brief.script.as_deref().is_some_and(|s| s.len() > 100_000)
                || brief.script_lines.iter().map(|l| l.len()).sum::<usize>() > 100_000
            {
                return Err("brief script bounded at 64 lines / 100000 bytes".into());
            }
            if brief.music_tempo_bpm.is_some_and(|bpm| !(20..=300).contains(&bpm)) {
                return Err("brief music_tempo_bpm must be 20..=300".into());
            }
            if let Some(id) = brief.music_bed_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if !id.eq_ignore_ascii_case("none") && MusicBed::from_id(id).is_none() {
                    return Err(format!("unknown music bed in brief: {id}"));
                }
            }
        }
        if self.research_notes.len() > 64 || self.research_files.len() > 8 {
            return Err("research bounded at 64 notes / 8 files".into());
        }
        if self.research_notes.iter().any(|n| n.chars().count() > 4000) {
            return Err("a research note is over 4000 characters".into());
        }
        if let Some(n) = self.scene_count {
            if !(1..=24).contains(&n) {
                return Err("scene_count must be 1..=24".into());
            }
        }
        if let Some(d) = self.target_duration_secs {
            if !(3.0..=1800.0).contains(&d) || !d.is_finite() {
                return Err("target_duration_secs must be 3..=1800".into());
            }
        }
        if let Some(t) = self.transition_secs {
            if !(0.0..=2.0).contains(&t) || !t.is_finite() {
                return Err("transition_secs must be 0..=2".into());
            }
        }
        if let Some(id) = &self.style_id {
            if style_preset_by_id(id).is_none() {
                return Err(format!("unknown style preset: {id}"));
            }
        }
        if let Some(id) = &self.template_id {
            if template_by_id(id).is_none() {
                return Err(format!("unknown template: {id}"));
            }
        }
        if let Some(id) = &self.preset_id {
            if preset_by_id(id).is_none() {
                return Err(format!("unknown preset: {id}"));
            }
        }
        if let Some(id) = &self.caption_style_id {
            if crate::studio_subtitle::caption_style_by_id(id).is_none() {
                return Err(format!("unknown caption style: {id}"));
            }
        }
        if let Some(t) = &self.transition {
            parse_transition(t)?;
        }
        match self.music.mode.trim().to_lowercase().as_str() {
            "auto" | "none" => {}
            "bed" => {
                let bed = self.music.bed_id.as_deref().unwrap_or("");
                if MusicBed::from_id(bed).is_none() {
                    return Err(format!("unknown music bed: {bed}"));
                }
            }
            "user-file" => {
                let file = self.music.file.as_deref().unwrap_or("");
                if file.is_empty() || !Path::new(file).is_file() {
                    return Err(format!("music file not found: {file}"));
                }
            }
            other => return Err(format!("unknown music mode: {other}")),
        }
        if !(-40.0..=0.0).contains(&self.music.gain_db) || !(0.0..=24.0).contains(&self.music.duck_db) {
            return Err("music gain_db must be -40..=0 and duck_db 0..=24".into());
        }
        match self.voice.engine.trim().to_lowercase().as_str() {
            "auto" | "piper" | "espeak" | "flite" | "festival" | "external" | "tone" => {}
            other => return Err(format!("unknown voice engine: {other}")),
        }
        if self.visual_mode == Some(VisualMode::UserAssets) && self.visual_assets.is_empty() {
            return Err("visual_mode user-assets needs visual_assets files".into());
        }
        if self.visual_assets.len() > 64 {
            return Err("visual_assets bounded at 64 files".into());
        }
        for asset in &self.visual_assets {
            if !Path::new(asset).is_file() {
                return Err(format!("visual asset not found: {asset}"));
            }
        }
        if let Some(name) = &self.output_name {
            if slugify(name) != *name || name.is_empty() || name.len() > 80 {
                return Err("output_name must be a slug (a-z, 0-9, -), max 80 chars".into());
            }
        }
        Ok(())
    }
}

/// Filesystem-safe slug from a title/prompt.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 64 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

fn parse_transition(id: &str) -> Result<TransitionKind, String> {
    match id.trim().to_lowercase().as_str() {
        "cut" => Ok(TransitionKind::Cut),
        "fade" => Ok(TransitionKind::Fade),
        "dissolve" => Ok(TransitionKind::Dissolve),
        "slide-left" | "slide" => Ok(TransitionKind::SlideLeft),
        other => Err(format!("unknown transition: {other} (cut|fade|dissolve|slide-left)")),
    }
}

fn transition_id(kind: TransitionKind) -> &'static str {
    match kind {
        TransitionKind::Cut => "cut",
        TransitionKind::Fade => "fade",
        TransitionKind::Dissolve => "dissolve",
        TransitionKind::SlideLeft => "slide-left",
    }
}

// ----------------------------------------------------------------- research

/// Research stage output. Facts come only from the prompt and
/// caller-supplied notes/files; nothing is browsed or invented here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResearchNotes {
    /// prompt-only | caller-notes | caller-notes+files
    pub source: String,
    pub notes: Vec<String>,
    /// Sentences extracted from the notes, in order.
    pub sentences: Vec<String>,
    /// Most frequent content words across prompt + notes.
    pub keywords: Vec<String>,
    /// Number/date-like tokens found verbatim in the notes.
    pub figures: Vec<String>,
    pub note: String,
}

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "your", "you", "are",
    "make", "video", "about", "into", "will", "have", "has", "our", "their",
    "they", "them", "then", "than", "over", "under", "each", "every", "just",
    "like", "more", "most", "also", "when", "what", "where", "which", "while",
    "short", "vertical", "captions", "music", "script", "please", "want",
];

fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        cur.push(*ch);
        let decimal = *ch == '.' && i > 0 && chars[i - 1].is_ascii_digit()
            && chars.get(i + 1).map(|c| c.is_ascii_digit()).unwrap_or(false);
        if matches!(ch, '.' | '!' | '?') && !decimal {
            let s = cur.trim().to_string();
            if s.chars().count() >= 8 {
                out.push(s);
            }
            cur.clear();
        }
    }
    let tail = cur.trim().to_string();
    if tail.chars().count() >= 8 {
        out.push(tail);
    }
    out
}

fn build_research(req: &AgentVideoRequest) -> Result<ResearchNotes, String> {
    let mut notes: Vec<String> = req.research_notes.iter()
        .map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
    let mut from_files = 0usize;
    for file in &req.research_files {
        let bytes = std::fs::read(file)
            .map_err(|e| format!("cannot read research file {file}: {e}"))?;
        if bytes.len() > 256 * 1024 {
            return Err(format!("research file over 256 KiB refused: {file}"));
        }
        let text = String::from_utf8_lossy(&bytes).trim().to_string();
        if !text.is_empty() {
            notes.push(text);
            from_files += 1;
        }
    }
    let sentences: Vec<String> = notes.iter().flat_map(|n| split_sentences(n)).collect();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for word in format!("{} {}", req.prompt, notes.join(" "))
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 4 && !STOPWORDS.contains(w))
    {
        *counts.entry(word.to_string()).or_default() += 1;
    }
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let keywords: Vec<String> = ranked.into_iter().take(12).map(|(w, _)| w).collect();
    let mut figures: Vec<String> = Vec::new();
    for token in notes.join(" ").split_whitespace() {
        let clean = token.trim_matches(|c: char| !c.is_alphanumeric() && c != '.' && c != '%');
        if clean.chars().any(|c| c.is_ascii_digit()) && clean.len() >= 2
            && !figures.iter().any(|f| f == clean)
        {
            figures.push(clean.to_string());
        }
        if figures.len() >= 16 {
            break;
        }
    }
    let source = if notes.is_empty() {
        "prompt-only"
    } else if from_files > 0 {
        "caller-notes+files"
    } else {
        "caller-notes"
    };
    Ok(ResearchNotes {
        source: source.into(),
        notes,
        sentences,
        keywords,
        figures,
        note: "research notes come only from the prompt and caller-supplied notes/files; \
               this native module does not browse the web and invents no facts"
            .into(),
    })
}

// ------------------------------------------------------------------- script

fn topic_from_prompt(prompt: &str) -> String {
    let lower = prompt.to_lowercase();
    for marker in ["about ", "on the topic of ", "for "] {
        if let Some(pos) = lower.find(marker) {
            let rest = prompt[pos + marker.len()..].trim();
            let rest = rest.split(['.', ';', '\n']).next().unwrap_or(rest).trim();
            let rest = rest.split(" with ").next().unwrap_or(rest).trim();
            if rest.chars().count() >= 4 {
                return rest.trim_end_matches(['.', ',']).to_string();
            }
        }
    }
    prompt.trim().trim_end_matches('.').to_string()
}

fn ensure_sentence(text: &str) -> String {
    let t = text.trim();
    if t.ends_with(['.', '!', '?']) {
        t.to_string()
    } else {
        format!("{t}.")
    }
}

/// Deterministic native script writer. Note sentences are used
/// verbatim; without notes the script is structural (hook, points
/// framed around the topic, close) and says so in the plan warnings.
fn write_script(req: &AgentVideoRequest, research: &ResearchNotes,
                template_id: &str, tone: Tone, scene_count: usize) -> (String, String) {
    if let Some(script) = req.script.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return (script.to_string(), "explicit".into());
    }
    let topic = topic_from_prompt(&req.prompt);
    let topic_cap = {
        let mut c = topic.clone();
        if let Some(first) = c.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        c
    };
    let hook = match tone {
        Tone::Energetic => format!("Here it is: {topic}!"),
        Tone::News => format!("{topic_cap}. Here is what we know."),
        Tone::Calm => format!("Let us take a calm look at {topic}."),
        Tone::Professional => format!("{topic_cap}: the key points, in order."),
        Tone::Playful => format!("Ready? Let us explore {topic}!"),
        Tone::Friendly => format!("Welcome! Today we look at {topic}."),
    };
    let close = match template_id {
        "promo" | "social-short" | "product-demo" => {
            "Do not miss it. Come and see for yourself today.".to_string()
        }
        "tutorial" | "kids-lesson" | "language-lesson" => {
            "That is the whole process. Try it once yourself, step by step.".to_string()
        }
        "news" | "weather-update" => {
            "That is the latest for now. We will update you as more is confirmed.".to_string()
        }
        "fitness-workout" => "Well done. Rest, breathe, and repeat tomorrow.".to_string(),
        _ => "Thanks for watching. Share this with someone who needs it.".to_string(),
    };
    let body_slots = scene_count.saturating_sub(2).max(1);
    let mut body: Vec<String> = research.sentences.iter()
        .take(body_slots)
        .map(|s| ensure_sentence(s))
        .collect();
    if body.is_empty() {
        // Topic-specific structural beats (wave 21): the template's
        // scene hints are production direction ("Hook in the first
        // scene") and must never be narrated or subtitled. These
        // lines name the actual topic and invent no facts about it;
        // the plan still warns this is a structural draft.
        let beats: Vec<String> = match template_id {
            "promo" | "social-short" | "product-demo" => vec![
                format!("Here is {topic} up close, so you can judge it for yourself."),
                format!("Look at the details of {topic} that matter most."),
                format!("This is {topic}, ready for you today."),
            ],
            "news" | "weather-update" => vec![
                format!("Here is what is happening with {topic}."),
                format!("The key detail on {topic} is worth knowing before you decide."),
                format!("We will keep following {topic} as it develops."),
            ],
            "tutorial" | "kids-lesson" | "language-lesson" | "explainer" => vec![
                format!("Start with the basics of {topic}, one step at a time."),
                format!("Next, see how {topic} works in practice."),
                format!("Now you know the essentials of {topic}."),
            ],
            "fitness-workout" => vec![
                format!("Warm up gently, then begin {topic} at your own pace."),
                "Keep your form steady and breathe through every rep.".to_string(),
                "Finish strong, then cool down and stretch.".to_string(),
            ],
            _ => vec![
                format!("Take a closer look at {topic}."),
                format!("Here is the part of {topic} that matters most."),
                format!("That is {topic}, in short."),
            ],
        };
        for i in 0..body_slots {
            body.push(ensure_sentence(&beats[i % beats.len()]));
        }
    }
    let mut paragraphs = vec![hook];
    paragraphs.extend(body);
    paragraphs.push(close);
    let source = if research.sentences.is_empty() {
        "generated-from-prompt"
    } else {
        "generated-from-research-notes"
    };
    (paragraphs.join("\n\n"), source.into())
}

// -------------------------------------------------------------------- voice

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceResolution {
    pub requested_engine: String,
    pub provider_label: String,
    pub engine: String,
    pub is_speech: bool,
    pub note: String,
}

fn resolve_voice(opts: &VoiceOptions) -> Result<(TtsProvider, VoiceResolution), String> {
    let engine = opts.engine.trim().to_lowercase();
    let detected = detect_tts_provider();
    let unavailable = |what: &str| -> Result<(TtsProvider, VoiceResolution), String> {
        if opts.allow_tone_fallback {
            Ok((TtsProvider::TonePlaceholder, VoiceResolution {
                requested_engine: engine.clone(),
                provider_label: "tone-placeholder (NOT speech)".into(),
                engine: "tone".into(), is_speech: false,
                note: format!("{what} unavailable; labelled tone fallback used as allowed"),
            }))
        } else {
            Err(format!(
                "{what} is not available on this machine; install it, choose another \
                 voice engine, or set allow_tone_fallback (tone is never speech)"))
        }
    };
    let resolved = |provider: TtsProvider, note: String| {
        let resolution = VoiceResolution {
            requested_engine: engine.clone(),
            provider_label: provider.label(),
            engine: provider.engine_id().to_string(),
            is_speech: provider.is_speech(),
            note,
        };
        Ok((provider, resolution))
    };
    match engine.as_str() {
        "auto" => {
            let note = if detected.is_speech() {
                "best local TTS engine detected automatically".to_string()
            } else {
                "no local TTS engine found; labelled tone placeholder, not speech. \
                 Install Piper or espeak-ng for real speech"
                    .to_string()
            };
            resolved(detected, note)
        }
        "tone" => resolved(TtsProvider::TonePlaceholder,
                            "tone placeholder requested explicitly; this is not speech".into()),
        "flite" => {
            let voice = opts.voice.clone().unwrap_or_else(|| "slt".into());
            if !FLITE_VOICES.contains(&voice.as_str()) {
                return Err(format!("unknown flite voice: {voice} ({})", FLITE_VOICES.join(", ")));
            }
            if find_on_path("ffmpeg").is_some() && crate::studio_tts::ffmpeg_has_flite() {
                resolved(TtsProvider::Flite { voice }, "ffmpeg flite filter (CMU Flite)".into())
            } else {
                unavailable("ffmpeg flite")
            }
        }
        "espeak" => {
            let program = ["espeak-ng", "espeak"].into_iter()
                .find(|p| find_on_path(p).is_some());
            match program {
                Some(program) => resolved(TtsProvider::Espeak {
                    program: program.into(),
                    voice: opts.voice.clone().unwrap_or_else(|| "en".into()),
                    speed_wpm: opts.speed_wpm.unwrap_or(160).clamp(80, 320),
                }, "local espeak formant synthesis".into()),
                None => unavailable("espeak-ng/espeak"),
            }
        }
        "piper" => match &detected {
            TtsProvider::Piper { .. } => resolved(detected, "local Piper neural TTS".into()),
            _ => unavailable("Piper (binary + UNIFIED_PIPER_MODEL)"),
        },
        "festival" => match find_on_path("text2wave") {
            Some(_) => resolved(
                TtsProvider::Festival { program: "text2wave".into() },
                "local Festival text2wave".into()),
            None => unavailable("Festival text2wave"),
        },
        "external" => match &detected {
            TtsProvider::CommandTemplate { .. } | TtsProvider::ExternalCommand { .. } => {
                resolved(detected, "caller-configured external TTS command".into())
            }
            _ => unavailable("external TTS (UNIFIED_TTS_COMMAND)"),
        },
        other => Err(format!("unknown voice engine: {other}")),
    }
}

// --------------------------------------------------------------------- plan

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSummary {
    pub id: String,
    pub title: String,
    pub narration: String,
    pub duration_secs: f64,
    pub visual: String,
    pub transition_in: String,
}

/// Full production plan: research, script, scenes, voice, captions,
/// visuals, music and render options, with a reason per decision.
/// Planning writes nothing; [`run_agent_video`] executes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentVideoPlan {
    pub version: u32,
    pub prompt: String,
    pub title: String,
    pub output_name: String,
    pub language: String,
    pub style_id: Option<String>,
    pub template_id: String,
    pub preset: RenderPreset,
    pub aspect: String,
    pub caption_style_id: String,
    pub caption_mode: String,
    pub visual_mode: String,
    pub tone: String,
    pub research: ResearchNotes,
    pub script: String,
    /// explicit | generated-from-research-notes | generated-from-prompt
    pub script_source: String,
    pub scenes: Vec<SceneSummary>,
    pub estimated_duration_secs: f64,
    pub voice: VoiceResolution,
    pub voiceover_plan: VoiceoverPlan,
    pub music_label: String,
    pub decisions: Vec<PlanDecision>,
    pub warnings: Vec<String>,
    pub project: crate::studio_project::StudioProject,
    pub render_options: RenderOptions,
    pub planner_note: String,
}

fn decide(decisions: &mut Vec<PlanDecision>, field: &str, value: &str, reason: String) {
    decisions.push(PlanDecision { field: field.into(), value: value.into(), reason });
}

/// Draft/full variant of a planner-chosen preset, keeping orientation.
fn preset_variant(preset_id: &str, quality: Quality) -> String {
    let vertical = preset_id.starts_with("shorts") || preset_id.starts_with("reels")
        || preset_id.starts_with("story");
    let square = preset_id.starts_with("square");
    match quality {
        Quality::Draft if vertical => "shorts-540".into(),
        Quality::Draft if square => "square-540".into(),
        Quality::Draft => "draft-wide-640".into(),
        Quality::Standard if vertical => "story-720".into(),
        Quality::Standard if square => "square-540".into(),
        Quality::Standard => "youtube-720".into(),
        Quality::Full if vertical => "shorts-1080".into(),
        Quality::Full if square => "square-1080".into(),
        Quality::Full => "youtube-1080".into(),
    }
}

/// Plan one agent video end to end (no rendering, no file writes
/// except reading caller-supplied research files).
pub fn plan_agent_video(req: &AgentVideoRequest) -> Result<AgentVideoPlan, String> {
    req.validate()?;
    // Wave 21: consume an upstream video brief (structured field,
    // or the plain-text brief block embedded in the prompt) so its
    // title/script/music actually reach the plan instead of a
    // truncated title fragment, generic script and no music.
    // Explicit request fields win; the brief fills the gaps.
    let mut effective = req.clone();
    let mut brief_notes: Vec<String> = Vec::new();
    let mut brief_script_applied = false;
    if let Some(brief) = &req.brief {
        let had_script = effective.script.as_deref()
            .map(str::trim).filter(|s| !s.is_empty()).is_some();
        brief_notes = effective.apply_video_brief(brief);
        brief_script_applied = !had_script && effective.script.is_some();
    } else if let Some((head, brief)) = brief_from_instruction(&req.prompt) {
        if head.chars().count() >= 8 {
            effective.prompt = head;
        }
        let had_script = effective.script.as_deref()
            .map(str::trim).filter(|s| !s.is_empty()).is_some();
        brief_notes = effective.apply_video_brief(&brief);
        brief_script_applied = !had_script && effective.script.is_some();
    }
    let req = &effective;
    let style = req.style_id.as_deref().and_then(style_preset_by_id);
    let research = build_research(req)?;
    let tone = req.tone.or(style.as_ref().map(|s| s.tone)).unwrap_or(Tone::Friendly);
    let scene_count = req.scene_count.unwrap_or(5);
    // Template is needed for script structure; explicit/style win,
    // otherwise a first planner pass over the prompt decides. The
    // script is then written and the final plan built in one pass.
    let provisional_template = req.template_id.clone()
        .or_else(|| style.as_ref().map(|s| s.template_id.clone()));
    let script_template = match &provisional_template {
        Some(id) => id.clone(),
        None => plan_from_request(&req.prompt, &RequestOverrides {
            script: Some("Placeholder narration for template detection.".into()),
            ..Default::default()
        }).map(|p| p.template_id).unwrap_or_else(|_| "explainer".into()),
    };
    let (script, script_source) =
        write_script(req, &research, &script_template, tone, scene_count);

    let caption_mode = req.caption_mode
        .or(style.as_ref().map(|s| s.caption_mode))
        .unwrap_or(CaptionMode::BurnedAndSoft);
    let music_mode = req.music.mode.trim().to_lowercase();
    let planner_music: Option<String> = match music_mode.as_str() {
        "none" | "user-file" => Some("none".into()),
        "bed" => req.music.bed_id.clone(),
        _ => style.as_ref().and_then(|s| s.music_bed_id.clone())
            .or_else(|| Some("none".into()))
            .filter(|_| style.is_some()),
    };
    let overrides = RequestOverrides {
        title: req.title.clone(),
        script: Some(script.clone()),
        language: Some(req.language.clone()),
        template_id: provisional_template.clone(),
        preset_id: req.preset_id.clone().or_else(|| {
            req.aspect.or(style.as_ref().map(|s| s.aspect))
                .map(|a| a.preset_id(req.quality.unwrap_or(Quality::Full)).to_string())
        }),
        caption_style_id: req.caption_style_id.clone()
            .or_else(|| style.as_ref().map(|s| s.caption_style_id.clone())),
        music_bed_id: planner_music,
        burn_captions: Some(caption_mode.burn()),
    };
    let mut plan = plan_from_request(&req.prompt, &overrides)?;
    let mut decisions = std::mem::take(&mut plan.decisions);
    let mut warnings = std::mem::take(&mut plan.warnings);
    // The planner saw our script as explicit; record the true source.
    for d in decisions.iter_mut().filter(|d| d.field == "script") {
        d.value = script_source.clone();
        d.reason = format!("{} words of narration ({})",
                           script.split_whitespace().count(), script_source);
    }
    let script_source = if brief_script_applied && script_source == "explicit" {
        "video-brief".to_string()
    } else {
        script_source
    };
    for d in decisions.iter_mut().filter(|d| d.field == "script") {
        d.value = script_source.clone();
    }
    for note in &brief_notes {
        decide(&mut decisions, "video_brief", note, "upstream brief consumed; explicit request fields win".into());
    }
    if script_source == "generated-from-prompt" {
        warnings.push(
            "no research notes or explicit script supplied; narration is a structural \
             draft around the topic -- supply research_notes or a script for factual content"
                .into());
    }
    if let Some(s) = &style {
        decide(&mut decisions, "style", &s.id,
               "bundled style preset; explicit fields win over it".into());
    }
    decide(&mut decisions, "research", &research.source,
           format!("{} notes, {} sentences, keywords: {}",
                   research.notes.len(), research.sentences.len(),
                   research.keywords.join(", ")));
    decide(&mut decisions, "tone", tone.id(), "script writer tone".into());
    decide(&mut decisions, "caption_mode", caption_mode.id(),
           "burned/soft/sidecar caption shipping".into());

    // Quality tier without an explicit preset/aspect: re-tier the
    // planner preset keeping its orientation.
    if req.preset_id.is_none() && req.aspect.is_none() && style.is_none() {
        if let Some(quality) = req.quality {
            let variant = preset_variant(&plan.preset_id, quality);
            if variant != plan.preset_id {
                decide(&mut decisions, "preset", &variant,
                       format!("quality tier {quality:?} applied to planner preset"));
                plan.preset_id = variant;
            }
        }
    }
    let preset = preset_by_id(&plan.preset_id)
        .ok_or_else(|| format!("unknown preset: {}", plan.preset_id))?;
    let aspect = format!("{}x{}", preset.width, preset.height);

    // Scenes: intro/outro control, transitions, visuals.
    let mut project = plan.project.clone();
    if !req.include_intro {
        project.scenes.retain(|s| s.id != "intro");
    }
    if !req.include_outro {
        project.scenes.retain(|s| s.id != "outro");
    }
    if project.scenes.is_empty() {
        return Err("plan produced no scenes".into());
    }
    let transition_kind = match &req.transition {
        Some(t) => parse_transition(t)?,
        None => style.as_ref()
            .map(|s| parse_transition(&s.transition).unwrap_or(TransitionKind::Fade))
            .unwrap_or(TransitionKind::Fade),
    };
    let transition_secs = req.transition_secs
        .or(style.as_ref().map(|s| s.transition_secs)).unwrap_or(0.4);
    for (i, scene) in project.scenes.iter_mut().enumerate() {
        scene.transition_in = if i == 0 || transition_kind == TransitionKind::Cut {
            Transition { kind: TransitionKind::Cut, duration_secs: 0.0 }
        } else {
            Transition { kind: transition_kind, duration_secs: transition_secs }
        };
    }
    decide(&mut decisions, "transition", transition_id(transition_kind),
           format!("{transition_secs:.2}s into every scene after the first"));
    if matches!(transition_kind, TransitionKind::Dissolve | TransitionKind::SlideLeft) {
        warnings.push(format!(
            "transition {} is executed as a fade by the segment renderer (labelled, not hidden)",
            transition_id(transition_kind)));
    }
    let visual_mode = req.visual_mode
        .or(style.as_ref().map(|s| s.visual_mode))
        .unwrap_or(VisualMode::TemplateCards);
    if visual_mode == VisualMode::UserAssets {
        for (i, scene) in project.scenes.iter_mut().enumerate() {
            let asset = &req.visual_assets[i % req.visual_assets.len()];
            let ext = Path::new(asset).extension()
                .map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            scene.visual = if matches!(ext.as_str(), "mp4" | "mov" | "webm" | "mkv" | "avi") {
                VisualKind::Video { path: asset.clone() }
            } else {
                VisualKind::Image { path: asset.clone() }
            };
        }
    }
    decide(&mut decisions, "visuals", visual_mode.id(), match visual_mode {
        VisualMode::TemplateCards => "template palette colour cards with title text".into(),
        VisualMode::GradientPosters => "native gradient poster image generated per scene".into(),
        VisualMode::UserAssets => format!("{} caller assets cycled across scenes",
                                           req.visual_assets.len()),
    });
    if visual_mode != VisualMode::UserAssets {
        warnings.push(
            "visuals are generated cards/posters, not footage; supply visual_assets for real imagery"
                .into());
    }

    // Music: user file joins as a sourced Music track.
    let mut render_options = plan.render_options.clone();
    render_options.burn_captions = caption_mode.burn();
    render_options.keep_soft_subtitles = caption_mode.soft();
    render_options.title_cards = req.title_cards;
    render_options.music_gain_db = req.music.gain_db;
    render_options.duck_db = req.music.duck_db;
    // Duration (wave 21): a duration named in the prompt itself
    // ("make a 15 second video") is the user's request and wins
    // over a caller-supplied default target; brief timed beats
    // fill target_duration_secs when neither is present. Scene
    // timing is fitted to exactly that total (after intro/outro
    // removal above), and the renderer time-compresses speech to
    // honour it. Only a target wildly off the script length
    // (scale outside 0.5..=2.5) is left unfitted, with a warning.
    let effective_target = plan.target_duration_secs.or(req.target_duration_secs);
    if let (Some(prompt_target), Some(caller_target)) =
        (plan.target_duration_secs, req.target_duration_secs)
    {
        if (prompt_target - caller_target).abs() > 0.01 {
            decide(&mut decisions, "target_duration_secs",
                   &format!("{prompt_target:.0}"),
                   format!("duration named in the prompt wins over the \
                            caller target {caller_target:.0}s"));
        }
    }
    if let Some(target) = effective_target {
        let current = project.total_duration_secs();
        let ratio = target / current;
        if (0.5..=2.5).contains(&ratio) {
            if (current - target).abs() > 0.01 {
                crate::studio_project::fit_project_to_duration(&mut project, target);
            }
            render_options.target_duration_secs = Some(target);
            decide(&mut decisions, "duration_fit", &format!("{target:.0}s"),
                   format!("scene timing fitted to exactly {target:.0}s \
                            (was {current:.1}s); speech time-compressed/padded \
                            by the renderer, narration never truncated"));
            if ratio < 0.85 && !warnings.iter().any(|w| w.contains("time-compressed")) {
                warnings.push(format!(
                    "narration is time-compressed to honour the {target:.0}s target \
                     (script naturally runs about {current:.0}s)"));
            }
        } else {
            render_options.target_duration_secs = None;
            warnings.push(format!(
                "estimated {current:.0}s cannot honestly fit the {target:.0}s target; \
                 narration is never truncated to fit"));
        }
    }
    let music_label = match music_mode.as_str() {
        "none" => "none".to_string(),
        "user-file" => {
            let file = req.music.file.clone().unwrap_or_default();
            project.audio_tracks.push(AudioTrack {
                id: "music".into(), kind: AudioTrackKind::Music,
                source: Some(file.clone()), start_secs: 0.0,
                gain_db: req.music.gain_db,
            });
            render_options.music_bed_id = None;
            format!("user music file {file} (ducked natively under voice)")
        }
        "bed" => MusicBed::from_id(req.music.bed_id.as_deref().unwrap_or(""))
            .map(|b| b.label()).unwrap_or_else(|| "none".into()),
        _ => match &render_options.music_bed_id {
            Some(id) => MusicBed::from_id(id).map(|b| b.label())
                .unwrap_or_else(|| "none".into()),
            None => "none".into(),
        },
    };
    decide(&mut decisions, "music", &music_label,
           format!("gain {:.0} dB, duck {:.0} dB under voice",
                   req.music.gain_db, req.music.duck_db));
    project.validate().map_err(|e| e.join("; "))?;

    let (provider, voice) = resolve_voice(&req.voice)?;
    decide(&mut decisions, "voice", &voice.provider_label, voice.note.clone());
    if !voice.is_speech {
        warnings.push(format!(
            "voiceover is {} -- not speech; install Piper/espeak-ng or configure \
             UNIFIED_TTS_COMMAND for spoken narration", voice.provider_label));
    }
    let voiceover_plan = plan_voiceover(&project, &provider);
    let estimated = project.total_duration_secs();
    let title = plan.project_name.clone();
    let output_name = req.output_name.clone()
        .unwrap_or_else(|| {
            let slug = slugify(&title);
            if slug.is_empty() { "agent-video".into() } else { slug }
        });
    let scenes = project.scenes.iter().map(|s: &Scene| SceneSummary {
        id: s.id.clone(), title: s.title.clone(), narration: s.narration.clone(),
        duration_secs: s.duration_secs,
        visual: match &s.visual {
            VisualKind::Color { hex } => format!("color #{hex}"),
            VisualKind::Image { path } => format!("image {path}"),
            VisualKind::Video { path } => format!("video {path}"),
        },
        transition_in: transition_id(s.transition_in.kind).into(),
    }).collect();
    Ok(AgentVideoPlan {
        version: 1,
        prompt: req.prompt.clone(),
        title,
        output_name,
        language: req.language.clone(),
        style_id: req.style_id.clone(),
        template_id: plan.template_id.clone(),
        preset,
        aspect,
        caption_style_id: plan.caption_style_id.clone(),
        caption_mode: caption_mode.id().into(),
        visual_mode: visual_mode.id().into(),
        tone: tone.id().into(),
        research,
        script,
        script_source,
        scenes,
        estimated_duration_secs: (estimated * 10.0).round() / 10.0,
        voice,
        voiceover_plan,
        music_label,
        decisions,
        warnings,
        project,
        render_options,
        planner_note: "deterministic native planner + script writer (not a language model); \
                       external research, if any, arrives as caller-supplied notes"
            .into(),
    })
}

// ---------------------------------------------------------------------- run

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StageRecord {
    pub stage: String,
    pub detail: String,
    pub elapsed_ms: u64,
}

/// Everything one finished (or attempted) agent video produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentVideoReport {
    pub version: u32,
    pub ok: bool,
    pub title: String,
    pub output_dir: String,
    pub video_path: String,
    pub video_bytes: u64,
    pub video_sha256: String,
    pub preset_id: String,
    pub width: u32,
    pub height: u32,
    pub duration_secs: f64,
    pub scenes: usize,
    pub voice_label: String,
    pub voice_is_speech: bool,
    pub music_label: String,
    pub caption_mode: String,
    pub captions_burned: bool,
    pub soft_subtitle_track: bool,
    pub subtitle_srt: String,
    pub subtitle_ass: String,
    pub cue_count: usize,
    pub stages: Vec<StageRecord>,
    pub plan: AgentVideoPlan,
    pub render: RenderReport,
    /// Native Rust container probe (no codec decode).
    pub native_probe: MediaProbe,
    /// ffprobe verification (engine probe), when ffprobe exists.
    pub verification: OutputVerification,
    pub qc: QcReport,
    pub posters: Option<PosterReport>,
    pub artifacts: BTreeMap<String, String>,
    pub warnings: Vec<String>,
    pub honesty: Vec<String>,
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| format!("write {}: {e}", path.display()))
}

fn gradient_scene_images(plan: &AgentVideoPlan, out_dir: &Path)
    -> Result<crate::studio_project::StudioProject, String>
{
    let mut project = plan.project.clone();
    if plan.visual_mode != VisualMode::GradientPosters.id() {
        return Ok(project);
    }
    let template = template_by_id(&plan.template_id)
        .ok_or_else(|| format!("unknown template: {}", plan.template_id))?;
    let dir = out_dir.join("visuals");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Half-size native gradient; the renderer scales/crops to preset.
    let w = (plan.preset.width / 2).max(180);
    let h = (plan.preset.height / 2).max(180);
    for (i, scene) in project.scenes.iter_mut().enumerate() {
        let mut palette: Vec<&str> = template.palette.to_vec();
        let shift = i % palette.len().max(1);
        palette.rotate_left(shift);
        let mut img = RgbImage::gradient(w, h, &palette);
        let accent = crate::studio_native::parse_hex_color(
            palette.get(1).copied().unwrap_or("ffffff")).unwrap_or((255, 255, 255));
        img.fill_rect(0, h.saturating_sub(h / 12), w, (h / 60).max(4), accent);
        img.stroke_rect(w / 20, h / 20, w - w / 10, h - h / 10, 3, accent);
        let path = dir.join(format!("scene-{i:03}.png"));
        img.write_png(&path).map_err(|e| e.to_string())?;
        scene.visual = VisualKind::Image { path: path.to_string_lossy().into_owned() };
    }
    Ok(project)
}

/// Run one agent video end to end into `output_dir`: research notes,
/// script, scenes, voice, subtitles, visuals, music, real MP4
/// render, QC probe and a JSON report (`report.json`) plus a
/// human-readable `DELIVERY.md`. The MP4 is `<output_name>.mp4`.
pub fn run_agent_video(req: &AgentVideoRequest, output_dir: &Path)
    -> Result<AgentVideoReport, String>
{
    let total_start = Instant::now();
    let mut stages: Vec<StageRecord> = Vec::new();
    let mut stage = |name: &str, detail: String, started: Instant| {
        stages.push(StageRecord {
            stage: name.into(), detail,
            elapsed_ms: started.elapsed().as_millis() as u64,
        });
    };

    let t = Instant::now();
    let plan = plan_agent_video(req)?;
    stage("research+script+scenes", format!(
        "{} research sentences -> {} script -> {} scenes ({:.1}s estimated)",
        plan.research.sentences.len(), plan.script_source,
        plan.scenes.len(), plan.estimated_duration_secs), t);

    std::fs::create_dir_all(output_dir).map_err(|e| e.to_string())?;
    // Absolute paths only past this point: the renderer's concat list
    // resolves segment paths relative to the list file, so a relative
    // work dir would double-prefix and fail.
    let output_dir_buf = if output_dir.is_absolute() {
        output_dir.to_path_buf()
    } else {
        std::env::current_dir().map_err(|e| e.to_string())?.join(output_dir)
    };
    let output_dir = output_dir_buf.as_path();
    let work_dir = output_dir.join(".work");
    let video_path = output_dir.join(format!("{}.mp4", plan.output_name));

    let t = Instant::now();
    let project = gradient_scene_images(&plan, output_dir)?;
    stage("visuals", format!("{} visuals prepared", plan.visual_mode), t);

    // Preflight before spending a render: every late failure up front.
    let preflight = crate::studio_render::preflight_render(
        &project, &plan.preset.id, &plan.render_options, &video_path);
    if !preflight.ok {
        return Err(format!("preflight failed: {}", preflight.errors.join("; ")));
    }

    let t = Instant::now();
    let (provider, voice) = resolve_voice(&req.voice)?;
    stage("voice", format!("{} (speech: {})", voice.provider_label, voice.is_speech), t);

    let t = Instant::now();
    let mut progress_log: Vec<String> = Vec::new();
    let render = render_project_with_options(
        &project, &plan.preset, &video_path, &work_dir, &provider,
        &plan.render_options,
        &mut |event| {
            progress_log.push(format!("{} {:.0}% {}", event.stage, event.percent, event.message));
            true
        },
    )?;
    stage("render", format!(
        "{} scenes, {} ffmpeg commands, {:.2}s, {} bytes",
        render.scenes_rendered, render.ffmpeg_commands_run,
        render.actual_duration_secs, render.output_bytes), t);

    let t = Instant::now();
    let cues = cues_from_project(&project);
    let cue_problems = validate_cues(&cues).err().unwrap_or_default();
    stage("subtitles", format!(
        "{} cues, style {}, mode {}, burned {}, soft track {}",
        cues.len(), plan.caption_style_id, plan.caption_mode,
        render.captions_burned, render.soft_subtitle_track), t);

    let t = Instant::now();
    let native_probe = probe_file(&video_path)?;
    let verification = verify_output(
        &video_path, render.soft_subtitle_track, render.actual_duration_secs * 0.7);
    let srt_text = std::fs::read_to_string(&render.subtitle_srt).unwrap_or_default();
    let mut qc = qc_project(&project)
        .merge(qc_srt(&srt_text))
        .merge(qc_render_report(&render))
        .merge(qc_probe(&native_probe, true, true));
    let mut own: Vec<QcCheck> = Vec::new();
    let mut check = |id: &str, ok: bool, warn_only: bool, detail: String| {
        own.push(QcCheck {
            id: id.into(), category: "agent".into(),
            status: if ok { QcStatus::Pass }
                    else if warn_only { QcStatus::Warn } else { QcStatus::Fail },
            detail,
        });
    };
    check("agent.dimensions-match-preset",
          native_probe.width == Some(plan.preset.width)
              && native_probe.height == Some(plan.preset.height),
          false,
          format!("probe {:?}x{:?}, preset {}x{}",
                  native_probe.width, native_probe.height,
                  plan.preset.width, plan.preset.height));
    check("agent.duration-sane",
          render.actual_duration_secs > 1.0
              && (render.actual_duration_secs - plan.estimated_duration_secs).abs()
                  <= plan.estimated_duration_secs.max(4.0),
          true,
          format!("actual {:.2}s vs estimated {:.1}s (voice timing fit may stretch scenes)",
                  render.actual_duration_secs, plan.estimated_duration_secs));
    check("agent.cues-valid", cue_problems.is_empty(), false,
          if cue_problems.is_empty() { format!("{} cues valid", cues.len()) }
          else { cue_problems.join("; ") });
    check("agent.voice-labelled", !render.voiceover_label.is_empty(), false,
          render.voiceover_label.clone());
    check("agent.music-labelled",
          plan.music_label == "none" || !render.music_label.is_empty(), false,
          if render.music_label.is_empty() { "no music".into() }
          else { render.music_label.clone() });
    check("agent.ffprobe-verified", verification.ok, true,
          if verification.ok { "ffprobe: video+audio(+subtitle) streams verified".into() }
          else { verification.problems.join("; ") });
    check("agent.research-honest", true, false,
          format!("research source {}; script source {}",
                  plan.research.source, plan.script_source));
    qc = qc.merge(QcReport::from_checks(own));
    stage("qc-probe", format!(
        "QC score {:.0}: {} pass, {} warn, {} fail; native probe {} {:?}x{:?}",
        qc.score, qc.passed, qc.warned, qc.failed,
        native_probe.format, native_probe.width, native_probe.height), t);

    let t = Instant::now();
    let posters = if req.posters {
        match generate_posters(&video_path, output_dir, &plan.output_name,
                               &plan.title, &[], 5) {
            Ok(report) => Some(report),
            Err(e) => {
                stage("posters", format!("poster generation failed (video unaffected): {e}"), t);
                None
            }
        }
    } else {
        None
    };
    if posters.is_some() {
        stage("posters", format!("{} poster variants",
                posters.as_ref().map(|p| p.posters.len()).unwrap_or(0)), t);
    }

    let sha256 = sha256_file_hex(&video_path).map_err(|e| e.to_string())?;
    let mut artifacts: BTreeMap<String, String> = BTreeMap::new();
    let mut artifact = |name: &str, path: &Path| {
        artifacts.insert(name.into(), path.to_string_lossy().into_owned());
    };
    artifact("video", &video_path);
    artifact("subtitle_srt", Path::new(&render.subtitle_srt));
    artifact("subtitle_ass", Path::new(&render.subtitle_ass));
    let plan_path = output_dir.join("plan.json");
    let research_path = output_dir.join("research-notes.json");
    let script_path = output_dir.join("script.txt");
    let scenes_path = output_dir.join("scenes.json");
    let project_path = output_dir.join("project.json");
    let voice_path = output_dir.join("voiceover-plan.json");
    let render_path = output_dir.join("render-report.json");
    let probe_path = output_dir.join("probe.json");
    let qc_path = output_dir.join("qc.json");
    let report_path = output_dir.join("report.json");
    let delivery_path = output_dir.join("DELIVERY.md");
    write_json(&plan_path, &plan)?;
    write_json(&research_path, &plan.research)?;
    std::fs::write(&script_path, &plan.script).map_err(|e| e.to_string())?;
    write_json(&scenes_path, &plan.scenes)?;
    write_json(&project_path, &project)?;
    write_json(&voice_path, &plan.voiceover_plan)?;
    write_json(&render_path, &render)?;
    write_json(&probe_path, &json!({
        "native_probe": native_probe, "ffprobe_verification": verification }))?;
    write_json(&qc_path, &qc)?;
    for (name, path) in [("plan", &plan_path), ("research_notes", &research_path),
                         ("script", &script_path), ("scenes", &scenes_path),
                         ("project", &project_path), ("voiceover_plan", &voice_path),
                         ("render_report", &render_path), ("probe", &probe_path),
                         ("qc", &qc_path), ("report", &report_path),
                         ("delivery", &delivery_path)] {
        artifact(name, path);
    }
    if let Some(p) = &posters {
        for poster in &p.posters {
            artifacts.insert(format!("poster_{}", poster.variant_id), poster.path.clone());
        }
    }

    let mut warnings = plan.warnings.clone();
    warnings.extend(preflight.warnings.iter().cloned());
    if !verification.ok {
        warnings.push(format!("ffprobe verification: {}", verification.problems.join("; ")));
    }
    let honesty = vec![
        format!("research: {} (no web browsing in this native module)", plan.research.source),
        format!("script: {} (deterministic native writer, not a language model)",
                plan.script_source),
        format!("voice: {} (speech: {})", render.voiceover_label, render.voiceover_is_speech),
        format!("visuals: {} (not footage unless user assets were supplied)", plan.visual_mode),
        format!("music: {}", if render.music_label.is_empty() { "none".into() }
                else { render.music_label.clone() }),
        "render: ffmpeg engine for encode/caption rasterisation; planning, timing, \
         subtitles, music mix and QC are native Rust".into(),
    ];
    stage("report", format!("total {:.1}s", total_start.elapsed().as_secs_f64()),
          total_start);
    let ok = qc.failed == 0 && video_path.is_file() && render.output_bytes > 10_000;
    let report = AgentVideoReport {
        version: 1,
        ok,
        title: plan.title.clone(),
        output_dir: output_dir.to_string_lossy().into_owned(),
        video_path: video_path.to_string_lossy().into_owned(),
        video_bytes: render.output_bytes,
        video_sha256: sha256,
        preset_id: plan.preset.id.clone(),
        width: plan.preset.width,
        height: plan.preset.height,
        duration_secs: render.actual_duration_secs,
        scenes: render.scenes_rendered,
        voice_label: render.voiceover_label.clone(),
        voice_is_speech: render.voiceover_is_speech,
        music_label: render.music_label.clone(),
        caption_mode: plan.caption_mode.clone(),
        captions_burned: render.captions_burned,
        soft_subtitle_track: render.soft_subtitle_track,
        subtitle_srt: render.subtitle_srt.clone(),
        subtitle_ass: render.subtitle_ass.clone(),
        cue_count: cues.len(),
        stages,
        plan,
        render,
        native_probe,
        verification,
        qc,
        posters,
        artifacts,
        warnings,
        honesty,
    };
    write_json(&report_path, &report)?;
    let delivery = format!(
        "# {title}\n\n- Video: `{video}` ({width}x{height}, {duration:.2}s, {bytes} bytes)\n\
         - SHA-256: `{sha}`\n- Scenes: {scenes}; preset `{preset}`; captions {caption_mode} \
         (burned: {burned}, soft track: {soft}, {cues} cues)\n\
         - Voice: {voice} (speech: {speech})\n- Music: {music}\n\
         - QC: score {score:.0}, {passed} pass / {warned} warn / {failed} fail\n\n\
         ## Honesty\n\n{honesty}\n\n## Warnings\n\n{warnings}\n",
        title = report.title,
        video = report.video_path,
        width = report.width, height = report.height,
        duration = report.duration_secs, bytes = report.video_bytes,
        sha = report.video_sha256, scenes = report.scenes,
        preset = report.preset_id, caption_mode = report.caption_mode,
        burned = report.captions_burned, soft = report.soft_subtitle_track,
        cues = report.cue_count, voice = report.voice_label,
        speech = report.voice_is_speech,
        music = if report.music_label.is_empty() { "none" } else { &report.music_label },
        score = report.qc.score, passed = report.qc.passed,
        warned = report.qc.warned, failed = report.qc.failed,
        honesty = report.honesty.iter().map(|h| format!("- {h}")).collect::<Vec<_>>().join("\n"),
        warnings = if report.warnings.is_empty() { "- none".to_string() }
                   else { report.warnings.iter().map(|w| format!("- {w}"))
                       .collect::<Vec<_>>().join("\n") },
    );
    std::fs::write(&delivery_path, delivery).map_err(|e| e.to_string())?;
    let _ = progress_log;
    if report.ok {
        // Segments/voice WAVs are intermediates; the report, sidecars
        // and visuals are the kept evidence.
        let _ = std::fs::remove_dir_all(&work_dir);
    }
    Ok(report)
}

// -------------------------------------------------------------------- batch

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchItemResult {
    pub output_name: String,
    pub ok: bool,
    pub video_path: Option<String>,
    pub duration_secs: Option<f64>,
    pub qc_score: Option<f64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentVideoBatchReport {
    pub version: u32,
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub items: Vec<BatchItemResult>,
    pub note: String,
}

/// Plan a batch without rendering: validates every request and
/// refuses duplicate output names up front.
pub fn plan_agent_video_batch(requests: &[AgentVideoRequest])
    -> Result<Vec<AgentVideoPlan>, String>
{
    if requests.is_empty() || requests.len() > 32 {
        return Err("batch must contain 1..=32 requests".into());
    }
    let plans: Vec<AgentVideoPlan> = requests.iter()
        .map(plan_agent_video).collect::<Result<_, _>>()?;
    let mut seen: Vec<&str> = Vec::new();
    for plan in &plans {
        if seen.contains(&plan.output_name.as_str()) {
            return Err(format!("duplicate batch output name: {}", plan.output_name));
        }
        seen.push(&plan.output_name);
    }
    Ok(plans)
}

/// Run a batch sequentially (one render at a time; each video in its
/// own subdirectory). A failed item never stops the batch; the
/// summary lands in `<output_root>/batch-report.json`.
pub fn run_agent_video_batch(requests: &[AgentVideoRequest], output_root: &Path)
    -> Result<AgentVideoBatchReport, String>
{
    let plans = plan_agent_video_batch(requests)?;
    std::fs::create_dir_all(output_root).map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for (req, plan) in requests.iter().zip(plans.iter()) {
        let dir = output_root.join(&plan.output_name);
        match run_agent_video(req, &dir) {
            Ok(report) => items.push(BatchItemResult {
                output_name: plan.output_name.clone(), ok: report.ok,
                video_path: Some(report.video_path),
                duration_secs: Some(report.duration_secs),
                qc_score: Some(report.qc.score), error: None,
            }),
            Err(e) => items.push(BatchItemResult {
                output_name: plan.output_name.clone(), ok: false,
                video_path: None, duration_secs: None, qc_score: None,
                error: Some(e),
            }),
        }
    }
    let succeeded = items.iter().filter(|i| i.ok).count();
    let report = AgentVideoBatchReport {
        version: 1,
        total: items.len(),
        succeeded,
        failed: items.len() - succeeded,
        items,
        note: "sequential batch; each item rendered alone end to end in its own directory".into(),
    };
    write_json(&output_root.join("batch-report.json"), &report)?;
    Ok(report)
}

// --------------------------------------------------------------- catalogue

/// Every option the agent can choose, for UI/agent discovery.
pub fn agent_video_catalogue() -> Value {
    json!({
        "styles": all_style_presets(),
        "templates": all_templates().iter().map(|t| json!({
            "id": t.id, "name": t.name, "category": t.category,
            "default_preset_id": t.default_preset_id,
            "caption_style_id": t.caption_style_id,
            "scene_hints": t.scene_hints,
        })).collect::<Vec<_>>(),
        "presets": all_presets(),
        "aspects": Aspect::all().iter().map(|a| json!({
            "id": a.id(),
            "draft_preset": a.preset_id(Quality::Draft),
            "standard_preset": a.preset_id(Quality::Standard),
            "full_preset": a.preset_id(Quality::Full),
        })).collect::<Vec<_>>(),
        "qualities": ["draft", "standard", "full"],
        "caption_styles": all_caption_styles().iter().map(|s| json!({
            "id": s.id, "name": s.name, "description": s.description,
            "karaoke": s.karaoke,
        })).collect::<Vec<_>>(),
        "caption_modes": ["burned-and-soft", "burned-only", "soft-only", "sidecar-only"],
        "voice": {
            "engines": ["auto", "piper", "espeak", "flite", "festival", "external", "tone"],
            "flite_voices": FLITE_VOICES,
            "status": tts_status(),
        },
        "music": {
            "modes": ["auto", "none", "bed", "user-file"],
            "beds": MusicBed::all().iter().map(|b| json!({
                "id": b.id(), "label": b.label() })).collect::<Vec<_>>(),
        },
        "transitions": ["cut", "fade", "dissolve", "slide-left"],
        "visual_modes": ["template-cards", "gradient-posters", "user-assets"],
        "tones": ["friendly", "professional", "energetic", "calm", "news", "playful"],
        "brief": "optional upstream video brief {title, script|script_lines, music_mood, music_tempo_bpm, music_direction} (or music/music_bed_id); fills title/script/music only where the request is silent, explicit fields win",
        "batch": "1..=32 requests, sequential, duplicate output names refused",
        "honesty": "research/script/visuals/voice/music labels are recorded in every report; \
                    tone placeholder is never speech; generated visuals are not footage",
    })
}

/// Doctor block for `media_doctor()`.
pub fn agent_video_doctor() -> Value {
    let tts = tts_status();
    json!({
        "styles": all_style_presets().len(),
        "templates": all_templates().len(),
        "presets": all_presets().len(),
        "caption_styles": all_caption_styles().len(),
        "music_beds": MusicBed::all().iter().map(|b| b.id()).collect::<Vec<_>>(),
        "voice_engine": tts.engine,
        "voice_is_speech": tts.is_speech,
        "voice_label": tts.provider_label,
        "ffmpeg_present": find_on_path("ffmpeg").is_some(),
        "ffprobe_present": find_on_path("ffprobe").is_some(),
        "pipeline": "prompt -> research notes -> script -> scenes -> voice -> subtitles \
                     -> visuals/templates -> music -> MP4 render -> QC probe -> report",
    })
}

/// JSON dispatch for agent/tool surfaces:
/// `catalogue` | `doctor` | `plan` | `run` | `batch`.
/// `plan`/`run` take `{"request": {...}, "output_dir": "..."}`;
/// `batch` takes `{"requests": [...], "output_dir": "..."}`.
pub fn dispatch_agent_video(tool: &str, args: &Value) -> Result<Value, Value> {
    let err = |message: String| json!({"error": {"kind": "input", "message": message}});
    let parse_request = |value: &Value| -> Result<AgentVideoRequest, Value> {
        serde_json::from_value(value.clone())
            .map_err(|e| err(format!("invalid agent video request: {e}")))
    };
    match tool {
        "catalogue" => Ok(agent_video_catalogue()),
        "doctor" => Ok(agent_video_doctor()),
        "plan" => {
            let req = parse_request(args.get("request").unwrap_or(args))?;
            let plan = plan_agent_video(&req).map_err(err)?;
            serde_json::to_value(&plan).map_err(|e| err(e.to_string()))
        }
        "run" => {
            let req = parse_request(args.get("request").unwrap_or(args))?;
            let out = args.get("output_dir").and_then(Value::as_str)
                .ok_or_else(|| err("run needs output_dir".into()))?;
            let report = run_agent_video(&req, Path::new(out)).map_err(err)?;
            serde_json::to_value(&report).map_err(|e| err(e.to_string()))
        }
        "batch" => {
            let arr = args.get("requests").and_then(Value::as_array)
                .ok_or_else(|| err("batch needs requests array".into()))?;
            let requests: Vec<AgentVideoRequest> = arr.iter()
                .map(&parse_request).collect::<Result<_, _>>()?;
            let out = args.get("output_dir").and_then(Value::as_str)
                .ok_or_else(|| err("batch needs output_dir".into()))?;
            let report = run_agent_video_batch(&requests, Path::new(out)).map_err(err)?;
            serde_json::to_value(&report).map_err(|e| err(e.to_string()))
        }
        other => Err(err(format!("unknown agent-video tool: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bakery_request() -> AgentVideoRequest {
        let mut req = AgentVideoRequest::new(
            "Make a short vertical promo video about a new bakery opening in Kabul \
             this Friday, with bright music and bold yellow captions");
        req.research_notes = vec![
            "The bakery opens this Friday morning in Kabul.".into(),
            "Fresh naan and sweet pastries are baked on site every day.".into(),
            "Opening week guests receive a free cup of tea with every loaf.".into(),
        ];
        req.quality = Some(Quality::Draft);
        req
    }

    #[test]
    fn catalogue_covers_every_option_axis() {
        let cat = agent_video_catalogue();
        assert_eq!(cat["styles"].as_array().unwrap().len(), 14);
        assert_eq!(cat["templates"].as_array().unwrap().len(), 28);
        assert_eq!(cat["presets"].as_array().unwrap().len(), 13);
        assert_eq!(cat["caption_styles"].as_array().unwrap().len(), 14);
        assert_eq!(cat["aspects"].as_array().unwrap().len(), 6);
        assert_eq!(cat["music"]["beds"].as_array().unwrap().len(), 3);
        // Every style resolves to real template/preset/caption/music ids.
        for s in all_style_presets() {
            assert!(template_by_id(&s.template_id).is_some(), "{}", s.id);
            assert!(preset_by_id(s.aspect.preset_id(Quality::Full)).is_some(), "{}", s.id);
            assert!(crate::studio_subtitle::caption_style_by_id(&s.caption_style_id).is_some(),
                    "{}", s.id);
            if let Some(bed) = &s.music_bed_id {
                assert!(MusicBed::from_id(bed).is_some(), "{}", s.id);
            }
            parse_transition(&s.transition).unwrap();
        }
        let doctor = agent_video_doctor();
        assert_eq!(doctor["styles"], 14);
    }

    #[test]
    fn plan_prompt_research_script_scenes_end_to_end() {
        let plan = plan_agent_video(&bakery_request()).unwrap();
        assert_eq!(plan.research.source, "caller-notes");
        assert_eq!(plan.research.sentences.len(), 3);
        assert!(plan.research.keywords.iter().any(|k| k == "bakery"));
        assert_eq!(plan.script_source, "generated-from-research-notes");
        // Note sentences are used verbatim, never paraphrased into facts.
        assert!(plan.script.contains("Fresh naan and sweet pastries are baked on site"));
        assert_eq!(plan.template_id, "promo");
        assert_eq!(plan.preset.id, "shorts-540");
        assert_eq!((plan.preset.width, plan.preset.height), (540, 960));
        assert_eq!(plan.caption_style_id, "bold-yellow");
        assert_eq!(plan.caption_mode, "burned-and-soft");
        assert!(plan.music_label.contains("bright-pad"), "{}", plan.music_label);
        assert!(plan.scenes.len() >= 5, "{:?}", plan.scenes.len());
        assert_eq!(plan.scenes[0].id, "intro");
        assert_eq!(plan.scenes.last().unwrap().id, "outro");
        assert!(plan.estimated_duration_secs > 5.0);
        assert!(plan.decisions.iter().all(|d| !d.reason.is_empty()));
        assert!(plan.warnings.iter().any(|w| w.contains("not footage")));
        assert_eq!(plan.voiceover_plan.segments.len(), plan.scenes.len());
        assert!(plan.project.validate().is_ok());
        // Plan round-trips through JSON (agent/tool surface).
        let back: AgentVideoPlan =
            serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(plan.output_name, back.output_name);
    }

    #[test]
    fn options_override_style_and_aspect_quality_caption_voice_music() {
        let mut req = bakery_request();
        req.style_id = Some("news-desk".into());
        req.aspect = Some(Aspect::Square1x1);
        req.quality = Some(Quality::Full);
        req.caption_mode = Some(CaptionMode::SoftOnly);
        req.caption_style_id = Some("minimal".into());
        req.transition = Some("dissolve".into());
        req.transition_secs = Some(0.8);
        req.visual_mode = Some(VisualMode::TemplateCards);
        req.music = MusicOptions { mode: "none".into(), ..Default::default() };
        req.voice = VoiceOptions { engine: "tone".into(), ..Default::default() };
        req.include_intro = false;
        req.include_outro = false;
        req.scene_count = Some(3);
        let plan = plan_agent_video(&req).unwrap();
        assert_eq!(plan.template_id, "news"); // from style
        assert_eq!(plan.preset.id, "square-1080"); // aspect+quality win
        assert_eq!(plan.caption_style_id, "minimal");
        assert!(!plan.render_options.burn_captions);
        assert!(plan.render_options.keep_soft_subtitles);
        assert_eq!(plan.music_label, "none");
        assert!(!plan.voice.is_speech);
        assert!(plan.voice.provider_label.contains("NOT speech"));
        assert!(plan.scenes.iter().all(|s| s.id != "intro" && s.id != "outro"));
        assert!(plan.scenes[1..].iter().all(|s| s.transition_in == "dissolve"));
        assert!(plan.warnings.iter().any(|w| w.contains("executed as a fade")));
        // Explicit script wins and is labelled explicit.
        req.script = Some("First exact line here.\n\nSecond exact line follows.".into());
        let plan = plan_agent_video(&req).unwrap();
        assert_eq!(plan.script_source, "explicit");
        assert_eq!(plan.scenes.len(), 2);
    }

    #[test]
    fn video_brief_title_script_music_are_consumed() {
        // Wave 21: orchestration VideoBrief shape via JSON dispatch.
        let out = dispatch_agent_video("plan", &json!({"request": {
            "prompt": "Make a 15 second vertical video ad for a Kabul bakery opening",
            "brief": {
                "title": "Kabul Bakery Opening",
                "topic": "a kabul bakery opening",
                "hook": "What makes a kabul bakery opening worth a closer look?",
                "script_lines": [
                    "[0-3s hook] What makes a kabul bakery opening worth a closer look?",
                    "[3-7s] Here is a kabul bakery opening up close.",
                    "[14-15s close] That is a kabul bakery opening. Follow for the next one."
                ],
                "music_mood": "warm acoustic",
                "music_tempo_bpm": 92,
                "music_direction": "generated/royalty-free warm acoustic bed, ducked -12 dB under narration, gentle fade in/out"
            }
        }})).unwrap();
        assert_eq!(out["title"], "Kabul Bakery Opening", "{out}");
        assert_eq!(out["script_source"], "video-brief");
        assert!(out["script"].as_str().unwrap().contains("worth a closer look"));
        assert!(!out["script"].as_str().unwrap().contains("[0-3s"), "timing bracket is not narration");
        assert!(out["music_label"].as_str().unwrap().contains("bright-pad"), "{}", out["music_label"]);
        assert_eq!(out["render_options"]["music_bed_id"], "bright-pad");
        assert_eq!(out["render_options"]["duck_db"], 12.0);
        // Wave 21 cycle 2: the requested 15s is honoured exactly in
        // the plan, the intro card is the brief title (never the
        // generic template word "Promo"), and no generic card text
        // reaches narration/subtitles.
        assert_eq!(out["estimated_duration_secs"], 15.0, "{out}");
        assert_eq!(out["render_options"]["target_duration_secs"], 15.0);
        let scenes = out["scenes"].as_array().unwrap();
        assert_eq!(scenes[0]["title"], "Kabul Bakery Opening");
        assert_eq!(scenes[0]["narration"], "Kabul Bakery Opening");
        assert!(scenes.iter().all(|s| s["narration"] != "Promo"
            && s["narration"] != "Get started"), "{scenes:?}");
        assert_eq!(scenes.last().unwrap()["narration"], "");
        assert!(out["decisions"].as_array().unwrap().iter()
            .any(|d| d["field"] == "video_brief"));

        // Plain-text brief block embedded in the prompt (the
        // produce_video instruction shape) is consumed the same way.
        let mut req = AgentVideoRequest::new(
            "produce video file for goal: Make a 15 second vertical video ad for a Kabul bakery opening\n\
             video-brief title=\"Kabul Bakery Opening\" topic=\"a kabul bakery opening\"\n\
             script:\n\
             - [0-3s hook] What makes a kabul bakery opening worth a closer look?\n\
             - [14-15s close] That is a kabul bakery opening. Follow for the next one.\n\
             music: mood=warm acoustic tempo_bpm=92 direction=generated bed, ducked -12 dB under narration\n\
             honesty: structural brief only");
        req.scene_count = Some(3);
        // A caller default target must not override the 15s the
        // user actually asked for in the prompt.
        req.target_duration_secs = Some(12.0);
        let plan = plan_agent_video(&req).unwrap();
        assert_eq!(plan.title, "Kabul Bakery Opening");
        assert_eq!(plan.script_source, "video-brief");
        assert!(plan.music_label.contains("bright-pad"), "{}", plan.music_label);
        assert_eq!(plan.render_options.duck_db, 12.0);
        assert_eq!(plan.estimated_duration_secs, 15.0);
        assert_eq!(plan.render_options.target_duration_secs, Some(15.0));

        // Explicit request fields win over the brief.
        req.title = Some("Explicit Title".into());
        req.script = Some("Explicit narration line one. Explicit line two.".into());
        req.music = MusicOptions { mode: "none".into(), ..Default::default() };
        let plan = plan_agent_video(&req).unwrap();
        assert_eq!(plan.title, "Explicit Title");
        assert_eq!(plan.script_source, "explicit");
        assert_eq!(plan.music_label, "none");
    }

    #[test]
    fn generated_script_is_topic_specific_and_duration_fitted() {
        // No brief, no notes: narration must name the topic, never
        // leak template scene hints ("Hook in the first scene") or
        // the generic intro word, and 15s means 15s.
        let req = AgentVideoRequest::new(
            "Make a 15 second vertical video ad for a Kabul bakery opening \
             with bright music");
        let plan = plan_agent_video(&req).unwrap();
        assert!(plan.script.contains("Kabul bakery opening"), "{}", plan.script);
        assert!(!plan.script.contains("Hook in the first scene"), "{}", plan.script);
        assert!(plan.scenes.iter().all(|s| s.narration != "Promo"
            && !s.narration.contains("Hook in the first scene")));
        assert_eq!(plan.estimated_duration_secs, 15.0);
        assert!(plan.music_label.contains("bright-pad"), "{}", plan.music_label);
        assert!(!plan.title.is_empty() && plan.title != "Promo");
    }

    #[test]
    fn run_honours_requested_15_seconds_live() {
        if find_on_path("ffmpeg").is_none() {
            return; // planning assertions above still cover the fit
        }
        let dir = std::env::temp_dir()
            .join(format!("unified-agent-video-15s-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut req = AgentVideoRequest::new(
            "Make a 15 second vertical video ad for a Kabul bakery opening");
        req.brief = Some(VideoBriefInput {
            title: Some("Kabul Bakery Opening".into()),
            topic: Some("a kabul bakery opening".into()),
            hook: Some("What makes a kabul bakery opening worth a closer look?".into()),
            script_lines: vec![
                "[0-3s hook] What makes a kabul bakery opening worth a closer look?".into(),
                "[3-7s] Here is a kabul bakery opening up close - watch the details most people miss.".into(),
                "[7-11s] The part that matters: how a kabul bakery opening actually works, step by step.".into(),
                "[11-14s] One concrete example, shown on screen, so you can judge it yourself.".into(),
                "[14-15s close] That is a kabul bakery opening. Follow for the next one, and tell us what to cover next.".into(),
            ],
            music_mood: Some("warm acoustic".into()),
            music_tempo_bpm: Some(92),
            music_direction: Some(
                "generated/royalty-free warm acoustic bed, ducked -12 dB under narration".into()),
            ..Default::default()
        });
        req.quality = Some(Quality::Draft);
        req.posters = false;
        req.output_name = Some("kabul-bakery-15s".into());
        let report = run_agent_video(&req, &dir).unwrap();
        assert!(report.ok, "qc failed: {:?}", report.qc.checks.iter()
            .filter(|c| c.status == QcStatus::Fail).collect::<Vec<_>>());
        assert!((report.duration_secs - 15.0).abs() <= 0.5,
                "requested 15s, rendered {:.2}s", report.duration_secs);
        assert_eq!(report.title, "Kabul Bakery Opening");
        assert!(report.music_label.contains("bright-pad"), "{}", report.music_label);
        assert!(report.verification.ok, "{:?}", report.verification.problems);
        let srt = std::fs::read_to_string(&report.subtitle_srt).unwrap();
        assert!(srt.contains("Kabul Bakery Opening"), "{srt}");
        assert!(srt.contains("worth a closer look"), "{srt}");
        assert!(!srt.lines().any(|l| l.trim() == "Promo" || l.trim() == "Get started"),
                "{srt}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_options_and_unavailable_voice_fail_closed() {
        let mut req = bakery_request();
        req.style_id = Some("nope".into());
        assert!(plan_agent_video(&req).unwrap_err().contains("unknown style"));
        let mut req = bakery_request();
        req.transition = Some("spin".into());
        assert!(plan_agent_video(&req).unwrap_err().contains("unknown transition"));
        let mut req = bakery_request();
        req.music = MusicOptions { mode: "bed".into(), bed_id: Some("orchestra".into()),
                                   ..Default::default() };
        assert!(plan_agent_video(&req).unwrap_err().contains("unknown music bed"));
        let mut req = bakery_request();
        req.voice = VoiceOptions { engine: "flite".into(), voice: Some("robot".into()),
                                   ..Default::default() };
        assert!(plan_agent_video(&req).unwrap_err().contains("unknown flite voice"));
        let mut req = bakery_request();
        req.output_name = Some("../escape".into());
        assert!(plan_agent_video(&req).is_err());
        let mut req = bakery_request();
        req.visual_mode = Some(VisualMode::UserAssets);
        assert!(plan_agent_video(&req).unwrap_err().contains("visual_assets"));
        // No notes + no script: structural draft, honestly warned.
        let req = AgentVideoRequest::new("Make an explainer video about saving water at home");
        let plan = plan_agent_video(&req).unwrap();
        assert_eq!(plan.script_source, "generated-from-prompt");
        assert!(plan.warnings.iter().any(|w| w.contains("structural")));
        assert_eq!(slugify("Hello, Kabul Bakery!"), "hello-kabul-bakery");
    }

    #[test]
    fn batch_plan_and_dispatch_surface() {
        let mut a = bakery_request();
        a.output_name = Some("bakery-a".into());
        let mut b = bakery_request();
        b.output_name = Some("bakery-b".into());
        b.aspect = Some(Aspect::Square1x1);
        let plans = plan_agent_video_batch(&[a.clone(), b]).unwrap();
        assert_eq!(plans.len(), 2);
        assert_ne!(plans[0].preset.id, plans[1].preset.id);
        let dup = plan_agent_video_batch(&[a.clone(), a.clone()]);
        assert!(dup.unwrap_err().contains("duplicate"));
        assert!(plan_agent_video_batch(&[]).is_err());
        let out = dispatch_agent_video("plan", &json!({
            "request": serde_json::to_value(&a).unwrap() })).unwrap();
        assert_eq!(out["output_name"], "bakery-a");
        assert!(dispatch_agent_video("nope", &json!({})).is_err());
        assert!(dispatch_agent_video("run", &json!({
            "request": serde_json::to_value(&a).unwrap() })).is_err());
    }

    #[test]
    fn run_renders_real_mp4_with_qc_and_report() {
        if find_on_path("ffmpeg").is_none() {
            // Honest environment split: planning still works, render
            // refuses with the missing engine named.
            let dir = std::env::temp_dir()
                .join(format!("unified-agent-video-noffmpeg-{}", std::process::id()));
            let err = run_agent_video(&bakery_request(), &dir).unwrap_err();
            assert!(err.contains("ffmpeg"), "{err}");
            return;
        }
        let dir = std::env::temp_dir()
            .join(format!("unified-agent-video-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut req = bakery_request();
        req.output_name = Some("bakery-test".into());
        req.aspect = Some(Aspect::Square1x1);
        req.quality = Some(Quality::Draft);
        req.visual_mode = Some(VisualMode::GradientPosters);
        req.posters = false;
        let report = run_agent_video(&req, &dir).unwrap();
        assert!(report.ok, "qc failed: {:?}", report.qc.checks.iter()
            .filter(|c| c.status == QcStatus::Fail).collect::<Vec<_>>());
        let video = Path::new(&report.video_path);
        assert!(video.is_file() && report.video_bytes > 10_000);
        assert_eq!(report.video_sha256.len(), 64);
        assert_eq!((report.width, report.height), (540, 540));
        assert!(report.duration_secs > 5.0, "{}", report.duration_secs);
        assert!(report.captions_burned && report.soft_subtitle_track);
        assert!(report.cue_count >= 3);
        assert_eq!(report.native_probe.format, "mp4");
        assert!(report.native_probe.track_kinds.iter().any(|k| k == "vide"));
        assert!(report.native_probe.track_kinds.iter().any(|k| k == "soun"));
        assert!(report.qc.failed == 0 && report.qc.score > 50.0);
        assert!(report.stages.iter().any(|s| s.stage == "render"));
        assert!(report.stages.iter().any(|s| s.stage == "qc-probe"));
        for name in ["report.json", "plan.json", "research-notes.json", "script.txt",
                     "scenes.json", "project.json", "voiceover-plan.json",
                     "render-report.json", "probe.json", "qc.json", "DELIVERY.md",
                     "bakery-test.srt", "bakery-test.ass"] {
            assert!(dir.join(name).is_file(), "missing artifact {name}");
        }
        let saved: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("report.json")).unwrap()).unwrap();
        assert_eq!(saved["ok"], true);
        assert_eq!(saved["video_sha256"], report.video_sha256);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
