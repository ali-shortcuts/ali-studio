//! Subtitle generation (wave 10, lane 9): SRT + ASS from scene narration
//! with timing derived from the project timeline -- one timing source for
//! voiceover, subtitles and render, so they cannot drift apart.

use crate::studio_project::StudioProject;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub index: usize,
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
}

pub const MAX_CUE_CHARS: usize = 84;
pub const MAX_LINE_CHARS: usize = 42;

/// Wrap text to at most 2 lines of ~42 chars (word-boundary, balanced
/// so neither line is much longer than the other).
pub fn wrap_two_lines(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let joined = words.join(" ");
    if joined.chars().count() <= MAX_LINE_CHARS || words.len() < 2 {
        return joined;
    }
    let mut best: Option<(usize, usize)> = None; // (longer line len, split idx)
    for i in 1..words.len() {
        let l1 = words[..i].join(" ").chars().count();
        let l2 = words[i..].join(" ").chars().count();
        let score = l1.max(l2);
        if best.map(|(b, _)| score < b).unwrap_or(true) {
            best = Some((score, i));
        }
    }
    let i = best.unwrap().1;
    format!("{}\n{}", words[..i].join(" "), words[i..].join(" "))
}

fn chunk_text(text: &str) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let total: usize = words.iter().map(|w| w.chars().count()).sum::<usize>() + words.len() - 1;
    // Balanced chunks: split into ceil(total/MAX) roughly equal cues so
    // the final cue is never a few orphan characters flashing briefly.
    let n = total.div_ceil(MAX_CUE_CHARS).max(1);
    let target = total.div_ceil(n);
    let mut out = Vec::new();
    let mut buf = String::new();
    for w in words {
        let add = if buf.is_empty() { w.chars().count() } else { 1 + w.chars().count() };
        if !buf.is_empty()
            && ((buf.chars().count() + add > target && out.len() + 1 < n)
                || buf.chars().count() + add > MAX_CUE_CHARS)
        {
            out.push(std::mem::take(&mut buf));
        }
        if !buf.is_empty() {
            buf.push(' ');
        }
        buf.push_str(w);
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

/// Cues for the whole project. A scene's narration is split into cues
/// whose durations are proportional to their character share of the
/// scene, so cue boundaries land inside the scene exactly.
pub fn cues_from_project(project: &StudioProject) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let mut t = 0.0;
    for scene in &project.scenes {
        let chunks = chunk_text(scene.narration.trim());
        if chunks.is_empty() {
            t += scene.duration_secs;
            continue;
        }
        // Wave 13 timing quality: weight by spoken length, not raw
        // chars -- sentence punctuation and commas are real pauses a
        // narrator takes, so the cue before them earns more time.
        // Then rebalance so no cue flashes below MIN_CUE_SECS while
        // the scene total and boundaries stay exact.
        let weights: Vec<f64> = chunks.iter().map(|c| cue_weight(c)).collect();
        let total_w: f64 = weights.iter().sum::<f64>().max(1.0);
        let mut durations: Vec<f64> = weights.iter()
            .map(|w| scene.duration_secs * w / total_w).collect();
        rebalance_min_duration(&mut durations, MIN_CUE_SECS);
        let mut cursor = t;
        for (i, chunk) in chunks.iter().enumerate() {
            let end = if i + 1 == chunks.len() {
                t + scene.duration_secs // last cue ends exactly at scene end
            } else {
                cursor + durations[i]
            };
            cues.push(SubtitleCue {
                index: cues.len() + 1,
                start_secs: cursor,
                end_secs: end,
                text: wrap_two_lines(chunk),
            });
            cursor = end;
        }
        t += scene.duration_secs;
    }
    cues
}


/// Minimum on-screen time for a cue (wave 13). Below this a caption
/// is a flash viewers cannot read; industry guidance is ~0.83-1s.
pub const MIN_CUE_SECS: f64 = 0.9;
/// Reading-speed ceiling used by the quality report (chars/second).
pub const MAX_CPS: f64 = 20.0;

/// Spoken-length weight of a cue chunk: characters plus pause weight
/// for punctuation (sentence end > clause comma > other marks).
pub fn cue_weight(text: &str) -> f64 {
    let mut w = text.chars().count() as f64;
    for c in text.chars() {
        w += match c {
            '.' | '!' | '?' => 7.0,
            ',' | ';' | ':' => 3.5,
            '-' => 1.5,
            _ => 0.0,
        };
    }
    w.max(1.0)
}

/// Steal time from the longest cues so every cue reaches `min_secs`
/// when the total allows it. Total duration is preserved exactly;
/// if the total cannot cover the minimum for all cues, durations
/// are equalised as far as possible instead of leaving a flash cue.
pub fn rebalance_min_duration(durations: &mut [f64], min_secs: f64) {
    if durations.len() < 2 { return; }
    let total: f64 = durations.iter().sum();
    if total <= 0.0 { return; }
    let floor = min_secs.min(total / durations.len() as f64);
    for _ in 0..64 {
        let Some(short) = durations.iter().position(|d| *d < floor - 1e-9) else { break };
        let need = floor - durations[short];
        // Donor: longest cue that stays at/above the floor.
        let donor = durations.iter().enumerate()
            .filter(|(i, d)| *i != short && **d > floor + 1e-9)
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i);
        let Some(donor) = donor else { break };
        let give = need.min(durations[donor] - floor);
        if give <= 1e-12 { break; }
        durations[short] += give;
        durations[donor] -= give;
    }
}

/// Caption timing quality (wave 13): reading speed, flash cues,
/// over-long cues and gaps, so the UI/agent can warn before render
/// instead of shipping unreadable captions. Native analysis only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueQuality {
    pub cue_count: usize,
    pub mean_cps: f64,
    pub max_cps: f64,
    pub cues_over_max_cps: usize,
    pub flash_cues: usize,
    pub min_duration_secs: f64,
    pub max_duration_secs: f64,
    pub max_gap_secs: f64,
    pub grade: String,
}

pub fn cue_quality(cues: &[SubtitleCue]) -> CueQuality {
    if cues.is_empty() {
        return CueQuality { cue_count: 0, mean_cps: 0.0, max_cps: 0.0,
            cues_over_max_cps: 0, flash_cues: 0, min_duration_secs: 0.0,
            max_duration_secs: 0.0, max_gap_secs: 0.0, grade: "empty".into() };
    }
    let mut cps_sum = 0.0; let mut max_cps = 0.0f64;
    let mut over = 0; let mut flash = 0;
    let mut min_d = f64::INFINITY; let mut max_d = 0.0f64; let mut max_gap = 0.0f64;
    for (i, c) in cues.iter().enumerate() {
        let dur = (c.end_secs - c.start_secs).max(0.001);
        let chars = c.text.replace('\n', " ").chars().count() as f64;
        let cps = chars / dur;
        cps_sum += cps; max_cps = max_cps.max(cps);
        if cps > MAX_CPS { over += 1; }
        if dur < MIN_CUE_SECS { flash += 1; }
        min_d = min_d.min(dur); max_d = max_d.max(dur);
        if i > 0 { max_gap = max_gap.max(c.start_secs - cues[i-1].end_secs); }
    }
    let grade = if over == 0 && flash == 0 { "good" }
        else if over + flash <= cues.len() / 4 { "fair" } else { "poor" };
    CueQuality {
        cue_count: cues.len(),
        mean_cps: cps_sum / cues.len() as f64, max_cps,
        cues_over_max_cps: over, flash_cues: flash,
        min_duration_secs: min_d, max_duration_secs: max_d,
        max_gap_secs: max_gap.max(0.0), grade: grade.into(),
    }
}

/// Polish an existing cue list (e.g. imported): merge flash cues
/// into a neighbour when the merged text still fits, then extend
/// each cue into the following gap until it is readable (min
/// duration and CPS ceiling), never overlapping the next cue.
/// Returns the polished cues; indices are renumbered.
pub fn polish_cues(cues: &[SubtitleCue]) -> Vec<SubtitleCue> {
    let mut out: Vec<SubtitleCue> = Vec::new();
    let mut i = 0;
    while i < cues.len() {
        let c = &cues[i];
        let dur = c.end_secs - c.start_secs;
        if dur < MIN_CUE_SECS {
            // Merge backward into the previous cue when it fits...
            let back = out.last().map(|p: &SubtitleCue|
                format!("{} {}", p.text.replace('\n', " "), c.text.replace('\n', " ")));
            if let (Some(prev), Some(text)) = (out.last_mut(), back) {
                if text.chars().count() <= MAX_CUE_CHARS {
                    prev.end_secs = c.end_secs;
                    prev.text = wrap_two_lines(&text);
                    i += 1;
                    continue;
                }
            }
            // ...otherwise merge forward into the next cue.
            if i + 1 < cues.len() {
                let text = format!("{} {}", c.text.replace('\n', " "),
                    cues[i + 1].text.replace('\n', " "));
                if text.chars().count() <= MAX_CUE_CHARS {
                    let mut merged = cues[i + 1].clone();
                    merged.start_secs = c.start_secs;
                    merged.text = wrap_two_lines(&text);
                    out.push(merged);
                    i += 2;
                    continue;
                }
            }
        }
        out.push(c.clone());
        i += 1;
    }
    for i in 0..out.len() {
        let chars = out[i].text.replace('\n', " ").chars().count() as f64;
        let wanted = MIN_CUE_SECS.max(chars / MAX_CPS);
        let limit = if i + 1 < out.len() { out[i+1].start_secs } else { out[i].end_secs.max(out[i].start_secs + wanted) };
        if out[i].end_secs - out[i].start_secs < wanted {
            out[i].end_secs = (out[i].start_secs + wanted).min(limit.max(out[i].end_secs));
        }
    }
    for (i, c) in out.iter_mut().enumerate() { c.index = i + 1; }
    out
}


/// Wrap text to at most 2 balanced lines of `per_line` chars.
pub fn wrap_lines(text: &str, per_line: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let joined = words.join(" ");
    if joined.chars().count() <= per_line || words.len() < 2 {
        return joined;
    }
    let mut best: Option<(usize, usize)> = None;
    for i in 1..words.len() {
        let l1 = words[..i].join(" ").chars().count();
        let l2 = words[i..].join(" ").chars().count();
        let score = l1.max(l2);
        if best.map(|(b, _)| score < b).unwrap_or(true) {
            best = Some((score, i));
        }
    }
    let i = best.unwrap().1;
    format!("{}\n{}", words[..i].join(" "), words[i..].join(" "))
}

/// Frame-aware cue splitting for burned captions (wave 13): a cue
/// that fits an SRT file can still wrap to six lines at shorts
/// font sizes and cover the frame. Split cues so each burned cue
/// fits two lines at the style's real font size for this frame,
/// timed by spoken weight inside the original cue. Soft-subtitle
/// cues are unchanged; only the burned track uses these.
pub fn split_cues_for_frame(
    cues: &[SubtitleCue], width: u32, height: u32, style: &CaptionStyle,
) -> Vec<SubtitleCue> {
    let font = style.font_size_for(height) as f64;
    let usable = (width as f64 - 2.0 * style.margin_h_px as f64).max(80.0);
    // Bold DejaVu averages ~0.58em per character incl. spaces.
    let per_line = ((usable / (font * 0.58)).floor() as usize).clamp(8, MAX_LINE_CHARS);
    let max_chars = (per_line * 2).max(12);
    let mut out: Vec<SubtitleCue> = Vec::new();
    for cue in cues {
        let text = cue.text.replace('\n', " ");
        if text.chars().count() <= max_chars {
            out.push(SubtitleCue { text: wrap_lines(&text, per_line), ..cue.clone() });
            continue;
        }
        // Balanced word chunks under max_chars.
        let words: Vec<&str> = text.split_whitespace().collect();
        let total: usize = text.chars().count();
        let n = total.div_ceil(max_chars).max(1);
        let target = total.div_ceil(n);
        let mut chunks: Vec<String> = Vec::new();
        let mut buf = String::new();
        for w in words {
            let add = if buf.is_empty() { w.chars().count() } else { 1 + w.chars().count() };
            if !buf.is_empty()
                && ((buf.chars().count() + add > target && chunks.len() + 1 < n)
                    || buf.chars().count() + add > max_chars)
            {
                chunks.push(std::mem::take(&mut buf));
            }
            if !buf.is_empty() { buf.push(' '); }
            buf.push_str(w);
        }
        if !buf.is_empty() { chunks.push(buf); }
        let weights: Vec<f64> = chunks.iter().map(|c| cue_weight(c)).collect();
        let total_w: f64 = weights.iter().sum::<f64>().max(1.0);
        let dur = cue.end_secs - cue.start_secs;
        let mut durations: Vec<f64> = weights.iter()
            .map(|w| dur * w / total_w).collect();
        // No flash sub-cues: steal from longer siblings (wave 13).
        rebalance_min_duration(&mut durations, MIN_CUE_SECS);
        let mut cursor = cue.start_secs;
        for (i, chunk) in chunks.iter().enumerate() {
            let end = if i + 1 == chunks.len() { cue.end_secs }
                else { cursor + durations[i] };
            out.push(SubtitleCue {
                index: 0, start_secs: cursor, end_secs: end,
                text: wrap_lines(chunk, per_line),
            });
            cursor = end;
        }
    }
    for (i, c) in out.iter_mut().enumerate() { c.index = i + 1; }
    out
}

pub fn format_srt_time(secs: f64) -> String {
    let secs = secs.max(0.0);
    let ms = (secs * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

pub fn format_ass_time(secs: f64) -> String {
    let secs = secs.max(0.0);
    let cs = (secs * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", cs / 360_000, (cs / 6_000) % 60, (cs / 100) % 60, cs % 100)
}

pub fn to_srt(cues: &[SubtitleCue]) -> String {
    let mut out = String::new();
    for c in cues {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            c.index,
            format_srt_time(c.start_secs),
            format_srt_time(c.end_secs),
            c.text
        ));
    }
    out
}

// ------------------------------------------------------ caption styling

/// Where captions sit in the frame (wave 12). Maps to ASS alignment
/// codes (numpad layout: 1=bottom-left ... 5=middle-centre ... 9=top-right).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptionPosition {
    BottomLeft,
    BottomCenter,
    BottomRight,
    MiddleLeft,
    MiddleCenter,
    MiddleRight,
    TopLeft,
    TopCenter,
    TopRight,
}

impl CaptionPosition {
    pub fn ass_alignment(&self) -> u8 {
        match self {
            CaptionPosition::BottomLeft => 1,
            CaptionPosition::BottomCenter => 2,
            CaptionPosition::BottomRight => 3,
            CaptionPosition::MiddleLeft => 4,
            CaptionPosition::MiddleCenter => 5,
            CaptionPosition::MiddleRight => 6,
            CaptionPosition::TopLeft => 7,
            CaptionPosition::TopCenter => 8,
            CaptionPosition::TopRight => 9,
        }
    }
    pub fn id(&self) -> &'static str {
        match self {
            CaptionPosition::BottomLeft => "bottom-left",
            CaptionPosition::BottomCenter => "bottom-center",
            CaptionPosition::BottomRight => "bottom-right",
            CaptionPosition::MiddleLeft => "middle-left",
            CaptionPosition::MiddleCenter => "middle-center",
            CaptionPosition::MiddleRight => "middle-right",
            CaptionPosition::TopLeft => "top-left",
            CaptionPosition::TopCenter => "top-center",
            CaptionPosition::TopRight => "top-right",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        [
            CaptionPosition::BottomLeft, CaptionPosition::BottomCenter,
            CaptionPosition::BottomRight, CaptionPosition::MiddleLeft,
            CaptionPosition::MiddleCenter, CaptionPosition::MiddleRight,
            CaptionPosition::TopLeft, CaptionPosition::TopCenter,
            CaptionPosition::TopRight,
        ].into_iter().find(|p| p.id() == id.trim().to_lowercase())
    }
    /// Fraction of frame height the UI should reserve for captions.
    pub fn safe_zone_fraction(&self) -> f64 {
        match self {
            CaptionPosition::MiddleLeft | CaptionPosition::MiddleCenter
            | CaptionPosition::MiddleRight => 0.30,
            _ => 0.18,
        }
    }
}

/// A named burned-caption style. Colours are `#rrggbb`; `back_color`
/// carries `back_alpha` (0=opaque .. 255=transparent, ASS convention)
/// and is only visible with `boxed=true` (BorderStyle 3) or as shadow.
/// Native generation; rasterisation is ffmpeg/libass (engine).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptionStyle {
    pub id: String,
    pub name: String,
    pub description: String,
    pub font_name: String,
    /// Multiplier on the preset-derived base size (height/18).
    pub font_size_scale: f64,
    pub primary_color: String,
    pub outline_color: String,
    pub back_color: String,
    pub back_alpha: u8,
    pub bold: bool,
    pub italic: bool,
    pub outline_width: u32,
    pub shadow: u32,
    pub boxed: bool,
    pub uppercase: bool,
    pub position: CaptionPosition,
    /// Vertical margin as a fraction of frame height (from the
    /// anchored edge; ignored visually for middle positions).
    pub margin_v_fraction: f64,
    pub margin_h_px: u32,
    /// Word-by-word karaoke timing in ASS (`\k` tags, wave 13):
    /// each word lights up as it is spoken. Old style JSON without
    /// this field loads as false.
    #[serde(default)]
    pub karaoke: bool,
}

impl CaptionStyle {
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.font_name.trim().is_empty()
            || self.font_name.contains(',') || self.font_name.contains('\n') {
            return Err("caption style id and font name must be non-empty and comma-free".into());
        }
        for (label, c) in [("primary", &self.primary_color),
                           ("outline", &self.outline_color),
                           ("back", &self.back_color)] {
            let hex = c.strip_prefix('#').unwrap_or("");
            if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return Err(format!("caption style {label} color must be #rrggbb: {c}"));
            }
        }
        if !(0.5..=2.5).contains(&self.font_size_scale) || !self.font_size_scale.is_finite() {
            return Err(format!("caption font_size_scale {} out of range 0.5..=2.5", self.font_size_scale));
        }
        if !(0.0..=0.45).contains(&self.margin_v_fraction) {
            return Err(format!("caption margin_v_fraction {} out of range 0..=0.45", self.margin_v_fraction));
        }
        if self.outline_width > 12 || self.shadow > 8 || self.margin_h_px > 400 {
            return Err("caption outline/shadow/margin too large".into());
        }
        Ok(())
    }
    /// ASS `&HAABBGGRR` for a `#rrggbb` colour.
    fn ass_color(hex: &str, alpha: u8) -> String {
        let h = hex.trim_start_matches('#');
        format!("&H{:02X}{}{}{}", alpha, &h[4..6], &h[2..4], &h[0..2]).to_uppercase()
    }
    pub fn font_size_for(&self, height: u32) -> u32 {
        (((height / 18).max(18) as f64) * self.font_size_scale).round().clamp(12.0, 220.0) as u32
    }
    pub fn margin_v_for(&self, height: u32) -> u32 {
        ((height as f64 * self.margin_v_fraction).round() as u32).max(8)
    }
}

fn style(id: &str, name: &str, desc: &str) -> CaptionStyle {
    CaptionStyle {
        id: id.into(), name: name.into(), description: desc.into(),
        font_name: "DejaVu Sans".into(), font_size_scale: 1.0,
        primary_color: "#ffffff".into(), outline_color: "#000000".into(),
        back_color: "#000000".into(), back_alpha: 0x64,
        bold: true, italic: false, outline_width: 2, shadow: 1,
        boxed: false, uppercase: false,
        position: CaptionPosition::BottomCenter,
        margin_v_fraction: 1.0 / 16.0, margin_h_px: 24, karaoke: false,
    }
}

/// Built-in caption styles (wave 12, +3 in wave 13). `classic` reproduces the
/// wave-10/11 default exactly.
pub fn all_caption_styles() -> Vec<CaptionStyle> {
    let mut classic = style("classic", "Classic", "White bold text, black outline, bottom centre.");
    classic.margin_v_fraction = 1.0 / 16.0;
    let mut social = style("bold-yellow", "Bold yellow", "Large yellow uppercase captions for vertical shorts.");
    social.primary_color = "#ffe600".into(); social.font_size_scale = 1.35;
    social.outline_width = 4; social.uppercase = true; social.margin_v_fraction = 0.14;
    let mut boxed = style("boxed-news", "Boxed news", "White text on a translucent black box, lower third.");
    boxed.boxed = true; boxed.back_alpha = 0x40; boxed.outline_width = 6;
    boxed.shadow = 0; boxed.margin_v_fraction = 0.07;
    let mut minimal = style("minimal", "Minimal", "Smaller regular-weight captions with a thin outline.");
    minimal.bold = false; minimal.font_size_scale = 0.8; minimal.outline_width = 1;
    minimal.shadow = 0; minimal.margin_v_fraction = 0.04;
    let mut large = style("large-accessible", "Large accessible", "Extra-large high-contrast captions, raised clear of platform UI.");
    large.font_size_scale = 1.6; large.outline_width = 5; large.margin_v_fraction = 0.18;
    let mut top = style("top-banner", "Top banner", "Boxed captions anchored to the top, clear of bottom overlays.");
    top.boxed = true; top.back_alpha = 0x30; top.outline_width = 6; top.shadow = 0;
    top.position = CaptionPosition::TopCenter; top.margin_v_fraction = 0.04;
    let mut centre = style("center-quote", "Center quote", "Centred captions for quote and lyric videos.");
    centre.position = CaptionPosition::MiddleCenter; centre.font_size_scale = 1.2;
    centre.italic = true; centre.margin_v_fraction = 0.0;
    let mut corner = style("corner-tag", "Corner tag", "Small boxed captions in the bottom-left corner.");
    corner.boxed = true; corner.back_alpha = 0x50; corner.outline_width = 4;
    corner.font_size_scale = 0.75; corner.position = CaptionPosition::BottomLeft;
    corner.margin_v_fraction = 0.03; corner.margin_h_px = 32;
    // Wave 13 styles.
    let mut karaoke = style("karaoke-pop", "Karaoke pop",
        "Word-by-word highlighted captions for shorts and lyric clips.");
    karaoke.primary_color = "#ffffff".into(); karaoke.font_size_scale = 1.3;
    karaoke.outline_width = 4; karaoke.uppercase = true;
    karaoke.margin_v_fraction = 0.14; karaoke.karaoke = true;
    let mut neon = style("neon-glow", "Neon glow",
        "Cyan text with a deep blue outline for gaming and nightlife clips.");
    neon.primary_color = "#39f5ff".into(); neon.outline_color = "#1226aa".into();
    neon.font_size_scale = 1.15; neon.outline_width = 5; neon.shadow = 3;
    neon.margin_v_fraction = 0.10;
    let mut serif = style("serif-elegant", "Serif elegant",
        "Serif italic captions for documentary, quote and wedding films.");
    serif.font_name = "DejaVu Serif".into(); serif.italic = true;
    serif.bold = false; serif.font_size_scale = 1.05;
    serif.outline_width = 2; serif.margin_v_fraction = 0.08;
    // Wave 16 styles.
    let mut highlighter = style("highlighter", "Highlighter",
        "Karaoke words sweeping into a yellow highlight for podcast clips.");
    highlighter.primary_color = "#ffe600".into(); highlighter.font_size_scale = 1.25;
    highlighter.outline_width = 3; highlighter.margin_v_fraction = 0.16;
    highlighter.karaoke = true;
    let mut doc_lower = style("documentary-lower", "Documentary lower",
        "Quiet serif captions in the bottom-left for film and history work.");
    doc_lower.font_name = "DejaVu Serif".into(); doc_lower.bold = false;
    doc_lower.font_size_scale = 0.9; doc_lower.outline_width = 1;
    doc_lower.shadow = 0; doc_lower.position = CaptionPosition::BottomLeft;
    doc_lower.margin_v_fraction = 0.05; doc_lower.margin_h_px = 48;
    let mut kids = style("kids-bubble", "Kids bubble",
        "Extra-large boxed captions with soft colours for young readers.");
    kids.boxed = true; kids.back_color = "#123a5e".into(); kids.back_alpha = 0x30;
    kids.primary_color = "#ffffff".into(); kids.font_size_scale = 1.7;
    kids.outline_width = 6; kids.shadow = 0; kids.margin_v_fraction = 0.12;
    vec![classic, social, boxed, minimal, large, top, centre, corner,
         karaoke, neon, serif, highlighter, doc_lower, kids]
}

pub fn caption_style_by_id(id: &str) -> Option<CaptionStyle> {
    let want = id.trim().to_lowercase();
    all_caption_styles().into_iter().find(|s| s.id == want)
}

pub fn default_caption_style_id() -> String { "classic".to_string() }

/// ASS with an explicit caption style. Invalid styles are refused,
/// never silently replaced.
pub fn to_ass_styled(cues: &[SubtitleCue], width: u32, height: u32, title: &str,
                     style: &CaptionStyle) -> Result<String, String> {
    style.validate()?;
    if width == 0 || height == 0 {
        return Err("caption frame size must be non-zero".into());
    }
    let title: String = title.chars().filter(|c| *c != '\n' && *c != '\r').collect();
    let font_size = style.font_size_for(height);
    let margin_v = style.margin_v_for(height);
    let border_style = if style.boxed { 3 } else { 1 };
    let mut out = format!(
        "[Script Info]\nTitle: {title}\nScriptType: v4.00+\nPlayResX: {width}\nPlayResY: {height}\nWrapStyle: 0\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,{font},{font_size},{primary},{secondary},{outline},{back},{bold},{italic},0,0,100,100,0,0,{border_style},{ow},{shadow},{align},{mh},{mh},{margin_v},1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        font = style.font_name,
        primary = CaptionStyle::ass_color(&style.primary_color, 0),
        // Karaoke: words start in the secondary (dim) colour and
        // sweep to primary; non-karaoke keeps the legacy yellow.
        secondary = if style.karaoke {
            CaptionStyle::ass_color("#8a8a8a", 0)
        } else { "&H0000FFFF".to_string() },
        outline = CaptionStyle::ass_color(&style.outline_color, 0),
        back = CaptionStyle::ass_color(&style.back_color, style.back_alpha),
        bold = if style.bold { -1 } else { 0 },
        italic = if style.italic { -1 } else { 0 },
        ow = style.outline_width, shadow = style.shadow,
        align = style.position.ass_alignment(), mh = style.margin_h_px,
    );
    for c in cues {
        let raw = if style.uppercase { c.text.to_uppercase() } else { c.text.clone() };
        let escaped = raw
            .replace('\\', "\\\\")
            .replace('{', "\\{")
            .replace('}', "\\}");
        let text = if style.karaoke {
            karaoke_ass_text(&escaped, (c.end_secs - c.start_secs).max(0.1))
        } else {
            escaped.replace('\n', "\\N")
        };
        out.push_str(&format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
            format_ass_time(c.start_secs),
            format_ass_time(c.end_secs),
            text
        ));
    }
    Ok(out)
}


/// ASS karaoke text: `{\k<centiseconds>}` before each word, timed by
/// spoken weight so long/paused words hold the highlight longer.
/// Line breaks become `\N` and carry no timing of their own.
pub fn karaoke_ass_text(escaped_text: &str, duration_secs: f64) -> String {
    let lines: Vec<&str> = escaped_text.split('\n').collect();
    let words: Vec<Vec<&str>> = lines.iter()
        .map(|l| l.split_whitespace().collect()).collect();
    let total_w: f64 = words.iter().flatten().map(|w| cue_weight(w)).sum::<f64>().max(1.0);
    let total_cs = (duration_secs * 100.0).round().max(1.0);
    let mut assigned = 0.0f64;
    let word_total: usize = words.iter().map(|l| l.len()).sum();
    let mut seen = 0usize;
    let mut out_lines: Vec<String> = Vec::new();
    for line in &words {
        let mut parts: Vec<String> = Vec::new();
        for w in line {
            seen += 1;
            let cs = if seen == word_total {
                (total_cs - assigned).max(1.0)
            } else {
                (total_cs * cue_weight(w) / total_w).round().max(1.0)
            };
            assigned += cs;
            parts.push(format!("{{\\k{}}}{}", cs as u64, w));
        }
        out_lines.push(parts.join(" "));
    }
    out_lines.join("\\N")
}

/// ASS with a readable default style sized to the render preset.
pub fn to_ass(cues: &[SubtitleCue], width: u32, height: u32, title: &str) -> String {
    to_ass_styled(cues, width, height, title, &caption_style_by_id("classic").unwrap())
        .expect("classic caption style is valid")
}

/// Monotonic, non-overlapping, positive-duration check.
pub fn validate_cues(cues: &[SubtitleCue]) -> Result<(), Vec<String>> {
    let mut errs = Vec::new();
    let mut prev_end = 0.0;
    for (i, c) in cues.iter().enumerate() {
        if c.index != i + 1 {
            errs.push(format!("cue index {} out of sequence at position {}", c.index, i + 1));
        }
        if !c.start_secs.is_finite() || !c.end_secs.is_finite() || c.start_secs < 0.0 {
            errs.push(format!("cue {} has invalid timing", c.index));
        }
        if c.end_secs <= c.start_secs {
            errs.push(format!("cue {} ends before it starts", c.index));
        }
        if c.start_secs < prev_end - 1e-9 {
            errs.push(format!("cue {} overlaps previous cue", c.index));
        }
        if c.text.trim().is_empty() {
            errs.push(format!("cue {} is empty", c.index));
        }
        prev_end = c.end_secs;
    }
    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio_project::{split_script, SplitOptions};

    fn project(script: &str) -> StudioProject {
        let mut p = StudioProject::new("demo", "en");
        p.scenes = split_script(script, &SplitOptions::default(), &[]);
        p
    }

    #[test]
    fn cue_timing_matches_scene_timeline_exactly() {
        let p = project("First scene narration here.\n\nSecond scene speaks now.");
        let cues = cues_from_project(&p);
        assert!(validate_cues(&cues).is_ok());
        assert_eq!(cues.first().unwrap().start_secs, 0.0);
        let last_end = cues.last().unwrap().end_secs;
        assert!((last_end - p.total_duration_secs()).abs() < 1e-9);
        // Second scene's first cue starts at first scene's end.
        let boundary = p.scenes[0].duration_secs;
        assert!(cues.iter().any(|c| (c.start_secs - boundary).abs() < 1e-9));
    }

    #[test]
    fn long_narration_splits_into_proportional_cues() {
        let mut p = project("x");
        p.scenes[0].narration = "word ".repeat(60).trim().to_string();
        p.scenes[0].duration_secs = 10.0;
        let cues = cues_from_project(&p);
        assert!(cues.len() >= 3, "{}", cues.len());
        assert!(cues.iter().all(|c| c.text.replace('\n', " ").chars().count() <= MAX_CUE_CHARS));
        assert!((cues.last().unwrap().end_secs - 10.0).abs() < 1e-9);
        assert!(validate_cues(&cues).is_ok());
    }

    #[test]
    fn srt_and_ass_formats() {
        assert_eq!(format_srt_time(3661.5), "01:01:01,500");
        assert_eq!(format_srt_time(0.0), "00:00:00,000");
        assert_eq!(format_ass_time(61.25), "0:01:01.25");
        let p = project("Hello world, this is an English subtitle.");
        let cues = cues_from_project(&p);
        let srt = to_srt(&cues);
        assert!(srt.starts_with("1\n00:00:00,000 --> "));
        assert!(srt.contains("Hello world"));
        let ass = to_ass(&cues, 1080, 1920, "demo");
        assert!(ass.contains("PlayResX: 1080"));
        assert!(ass.contains("Dialogue: 0,0:00:00.00,"));
        // ASS escaping of braces.
        let evil = vec![SubtitleCue { index: 1, start_secs: 0.0, end_secs: 1.0, text: "{\\pos(0,0)}hi".into() }];
        assert!(to_ass(&evil, 640, 360, "t").contains("\\{"));
    }

    #[test]
    fn no_orphan_flash_cue() {
        let mut p = project("x");
        p.scenes[0].narration =
            "Scenes, subtitles and audio were generated automatically. The render uses ffmpeg end to end."
                .to_string();
        p.scenes[0].duration_secs = 3.0;
        let cues = cues_from_project(&p);
        assert!(cues.len() >= 2);
        for c in &cues {
            assert!(c.end_secs - c.start_secs >= 0.8, "cue too short: {c:?}");
            assert!(c.text.replace('\n', " ").chars().count() <= MAX_CUE_CHARS, "{c:?}");
            assert!(c.text.lines().all(|l| l.chars().count() <= MAX_LINE_CHARS + 6), "{c:?}");
        }
        assert!(validate_cues(&cues).is_ok());
    }

    #[test]
    fn wrap_two_lines_works() {
        let w = wrap_two_lines(&"alpha ".repeat(12));
        assert_eq!(w.lines().count(), 2);
        assert_eq!(wrap_two_lines("short"), "short");
    }

    #[test]
    fn caption_styles_positions_and_validation() {
        let styles = all_caption_styles();
        assert_eq!(styles.len(), 14);
        let mut ids: Vec<&str> = styles.iter().map(|s| s.id.as_str()).collect();
        ids.sort(); ids.dedup(); assert_eq!(ids.len(), 14);
        for s in &styles { assert!(s.validate().is_ok(), "{}", s.id); }
        assert_eq!(CaptionPosition::from_id("top-center"), Some(CaptionPosition::TopCenter));
        assert_eq!(CaptionPosition::TopCenter.ass_alignment(), 8);
        assert_eq!(CaptionPosition::BottomLeft.ass_alignment(), 1);
        assert!(CaptionPosition::from_id("nowhere").is_none());
        let cues = vec![SubtitleCue { index: 1, start_secs: 0.0, end_secs: 2.0, text: "hello world".into() }];
        // Classic matches the legacy default shape.
        let classic = to_ass(&cues, 1080, 1920, "t");
        assert!(classic.contains(",2,24,24,120,1"), "{classic}");
        // Bold-yellow: uppercase, yellow BGR, bigger, raised margin.
        let social = caption_style_by_id("bold-yellow").unwrap();
        let ass = to_ass_styled(&cues, 1080, 1920, "t", &social).unwrap();
        assert!(ass.contains("HELLO WORLD"));
        assert!(ass.contains("&H0000E6FF"), "{ass}"); // #ffe600 -> BGR
        assert!(social.font_size_for(1920) > caption_style_by_id("classic").unwrap().font_size_for(1920));
        assert_eq!(social.margin_v_for(1920), 269);
        // Top banner anchors top (alignment 8), boxed (border style 3).
        let top = to_ass_styled(&cues, 1280, 720, "t", &caption_style_by_id("top-banner").unwrap()).unwrap();
        assert!(top.contains(",3,6,0,8,"), "{top}");
        // Invalid styles refused, not replaced.
        let mut bad = social.clone(); bad.primary_color = "yellow".into();
        assert!(to_ass_styled(&cues, 640, 360, "t", &bad).is_err());
        let mut bad2 = social.clone(); bad2.font_size_scale = 9.0;
        assert!(bad2.validate().is_err());
        assert!(caption_style_by_id("nope").is_none());
        // Style JSON round-trips (API shape).
        let v = serde_json::to_value(&social).unwrap();
        assert_eq!(v["position"], "bottom-center");
        assert_eq!(serde_json::from_value::<CaptionStyle>(v).unwrap(), social);
    }
    #[test]
    fn wave13_weighted_timing_quality_and_polish() {
        // Punctuation earns time: first chunk ends with a full stop.
        assert!(cue_weight("Wait, really? Yes.") > cue_weight("Wait really yes ok"));
        let mut durs = vec![0.2, 3.0, 0.3];
        rebalance_min_duration(&mut durs, MIN_CUE_SECS);
        assert!(durs.iter().all(|d| *d >= MIN_CUE_SECS - 1e-9), "{durs:?}");
        assert!((durs.iter().sum::<f64>() - 3.5).abs() < 1e-9);
        // Too little total: equalised, no flash cue left behind.
        let mut tiny = vec![0.1, 1.1];
        rebalance_min_duration(&mut tiny, MIN_CUE_SECS);
        assert!((tiny[0] - 0.6).abs() < 1e-9 && (tiny[1] - 0.6).abs() < 1e-9);
        // Quality report grades a fast flash cue as poor/fair, not good.
        let bad = vec![
            SubtitleCue { index: 1, start_secs: 0.0, end_secs: 0.4,
                text: "this caption is far too fast to read at all".into() },
            SubtitleCue { index: 2, start_secs: 0.4, end_secs: 3.4, text: "calm now".into() },
        ];
        let q = cue_quality(&bad);
        assert_eq!(q.flash_cues, 1);
        assert!(q.cues_over_max_cps >= 1 && q.max_cps > MAX_CPS);
        assert_ne!(q.grade, "good");
        assert_eq!(cue_quality(&[]).grade, "empty");
        // Polish merges the flash cue into its neighbour / extends it.
        let polished = polish_cues(&bad);
        assert!(validate_cues(&polished).is_ok(), "{polished:?}");
        assert!(polished.iter().all(|c| c.end_secs - c.start_secs >= MIN_CUE_SECS - 1e-9));
        // Project cues: no flash cue when the scene is long enough.
        let mut p = project("x");
        p.scenes[0].narration =
            "First we open the shop early. Then, carefully, we count every single item on the shelves today."
                .to_string();
        p.scenes[0].duration_secs = 6.0;
        let cues = cues_from_project(&p);
        assert!(cues.len() >= 2);
        assert!(cues.iter().all(|c| c.end_secs - c.start_secs >= MIN_CUE_SECS - 1e-9), "{cues:?}");
        assert_eq!(cue_quality(&cues).flash_cues, 0);
    }

    #[test]
    fn wave13_karaoke_and_new_styles() {
        let cues = vec![SubtitleCue { index: 1, start_secs: 0.0, end_secs: 2.0,
            text: "hello brave new world".into() }];
        let k = caption_style_by_id("karaoke-pop").unwrap();
        assert!(k.karaoke && k.uppercase);
        let ass = to_ass_styled(&cues, 540, 960, "t", &k).unwrap();
        assert!(ass.contains("{\\k"), "{ass}");
        assert!(ass.contains("HELLO") && ass.contains("WORLD"));
        // Karaoke centiseconds sum to the cue duration (200cs).
        let total: u64 = ass.split("{\\k").skip(1)
            .map(|t| t.split('}').next().unwrap().parse::<u64>().unwrap()).sum();
        assert_eq!(total, 200, "{ass}");
        // Non-karaoke styles emit no karaoke tags (legacy shape kept).
        let classic = to_ass(&cues, 540, 960, "t");
        assert!(!classic.contains("{\\k"));
        for id in ["neon-glow", "serif-elegant"] {
            let st = caption_style_by_id(id).unwrap();
            assert!(st.validate().is_ok(), "{id}");
            assert!(to_ass_styled(&cues, 540, 960, "t", &st).is_ok());
        }
        assert_eq!(caption_style_by_id("serif-elegant").unwrap().font_name, "DejaVu Serif");
        // Old style JSON without `karaoke` still loads.
        let mut v = serde_json::to_value(&k).unwrap();
        v.as_object_mut().unwrap().remove("karaoke");
        assert!(!serde_json::from_value::<CaptionStyle>(v).unwrap().karaoke);
    }
    #[test]
    fn wave13_frame_split_keeps_burned_cues_to_two_lines() {
        let cues = vec![SubtitleCue { index: 1, start_secs: 2.0, end_secs: 5.83,
            text: "Now ten slow squats. Keep your back straight and smile.".into() }];
        let style = caption_style_by_id("karaoke-pop").unwrap();
        let split = split_cues_for_frame(&cues, 540, 960, &style);
        assert!(split.len() >= 2, "{split:?}");
        assert!(validate_cues(&split).is_ok());
        assert_eq!(split.first().unwrap().start_secs, 2.0);
        assert!((split.last().unwrap().end_secs - 5.83).abs() < 1e-9);
        for c in &split {
            assert!(c.text.lines().count() <= 2, "{c:?}");
            assert!(c.text.lines().all(|l| l.chars().count() <= 16), "{c:?}");
            assert!(c.end_secs - c.start_secs >= MIN_CUE_SECS - 1e-9, "{c:?}");
        }
        // Wide frame + classic style: short cue passes through unsplit.
        let short = vec![SubtitleCue { index: 1, start_secs: 0.0, end_secs: 2.0,
            text: "Hello world today".into() }];
        let classic = caption_style_by_id("classic").unwrap();
        assert_eq!(split_cues_for_frame(&short, 1920, 1080, &classic).len(), 1);
    }
}
