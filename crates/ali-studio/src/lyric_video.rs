//! Multi-round-6 Round Q: lyric video, native Rust.
//!
//! Caller lyrics with timings (inline, SRT or LRC) rendered as
//! kinetic typography / karaoke word highlight over a drawn
//! background with a native FFT spectrum visualizer and beat
//! pulse (deterministic onset-flux beats from caller audio, or
//! caller BPM). Lyrics and timings are caller-supplied, never
//! invented or transcribed; word timings fall back to
//! proportional splitting inside a line and are labelled as
//! such. Persian text is shaped in Rust; glyphs need a caller fa/ps font (bundled Liberation Sans is Latin).

use crate::color_audio::{detect_beats_in_series, estimate_bpm};
use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{
    check_canvas, decode_pcm_mono, ease_out, encode_rgba, fft_magnitudes, read_bounded_text,
    spectrum_bars, Canvas,
};
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LyricWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LyricLine {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    #[serde(default)]
    pub words: Vec<LyricWord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricRequest {
    /// kinetic | karaoke | visualizer | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub lines: Vec<LyricLine>,
    #[serde(default)]
    pub srt_path: Option<String>,
    #[serde(default)]
    pub lrc_path: Option<String>,
    /// Caller audio: muxed, drives spectrum + beat detection.
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub title: String,
    /// kinetic | karaoke | minimal | bold (default by action)
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// 0 = audio duration, else last line end + 1s.
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub background: String,
    #[serde(default)]
    pub background2: String,
    /// Optional background image (cover-cropped).
    #[serde(default)]
    pub bg_image: Option<String>,
    #[serde(default)]
    pub text_color: String,
    #[serde(default)]
    pub accent_color: String,
    /// Caller BPM for beat pulse (0 = detect from audio).
    #[serde(default)]
    pub bpm: f64,
    /// Spectrum bars (0 = 48).
    #[serde(default)]
    pub bars: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for LyricRequest {
    fn default() -> Self {
        Self {
            action: "full".into(),
            output: String::new(),
            lines: Vec::new(),
            srt_path: None,
            lrc_path: None,
            audio_path: None,
            title: String::new(),
            style: String::new(),
            width: 0,
            height: 0,
            duration_ms: 0,
            fps: 0,
            background: String::new(),
            background2: String::new(),
            bg_image: None,
            text_color: String::new(),
            accent_color: String::new(),
            bpm: 0.0,
            bars: 0,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LyricResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub lines: u32,
    pub words: u32,
    pub word_timing_source: String,
    pub beats: u32,
    pub bpm: Option<f64>,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

fn parse_srt_time(s: &str) -> Option<u64> {
    // 00:01:23,456
    let s = s.trim().replace(',', ".");
    let mut parts = s.split(':');
    let h: u64 = parts.next()?.parse().ok()?;
    let m: u64 = parts.next()?.parse().ok()?;
    let sec: f64 = parts.next()?.parse().ok()?;
    Some(h * 3_600_000 + m * 60_000 + (sec * 1000.0).round() as u64)
}

pub fn parse_srt_lyrics(text: &str) -> Result<Vec<LyricLine>> {
    let mut lines = Vec::new();
    for block in text.split("\n\n") {
        let block = block.trim();
        if block.is_empty() {
            continue;
        }
        let mut rows = block.lines();
        let mut timing = None;
        let mut body: Vec<&str> = Vec::new();
        for row in rows.by_ref() {
            if row.contains("-->") {
                timing = Some(row.to_string());
                break;
            }
        }
        let Some(timing) = timing else { continue };
        for row in rows {
            body.push(row.trim());
        }
        let (a, b) = timing
            .split_once("-->")
            .ok_or_else(|| inp(format!("srt timing {timing:?}")))?;
        let start_ms = parse_srt_time(a).ok_or_else(|| inp(format!("srt start {a:?}")))?;
        let end_ms = parse_srt_time(b).ok_or_else(|| inp(format!("srt end {b:?}")))?;
        let text = body.join(" ").trim().to_string();
        if !text.is_empty() && end_ms > start_ms {
            lines.push(LyricLine {
                start_ms,
                end_ms,
                text,
                words: Vec::new(),
            });
        }
    }
    if lines.is_empty() {
        return Err(inp("srt has no timed lyric lines"));
    }
    Ok(lines)
}

/// LRC: [mm:ss.xx]text, multiple time tags per line allowed.
/// Line end = next line start (last line +4 s, labelled).
pub fn parse_lrc_lyrics(text: &str) -> Result<Vec<LyricLine>> {
    let mut raw: Vec<(u64, String)> = Vec::new();
    for row in text.lines() {
        let mut rest = row.trim();
        let mut times = Vec::new();
        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else { break };
            let tag = &rest[1..close];
            let parsed = (|| -> Option<u64> {
                let (m, s) = tag.split_once(':')?;
                let m: u64 = m.trim().parse().ok()?;
                let s: f64 = s.trim().parse().ok()?;
                Some(m * 60_000 + (s * 1000.0).round() as u64)
            })();
            match parsed {
                Some(t) => times.push(t),
                None => break, // metadata tag [ti:...] etc.
            }
            rest = rest[close + 1..].trim_start();
        }
        if !times.is_empty() && !rest.is_empty() {
            for t in times {
                raw.push((t, rest.to_string()));
            }
        }
    }
    if raw.is_empty() {
        return Err(inp("lrc has no timed lyric lines"));
    }
    raw.sort_by_key(|(t, _)| *t);
    let mut lines = Vec::new();
    for i in 0..raw.len() {
        let end = if i + 1 < raw.len() {
            raw[i + 1].0
        } else {
            raw[i].0 + 4000
        };
        if end > raw[i].0 {
            lines.push(LyricLine {
                start_ms: raw[i].0,
                end_ms: end,
                text: raw[i].1.clone(),
                words: Vec::new(),
            });
        }
    }
    Ok(lines)
}

/// Word timings: caller words when present, else proportional
/// split by character length inside the line (labelled).
pub fn line_words(line: &LyricLine) -> (Vec<LyricWord>, bool) {
    if !line.words.is_empty() {
        return (line.words.clone(), true);
    }
    let tokens: Vec<&str> = line.text.split_whitespace().collect();
    if tokens.is_empty() {
        return (Vec::new(), false);
    }
    let total_chars: usize = tokens.iter().map(|t| t.chars().count() + 1).sum();
    let span = line.end_ms.saturating_sub(line.start_ms) as f64;
    let mut out = Vec::new();
    let mut acc = 0usize;
    for tok in &tokens {
        let start = line.start_ms + (span * acc as f64 / total_chars as f64) as u64;
        acc += tok.chars().count() + 1;
        let end = line.start_ms + (span * acc as f64 / total_chars as f64) as u64;
        out.push(LyricWord {
            start_ms: start,
            end_ms: end.max(start + 1),
            text: tok.to_string(),
        });
    }
    (out, false)
}

fn load_lines(req: &LyricRequest) -> Result<Vec<LyricLine>> {
    let mut lines = req.lines.clone();
    if let Some(p) = &req.srt_path {
        lines.extend(parse_srt_lyrics(&read_bounded_text(
            Path::new(p),
            4 * 1024 * 1024,
        )?)?);
    }
    if let Some(p) = &req.lrc_path {
        lines.extend(parse_lrc_lyrics(&read_bounded_text(
            Path::new(p),
            4 * 1024 * 1024,
        )?)?);
    }
    if lines.is_empty() {
        return Err(inp(
            "lyric video needs lines[] / srt_path / lrc_path (lyrics are never invented)",
        ));
    }
    if lines.len() > 2000 {
        return Err(inp(format!("{} lyric lines exceeds cap 2000", lines.len())));
    }
    for l in &lines {
        if l.end_ms <= l.start_ms {
            return Err(inp(format!(
                "lyric line {:?} end_ms {} <= start_ms {}",
                l.text, l.end_ms, l.start_ms
            )));
        }
        if l.text.trim().is_empty() {
            return Err(inp("lyric line with empty text"));
        }
    }
    lines.sort_by_key(|l| l.start_ms);
    Ok(lines)
}

pub fn run_lyric_video(req: &LyricRequest) -> Result<LyricResult> {
    match req.action.as_str() {
        "kinetic" | "karaoke" | "visualizer" | "full" => {}
        other => {
            return Err(inp(format!(
                "unknown lyric-video action {other:?} (kinetic|karaoke|visualizer|full)"
            )))
        }
    }
    if req.output.trim().is_empty() {
        return Err(inp("lyric-video needs output"));
    }
    let output = PathBuf::from(&req.output);
    for p in [&req.srt_path, &req.lrc_path, &req.audio_path, &req.bg_image]
        .into_iter()
        .flatten()
    {
        check_input_output(Path::new(p), &output)?;
    }
    let lines = load_lines(req)?;
    let style = if req.style.is_empty() {
        match req.action.as_str() {
            "karaoke" => "karaoke",
            "visualizer" => "minimal",
            _ => "kinetic",
        }
        .to_string()
    } else {
        req.style.clone()
    };
    if !matches!(style.as_str(), "kinetic" | "karaoke" | "minimal" | "bold") {
        return Err(inp(format!(
            "unknown lyric style {style:?} (kinetic|karaoke|minimal|bold)"
        )));
    }
    let show_spectrum = matches!(req.action.as_str(), "visualizer" | "full");
    let show_lyrics = req.action != "visualizer" || !lines.is_empty();

    // Audio: PCM for spectrum, beats for pulse, duration.
    let rate = 22050u32;
    let mut pcm: Vec<f32> = Vec::new();
    let mut audio_ms = 0u64;
    let mut beats_ms: Vec<u64> = Vec::new();
    let mut bpm: Option<f64> = None;
    let mut notes: Vec<String> = Vec::new();
    if let Some(audio) = &req.audio_path {
        pcm = decode_pcm_mono(Path::new(audio), rate)?;
        audio_ms = (pcm.len() as u64 * 1000) / rate as u64;
        if req.bpm > 0.0 {
            if !(30.0..=240.0).contains(&req.bpm) {
                return Err(inp(format!("bpm {} outside 30..=240", req.bpm)));
            }
            bpm = Some(req.bpm);
            let step = 60_000.0 / req.bpm;
            let mut t = 0.0;
            while (t as u64) < audio_ms.max(1) {
                beats_ms.push(t as u64);
                t += step;
            }
            notes.push("beat pulse from caller BPM".into());
        } else {
            // Own 10 ms RMS buckets from the same PCM decode
            // (detect_beats file path caps buckets at 4096).
            let bucket = (rate / 100) as usize;
            let rms: Vec<f32> = pcm
                .chunks(bucket.max(1))
                .map(|c| {
                    (c.iter().map(|v| v * v).sum::<f32>() / c.len().max(1) as f32).sqrt()
                })
                .collect();
            let peak = pcm.iter().cloned().fold(0.0f32, f32::max);
            if peak < 0.001 {
                notes.push("no beat pulse: audio near-silent".into());
            } else {
                beats_ms = detect_beats_in_series(&rms, 10.0, 250, 6.0);
                bpm = estimate_bpm(&beats_ms);
                notes.push(format!(
                    "beats detected by deterministic onset-flux ({} beats)",
                    beats_ms.len()
                ));
            }
        }
    } else if show_spectrum {
        return Err(inp(
            "visualizer/full needs audio_path for the spectrum (never invented)",
        ));
    }
    let last_end = lines.iter().map(|l| l.end_ms).max().unwrap_or(0);
    let duration_ms = if req.duration_ms > 0 {
        req.duration_ms
    } else if audio_ms > 0 {
        audio_ms
    } else {
        last_end + 1000
    };
    let (w, h, duration_ms, fps) = check_canvas(req.width, req.height, duration_ms, req.fps)?;
    let frames = ((duration_ms as f64 * fps as f64) / 1000.0).round() as u32;
    let bars = if req.bars == 0 { 48 } else { req.bars.clamp(8, 128) } as usize;

    let bg = frameio::parse_hex_color(if req.background.is_empty() {
        "101018"
    } else {
        &req.background
    })
    .ok_or_else(|| inp(format!("background {:?} is not RRGGBB", req.background)))?;
    let bg2 = frameio::parse_hex_color(if req.background2.is_empty() {
        "1E1E3A"
    } else {
        &req.background2
    })
    .ok_or_else(|| inp(format!("background2 {:?} is not RRGGBB", req.background2)))?;
    let text_color = frameio::parse_hex_color(if req.text_color.is_empty() {
        "F5F5FA"
    } else {
        &req.text_color
    })
    .ok_or_else(|| inp(format!("text_color {:?} is not RRGGBB", req.text_color)))?;
    let accent = frameio::parse_hex_color(if req.accent_color.is_empty() {
        "F5A623"
    } else {
        &req.accent_color
    })
    .ok_or_else(|| inp(format!("accent_color {:?} is not RRGGBB", req.accent_color)))?;

    let bg_rgba: Option<Vec<u8>> = match &req.bg_image {
        Some(p) => Some(frameio::decode_rgba_image(Path::new(p), w, h)?),
        None => None,
    };

    // Precompute per-line words + timing source.
    let mut any_caller_words = false;
    let mut any_proportional = false;
    let mut total_words = 0u32;
    let line_data: Vec<(LyricLine, Vec<LyricWord>)> = lines
        .iter()
        .map(|l| {
            let (words, caller) = line_words(l);
            if caller {
                any_caller_words = true;
            } else {
                any_proportional = true;
            }
            total_words += words.len() as u32;
            (l.clone(), words)
        })
        .collect();
    let word_timing_source = match (any_caller_words, any_proportional) {
        (true, false) => "caller",
        (true, true) => "caller+proportional",
        _ => "proportional",
    }
    .to_string();
    if any_proportional {
        notes.push(
            "word timings proportional inside lines without caller words (labelled, not measured)"
                .into(),
        );
    }

    // Spectrum per frame (smoothed).
    let mut spectrum: Vec<Vec<f32>> = Vec::new();
    if show_spectrum && !pcm.is_empty() {
        let win = 2048usize;
        let mut prev = vec![0.0f32; bars];
        for f in 0..frames {
            let centre = (f as u64 * rate as u64 / fps as u64) as usize;
            let start = centre.saturating_sub(win / 2);
            let end = (start + win).min(pcm.len());
            let slice = if end > start { &pcm[start..end] } else { &[] };
            let mags = fft_magnitudes(slice);
            let cur = spectrum_bars(&mags, bars, rate);
            let smoothed: Vec<f32> = cur
                .iter()
                .zip(prev.iter())
                .map(|(c, p)| if *c > *p { *c } else { p * 0.82 })
                .collect();
            prev = smoothed.clone();
            spectrum.push(smoothed);
        }
    }
    // Beat pulse envelope per frame.
    let pulse_at = |ms: u64| -> f64 {
        let mut best = 0.0f64;
        for b in &beats_ms {
            let dt = ms as i64 - *b as i64;
            if (0..=280).contains(&dt) {
                best = best.max(1.0 - dt as f64 / 280.0);
            }
        }
        best
    };

    let render = |frame: u32| -> Vec<u8> {
        let ms = frame as u64 * 1000 / fps as u64;
        let pulse = pulse_at(ms);
        let mut cv = match &bg_rgba {
            Some(rgba) => {
                let mut c = Canvas::new(w, h, [0, 0, 0, 255]);
                c.px.copy_from_slice(rgba);
                // Darken for text legibility.
                c.rect(0.0, 0.0, w as f32, h as f32, [0, 0, 0], 0.45);
                c
            }
            None => {
                let mut c = Canvas::new(w, h, [bg[0], bg[1], bg[2], 255]);
                // Vertical gradient to bg2, brightened on beat.
                for y in 0..h {
                    let f = y as f32 / h as f32;
                    let col = [
                        (bg[0] as f32 + (bg2[0] as f32 - bg[0] as f32) * f) as u8,
                        (bg[1] as f32 + (bg2[1] as f32 - bg[1] as f32) * f) as u8,
                        (bg[2] as f32 + (bg2[2] as f32 - bg[2] as f32) * f) as u8,
                    ];
                    c.rect(0.0, y as f32, w as f32, y as f32 + 1.0, col, 1.0);
                }
                if pulse > 0.0 {
                    c.disc(
                        w as f32 / 2.0,
                        h as f32 * 0.42,
                        h as f32 * (0.30 + 0.10 * pulse as f32),
                        accent,
                        (0.10 * pulse) as f32,
                    );
                }
                c
            }
        };
        if !req.title.is_empty() {
            cv.text(
                &req.title,
                w as f32 / 2.0,
                h as f32 * 0.08,
                (w as f32 / 30.0).clamp(20.0, 48.0),
                accent,
            );
        }
        // Spectrum bars along the bottom.
        if show_spectrum {
            if let Some(vals) = spectrum.get(frame as usize) {
                let base = h as f32 * 0.96;
                let max_h = h as f32 * 0.34;
                let slot = w as f32 / bars as f32;
                for (i, v) in vals.iter().enumerate() {
                    let bh = (v * max_h).max(2.0);
                    let x = slot * i as f32 + slot * 0.18;
                    let col = if *v > 0.75 { accent } else { text_color };
                    cv.rect(x, base - bh, x + slot * 0.64, base, col, 0.55);
                }
            }
        }
        if show_lyrics {
            // Current line (last started, not yet ended + grace).
            let cur_idx = line_data
                .iter()
                .rposition(|(l, _)| ms >= l.start_ms && ms <= l.end_ms + 250);
            if let Some(idx) = cur_idx {
                let (line, words) = &line_data[idx];
                let line_t = ((ms.saturating_sub(line.start_ms)) as f64
                    / (line.end_ms - line.start_ms).max(1) as f64)
                    .clamp(0.0, 1.0);
                let base_size = match style.as_str() {
                    "bold" => (w as f32 / 13.0).clamp(36.0, 110.0),
                    "minimal" => (w as f32 / 26.0).clamp(22.0, 56.0),
                    _ => (w as f32 / 17.0).clamp(30.0, 84.0),
                };
                let size = base_size * (1.0 + 0.06 * pulse as f32);
                let cy = h as f32 * 0.42;
                match style.as_str() {
                    "karaoke" => {
                        // Whole line, active word accent + underline.
                        // Words laid out left-to-right; Persian lines
                        // render as one shaped string with progress
                        // fill bar under it (shaping preserved).
                        let is_rtl = line
                            .text
                            .chars()
                            .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
                        if is_rtl {
                            cv.text(&line.text, w as f32 / 2.0, cy, size, text_color);
                            let tw = cv.text_width(&line.text, size).min(w as f32 * 0.9);
                            let x0 = w as f32 / 2.0 + tw / 2.0;
                            cv.rect(
                                x0 - tw * line_t as f32,
                                cy + size * 0.62,
                                x0,
                                cy + size * 0.62 + 5.0,
                                accent,
                                1.0,
                            );
                        } else {
                            let widths: Vec<f32> = words
                                .iter()
                                .map(|wd| cv.text_width(&wd.text, size))
                                .collect();
                            let space = size * 0.32;
                            let total: f32 =
                                widths.iter().sum::<f32>() + space * (words.len() - 1) as f32;
                            let scale = if total > w as f32 * 0.92 {
                                w as f32 * 0.92 / total
                            } else {
                                1.0
                            };
                            let mut x = w as f32 / 2.0 - total * scale / 2.0;
                            for (i, wd) in words.iter().enumerate() {
                                let active = ms >= wd.start_ms && ms < wd.end_ms;
                                let done = ms >= wd.end_ms;
                                let col = if active || done { accent } else { text_color };
                                let ww = widths[i] * scale;
                                cv.text(&wd.text, x + ww / 2.0, cy, size * scale, col);
                                if active {
                                    let f = ((ms - wd.start_ms) as f32
                                        / (wd.end_ms - wd.start_ms).max(1) as f32)
                                        .clamp(0.0, 1.0);
                                    cv.rect(
                                        x,
                                        cy + size * scale * 0.62,
                                        x + ww * f,
                                        cy + size * scale * 0.62 + 5.0,
                                        accent,
                                        1.0,
                                    );
                                }
                                x += ww + space * scale;
                            }
                        }
                    }
                    "minimal" => {
                        let alpha_in = ease_out(line_t * 6.0);
                        let _ = alpha_in;
                        cv.text(&line.text, w as f32 / 2.0, cy, size, text_color);
                    }
                    _ => {
                        // Kinetic/bold: active word big, line small
                        // under it; word pops in with ease + slide.
                        let active = words
                            .iter()
                            .find(|wd| ms >= wd.start_ms && ms < wd.end_ms)
                            .or_else(|| words.last());
                        if let Some(wd) = active {
                            let wt = ((ms.saturating_sub(wd.start_ms)) as f64
                                / (wd.end_ms - wd.start_ms).max(1) as f64)
                                .clamp(0.0, 1.0);
                            let pop = ease_out((wt * 3.0).clamp(0.0, 1.0));
                            let wsize = size * (0.82 + 0.30 * pop as f32);
                            let y_off = (1.0 - pop as f32) * size * 0.5;
                            cv.text(&wd.text, w as f32 / 2.0, cy - y_off, wsize, accent);
                        }
                        cv.text(
                            &line.text,
                            w as f32 / 2.0,
                            cy + size * 1.05,
                            size * 0.42,
                            text_color,
                        );
                    }
                }
                // Next line preview, muted.
                if let Some((next, _)) = line_data.get(idx + 1) {
                    if next.start_ms.saturating_sub(ms) < 2500 {
                        cv.text(
                            &next.text,
                            w as f32 / 2.0,
                            h as f32 * 0.60,
                            (w as f32 / 40.0).clamp(15.0, 34.0),
                            [150, 155, 170],
                        );
                    }
                }
            }
        }
        cv.px
    };

    encode_rgba(
        &output,
        w,
        h,
        fps,
        frames,
        false,
        "qtrle",
        req.audio_path.as_deref().map(Path::new),
        render,
    )?;
    let info = crate::render_util::probe_media(&output)?;
    notes.push(format!(
        "style {style}; spectrum {} (native FFT)",
        if show_spectrum { "on" } else { "off" }
    ));
    Ok(LyricResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        lines: lines.len() as u32,
        words: total_words,
        word_timing_source,
        beats: beats_ms.len() as u32,
        bpm,
        style,
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 600,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_and_lrc_parse() {
        let srt = "1\n00:00:01,000 --> 00:00:03,500\n\u{633}\u{644}\u{627}\u{645} \u{62f}\u{646}\u{6cc}\u{627}\n\n2\n00:00:04,000 --> 00:00:06,000\nhello world\n";
        let lines = parse_srt_lyrics(srt).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].start_ms, 1000);
        assert_eq!(lines[0].end_ms, 3500);
        let lrc = "[ti:Song]\n[00:05.50]first line\n[00:09.00][00:20.00]chorus\n";
        let lines = parse_lrc_lyrics(lrc).unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].start_ms, 5500);
        assert_eq!(lines[0].end_ms, 9000);
        assert!(parse_lrc_lyrics("[ti:x]\n").is_err());
    }

    #[test]
    fn proportional_words() {
        let line = LyricLine {
            start_ms: 1000,
            end_ms: 3000,
            text: "a longerword b".into(),
            words: Vec::new(),
        };
        let (words, caller) = line_words(&line);
        assert!(!caller);
        assert_eq!(words.len(), 3);
        assert_eq!(words[0].start_ms, 1000);
        assert!(words[1].end_ms - words[1].start_ms > words[0].end_ms - words[0].start_ms);
    }
}
