//! Multi-round-13 Round AK: music-video edit, native Rust.
//!
//! Caller clips are cut on deterministic onset-flux beats from
//! caller music, with caller lyric lines, a native FFT spectrum
//! visualizer, and a beat colour pulse. Lyrics/timings are never
//! invented or transcribed; no model weights are used.

use crate::color_audio::{detect_beats_in_series, estimate_bpm};
use crate::driver_common::{check_input_output, DriverError};
use crate::frameio;
use crate::lyric_video::{parse_lrc_lyrics, parse_srt_lyrics, LyricLine};
use crate::meme::wrap_text;
use crate::raster::{
    check_canvas, decode_pcm_mono, ease_out, encode_rgba, read_bounded_text, Canvas,
};
use crate::render_util::{inp, probe_media, Result};
use crate::visualizer::analyze_frames;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MusicVideoRequest {
    /// beat-cuts | lyric | visualizer | colour-pulse | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub music_path: Option<String>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub lines: Vec<LyricLine>,
    #[serde(default)]
    pub srt_path: Option<String>,
    #[serde(default)]
    pub lrc_path: Option<String>,
    /// neon | sunset | mono | pastel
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
    /// Cut every N detected beats (0 = 2).
    #[serde(default)]
    pub cut_every_beats: u32,
    /// Minimum segment length (0 = 650 ms).
    #[serde(default)]
    pub min_cut_ms: u64,
    /// Caller BPM grid when onset detection finds too few beats.
    #[serde(default)]
    pub bpm: f64,
    /// Colour pulse strength 0..1 (0 = 0.55).
    #[serde(default)]
    pub pulse_strength: f64,
    /// Spectrum bars (0 = 56).
    #[serde(default)]
    pub bars: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for MusicVideoRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), source: None,
            sources: Vec::new(), music_path: None, audio_path: None,
            title: String::new(), artist: String::new(), lines: Vec::new(),
            srt_path: None, lrc_path: None, style: String::new(),
            width: 0, height: 0, duration_ms: 0, fps: 0,
            cut_every_beats: 0, min_cut_ms: 0, bpm: 0.0,
            pulse_strength: 0.0, bars: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MusicVideoResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub clips: u32,
    pub cuts_ms: Vec<u64>,
    pub beats: u32,
    pub bpm: Option<f64>,
    pub lyric_lines: u32,
    pub peak_rms: f64,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Palette { bg: [u8; 3], bg2: [u8; 3], ink: [u8; 3], a: [u8; 3], b: [u8; 3] }

fn palette(style: &str) -> Result<Palette> {
    Ok(match style {
        "" | "neon" => Palette { bg: [10, 10, 26], bg2: [34, 12, 54], ink: [248, 248, 255], a: [0, 229, 255], b: [255, 45, 149] },
        "sunset" => Palette { bg: [30, 14, 28], bg2: [82, 28, 36], ink: [255, 245, 232], a: [255, 176, 66], b: [255, 82, 96] },
        "mono" => Palette { bg: [14, 14, 16], bg2: [38, 38, 42], ink: [250, 250, 250], a: [255, 255, 255], b: [165, 165, 175] },
        "pastel" => Palette { bg: [238, 241, 250], bg2: [214, 226, 248], ink: [32, 38, 58], a: [78, 132, 255], b: [255, 118, 178] },
        other => return Err(inp(format!("unknown style {other:?} (neon|sunset|mono|pastel)"))),
    })
}

/// Pure cut plan: 0, selected beats, duration. Beats closer than
/// `min_cut_ms` to the previous cut (or to the end) are skipped.
pub fn plan_beat_cuts(
    beats_ms: &[u64],
    duration_ms: u64,
    every: u32,
    min_cut_ms: u64,
) -> Vec<u64> {
    let every = every.max(1) as usize;
    let min_cut = min_cut_ms.max(100);
    let mut cuts = vec![0];
    let mut positive = 0usize;
    for beat in beats_ms.iter().copied() {
        if beat == 0 {
            continue;
        }
        positive += 1;
        if positive % every != 0 {
            continue;
        }
        if beat >= *cuts.last().unwrap() + min_cut
            && beat + min_cut <= duration_ms
        {
            cuts.push(beat);
        }
    }
    if duration_ms > *cuts.last().unwrap() {
        cuts.push(duration_ms);
    }
    cuts
}

/// Beat pulse envelope: 1 on a beat, exponential decay after it.
pub fn pulse_at(beats_ms: &[u64], at_ms: u64) -> f64 {
    let Some(beat) = beats_ms.iter().copied().filter(|b| *b <= at_ms).max() else {
        return 0.0;
    };
    (-((at_ms - beat) as f64) / 180.0).exp()
}

fn load_lines(req: &MusicVideoRequest) -> Result<Vec<LyricLine>> {
    let mut lines = req.lines.clone();
    if let Some(p) = req.srt_path.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.extend(parse_srt_lyrics(&read_bounded_text(Path::new(p), 4 * 1024 * 1024)?)?);
    }
    if let Some(p) = req.lrc_path.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.extend(parse_lrc_lyrics(&read_bounded_text(Path::new(p), 4 * 1024 * 1024)?)?);
    }
    if lines.len() > 2000 {
        return Err(inp("music-video lyric lines cap 2000"));
    }
    for line in &lines {
        if line.end_ms <= line.start_ms || line.text.trim().is_empty() {
            return Err(inp("music-video lyric line needs text and end_ms > start_ms"));
        }
        for word in &line.words {
            if word.end_ms <= word.start_ms || word.text.trim().is_empty() {
                return Err(inp("music-video lyric word needs text and end_ms > start_ms"));
            }
        }
    }
    lines.sort_by_key(|l| l.start_ms);
    Ok(lines)
}

fn draw_wrapped(cv: &mut Canvas, text: &str, cx: f32, cy: f32, size: f32, max_w: f32, color: [u8; 3]) {
    let lines = wrap_text(cv, text, size, max_w);
    let lh = size * 1.22;
    let start = cy - lh * lines.len().saturating_sub(1) as f32 / 2.0;
    for (i, line) in lines.iter().enumerate() {
        cv.outlined_text(line, cx, start + i as f32 * lh, size, color, [8, 8, 14]);
    }
}

pub fn run_music_video(req: &MusicVideoRequest) -> Result<MusicVideoResult> {
    let action = match req.action.as_str() {
        "color-pulse" => "colour-pulse",
        other => other,
    };
    if !matches!(action, "beat-cuts" | "lyric" | "visualizer" | "colour-pulse" | "full") {
        return Err(inp(format!(
            "unknown music-video action {:?} (beat-cuts|lyric|visualizer|colour-pulse|full)",
            req.action
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("music-video needs output"));
    }
    let music = req.music_path.clone().filter(|s| !s.trim().is_empty())
        .or_else(|| req.audio_path.clone().filter(|s| !s.trim().is_empty()))
        .ok_or_else(|| inp("music-video needs music_path (caller music drives beats/visualizer)"))?;
    let music_path = PathBuf::from(&music);
    if !music_path.is_file() {
        return Err(inp(format!("music {} not found", music_path.display())));
    }
    let output = PathBuf::from(&req.output);
    check_input_output(&music_path, &output)?;
    let style_name = if req.style.is_empty() { "neon" } else { &req.style };
    let pal = palette(style_name)?;
    let lines = load_lines(req)?;
    if action == "lyric" && lines.is_empty() {
        return Err(inp("music-video lyric needs caller lines/srt_path/lrc_path (never transcribed)"));
    }

    let mut source_names = req.sources.clone();
    if let Some(s) = req.source.clone().filter(|s| !s.trim().is_empty()) {
        source_names.insert(0, s);
    }
    source_names.retain(|s| !s.trim().is_empty());
    source_names.dedup();
    if source_names.len() > 12 {
        return Err(inp("music-video sources cap 12"));
    }
    if matches!(action, "beat-cuts" | "colour-pulse" | "full") && source_names.is_empty() {
        return Err(inp(format!("music-video {action} needs source/sources caller clips")));
    }

    let rate = 22_050u32;
    let pcm = decode_pcm_mono(&music_path, rate)?;
    if pcm.is_empty() {
        return Err(DriverError::NotMeasured("music decoded to zero samples".into()));
    }
    let music_ms = pcm.len() as u64 * 1000 / rate as u64;
    if music_ms < 500 {
        return Err(DriverError::NotMeasured(format!("music is only {music_ms} ms")));
    }
    let mut notes = Vec::new();
    let want_ms = if req.duration_ms == 0 { music_ms } else { req.duration_ms };
    let capped_ms = want_ms.min(music_ms);
    if capped_ms < want_ms {
        notes.push(format!("duration capped to caller music ({music_ms} ms)"));
    }
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        capped_ms.clamp(500, 300_000),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = ((duration_ms as f64 * fps as f64) / 1000.0).round().max(1.0) as u32;

    // Deterministic onset-flux beats over 10 ms RMS buckets.
    let bucket = (rate / 100).max(1) as usize;
    let rms: Vec<f32> = pcm.chunks(bucket).map(|c| {
        (c.iter().map(|s| s * s).sum::<f32>() / c.len().max(1) as f32).sqrt()
    }).collect();
    let peak_rms = rms.iter().copied().fold(0f32, f32::max);
    if peak_rms < 0.001 {
        return Err(DriverError::NotMeasured("music is near-silent; beats/visualizer not measured".into()));
    }
    let mut beats: Vec<u64> = detect_beats_in_series(&rms, 10.0, 240, 3.0)
        .into_iter().filter(|b| *b <= duration_ms).collect();
    let mut bpm = estimate_bpm(&beats);
    if beats.len() < 2 && req.bpm > 0.0 {
        if !(30.0..=240.0).contains(&req.bpm) {
            return Err(inp("music-video bpm outside 30..=240"));
        }
        let step = (60_000.0 / req.bpm).round() as u64;
        beats = (0..=duration_ms).step_by(step.max(1) as usize).collect();
        bpm = Some(req.bpm);
        notes.push("caller BPM grid used (onset detection found too few beats)".into());
    }
    if matches!(action, "beat-cuts" | "full") && beats.len() < 2 {
        return Err(DriverError::NotMeasured(
            "fewer than two beats measured in caller music; supply bpm or clearer music".into(),
        ));
    }
    let every = if req.cut_every_beats == 0 { 2 } else { req.cut_every_beats.min(64) };
    let min_cut = if req.min_cut_ms == 0 { 650 } else { req.min_cut_ms.clamp(100, 30_000) };
    let cuts = if matches!(action, "beat-cuts" | "full") {
        plan_beat_cuts(&beats, duration_ms, every, min_cut)
    } else {
        vec![0, duration_ms]
    };
    if matches!(action, "beat-cuts" | "full") && cuts.len() < 3 {
        return Err(DriverError::NotMeasured(
            "beat plan produced no interior cut; lower min_cut_ms/cut_every_beats".into(),
        ));
    }
    let pulse_strength = if req.pulse_strength == 0.0 {
        0.55
    } else if (0.0..=1.0).contains(&req.pulse_strength) {
        req.pulse_strength
    } else {
        return Err(inp("music-video pulse_strength outside 0..=1"));
    };
    let bars = if req.bars == 0 { 56 } else { req.bars.clamp(8, 160) } as usize;
    let analysis = analyze_frames(&pcm, rate, fps, frames, bars);
    let bar_peak = analysis.iter().flat_map(|a| a.0.iter().copied()).fold(0.01f32, f32::max);

    let mut clips = Vec::new();
    for name in &source_names {
        let path = PathBuf::from(name);
        if !path.is_file() {
            return Err(inp(format!("source clip {} not found", path.display())));
        }
        check_input_output(&path, &output)?;
        clips.push(frameio::decode_clip(&path, w, h)?);
    }
    if clips.is_empty() {
        notes.push("no caller clip: drawn gradient background".into());
    }
    notes.push("beats are deterministic onset-flux, not a trained tracker".into());
    if !lines.is_empty() {
        notes.push("lyrics/timings are caller-supplied, never transcribed".into());
    }

    let title = req.title.clone();
    let artist = req.artist.clone();
    let action_owned = action.to_string();
    let render = |frame: u32| -> Vec<u8> {
        let at_ms = frame as u64 * 1000 / fps.max(1) as u64;
        let seg = cuts.windows(2).position(|c| at_ms >= c[0] && at_ms < c[1])
            .unwrap_or(cuts.len().saturating_sub(2));
        let seg_start = cuts.get(seg).copied().unwrap_or(0);
        let seg_end = cuts.get(seg + 1).copied().unwrap_or(duration_ms);
        let seg_prog = if seg_end > seg_start {
            (at_ms.saturating_sub(seg_start)) as f64 / (seg_end - seg_start) as f64
        } else { 0.0 };
        let mut cv = Canvas::new(w, h, [pal.bg[0], pal.bg[1], pal.bg[2], 255]);
        // Vertical gradient backdrop (also the no-clip base).
        for y in 0..h {
            let t = y as f32 / h.max(1) as f32;
            let c = [
                (pal.bg[0] as f32 + (pal.bg2[0] as f32 - pal.bg[0] as f32) * t) as u8,
                (pal.bg[1] as f32 + (pal.bg2[1] as f32 - pal.bg[1] as f32) * t) as u8,
                (pal.bg[2] as f32 + (pal.bg2[2] as f32 - pal.bg[2] as f32) * t) as u8,
            ];
            cv.rect(0.0, y as f32, w as f32, y as f32 + 1.0, c, 1.0);
        }
        if !clips.is_empty() {
            let clip = &clips[seg % clips.len()];
            let local_ms = at_ms.saturating_sub(seg_start)
                + (seg as u64 * 700) % clip.duration_ms.max(1);
            let idx = ((local_ms as f64 * clip.fps / 1000.0) as usize)
                .min(clip.frames.len().saturating_sub(1));
            let rgba = Canvas::from_rgb(clip.width, clip.height, &clip.frames[idx]).px;
            // Subtle push-in inside each beat segment.
            let zoom = 1.0 + 0.055 * ease_out(seg_prog);
            cv.blit_rgba(&rgba, clip.width, clip.height, 0.0, 0.0, w as f32, h as f32,
                "cover", zoom, 0.0, 0.0, 1.0);
            if matches!(action_owned.as_str(), "lyric" | "visualizer") {
                cv.rect(0.0, 0.0, w as f32, h as f32, pal.bg, 0.28);
            }
        }

        let pulse = pulse_at(&beats, at_ms);
        if matches!(action_owned.as_str(), "colour-pulse" | "full") {
            let a = (pulse * pulse_strength * 0.34) as f32;
            if a > 0.003 {
                cv.rect(0.0, 0.0, w as f32, h as f32, pal.b, a);
                let r = h as f32 * (0.18 + 0.34 * (1.0 - pulse) as f32);
                cv.ring(w as f32 / 2.0, h as f32 / 2.0, r, 5.0, pal.a,
                    (pulse * pulse_strength) as f32);
            }
            // Cut flash on the first frames of a segment.
            if seg > 0 && at_ms.saturating_sub(seg_start) < 90 {
                cv.rect(0.0, 0.0, w as f32, h as f32, [255, 255, 255], 0.16);
            }
        }

        if matches!(action_owned.as_str(), "visualizer" | "full") {
            if let Some((spec, _rms, bass)) = analysis.get(frame as usize) {
                let base = h as f32 * 0.94;
                let bw = w as f32 * 0.92 / bars as f32;
                for (i, v) in spec.iter().enumerate() {
                    let bh = (v / bar_peak).clamp(0.0, 1.0) * h as f32 * 0.30
                        * (1.0 + *bass * 0.35);
                    let x = w as f32 * 0.04 + i as f32 * bw;
                    let c = if i % 2 == 0 { pal.a } else { pal.b };
                    cv.rounded_rect(x + 1.0, base - bh.max(3.0), x + bw - 1.0, base, 3.0, c, 0.88);
                }
            }
        }

        if matches!(action_owned.as_str(), "lyric" | "full") {
            if let Some(line) = lines.iter().find(|l| at_ms >= l.start_ms && at_ms < l.end_ms) {
                let size = (h as f32 * 0.072).clamp(24.0, 84.0);
                cv.rounded_rect(w as f32 * 0.07, h as f32 * 0.66,
                    w as f32 * 0.93, h as f32 * 0.84, 18.0, [5, 5, 12], 0.58);
                draw_wrapped(&mut cv, &line.text, w as f32 / 2.0, h as f32 * 0.75,
                    size, w as f32 * 0.80, pal.ink);
                // Word highlight: caller words, else proportional
                // progress bar (labelled in notes by caller data).
                if let Some(word) = line.words.iter()
                    .find(|x| at_ms >= x.start_ms && at_ms < x.end_ms)
                {
                    cv.text(&word.text, w as f32 / 2.0, h as f32 * 0.885,
                        size * 0.52, pal.a);
                } else {
                    let p = (at_ms - line.start_ms) as f32
                        / (line.end_ms - line.start_ms).max(1) as f32;
                    cv.rect(w as f32 * 0.18, h as f32 * 0.865,
                        w as f32 * (0.18 + 0.64 * p), h as f32 * 0.878, pal.a, 0.95);
                }
            }
        }

        if at_ms < 2600 && (!title.trim().is_empty() || !artist.trim().is_empty()) {
            let fade = if at_ms > 2100 { 1.0 - (at_ms - 2100) as f32 / 500.0 } else { 1.0 };
            cv.rounded_rect(w as f32 * 0.16, h as f32 * 0.36,
                w as f32 * 0.84, h as f32 * 0.62, 22.0, [5, 5, 12], 0.62 * fade);
            if !title.trim().is_empty() {
                draw_wrapped(&mut cv, &title, w as f32 / 2.0, h as f32 * 0.46,
                    (h as f32 * 0.085).clamp(28.0, 96.0), w as f32 * 0.62, pal.ink);
            }
            if !artist.trim().is_empty() {
                cv.text(&artist, w as f32 / 2.0, h as f32 * 0.565,
                    (h as f32 * 0.042).clamp(18.0, 48.0), pal.a);
            }
        }
        cv.px
    };

    encode_rgba(&output, w, h, fps, frames, false, "qtrle", Some(&music_path), render)?;
    let info = probe_media(&output)?;
    Ok(MusicVideoResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        clips: clips.len() as u32,
        cuts_ms: cuts,
        beats: beats.len() as u32,
        bpm,
        lyric_lines: lines.len() as u32,
        peak_rms: peak_rms as f64,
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
    fn beat_cut_plan_and_pulse() {
        let beats: Vec<u64> = (0..=16).map(|i| i * 500).collect();
        assert_eq!(plan_beat_cuts(&beats, 8000, 2, 650),
            vec![0, 1000, 2000, 3000, 4000, 5000, 6000, 7000, 8000]);
        assert_eq!(plan_beat_cuts(&beats, 8000, 1, 1200),
            vec![0, 1500, 3000, 4500, 6000, 8000]);
        assert!((pulse_at(&beats, 1000) - 1.0).abs() < 1e-9);
        assert!(pulse_at(&beats, 1400) < pulse_at(&beats, 1100));
        assert_eq!(pulse_at(&[], 100), 0.0);
    }

    #[test]
    fn refusals_are_named() {
        let no_music = run_music_video(&MusicVideoRequest {
            action: "full".into(), output: "x.mp4".into(),
            sources: vec!["a.mp4".into()], ..Default::default()
        });
        assert!(format!("{:?}", no_music.unwrap_err()).contains("music_path"));
        let bad = run_music_video(&MusicVideoRequest {
            action: "bogus".into(), output: "x.mp4".into(), ..Default::default()
        });
        assert!(bad.is_err());
    }
}
