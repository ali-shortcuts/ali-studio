//! Social round: safe-zone overlays, caption style pack, hook
//! templates, burned progress bar, loop-point detection,
//! thumbnail A/B variants, hashtag/title/description draft.
//! No model weights, no AI: every text comes from the caller,
//! keyword extraction is deterministic frequency counting
//! (labelled `deterministic-keywords, not AI`), loop detection
//! is a 64-bit dHash frame similarity (smart_local), safe zones
//! are approximate fractions of the common platform UI chrome
//! (labelled approximate — platforms move their UI).
//!
//! Captions burn via libass ASS (`subtitles` filter) when the
//! ffmpeg build has it; otherwise a drawtext fallback renders
//! the same cues and the result says so. Outputs are
//! ffprobe-verified (duration + dimensions).

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use crate::rust_form::real_render::{esc_filter_path, has_audio, load_srt};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, DriverError>;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}
fn s(v: &str) -> String {
    v.to_string()
}

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SocialRequest {
    /// safe-zone | captions | hook | progress-bar |
    /// loop-detect | thumbnails | draft
    pub action: String,
    /// Source video (all actions except draft; safe-zone may
    /// omit it and render zones on a blank canvas).
    #[serde(default)]
    pub source: Option<String>,
    /// Output file. loop-detect: optional trimmed loop copy.
    /// thumbnails: output prefix (variant files are
    /// `<output>-a.png`, `-b.png`, ...). draft: optional
    /// .txt/.json draft file.
    #[serde(default)]
    pub output: String,
    /// tiktok | reels | shorts (safe-zone; default tiktok).
    #[serde(default = "default_platform")]
    pub platform: String,
    /// hormozi | karaoke | minimal | bold (captions).
    #[serde(default = "default_style")]
    pub style: String,
    #[serde(default)]
    pub srt_path: Option<String>,
    #[serde(default)]
    pub cues: Vec<SocialCue>,
    /// Caller word timings (hormozi/karaoke). Without them the
    /// cue span is split evenly over its words — labelled.
    #[serde(default)]
    pub words: Vec<SocialWord>,
    /// Hook / thumbnail headline text (caller-supplied).
    #[serde(default)]
    pub text: String,
    /// Hook template: question | number | warning | curiosity |
    /// pov | mistake | before-after | plain.
    #[serde(default = "default_template")]
    pub template: String,
    /// Hook display ms (0 = 3000). Captions: unused.
    #[serde(default)]
    pub duration_ms: u64,
    /// Progress-bar / accent colour RRGGBB.
    #[serde(default = "default_color")]
    pub color: String,
    /// Progress-bar height px (0 = 8).
    #[serde(default)]
    pub bar_height: u32,
    /// Thumbnail variants 2..=6 (0 = 4).
    #[serde(default)]
    pub variants: u32,
    /// Draft: caller transcript text (or transcript_path).
    #[serde(default)]
    pub transcript: String,
    #[serde(default)]
    pub transcript_path: Option<String>,
    /// Draft/hook language: fa | en | auto (script-detected).
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default)]
    pub font_path: Option<String>,
    /// Canvas for source-less safe-zone (0 = 1080x1920).
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// Safe-zone still time / thumbnail base time ms.
    #[serde(default)]
    pub at_ms: u64,
}
fn default_platform() -> String { "tiktok".into() }
fn default_style() -> String { "hormozi".into() }
fn default_template() -> String { "question".into() }
fn default_color() -> String { "FFE600".into() }
fn default_lang() -> String { "auto".into() }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

impl Default for SocialRequest {
    fn default() -> Self {
        Self {
            action: String::new(),
            source: None,
            output: String::new(),
            platform: default_platform(),
            style: default_style(),
            srt_path: None,
            cues: Vec::new(),
            words: Vec::new(),
            text: String::new(),
            template: default_template(),
            duration_ms: 0,
            color: default_color(),
            bar_height: 0,
            variants: 0,
            transcript: String::new(),
            transcript_path: None,
            language: default_lang(),
            font_path: None,
            width: 0,
            height: 0,
            at_ms: 0,
        }
    }
}

/// One platform-UI danger rectangle, fractions of frame size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SafeZone {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Approximate UI-chrome zones per platform (fractions).
/// Platforms move their UI; these are the commonly documented
/// keep-clear areas, labelled approximate in every result.
pub fn safe_zones(platform: &str) -> Result<Vec<SafeZone>> {
    let z = |name: &str, x: f64, y: f64, w: f64, h: f64| SafeZone {
        name: name.into(), x, y, w, h,
    };
    match platform {
        "tiktok" => Ok(vec![
            z("top-bar", 0.0, 0.0, 1.0, 0.12),
            z("caption-cta", 0.0, 0.78, 0.84, 0.22),
            z("right-rail", 0.86, 0.42, 0.14, 0.43),
        ]),
        "reels" => Ok(vec![
            z("top-bar", 0.0, 0.0, 1.0, 0.10),
            z("caption-cta", 0.0, 0.75, 0.84, 0.25),
            z("right-rail", 0.87, 0.45, 0.13, 0.40),
        ]),
        "shorts" => Ok(vec![
            z("top-bar", 0.0, 0.0, 1.0, 0.08),
            z("caption-cta", 0.0, 0.80, 0.84, 0.20),
            z("right-rail", 0.88, 0.48, 0.12, 0.37),
        ]),
        other => Err(inp(format!(
            "social: unknown platform {other:?} (tiktok | reels | shorts)"
        ))),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SocialResult {
    pub action: String,
    pub output: String,
    pub outputs: Vec<String>,
    pub width: u32,
    pub height: u32,
    pub planned_ms: u64,
    pub measured_ms: Option<u64>,
    pub verified: bool,
    pub zones: Vec<SafeZone>,
    /// Loop detection: best loop-back time + similarity 0..1.
    pub loop_at_ms: Option<u64>,
    pub loop_similarity: Option<f64>,
    /// Draft output (deterministic keywords, not AI).
    pub titles: Vec<String>,
    pub hashtags: Vec<String>,
    pub description: String,
    pub keywords: Vec<String>,
    pub renderer: String,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------- helpers

fn hex_color(v: &str, what: &str) -> Result<String> {
    let raw = v.trim().trim_start_matches('#');
    if raw.len() != 6 || !raw.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(inp(format!("{what}: color {v:?} is not RRGGBB hex")));
    }
    Ok(raw.to_ascii_uppercase())
}

fn run_ffmpeg(args: &[String], what: &str) -> Result<()> {
    let (code, _out, stderr) = run_with_timeout("ffmpeg", args, None, 0, None)?;
    if code != 0 {
        let tail: String = stderr.chars().rev().take(700).collect::<String>()
            .chars().rev().collect();
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg {what} exit {code}: {tail}"
        )));
    }
    Ok(())
}

fn probe(path: &Path) -> Result<(u64, u32, u32)> {
    let report = crate::probe_sync(&path.to_path_buf())
        .map_err(|e| DriverError::FfmpegError(format!("probe {}: {e}", path.display())))?;
    let (w, h) = (report.width.unwrap_or(0), report.height.unwrap_or(0));
    if w == 0 || h == 0 {
        return Err(inp(format!("{}: no video stream with dimensions", path.display())));
    }
    Ok((((report.duration_s.max(0.0)) * 1000.0).round() as u64, w, h))
}

fn source_path(req: &SocialRequest) -> Result<PathBuf> {
    let src = req.source.as_deref().filter(|v| !v.trim().is_empty())
        .ok_or_else(|| inp(format!("social {}: source is required", req.action)))?;
    let p = PathBuf::from(src);
    if !p.is_file() {
        return Err(inp(format!("social: source not found: {src}")));
    }
    Ok(p)
}

fn output_path(req: &SocialRequest) -> Result<PathBuf> {
    if req.output.trim().is_empty() {
        return Err(inp(format!("social {}: output is required", req.action)));
    }
    Ok(PathBuf::from(&req.output))
}

/// Re-encode source with a video filter chain, audio copied
/// when present (stream copy keeps loudness untouched).
fn filter_video(src: &Path, out: &Path, vf: &str, what: &str) -> Result<(u64, u32, u32)> {
    check_input_output(src, out)?;
    let mut args = vec![
        s("-y"), s("-v"), s("error"), s("-i"), src.to_string_lossy().into_owned(),
        s("-vf"), vf.to_string(),
        s("-c:v"), s("libx264"), s("-preset"), s("veryfast"), s("-crf"), s("18"),
        s("-pix_fmt"), s("yuv420p"),
    ];
    if has_audio(src) {
        args.extend([s("-c:a"), s("copy")]);
    } else {
        args.push(s("-an"));
    }
    args.push(out.to_string_lossy().into_owned());
    run_ffmpeg(&args, what)?;
    probe(out)
}

fn font_arg(req: &SocialRequest) -> Result<String> {
    match &req.font_path {
        None => Ok(String::new()),
        Some(fp) => {
            if !Path::new(fp).is_file() {
                return Err(inp(format!("social: font not found: {fp}")));
            }
            Ok(format!("fontfile='{}':", esc_filter_path(Path::new(fp))))
        }
    }
}

/// Write text to a temp file beside the output for drawtext
/// textfile= (no escaping of caller text ever reaches the
/// filter graph). Returns the path; caller removes it.
fn text_file(out: &Path, tag: &str, text: &str) -> Result<PathBuf> {
    let dir = out.parent().filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let tf = dir.join(format!(".ali-social-{tag}-{}.txt", std::process::id()));
    std::fs::write(&tf, text)
        .map_err(|e| inp(format!("social: textfile {}: {e}", tf.display())))?;
    Ok(tf)
}

fn wrap_text(text: &str, max_chars: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > max_chars {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        text.trim().to_string()
    } else {
        lines.join("\n")
    }
}

pub fn detect_language(text: &str, requested: &str) -> &'static str {
    match requested {
        "fa" => "fa",
        "en" => "en",
        _ => {
            let fa = text.chars().filter(|c| ('\u{0600}'..='\u{06FF}').contains(c)).count();
            let latin = text.chars().filter(|c| c.is_ascii_alphabetic()).count();
            if fa > latin { "fa" } else { "en" }
        }
    }
}

/// Hook template rendering (pure). Caller text is inserted
/// verbatim; templates only add the frame words.
pub fn hook_text(template: &str, text: &str, lang: &str) -> Result<String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(inp("social hook: text is required"));
    }
    let fa = lang == "fa";
    Ok(match (template, fa) {
        ("plain", _) => t.to_string(),
        ("question", true) => format!("{t}?"),
        ("question", false) => format!("{t}?"),
        ("number", true) => format!("3 things about {t}"),
        ("number", false) => format!("3 things about {t}"),
        ("warning", true) => format!("Stop doing this: {t}"),
        ("warning", false) => format!("Stop doing this: {t}"),
        ("curiosity", true) => format!("Nobody tells you this: {t}"),
        ("curiosity", false) => format!("Nobody tells you this: {t}"),
        ("pov", true) => format!("POV: {t}"),
        ("pov", false) => format!("POV: {t}"),
        ("mistake", true) => format!("The biggest mistake in {t}"),
        ("mistake", false) => format!("The biggest mistake in {t}"),
        ("before-after", true) => format!("Before / after: {t}"),
        ("before-after", false) => format!("Before / after: {t}"),
        (other, _) => return Err(inp(format!(
            "social hook: unknown template {other:?} (question | number | warning | curiosity | pov | mistake | before-after | plain)"
        ))),
    })
}

// ---------------------------------------------------------------- captions

fn ass_time(ms: u64) -> String {
    let (h, m, s, cs) = (ms / 3_600_000, (ms / 60_000) % 60, (ms / 1000) % 60, (ms % 1000) / 10);
    format!("{h}:{m:02}:{s:02}.{cs:02}")
}
fn ass_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('{', "\\{").replace('}', "\\}")
        .replace('\n', "\\N")
}
fn ass_color(rrggbb: &str, alpha: u8) -> String {
    format!("&H{alpha:02X}{}{}{}", &rrggbb[4..6], &rrggbb[2..4], &rrggbb[0..2])
}

/// Words for one cue: caller timings inside the cue when
/// present, else the cue span split evenly (labelled by the
/// caller via the returned flag).
fn cue_words(cue: &SocialCue, words: &[SocialWord]) -> (Vec<SocialWord>, bool) {
    let inside: Vec<SocialWord> = words.iter()
        .filter(|w| w.start_ms >= cue.start_ms && w.end_ms <= cue.end_ms
            && w.end_ms > w.start_ms)
        .cloned().collect();
    if !inside.is_empty() {
        return (inside, false);
    }
    let parts: Vec<&str> = cue.text.split_whitespace().collect();
    if parts.is_empty() {
        return (Vec::new(), true);
    }
    let span = cue.end_ms.saturating_sub(cue.start_ms).max(1);
    let n = parts.len() as u64;
    (parts.iter().enumerate().map(|(i, w)| SocialWord {
        start_ms: cue.start_ms + span * i as u64 / n,
        end_ms: cue.start_ms + span * (i as u64 + 1) / n,
        text: w.to_string(),
    }).collect(), true)
}

/// ASS document for the social caption style pack. Pure.
/// hormozi: huge bold uppercase, one word at a time popping
/// centre-low. karaoke: line with \kf fill. minimal: small
/// boxed bottom. bold: large bold bottom outline.
pub fn captions_ass(
    cues: &[SocialCue],
    words: &[SocialWord],
    style: &str,
    play_w: u32,
    play_h: u32,
    accent_rrggbb: &str,
) -> Result<(String, bool)> {
    // (font_size, bold, border_style, outline, shadow, alignment, margin_v)
    let (size, bold, border, outline, shadow, align, margin_v) = match style {
        "hormozi" => ((play_h / 16).clamp(40, 110), 1, 1, 6, 2, 2, play_h * 22 / 100),
        "karaoke" => ((play_h / 24).clamp(32, 80), 1, 1, 4, 1, 2, play_h * 14 / 100),
        "minimal" => ((play_h / 42).clamp(20, 44), 0, 3, 5, 0, 2, play_h * 6 / 100),
        "bold" => ((play_h / 22).clamp(36, 90), 1, 1, 5, 2, 2, play_h * 12 / 100),
        other => return Err(inp(format!(
            "social captions: unknown style {other:?} (hormozi | karaoke | minimal | bold)"
        ))),
    };
    let primary = if style == "karaoke" {
        ass_color(accent_rrggbb, 0)
    } else {
        ass_color("FFFFFF", 0)
    };
    let secondary = ass_color("FFFFFF", 0);
    let back_alpha = if style == "minimal" { 0x55 } else { 0x80 };
    let mut out = format!(
        "[Script Info]\nTitle: Ali Studio social captions\nScriptType: v4.00+\nPlayResX: {play_w}\nPlayResY: {play_h}\nWrapStyle: 0\n\n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,Arial,{size},{primary},{secondary},{},{},{bold},0,0,0,100,100,0,0,{border},{outline},{shadow},{align},40,40,{margin_v},1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        ass_color("000000", 0),
        ass_color("000000", back_alpha),
    );
    let mut even_split = false;
    for cue in cues {
        if cue.end_ms <= cue.start_ms || cue.text.trim().is_empty() {
            return Err(inp(format!(
                "social captions: bad cue {}..{} {:?}", cue.start_ms, cue.end_ms, cue.text
            )));
        }
        match style {
            "hormozi" => {
                let (ws, even) = cue_words(cue, words);
                even_split |= even;
                for w in &ws {
                    let text = ass_escape(&w.text.trim().to_uppercase());
                    out.push_str(&format!(
                        "Dialogue: 0,{},{},Default,,0,0,0,,{{\\fscx130\\fscy130\\t(0,90,\\fscx100\\fscy100)}}{text}\n",
                        ass_time(w.start_ms), ass_time(w.end_ms)));
                }
            }
            "karaoke" => {
                let (ws, even) = cue_words(cue, words);
                even_split |= even;
                let text: String = ws.iter().map(|w| {
                    let cs = ((w.end_ms - w.start_ms) / 10).max(1);
                    format!("{{\\kf{cs}}}{} ", ass_escape(w.text.trim()))
                }).collect::<String>().trim_end().to_string();
                out.push_str(&format!(
                    "Dialogue: 0,{},{},Default,,0,0,0,,{text}\n",
                    ass_time(cue.start_ms), ass_time(cue.end_ms)));
            }
            _ => {
                let text = if style == "bold" {
                    ass_escape(&cue.text.trim().to_uppercase())
                } else {
                    ass_escape(cue.text.trim())
                };
                out.push_str(&format!(
                    "Dialogue: 0,{},{},Default,,0,0,0,,{text}\n",
                    ass_time(cue.start_ms), ass_time(cue.end_ms)));
            }
        }
    }
    Ok((out, even_split))
}

// ---------------------------------------------------------------- draft

const STOP_EN: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "if", "then", "so", "to", "of", "in",
    "on", "at", "for", "with", "is", "are", "was", "were", "be", "been", "it",
    "this", "that", "i", "you", "we", "they", "he", "she", "my", "your", "our",
    "me", "him", "her", "us", "them", "as", "by", "from", "not", "no", "yes",
    "do", "does", "did", "have", "has", "had", "will", "would", "can", "could",
    "just", "very", "really", "about", "into", "over", "after", "before",
    "when", "what", "how", "why", "all", "one", "two", "get", "got", "like",
];
/// Transliterated stopwords only (English-only shipped product: no
/// Arabic-script word list is compiled in). Caller transcripts in
/// Arabic script still tokenise and rank by frequency.
const STOP_FA: &[&str] = &[
    "va", "dar", "be", "az", "ke", "in", "ra", "ba", "ast", "baraye", "an", "yek",
    "mi", "shavad", "shod", "ha", "haye", "ham", "ta", "bar", "bi", "na", "agar", "ama",
    "ya", "che", "chon", "pas", "pish", "roye", "zir", "beyn", "man", "to", "oo", "ma",
    "shoma", "anha", "inha", "bood", "bashad", "darad", "daram", "dari", "darim",
    "kard", "konam", "koni", "konad", "konim", "kheyli", "hame", "har", "digar", "faghat",
];

/// Deterministic keyword extraction: tokenise, drop stopwords
/// and short tokens, rank by frequency then first occurrence.
/// NOT AI — a frequency counter, labelled everywhere.
pub fn extract_keywords(transcript: &str, lang: &str, max: usize) -> Vec<String> {
    let stop: &[&str] = if lang == "fa" { STOP_FA } else { STOP_EN };
    let mut counts: Vec<(String, usize, usize)> = Vec::new(); // word, count, first idx
    let mut idx = 0usize;
    for raw in transcript.split(|c: char| !c.is_alphanumeric()) {
        if raw.is_empty() {
            continue;
        }
        idx += 1;
        let w = raw.to_lowercase();
        if w.chars().count() < 3 || stop.contains(&w.as_str())
            || w.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        match counts.iter_mut().find(|(k, _, _)| *k == w) {
            Some(e) => e.1 += 1,
            None => counts.push((w, 1, idx)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    counts.into_iter().take(max).map(|(w, _, _)| w).collect()
}

fn first_sentence(transcript: &str) -> String {
    let t = transcript.trim().replace('\n', " ");
    let end = t.find(['.', '!', '?', '\u{61f}', '\u{6d4}'])
        .map(|i| i + t[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1))
        .unwrap_or(t.len());
    let s = t[..end].trim().to_string();
    if s.chars().count() > 90 {
        s.chars().take(87).collect::<String>() + "…"
    } else {
        s
    }
}

/// Title/hashtag/description draft from caller transcript.
/// Deterministic templates over extracted keywords — not AI.
pub fn draft_from_transcript(
    transcript: &str,
    lang: &str,
) -> (Vec<String>, Vec<String>, String, Vec<String>) {
    let keywords = extract_keywords(transcript, lang, 10);
    let fa = lang == "fa";
    let k = |i: usize| keywords.get(i).cloned().unwrap_or_default();
    let mut titles = Vec::new();
    let lead = first_sentence(transcript);
    if !lead.is_empty() {
        titles.push(lead.clone());
    }
    if keywords.len() >= 2 {
        titles.push(if fa {
            format!("{} & {} — what you need to know", cap(&k(0)), k(1))
        } else {
            format!("{} & {} — what you need to know", cap(&k(0)), k(1))
        });
    }
    if !keywords.is_empty() {
        titles.push(if fa {
            format!("The truth about {}", k(0))
        } else {
            format!("The truth about {}", k(0))
        });
    }
    let hashtags: Vec<String> = keywords.iter().take(8)
        .map(|w| format!("#{}", w.replace(' ', "_"))).collect();
    let description = {
        let mut d = lead;
        if !keywords.is_empty() {
            if !d.is_empty() {
                d.push_str("\n\n");
            }
            d.push_str(&hashtags.join(" "));
        }
        d
    };
    (titles, hashtags, description, keywords)
}

fn cap(w: &str) -> String {
    let mut c = w.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------- actions

fn base_result(req: &SocialRequest) -> SocialResult {
    SocialResult {
        action: req.action.clone(),
        output: req.output.clone(),
        renderer: "ffmpeg + native Rust (no weights)".into(),
        ..Default::default()
    }
}

fn act_safe_zone(req: &SocialRequest) -> Result<SocialResult> {
    let zones = safe_zones(&req.platform)?;
    let out = output_path(req)?;
    let mut notes = vec![format!(
        "safe zones are approximate {} UI areas (platforms move their UI)",
        req.platform
    )];
    // drawbox per zone: translucent red fill + border.
    let boxes = |w: u32, h: u32| -> String {
        // format=rgba first: drawbox alpha is silently opaque
        // on yuv420p (prep-lane measured).
        let mut parts = vec!["format=rgba".to_string()];
        parts.extend(zones.iter().map(|zn| {
            let (x, y) = ((zn.x * w as f64) as u32, (zn.y * h as f64) as u32);
            let (zw, zh) = ((zn.w * w as f64) as u32, (zn.h * h as f64) as u32);
            format!("drawbox=x={x}:y={y}:w={zw}:h={zh}:color=red@0.35:t=fill,\
                     drawbox=x={x}:y={y}:w={zw}:h={zh}:color=red@0.9:t=3")
        }));
        parts.join(",")
    };
    let is_image = out.extension().and_then(|e| e.to_str())
        .map(|e| ["png", "jpg", "jpeg", "webp"].contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false);
    let (planned, measured, w, h);
    match &req.source {
        Some(_) => {
            let src = source_path(req)?;
            let (dur, sw, sh) = probe(&src)?;
            if is_image {
                check_input_output(&src, &out)?;
                let at = if req.at_ms > 0 { req.at_ms } else { dur / 2 };
                run_ffmpeg(&[
                    s("-y"), s("-v"), s("error"),
                    s("-ss"), format!("{:.3}", at as f64 / 1000.0),
                    s("-i"), src.to_string_lossy().into_owned(),
                    s("-frames:v"), s("1"), s("-vf"), boxes(sw, sh),
                    out.to_string_lossy().into_owned(),
                ], "safe-zone still")?;
                planned = 0;
                measured = None;
                notes.push(format!("still frame at {at}ms with zones burned"));
            } else {
                let (m, _, _) = filter_video(&src, &out, &boxes(sw, sh), "safe-zone")?;
                planned = dur;
                measured = Some(m);
            }
            w = sw;
            h = sh;
        }
        None => {
            let (cw, ch) = (
                if req.width > 0 { req.width } else { 1080 },
                if req.height > 0 { req.height } else { 1920 },
            );
            if !(16..=7680).contains(&cw) || !(16..=7680).contains(&ch) {
                return Err(inp("social safe-zone: canvas must be 16..=7680"));
            }
            run_ffmpeg(&[
                s("-y"), s("-v"), s("error"),
                s("-f"), s("lavfi"), s("-i"),
                format!("color=c=0x202028:s={cw}x{ch}"),
                s("-frames:v"), s("1"), s("-vf"), boxes(cw, ch),
                out.to_string_lossy().into_owned(),
            ], "safe-zone canvas")?;
            planned = 0;
            measured = None;
            w = cw;
            h = ch;
            notes.push("blank canvas (no source) — zones only".into());
        }
    }
    let (_, ow, oh) = probe(&out)?;
    Ok(SocialResult {
        outputs: vec![req.output.clone()],
        width: ow, height: oh,
        planned_ms: planned, measured_ms: measured,
        verified: ow == w && oh == h,
        zones, notes,
        ..base_result(req)
    })
}

fn load_cues(req: &SocialRequest) -> Result<Vec<SocialCue>> {
    if !req.cues.is_empty() {
        return Ok(req.cues.clone());
    }
    match &req.srt_path {
        Some(p) => Ok(load_srt(p)?.into_iter().map(|c| SocialCue {
            start_ms: c.start_ms, end_ms: c.end_ms, text: c.text,
        }).collect()),
        None => Err(inp("social captions: srt_path or cues are required")),
    }
}

fn act_captions(req: &SocialRequest) -> Result<SocialResult> {
    let src = source_path(req)?;
    let out = output_path(req)?;
    let accent = hex_color(&req.color, "social captions color")?;
    let cues = load_cues(req)?;
    let (dur, w, h) = probe(&src)?;
    let (ass, even_split) = captions_ass(&cues, &req.words, &req.style, w, h, &accent)?;
    let mut notes = vec![format!("caption style pack: {}", req.style)];
    if even_split && matches!(req.style.as_str(), "hormozi" | "karaoke") {
        notes.push("no caller word timings — cue spans split evenly over words (labelled, not measured)".into());
    }
    let ass_path = text_file(&out, "captions", &ass)?
        .with_extension("ass");
    std::fs::write(&ass_path, &ass)
        .map_err(|e| inp(format!("social captions: ass file: {e}")))?;
    let fontdir = match &req.font_path {
        Some(fp) => {
            if !Path::new(fp).is_file() {
                return Err(inp(format!("social: font not found: {fp}")));
            }
            Path::new(fp).parent()
                .map(|d| format!(":fontsdir='{}'", esc_filter_path(d)))
                .unwrap_or_default()
        }
        None => String::new(),
    };
    let vf = format!("subtitles='{}'{fontdir}", esc_filter_path(&ass_path));
    let result = filter_video(&src, &out, &vf, "social captions");
    let _ = std::fs::remove_file(&ass_path);
    let (measured, ow, oh) = match result {
        Ok(v) => {
            notes.push("burned via libass ASS subtitles filter".into());
            v
        }
        Err(e) => {
            // drawtext fallback: same cues, plain boxed lines.
            notes.push(format!(
                "libass subtitles filter failed ({e}) — drawtext fallback, style approximated"
            ));
            let font = font_arg(req)?;
            let size = (h / 28).clamp(24, 64);
            let mut parts = Vec::new();
            let mut files = Vec::new();
            for (i, cue) in cues.iter().enumerate() {
                let tf = text_file(&out, &format!("cap{i}"), &wrap_text(&cue.text, 34))?;
                parts.push(format!(
                    "drawtext=textfile='{}':expansion=none:{font}fontcolor=white:fontsize={size}:box=1:boxcolor=black@0.55:boxborderw=10:x=(w-text_w)/2:y=h-text_h-{}:enable='between(t,{:.3},{:.3})'",
                    esc_filter_path(&tf), h / 8,
                    cue.start_ms as f64 / 1000.0, cue.end_ms as f64 / 1000.0));
                files.push(tf);
            }
            let r = filter_video(&src, &out, &parts.join(","), "social captions fallback");
            for f in files {
                let _ = std::fs::remove_file(f);
            }
            r?
        }
    };
    Ok(SocialResult {
        outputs: vec![req.output.clone()],
        width: ow, height: oh,
        planned_ms: dur, measured_ms: Some(measured),
        verified: ow == w && oh == h,
        notes,
        ..base_result(req)
    })
}

fn act_hook(req: &SocialRequest) -> Result<SocialResult> {
    let src = source_path(req)?;
    let out = output_path(req)?;
    let color = hex_color(&req.color, "social hook color")?;
    let lang = detect_language(&req.text, &req.language);
    let headline = hook_text(&req.template, &req.text, lang)?;
    let (dur, w, h) = probe(&src)?;
    let show_ms = if req.duration_ms > 0 { req.duration_ms } else { 3000 }
        .min(dur.max(1));
    let font = font_arg(req)?;
    let size = (w / 16).clamp(28, 96);
    let tf = text_file(&out, "hook", &wrap_text(&headline, 26))?;
    // Pop-in: alpha fades in over 150ms, box behind text.
    let vf = format!(
        "drawtext=textfile='{}':expansion=none:{font}fontcolor=0x{color}:fontsize={size}:box=1:boxcolor=black@0.60:boxborderw=16:x=(w-text_w)/2:y=h*0.14:alpha='min(1,t/0.15)':enable='lt(t,{:.3})'",
        esc_filter_path(&tf), show_ms as f64 / 1000.0);
    let r = filter_video(&src, &out, &vf, "social hook");
    let _ = std::fs::remove_file(&tf);
    let (measured, ow, oh) = r?;
    Ok(SocialResult {
        outputs: vec![req.output.clone()],
        width: ow, height: oh,
        planned_ms: dur, measured_ms: Some(measured),
        verified: ow == w && oh == h,
        notes: vec![
            format!("hook template {} ({lang}): {headline:?}", req.template),
            format!("shown for first {show_ms}ms"),
        ],
        ..base_result(req)
    })
}

fn act_progress(req: &SocialRequest) -> Result<SocialResult> {
    let src = source_path(req)?;
    let out = output_path(req)?;
    let color = hex_color(&req.color, "social progress color")?;
    let (dur, w, h) = probe(&src)?;
    if dur == 0 {
        return Err(DriverError::NotMeasured(
            "social progress-bar: source duration not measured".into()));
    }
    let bh = if req.bar_height > 0 { req.bar_height } else { 8 }.clamp(2, 64);
    let dur_s = dur as f64 / 1000.0;
    // drawbox geometry is config-time only and its `t` is the
    // thickness, not time (prep-lane disproof). Working recipe:
    // a lavfi colour bar scaled with eval=frame (scale `t` IS
    // the timestamp) overlaid on a dim track; format=rgba so
    // the track alpha blends.
    check_input_output(&src, &out)?;
    let fc = format!(
        "[0:v]format=rgba,drawbox=x=0:y=ih-{bh}:w=iw:h={bh}:color=white@0.25:t=fill[bg];\
         [1:v]scale=w='max(2,{w}*min(t/{dur_s:.3},1))':h={bh}:eval=frame[bar];\
         [bg][bar]overlay=0:H-{bh},format=yuv420p[v]"
    );
    let mut args = vec![
        s("-y"), s("-v"), s("error"),
        s("-i"), src.to_string_lossy().into_owned(),
        s("-f"), s("lavfi"), s("-i"),
        format!("color=c=0x{color}:s={w}x{bh}:rate=30:duration={dur_s:.3}"),
        s("-filter_complex"), fc,
        s("-map"), s("[v]"),
        s("-c:v"), s("libx264"), s("-preset"), s("veryfast"), s("-crf"), s("18"),
        s("-pix_fmt"), s("yuv420p"),
    ];
    if has_audio(&src) {
        args.extend([s("-map"), s("0:a"), s("-c:a"), s("copy")]);
    } else {
        args.push(s("-an"));
    }
    args.push(out.to_string_lossy().into_owned());
    run_ffmpeg(&args, "social progress-bar")?;
    let (measured, ow, oh) = probe(&out)?;
    Ok(SocialResult {
        outputs: vec![req.output.clone()],
        width: ow, height: oh,
        planned_ms: dur, measured_ms: Some(measured),
        verified: ow == w && oh == h,
        notes: vec![format!("progress bar {bh}px, colour {color}, width = t/{dur_s:.2}s")],
        ..base_result(req)
    })
}

/// Loop-point search (pure over hashes): candidate times with
/// their dHash vs the first-frame hash; returns
/// (best_ms, similarity 0..1, last_frame_similarity).
pub fn best_loop_point(
    first: u64,
    candidates: &[(u64, u64)],
) -> Option<(u64, f64, f64)> {
    if candidates.is_empty() {
        return None;
    }
    let sim = |hash: u64| 1.0 - crate::smart_local::hamming(first, hash) as f64 / 64.0;
    let (best_ms, best_sim) = candidates.iter()
        .map(|(t, hash)| (*t, sim(*hash)))
        .fold((0u64, -1.0f64), |acc, cur| if cur.1 > acc.1 { cur } else { acc });
    let last_sim = sim(candidates.last().unwrap().1);
    Some((best_ms, best_sim, last_sim))
}

fn act_loop(req: &SocialRequest) -> Result<SocialResult> {
    let src = source_path(req)?;
    let (dur, w, h) = probe(&src)?;
    if dur < 1000 {
        return Err(inp("social loop-detect: source shorter than 1s"));
    }
    let first = crate::smart_local::frame_dhash(&src, 0)?;
    // Candidates: every 250ms over the last 50% + final frame.
    let mut times: Vec<u64> = Vec::new();
    let mut t = dur / 2;
    while t < dur.saturating_sub(120) {
        times.push(t);
        t += 250;
    }
    times.push(dur.saturating_sub(120));
    times.dedup();
    let mut candidates = Vec::new();
    for t in times {
        candidates.push((t, crate::smart_local::frame_dhash(&src, t)?));
    }
    let (best_ms, best_sim, last_sim) = best_loop_point(first, &candidates)
        .ok_or_else(|| DriverError::NotMeasured("loop candidates empty".into()))?;
    let mut notes = vec![
        format!("dHash frame similarity vs first frame; last frame similarity {last_sim:.3}"),
        "coarse 9x8 hash — flat frames hash alike; judge the number, not a promise".into(),
    ];
    let mut outputs = Vec::new();
    let mut measured = None;
    if !req.output.trim().is_empty() {
        let out = output_path(req)?;
        check_input_output(&src, &out)?;
        if best_ms < 500 {
            return Err(inp(format!(
                "social loop-detect: best loop point {best_ms}ms too early to trim")));
        }
        let mut args = vec![
            s("-y"), s("-v"), s("error"), s("-i"), src.to_string_lossy().into_owned(),
            s("-t"), format!("{:.3}", best_ms as f64 / 1000.0),
            s("-c:v"), s("libx264"), s("-preset"), s("veryfast"), s("-crf"), s("18"),
            s("-pix_fmt"), s("yuv420p"),
        ];
        if has_audio(&src) {
            args.extend([s("-c:a"), s("aac"), s("-b:a"), s("160k")]);
        } else {
            args.push(s("-an"));
        }
        args.push(out.to_string_lossy().into_owned());
        run_ffmpeg(&args, "loop trim")?;
        let (m, _, _) = probe(&out)?;
        measured = Some(m);
        outputs.push(req.output.clone());
        notes.push(format!("trimmed copy written to loop point {best_ms}ms"));
    }
    Ok(SocialResult {
        outputs,
        width: w, height: h,
        planned_ms: dur, measured_ms: measured,
        verified: true,
        loop_at_ms: Some(best_ms),
        loop_similarity: Some((best_sim * 1000.0).round() / 1000.0),
        notes,
        ..base_result(req)
    })
}

fn act_thumbnails(req: &SocialRequest) -> Result<SocialResult> {
    let src = source_path(req)?;
    if req.output.trim().is_empty() {
        return Err(inp("social thumbnails: output prefix is required"));
    }
    let (dur, w, h) = probe(&src)?;
    let variants = if req.variants == 0 { 4 } else { req.variants }.clamp(2, 6);
    let color = hex_color(&req.color, "social thumbnails color")?;
    let font = font_arg(req)?;
    let headline = req.text.trim().to_string();
    // Variant recipes: (time fraction, grade filter, text y frac)
    let recipes: [(f64, &str, f64); 6] = [
        (0.15, "eq=saturation=1.25:contrast=1.08", 0.06),
        (0.40, "eq=saturation=1.45:contrast=1.15:brightness=0.03", 0.72),
        (0.65, "hue=h=18,eq=saturation=1.2", 0.06),
        (0.85, "eq=contrast=1.25:saturation=0.9", 0.72),
        (0.28, "eq=brightness=-0.04:saturation=1.6", 0.40),
        (0.52, "vignette=PI/4,eq=saturation=1.3", 0.40),
    ];
    let base = req.output.trim_end_matches(".png").to_string();
    let mut outputs = Vec::new();
    let mut files = Vec::new();
    for i in 0..variants as usize {
        let (frac, grade, y_frac) = recipes[i];
        let at_ms = if req.at_ms > 0 && i == 0 {
            req.at_ms.min(dur.saturating_sub(100))
        } else {
            ((dur as f64 * frac) as u64).min(dur.saturating_sub(100))
        };
        let out = PathBuf::from(format!("{base}-{}.png", (b'a' + i as u8) as char));
        check_input_output(&src, &out)?;
        let mut vf = grade.to_string();
        if !headline.is_empty() {
            let tf = text_file(&out, &format!("thumb{i}"), &wrap_text(&headline, 22))?;
            let size = (w / 14).clamp(30, 110);
            vf.push_str(&format!(
                ",drawtext=textfile='{}':expansion=none:{font}fontcolor=0x{color}:fontsize={size}:box=1:boxcolor=black@0.60:boxborderw=14:x=(w-text_w)/2:y=h*{y_frac:.2}",
                esc_filter_path(&tf)));
            files.push(tf);
        }
        let r = run_ffmpeg(&[
            s("-y"), s("-v"), s("error"),
            s("-ss"), format!("{:.3}", at_ms as f64 / 1000.0),
            s("-i"), src.to_string_lossy().into_owned(),
            s("-frames:v"), s("1"), s("-vf"), vf,
            out.to_string_lossy().into_owned(),
        ], "thumbnail variant");
        if let Err(e) = r {
            for f in files {
                let _ = std::fs::remove_file(f);
            }
            return Err(e);
        }
        let (_, ow, oh) = probe(&out)?;
        if ow != w || oh != h {
            return Err(DriverError::FfmpegError(format!(
                "thumbnail {} measured {ow}x{oh}, planned {w}x{h}", out.display())));
        }
        outputs.push(out.to_string_lossy().into_owned());
    }
    for f in files {
        let _ = std::fs::remove_file(f);
    }
    Ok(SocialResult {
        output: outputs.first().cloned().unwrap_or_default(),
        outputs,
        width: w, height: h,
        planned_ms: dur, measured_ms: None,
        verified: true,
        notes: vec![format!(
            "{variants} A/B variants: different frame times, colour grades{}",
            if headline.is_empty() { "" } else { ", headline positions" }
        )],
        ..base_result(req)
    })
}

fn act_draft(req: &SocialRequest) -> Result<SocialResult> {
    let transcript = if !req.transcript.trim().is_empty() {
        req.transcript.clone()
    } else if let Some(p) = &req.transcript_path {
        crate::driver_common::read_text_capped(
            Path::new(p), crate::driver_common::CAP_SUBTITLE, "transcript")?
    } else {
        return Err(inp("social draft: transcript or transcript_path is required"));
    };
    if transcript.trim().chars().count() < 10 {
        return Err(inp("social draft: transcript too short"));
    }
    let lang = detect_language(&transcript, &req.language);
    let (titles, hashtags, description, keywords) =
        draft_from_transcript(&transcript, lang);
    let mut outputs = Vec::new();
    if !req.output.trim().is_empty() {
        let out = output_path(req)?;
        let body = if req.output.ends_with(".json") {
            serde_json::to_string_pretty(&serde_json::json!({
                "titles": titles, "hashtags": hashtags,
                "description": description, "keywords": keywords,
                "language": lang,
                "method": "deterministic-keywords, not AI",
            })).unwrap_or_default()
        } else {
            format!(
                "Titles:\n{}\n\nDescription:\n{}\n\nHashtags:\n{}\n\n(method: deterministic-keywords, not AI)\n",
                titles.iter().map(|t| format!("- {t}")).collect::<Vec<_>>().join("\n"),
                description,
                hashtags.join(" "))
        };
        std::fs::write(&out, body)
            .map_err(|e| inp(format!("social draft: write {}: {e}", out.display())))?;
        outputs.push(req.output.clone());
    }
    Ok(SocialResult {
        outputs,
        verified: true,
        titles, hashtags, description, keywords,
        notes: vec![
            format!("language {lang}"),
            "deterministic keyword frequency + templates — not AI, edit before posting".into(),
        ],
        ..base_result(req)
    })
}

pub fn run_social(req: &SocialRequest) -> Result<SocialResult> {
    match req.action.as_str() {
        "safe-zone" => act_safe_zone(req),
        "captions" => act_captions(req),
        "hook" => act_hook(req),
        "progress-bar" => act_progress(req),
        "loop-detect" => act_loop(req),
        "thumbnails" => act_thumbnails(req),
        "draft" => act_draft(req),
        other => Err(inp(format!(
            "social: unknown action {other:?} (safe-zone | captions | hook | progress-bar | loop-detect | thumbnails | draft)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_zones_platforms_and_refusal() {
        for p in ["tiktok", "reels", "shorts"] {
            let zones = safe_zones(p).unwrap();
            assert_eq!(zones.len(), 3);
            for z in &zones {
                assert!(z.x >= 0.0 && z.y >= 0.0 && z.x + z.w <= 1.001 && z.y + z.h <= 1.001);
            }
        }
        assert!(safe_zones("myspace").is_err());
    }

    #[test]
    fn hook_templates_en_only() {
        assert_eq!(hook_text("question", "this trick", "fa").unwrap(), "this trick?");
        assert_eq!(hook_text("pov", "you edit daily", "en").unwrap(), "POV: you edit daily");
        assert!(hook_text("clickbait", "x", "en").is_err());
        assert!(hook_text("plain", "  ", "en").is_err());
        assert_eq!(detect_language("\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627} \u{627}\u{6cc}\u{646} \u{6cc}\u{6a9} \u{62a}\u{633}\u{62a} \u{627}\u{633}\u{62a}", "auto"), "fa");
        assert_eq!(detect_language("hello world this is a test", "auto"), "en");
    }

    #[test]
    fn captions_ass_styles() {
        let cues = vec![SocialCue {
            start_ms: 0, end_ms: 2000, text: "hello brave world".into(),
        }];
        let (ass, even) = captions_ass(&cues, &[], "hormozi", 1080, 1920, "FFE600").unwrap();
        assert!(even);
        assert_eq!(ass.matches("Dialogue:").count(), 3);
        assert!(ass.contains("HELLO"));
        let words = vec![SocialWord { start_ms: 0, end_ms: 500, text: "hello".into() }];
        let (ass, even) = captions_ass(&cues, &words, "karaoke", 1080, 1920, "FFE600").unwrap();
        assert!(!even);
        assert!(ass.contains("\\kf50"));
        for style in ["minimal", "bold"] {
            let (ass, _) = captions_ass(&cues, &[], style, 1080, 1920, "FFE600").unwrap();
            assert_eq!(ass.matches("Dialogue:").count(), 1);
        }
        assert!(captions_ass(&cues, &[], "fancy", 1080, 1920, "FFE600").is_err());
    }

    #[test]
    fn loop_point_pure() {
        let first = 0u64;
        let cands = vec![(2000, u64::MAX), (3000, 0b1111), (4000, 0)];
        let (ms, sim, last) = best_loop_point(first, &cands).unwrap();
        assert_eq!(ms, 4000);
        assert_eq!(sim, 1.0);
        assert_eq!(last, 1.0);
        assert!(best_loop_point(first, &[]).is_none());
    }

    #[test]
    fn draft_keywords_fa_en() {
        let (titles, tags, desc, kw) = draft_from_transcript(
            "Editing is fun. Editing video every day makes editing faster and video better.",
            "en");
        assert_eq!(kw[0], "editing");
        assert!(tags.contains(&"#editing".to_string()));
        assert!(!titles.is_empty() && desc.contains("#editing"));
        let (_, tags, _, kw) = draft_from_transcript(
            "\u{62a}\u{62f}\u{648}\u{6cc}\u{646} \u{648}\u{6cc}\u{62f}\u{6cc}\u{648} \u{62e}\u{6cc}\u{644}\u{6cc} \u{62e}\u{648}\u{628} \u{627}\u{633}\u{62a}. \u{62a}\u{62f}\u{648}\u{6cc}\u{646} \u{647}\u{631} \u{631}\u{648}\u{632} \u{648}\u{6cc}\u{62f}\u{6cc}\u{648} \u{631}\u{627} \u{628}\u{647}\u{62a}\u{631} \u{645}\u{6cc} \u{6a9}\u{646}\u{62f} \u{648} \u{62a}\u{62f}\u{648}\u{6cc}\u{646} \u{633}\u{631}\u{6cc}\u{639} \u{62a}\u{631} \u{645}\u{6cc} \u{634}\u{648}\u{62f}.",
            "fa");
        assert_eq!(kw[0], "\u{62a}\u{62f}\u{648}\u{6cc}\u{646}");
        assert!(tags.iter().any(|t| t.contains("\u{62a}\u{62f}\u{648}\u{6cc}\u{646}")));
    }

    #[test]
    fn wrap_and_color() {
        assert_eq!(wrap_text("one two three four", 7), "one two\nthree\nfour");
        assert_eq!(hex_color("#ffe600", "x").unwrap(), "FFE600");
        assert!(hex_color("red", "x").is_err());
    }
}
