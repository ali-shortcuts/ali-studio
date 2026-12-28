//! Video-studio project / timeline model (wave 10, lane 9).
//!
//! Native model for a real production pipeline: a [`StudioProject`] is an
//! ordered list of [`Scene`]s (the visual timeline) plus audio and
//! subtitle tracks and per-scene transitions. A plain script can be split
//! into scenes with [`split_script`]; durations are estimated from word
//! count so narration, subtitles and rendering share one timing source.
//!
//! Honesty boundary: this is the model + timing layer only. Rendering
//! lives in `studio_render`, subtitles in `studio_subtitle`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum VisualKind {
    /// Solid colour card (hex without `#`, e.g. `1a2b4c`) with title text.
    Color { hex: String },
    /// Still image held for the scene duration.
    Image { path: String },
    /// Video clip trimmed / held to the scene duration.
    Video { path: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum TransitionKind {
    Cut,
    Fade,
    Dissolve,
    SlideLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration_secs: f64,
}

impl Default for Transition {
    fn default() -> Self {
        Self { kind: TransitionKind::Cut, duration_secs: 0.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub id: String,
    pub title: String,
    /// Narration / spoken text for this scene (voiceover + subtitles).
    pub narration: String,
    pub visual: VisualKind,
    pub duration_secs: f64,
    /// Transition into this scene from the previous one.
    pub transition_in: Transition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioTrackKind {
    Voiceover,
    Music,
    Effects,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioTrack {
    pub id: String,
    pub kind: AudioTrackKind,
    /// Source file, if any. `None` = planned / generated later
    /// (e.g. a voiceover track before TTS has run).
    pub source: Option<String>,
    pub start_secs: f64,
    pub gain_db: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub id: String,
    /// BCP-47-ish language tag, e.g. `en`.
    pub language: String,
    /// Generate cues from scene narration when true.
    pub from_narration: bool,
}

/// One placed clip on the flattened timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineClip {
    pub scene_id: String,
    pub track: String,
    pub start_secs: f64,
    pub duration_secs: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioProject {
    pub name: String,
    pub language: String,
    pub scenes: Vec<Scene>,
    pub audio_tracks: Vec<AudioTrack>,
    pub subtitle_tracks: Vec<SubtitleTrack>,
}

impl StudioProject {
    pub fn new(name: impl Into<String>, language: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            language: language.into(),
            scenes: Vec::new(),
            audio_tracks: Vec::new(),
            subtitle_tracks: Vec::new(),
        }
    }

    pub fn total_duration_secs(&self) -> f64 {
        self.scenes.iter().map(|s| s.duration_secs).sum()
    }

    /// Flattened visual timeline: cumulative start times per scene.
    pub fn timeline(&self) -> Vec<TimelineClip> {
        let mut t = 0.0;
        self.scenes
            .iter()
            .map(|s| {
                let clip = TimelineClip {
                    scene_id: s.id.clone(),
                    track: "video".to_string(),
                    start_secs: t,
                    duration_secs: s.duration_secs,
                };
                t += s.duration_secs;
                clip
            })
            .collect()
    }

    /// Structural validation. Returns every problem found, not just one.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errs = Vec::new();
        if self.name.trim().is_empty() {
            errs.push("project name is empty".to_string());
        }
        if self.scenes.is_empty() {
            errs.push("project has no scenes".to_string());
        }
        let mut seen = std::collections::HashSet::new();
        for s in &self.scenes {
            if s.id.trim().is_empty() {
                errs.push("scene id is empty".to_string());
            }
            if !seen.insert(s.id.as_str()) {
                errs.push(format!("duplicate scene id: {}", s.id));
            }
            if !(s.duration_secs > 0.0) || !s.duration_secs.is_finite() {
                errs.push(format!("scene {} has invalid duration {}", s.id, s.duration_secs));
            }
            if !s.transition_in.duration_secs.is_finite()
                || s.transition_in.duration_secs < 0.0
                || s.transition_in.duration_secs >= s.duration_secs
            {
                errs.push(format!(
                    "scene {} transition duration {} must be < scene duration",
                    s.id, s.transition_in.duration_secs
                ));
            }
            match &s.visual {
                VisualKind::Color { hex } => {
                    if !is_hex_color(hex) {
                        errs.push(format!("scene {} color {hex:?} is not 6 hex digits", s.id));
                    }
                }
                VisualKind::Image { path } | VisualKind::Video { path } => {
                    if path.trim().is_empty() {
                        errs.push(format!("scene {} visual path is empty", s.id));
                    }
                }
            }
        }
        let mut audio_ids = std::collections::HashSet::new();
        for a in &self.audio_tracks {
            if a.id.trim().is_empty() || !audio_ids.insert(a.id.as_str()) {
                errs.push(format!("audio track id {:?} is empty or duplicated", a.id));
            }
            if !a.start_secs.is_finite() || a.start_secs < 0.0 || !a.gain_db.is_finite() {
                errs.push(format!("audio track {} has invalid start/gain", a.id));
            }
        }
        let mut subtitle_ids = std::collections::HashSet::new();
        for t in &self.subtitle_tracks {
            if t.id.trim().is_empty() || !subtitle_ids.insert(t.id.as_str()) {
                errs.push(format!("subtitle track id {:?} is empty or duplicated", t.id));
            }
            if t.language.trim().is_empty() {
                errs.push(format!("subtitle track {} has no language", t.id));
            }
        }
        if errs.is_empty() { Ok(()) } else { Err(errs) }
    }
}

/// Scale every scene proportionally so the project totals exactly
/// `target_secs` (wave 21: a requested duration is honoured, not
/// merely warned about). Narration text is never truncated; the
/// renderer time-compresses speech to the fitted scene timing when
/// a target is set. Returns the applied scale factor, or `None`
/// when the target is not finite/positive or the project is empty.
/// Transitions are clamped below their (possibly shrunk) scene.
fn card_secs(id: &str, target_secs: f64) -> f64 {
    if id == "intro" {
        (target_secs * 0.08).clamp(0.8, 1.2)
    } else {
        (target_secs * 0.04).clamp(0.4, 0.8)
    }
}

pub fn fit_project_to_duration(project: &mut StudioProject, target_secs: f64) -> Option<f64> {
    let total = project.total_duration_secs();
    if !target_secs.is_finite() || target_secs <= 0.0 || total <= 0.0
        || project.scenes.is_empty()
    {
        return None;
    }
    let scale = target_secs / total;
    // Title cards keep a readable minimum instead of scaling to a
    // fraction of a second (a spoken title cannot fit 0.6s, and
    // stretching it back is exactly how a fitted 15s render used
    // to come out at 16.7s). Narration scenes share the rest
    // proportionally; a silent outro card stays short.
    let is_card = |id: &str| id == "intro" || id == "outro";
    let card_total: f64 = project.scenes.iter()
        .filter(|s| is_card(&s.id))
        .map(|s| card_secs(&s.id, target_secs))
        .sum();
    let body_total: f64 = project.scenes.iter()
        .filter(|s| !is_card(&s.id))
        .map(|s| s.duration_secs)
        .sum();
    let body_scale = if body_total > 0.0 && target_secs > card_total {
        (target_secs - card_total) / body_total
    } else {
        scale
    };
    for scene in &mut project.scenes {
        scene.duration_secs = if is_card(&scene.id) && body_total > 0.0
            && target_secs > card_total
        {
            card_secs(&scene.id, target_secs)
        } else {
            scene.duration_secs * body_scale
        };
        if scene.transition_in.duration_secs >= scene.duration_secs {
            scene.transition_in.duration_secs = scene.duration_secs * 0.45;
        }
    }
    // Absorb float residue into the last scene: exact total.
    let residue = target_secs - project.total_duration_secs();
    if let Some(last) = project.scenes.last_mut() {
        last.duration_secs += residue;
        if last.transition_in.duration_secs >= last.duration_secs {
            last.transition_in.duration_secs = last.duration_secs * 0.45;
        }
    }
    Some(scale)
}

pub fn is_hex_color(hex: &str) -> bool {
    hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, Clone, Copy)]
pub struct SplitOptions {
    /// Max narration characters per scene before chunking further.
    pub max_chars_per_scene: usize,
    /// Narration speed used to estimate scene duration.
    pub words_per_second: f64,
    pub min_scene_secs: f64,
    pub max_scene_secs: f64,
}

impl Default for SplitOptions {
    fn default() -> Self {
        Self {
            max_chars_per_scene: 220,
            words_per_second: 2.5,
            min_scene_secs: 2.0,
            max_scene_secs: 15.0,
        }
    }
}

pub fn estimate_duration_secs(text: &str, opts: &SplitOptions) -> f64 {
    let words = text.split_whitespace().count().max(1) as f64;
    let wps = if opts.words_per_second.is_finite() && opts.words_per_second > 0.0 {
        opts.words_per_second
    } else {
        2.5
    };
    let min = if opts.min_scene_secs.is_finite() && opts.min_scene_secs > 0.0 {
        opts.min_scene_secs
    } else {
        2.0
    };
    let max = if opts.max_scene_secs.is_finite() && opts.max_scene_secs >= min {
        opts.max_scene_secs
    } else {
        min.max(15.0)
    };
    (words / wps).clamp(min, max)
}

fn title_from(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().take(6).collect();
    let mut t = words.join(" ");
    if text.split_whitespace().count() > 6 {
        t.push_str("...");
    }
    if t.is_empty() { "Scene".to_string() } else { t }
}

/// Split a script into scenes: blank-line paragraphs first, then
/// sentences (`. ! ?`), chunked to `max_chars_per_scene`. Palette
/// colours cycle so generated cards are visually distinct.
pub fn split_script(script: &str, opts: &SplitOptions, palette: &[&str]) -> Vec<Scene> {
    let normalized = script.replace("\r\n", "\n").replace('\r', "\n");
    let mut chunks: Vec<String> = Vec::new();
    for para in normalized.split("\n\n") {
        let para = para.trim();
        if para.is_empty() {
            continue;
        }
        // Sentence split keeping terminators.
        let mut sentences: Vec<String> = Vec::new();
        let mut cur = String::new();
        let chars: Vec<char> = para.chars().collect();
        for (idx, ch) in chars.iter().enumerate() {
            cur.push(*ch);
            // A '.' between digits is a decimal point, not a sentence end.
            let decimal = *ch == '.'
                && idx > 0
                && chars[idx - 1].is_ascii_digit()
                && chars.get(idx + 1).map(|c| c.is_ascii_digit()).unwrap_or(false);
            if matches!(ch, '.' | '!' | '?') && !decimal {
                sentences.push(cur.trim().to_string());
                cur.clear();
            }
        }
        if !cur.trim().is_empty() {
            sentences.push(cur.trim().to_string());
        }
        // Greedily pack sentences into scene-sized chunks.
        let mut buf = String::new();
        for s in sentences {
            if s.is_empty() {
                continue;
            }
            if !buf.is_empty() && buf.chars().count() + 1 + s.chars().count() > opts.max_chars_per_scene {
                chunks.push(std::mem::take(&mut buf));
            }
            if s.chars().count() > opts.max_chars_per_scene {
                // One over-long sentence: hard-chunk on word boundaries.
                if !buf.is_empty() {
                    chunks.push(std::mem::take(&mut buf));
                }
                let mut piece = String::new();
                for w in s.split_whitespace() {
                    if !piece.is_empty()
                        && piece.chars().count() + 1 + w.chars().count() > opts.max_chars_per_scene
                    {
                        chunks.push(std::mem::take(&mut piece));
                    }
                    if !piece.is_empty() {
                        piece.push(' ');
                    }
                    piece.push_str(w);
                }
                if !piece.is_empty() {
                    buf = piece;
                }
            } else {
                if !buf.is_empty() {
                    buf.push(' ');
                }
                buf.push_str(&s);
            }
        }
        if !buf.trim().is_empty() {
            chunks.push(buf);
        }
    }
    let fallback = ["1a2b4c"];
    let palette: &[&str] = if palette.is_empty() { &fallback } else { palette };
    chunks
        .into_iter()
        .enumerate()
        .map(|(i, text)| Scene {
            id: format!("scene-{}", i + 1),
            title: title_from(&text),
            duration_secs: estimate_duration_secs(&text, opts),
            narration: text,
            visual: VisualKind::Color { hex: palette[i % palette.len()].to_string() },
            transition_in: if i == 0 {
                Transition::default()
            } else {
                Transition { kind: TransitionKind::Fade, duration_secs: 0.4 }
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_splits_paragraphs_and_estimates_timing() {
        let script = "Welcome to the studio. Today we build a video.\n\nSecond part here! It has two sentences?";
        let scenes = split_script(script, &SplitOptions::default(), &["112233", "445566"]);
        assert_eq!(scenes.len(), 2);
        assert_eq!(scenes[0].id, "scene-1");
        assert!(scenes[0].duration_secs >= 2.0);
        assert_eq!(scenes[1].transition_in.kind, TransitionKind::Fade);
        // Palette cycles.
        assert_eq!(scenes[1].visual, VisualKind::Color { hex: "445566".into() });
    }

    #[test]
    fn long_script_chunks_and_unicode_sentences_split() {
        let long = "word ".repeat(120);
        let scenes = split_script(&long, &SplitOptions::default(), &[]);
        assert!(scenes.len() > 1);
        assert!(scenes.iter().all(|s| s.narration.chars().count() <= 230));
        let uni = split_script("Cafe society? This is a test. The end", &SplitOptions::default(), &[]);
        assert_eq!(uni.len(), 1); // packed into one scene, not lost
        assert!(uni[0].narration.contains("Cafe"));
    }

    #[test]
    fn timeline_is_cumulative_and_validation_catches_errors() {
        let mut p = StudioProject::new("demo", "en");
        p.scenes = split_script("One two three four five six.\n\nSeven eight.", &SplitOptions::default(), &[]);
        let tl = p.timeline();
        assert_eq!(tl[0].start_secs, 0.0);
        assert!((tl[1].start_secs - tl[0].duration_secs).abs() < 1e-9);
        assert!((p.total_duration_secs() - tl.iter().map(|c| c.duration_secs).sum::<f64>()).abs() < 1e-9);
        assert!(p.validate().is_ok());

        p.scenes[1].id = p.scenes[0].id.clone();
        p.scenes[0].duration_secs = -1.0;
        p.scenes[0].visual = VisualKind::Color { hex: "xyz".into() };
        let errs = p.validate().unwrap_err();
        assert!(errs.len() >= 3, "{errs:?}");
        assert!(StudioProject::new("", "en").validate().is_err());
    }

    #[test]
    fn project_round_trips_json() {
        let mut p = StudioProject::new("news-demo", "en");
        p.scenes = split_script("Today in the news.", &SplitOptions::default(), &[]);
        p.audio_tracks.push(AudioTrack {
            id: "vo".into(), kind: AudioTrackKind::Voiceover,
            source: None, start_secs: 0.0, gain_db: 0.0,
        });
        p.subtitle_tracks.push(SubtitleTrack { id: "sub-en".into(), language: "en".into(), from_narration: true });
        let back: StudioProject = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(p, back);
    }
}
