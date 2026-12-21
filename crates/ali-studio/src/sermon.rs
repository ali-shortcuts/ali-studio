//! Multi-round-18 Round BA: sermon / lecture, native Rust.
//! Scripture/quote cards and chapters are caller-supplied text —
//! never generated or fetched; audio clean is classic DSP
//! (hum/denoise/dialogue loudnorm), no weights.

use crate::frameio::decode_rgba_image;
use crate::presentation::{draw_wrapped, pad_audio};
use crate::raster::{check_canvas, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use crate::restore::{run_restore, RestoreRequest};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuoteCard {
    pub text: String,
    /// Caller reference, e.g. book/chapter/verse or author.
    #[serde(default)]
    pub reference: String,
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SermonChapter {
    pub title: String,
    #[serde(default)]
    pub start_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SermonRequest {
    /// quote | chapters | audio-clean | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub speaker: String,
    /// Caller sermon/lecture recording (audio or video).
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub quotes: Vec<QuoteCard>,
    #[serde(default)]
    pub chapters: Vec<SermonChapter>,
    /// Mains hum frequency for audio-clean: 50 or 60 (0 = 50).
    #[serde(default)]
    pub hum_hz: f64,
    /// Loudness target LUFS (0 = -16 podcast/lecture).
    #[serde(default)]
    pub target_lufs: f64,
    /// classic | paper | minimal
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

impl Default for SermonRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            speaker: String::new(), source_path: None, quotes: Vec::new(),
            chapters: Vec::new(), hum_hz: 0.0, target_lufs: 0.0,
            style: String::new(), width: 0, height: 0, duration_ms: 0, fps: 0,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SermonResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub quotes: u32,
    pub chapters: u32,
    pub chapters_text: String,
    pub chapters_embedded: bool,
    pub audio_cleaned: bool,
    pub measured_lufs: f64,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// YouTube-style chapter list; first chapter forced to 0:00
/// (labelled in notes by caller when shifted).
pub fn chapters_text(chapters: &[SermonChapter]) -> String {
    let mut sorted: Vec<&SermonChapter> = chapters.iter().collect();
    sorted.sort_by_key(|c| c.start_ms);
    sorted
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let ms = if i == 0 { 0 } else { c.start_ms };
            let s = ms / 1000;
            if s >= 3600 {
                format!("{}:{:02}:{:02} {}", s / 3600, (s % 3600) / 60, s % 60, c.title)
            } else {
                format!("{}:{:02} {}", s / 60, s % 60, c.title)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn ffmetadata(chapters: &[SermonChapter], duration_ms: u64) -> String {
    let mut sorted: Vec<&SermonChapter> = chapters.iter().collect();
    sorted.sort_by_key(|c| c.start_ms);
    let mut out = String::from(";FFMETADATA1\n");
    for (i, c) in sorted.iter().enumerate() {
        let start = c.start_ms;
        let end = sorted.get(i + 1).map(|n| n.start_ms).unwrap_or(duration_ms.max(start + 1000));
        let title = c.title.replace('\\', "\\\\").replace('=', "\\=").replace(';', "\\;").replace('#', "\\#").replace('\n', " ");
        out.push_str(&format!(
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={start}\nEND={}\ntitle={title}\n",
            end.max(start + 1)
        ));
    }
    out
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], muted: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "classic" => Style { bg: [18, 26, 34, 255], panel: [28, 40, 52], ink: [246, 242, 232], accent: [216, 178, 96], muted: [168, 178, 190] },
        "paper" => Style { bg: [250, 246, 238, 255], panel: [255, 255, 255], ink: [40, 36, 30], accent: [150, 104, 44], muted: [122, 112, 98] },
        "minimal" => Style { bg: [14, 14, 16, 255], panel: [24, 24, 28], ink: [248, 248, 250], accent: [120, 200, 220], muted: [158, 160, 170] },
        other => return Err(inp(format!("unknown style {other:?} (classic|paper|minimal)"))),
    })
}

pub fn run_sermon(req: &SermonRequest) -> Result<SermonResult> {
    let action = req.action.as_str();
    if !matches!(action, "quote" | "chapters" | "audio-clean" | "full") {
        return Err(inp(format!(
            "unknown sermon action {action:?} (quote|chapters|audio-clean|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("sermon needs output"));
    }
    if req.quotes.len() > 64 || req.chapters.len() > 64 {
        return Err(inp("sermon caps: quotes/chapters 64"));
    }
    let has_source = req.source_path.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    if let Some(p) = req.source_path.as_deref().filter(|s| !s.trim().is_empty()) {
        if !Path::new(p).exists() {
            return Err(inp(format!("source_path {p} not found")));
        }
    }
    match action {
        "quote" if req.quotes.is_empty() => {
            return Err(inp("sermon quote needs quotes[] (caller text/reference)"));
        }
        "chapters" if req.chapters.is_empty() => {
            return Err(inp("sermon chapters needs chapters[] (caller titles/times)"));
        }
        "audio-clean" if !has_source => {
            return Err(inp("sermon audio-clean needs source_path (caller recording)"));
        }
        "full" if req.quotes.is_empty() && req.chapters.is_empty() && !has_source => {
            return Err(inp("sermon full needs quotes[], chapters[] or source_path"));
        }
        _ => {}
    }
    let style_name = if req.style.is_empty() { "classic" } else { &req.style };
    let st = style_colors(style_name)?;
    let target_lufs = if req.target_lufs == 0.0 { -16.0 } else { req.target_lufs };
    if !(-40.0..=-5.0).contains(&target_lufs) {
        return Err(inp(format!("target_lufs {target_lufs} outside -40..=-5")));
    }

    // Quote spans.
    let mut spans: Vec<(usize, u64, u64)> = Vec::new();
    let mut t = 0u64;
    if matches!(action, "quote" | "full") {
        for (i, q) in req.quotes.iter().enumerate() {
            let hold = if q.hold_ms == 0 { 6000 } else { q.hold_ms.max(1500) };
            let start = if q.at_ms > t { q.at_ms } else { t };
            spans.push((i, start, start + hold));
            t = start + hold;
        }
    }
    let source_dur = if has_source {
        probe_media(Path::new(req.source_path.as_ref().unwrap())).map(|i| i.duration_ms).unwrap_or(0)
    } else {
        0
    };
    let planned = if req.duration_ms > 0 {
        req.duration_ms
    } else if action == "audio-clean" && source_dur > 0 {
        source_dur
    } else if t > 0 {
        t
    } else if source_dur > 0 {
        source_dur
    } else {
        12000
    };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1920 } else { req.width },
        if req.height == 0 { 1080 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    // Audio clean (classic DSP chain) to a temp wav.
    let mut audio: Option<PathBuf> = None;
    let mut audio_cleaned = false;
    if has_source && matches!(action, "audio-clean" | "full") {
        let tmp = std::env::temp_dir().join(format!("ali-studio-sermon-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
        let cleaned = tmp.join("cleaned.wav");
        let hum = if req.hum_hz == 0.0 { 50.0 } else { req.hum_hz };
        run_restore(&RestoreRequest {
            action: "chain".into(),
            source: req.source_path.clone(),
            output: cleaned.to_string_lossy().into_owned(),
            hum_hz: hum,
            steps: vec![
                "declick".into(),
                "hum".into(),
                "denoise".into(),
                "dialogue:clarity".into(),
            ],
            target_lufs,
            ..Default::default()
        })?;
        audio = Some(pad_audio(&cleaned, duration_ms, "sermon")?);
        audio_cleaned = true;
    } else if has_source {
        audio = pad_audio(Path::new(req.source_path.as_ref().unwrap()), duration_ms, "sermon").ok();
    }

    let backdrop: Option<Vec<u8>> = if has_source {
        let info = probe_media(Path::new(req.source_path.as_ref().unwrap())).ok();
        match info {
            Some(info) if info.width > 0 => {
                decode_rgba_image(Path::new(req.source_path.as_ref().unwrap()), w, h).ok()
            }
            _ => None,
        }
    } else {
        None
    };

    let quotes = req.quotes.clone();
    let mut chapters = req.chapters.clone();
    chapters.sort_by_key(|c| c.start_ms);
    let title = req.title.clone();
    let speaker = req.speaker.clone();
    let fa = req.fa_digits;
    let output = PathBuf::from(&req.output);
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        if let Some(img) = &backdrop {
            cv.blit_rgba(img, w, h, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 0.5);
            cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], 0.30);
        }
        if !title.trim().is_empty() {
            draw_wrapped(&mut cv, &title, fw / 2.0, fh * 0.09, (fh * 0.055).clamp(24.0, 80.0), fw * 0.86, st.ink);
        }
        if !speaker.trim().is_empty() {
            cv.text(&speaker, fw / 2.0, fh * 0.16, (fh * 0.038).clamp(18.0, 56.0), st.accent);
        }
        // Current chapter chip.
        if let Some(ch) = chapters.iter().rev().find(|c| ms >= c.start_ms) {
            let label = ch.title.clone();
            let tw = cv.text_width(&label, (fh * 0.034).clamp(16.0, 50.0));
            cv.rounded_rect(fw * 0.04, fh * 0.86, fw * 0.04 + tw + fw * 0.05, fh * 0.925, 14.0, [0, 0, 0], 0.55);
            cv.text(&label, fw * 0.04 + (tw + fw * 0.05) / 2.0, fh * 0.8925, (fh * 0.034).clamp(16.0, 50.0), [255, 255, 255]);
        }
        if let Some(&(idx, a, b)) = spans.iter().find(|&&(_, a, b)| ms >= a && ms < b) {
            let q = &quotes[idx];
            let prog = (ms - a) as f32 / (b - a).max(1) as f32;
            let fade = (prog * 8.0).min(1.0).min(((1.0 - prog) * 8.0).min(1.0)).max(0.0);
            cv.rounded_rect(fw * 0.10, fh * 0.28, fw * 0.90, fh * 0.76, 28.0, st.panel, 0.94 * fade + 0.06);
            cv.rect(fw * 0.10, fh * 0.28, fw * 0.115, fh * 0.76, st.accent, fade);
            cv.text("“", fw * 0.16, fh * 0.36, (fh * 0.11).clamp(40.0, 140.0), st.accent);
            draw_wrapped(&mut cv, &q.text, fw / 2.0, fh * 0.50, (fh * 0.058).clamp(26.0, 84.0), fw * 0.72, st.ink);
            if !q.reference.trim().is_empty() {
                cv.text(&q.reference, fw / 2.0, fh * 0.68, (fh * 0.040).clamp(18.0, 58.0), st.accent);
            }
        } else if quotes.is_empty() && action != "chapters" {
            // Audio-clean / chapters-only: calm title card + progress.
            let prog = ms as f32 / duration_ms.max(1) as f32;
            cv.rounded_rect(fw * 0.15, fh * 0.78, fw * 0.85, fh * 0.80, 8.0, st.muted, 0.35);
            cv.rounded_rect(fw * 0.15, fh * 0.78, fw * (0.15 + 0.70 * prog), fh * 0.80, 8.0, st.accent, 1.0);
        }
        if action == "chapters" || (action == "full" && spans.is_empty()) {
            // Chapter list card.
            cv.rounded_rect(fw * 0.14, fh * 0.24, fw * 0.86, fh * 0.82, 24.0, st.panel, 0.95);
            for (i, ch) in chapters.iter().take(10).enumerate() {
                let y = fh * (0.32 + 0.052 * i as f32);
                let active = ms >= ch.start_ms
                    && chapters.get(i + 1).map(|n| ms < n.start_ms).unwrap_or(true);
                let s = ch.start_ms / 1000;
                let stamp = format!("{}:{:02}", s / 60, s % 60);
                let stamp = if fa { crate::dataviz::fa_digits(&stamp) } else { stamp };
                cv.text(&stamp, fw * 0.24, y, (fh * 0.036).clamp(16.0, 52.0), if active { st.accent } else { st.muted });
                cv.text(&ch.title, fw * 0.56, y, (fh * 0.036).clamp(16.0, 52.0), if active { st.ink } else { st.muted });
            }
        }
        cv.px
    })?;

    // Embed chapters into the written file when asked.
    let mut chapters_embedded = false;
    if !req.chapters.is_empty() && matches!(action, "chapters" | "full") {
        let tmp = std::env::temp_dir().join(format!("ali-studio-sermon-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
        let meta = tmp.join("chapters.ffmeta");
        std::fs::write(&meta, ffmetadata(&req.chapters, duration_ms))
            .map_err(|e| inp(format!("write ffmetadata: {e}")))?;
        let with_ch = tmp.join("with-chapters.mp4");
        run_ffmpeg(
            &[
                "-y".into(), "-v".into(), "error".into(),
                "-i".into(), output.to_string_lossy().into_owned(),
                "-i".into(), meta.to_string_lossy().into_owned(),
                "-map_metadata".into(), "1".into(),
                "-map_chapters".into(), "1".into(),
                "-codec".into(), "copy".into(),
                with_ch.to_string_lossy().into_owned(),
            ],
            "sermon chapters embed",
        )?;
        std::fs::copy(&with_ch, &output).map_err(|e| inp(format!("copy chapters output: {e}")))?;
        chapters_embedded = true;
    }

    let info = probe_media(&output)?;
    let measured_lufs = crate::color_audio::measure_lufs(&output).unwrap_or(0.0);
    Ok(SermonResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        quotes: req.quotes.len() as u32,
        chapters: req.chapters.len() as u32,
        chapters_text: chapters_text(&req.chapters),
        chapters_embedded,
        audio_cleaned,
        measured_lufs,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 900,
        notes: vec![
            "caller quote/chapter text only; never generated or fetched".into(),
            "audio clean = declick + hum + denoise + dialogue clarity + loudnorm (classic DSP)".into(),
            "chapters_text first entry forced to 0:00 for YouTube; embedded chapters keep caller times".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapters_text_and_refusals() {
        let chapters = vec![
            SermonChapter { title: "Intro".into(), start_ms: 5000 },
            SermonChapter { title: "Main".into(), start_ms: 65_000 },
            SermonChapter { title: "Close".into(), start_ms: 3_725_000 },
        ];
        assert_eq!(
            chapters_text(&chapters),
            "0:00 Intro\n1:05 Main\n1:02:05 Close"
        );
        let meta = ffmetadata(&chapters, 3_800_000);
        assert!(meta.contains("START=5000"));
        assert!(meta.contains("title=Main"));
        for req in [
            SermonRequest { action: "quote".into(), output: "o.mp4".into(), ..Default::default() },
            SermonRequest { action: "chapters".into(), output: "o.mp4".into(), ..Default::default() },
            SermonRequest { action: "audio-clean".into(), output: "o.mp4".into(), ..Default::default() },
            SermonRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
        ] {
            assert!(run_sermon(&req).is_err());
        }
    }
}
