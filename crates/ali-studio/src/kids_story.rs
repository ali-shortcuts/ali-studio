//! Multi-round-16 Round AU: kids story video, native Rust.
//! Caller page scenes (image or drawn card), caller narration
//! audio, word-by-word highlight from caller timings (evenly
//! estimated and labelled when timings are absent), and
//! synthesised sound effects at page turns. Narration is never
//! invented or transcribed; no weights.

use crate::audio_synth::{render_audio_synth, AudioSynthRequest};
use crate::frameio::decode_rgba_image;
use crate::presentation::{draw_wrapped, pad_audio};
use crate::raster::{check_canvas, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoryWord {
    pub word: String,
    /// Milliseconds from the start of the page.
    #[serde(default)]
    pub start_ms: u64,
    #[serde(default)]
    pub end_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoryPage {
    /// Caller page illustration; empty = drawn card.
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub title: String,
    /// Page text read aloud (caller).
    #[serde(default)]
    pub text: String,
    /// Caller word timings; empty = evenly estimated (labelled).
    #[serde(default)]
    pub words: Vec<StoryWord>,
    /// Synthesised effect at page start:
    /// pop|whoosh|click|riser|impact|notification|none
    #[serde(default)]
    pub sfx: String,
    /// Hold time (0 = share duration / 4000 ms).
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KidsStoryRequest {
    /// pages | narration | highlight | sfx | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pages: Vec<StoryPage>,
    /// Caller narration recording.
    #[serde(default)]
    pub narration_path: Option<String>,
    /// Background music (ducked under narration by gain).
    #[serde(default)]
    pub music_path: Option<String>,
    /// storybook | playful | bedtime
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for KidsStoryRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            pages: Vec::new(), narration_path: None, music_path: None,
            style: String::new(), width: 0, height: 0, duration_ms: 0, fps: 0,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KidsStoryResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub pages: u32,
    pub placeholder_pages: u32,
    pub words: u32,
    pub word_timings: String,
    pub sfx_events: u32,
    pub narration: bool,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], highlight: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "storybook" => Style { bg: [252, 244, 220, 255], panel: [255, 252, 244], ink: [52, 38, 28], accent: [220, 110, 50], highlight: [255, 214, 90] },
        "playful" => Style { bg: [226, 244, 255, 255], panel: [255, 255, 255], ink: [30, 44, 72], accent: [240, 90, 140], highlight: [160, 230, 255] },
        "bedtime" => Style { bg: [22, 26, 54, 255], panel: [34, 40, 76], ink: [238, 240, 255], accent: [250, 205, 90], highlight: [90, 80, 170] },
        other => return Err(inp(format!("unknown style {other:?} (storybook|playful|bedtime)"))),
    })
}

/// Word timings for a page: caller timings win; otherwise the
/// text words are spread evenly over the page (estimated).
pub fn page_words(page: &StoryPage, hold_ms: u64) -> (Vec<StoryWord>, bool) {
    if !page.words.is_empty() {
        let mut words = page.words.clone();
        for w in &mut words {
            if w.end_ms <= w.start_ms {
                w.end_ms = w.start_ms + 400;
            }
        }
        return (words, false);
    }
    let toks: Vec<&str> = page.text.split_whitespace().collect();
    if toks.is_empty() {
        return (Vec::new(), true);
    }
    let start = 500u64;
    let span = hold_ms.saturating_sub(1000).max(500);
    let each = span / toks.len() as u64;
    let words = toks
        .iter()
        .enumerate()
        .map(|(i, t)| StoryWord {
            word: t.to_string(),
            start_ms: start + i as u64 * each,
            end_ms: start + (i as u64 + 1) * each,
        })
        .collect();
    (words, true)
}

pub fn active_word(words: &[StoryWord], local_ms: u64) -> Option<usize> {
    words.iter().position(|w| local_ms >= w.start_ms && local_ms < w.end_ms)
}

fn page_spans(pages: &[StoryPage], duration_ms: u64) -> Vec<(u64, u64)> {
    let explicit: u64 = pages.iter().map(|p| p.hold_ms).sum();
    let open = pages.iter().filter(|p| p.hold_ms == 0).count() as u64;
    let each = if open == 0 {
        0
    } else if duration_ms > explicit {
        ((duration_ms - explicit) / open).max(1000)
    } else {
        4000
    };
    let mut spans = Vec::new();
    let mut t = 0u64;
    for p in pages {
        let hold = if p.hold_ms == 0 { each } else { p.hold_ms.max(800) };
        spans.push((t, t + hold));
        t += hold;
    }
    spans
}

/// Mix narration + music (gain-ducked) + page SFX into one
/// padded WAV. SFX are synthesised by the audio-synth module.
fn build_audio(
    req: &KidsStoryRequest,
    spans: &[(u64, u64)],
    duration_ms: u64,
) -> Result<(Option<PathBuf>, u32)> {
    let narration = req.narration_path.clone().filter(|s| !s.trim().is_empty());
    let music = req.music_path.clone().filter(|s| !s.trim().is_empty());
    for (label, p) in [("narration", &narration), ("music", &music)] {
        if let Some(p) = p {
            if !Path::new(p).exists() {
                return Err(inp(format!("{label} {p} not found")));
            }
        }
    }
    let tmp = std::env::temp_dir().join(format!("ali-studio-kids-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
    // Synthesise page SFX.
    let mut sfx_files: Vec<(PathBuf, u64)> = Vec::new();
    for (i, page) in req.pages.iter().enumerate() {
        let preset = page.sfx.trim().to_ascii_lowercase();
        if preset.is_empty() || preset == "none" {
            continue;
        }
        if !matches!(preset.as_str(), "pop" | "whoosh" | "click" | "riser" | "impact" | "notification") {
            return Err(inp(format!(
                "page {} unknown sfx {preset:?} (pop|whoosh|click|riser|impact|notification|none)",
                i + 1
            )));
        }
        let out = tmp.join(format!("sfx-{i}.wav"));
        let sreq: AudioSynthRequest = serde_json::from_value(serde_json::json!({
            "action": "sfx",
            "output": out.to_string_lossy(),
            "preset": preset,
            "seed": 100 + i as u64,
        }))
        .map_err(|e| inp(format!("sfx request: {e}")))?;
        render_audio_synth(&sreq)?;
        sfx_files.push((out, spans[i].0));
    }
    let sfx_count = sfx_files.len() as u32;
    if narration.is_none() && music.is_none() && sfx_files.is_empty() {
        return Ok((None, 0));
    }
    if narration.is_some() && music.is_none() && sfx_files.is_empty() {
        let src = PathBuf::from(narration.unwrap());
        return Ok((Some(pad_audio(&src, duration_ms, "kids")?), 0));
    }
    // General mix.
    let mut args: Vec<String> = vec!["-y".into(), "-v".into(), "error".into()];
    let mut labels: Vec<String> = Vec::new();
    let mut filters: Vec<String> = Vec::new();
    let mut input_idx = 0usize;
    if let Some(n) = &narration {
        args.extend(["-i".into(), n.clone()]);
        filters.push(format!("[{input_idx}:a]aresample=44100,volume=1.0[narr]"));
        labels.push("[narr]".into());
        input_idx += 1;
    }
    if let Some(m) = &music {
        args.extend(["-stream_loop".into(), "-1".into(), "-i".into(), m.clone()]);
        let gain = if narration.is_some() { 0.18 } else { 0.7 };
        filters.push(format!("[{input_idx}:a]aresample=44100,volume={gain}[mus]"));
        labels.push("[mus]".into());
        input_idx += 1;
    }
    for (j, (file, at_ms)) in sfx_files.iter().enumerate() {
        args.extend(["-i".into(), file.to_string_lossy().into_owned()]);
        filters.push(format!(
            "[{input_idx}:a]aresample=44100,adelay={at_ms}|{at_ms},volume=0.8[sfx{j}]"
        ));
        labels.push(format!("[sfx{j}]"));
        input_idx += 1;
    }
    let secs = duration_ms as f64 / 1000.0;
    filters.push(format!(
        "{}amix=inputs={}:normalize=0,apad,atrim=0:{secs:.3}[out]",
        labels.join(""),
        labels.len()
    ));
    let out = tmp.join("mixed.wav");
    args.extend([
        "-filter_complex".into(), filters.join(";"),
        "-map".into(), "[out]".into(),
        "-c:a".into(), "pcm_s16le".into(),
        out.to_string_lossy().into_owned(),
    ]);
    run_ffmpeg(&args, "kids story audio mix")?;
    Ok((Some(out), sfx_count))
}

pub fn run_kids_story(req: &KidsStoryRequest) -> Result<KidsStoryResult> {
    let action = req.action.as_str();
    if !matches!(action, "pages" | "narration" | "highlight" | "sfx" | "full") {
        return Err(inp(format!(
            "unknown kids-story action {action:?} (pages|narration|highlight|sfx|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("kids-story needs output"));
    }
    if req.pages.is_empty() {
        return Err(inp("kids-story needs pages[] (caller scenes/text)"));
    }
    if req.pages.len() > 48 {
        return Err(inp("kids-story caps: pages 48"));
    }
    let style_name = if req.style.is_empty() { "storybook" } else { &req.style };
    let st = style_colors(style_name)?;
    for (i, p) in req.pages.iter().enumerate() {
        if p.image.trim().is_empty() && p.title.trim().is_empty() && p.text.trim().is_empty() {
            return Err(inp(format!("page {} has no image, title or text", i + 1)));
        }
        if p.words.len() > 200 {
            return Err(inp("kids-story caps: words 200 per page"));
        }
    }
    let has_narration = req.narration_path.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    if action == "narration" && !has_narration {
        return Err(inp("kids-story narration needs narration_path (caller recording)"));
    }
    let any_sfx = req.pages.iter().any(|p| {
        let s = p.sfx.trim();
        !s.is_empty() && !s.eq_ignore_ascii_case("none")
    });
    if action == "sfx" && !any_sfx {
        return Err(inp("kids-story sfx needs sfx presets on pages"));
    }
    let spans = page_spans(&req.pages, req.duration_ms);
    let total_ms = spans.last().map(|s| s.1).unwrap_or(0);
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        total_ms.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    let mut images: Vec<Option<Vec<u8>>> = Vec::new();
    let mut placeholders = 0u32;
    for (i, p) in req.pages.iter().enumerate() {
        if p.image.trim().is_empty() {
            placeholders += 1;
            images.push(None);
        } else {
            let path = Path::new(p.image.trim());
            if !path.exists() {
                return Err(inp(format!("page {} image {} not found", i + 1, p.image)));
            }
            images.push(Some(decode_rgba_image(path, w, h)?));
        }
    }
    let mut all_words: Vec<Vec<StoryWord>> = Vec::new();
    let mut estimated = false;
    let mut word_total = 0u32;
    for (i, p) in req.pages.iter().enumerate() {
        let (words, est) = page_words(p, spans[i].1 - spans[i].0);
        estimated |= est && !words.is_empty();
        word_total += words.len() as u32;
        all_words.push(words);
    }
    if action == "highlight" && word_total == 0 {
        return Err(inp("kids-story highlight needs page text or words[]"));
    }
    let (audio, sfx_events) = build_audio(req, &spans, duration_ms)?;

    let output = PathBuf::from(&req.output);
    let pages = req.pages.clone();
    let title = req.title.clone();
    let fa = req.fa_digits;
    let num = move |n: u64| -> String {
        let s = n.to_string();
        if fa { crate::dataviz::fa_digits(&s) } else { s }
    };
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        let idx = spans.iter().position(|&(a, b)| ms >= a && ms < b)
            .unwrap_or(spans.len() - 1);
        let (s0, _s1) = spans[idx];
        let local = ms - s0;
        let page = &pages[idx];
        // Illustration area (top ~68%).
        let art_h = fh * 0.68;
        let zoom = 1.0 + 0.05 * (local as f64 / (spans[idx].1 - s0).max(1) as f64);
        if let Some(img) = &images[idx] {
            cv.blit_rgba(img, w, h, 0.0, 0.0, fw, art_h, "cover", zoom, 0.0, 0.0, 1.0);
        } else {
            // Drawn storybook card: sun, hills, stars — labelled
            // placeholder art, never claimed as illustration.
            let seed = idx as f32;
            cv.disc(fw * (0.78 - 0.04 * seed % 0.2), fh * 0.16, fh * 0.07, [250, 200, 80], 1.0);
            for k in 0..14 {
                let x = ((k * 197 + idx * 61) % 100) as f32 / 100.0 * fw;
                let y = ((k * 89 + idx * 37) % 40) as f32 / 100.0 * fh;
                cv.disc(x, y, 3.0, st.accent, 0.5);
            }
            cv.ellipse_ring(fw * 0.25, art_h + fh * 0.10, fw * 0.45, fh * 0.22, fh * 0.20, [120, 190, 110], 1.0);
            cv.ellipse_ring(fw * 0.80, art_h + fh * 0.12, fw * 0.42, fh * 0.20, fh * 0.18, [90, 170, 95], 1.0);
            if !page.title.trim().is_empty() {
                let ts = (fh * 0.08).clamp(28.0, 84.0);
                draw_wrapped(&mut cv, &page.title, fw / 2.0, fh * 0.34, ts, fw * 0.84, st.ink);
            }
        }
        if images[idx].is_some() && !page.title.trim().is_empty() {
            let ts = (fh * 0.055).clamp(22.0, 58.0);
            cv.rounded_rect(fw * 0.05, fh * 0.04, fw * 0.95, fh * 0.04 + ts * 1.7, 16.0, [0, 0, 0], 0.4);
            cv.text(&page.title, fw / 2.0, fh * 0.04 + ts * 0.85, ts, [255, 255, 255]);
        }
        // Page-turn wipe at the start of each page.
        if idx > 0 && local < 450 {
            let p = ease_out(local as f64 / 450.0) as f32;
            cv.rect(fw * p, 0.0, fw, art_h, [0, 0, 0], 0.18 * (1.0 - p));
            cv.line(fw * p, 0.0, fw * p, art_h, 4.0, st.accent, 0.8);
        }
        // Text band with word highlight.
        cv.rounded_rect(fw * 0.04, art_h + fh * 0.02, fw * 0.96, fh * 0.94, 20.0, st.panel, 1.0);
        let words = &all_words[idx];
        let active = active_word(words, local);
        let size = (fh * 0.052).clamp(20.0, 56.0);
        if !words.is_empty() {
            // Lay words out left-to-right with wrapping; the
            // active word gets a highlight pill. (Persian text
            // is shaped by the canvas; order follows caller.)
            let max_w = fw * 0.86;
            let space = cv.text_width(" ", size).max(size * 0.3);
            let widths: Vec<f32> = words.iter().map(|wd| cv.text_width(&wd.word, size)).collect();
            let mut lines: Vec<Vec<usize>> = vec![Vec::new()];
            let mut line_w = 0.0f32;
            for (i, wd_w) in widths.iter().enumerate() {
                if line_w + wd_w > max_w && !lines.last().unwrap().is_empty() {
                    lines.push(Vec::new());
                    line_w = 0.0;
                }
                lines.last_mut().unwrap().push(i);
                line_w += wd_w + space;
            }
            let lh = size * 1.45;
            let total_h = lh * lines.len() as f32;
            let mut y = art_h + fh * 0.145 - total_h / 2.0 + lh / 2.0;
            for line in &lines {
                let lw: f32 = line.iter().map(|&i| widths[i] + space).sum::<f32>() - space;
                let mut x = fw / 2.0 - lw / 2.0;
                for &i in line {
                    let wd_w = widths[i];
                    if Some(i) == active {
                        cv.rounded_rect(x - 6.0, y - size * 0.72, x + wd_w + 6.0, y + size * 0.72, 10.0, st.highlight, 1.0);
                    }
                    let colour = if Some(i) == active { [30, 24, 16] } else { st.ink };
                    cv.text(&words[i].word, x + wd_w / 2.0, y, size, colour);
                    x += wd_w + space;
                }
                y += lh;
            }
        } else if !page.text.trim().is_empty() {
            draw_wrapped(&mut cv, &page.text, fw / 2.0, art_h + fh * 0.145, size, fw * 0.86, st.ink);
        }
        // Footer: story title + page counter + progress dots.
        let fs = (fh * 0.034).clamp(14.0, 36.0);
        if !title.trim().is_empty() {
            let tw = cv.text_width(&title, fs);
            cv.text(&title, fw * 0.04 + tw / 2.0, fh * 0.97, fs, st.accent);
        }
        let counter = format!("{} / {}", num(idx as u64 + 1), num(pages.len() as u64));
        cv.text(&counter, fw * 0.94, fh * 0.97, fs, st.ink);
        for i in 0..pages.len() {
            let x = fw / 2.0 + (i as f32 - (pages.len() - 1) as f32 / 2.0) * fh * 0.035;
            cv.disc(x, fh * 0.97, if i == idx { 7.0 } else { 4.0 }, st.accent, if i == idx { 1.0 } else { 0.4 });
        }
        cv.px
    })?;

    let info = probe_media(&output)?;
    let mut notes = vec![
        "caller pages/narration only, never invented or transcribed".into(),
        if estimated {
            "word timings evenly estimated from page text (labelled)".into()
        } else {
            "word timings caller-supplied".into()
        },
    ];
    if placeholders > 0 {
        notes.push(format!("{placeholders} page(s) had no image — drawn storybook card"));
    }
    if sfx_events > 0 {
        notes.push(format!("{sfx_events} synthesised SFX event(s) mixed at page starts"));
    }
    Ok(KidsStoryResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        pages: req.pages.len() as u32,
        placeholder_pages: placeholders,
        words: word_total,
        word_timings: if estimated { "estimated".into() } else { "caller".into() },
        sfx_events,
        narration: has_narration,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_estimate_highlight_and_refusals() {
        let page = StoryPage { text: "one two three four".into(), ..Default::default() };
        let (words, est) = page_words(&page, 5000);
        assert!(est);
        assert_eq!(words.len(), 4);
        assert_eq!(words[0].start_ms, 500);
        assert_eq!(active_word(&words, 600), Some(0));
        assert_eq!(active_word(&words, 100), None);
        let caller = StoryPage {
            words: vec![StoryWord { word: "hi".into(), start_ms: 100, end_ms: 0 }],
            ..Default::default()
        };
        let (words, est) = page_words(&caller, 4000);
        assert!(!est);
        assert_eq!(words[0].end_ms, 500);
        let bad = KidsStoryRequest { action: "narration".into(), output: "o.mp4".into(), pages: vec![page.clone()], ..Default::default() };
        assert!(run_kids_story(&bad).is_err());
        let bad = KidsStoryRequest { action: "sfx".into(), output: "o.mp4".into(), pages: vec![page], ..Default::default() };
        assert!(run_kids_story(&bad).is_err());
    }
}
