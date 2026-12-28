//! Studio render pipeline (wave 10 lane 9; wave 11 lane 2 depth):
//! presets, templates, voiceover planning, batch queue, and a real
//! renderer.
//!
//! Native vs engine-driven (Ali's native-first rule): scene timing,
//! subtitle cues, speech-duration fitting, tone generation, speech
//! pad/trim/fade/normalize and all queue/template/asset logic are
//! native Rust (`studio_native`, `studio_subtitle`, `studio_queue`).
//! ffmpeg is the engine only for video encode/concat, title-text and
//! burned-caption rasterisation, and soft-subtitle muxing; speech
//! synthesis is the local TTS engine in `studio_tts` (flite/espeak/
//! piper). When no TTS engine exists the segment audio is a native
//! clearly-labelled tone placeholder -- never claimed as speech.
//!
//! Renderer shape: speech is synthesized first and scene durations are
//! fitted to the measured voice, each scene renders to a segment
//! (colour card / image / video clip + title text + audio), segments
//! are concatenated, captions are optionally burned in from the ASS
//! track and/or muxed as a soft `mov_text` track, with SRT/ASS
//! sidecars always written.

use crate::studio_project::{
    split_script, AudioTrack, AudioTrackKind, SplitOptions, StudioProject, SubtitleTrack,
    TransitionKind, VisualKind,
};
use crate::studio_native::{mix_music_under_voice, synthesize_music_bed, DuckOptions,
    DuckReport, MusicBed, PcmAudio};
use crate::studio_subtitle::{caption_style_by_id, cue_quality, cues_from_project,
    default_caption_style_id, split_cues_for_frame, to_ass_styled, to_srt, CueQuality};
pub use crate::studio_tts::{detect_tts_provider, find_on_path, TtsProvider};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

// ---------------------------------------------------------------- presets

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderPreset {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bitrate_kbps: u32,
    pub audio_bitrate_kbps: u32,
}

impl RenderPreset {
    pub fn aspect(&self) -> f64 {
        self.width as f64 / self.height as f64
    }
    pub fn is_vertical(&self) -> bool {
        self.height > self.width
    }
}

pub fn all_presets() -> Vec<RenderPreset> {
    let p = |id: &str, name: &str, w, h, fps, vb| RenderPreset {
        id: id.into(),
        name: name.into(),
        width: w,
        height: h,
        fps,
        video_bitrate_kbps: vb,
        audio_bitrate_kbps: 160,
    };
    vec![
        p("youtube-1080", "YouTube 16:9 1080p", 1920, 1080, 30, 8000),
        p("youtube-720", "YouTube 16:9 720p", 1280, 720, 30, 4500),
        p("shorts-1080", "YouTube Shorts 9:16", 1080, 1920, 30, 8000),
        p("reels-1080", "Instagram Reels 9:16", 1080, 1920, 30, 8000),
        p("square-1080", "Square 1:1", 1080, 1080, 30, 6000),
        p("portrait-4x5", "Portrait 4:5", 1080, 1350, 30, 6000),
        // Wave 12: fast draft/preview render at half Shorts size.
        p("shorts-540", "Shorts draft 9:16 (fast preview)", 540, 960, 24, 1400),
        // Wave 13: mid vertical, square draft, small wide (low-bandwidth).
        p("story-720", "Story 9:16 720p", 720, 1280, 30, 4000),
        p("square-540", "Square draft 1:1 (fast preview)", 540, 540, 24, 1200),
        p("wide-854", "Wide 16:9 480p (low bandwidth)", 854, 480, 30, 2000),
        // Wave 16: cinema ultrawide, 3:4 portrait, small wide draft.
        p("cinema-2560", "Cinema 21:9 ultrawide", 2560, 1080, 24, 10000),
        p("portrait-3x4", "Portrait 3:4", 1080, 1440, 30, 6000),
        p("draft-wide-640", "Wide draft 16:9 (fast preview)", 640, 360, 24, 900),
    ]
}

pub fn preset_by_id(id: &str) -> Option<RenderPreset> {
    all_presets().into_iter().find(|p| p.id == id)
}

// --------------------------------------------------------------- templates

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TemplateKind {
    News,
    Tutorial,
    Promo,
    Explainer,
    ProductDemo,
    SocialShort,
    Quote,
    Listicle,
    Announcement,
    Interview,
    Documentary,
    SportsHighlight,
    CookingRecipe,
    TravelGuide,
    BusinessPitch,
    LyricVideo,
    RealEstate,
    FitnessWorkout,
    KidsLesson,
    WeatherUpdate,
    ReviewTestimonial,
    EventCountdown,
    PodcastClip,
    LanguageLesson,
    CharityAppeal,
    HealthTips,
    HistoryStory,
    TechReview,
}

impl TemplateKind {
    pub fn all() -> [TemplateKind; 28] {
        [
            TemplateKind::News,
            TemplateKind::Tutorial,
            TemplateKind::Promo,
            TemplateKind::Explainer,
            TemplateKind::ProductDemo,
            TemplateKind::SocialShort,
            TemplateKind::Quote,
            TemplateKind::Listicle,
            TemplateKind::Announcement,
            TemplateKind::Interview,
            TemplateKind::Documentary,
            TemplateKind::SportsHighlight,
            TemplateKind::CookingRecipe,
            TemplateKind::TravelGuide,
            TemplateKind::BusinessPitch,
            TemplateKind::LyricVideo,
            TemplateKind::RealEstate,
            TemplateKind::FitnessWorkout,
            TemplateKind::KidsLesson,
            TemplateKind::WeatherUpdate,
            TemplateKind::ReviewTestimonial,
            TemplateKind::EventCountdown,
            TemplateKind::PodcastClip,
            TemplateKind::LanguageLesson,
            TemplateKind::CharityAppeal,
            TemplateKind::HealthTips,
            TemplateKind::HistoryStory,
            TemplateKind::TechReview,
        ]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StudioTemplate {
    pub kind: TemplateKind,
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub category: &'static str,
    pub tags: &'static [&'static str],
    pub default_preset_id: &'static str,
    pub palette: &'static [&'static str],
    pub intro_title: &'static str,
    pub outro_title: &'static str,
    /// Guidance shown in the gallery / to the agent for scene structure.
    pub scene_hints: &'static [&'static str],
    /// Suggested burned-caption style (`studio_subtitle` id, wave 12).
    pub caption_style_id: &'static str,
}

pub fn template(kind: TemplateKind) -> StudioTemplate {
    match kind {
        TemplateKind::News => StudioTemplate {
            kind, id: "news", name: "News report",
            description: "Headline intro, report scenes, closing card for a news segment.",
            category: "news", tags: &["news", "report", "headline", "broadcast"],
            default_preset_id: "youtube-1080",
            palette: &["0b1e3a", "12325e", "0e2a4a", "163a66"],
            intro_title: "News", outro_title: "End of report",
            scene_hints: &["Lead with the headline", "One fact per scene", "Close with what happens next"],
            caption_style_id: "boxed-news",
        },
        TemplateKind::Tutorial => StudioTemplate {
            kind, id: "tutorial", name: "Tutorial",
            description: "Step-by-step teaching video with a summary outro.",
            category: "education", tags: &["tutorial", "how-to", "steps", "lesson"],
            default_preset_id: "youtube-1080",
            palette: &["10251c", "173a2b", "1d4a36", "123528"],
            intro_title: "Tutorial", outro_title: "Summary",
            scene_hints: &["State the goal first", "One step per scene", "Recap the steps in the outro"],
            caption_style_id: "classic",
        },
        TemplateKind::Promo => StudioTemplate {
            kind, id: "promo", name: "Vertical promo",
            description: "Short vertical promotion for Shorts and Reels.",
            category: "marketing", tags: &["promo", "vertical", "shorts", "reels", "ad"],
            default_preset_id: "shorts-1080",
            palette: &["3a0b2e", "571245", "72195c", "471038"],
            intro_title: "Promo", outro_title: "Get started",
            scene_hints: &["Hook in the first scene", "Show the benefit, not the feature list", "End with one call to action"],
            caption_style_id: "bold-yellow",
        },
        TemplateKind::Explainer => StudioTemplate {
            kind, id: "explainer", name: "Explainer",
            description: "Plain-language explanation of one idea, scene by scene.",
            category: "education", tags: &["explainer", "concept", "whiteboard", "learn"],
            default_preset_id: "youtube-720",
            palette: &["1c2340", "27336b", "1f2a52", "2f3f7d"],
            intro_title: "Explained", outro_title: "In short",
            scene_hints: &["Ask the question first", "One idea per scene", "Finish with a one-line summary"],
            caption_style_id: "classic",
        },
        TemplateKind::ProductDemo => StudioTemplate {
            kind, id: "product-demo", name: "Product demo",
            description: "Problem, product walkthrough, result and call to action.",
            category: "marketing", tags: &["product", "demo", "walkthrough", "sales"],
            default_preset_id: "youtube-1080",
            palette: &["241a08", "3d2c0e", "2e210b", "4a3612"],
            intro_title: "Product demo", outro_title: "Try it today",
            scene_hints: &["Open on the problem", "Show the product doing the work", "End on the result"],
            caption_style_id: "boxed-news",
        },
        TemplateKind::SocialShort => StudioTemplate {
            kind, id: "social-short", name: "Social short",
            description: "Fast vertical clip built around one strong line.",
            category: "social", tags: &["social", "vertical", "short", "hook"],
            default_preset_id: "reels-1080",
            palette: &["3a120b", "5e1d12", "4a170e", "66241a"],
            intro_title: "Watch this", outro_title: "Follow for more",
            scene_hints: &["First scene is the hook", "Keep scenes under four seconds", "Repeat the key line at the end"],
            caption_style_id: "bold-yellow",
        },
        TemplateKind::Quote => StudioTemplate {
            kind, id: "quote", name: "Quote card",
            description: "Square quote video for feeds, one line per scene.",
            category: "social", tags: &["quote", "square", "feed", "text"],
            default_preset_id: "square-1080",
            palette: &["20242a", "2c323b", "252b33", "343c47"],
            intro_title: "Quote", outro_title: "Share this",
            scene_hints: &["Split the quote across scenes", "Attribute the author in the outro"],
            caption_style_id: "center-quote",
        },
        TemplateKind::Listicle => StudioTemplate {
            kind, id: "listicle", name: "Top list",
            description: "Numbered countdown or top-N list video.",
            category: "entertainment", tags: &["list", "top", "countdown", "ranking"],
            default_preset_id: "youtube-720",
            palette: &["0d2b2b", "144242", "103636", "1a4f4f"],
            intro_title: "Top list", outro_title: "Which is your favourite?",
            scene_hints: &["Number every scene title", "Save the best item for last"],
            caption_style_id: "bold-yellow",
        },
        TemplateKind::Announcement => StudioTemplate {
            kind, id: "announcement", name: "Announcement",
            description: "Portrait announcement with date and detail scenes.",
            category: "news", tags: &["announcement", "event", "portrait", "notice"],
            default_preset_id: "portrait-4x5",
            palette: &["2b0d3a", "43145e", "37104a", "4f1a66"],
            intro_title: "Announcement", outro_title: "See you there",
            scene_hints: &["Say what and when first", "One detail per scene", "Repeat the date in the outro"],
            caption_style_id: "top-banner",
        },
        TemplateKind::Interview => StudioTemplate {
            kind, id: "interview", name: "Interview",
            description: "Question-and-answer structure with speaker cards.",
            category: "talk", tags: &["interview", "qa", "talk", "podcast"],
            default_preset_id: "youtube-1080",
            palette: &["14202e", "1e3045", "182839", "243a52"],
            intro_title: "Interview", outro_title: "Thanks for watching",
            scene_hints: &["Alternate question and answer scenes", "Name the speaker in scene titles"],
            caption_style_id: "minimal",
        },
        TemplateKind::Documentary => StudioTemplate {
            kind, id: "documentary", name: "Documentary",
            description: "Long-form story with chapter cards and a reflective close.",
            category: "film", tags: &["documentary", "story", "chapters", "long-form"],
            default_preset_id: "youtube-1080",
            palette: &["191410", "2a2018", "211a13", "36291c"],
            intro_title: "Documentary", outro_title: "The end",
            scene_hints: &["Open on the place or person", "One chapter per scene group", "Close on what changed"],
            caption_style_id: "minimal",
        },
        TemplateKind::SportsHighlight => StudioTemplate {
            kind, id: "sports-highlight", name: "Sports highlight",
            description: "Fast vertical highlight reel with big score captions.",
            category: "sports", tags: &["sports", "highlight", "vertical", "score", "reel"],
            default_preset_id: "shorts-1080",
            palette: &["0a2e14", "11451f", "0d3a19", "17592a"],
            intro_title: "Highlights", outro_title: "Full time",
            scene_hints: &["Best moment first", "Put the score in every scene title", "End on the result"],
            caption_style_id: "bold-yellow",
        },
        TemplateKind::CookingRecipe => StudioTemplate {
            kind, id: "cooking-recipe", name: "Cooking recipe",
            description: "Ingredients, steps and plating for a recipe video.",
            category: "lifestyle", tags: &["cooking", "recipe", "food", "kitchen", "steps"],
            default_preset_id: "portrait-4x5",
            palette: &["33160a", "4d2110", "3f1b0d", "5e2a14"],
            intro_title: "Recipe", outro_title: "Enjoy your meal",
            scene_hints: &["List ingredients first", "One cooking step per scene", "Show the finished dish last"],
            caption_style_id: "boxed-news",
        },
        TemplateKind::TravelGuide => StudioTemplate {
            kind, id: "travel-guide", name: "Travel guide",
            description: "Place-by-place guide with tips and a route summary.",
            category: "lifestyle", tags: &["travel", "guide", "places", "tips", "route"],
            default_preset_id: "youtube-720",
            palette: &["0a2a33", "11404d", "0d3540", "17525f"],
            intro_title: "Travel guide", outro_title: "Safe travels",
            scene_hints: &["Name each place in its scene title", "One practical tip per scene", "Summarise the route in the outro"],
            caption_style_id: "classic",
        },
        TemplateKind::BusinessPitch => StudioTemplate {
            kind, id: "business-pitch", name: "Business pitch",
            description: "Problem, market, product and the ask, in pitch order.",
            category: "business", tags: &["business", "pitch", "startup", "investor", "sales"],
            default_preset_id: "youtube-1080",
            palette: &["101826", "1a2740", "141f33", "223354"],
            intro_title: "Pitch", outro_title: "Thank you",
            scene_hints: &["Problem before product", "One number per scene", "End with the exact ask"],
            caption_style_id: "boxed-news",
        },
        TemplateKind::LyricVideo => StudioTemplate {
            kind, id: "lyric-video", name: "Lyric video",
            description: "Centred line-by-line lyrics over colour scenes.",
            category: "music", tags: &["music", "lyrics", "song", "vertical", "text"],
            default_preset_id: "reels-1080",
            palette: &["160a2e", "221145", "1b0d38", "2c1759"],
            intro_title: "Lyrics", outro_title: "Thanks for listening",
            scene_hints: &["One lyric line per scene", "Match scene length to the sung line", "Repeat the chorus lines"],
            caption_style_id: "center-quote",
        },
        TemplateKind::RealEstate => StudioTemplate {
            kind, id: "real-estate", name: "Real estate tour",
            description: "Room-by-room property tour with price and contact outro.",
            category: "business", tags: &["real-estate", "property", "tour", "house", "rent"],
            default_preset_id: "youtube-1080",
            palette: &["1d2a1a", "2c4028", "24351f", "385233"],
            intro_title: "Property tour", outro_title: "Book a viewing",
            scene_hints: &["Open on the best room", "Name each room and its size", "Price and contact in the outro"],
            caption_style_id: "boxed-news",
        },
        TemplateKind::FitnessWorkout => StudioTemplate {
            kind, id: "fitness-workout", name: "Fitness workout",
            description: "Vertical follow-along workout, one exercise per scene.",
            category: "sports", tags: &["fitness", "workout", "exercise", "vertical", "health"],
            default_preset_id: "shorts-1080",
            palette: &["2e0a0a", "471212", "3a0e0e", "5c1a1a"],
            intro_title: "Workout", outro_title: "Well done",
            scene_hints: &["Warm-up first", "Reps and seconds in every scene title", "Cool down in the outro"],
            caption_style_id: "karaoke-pop",
        },
        TemplateKind::KidsLesson => StudioTemplate {
            kind, id: "kids-lesson", name: "Kids lesson",
            description: "Bright, slow-paced lesson with big friendly captions.",
            category: "education", tags: &["kids", "lesson", "children", "learn", "school"],
            default_preset_id: "youtube-720",
            palette: &["123a5e", "1a5282", "16466e", "22679e"],
            intro_title: "Lesson time", outro_title: "Great job",
            scene_hints: &["One new word or idea per scene", "Repeat the key line", "Praise in the outro"],
            caption_style_id: "large-accessible",
        },
        TemplateKind::WeatherUpdate => StudioTemplate {
            kind, id: "weather-update", name: "Weather update",
            description: "Today, tomorrow and the week ahead in three beats.",
            category: "news", tags: &["weather", "forecast", "today", "temperature"],
            default_preset_id: "portrait-4x5",
            palette: &["0a2e4a", "11466e", "0d3a5c", "175a8a"],
            intro_title: "Weather", outro_title: "Stay safe",
            scene_hints: &["Today first with the temperature", "One day per scene", "Warn about extremes early"],
            caption_style_id: "top-banner",
        },
        TemplateKind::ReviewTestimonial => StudioTemplate {
            kind, id: "review-testimonial", name: "Review / testimonial",
            description: "Customer story: before, experience, verdict.",
            category: "marketing", tags: &["review", "testimonial", "customer", "trust", "sales"],
            default_preset_id: "square-1080",
            palette: &["2a2118", "403325", "352a1e", "52422f"],
            intro_title: "Customer story", outro_title: "Join them",
            scene_hints: &["Start with the customer's problem", "Quote their exact words", "End with the verdict"],
            caption_style_id: "serif-elegant",
        },
        TemplateKind::EventCountdown => StudioTemplate {
            kind, id: "event-countdown", name: "Event countdown",
            description: "Days-to-go announcement building to the date.",
            category: "social", tags: &["event", "countdown", "date", "vertical", "announcement"],
            default_preset_id: "reels-1080",
            palette: &["33102e", "4d1845", "40143a", "631f58"],
            intro_title: "Coming soon", outro_title: "Save the date",
            scene_hints: &["Days remaining in the first scene", "One highlight per scene", "Date and place in the outro"],
            caption_style_id: "bold-yellow",
        },
        TemplateKind::PodcastClip => StudioTemplate {
            kind, id: "podcast-clip", name: "Podcast clip",
            description: "Vertical audiogram clip: hook quote, key exchange, episode outro.",
            category: "talk", tags: &["podcast", "audiogram", "clip", "vertical", "quote"],
            default_preset_id: "shorts-1080",
            palette: &["1a1033", "2a1a52", "211440", "37236b"],
            intro_title: "Podcast clip", outro_title: "Full episode out now",
            scene_hints: &["Open on the strongest quote", "Name the guest in a scene title", "End with the episode title"],
            caption_style_id: "highlighter",
        },
        TemplateKind::LanguageLesson => StudioTemplate {
            kind, id: "language-lesson", name: "Language lesson",
            description: "Word-by-word vocabulary lesson with slow repeat scenes.",
            category: "education", tags: &["language", "vocabulary", "lesson", "words", "learn"],
            default_preset_id: "portrait-3x4",
            palette: &["0d2b1f", "14402e", "103626", "1a523c"],
            intro_title: "New words", outro_title: "Practice today",
            scene_hints: &["One word per scene with its meaning", "Repeat each word slowly", "Recap all words in the outro"],
            caption_style_id: "kids-bubble",
        },
        TemplateKind::CharityAppeal => StudioTemplate {
            kind, id: "charity-appeal", name: "Charity appeal",
            description: "Story, need and a clear giving call to action.",
            category: "community", tags: &["charity", "appeal", "donate", "community", "help"],
            default_preset_id: "portrait-4x5",
            palette: &["2b1a0d", "402614", "36200f", "52331a"],
            intro_title: "Please help", outro_title: "Thank you for giving",
            scene_hints: &["Tell one person's story first", "State the exact need and cost", "One clear way to give in the outro"],
            caption_style_id: "serif-elegant",
        },
        TemplateKind::HealthTips => StudioTemplate {
            kind, id: "health-tips", name: "Health tips",
            description: "Short evidence-led health tips with a disclaimer outro.",
            category: "health", tags: &["health", "tips", "wellness", "doctor", "advice"],
            default_preset_id: "shorts-1080",
            palette: &["0a2e2a", "11453f", "0d3a35", "175a52"],
            intro_title: "Health tip", outro_title: "Not medical advice",
            scene_hints: &["One tip per scene", "Say who it is for", "Keep the disclaimer in the outro"],
            caption_style_id: "large-accessible",
        },
        TemplateKind::HistoryStory => StudioTemplate {
            kind, id: "history-story", name: "History story",
            description: "Date-led historical story with chapter cards.",
            category: "education", tags: &["history", "story", "dates", "documentary", "past"],
            default_preset_id: "cinema-2560",
            palette: &["241c10", "382a18", "2e2313", "47361f"],
            intro_title: "History", outro_title: "What happened next",
            scene_hints: &["Open with the date and place", "One event per scene in order", "Close with why it still matters"],
            caption_style_id: "documentary-lower",
        },
        TemplateKind::TechReview => StudioTemplate {
            kind, id: "tech-review", name: "Tech review",
            description: "Specs, hands-on verdict and who should buy it.",
            category: "technology", tags: &["tech", "review", "gadget", "specs", "verdict"],
            default_preset_id: "youtube-1080",
            palette: &["101418", "1a2129", "141a20", "232e38"],
            intro_title: "Review", outro_title: "The verdict",
            scene_hints: &["Price and headline spec first", "One strength and one weakness per scene", "End with who it is for"],
            caption_style_id: "boxed-news",
        },
    }
}

pub fn all_templates() -> Vec<StudioTemplate> {
    TemplateKind::all().into_iter().map(template).collect()
}

pub fn template_by_id(id: &str) -> Option<StudioTemplate> {
    all_templates().into_iter().find(|t| t.id == id)
}

/// Build a project from a template + script: intro card, script scenes,
/// outro card, a planned voiceover track and a narration subtitle track.
pub fn apply_template(
    kind: TemplateKind,
    name: &str,
    language: &str,
    script: &str,
) -> StudioProject {
    let t = template(kind);
    let mut project = StudioProject::new(name, language);
    let mut scenes = split_script(script, &SplitOptions::default(), t.palette);
    // Wave 21: the intro card carries the project's own title --
    // specific to this video -- as its on-screen title, spoken
    // narration and subtitle. The template's generic intro word
    // ("Promo", "News", ...) must never reach the voiceover or the
    // subtitle track. The outro card is visual-only (empty
    // narration: silent under the music, no generic subtitle).
    let intro_title = if name.trim().is_empty() { t.intro_title } else { name.trim() };
    let card = |id: &str, title: &str, narration: &str, hex: &str| crate::studio_project::Scene {
        id: id.into(),
        title: title.into(),
        narration: narration.into(),
        visual: VisualKind::Color { hex: hex.into() },
        duration_secs: 1.2,
        transition_in: crate::studio_project::Transition {
            kind: TransitionKind::Fade,
            duration_secs: 0.4,
        },
    };
    let mut all = vec![card("intro", intro_title, intro_title, t.palette[0])];
    all.append(&mut scenes);
    all.push(card("outro", t.outro_title, "", t.palette[t.palette.len() - 1]));
    project.scenes = all;
    project.audio_tracks.push(AudioTrack {
        id: "voiceover".into(),
        kind: AudioTrackKind::Voiceover,
        source: None,
        start_secs: 0.0,
        gain_db: 0.0,
    });
    project.subtitle_tracks.push(SubtitleTrack {
        id: format!("sub-{language}"),
        language: language.into(),
        from_narration: true,
    });
    project
}

/// Build a project from a template id (gallery / API entry point).
pub fn apply_template_by_id(
    template_id: &str,
    name: &str,
    language: &str,
    script: &str,
) -> Result<StudioProject, String> {
    let t = template_by_id(template_id)
        .ok_or_else(|| format!("unknown template: {template_id}"))?;
    Ok(apply_template(t.kind, name, language, script))
}

// -------------------------------------------------------------- voiceover

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceoverSegment {
    pub scene_id: String,
    pub text: String,
    pub start_secs: f64,
    pub duration_secs: f64,
    pub output_file: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceoverPlan {
    pub provider_label: String,
    pub is_speech: bool,
    pub segments: Vec<VoiceoverSegment>,
}

pub fn plan_voiceover(project: &StudioProject, provider: &TtsProvider) -> VoiceoverPlan {
    let mut t = 0.0;
    let segments = project
        .scenes
        .iter()
        .map(|s| {
            let seg = VoiceoverSegment {
                scene_id: s.id.clone(),
                text: s.narration.clone(),
                start_secs: t,
                duration_secs: s.duration_secs,
                output_file: format!("vo-{}.wav", s.id),
            };
            t += s.duration_secs;
            seg
        })
        .collect();
    VoiceoverPlan { provider_label: provider.label(), is_speech: provider.is_speech(), segments }
}

// ------------------------------------------------------------ batch queue

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum JobStatus {
    Queued,
    Running,
    Done,
    Failed { message: String },
    Cancelled,
}

impl JobStatus {
    /// Stable lowercase id for APIs / UI polling.
    pub fn id(&self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Done => "done",
            JobStatus::Failed { .. } => "failed",
            JobStatus::Cancelled => "cancelled",
        }
    }
    pub fn is_terminal(&self) -> bool {
        matches!(self, JobStatus::Done | JobStatus::Failed { .. } | JobStatus::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderJob {
    pub id: String,
    pub project_name: String,
    pub preset_id: String,
    pub output_path: String,
    pub priority: i32,
    pub status: JobStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BatchQueue {
    pub jobs: Vec<RenderJob>,
}

impl BatchQueue {
    /// Enqueue; rejects duplicate ids, duplicate outputs, unknown presets.
    pub fn enqueue(&mut self, job: RenderJob) -> Result<(), String> {
        if job.id.trim().is_empty() || job.output_path.trim().is_empty() {
            return Err("job id and output path must not be empty".to_string());
        }
        if job.status != JobStatus::Queued {
            return Err(format!("job {} must be enqueued as Queued", job.id));
        }
        if preset_by_id(&job.preset_id).is_none() {
            return Err(format!("unknown preset: {}", job.preset_id));
        }
        if self.jobs.iter().any(|j| j.id == job.id) {
            return Err(format!("duplicate job id: {}", job.id));
        }
        if self.jobs.iter().any(|j| j.output_path == job.output_path) {
            return Err(format!("duplicate output path: {}", job.output_path));
        }
        self.jobs.push(job);
        Ok(())
    }

    /// Highest priority queued job (FIFO within a priority), marked Running.
    pub fn next_pending(&mut self) -> Option<RenderJob> {
        let idx = self
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| j.status == JobStatus::Queued)
            .max_by_key(|(i, j)| (j.priority, std::cmp::Reverse(*i)))
            .map(|(i, _)| i)?;
        self.jobs[idx].status = JobStatus::Running;
        Some(self.jobs[idx].clone())
    }

    pub fn mark(&mut self, id: &str, status: JobStatus) -> bool {
        match self.jobs.iter_mut().find(|j| j.id == id) {
            Some(j) => {
                j.status = status;
                true
            }
            None => false,
        }
    }

    /// (queued, running, done, failed)
    pub fn summary(&self) -> (usize, usize, usize, usize) {
        let mut s = (0, 0, 0, 0);
        for j in &self.jobs {
            match j.status {
                JobStatus::Queued => s.0 += 1,
                JobStatus::Running => s.1 += 1,
                JobStatus::Done => s.2 += 1,
                JobStatus::Failed { .. } => s.3 += 1,
                JobStatus::Cancelled => {}
            }
        }
        s
    }
}

/// Drain a batch queue: for each pending job (priority order) resolve
/// its project, render it, and mark Done/Failed. A failed job does not
/// stop the batch; every outcome is returned in execution order.
pub fn run_batch<F>(
    queue: &mut BatchQueue,
    provider: &TtsProvider,
    work_root: &Path,
    mut resolve: F,
) -> Vec<Result<RenderReport, String>>
where
    F: FnMut(&RenderJob) -> Option<StudioProject>,
{
    let mut outcomes = Vec::new();
    while let Some(job) = queue.next_pending() {
        let result = resolve(&job)
            .ok_or_else(|| format!("no project resolved for job {}", job.id))
            .and_then(|project| {
                let preset = preset_by_id(&job.preset_id)
                    .ok_or_else(|| format!("unknown preset: {}", job.preset_id))?;
                render_project(
                    &project,
                    &preset,
                    Path::new(&job.output_path),
                    &work_root.join(&job.id),
                    provider,
                )
            });
        match &result {
            Ok(_) => queue.mark(&job.id, JobStatus::Done),
            Err(e) => queue.mark(&job.id, JobStatus::Failed { message: e.clone() }),
        };
        outcomes.push(result);
    }
    outcomes
}

// ---------------------------------------------------------------- renderer

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderReport {
    pub output_path: String,
    pub preset_id: String,
    pub scenes_rendered: usize,
    pub planned_duration_secs: f64,
    pub subtitle_srt: String,
    pub subtitle_ass: String,
    pub voiceover_label: String,
    pub voiceover_is_speech: bool,
    pub ffmpeg_commands_run: usize,
    /// Wave 11 additions (defaulted so older report JSON still loads).
    #[serde(default)]
    pub actual_duration_secs: f64,
    #[serde(default)]
    pub captions_burned: bool,
    #[serde(default)]
    pub soft_subtitle_track: bool,
    #[serde(default)]
    pub speech_scenes: usize,
    #[serde(default)]
    pub tone_scenes: usize,
    /// Final per-scene durations after fitting to the measured voice.
    #[serde(default)]
    pub scene_durations_secs: Vec<f64>,
    #[serde(default)]
    pub output_bytes: u64,
    /// Burned-caption style used (wave 12; empty in older reports).
    #[serde(default)]
    pub caption_style_id: String,
    /// Music mixed under the voice (wave 13; empty = no music).
    /// Label states native bed vs user file + decode engine honestly.
    #[serde(default)]
    pub music_label: String,
    #[serde(default)]
    pub music_duck: Option<DuckReport>,
    /// Caption timing quality of the shipped cues (wave 13).
    #[serde(default)]
    pub cue_quality: Option<CueQuality>,
}

/// Render choices beyond preset/provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderOptions {
    /// Burn captions into the video frames (ASS via libass).
    pub burn_captions: bool,
    /// Also mux a soft `mov_text` subtitle track.
    pub keep_soft_subtitles: bool,
    /// Draw the scene title card text.
    pub title_cards: bool,
    /// Burned-caption style id (`studio_subtitle::all_caption_styles`).
    #[serde(default = "default_caption_style_id")]
    pub caption_style_id: String,
    /// Native synthesized music bed id (`calm-pad`/`bright-pad`/
    /// `deep-pad`, wave 13), ducked under the voice. `None` = none.
    /// A sourced Music track in the project is mixed the same way.
    #[serde(default)]
    pub music_bed_id: Option<String>,
    #[serde(default = "default_music_gain_db")]
    pub music_gain_db: f64,
    #[serde(default = "default_duck_db")]
    pub duck_db: f64,
    /// Requested total duration the scene timing was fitted to
    /// (wave 21). When set, speech longer than its fitted scene is
    /// pitch-preserved time-compressed (ffmpeg `atempo`, labelled
    /// engine) to honour the requested duration instead of
    /// stretching the scene past it. `None` keeps the legacy
    /// stretch-to-voice behaviour.
    #[serde(default)]
    pub target_duration_secs: Option<f64>,
}

fn default_music_gain_db() -> f64 { -14.0 }
fn default_duck_db() -> f64 { 9.0 }

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            burn_captions: true,
            keep_soft_subtitles: true,
            title_cards: true,
            caption_style_id: default_caption_style_id(),
            music_bed_id: None,
            music_gain_db: default_music_gain_db(),
            duck_db: default_duck_db(),
            target_duration_secs: None,
        }
    }
}

/// One progress event from the renderer. The batch queue turns these
/// into the pollable state the web UI reads (`studio_queue`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderProgress {
    /// preparing | voiceover | scene | concat | captions | mux | done
    pub stage: String,
    pub scene_index: usize,
    pub scenes_total: usize,
    pub percent: f64,
    pub message: String,
}

fn run(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{what}: cannot run ffmpeg: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let tail: String = String::from_utf8_lossy(&out.stderr)
            .lines()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        Err(format!("{what}: ffmpeg failed ({})\n{tail}", out.status))
    }
}

pub fn find_font() -> Option<PathBuf> {
    [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "C:\\Windows\\Fonts\\arialbd.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

fn escape_filter_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").replace(':', "\\:").replace('\'', "\\'")
}

/// Wrap a scene title to fit the frame width at the chosen font size.
fn wrap_title(title: &str, width: u32, font_size: u32) -> String {
    let chars_per_line = ((width as f64) / (font_size as f64 * 0.62)).floor().max(8.0) as usize;
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for w in title.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + w.chars().count() > chars_per_line {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(w);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.is_empty() { title.to_string() } else { lines.join("\n") }
}

/// Native scene-audio preparation: fit a synthesized speech WAV (or a
/// native tone) to the exact scene duration with fades and peak
/// normalization, all in Rust. Returns the prepared WAV path.
fn prepare_scene_audio(
    speech_wav: Option<&Path>,
    tone_freq_hz: f64,
    duration_secs: f64,
    silent: bool,
    out_wav: &Path,
) -> Result<PcmAudio, String> {
    let mut audio = match speech_wav {
        Some(wav) => {
            let raw = PcmAudio::read_wav(wav)?;
            // Native resample to the render rate, then exact fit.
            let mut a = raw.resample_linear(48000);
            a.normalize_to_peak(0.89);
            a.fade_in(0.02);
            a.pad_or_trim_to(duration_secs);
            a.fade_out(0.05);
            a
        }
        // A narration-free card (outro) is silence under the music,
        // never a tone beep pretending to be a voice scene.
        None if silent => PcmAudio::silence(48000, 1, duration_secs),
        None => PcmAudio::tone(tone_freq_hz, duration_secs, 48000),
    };
    if audio.channels == 1 {
        // Duplicate mono to stereo natively so every segment matches.
        let mut stereo = Vec::with_capacity(audio.samples.len() * 2);
        for s in &audio.samples {
            stereo.push(*s);
            stereo.push(*s);
        }
        audio.samples = stereo;
        audio.channels = 2;
    }
    audio.write_wav(out_wav).map_err(|e| e.to_string())?;
    Ok(audio)
}

/// Render a project to a real MP4. Legacy entry point: soft subtitles
/// only, no burn-in (wave-10 behaviour preserved exactly).
pub fn render_project(
    project: &StudioProject,
    preset: &RenderPreset,
    output: &Path,
    work_dir: &Path,
    provider: &TtsProvider,
) -> Result<RenderReport, String> {
    let options = RenderOptions {
        burn_captions: false,
        keep_soft_subtitles: true,
        title_cards: true,
        caption_style_id: default_caption_style_id(),
        ..RenderOptions::default()
    };
    render_project_with_options(project, preset, output, work_dir, provider, &options, &mut |_| true)
}

/// Full renderer (wave 11): speech-first timing fit, native audio
/// preparation, optional burned-in captions plus soft track, and a
/// progress callback. The callback returns `false` to cancel between
/// stages; cancellation is reported as `Err("cancelled by user")`.
#[allow(clippy::too_many_arguments)]
pub fn render_project_with_options(
    project: &StudioProject,
    preset: &RenderPreset,
    output: &Path,
    work_dir: &Path,
    provider: &TtsProvider,
    options: &RenderOptions,
    progress: &mut dyn FnMut(&RenderProgress) -> bool,
) -> Result<RenderReport, String> {
    project.validate().map_err(|e| e.join("; "))?;
    if preset.width == 0 || preset.height == 0 || preset.width % 2 != 0 || preset.height % 2 != 0 {
        return Err(format!(
            "preset {} has invalid dimensions {}x{} (must be non-zero and even for yuv420p)",
            preset.id, preset.width, preset.height
        ));
    }
    if output.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref() != Some("mp4") {
        return Err(format!("output must be an .mp4 file: {}", output.display()));
    }
    // Never silently drop a planned track: sourced Music tracks are
    // mixed under the voice (wave 13); sourced voiceover/effects and
    // non-narration subtitle tracks are still refused, not dropped.
    for track in &project.audio_tracks {
        if let Some(src) = &track.source {
            if track.kind != AudioTrackKind::Music {
                return Err(format!(
                    "audio track {} has a source file; only sourced Music tracks are mixed by this renderer",
                    track.id
                ));
            }
            if !Path::new(src).exists() {
                return Err(format!("music track {} source not found: {src}", track.id));
            }
        }
    }
    let music_bed = match &options.music_bed_id {
        Some(id) => Some(MusicBed::from_id(id)
            .ok_or_else(|| format!("unknown music bed: {id}"))?),
        None => None,
    };
    let duck_opts = DuckOptions {
        music_gain_db: options.music_gain_db,
        duck_db: options.duck_db,
        ..DuckOptions::default()
    };
    duck_opts.validate()?;
    for track in &project.subtitle_tracks {
        if !track.from_narration {
            return Err(format!(
                "subtitle track {} is not narration-derived; external subtitle files are not muxed by this renderer yet",
                track.id
            ));
        }
    }
    let caption_style = caption_style_by_id(&options.caption_style_id)
        .ok_or_else(|| format!("unknown caption style: {}", options.caption_style_id))?;
    if find_on_path("ffmpeg").is_none() {
        return Err("ffmpeg not found on PATH; install ffmpeg to render".to_string());
    }
    std::fs::create_dir_all(work_dir).map_err(|e| e.to_string())?;
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let scenes_total = project.scenes.len();
    let mut emit = |stage: &str, scene_index: usize, percent: f64, message: String| -> Result<(), String> {
        let event = RenderProgress {
            stage: stage.to_string(),
            scene_index,
            scenes_total,
            percent: percent.clamp(0.0, 100.0),
            message,
        };
        if progress(&event) {
            Ok(())
        } else {
            Err("cancelled by user".to_string())
        }
    };
    emit("preparing", 0, 2.0, format!("Preparing {} scenes", scenes_total))?;

    // ---- Voiceover first (native timing fit): synthesize every
    // narrated scene and measure the real speech. Without a
    // requested total duration, scenes too short for their
    // narration stretch so speech is never truncated. With a
    // target (wave 21: "make a 15 second video"), scene timing is
    // already fitted to that total, so over-long speech is
    // pitch-preserved time-compressed into its scene (ffmpeg
    // `atempo`) instead of pushing the video past the request;
    // compression beyond 3x would be unintelligible, so only
    // then does the scene stretch and the total honestly miss.
    // Narration-free cards are silent, never TTS'd or toned.
    let mut effective = project.clone();
    let mut speech_wavs: Vec<Option<PathBuf>> = Vec::with_capacity(scenes_total);
    let mut speech_scenes = 0usize;
    let mut narration_scenes = 0usize;
    let mut commands = 0usize;
    for (i, scene) in project.scenes.iter().enumerate() {
        let mut wav: Option<PathBuf> = None;
        if !scene.narration.trim().is_empty() {
            narration_scenes += 1;
            if provider.is_speech() {
                let raw_wav = work_dir.join(format!("vo-raw-{i:03}.wav"));
                match crate::studio_tts::synthesize(provider, &scene.narration, &raw_wav) {
                    Ok(result) => {
                        let scene_secs = effective.scenes[i].duration_secs;
                        let needed = result.duration_secs + 0.35;
                        let mut chosen = raw_wav.clone();
                        if needed > scene_secs {
                            let factor = result.duration_secs
                                / (scene_secs - 0.15).max(0.2);
                            if options.target_duration_secs.is_some()
                                && factor <= 3.0
                            {
                                let fast_wav = work_dir.join(format!("vo-fit-{i:03}.wav"));
                                // atempo accepts 0.5..=100 in modern
                                // ffmpeg; chain two stages for safety
                                // on older builds (each <= 2.0).
                                let filter = if factor > 2.0 {
                                    format!("atempo=2.0,atempo={:.4}", factor / 2.0)
                                } else {
                                    format!("atempo={factor:.4}")
                                };
                                match run(
                                    Command::new("ffmpeg")
                                        .args(["-y", "-v", "error", "-i"])
                                        .arg(&raw_wav)
                                        .args(["-filter:a", &filter, "-ar", "48000"])
                                        .arg(&fast_wav),
                                    "voice time-compression",
                                ) {
                                    Ok(()) => {
                                        commands += 1;
                                        chosen = fast_wav;
                                    }
                                    Err(e) => {
                                        eprintln!("voice fit scene {} failed, stretching: {e}", scene.id);
                                        effective.scenes[i].duration_secs = needed;
                                    }
                                }
                            } else {
                                effective.scenes[i].duration_secs = needed;
                            }
                        }
                        speech_scenes += 1;
                        wav = Some(chosen);
                    }
                    Err(e) => {
                        // Honest per-scene fallback, counted in the report.
                        eprintln!("voiceover scene {} fell back to tone: {e}", scene.id);
                    }
                }
            }
        }
        speech_wavs.push(wav);
        emit(
            "voiceover",
            i + 1,
            2.0 + 13.0 * (i + 1) as f64 / scenes_total as f64,
            format!("Voiceover scene {}/{}", i + 1, scenes_total),
        )?;
    }
    let tone_scenes = narration_scenes - speech_scenes;
    let font = find_font();
    // Title size follows the narrower dimension so vertical frames
    // do not clip title text (wave 12 evidence frame caught this).
    let font_size = (preset.height / 14).min(preset.width / 10).max(24);

    // Subtitle sidecars next to the output, timed to the fitted scenes.
    let cues = cues_from_project(&effective);
    let stem = output.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let out_dir = output.parent().unwrap_or(Path::new("."));
    let srt_path = out_dir.join(format!("{stem}.srt"));
    let ass_path = out_dir.join(format!("{stem}.ass"));
    std::fs::write(&srt_path, to_srt(&cues)).map_err(|e| e.to_string())?;
    // Burned cues are frame-split (wave 13) so large shorts fonts
    // never wrap to a wall of text; the soft SRT keeps full cues.
    let burned_cues = split_cues_for_frame(&cues, preset.width, preset.height, &caption_style);
    std::fs::write(
        &ass_path,
        to_ass_styled(&burned_cues, preset.width, preset.height, &project.name, &caption_style)?,
    )
    .map_err(|e| e.to_string())?;

    let mut segment_paths: Vec<PathBuf> = Vec::new();
    let mut scene_audios: Vec<PcmAudio> = Vec::new();
    for (i, scene) in effective.scenes.iter().enumerate() {
        let seg = work_dir.join(format!("seg-{i:03}.mp4"));
        let dur = format!("{:.3}", scene.duration_secs);
        let scale_crop = format!(
            "scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},fps={fps},format=yuv420p",
            w = preset.width, h = preset.height, fps = preset.fps
        );
        let mut vf = scale_crop;
        if options.title_cards {
            if let Some(font) = &font {
                let title_file = work_dir.join(format!("title-{i:03}.txt"));
                std::fs::write(&title_file, wrap_title(&scene.title, preset.width, font_size))
                    .map_err(|e| e.to_string())?;
                vf.push_str(&format!(
                    ",drawtext=fontfile='{font}':textfile='{tf}':fontsize={font_size}:fontcolor=white:\
                     x=(w-text_w)/2:y=(h-text_h)/2:box=1:boxcolor=black@0.45:boxborderw=18:expansion=none:text_align=center:line_spacing=8",
                    font = escape_filter_path(font),
                    tf = escape_filter_path(&title_file),
                ));
            }
        }
        // Fade transitions are real filters; dissolve/slide fall back to
        // fade in this segment renderer (labelled in docs, not hidden).
        if scene.transition_in.kind != TransitionKind::Cut && scene.transition_in.duration_secs > 0.0 {
            let d = scene.transition_in.duration_secs;
            vf.push_str(&format!(",fade=t=in:st=0:d={d:.3}"));
            let out_st = (scene.duration_secs - d).max(0.0);
            vf.push_str(&format!(",fade=t=out:st={out_st:.3}:d={d:.3}"));
        }

        // Native audio: prepared speech or native tone, exact duration.
        let audio_wav = work_dir.join(format!("audio-{i:03}.wav"));
        let tone_freq = 330.0 + (i as f64 % 8.0) * 55.0;
        scene_audios.push(prepare_scene_audio(
            speech_wavs[i].as_deref(),
            tone_freq,
            scene.duration_secs,
            scene.narration.trim().is_empty(),
            &audio_wav,
        )?);

        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-y", "-v", "error"]);
        match &scene.visual {
            VisualKind::Color { hex } => {
                cmd.args([
                    "-f", "lavfi",
                    "-i", &format!("color=c=0x{hex}:s={}x{}:r={}:d={dur}", preset.width, preset.height, preset.fps),
                ]);
            }
            VisualKind::Image { path } => {
                cmd.args(["-loop", "1", "-t", &dur, "-i", path]);
            }
            VisualKind::Video { path } => {
                cmd.args(["-stream_loop", "-1", "-t", &dur, "-i", path]);
            }
        }
        cmd.arg("-i").arg(&audio_wav);
        cmd.args(["-vf", &vf])
            .args(["-t", &dur])
            .args(["-c:v", "libx264", "-preset", "veryfast"])
            .args(["-b:v", &format!("{}k", preset.video_bitrate_kbps)])
            .args(["-c:a", "aac", "-b:a", &format!("{}k", preset.audio_bitrate_kbps)])
            .args(["-ar", "48000", "-ac", "2"])
            .arg(&seg);
        run(&mut cmd, &format!("scene {}", scene.id))?;
        commands += 1;
        segment_paths.push(seg);
        emit(
            "scene",
            i + 1,
            15.0 + 60.0 * (i + 1) as f64 / scenes_total as f64,
            format!("Rendered scene {}/{} ({})", i + 1, scenes_total, scene.id),
        )?;
    }

    // Concatenate segments (identical codecs/params by construction).
    let list_file = work_dir.join("concat.txt");
    let list: String = segment_paths
        .iter()
        .map(|p| {
            let norm = p.to_string_lossy().replace(r"\\?\UNC\", r"\\").replace(r"\\?\", "").replace('\\', "/");
            format!("file '{}'\n", norm.replace('\'', "'\\''"))
        })
        .collect();
    std::fs::write(&list_file, list).map_err(|e| e.to_string())?;
    let joined = work_dir.join("joined.mp4");
    run(
        Command::new("ffmpeg").args(["-y", "-v", "error", "-f", "concat", "-safe", "0", "-i"])
            .arg(&list_file)
            .args(["-c", "copy"])
            .arg(&joined),
        "concat",
    )?;
    commands += 1;
    emit("concat", scenes_total, 80.0, "Scenes joined".to_string())?;

    // ---- Captions: burn-in (libass rasterises the ASS track into the
    // frames; video re-encodes, audio copies) and/or soft mov_text.
    let mut current = joined;
    let mut captions_burned = false;
    if options.burn_captions && !cues.is_empty() {
        let burned = work_dir.join("burned.mp4");
        let ass_filter = format!("ass=filename='{}'", escape_filter_path(&ass_path));
        run(
            Command::new("ffmpeg").args(["-y", "-v", "error", "-i"])
                .arg(&current)
                .args(["-vf", &ass_filter])
                .args(["-c:v", "libx264", "-preset", "veryfast"])
                .args(["-b:v", &format!("{}k", preset.video_bitrate_kbps)])
                .args(["-c:a", "copy"])
                .arg(&burned),
            "caption burn-in",
        )?;
        commands += 1;
        captions_burned = true;
        current = burned;
        emit("captions", scenes_total, 90.0, "Captions burned into frames".to_string())?;
    }

    // ---- Music (wave 13): native ducked mix over the programme
    // voice track. Beds are synthesized natively; a user music file
    // is read natively when WAV, otherwise decoded by ffmpeg (engine,
    // labelled in the report). The mix itself is native Rust.
    let mut music_label = String::new();
    let mut music_duck: Option<DuckReport> = None;
    let mut mixed_wav: Option<PathBuf> = None;
    let sourced_music: Vec<&AudioTrack> = project.audio_tracks.iter()
        .filter(|t| t.kind == AudioTrackKind::Music && t.source.is_some()).collect();
    if music_bed.is_some() || !sourced_music.is_empty() {
        let voice = PcmAudio::concat(&scene_audios);
        let total = voice.duration_secs();
        let mut programme = voice.clone();
        let mut labels: Vec<String> = Vec::new();
        if let Some(bed) = music_bed {
            let bed_audio = synthesize_music_bed(bed, total, 48000);
            let (mixed, report) = mix_music_under_voice(&programme, &bed_audio, &duck_opts)?;
            programme = mixed;
            music_duck = Some(report);
            labels.push(bed.label());
        }
        for track in &sourced_music {
            let src = Path::new(track.source.as_deref().unwrap());
            let is_wav = src.extension().map(|e| e.to_string_lossy().to_ascii_lowercase())
                .as_deref() == Some("wav");
            let (mut music, how) = if is_wav {
                (PcmAudio::read_wav(src)?, "user WAV read natively")
            } else {
                let decoded = work_dir.join(format!("music-{}.wav", track.id));
                run(Command::new("ffmpeg").args(["-y", "-v", "error", "-i"])
                    .arg(src).args(["-ar", "48000", "-ac", "2"]).arg(&decoded),
                    "music decode")?;
                commands += 1;
                (PcmAudio::read_wav(&decoded)?, "user file decoded by ffmpeg engine")
            };
            if track.start_secs > 0.0 {
                let mut padded = PcmAudio::silence(48000, music.channels, track.start_secs);
                padded.samples.extend_from_slice(&music.samples);
                music = padded;
            }
            let track_opts = DuckOptions {
                music_gain_db: if track.gain_db != 0.0 {
                    track.gain_db.clamp(-40.0, 0.0)
                } else { duck_opts.music_gain_db },
                ..duck_opts
            };
            let (mixed, report) = mix_music_under_voice(&programme, &music, &track_opts)?;
            programme = mixed;
            music_duck = Some(report);
            labels.push(format!("music track {} ({how}, ducked natively)", track.id));
        }
        let path = work_dir.join("programme-mixed.wav");
        programme.write_wav(&path).map_err(|e| e.to_string())?;
        mixed_wav = Some(path);
        music_label = labels.join("; ");
        emit("music", scenes_total, 94.0, "Music mixed under voice (ducked)".to_string())?;
    }

    let mut soft_subtitle_track = false;
    if let Some(mixed) = &mixed_wav {
        // Replace segment audio with the ducked programme mix.
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-y", "-v", "error", "-i"]).arg(&current)
            .arg("-i").arg(mixed);
        let with_subs = options.keep_soft_subtitles && !cues.is_empty();
        if with_subs { cmd.arg("-i").arg(&srt_path); }
        cmd.args(["-map", "0:v:0", "-map", "1:a:0"]);
        if with_subs { cmd.args(["-map", "2:0"]); }
        cmd.args(["-c:v", "copy", "-c:a", "aac",
                  "-b:a", &format!("{}k", preset.audio_bitrate_kbps),
                  "-ar", "48000", "-ac", "2"]);
        if with_subs {
            cmd.args(["-c:s", "mov_text",
                      "-metadata:s:s:0", &format!("language={}", project.language)]);
            soft_subtitle_track = true;
        }
        cmd.args(["-metadata", &format!("title={}", project.name),
                  "-movflags", "+faststart"]).arg(output);
        run(&mut cmd, "music mux")?;
        commands += 1;
    } else if options.keep_soft_subtitles && !cues.is_empty() {
        run(
            Command::new("ffmpeg").args(["-y", "-v", "error", "-i"])
                .arg(&current)
                .arg("-i")
                .arg(&srt_path)
                .args(["-map", "0", "-map", "1", "-c", "copy", "-c:s", "mov_text"])
                .args(["-metadata:s:s:0", &format!("language={}", project.language)])
                .args(["-metadata", &format!("title={}", project.name)])
                .args(["-movflags", "+faststart"])
                .arg(output),
            "subtitle mux",
        )?;
        commands += 1;
        soft_subtitle_track = true;
    } else {
        std::fs::copy(&current, output).map_err(|e| e.to_string())?;
    }
    emit("mux", scenes_total, 98.0, "Final file written".to_string())?;

    let actual_duration_secs = crate::studio_tts::probe_duration_secs(output)
        .unwrap_or_else(|| effective.total_duration_secs());
    let output_bytes = std::fs::metadata(output).map(|m| m.len()).unwrap_or(0);
    emit("done", scenes_total, 100.0, "Render complete".to_string())?;

    Ok(RenderReport {
        output_path: output.to_string_lossy().to_string(),
        preset_id: preset.id.clone(),
        scenes_rendered: scenes_total,
        planned_duration_secs: project.total_duration_secs(),
        subtitle_srt: srt_path.to_string_lossy().to_string(),
        subtitle_ass: ass_path.to_string_lossy().to_string(),
        voiceover_label: if speech_scenes == narration_scenes && speech_scenes > 0 {
            provider.label()
        } else if speech_scenes > 0 {
            format!(
                "{} for {speech_scenes}/{} narrated scenes, tone-placeholder (NOT speech) for the rest",
                provider.label(),
                narration_scenes
            )
        } else {
            "tone-placeholder (NOT speech)".to_string()
        },
        voiceover_is_speech: speech_scenes == narration_scenes && speech_scenes > 0,
        ffmpeg_commands_run: commands,
        actual_duration_secs,
        captions_burned,
        soft_subtitle_track,
        speech_scenes,
        tone_scenes,
        scene_durations_secs: effective.scenes.iter().map(|s| s.duration_secs).collect(),
        output_bytes,
        caption_style_id: caption_style.id.clone(),
        music_label,
        music_duck,
        cue_quality: Some(cue_quality(&burned_cues)),
    })
}


// ------------------------------------------------------------- preflight

/// Pre-render checks (wave 13, batch reliability): everything that
/// would make a render fail late is reported up front, in one list,
/// before any ffmpeg run or queue slot is spent. Filesystem checks
/// are metadata-only; nothing is created or modified.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub ok: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub scenes: usize,
    pub total_duration_secs: f64,
    pub cue_quality: Option<CueQuality>,
}

pub fn preflight_render(
    project: &StudioProject, preset_id: &str,
    options: &RenderOptions, output: &Path,
) -> PreflightReport {
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    if let Err(e) = project.validate() { errors.extend(e); }
    match preset_by_id(preset_id) {
        Some(p) if p.width % 2 == 1 || p.height % 2 == 1 =>
            errors.push(format!("preset {preset_id} has odd dimensions")),
        Some(_) => {}
        None => errors.push(format!("unknown preset: {preset_id}")),
    }
    if caption_style_by_id(&options.caption_style_id).is_none() {
        errors.push(format!("unknown caption style: {}", options.caption_style_id));
    }
    if let Some(id) = &options.music_bed_id {
        if MusicBed::from_id(id).is_none() {
            errors.push(format!("unknown music bed: {id}"));
        }
    }
    if let Err(e) = (DuckOptions { music_gain_db: options.music_gain_db,
        duck_db: options.duck_db, ..DuckOptions::default() }).validate() {
        errors.push(e);
    }
    if output.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref()
        != Some("mp4") {
        errors.push(format!("output must be an .mp4 file: {}", output.display()));
    }
    // Windows directories commonly carry the read-only attribute
    // while remaining writable, so this check is Unix-only.
    #[cfg(not(windows))]
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() && parent.exists()
            && std::fs::metadata(parent).map(|m| m.permissions().readonly()).unwrap_or(false) {
            errors.push(format!("output directory is read-only: {}", parent.display()));
        }
    }
    for scene in &project.scenes {
        match &scene.visual {
            VisualKind::Image { path } | VisualKind::Video { path } => {
                if !Path::new(path).exists() {
                    errors.push(format!("scene {} visual file not found: {path}", scene.id));
                }
            }
            VisualKind::Color { .. } => {}
        }
        if scene.narration.trim().is_empty() {
            warnings.push(format!("scene {} has no narration (silent scene)", scene.id));
        }
        if scene.duration_secs < 0.8 {
            warnings.push(format!("scene {} is very short ({:.2}s)", scene.id, scene.duration_secs));
        }
    }
    for track in &project.audio_tracks {
        if let Some(src) = &track.source {
            if track.kind != AudioTrackKind::Music {
                errors.push(format!(
                    "audio track {} is sourced {}; only Music is mixed", track.id,
                    format!("{:?}", track.kind).to_lowercase()));
            } else if !Path::new(src).exists() {
                errors.push(format!("music track {} source not found: {src}", track.id));
            }
        }
    }
    if find_on_path("ffmpeg").is_none() {
        errors.push("ffmpeg not found on PATH; install ffmpeg to render".into());
    }
    let quality = if project.scenes.is_empty() { None }
        else { Some(cue_quality(&cues_from_project(project))) };
    if let Some(q) = &quality {
        if q.grade == "poor" {
            warnings.push(format!(
                "caption timing grade is poor ({} flash cues, max {:.0} chars/sec); shorten narration or lengthen scenes",
                q.flash_cues, q.max_cps));
        }
    }
    PreflightReport {
        ok: errors.is_empty(), errors, warnings,
        scenes: project.scenes.len(),
        total_duration_secs: project.total_duration_secs(),
        cue_quality: quality,
    }
}

/// Batch-level preflight: duplicate ids/outputs and unknown presets
/// across the whole queue, so a batch fails fast as a batch.
pub fn preflight_batch(queue: &BatchQueue) -> PreflightReport {
    let mut errors = Vec::new();
    let mut ids = std::collections::HashSet::new();
    let mut outputs = std::collections::HashSet::new();
    for job in &queue.jobs {
        if !ids.insert(job.id.as_str()) {
            errors.push(format!("duplicate job id: {}", job.id));
        }
        if !outputs.insert(job.output_path.as_str()) {
            errors.push(format!("duplicate output path: {}", job.output_path));
        }
        if preset_by_id(&job.preset_id).is_none() {
            errors.push(format!("job {} unknown preset: {}", job.id, job.preset_id));
        }
        if !job.output_path.to_lowercase().ends_with(".mp4") {
            errors.push(format!("job {} output must end in .mp4", job.id));
        }
    }
    PreflightReport { ok: errors.is_empty(), errors, warnings: Vec::new(),
        scenes: 0, total_duration_secs: 0.0, cue_quality: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_cover_youtube_shorts_square() {
        let yt = preset_by_id("youtube-1080").unwrap();
        assert_eq!((yt.width, yt.height), (1920, 1080));
        assert!((yt.aspect() - 16.0 / 9.0).abs() < 0.01 && !yt.is_vertical());
        let shorts = preset_by_id("shorts-1080").unwrap();
        assert!(shorts.is_vertical() && (shorts.aspect() - 9.0 / 16.0).abs() < 0.01);
        assert_eq!(preset_by_id("square-1080").unwrap().aspect(), 1.0);
        let reels = preset_by_id("reels-1080").unwrap();
        assert!(reels.is_vertical() && (reels.aspect() - 9.0 / 16.0).abs() < 0.01);
        assert_eq!(all_presets().len(), 13);
        let draft = preset_by_id("shorts-540").unwrap();
        assert_eq!((draft.width, draft.height, draft.fps), (540, 960, 24));
        assert!(draft.is_vertical());
        assert!(preset_by_id("nope").is_none());
        assert!(all_presets().iter().all(|p| p.width % 2 == 0 && p.height % 2 == 0));
    }

    #[test]
    fn templates_wrap_script_with_cards_and_tracks() {
        for kind in TemplateKind::all() {
            let p = apply_template(kind, "demo", "en", "First point here.\n\nSecond point follows.");
            assert_eq!(p.scenes.first().unwrap().id, "intro");
            assert_eq!(p.scenes.last().unwrap().id, "outro");
            assert!(p.scenes.len() >= 4);
            assert!(p.validate().is_ok(), "{:?}", p.validate());
            assert_eq!(p.audio_tracks[0].kind, AudioTrackKind::Voiceover);
            assert!(p.subtitle_tracks[0].from_narration);
        }
        assert_eq!(template(TemplateKind::Promo).default_preset_id, "shorts-1080");
        assert_eq!(all_templates().len(), 28);
        for t in all_templates() {
            assert!(caption_style_by_id(t.caption_style_id).is_some(), "{}", t.id);
            assert!(preset_by_id(t.default_preset_id).is_some(), "{}", t.id);
        }
        assert_eq!(template_by_id("cooking-recipe").unwrap().caption_style_id, "boxed-news");
        assert_eq!(template_by_id("lyric-video").unwrap().category, "music");
    }

    #[test]
    fn voiceover_plan_timing_and_honest_labelling() {
        let p = apply_template(TemplateKind::News, "demo", "en", "Hello world today.");
        let tone = plan_voiceover(&p, &TtsProvider::TonePlaceholder);
        assert!(!tone.is_speech && tone.provider_label.contains("NOT speech"));
        assert_eq!(tone.segments.len(), p.scenes.len());
        assert_eq!(tone.segments[0].start_secs, 0.0);
        let total: f64 = tone.segments.iter().map(|s| s.duration_secs).sum();
        assert!((total - p.total_duration_secs()).abs() < 1e-9);
        // Detection never invents a speech engine.
        let detected = detect_tts_provider();
        if detected.is_speech() {
            assert_ne!(detected.engine_id(), "tone");
        }
    }

    #[test]
    fn batch_queue_priority_and_rejections() {
        let mut q = BatchQueue::default();
        let job = |id: &str, out: &str, prio: i32| RenderJob {
            id: id.into(), project_name: "p".into(), preset_id: "youtube-720".into(),
            output_path: out.into(), priority: prio, status: JobStatus::Queued,
        };
        q.enqueue(job("a", "a.mp4", 1)).unwrap();
        q.enqueue(job("b", "b.mp4", 5)).unwrap();
        q.enqueue(job("c", "c.mp4", 5)).unwrap();
        assert!(q.enqueue(job("a", "x.mp4", 0)).is_err()); // dup id
        assert!(q.enqueue(job("d", "a.mp4", 0)).is_err()); // dup output
        let mut bad = job("e", "e.mp4", 0);
        bad.preset_id = "nope".into();
        assert!(q.enqueue(bad).is_err());
        let mut running = job("f", "f.mp4", 0);
        running.status = JobStatus::Running;
        assert!(q.enqueue(running).is_err()); // must enqueue as Queued
        assert_eq!(q.next_pending().unwrap().id, "b"); // priority, then FIFO
        assert_eq!(q.next_pending().unwrap().id, "c");
        q.mark("b", JobStatus::Done);
        q.mark("c", JobStatus::Failed { message: "x".into() });
        assert_eq!(q.summary(), (1, 0, 1, 1));
    }

    #[test]
    fn run_batch_marks_failures_and_continues() {
        let mut q = BatchQueue::default();
        for (id, prio) in [("a", 2), ("b", 1)] {
            q.enqueue(RenderJob {
                id: id.into(), project_name: "p".into(), preset_id: "youtube-720".into(),
                output_path: format!("{id}.mp4"), priority: prio, status: JobStatus::Queued,
            }).unwrap();
        }
        // No project resolves: both jobs fail, neither blocks the other,
        // and no ffmpeg is needed for this path.
        let outcomes = run_batch(&mut q, &TtsProvider::TonePlaceholder, Path::new("work"), |_| None);
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|o| o.is_err()));
        assert_eq!(q.summary(), (0, 0, 0, 2));
    }

    #[test]
    fn title_wrap_fits_vertical_width() {
        // 540-wide draft frame, title font 54: lines must fit ~16 chars.
        let wrapped = wrap_title("Today we cook a simple soup....", 540, 54);
        assert!(wrapped.lines().count() >= 2, "{wrapped}");
        assert!(wrapped.lines().all(|l| l.chars().count() <= 16), "{wrapped}");
    }

    #[test]
    fn unknown_caption_style_is_refused_before_render() {
        let p = apply_template(TemplateKind::News, "demo", "en", "Hello world today.");
        let preset = preset_by_id("youtube-720").unwrap();
        let options = RenderOptions { caption_style_id: "nope".into(), ..RenderOptions::default() };
        let err = render_project_with_options(
            &p, &preset, Path::new("out.mp4"), Path::new("work"),
            &TtsProvider::TonePlaceholder, &options, &mut |_| true,
        ).unwrap_err();
        assert!(err.contains("unknown caption style"), "{err}");
        // Old RenderOptions JSON (no caption_style_id) still loads as classic.
        let old: RenderOptions = serde_json::from_str(
            r#"{"burn_captions":true,"keep_soft_subtitles":true,"title_cards":true}"#).unwrap();
        assert_eq!(old.caption_style_id, "classic");
    }


    #[test]
    fn wave13_templates_presets_preflight_and_music_options() {
        for id in ["real-estate", "fitness-workout", "kids-lesson",
                   "weather-update", "review-testimonial", "event-countdown"] {
            let t = template_by_id(id).unwrap();
            assert!(preset_by_id(t.default_preset_id).is_some(), "{id}");
            assert!(caption_style_by_id(t.caption_style_id).is_some(), "{id}");
            let p = apply_template_by_id(id, "demo", "en", "First point here.\n\nSecond point follows.").unwrap();
            assert!(p.validate().is_ok(), "{id}");
        }
        assert_eq!(template_by_id("fitness-workout").unwrap().caption_style_id, "karaoke-pop");
        assert_eq!(preset_by_id("story-720").map(|p| (p.width, p.height)), Some((720, 1280)));
        assert_eq!(preset_by_id("wide-854").map(|p| (p.width, p.height)), Some((854, 480)));
        assert!(all_presets().iter().all(|p| p.width % 2 == 0 && p.height % 2 == 0));
        // Preflight catches late failures up front, all at once.
        let mut p = apply_template(TemplateKind::News, "demo", "en", "Hello world today.");
        let bad_opts = RenderOptions { caption_style_id: "nope".into(),
            music_bed_id: Some("orchestra".into()), duck_db: 99.0,
            ..RenderOptions::default() };
        let report = preflight_render(&p, "nope-preset", &bad_opts, Path::new("out.mov"));
        assert!(!report.ok && report.errors.len() >= 4, "{:?}", report.errors);
        let good = preflight_render(&p, "shorts-540",
            &RenderOptions { music_bed_id: Some("calm-pad".into()), ..RenderOptions::default() },
            Path::new("out/demo.mp4"));
        // ffmpeg exists in CI/dev here; if absent that one error is honest.
        assert!(good.errors.iter().all(|e| e.contains("ffmpeg")), "{:?}", good.errors);
        assert!(good.cue_quality.is_some() && good.scenes >= 3);
        // Sourced music: missing file is a preflight error, present
        // file passes; sourced effects are refused, not dropped.
        p.audio_tracks.push(AudioTrack { id: "music".into(), kind: AudioTrackKind::Music,
            source: Some("/nonexistent/song.wav".into()), start_secs: 0.0, gain_db: 0.0 });
        let r = preflight_render(&p, "shorts-540", &RenderOptions::default(), Path::new("o.mp4"));
        assert!(r.errors.iter().any(|e| e.contains("music track")), "{:?}", r.errors);
        // Unknown music bed refused before render; old options JSON loads.
        let err = render_project_with_options(&p, &preset_by_id("shorts-540").unwrap(),
            Path::new("o.mp4"), Path::new("work"), &TtsProvider::TonePlaceholder,
            &RenderOptions { music_bed_id: Some("orchestra".into()), ..RenderOptions::default() },
            &mut |_| true).unwrap_err();
        assert!(err.contains("music"), "{err}");
        let old: RenderOptions = serde_json::from_str(
            r#"{"burn_captions":true,"keep_soft_subtitles":true,"title_cards":true}"#).unwrap();
        assert!(old.music_bed_id.is_none() && old.duck_db == 9.0);
        // Batch preflight: duplicates named.
        let mut q = BatchQueue::default();
        q.jobs.push(RenderJob { id: "a".into(), project_name: "p".into(),
            preset_id: "nope".into(), output_path: "x.mov".into(),
            priority: 0, status: JobStatus::Queued });
        q.jobs.push(RenderJob { id: "a".into(), project_name: "p".into(),
            preset_id: "shorts-540".into(), output_path: "x.mov".into(),
            priority: 0, status: JobStatus::Queued });
        let batch = preflight_batch(&q);
        assert!(!batch.ok && batch.errors.len() >= 3, "{:?}", batch.errors);
    }

    /// LIVE PROOF (ignored by default): renders real MP4s end-to-end via
    /// the batch queue -- a 16:9 news video and a 9:16 promo -- into
    /// tests-live/wave10-studio/out/. Run via tests-live/wave10-studio/run.sh
    #[test]
    #[ignore = "live ffmpeg render; run via tests-live/wave10-studio/run.sh"]
    fn live_render_studio_videos() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests-live/wave10-studio");
        let out_dir = base.join("out");
        std::fs::create_dir_all(&out_dir).unwrap();
        let provider = detect_tts_provider();
        eprintln!("voiceover provider: {}", provider.label());

        let news = apply_template(
            TemplateKind::News, "studio-demo-news", "en",
            "Welcome to the studio demo. This video was produced by the native Rust pipeline.\n\n\
             Scenes, subtitles and audio were generated automatically. The render uses ffmpeg end to end.",
        );
        let promo = apply_template(
            TemplateKind::Promo, "studio-demo-promo", "en",
            "One script in, a vertical video out. Templates, presets and a batch queue do the rest.",
        );
        // Shorten cards for a quick proof render.
        let mut news = news;
        let mut promo = promo;
        for p in [&mut news, &mut promo] {
            for s in &mut p.scenes {
                s.duration_secs = s.duration_secs.min(3.0);
            }
        }

        let mut queue = BatchQueue::default();
        queue.enqueue(RenderJob {
            id: "job-news".into(), project_name: news.name.clone(),
            preset_id: "youtube-720".into(),
            output_path: out_dir.join("studio-demo-news.mp4").to_string_lossy().into(),
            priority: 1, status: JobStatus::Queued,
        }).unwrap();
        queue.enqueue(RenderJob {
            id: "job-promo".into(), project_name: promo.name.clone(),
            preset_id: "shorts-1080".into(),
            output_path: out_dir.join("studio-demo-promo.mp4").to_string_lossy().into(),
            priority: 2, status: JobStatus::Queued,
        }).unwrap();

        let projects = [("job-news", &news), ("job-promo", &promo)];
        let mut reports = Vec::new();
        while let Some(job) = queue.next_pending() {
            let project = projects.iter().find(|(id, _)| *id == job.id).unwrap().1;
            let preset = preset_by_id(&job.preset_id).unwrap();
            let work = base.join("work").join(&job.id);
            match render_project(project, &preset, Path::new(&job.output_path), &work, &provider) {
                Ok(report) => {
                    assert!(Path::new(&report.output_path).metadata().unwrap().len() > 10_000);
                    queue.mark(&job.id, JobStatus::Done);
                    reports.push(report);
                }
                Err(e) => {
                    queue.mark(&job.id, JobStatus::Failed { message: e.clone() });
                    panic!("render {} failed: {e}", job.id);
                }
            }
        }
        assert_eq!(queue.summary(), (0, 0, 2, 0));
        std::fs::write(
            out_dir.join("render-report.json"),
            serde_json::to_string_pretty(&reports).unwrap(),
        )
        .unwrap();
        for r in &reports {
            eprintln!("rendered {} preset={} scenes={} planned={:.1}s vo={}",
                r.output_path, r.preset_id, r.scenes_rendered, r.planned_duration_secs, r.voiceover_label);
        }
    }
}
