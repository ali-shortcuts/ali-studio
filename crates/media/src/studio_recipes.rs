//! Studio depth recipes (wave 15, lane H): named, validated
//! compositions of the existing studio parts — template + render
//! preset + caption style + music bed + poster variant + pacing +
//! QC profile — with every step labelled native Rust or engine.
//!
//! A recipe is not a new renderer. [`StudioRecipe::build`] produces
//! the same [`StudioProject`] + [`RenderOptions`] the existing
//! renderer consumes, and [`StudioRecipe::validate`] cross-checks
//! every referenced id against the real catalogues (templates,
//! presets, caption styles, music beds, poster variants) plus
//! aspect/caption-safe-zone compatibility, so a recipe can never
//! silently point at a part that does not exist.
//!
//! Engine honesty: ffmpeg encodes/concats/rasterises captions and
//! extracts poster frames; the local TTS engine synthesises speech;
//! Blender is *not* used by any recipe (absent in this environment,
//! so 3D/Blender work stays unproven and is never claimed).

use serde::{Deserialize, Serialize};

use crate::studio_native::MusicBed;
use crate::studio_poster::poster_variant_by_id;
use crate::studio_project::StudioProject;
use crate::studio_render::{
    apply_template_by_id, preset_by_id, template_by_id, RenderOptions, RenderPreset,
};
use crate::studio_subtitle::caption_style_by_id;

/// Who does a recipe step: native Rust in this crate, or an external
/// engine that must be present (and is labelled as such in reports).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepEngine {
    Native,
    Ffmpeg,
    TtsEngine,
    Ffprobe,
}

impl StepEngine {
    pub fn label(self) -> &'static str {
        match self {
            StepEngine::Native => "native Rust",
            StepEngine::Ffmpeg => "ffmpeg engine",
            StepEngine::TtsEngine => "local TTS engine",
            StepEngine::Ffprobe => "ffprobe engine",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecipeStep {
    pub id: String,
    pub title_en: String,
    pub engine: StepEngine,
    pub detail_en: String,
}

/// QC thresholds a recipe ships with (consumed by `studio_qc`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QcProfile {
    pub id: String,
    /// Captions must be burned in and/or soft-muxed.
    pub require_burned_captions: bool,
    pub require_soft_subtitles: bool,
    /// Speech (not tone placeholder) required to pass.
    pub require_speech: bool,
    pub max_cue_cps: f64,
    pub max_flash_cues: usize,
    pub min_cue_coverage_ratio: f64,
    /// Audio peak ceiling (0..1) and RMS loudness band (dBFS).
    pub max_peak: f64,
    pub rms_dbfs_min: f64,
    pub rms_dbfs_max: f64,
    pub max_silence_ratio: f64,
    /// Frame checks: dark/blown fraction ceilings.
    pub max_dark_fraction: f64,
    pub max_blown_fraction: f64,
    /// Actual vs planned duration drift ceiling (ratio).
    pub max_duration_drift_ratio: f64,
}

impl QcProfile {
    pub fn strict() -> Self {
        QcProfile {
            id: "strict".into(),
            require_burned_captions: true,
            require_soft_subtitles: true,
            require_speech: true,
            max_cue_cps: 20.0,
            max_flash_cues: 0,
            min_cue_coverage_ratio: 0.85,
            max_peak: 0.98,
            rms_dbfs_min: -24.0,
            rms_dbfs_max: -8.0,
            max_silence_ratio: 0.35,
            max_dark_fraction: 0.60,
            max_blown_fraction: 0.25,
            max_duration_drift_ratio: 0.15,
        }
    }
    pub fn draft() -> Self {
        QcProfile {
            id: "draft".into(),
            require_burned_captions: true,
            require_soft_subtitles: false,
            require_speech: false,
            max_cue_cps: 24.0,
            max_flash_cues: 2,
            min_cue_coverage_ratio: 0.70,
            max_peak: 0.99,
            rms_dbfs_min: -30.0,
            rms_dbfs_max: -6.0,
            max_silence_ratio: 0.50,
            max_dark_fraction: 0.75,
            max_blown_fraction: 0.40,
            max_duration_drift_ratio: 0.25,
        }
    }
    pub fn accessible() -> Self {
        QcProfile {
            max_cue_cps: 17.0,
            min_cue_coverage_ratio: 0.95,
            ..QcProfile::strict()
        }
        .with_id("accessible")
    }
    fn with_id(mut self, id: &str) -> Self {
        self.id = id.into();
        self
    }
    pub fn by_id(id: &str) -> Option<Self> {
        match id.trim().to_lowercase().as_str() {
            "strict" => Some(Self::strict()),
            "draft" => Some(Self::draft()),
            "accessible" => Some(Self::accessible()),
            _ => None,
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if !(5.0..=40.0).contains(&self.max_cue_cps)
            || !(0.0..=1.0).contains(&self.min_cue_coverage_ratio)
            || !(0.5..=1.0).contains(&self.max_peak)
            || self.rms_dbfs_min >= self.rms_dbfs_max
            || !(0.0..=1.0).contains(&self.max_silence_ratio)
            || !(0.0..=1.0).contains(&self.max_dark_fraction)
            || !(0.0..=1.0).contains(&self.max_blown_fraction)
            || !(0.0..=1.0).contains(&self.max_duration_drift_ratio)
        {
            return Err(format!("qc profile {} has out-of-range thresholds", self.id));
        }
        Ok(())
    }
}

/// One depth recipe: a complete, validated studio composition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioRecipe {
    pub id: String,
    pub name_en: String,
    pub goal_en: String,
    pub category: String,
    pub tags: Vec<String>,
    pub template_id: String,
    pub preset_id: String,
    pub caption_style_id: String,
    /// Native synthesized bed id, or `None` for no music.
    pub music_bed_id: Option<String>,
    pub music_gain_db: f64,
    pub duck_db: f64,
    pub poster_variant_id: String,
    pub qc_profile_id: String,
    /// Target total duration window for the finished video.
    pub target_duration_secs: (f64, f64),
    /// Scene pacing guidance (seconds per scene window).
    pub scene_secs: (f64, f64),
    pub steps: Vec<RecipeStep>,
}

fn steps(caption: &str, music: Option<&str>, poster: &str) -> Vec<RecipeStep> {
    let step = |id: &str, title: &str, engine: StepEngine, detail: String| RecipeStep {
        id: id.into(),
        title_en: title.into(),
        engine,
        detail_en: detail,
    };
    let mut out = vec![
        step("plan", "Split script into scenes", StepEngine::Native,
            "Deterministic native script split + template intro/outro cards".into()),
        step("voiceover", "Synthesize voiceover", StepEngine::TtsEngine,
            "Local TTS engine; tone placeholder only when no engine exists, labelled as such".into()),
        step("timing-fit", "Fit scene durations to measured voice", StepEngine::Native,
            "Native speech-duration measurement and scene timing fit".into()),
        step("captions", "Build caption cues", StepEngine::Native,
            format!("Native weighted cue timing, style {caption}")),
    ];
    if let Some(bed) = music {
        out.push(step("music", "Synthesize and duck music bed", StepEngine::Native,
            format!("Native synthesized {bed} chord pad (not recorded music), sidechain-ducked under voice")));
    }
    out.push(step("render", "Encode scenes and concat", StepEngine::Ffmpeg,
        "ffmpeg/libx264/AAC encode, title text and caption burn-in (libass)".into()));
    out.push(step("poster", "Extract and score poster frames", StepEngine::Ffmpeg,
        format!("ffmpeg frame extraction, native frame scoring, variant {poster}")));
    out.push(step("qc", "Run recipe QC profile", StepEngine::Native,
        "Native QC checks over probe facts, cues, audio and frame (studio_qc)".into()));
    out.push(step("probe", "Probe finished file", StepEngine::Ffprobe,
        "ffprobe stream facts; parsing and verdicts are native".into()));
    out
}

fn recipe(
    id: &str, name: &str, goal: &str, category: &str, tags: &[&str],
    template_id: &str, preset_id: &str, caption_style_id: &str,
    music_bed_id: Option<&str>, poster_variant_id: &str, qc_profile_id: &str,
    target_duration_secs: (f64, f64), scene_secs: (f64, f64),
) -> StudioRecipe {
    StudioRecipe {
        id: id.into(),
        name_en: name.into(),
        goal_en: goal.into(),
        category: category.into(),
        tags: tags.iter().map(|s| s.to_string()).collect(),
        template_id: template_id.into(),
        preset_id: preset_id.into(),
        caption_style_id: caption_style_id.into(),
        music_bed_id: music_bed_id.map(|s| s.to_string()),
        music_gain_db: -14.0,
        duck_db: 9.0,
        poster_variant_id: poster_variant_id.into(),
        qc_profile_id: qc_profile_id.into(),
        target_duration_secs,
        scene_secs,
        steps: steps(caption_style_id, music_bed_id, poster_variant_id),
    }
}

/// The built-in depth recipes. Every id is cross-validated in tests
/// against the live catalogues.
pub fn all_recipes() -> Vec<StudioRecipe> {
    vec![
        recipe("news-vertical-brief", "News vertical brief",
            "60-second vertical news brief with boxed captions and a calm bed",
            "news", &["news", "vertical", "brief", "headline"],
            "news", "shorts-1080", "boxed-news", Some("calm-pad"),
            "vertical-720", "strict", (30.0, 75.0), (3.0, 6.0)),
        recipe("news-wide-report", "News wide report",
            "16:9 news report with lower-third captions and poster thumbnail",
            "news", &["news", "report", "wide", "broadcast"],
            "news", "youtube-1080", "boxed-news", Some("calm-pad"),
            "wide-1280", "strict", (60.0, 300.0), (4.0, 9.0)),
        recipe("tutorial-accessible", "Accessible tutorial",
            "Step-by-step tutorial with large captions and strict reading-speed QC",
            "education", &["tutorial", "lesson", "accessible", "steps"],
            "tutorial", "youtube-720", "large-accessible", None,
            "wide-1280", "accessible", (60.0, 600.0), (5.0, 12.0)),
        recipe("kids-lesson-bright", "Kids lesson",
            "Slow bright lesson, big friendly captions, gentle music",
            "education", &["kids", "children", "lesson", "school"],
            "kids-lesson", "youtube-720", "large-accessible", Some("bright-pad"),
            "wide-1280", "accessible", (45.0, 240.0), (4.0, 8.0)),
        recipe("workout-karaoke", "Workout karaoke short",
            "Follow-along vertical workout with karaoke captions and bright music",
            "sports", &["fitness", "workout", "exercise", "karaoke", "vertical"],
            "fitness-workout", "shorts-1080", "karaoke-pop", Some("bright-pad"),
            "vertical-720", "strict", (30.0, 90.0), (3.0, 7.0)),
        recipe("promo-vertical-fast", "Fast vertical promo",
            "Hook-first vertical promo, bold captions, draft-fast render option",
            "marketing", &["promo", "ad", "vertical", "shorts", "reels"],
            "promo", "shorts-540", "bold-yellow", Some("bright-pad"),
            "vertical-720", "draft", (10.0, 45.0), (2.0, 5.0)),
        recipe("product-demo-wide", "Product demo wide",
            "Problem-walkthrough-result demo in 16:9 with boxed captions",
            "marketing", &["product", "demo", "sales", "walkthrough"],
            "product-demo", "youtube-1080", "boxed-news", Some("calm-pad"),
            "wide-1280", "strict", (45.0, 240.0), (4.0, 9.0)),
        recipe("quote-square-calm", "Square quote card",
            "Square quote video, centred serif captions, deep calm bed",
            "social", &["quote", "square", "feed", "calm"],
            "quote", "square-1080", "serif-elegant", Some("deep-pad"),
            "square-1080", "strict", (10.0, 40.0), (3.0, 6.0)),
        recipe("lyric-karaoke-vertical", "Lyric karaoke vertical",
            "Line-by-line lyric video with karaoke word highlighting",
            "music", &["lyrics", "song", "karaoke", "vertical"],
            "lyric-video", "reels-1080", "karaoke-pop", None,
            "vertical-720", "strict", (20.0, 120.0), (2.5, 6.0)),
        recipe("weather-portrait-alert", "Weather portrait alert",
            "Portrait forecast with top-banner captions clear of bottom overlays",
            "news", &["weather", "forecast", "portrait", "alert"],
            "weather-update", "portrait-4x5", "top-banner", Some("calm-pad"),
            "vertical-720", "strict", (20.0, 60.0), (3.0, 7.0)),
        recipe("documentary-wide-quiet", "Documentary wide",
            "Long-form story, minimal captions, deep bed, strict loudness QC",
            "film", &["documentary", "story", "long-form", "film"],
            "documentary", "youtube-1080", "minimal", Some("deep-pad"),
            "wide-1280", "strict", (180.0, 1800.0), (6.0, 15.0)),
        recipe("low-bandwidth-wide", "Low-bandwidth wide",
            "Small 480p wide render for slow connections, classic captions",
            "utility", &["low-bandwidth", "small", "480p", "draft"],
            "explainer", "wide-854", "classic", None,
            "wide-1280", "draft", (30.0, 300.0), (4.0, 10.0)),
    ]
}

pub fn recipe_by_id(id: &str) -> Option<StudioRecipe> {
    let want = id.trim().to_lowercase();
    all_recipes().into_iter().find(|r| r.id == want)
}

/// Deterministic keyword search over recipe id/name/goal/category/tags.
pub fn search_recipes(query: &str) -> Vec<StudioRecipe> {
    let terms: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() > 2)
        .map(|s| s.to_string())
        .collect();
    let mut scored: Vec<(usize, StudioRecipe)> = all_recipes()
        .into_iter()
        .map(|r| {
            let hay = format!(
                "{} {} {} {} {}",
                r.id, r.name_en, r.goal_en, r.category, r.tags.join(" ")
            )
            .to_lowercase();
            let score = terms.iter().filter(|t| hay.contains(t.as_str())).count();
            (score, r)
        })
        .filter(|(score, _)| *score > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    scored.into_iter().map(|(_, r)| r).collect()
}

impl StudioRecipe {
    pub fn preset(&self) -> Result<RenderPreset, String> {
        preset_by_id(&self.preset_id)
            .ok_or_else(|| format!("recipe {}: unknown preset {}", self.id, self.preset_id))
    }
    pub fn qc_profile(&self) -> Result<QcProfile, String> {
        QcProfile::by_id(&self.qc_profile_id)
            .ok_or_else(|| format!("recipe {}: unknown qc profile {}", self.id, self.qc_profile_id))
    }

    /// Cross-check every referenced catalogue id and the
    /// aspect/caption compatibility. Returns every problem found.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errs = Vec::new();
        if template_by_id(&self.template_id).is_none() {
            errs.push(format!("unknown template {}", self.template_id));
        }
        let preset = preset_by_id(&self.preset_id);
        if preset.is_none() {
            errs.push(format!("unknown preset {}", self.preset_id));
        }
        let caption = caption_style_by_id(&self.caption_style_id);
        match &caption {
            None => errs.push(format!("unknown caption style {}", self.caption_style_id)),
            Some(style) => {
                if let Err(e) = style.validate() {
                    errs.push(e);
                }
            }
        }
        if let Some(bed) = &self.music_bed_id {
            if MusicBed::from_id(bed).is_none() {
                errs.push(format!("unknown music bed {bed}"));
            }
        }
        let poster = poster_variant_by_id(&self.poster_variant_id);
        if poster.is_none() {
            errs.push(format!("unknown poster variant {}", self.poster_variant_id));
        }
        if let Err(e) = self.qc_profile().and_then(|p| p.validate()) {
            errs.push(e);
        }
        if !(self.target_duration_secs.0 > 0.0
            && self.target_duration_secs.1 >= self.target_duration_secs.0)
        {
            errs.push("target duration window invalid".into());
        }
        if !(self.scene_secs.0 > 0.0 && self.scene_secs.1 >= self.scene_secs.0) {
            errs.push("scene pacing window invalid".into());
        }
        if !(-30.0..=0.0).contains(&self.music_gain_db) || !(0.0..=24.0).contains(&self.duck_db) {
            errs.push("music gain/duck out of range".into());
        }
        // Poster aspect must match preset orientation family.
        if let (Some(preset), Some(poster)) = (&preset, &poster) {
            let preset_aspect = preset.width as f64 / preset.height as f64;
            let poster_aspect = poster.width as f64 / poster.height as f64;
            let same_family = (preset_aspect < 0.9 && poster_aspect < 0.9)
                || (preset_aspect > 1.1 && poster_aspect > 1.1)
                || ((0.9..=1.1).contains(&preset_aspect)
                    && (0.9..=1.1).contains(&poster_aspect));
            if !same_family {
                errs.push(format!(
                    "poster {} aspect {poster_aspect:.2} does not match preset {} aspect {preset_aspect:.2}",
                    poster.id, preset.id
                ));
            }
        }
        // Caption font must stay readable at the preset height.
        if let (Some(preset), Some(style)) = (&preset, &caption) {
            let font = style.font_size_for(preset.height);
            if font < 16 {
                errs.push(format!(
                    "caption style {} renders at {font}px on preset {} (too small)",
                    style.id, preset.id
                ));
            }
        }
        if self.steps.is_empty() {
            errs.push("recipe has no steps".into());
        }
        for step in &self.steps {
            if step.id.is_empty() || step.title_en.is_empty() || !step.title_en.is_ascii() {
                errs.push(format!("recipe step {:?} has empty/non-English title", step.id));
            }
        }
        if errs.is_empty() { Ok(()) } else { Err(errs) }
    }

    /// Estimated output size for a duration, from preset bitrates.
    /// An estimate, labelled as such; the real size is probed after.
    pub fn estimated_bytes(&self, duration_secs: f64) -> Result<u64, String> {
        let preset = self.preset()?;
        let kbps = (preset.video_bitrate_kbps + preset.audio_bitrate_kbps) as f64;
        Ok((kbps * 1000.0 / 8.0 * duration_secs.max(0.0)) as u64)
    }

    /// Build the project + render options this recipe renders with.
    pub fn build(
        &self,
        name: &str,
        language: &str,
        script: &str,
    ) -> Result<(StudioProject, RenderPreset, RenderOptions), Vec<String>> {
        self.validate()?;
        let project = apply_template_by_id(&self.template_id, name, language, script)
            .map_err(|e| vec![e])?;
        let preset = self.preset().map_err(|e| vec![e])?;
        let profile = self.qc_profile().map_err(|e| vec![e])?;
        let options = RenderOptions {
            burn_captions: profile.require_burned_captions,
            // Soft track always muxed (cheap, accessible); the QC
            // profile only decides whether its absence fails.
            keep_soft_subtitles: true,
            title_cards: true,
            caption_style_id: self.caption_style_id.clone(),
            music_bed_id: self.music_bed_id.clone(),
            music_gain_db: self.music_gain_db,
            duck_db: self.duck_db,
            target_duration_secs: None,
        };
        Ok((project, preset, options))
    }

    /// English one-line summary with engine labels (UI/agent surface).
    pub fn summary_en(&self) -> String {
        let engines: Vec<&str> = self
            .steps
            .iter()
            .map(|s| s.engine.label())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        format!(
            "{}: template {}, preset {}, captions {}, music {}, poster {}, QC {}; engines: {}; Blender not used",
            self.name_en,
            self.template_id,
            self.preset_id,
            self.caption_style_id,
            self.music_bed_id.as_deref().unwrap_or("none"),
            self.poster_variant_id,
            self.qc_profile_id,
            engines.join(", "),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_recipe_validates_against_real_catalogues() {
        let recipes = all_recipes();
        assert_eq!(recipes.len(), 12);
        let mut ids = std::collections::BTreeSet::new();
        for r in &recipes {
            assert!(ids.insert(r.id.clone()), "duplicate recipe {}", r.id);
            r.validate().unwrap_or_else(|e| panic!("{}: {e:?}", r.id));
            assert!(r.summary_en().contains("Blender not used"));
            assert!(r.steps.iter().any(|s| s.engine == StepEngine::Native));
            assert!(r.steps.iter().any(|s| s.engine == StepEngine::Ffmpeg));
        }
    }

    #[test]
    fn recipe_build_produces_renderable_project_and_options() {
        let r = recipe_by_id("workout-karaoke").unwrap();
        let (project, preset, options) =
            r.build("Morning workout", "en", "Warm up gently.\n\nNow ten slow squats.").unwrap();
        project.validate().unwrap();
        assert_eq!(preset.id, "shorts-1080");
        assert!(preset.is_vertical());
        assert_eq!(options.caption_style_id, "karaoke-pop");
        assert_eq!(options.music_bed_id.as_deref(), Some("bright-pad"));
        assert!(options.burn_captions && options.keep_soft_subtitles);
        assert!(r.estimated_bytes(60.0).unwrap() > 1_000_000);
    }

    #[test]
    fn recipe_search_and_broken_recipe_refusal() {
        let hits = search_recipes("vertical workout karaoke");
        assert_eq!(hits[0].id, "workout-karaoke");
        assert!(search_recipes("underwater basket weaving").is_empty()
            || search_recipes("underwater basket weaving")[0].id != "workout-karaoke");
        let mut broken = recipe_by_id("news-wide-report").unwrap();
        broken.preset_id = "no-such-preset".into();
        broken.poster_variant_id = "vertical-720".into();
        assert!(broken.validate().is_err());
        assert!(broken.build("x", "en", "hello world").is_err());
    }
}
