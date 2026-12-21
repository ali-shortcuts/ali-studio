//! Multi-round-16 Round AT: presentation video, native Rust.
//! Caller slide images (or PDF pages rendered with pdftoppm
//! when available), speaker picture-in-picture, pointer
//! annotations and chapter markers. Slides are never invented:
//! a slide without an image is a labelled drawn title/bullet
//! card. No weights.

use crate::frameio::{decode_clip, decode_rgba_image, ClipFrames};
use crate::meme::wrap_text;
use crate::raster::{check_canvas, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use crate::driver_common::DriverError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PointerEvent {
    /// Milliseconds from the start of this slide.
    #[serde(default)]
    pub at_ms: u64,
    /// Normalised slide coordinates 0..1.
    pub x: f64,
    pub y: f64,
    /// dot | ring | arrow | highlight
    #[serde(default)]
    pub kind: String,
    /// Highlight box size, normalised (highlight only).
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    /// How long the pointer stays (0 = 1600 ms).
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Slide {
    /// Caller slide image (png/jpg/webp) or a PDF file whose
    /// `pdf_page` is rendered. Empty = drawn title/bullet card.
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub pdf_page: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub bullets: Vec<String>,
    /// Chapter name starting at this slide (empty = none).
    #[serde(default)]
    pub chapter: String,
    /// Hold time (0 = share duration / 4000 ms default).
    #[serde(default)]
    pub hold_ms: u64,
    #[serde(default)]
    pub pointer: Vec<PointerEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresentationRequest {
    /// slides | speaker | pointer | chapters | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    /// Optional YouTube chapters text written alongside.
    #[serde(default)]
    pub chapters_output: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub slides: Vec<Slide>,
    /// Caller speaker camera clip for picture-in-picture.
    #[serde(default)]
    pub speaker_path: Option<String>,
    #[serde(default)]
    pub speaker_name: String,
    /// bottom-right | bottom-left | top-right | top-left
    #[serde(default)]
    pub pip_corner: String,
    /// PiP width as fraction of canvas (0 = 0.24).
    #[serde(default)]
    pub pip_frac: f64,
    /// corporate | dark | minimal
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
    pub audio_path: Option<String>,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for PresentationRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), chapters_output: None,
            title: String::new(), slides: Vec::new(), speaker_path: None,
            speaker_name: String::new(), pip_corner: String::new(), pip_frac: 0.0,
            style: String::new(), width: 0, height: 0, duration_ms: 0, fps: 0,
            audio_path: None, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChapterMark {
    pub title: String,
    pub start_ms: u64,
    pub slide: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PresentationResult {
    pub action: String,
    pub output: String,
    pub chapters_output: Option<String>,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub slides: u32,
    pub placeholder_slides: u32,
    pub pointer_events: u32,
    pub chapters: Vec<ChapterMark>,
    pub speaker: bool,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "corporate" => Style { bg: [244, 246, 250, 255], panel: [255, 255, 255], ink: [22, 30, 46], accent: [32, 96, 220] },
        "dark" => Style { bg: [16, 20, 32, 255], panel: [28, 36, 54], ink: [240, 244, 252], accent: [250, 190, 60] },
        "minimal" => Style { bg: [255, 255, 255, 255], panel: [242, 242, 244], ink: [24, 24, 28], accent: [200, 60, 60] },
        other => return Err(inp(format!("unknown style {other:?} (corporate|dark|minimal)"))),
    })
}

/// Slide spans: explicit hold_ms wins; the rest share the
/// remaining duration (or 4000 ms each when no duration given).
pub fn slide_spans(slides: &[Slide], duration_ms: u64) -> Vec<(u64, u64)> {
    let explicit: u64 = slides.iter().map(|s| s.hold_ms).sum();
    let open = slides.iter().filter(|s| s.hold_ms == 0).count() as u64;
    let each = if open == 0 {
        0
    } else if duration_ms > explicit {
        ((duration_ms - explicit) / open).max(800)
    } else {
        4000
    };
    let mut spans = Vec::new();
    let mut t = 0u64;
    for s in slides {
        let hold = if s.hold_ms == 0 { each } else { s.hold_ms.max(500) };
        spans.push((t, t + hold));
        t += hold;
    }
    spans
}

pub fn chapter_marks(slides: &[Slide], spans: &[(u64, u64)]) -> Vec<ChapterMark> {
    let mut marks: Vec<ChapterMark> = slides
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.chapter.trim().is_empty())
        .map(|(i, s)| ChapterMark {
            title: s.chapter.trim().to_string(),
            start_ms: spans.get(i).map(|sp| sp.0).unwrap_or(0),
            slide: i as u32 + 1,
        })
        .collect();
    if marks.first().map(|m| m.start_ms > 0).unwrap_or(false) {
        marks.insert(0, ChapterMark { title: "Intro".into(), start_ms: 0, slide: 1 });
    }
    marks
}

pub fn youtube_chapters(marks: &[ChapterMark]) -> String {
    marks
        .iter()
        .map(|m| {
            let s = m.start_ms / 1000;
            format!("{}:{:02} {}", s / 60, s % 60, m.title)
        })
        .collect::<Vec<_>>()
        .join("\n")
        + if marks.is_empty() { "" } else { "\n" }
}

/// Pad/trim caller audio to the timeline so encode_rgba's
/// -shortest cannot truncate the video. Shared by rounds
/// AT/AU/AV.
pub(crate) fn pad_audio(src: &Path, duration_ms: u64, tag: &str) -> Result<PathBuf> {
    let tmp = std::env::temp_dir().join(format!("ali-studio-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
    let out = tmp.join("audio-padded.wav");
    run_ffmpeg(
        &[
            "-y".into(), "-v".into(), "error".into(),
            "-i".into(), src.to_string_lossy().into_owned(),
            "-vn".into(), "-af".into(), "apad".into(),
            "-t".into(), format!("{:.3}", duration_ms as f64 / 1000.0),
            "-c:a".into(), "pcm_s16le".into(),
            out.to_string_lossy().into_owned(),
        ],
        "audio pad",
    )?;
    Ok(out)
}

pub(crate) fn draw_wrapped(cv: &mut Canvas, text: &str, cx: f32, cy: f32, size: f32, max_w: f32, color: [u8; 3]) {
    let lines = wrap_text(cv, text, size, max_w);
    let lh = size * 1.25;
    let start = cy - lh * (lines.len().saturating_sub(1)) as f32 / 2.0;
    for (i, line) in lines.iter().enumerate() {
        cv.text(line, cx, start + i as f32 * lh, size, color);
    }
}

fn load_slide_image(slide: &Slide, w: u32, h: u32, idx: usize) -> Result<Option<Vec<u8>>> {
    let img = slide.image.trim();
    if img.is_empty() {
        return Ok(None);
    }
    let path = Path::new(img);
    if !path.exists() {
        return Err(inp(format!("slide {} image {} not found", idx + 1, img)));
    }
    let is_pdf = img.to_ascii_lowercase().ends_with(".pdf");
    if is_pdf {
        // PDF page -> PNG via pdftoppm when available; named
        // refusal otherwise (export pages as images instead).
        let page = slide.pdf_page.max(1);
        let tmp = std::env::temp_dir().join(format!("ali-studio-pres-{}-{idx}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
        let prefix = tmp.join("page");
        let status = std::process::Command::new("pdftoppm")
            .args([
                "-png", "-r", "150",
                "-f", &page.to_string(), "-l", &page.to_string(),
                img, &prefix.to_string_lossy(),
            ])
            .status()
            .map_err(|e| DriverError::MissingTool(format!(
                "pdftoppm not available ({e}); export PDF pages as images for slides"
            )))?;
        if !status.success() {
            return Err(inp(format!("pdftoppm failed for slide {} page {page}", idx + 1)));
        }
        let mut pngs: Vec<PathBuf> = std::fs::read_dir(&tmp)
            .map_err(|e| inp(format!("read pdf tmp: {e}")))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|x| x == "png").unwrap_or(false))
            .collect();
        pngs.sort();
        let png = pngs.into_iter().next()
            .ok_or_else(|| inp(format!("pdftoppm produced no page for slide {}", idx + 1)))?;
        return Ok(Some(decode_rgba_image(&png, w, h)?));
    }
    Ok(Some(decode_rgba_image(path, w, h)?))
}

pub fn run_presentation(req: &PresentationRequest) -> Result<PresentationResult> {
    let action = req.action.as_str();
    if !matches!(action, "slides" | "speaker" | "pointer" | "chapters" | "full") {
        return Err(inp(format!(
            "unknown presentation action {action:?} (slides|speaker|pointer|chapters|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("presentation needs output"));
    }
    if req.slides.is_empty() {
        return Err(inp("presentation needs slides[] (caller images or title/bullets)"));
    }
    if req.slides.len() > 64 {
        return Err(inp("presentation caps: slides 64"));
    }
    let style_name = if req.style.is_empty() { "corporate" } else { &req.style };
    let st = style_colors(style_name)?;
    let corner = if req.pip_corner.is_empty() { "bottom-right" } else { &req.pip_corner };
    if !matches!(corner, "bottom-right" | "bottom-left" | "top-right" | "top-left") {
        return Err(inp(format!("unknown pip_corner {corner:?}")));
    }
    let pointer_total: usize = req.slides.iter().map(|s| s.pointer.len()).sum();
    for (i, s) in req.slides.iter().enumerate() {
        if s.image.trim().is_empty() && s.title.trim().is_empty() && s.bullets.is_empty() {
            return Err(inp(format!("slide {} has no image, title or bullets", i + 1)));
        }
        if s.bullets.len() > 12 || s.pointer.len() > 32 {
            return Err(inp("presentation caps: bullets 12, pointer 32 per slide"));
        }
        for p in &s.pointer {
            if !(0.0..=1.0).contains(&p.x) || !(0.0..=1.0).contains(&p.y) {
                return Err(inp(format!("slide {} pointer x/y outside 0..1", i + 1)));
            }
            let kind = if p.kind.is_empty() { "ring" } else { &p.kind };
            if !matches!(kind, "dot" | "ring" | "arrow" | "highlight") {
                return Err(inp(format!("unknown pointer kind {kind:?} (dot|ring|arrow|highlight)")));
            }
        }
    }
    let speaker_path = req.speaker_path.clone().filter(|s| !s.trim().is_empty());
    if action == "speaker" && speaker_path.is_none() {
        return Err(inp("presentation speaker needs speaker_path (caller camera clip)"));
    }
    if action == "pointer" && pointer_total == 0 {
        return Err(inp("presentation pointer needs pointer[] events on slides"));
    }
    let spans = slide_spans(&req.slides, req.duration_ms);
    let total_ms = spans.last().map(|s| s.1).unwrap_or(0);
    let marks = chapter_marks(&req.slides, &spans);
    if action == "chapters" && marks.is_empty() {
        return Err(inp("presentation chapters needs chapter names on slides"));
    }
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        total_ms.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    // Slide images decoded at canvas size (contain via blit).
    let mut images: Vec<Option<Vec<u8>>> = Vec::new();
    let mut placeholders = 0u32;
    for (i, s) in req.slides.iter().enumerate() {
        let img = load_slide_image(s, w, h, i)?;
        if img.is_none() { placeholders += 1; }
        images.push(img);
    }
    // Speaker PiP clip.
    let speaker: Option<ClipFrames> = match &speaker_path {
        Some(p) => {
            let path = Path::new(p);
            if !path.exists() {
                return Err(inp(format!("speaker {} not found", p)));
            }
            Some(decode_clip(path, 640, 640)?)
        }
        None => None,
    };
    let audio_src: Option<PathBuf> = match req.audio_path.clone().filter(|s| !s.trim().is_empty()) {
        Some(a) => {
            let p = PathBuf::from(&a);
            if !p.exists() { return Err(inp(format!("audio {a} not found"))); }
            Some(p)
        }
        None => match (&speaker_path, &speaker) {
            (Some(p), Some(c)) if c.has_audio => Some(PathBuf::from(p)),
            _ => None,
        },
    };
    let padded = match &audio_src {
        Some(src) => Some(pad_audio(src, duration_ms, "presentation")?),
        None => None,
    };

    let output = PathBuf::from(&req.output);
    let slides = req.slides.clone();
    let title = req.title.clone();
    let speaker_name = req.speaker_name.clone();
    let corner = corner.to_string();
    let pip_frac = if req.pip_frac <= 0.0 { 0.24 } else { req.pip_frac.clamp(0.1, 0.5) };
    let fa = req.fa_digits;
    let num = move |n: u64| -> String {
        let s = n.to_string();
        if fa { crate::dataviz::fa_digits(&s) } else { s }
    };
    let marks_draw = marks.clone();
    encode_rgba(&output, w, h, fps, frames, false, "", padded.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        let idx = spans.iter().position(|&(a, b)| ms >= a && ms < b)
            .unwrap_or(spans.len() - 1);
        let (s0, s1) = spans[idx];
        let local = ms - s0;
        let slide = &slides[idx];
        // Slide area leaves a footer for chapters/progress.
        let slide_h = fh * 0.92;
        let draw_slide = |cv: &mut Canvas, i: usize, alpha: f32| {
            let sl = &slides[i];
            if let Some(img) = &images[i] {
                cv.blit_rgba(img, w, h, 0.0, 0.0, fw, slide_h, "contain", 1.0, 0.0, 0.0, alpha);
            } else {
                cv.rounded_rect(fw * 0.05, fh * 0.06, fw * 0.95, slide_h - fh * 0.03, 20.0, st.panel, alpha);
                cv.rect(fw * 0.05, fh * 0.06, fw * 0.95, fh * 0.06 + 8.0, st.accent, alpha);
                let ts = (fh * 0.075).clamp(26.0, 78.0);
                if !sl.title.trim().is_empty() {
                    draw_wrapped(cv, &sl.title, fw / 2.0, fh * 0.20, ts, fw * 0.84, st.ink);
                }
                let bs = (fh * 0.048).clamp(18.0, 50.0);
                for (j, b) in sl.bullets.iter().enumerate() {
                    let appear = ease_out(((local as f64 - 400.0 - j as f64 * 350.0) / 400.0).clamp(0.0, 1.0)) as f32;
                    if appear <= 0.0 { continue; }
                    let y = fh * 0.34 + j as f32 * bs * 1.55;
                    if y > slide_h - bs { break; }
                    cv.disc(fw * 0.14, y, bs * 0.16, st.accent, appear * alpha);
                    let lines = wrap_text(cv, b, bs, fw * 0.68);
                    for (k, line) in lines.iter().take(2).enumerate() {
                        let tw = cv.text_width(line, bs);
                        cv.text(line, fw * 0.17 + tw / 2.0, y + k as f32 * bs * 1.2, bs, st.ink);
                    }
                }
            }
            // Title overlay on image slides.
            if images[i].is_some() && !sl.title.trim().is_empty() {
                let ts = (fh * 0.052).clamp(20.0, 54.0);
                cv.rounded_rect(fw * 0.04, fh * 0.04, fw * 0.96, fh * 0.04 + ts * 1.7, 14.0, [0, 0, 0], 0.45 * alpha);
                cv.text(&sl.title, fw / 2.0, fh * 0.04 + ts * 0.85, ts, [255, 255, 255]);
            }
        };
        // Crossfade from previous slide in first 300 ms.
        if idx > 0 && local < 300 {
            draw_slide(&mut cv, idx - 1, 1.0);
            draw_slide(&mut cv, idx, (local as f32 / 300.0).clamp(0.0, 1.0));
        } else {
            draw_slide(&mut cv, idx, 1.0);
        }
        // Pointer annotations.
        for p in &slide.pointer {
            let hold = if p.hold_ms == 0 { 1600 } else { p.hold_ms };
            if local < p.at_ms || local > p.at_ms + hold { continue; }
            let age = (local - p.at_ms) as f32;
            let fade = (age / 200.0).min(1.0) * (((p.at_ms + hold - local) as f32) / 300.0).min(1.0);
            let (px, py) = (p.x as f32 * fw, p.y as f32 * slide_h);
            let kind = if p.kind.is_empty() { "ring" } else { &p.kind };
            match kind {
                "dot" => {
                    cv.disc(px, py, fh * 0.016, [255, 60, 60], fade);
                    cv.ring(px, py, fh * 0.026, 3.0, [255, 255, 255], fade * 0.9);
                }
                "arrow" => {
                    let bob = (age / 180.0).sin() * fh * 0.008;
                    cv.arrow(px - fw * 0.07, py - fh * 0.09 + bob, px, py, 7.0, [255, 60, 60], fade);
                }
                "highlight" => {
                    let hw = (if p.w > 0.0 { p.w } else { 0.3 }) as f32 * fw;
                    let hh = (if p.h > 0.0 { p.h } else { 0.14 }) as f32 * slide_h;
                    cv.rounded_rect(px - hw / 2.0, py - hh / 2.0, px + hw / 2.0, py + hh / 2.0, 10.0, [255, 220, 60], 0.30 * fade);
                    cv.ring(px, py, hw.max(hh) * 0.55, 3.0, [255, 180, 40], 0.0);
                }
                _ => {
                    let pulse = 1.0 + 0.25 * (age / 260.0).sin();
                    cv.ring(px, py, fh * 0.045 * pulse, 6.0, [255, 60, 60], fade);
                    cv.disc(px, py, fh * 0.010, [255, 60, 60], fade);
                }
            }
        }
        // Speaker PiP.
        if let Some(clip) = &speaker {
            let pw = fw * pip_frac as f32;
            let ph = pw * clip.height as f32 / clip.width.max(1) as f32;
            let margin = fw * 0.025;
            let (x0, y0) = match corner.as_str() {
                "bottom-left" => (margin, slide_h - ph - margin),
                "top-right" => (fw - pw - margin, margin + fh * 0.06),
                "top-left" => (margin, margin + fh * 0.06),
                _ => (fw - pw - margin, slide_h - ph - margin),
            };
            let src_fps = if clip.fps > 0.0 { clip.fps } else { 30.0 };
            let fi = (((ms as f64 / 1000.0) * src_fps) as usize) % clip.frames.len().max(1);
            let base = Canvas::from_rgb(clip.width, clip.height, &clip.frames[fi.min(clip.frames.len() - 1)]);
            cv.rounded_rect(x0 - 4.0, y0 - 4.0, x0 + pw + 4.0, y0 + ph + 4.0, 14.0, st.accent, 1.0);
            cv.blit_rgba(&base.px, clip.width, clip.height, x0, y0, x0 + pw, y0 + ph, "cover", 1.0, 0.0, 0.0, 1.0);
            if !speaker_name.trim().is_empty() {
                let ns = (fh * 0.032).clamp(14.0, 34.0);
                cv.rounded_rect(x0, y0 + ph - ns * 1.5, x0 + pw, y0 + ph, 8.0, [0, 0, 0], 0.55);
                cv.text(&speaker_name, x0 + pw / 2.0, y0 + ph - ns * 0.75, ns, [255, 255, 255]);
            }
        }
        // Footer: deck title, chapter, slide counter, progress.
        cv.rect(0.0, slide_h, fw, fh, st.panel, 1.0);
        let fs = (fh * 0.034).clamp(14.0, 36.0);
        if !title.trim().is_empty() {
            let tw = cv.text_width(&title, fs);
            cv.text(&title, fw * 0.03 + tw / 2.0, slide_h + fh * 0.04, fs, st.ink);
        }
        let cur_chapter = marks_draw.iter().rev().find(|m| m.start_ms <= ms);
        if let Some(m) = cur_chapter {
            cv.text(&m.title, fw / 2.0, slide_h + fh * 0.04, fs, st.accent);
        }
        let counter = format!("{} / {}", num(idx as u64 + 1), num(slides.len() as u64));
        cv.text(&counter, fw * 0.95, slide_h + fh * 0.04, fs, st.ink);
        let prog = ms as f32 / duration_ms.max(1) as f32;
        cv.rect(0.0, fh - 5.0, fw, fh, st.ink, 0.18);
        cv.rect(0.0, fh - 5.0, fw * prog, fh, st.accent, 1.0);
        let _ = s1;
        cv.px
    })?;

    let mut chapters_out = None;
    if let Some(co) = req.chapters_output.clone().filter(|s| !s.trim().is_empty()) {
        let p = PathBuf::from(&co);
        if let Some(parent) = p.parent().filter(|x| !x.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| inp(format!("create dir: {e}")))?;
        }
        std::fs::write(&p, youtube_chapters(&marks))
            .map_err(|e| inp(format!("write chapters: {e}")))?;
        chapters_out = Some(co);
    }
    let info = probe_media(&output)?;
    let mut notes = vec![
        "caller slides/speaker/pointer only, never invented".into(),
        format!("{} chapter(s), {} pointer event(s)", marks.len(), pointer_total),
    ];
    if placeholders > 0 {
        notes.push(format!("{placeholders} slide(s) had no image — labelled drawn title/bullet card"));
    }
    if speaker.is_some() {
        notes.push("speaker PiP loops caller clip; audio from caller source padded to timeline".into());
    }
    Ok(PresentationResult {
        action: action.into(),
        output: output.display().to_string(),
        chapters_output: chapters_out,
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        slides: req.slides.len() as u32,
        placeholder_slides: placeholders,
        pointer_events: pointer_total as u32,
        chapters: marks,
        speaker: speaker.is_some(),
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slide(title: &str, hold: u64, chapter: &str) -> Slide {
        Slide { title: title.into(), hold_ms: hold, chapter: chapter.into(), ..Default::default() }
    }

    #[test]
    fn spans_chapters_and_refusals() {
        let slides = vec![slide("A", 2000, ""), slide("B", 0, "Main"), slide("C", 0, "")];
        let spans = slide_spans(&slides, 8000);
        assert_eq!(spans, vec![(0, 2000), (2000, 5000), (5000, 8000)]);
        let marks = chapter_marks(&slides, &spans);
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].title, "Intro");
        assert_eq!(youtube_chapters(&marks), "0:00 Intro\n0:02 Main\n");
        let bad = PresentationRequest { action: "speaker".into(), output: "o.mp4".into(), slides: slides.clone(), ..Default::default() };
        assert!(run_presentation(&bad).is_err());
        let bad = PresentationRequest { action: "pointer".into(), output: "o.mp4".into(), slides, ..Default::default() };
        assert!(run_presentation(&bad).is_err());
        let bad = PresentationRequest { action: "nope".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_presentation(&bad).is_err());
    }
}
