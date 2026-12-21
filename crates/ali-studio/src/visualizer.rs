//! Multi-round-11 Round AF: audio visualizer pack, native Rust.
//! Spectrum bars / circle / waveform / reactive particles from
//! caller audio (native FFT + RMS), optional caller lyric lines
//! synced by their own timings (never transcribed/invented).
//! No weights.

use crate::frameio;
use crate::lyric_video::LyricLine;
use crate::raster::{
    check_canvas, decode_pcm_mono, ease_out, encode_rgba, fft_magnitudes, spectrum_bars, Canvas,
};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualizerRequest {
    /// bars | circle | waveform | particles | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    /// Caller audio (or video with audio): muxed + analysed.
    #[serde(default)]
    pub audio_path: Option<String>,
    /// Optional background clip (looped, dimmed).
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub bg_image: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    /// Caller lyric lines for sync display (full/bars/circle).
    #[serde(default)]
    pub lines: Vec<LyricLine>,
    /// neon | sunset | mono | pastel
    #[serde(default)]
    pub style: String,
    /// Spectrum bars (0 = 56).
    #[serde(default)]
    pub bars: u32,
    /// Particle count (0 = 260, cap 1200).
    #[serde(default)]
    pub particles: u32,
    #[serde(default)]
    pub seed: u64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// 0 = audio duration (capped by canvas rules).
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub transparent: bool,
}

impl Default for VisualizerRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), audio_path: None,
            source: None, bg_image: None, title: String::new(), artist: String::new(),
            lines: Vec::new(), style: String::new(), bars: 0, particles: 0,
            seed: 0, width: 0, height: 0, duration_ms: 0, fps: 0, transparent: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VisualizerResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub bars: u32,
    pub particles: u32,
    pub lyric_lines: u32,
    pub peak_rms: f64,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Palette { bg: [u8; 4], bg2: [u8; 3], ink: [u8; 3], a: [u8; 3], b: [u8; 3], c: [u8; 3] }

fn palette(style: &str) -> Result<Palette> {
    Ok(match style {
        "" | "neon" => Palette { bg: [10, 12, 24, 255], bg2: [26, 10, 44], ink: [245, 248, 255], a: [0, 230, 255], b: [255, 60, 200], c: [140, 255, 120] },
        "sunset" => Palette { bg: [28, 14, 30, 255], bg2: [70, 26, 40], ink: [255, 244, 230], a: [255, 170, 60], b: [255, 80, 90], c: [255, 220, 120] },
        "mono" => Palette { bg: [14, 14, 16, 255], bg2: [34, 34, 38], ink: [250, 250, 250], a: [250, 250, 250], b: [170, 170, 178], c: [110, 110, 118] },
        "pastel" => Palette { bg: [238, 240, 248, 255], bg2: [214, 224, 244], ink: [34, 38, 56], a: [90, 140, 255], b: [255, 130, 180], c: [90, 210, 170] },
        other => return Err(inp(format!("unknown style {other:?} (neon|sunset|mono|pastel)"))),
    })
}

fn lerp_color(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t) as u8,
    ]
}

/// Deterministic xorshift for particles. Pure.
pub fn rng_next(state: &mut u64) -> f64 {
    let mut x = if *state == 0 { 0x9E3779B97F4A7C15 } else { *state };
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// Per-frame analysis: smoothed spectrum bars + RMS + bass.
/// Pure over PCM.
pub fn analyze_frames(pcm: &[f32], rate: u32, fps: u32, frames: u32, bars: usize)
    -> Vec<(Vec<f32>, f32, f32)>
{
    let mut out = Vec::with_capacity(frames as usize);
    let mut prev = vec![0f32; bars];
    let win = 2048usize;
    for f in 0..frames {
        let centre = (f as u64 * rate as u64 / fps.max(1) as u64) as usize;
        let start = centre.saturating_sub(win / 2);
        let mut slice = vec![0f32; win];
        for i in 0..win {
            if start + i < pcm.len() {
                // Hann window.
                let t = i as f32 / (win - 1) as f32;
                slice[i] = pcm[start + i] * (0.5 - 0.5 * (2.0 * std::f32::consts::PI * t).cos());
            }
        }
        let rms = (slice.iter().map(|s| s * s).sum::<f32>() / win as f32).sqrt();
        let mags = fft_magnitudes(&slice);
        let cur = spectrum_bars(&mags, bars, rate);
        let smoothed: Vec<f32> = cur.iter().zip(prev.iter())
            .map(|(c, p)| if *c > *p { *c } else { p * 0.80 })
            .collect();
        prev = smoothed.clone();
        let bass_n = (bars / 8).max(1);
        let bass = smoothed.iter().take(bass_n).sum::<f32>() / bass_n as f32;
        out.push((smoothed, rms, bass));
    }
    out
}

/// Active lyric line index at ms (caller timings). Pure.
pub fn lyric_at(lines: &[LyricLine], ms: u64) -> Option<usize> {
    lines.iter().position(|l| ms >= l.start_ms && ms < l.end_ms.max(l.start_ms + 1))
}

pub fn run_visualizer(req: &VisualizerRequest) -> Result<VisualizerResult> {
    let action = req.action.as_str();
    if !matches!(action, "bars" | "circle" | "waveform" | "particles" | "full") {
        return Err(inp(format!(
            "unknown visualizer action {action:?} (bars|circle|waveform|particles|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("visualizer needs output"));
    }
    let audio = req.audio_path.clone().filter(|s| !s.trim().is_empty())
        .or_else(|| req.source.clone().filter(|s| !s.trim().is_empty()))
        .ok_or_else(|| inp("visualizer needs audio_path (caller audio drives the spectrum)"))?;
    let audio_path = PathBuf::from(&audio);
    if !audio_path.exists() {
        return Err(inp(format!("audio {} not found", audio_path.display())));
    }
    let output = PathBuf::from(&req.output);
    crate::driver_common::check_input_output(&audio_path, &output)?;
    let style_name = if req.style.is_empty() { "neon" } else { &req.style };
    let pal = palette(style_name)?;
    let bars = if req.bars == 0 { 56 } else { req.bars.clamp(8, 160) } as usize;
    let particle_count = if req.particles == 0 { 260 } else { req.particles.min(1200) } as usize;
    let rate = 22050u32;
    let pcm = decode_pcm_mono(&audio_path, rate)?;
    if pcm.is_empty() {
        return Err(crate::driver_common::DriverError::NotMeasured(
            "audio decoded to zero samples".into(),
        ));
    }
    let audio_ms = pcm.len() as u64 * 1000 / rate as u64;
    let want_ms = if req.duration_ms == 0 { audio_ms } else { req.duration_ms };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        want_ms.clamp(500, 300_000),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let analysis = analyze_frames(&pcm, rate, fps, frames, bars);
    let peak_rms = analysis.iter().map(|a| a.1).fold(0f32, f32::max);
    // Normalise bar heights to the clip peak so quiet tracks
    // still move; labelled in notes.
    let bar_peak = analysis.iter()
        .flat_map(|a| a.0.iter().copied()).fold(0.01f32, f32::max);
    let mut clip: Option<frameio::ClipFrames> = None;
    if let Some(src) = req.source.clone().filter(|s| !s.trim().is_empty()) {
        if Path::new(&src) != audio_path.as_path() {
            clip = Some(frameio::decode_clip(Path::new(&src), w, h)?);
        }
    }
    let bg_img: Option<Vec<u8>> = match req.bg_image.clone().filter(|s| !s.trim().is_empty()) {
        Some(p) => Some(frameio::decode_rgba_image(Path::new(&p), w, h)?),
        None => None,
    };
    // Particles: deterministic seeds, positions integrated per
    // frame in the closure via closed-form drift + bass pulse.
    let mut rng = if req.seed == 0 { 0xA11CE } else { req.seed };
    let seeds: Vec<(f64, f64, f64, f64, f64)> = (0..particle_count)
        .map(|_| (rng_next(&mut rng), rng_next(&mut rng), rng_next(&mut rng),
                  rng_next(&mut rng), rng_next(&mut rng)))
        .collect();
    let lines = req.lines.clone();
    let title = req.title.clone();
    let artist = req.artist.clone();
    let action_owned = action.to_string();
    let transparent = req.transparent;
    // Loop short audio when caller duration exceeds it
    // (encode_rgba -shortest would break the frame pipe).
    let mut looped_audio: Option<PathBuf> = None;
    if audio_ms + 250 < duration_ms {
        let tmp = std::env::temp_dir()
            .join(format!("ali-studio-viz-audio-{}.wav", std::process::id()));
        run_ffmpeg(&[
            "-y".into(), "-v".into(), "error".into(),
            "-stream_loop".into(), "-1".into(),
            "-i".into(), audio_path.to_string_lossy().into_owned(),
            "-t".into(), format!("{:.3}", duration_ms as f64 / 1000.0),
            "-c:a".into(), "pcm_s16le".into(),
            tmp.to_string_lossy().into_owned(),
        ], "visualizer audio loop")?;
        looped_audio = Some(tmp);
    }
    let audio_ref = looped_audio.as_deref().unwrap_or(&audio_path);
    let encode = encode_rgba(&output, w, h, fps, frames, transparent, "", Some(audio_ref), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let (spec, rms, bass) = &analysis[(frame as usize).min(analysis.len() - 1)];
        let bass_n = (bass / bar_peak).clamp(0.0, 1.5) as f64;
        let mut cv = Canvas::new(w, h, if transparent { [0, 0, 0, 0] } else { pal.bg });
        let (fw, fh) = (w as f32, h as f32);
        if !transparent {
            // Vertical gradient + bass glow.
            for y in 0..h {
                let t = y as f32 / h as f32;
                let col = lerp_color([pal.bg[0], pal.bg[1], pal.bg[2]], pal.bg2, t);
                cv.rect(0.0, y as f32, fw, y as f32 + 1.0, col, 1.0);
            }
            let glow_r = fh * (0.34 + 0.10 * bass_n as f32);
            cv.disc(fw / 2.0, fh / 2.0, glow_r, pal.b, 0.10 + 0.10 * bass_n as f32);
        }
        if let Some(c) = &clip {
            let fi = if c.duration_ms > 0 {
                (((ms % c.duration_ms) as f64 / 1000.0) * c.fps) as usize
            } else { 0 };
            let fi = fi.min(c.frames.len() - 1);
            let base = Canvas::from_rgb(c.width, c.height, &c.frames[fi]);
            cv.blit_rgba(&base.px, c.width, c.height, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 0.55);
        } else if let Some(img) = &bg_img {
            cv.blit_rgba(img, w, h, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 0.6);
        }
        let norm: Vec<f32> = spec.iter().map(|v| (v / bar_peak).clamp(0.0, 1.2)).collect();
        match action_owned.as_str() {
            "bars" | "full" => {
                let area_w = fw * 0.86;
                let x0 = (fw - area_w) / 2.0;
                let base_y = fh * 0.78;
                let max_h = fh * 0.46;
                let bw = area_w / bars as f32;
                for (i, v) in norm.iter().enumerate() {
                    let bh = (v.powf(0.7) * max_h).max(3.0);
                    let col = lerp_color(pal.a, pal.b, i as f32 / bars as f32);
                    cv.rounded_rect(x0 + i as f32 * bw + bw * 0.14, base_y - bh,
                        x0 + (i + 1) as f32 * bw - bw * 0.14, base_y, bw * 0.3, col, 0.95);
                    // Mirror reflection.
                    cv.rounded_rect(x0 + i as f32 * bw + bw * 0.14, base_y + 4.0,
                        x0 + (i + 1) as f32 * bw - bw * 0.14, base_y + 4.0 + bh * 0.28,
                        bw * 0.3, col, 0.22);
                }
                cv.line(x0, base_y + 2.0, x0 + area_w, base_y + 2.0, 2.0, pal.ink, 0.5);
            }
            "circle" => {
                let (cx, cy) = (fw / 2.0, fh * 0.52);
                let r0 = fh * (0.20 + 0.02 * bass_n as f32);
                cv.ring(cx, cy, r0, 3.0, pal.ink, 0.35);
                for (i, v) in norm.iter().enumerate() {
                    let ang = i as f64 / bars as f64 * std::f64::consts::TAU
                        - std::f64::consts::FRAC_PI_2;
                    let len = r0 * (0.12 + v.powf(0.7) * 0.95);
                    let col = lerp_color(pal.a, pal.c, i as f32 / bars as f32);
                    cv.line(
                        cx + ang.cos() as f32 * r0, cy + ang.sin() as f32 * r0,
                        cx + ang.cos() as f32 * (r0 + len), cy + ang.sin() as f32 * (r0 + len),
                        (fw / bars as f32 * 0.36).clamp(2.0, 9.0), col, 0.95,
                    );
                }
                cv.disc(cx, cy, r0 * 0.30 * (1.0 + 0.25 * bass_n as f32), pal.b, 0.9);
            }
            "waveform" => {
                // Min/max waveform columns from PCM around now,
                // plus a full-track overview with playhead.
                let cols = 160usize;
                let centre = (ms as usize * rate as usize / 1000).min(pcm.len());
                let span = rate as usize * 2; // 2 s window
                let start = centre.saturating_sub(span / 2);
                for i in 0..cols {
                    let s0 = start + i * span / cols;
                    let s1 = (start + (i + 1) * span / cols).min(pcm.len());
                    let (mut lo, mut hi) = (0f32, 0f32);
                    for s in pcm.iter().take(s1).skip(s0.min(pcm.len())) {
                        lo = lo.min(*s);
                        hi = hi.max(*s);
                    }
                    let x = fw * 0.07 + i as f32 / cols as f32 * fw * 0.86;
                    let mid = fh * 0.52;
                    let amp = fh * 0.30;
                    let col = lerp_color(pal.a, pal.b, i as f32 / cols as f32);
                    cv.line(x, mid + lo * amp, x, mid + hi * amp,
                        (fw * 0.86 / cols as f32 * 0.6).clamp(1.5, 6.0), col, 0.95);
                }
                // Overview strip.
                let oy = fh * 0.86;
                for i in 0..cols {
                    let s0 = i * pcm.len() / cols;
                    let s1 = ((i + 1) * pcm.len() / cols).min(pcm.len());
                    let peak = pcm.iter().take(s1).skip(s0)
                        .map(|s| s.abs()).fold(0f32, f32::max);
                    let x = fw * 0.07 + i as f32 / cols as f32 * fw * 0.86;
                    cv.line(x, oy - peak * fh * 0.05, x, oy + peak * fh * 0.05, 2.0, pal.ink, 0.45);
                }
                let px = fw * 0.07 + (ms as f32 / duration_ms.max(1) as f32) * fw * 0.86;
                cv.line(px, oy - fh * 0.07, px, oy + fh * 0.07, 3.0, pal.b, 1.0);
            }
            _ => {} // particles drawn below for particles|full
        }
        if matches!(action_owned.as_str(), "particles" | "full") {
            let t = ms as f64 / 1000.0;
            for (i, &(sx, sy, speed, size, hue)) in seeds.iter().enumerate() {
                // Rise + sway; speed/size react to RMS + bass.
                let rise = (sy - t * (0.02 + speed * 0.05) * (1.0 + bass_n * 1.6)).rem_euclid(1.0);
                let sway = ((t * (0.4 + speed) + sx * 6.28).sin()) * 0.012;
                let x = ((sx + sway).rem_euclid(1.0) * fw as f64) as f32;
                let y = (rise * fh as f64) as f32;
                let band = norm[i % bars] as f64;
                let r = (1.5 + size * 4.5) * (1.0 + band * 1.4 + bass_n * 0.5);
                let col = lerp_color(pal.a, pal.b, hue as f32);
                cv.disc(x, y, r as f32, col, (0.25 + band * 0.7).clamp(0.0, 1.0) as f32);
            }
        }
        // Title / artist.
        if !title.trim().is_empty() {
            let size = (fh * 0.062).clamp(24.0, 72.0);
            cv.outlined_text(&title, fw / 2.0, fh * 0.13, size, pal.ink, [0, 0, 0]);
        }
        if !artist.trim().is_empty() {
            let size = (fh * 0.038).clamp(16.0, 44.0);
            cv.text(&artist, fw / 2.0, fh * 0.205, size, pal.c);
        }
        // Lyric sync: active line big, neighbours dim.
        if let Some(idx) = lyric_at(&lines, ms) {
            let line = &lines[idx];
            let local = ms.saturating_sub(line.start_ms) as f64;
            let pop = 0.92 + 0.08 * ease_out((local / 260.0).min(1.0));
            let size = ((fh * 0.058).clamp(22.0, 66.0) as f64 * pop) as f32;
            let y = if action_owned == "circle" { fh * 0.52 } else { fh * 0.34 };
            // Word highlight when caller word timings exist.
            if line.words.is_empty() {
                cv.outlined_text(&line.text, fw / 2.0, y, size, pal.ink, [0, 0, 0]);
            } else {
                let total_w: f32 = line.words.iter()
                    .map(|wd| cv.text_width(&wd.text, size) + size * 0.32).sum();
                let mut x = fw / 2.0 - total_w / 2.0;
                for wd in &line.words {
                    let ww = cv.text_width(&wd.text, size);
                    let active = ms >= wd.start_ms && ms < wd.end_ms.max(wd.start_ms + 1);
                    let col = if active { pal.b } else { pal.ink };
                    cv.outlined_text(&wd.text, x + ww / 2.0, y, size, col, [0, 0, 0]);
                    x += ww + size * 0.32;
                }
            }
            if idx + 1 < lines.len() {
                let nsize = size * 0.55;
                cv.text(&lines[idx + 1].text, fw / 2.0, y + size * 1.15, nsize, pal.ink);
            }
            let _ = rms;
        }
        cv.px
    });
    if let Some(tmp) = &looped_audio {
        let _ = std::fs::remove_file(tmp);
    }
    encode?;
    let info = probe_media(&output)?;
    Ok(VisualizerResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        bars: bars as u32,
        particles: particle_count as u32,
        lyric_lines: req.lines.len() as u32,
        peak_rms: peak_rms as f64,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "native FFT spectrum + RMS from caller audio; bar heights normalised to clip peak".into(),
            if req.lines.is_empty() {
                "no lyric lines supplied".into()
            } else {
                format!("{} caller lyric lines synced by their timings (never transcribed)", req.lines.len())
            },
            format!("style {style_name}, deterministic particle seed"),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysis_and_lyrics() {
        // 440 Hz sine, 1 s at 22050.
        let pcm: Vec<f32> = (0..22050)
            .map(|i| (2.0 * std::f32::consts::TAU * 440.0 * i as f32 / 22050.0).sin() * 0.8)
            .collect();
        let a = analyze_frames(&pcm, 22050, 30, 30, 56);
        assert_eq!(a.len(), 30);
        assert!(a[15].1 > 0.3, "rms {}", a[15].1);
        assert!(a[15].0.iter().copied().fold(0f32, f32::max) > 0.0);
        let lines = vec![
            LyricLine { start_ms: 0, end_ms: 1000, text: "a".into(), words: vec![] },
            LyricLine { start_ms: 1000, end_ms: 2000, text: "b".into(), words: vec![] },
        ];
        assert_eq!(lyric_at(&lines, 1500), Some(1));
        assert_eq!(lyric_at(&lines, 2500), None);
        let mut s = 42u64;
        let v = rng_next(&mut s);
        assert!((0.0..1.0).contains(&v));
        let bad = VisualizerRequest { action: "bars".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_visualizer(&bad).is_err());
    }
}
