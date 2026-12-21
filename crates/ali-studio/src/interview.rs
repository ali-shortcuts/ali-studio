//! Multi-round-13 Round AL: interview edit, native Rust.
//!
//! Two caller cameras are auto-switched by measured audio level
//! (RMS windows, hold/hysteresis), with lower thirds and quote
//! cards from a caller transcript. Speakers are never identified
//! or transcribed by a model; camera assignment is level-based
//! and labelled as such.

use crate::driver_common::{check_input_output, DriverError};
use crate::frameio;
use crate::meme::wrap_text;
use crate::raster::{check_canvas, decode_pcm_mono, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InterviewLine {
    /// "a" | "b" (also accepts host/guest and caller names).
    #[serde(default)]
    pub speaker: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    #[serde(default)]
    pub quote: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterviewRequest {
    /// auto-switch | lower-thirds | quote-cards | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub cam_a: Option<String>,
    #[serde(default)]
    pub cam_b: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub audio_a: Option<String>,
    #[serde(default)]
    pub audio_b: Option<String>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub name_a: String,
    #[serde(default)]
    pub role_a: String,
    #[serde(default)]
    pub name_b: String,
    #[serde(default)]
    pub role_b: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub lines: Vec<InterviewLine>,
    /// studio | news | minimal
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
    /// Minimum shot length (0 = 1400 ms).
    #[serde(default)]
    pub switch_hold_ms: u64,
    /// Louder-camera ratio needed to switch (0 = 1.45).
    #[serde(default)]
    pub threshold_ratio: f64,
    /// Caller sync offset applied to camera B.
    #[serde(default)]
    pub offset_b_ms: i64,
    #[serde(default)]
    pub show_pip: Option<bool>,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for InterviewRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), cam_a: None, cam_b: None,
            source: None, audio_a: None, audio_b: None, audio_path: None,
            name_a: String::new(), role_a: String::new(), name_b: String::new(),
            role_b: String::new(), title: String::new(), lines: Vec::new(),
            style: String::new(), width: 0, height: 0, duration_ms: 0, fps: 0,
            switch_hold_ms: 0, threshold_ratio: 0.0, offset_b_ms: 0,
            show_pip: None, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SwitchSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    /// "a" | "b"
    pub camera: String,
    pub speaker: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InterviewResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub switches: Vec<SwitchSegment>,
    pub speaker_a_ms: u64,
    pub speaker_b_ms: u64,
    pub quote_cards: u32,
    pub transcript_lines: u32,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Palette { bg: [u8; 3], panel: [u8; 3], ink: [u8; 3], muted: [u8; 3], a: [u8; 3], b: [u8; 3] }

fn palette(style: &str) -> Result<Palette> {
    Ok(match style {
        "" | "studio" => Palette { bg: [16, 18, 28], panel: [28, 32, 48], ink: [248, 248, 252], muted: [178, 186, 205], a: [64, 196, 255], b: [255, 176, 66] },
        "news" => Palette { bg: [10, 18, 38], panel: [18, 34, 68], ink: [255, 255, 255], muted: [190, 205, 230], a: [255, 72, 72], b: [255, 210, 80] },
        "minimal" => Palette { bg: [244, 245, 248], panel: [255, 255, 255], ink: [28, 32, 42], muted: [96, 104, 120], a: [42, 110, 220], b: [220, 92, 60] },
        other => return Err(inp(format!("unknown style {other:?} (studio|news|minimal)"))),
    })
}

/// Pure auto-switch plan from equal-length RMS window series.
/// A switch needs the other camera louder by `ratio`, above a
/// small noise floor, and the current shot at least `hold_ms`.
pub fn plan_switches(
    levels_a: &[f32],
    levels_b: &[f32],
    window_ms: u64,
    duration_ms: u64,
    hold_ms: u64,
    ratio: f64,
) -> Vec<SwitchSegment> {
    let n = levels_a.len().min(levels_b.len());
    if n == 0 || duration_ms == 0 {
        return Vec::new();
    }
    let ratio = if ratio > 1.0 { ratio } else { 1.45 };
    let hold = hold_ms.max(window_ms);
    // Light smoothing (3 windows) so syllables do not flicker.
    let smooth = |levels: &[f32], i: usize| -> f64 {
        let lo = i.saturating_sub(1);
        let hi = (i + 2).min(n);
        levels[lo..hi].iter().map(|v| *v as f64).sum::<f64>() / (hi - lo) as f64
    };
    let mut current = if smooth(levels_b, 0) > smooth(levels_a, 0) * ratio { 1 } else { 0 };
    let mut start = 0u64;
    let mut out: Vec<SwitchSegment> = Vec::new();
    for i in 1..n {
        let at = i as u64 * window_ms;
        if at >= duration_ms {
            break;
        }
        let (a, b) = (smooth(levels_a, i), smooth(levels_b, i));
        let candidate = if b > a * ratio && b > 0.008 {
            Some(1)
        } else if a > b * ratio && a > 0.008 {
            Some(0)
        } else {
            None
        };
        if let Some(c) = candidate {
            if c != current && at.saturating_sub(start) >= hold {
                out.push(SwitchSegment {
                    start_ms: start,
                    end_ms: at,
                    camera: if current == 0 { "a".into() } else { "b".into() },
                    speaker: String::new(),
                });
                current = c;
                start = at;
            }
        }
    }
    out.push(SwitchSegment {
        start_ms: start,
        end_ms: duration_ms,
        camera: if current == 0 { "a".into() } else { "b".into() },
        speaker: String::new(),
    });
    // Merge a too-short tail into the previous shot.
    if out.len() > 1 {
        let tail_len = out.last().map(|s| s.end_ms - s.start_ms).unwrap_or(0);
        if tail_len < hold / 2 {
            let tail = out.pop().unwrap();
            if let Some(prev) = out.last_mut() {
                prev.end_ms = tail.end_ms;
            }
        }
    }
    out
}

fn rms_windows(pcm: &[f32], rate: u32, window_ms: u64, duration_ms: u64) -> Vec<f32> {
    let win = ((rate as u64 * window_ms / 1000).max(1)) as usize;
    let count = ((duration_ms + window_ms - 1) / window_ms).max(1) as usize;
    (0..count).map(|i| {
        let start = i * win;
        if start >= pcm.len() {
            return 0.0;
        }
        let end = (start + win).min(pcm.len());
        (pcm[start..end].iter().map(|s| s * s).sum::<f32>()
            / (end - start).max(1) as f32).sqrt()
    }).collect()
}

fn speaker_is_b(speaker: &str, name_a: &str, name_b: &str) -> Option<bool> {
    let s = speaker.trim().to_ascii_lowercase();
    if matches!(s.as_str(), "b" | "guest" | "cam_b" | "camera_b" | "2") {
        return Some(true);
    }
    if matches!(s.as_str(), "a" | "host" | "cam_a" | "camera_a" | "1") {
        return Some(false);
    }
    if !name_b.trim().is_empty() && speaker.trim() == name_b.trim() {
        return Some(true);
    }
    if !name_a.trim().is_empty() && speaker.trim() == name_a.trim() {
        return Some(false);
    }
    None
}

fn draw_wrapped(cv: &mut Canvas, text: &str, cx: f32, cy: f32, size: f32, max_w: f32, color: [u8; 3]) {
    let lines = wrap_text(cv, text, size, max_w);
    let lh = size * 1.24;
    let start = cy - lh * lines.len().saturating_sub(1) as f32 / 2.0;
    for (i, line) in lines.iter().enumerate() {
        cv.text(line, cx, start + i as f32 * lh, size, color);
    }
}

fn lower_third(
    cv: &mut Canvas, pal: &Palette, name: &str, role: &str,
    accent: [u8; 3], prog: f64,
) {
    if name.trim().is_empty() && role.trim().is_empty() {
        return;
    }
    let (w, h) = (cv.w as f32, cv.h as f32);
    let slide = ease_out(prog.clamp(0.0, 1.0)) as f32;
    let x0 = w * 0.055 - (1.0 - slide) * w * 0.08;
    let y0 = h * 0.76;
    cv.rounded_rect(x0, y0, x0 + w * 0.46, y0 + h * 0.15, 14.0, pal.panel, 0.92);
    cv.rect(x0, y0, x0 + w * 0.012, y0 + h * 0.15, accent, 1.0);
    let shown_name = if name.trim().is_empty() { "Speaker" } else { name };
    cv.text(shown_name, x0 + w * 0.24, y0 + h * 0.052,
        (h * 0.052).clamp(22.0, 64.0), pal.ink);
    if !role.trim().is_empty() {
        cv.text(role, x0 + w * 0.24, y0 + h * 0.108,
            (h * 0.034).clamp(16.0, 42.0), pal.muted);
    }
}

pub fn run_interview(req: &InterviewRequest) -> Result<InterviewResult> {
    let action = req.action.as_str();
    if !matches!(action, "auto-switch" | "lower-thirds" | "quote-cards" | "full") {
        return Err(inp(format!(
            "unknown interview action {action:?} (auto-switch|lower-thirds|quote-cards|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("interview needs output"));
    }
    if req.lines.len() > 2000 {
        return Err(inp("interview transcript lines cap 2000"));
    }
    for line in &req.lines {
        if line.end_ms <= line.start_ms || line.text.trim().is_empty() {
            return Err(inp("interview line needs text and end_ms > start_ms"));
        }
    }
    let style_name = if req.style.is_empty() { "studio" } else { &req.style };
    let pal = palette(style_name)?;
    let output = PathBuf::from(&req.output);
    let cam_a_name = req.cam_a.clone().filter(|s| !s.trim().is_empty())
        .or_else(|| req.source.clone().filter(|s| !s.trim().is_empty()));
    let cam_b_name = req.cam_b.clone().filter(|s| !s.trim().is_empty());
    if matches!(action, "auto-switch" | "full") && (cam_a_name.is_none() || cam_b_name.is_none()) {
        return Err(inp(format!("interview {action} needs cam_a and cam_b caller cameras")));
    }
    if action == "lower-thirds"
        && req.name_a.trim().is_empty() && req.name_b.trim().is_empty()
    {
        return Err(inp("interview lower-thirds needs name_a and/or name_b"));
    }
    let quote_lines: Vec<&InterviewLine> = if action == "quote-cards" {
        req.lines.iter().collect()
    } else {
        req.lines.iter().filter(|l| l.quote).collect()
    };
    if action == "quote-cards" && quote_lines.is_empty() {
        return Err(inp("interview quote-cards needs caller transcript lines (never transcribed)"));
    }

    let (w, h, fps) = {
        let (w, h, _, fps) = check_canvas(
            if req.width == 0 { 1280 } else { req.width },
            if req.height == 0 { 720 } else { req.height },
            4000,
            if req.fps == 0 { 30 } else { req.fps },
        )?;
        (w, h, fps)
    };

    let mut clips: Vec<Option<frameio::ClipFrames>> = Vec::new();
    let mut cam_paths: Vec<Option<PathBuf>> = Vec::new();
    for name in [&cam_a_name, &cam_b_name] {
        match name {
            Some(n) => {
                let p = PathBuf::from(n);
                if !p.is_file() {
                    return Err(inp(format!("camera {} not found", p.display())));
                }
                check_input_output(&p, &output)?;
                clips.push(Some(frameio::decode_clip(&p, w, h)?));
                cam_paths.push(Some(p));
            }
            None => {
                clips.push(None);
                cam_paths.push(None);
            }
        }
    }
    let clip_ms = clips.iter().flatten().map(|c| c.duration_ms).min().unwrap_or(0);
    let last_line_ms = req.lines.iter().map(|l| l.end_ms).max().unwrap_or(0);
    let want_ms = if req.duration_ms > 0 {
        req.duration_ms
    } else if clip_ms > 0 {
        clip_ms
    } else {
        (last_line_ms + 1000).max(4000)
    };
    let duration_ms = if clip_ms > 0 { want_ms.min(clip_ms) } else { want_ms }
        .clamp(500, 300_000);
    let (_, _, duration_ms, _) = check_canvas(w, h, duration_ms, fps)?;
    let frames = ((duration_ms as f64 * fps as f64) / 1000.0).round().max(1.0) as u32;

    // Audio levels per camera (separate caller audio wins).
    let audio_names = [
        req.audio_a.clone().filter(|s| !s.trim().is_empty())
            .or_else(|| cam_a_name.clone()),
        req.audio_b.clone().filter(|s| !s.trim().is_empty())
            .or_else(|| cam_b_name.clone()),
    ];
    let rate = 16_000u32;
    let window_ms = 100u64;
    let mut levels: Vec<Vec<f32>> = Vec::new();
    let mut audio_paths: Vec<Option<PathBuf>> = Vec::new();
    for name in &audio_names {
        match name {
            Some(n) => {
                let p = PathBuf::from(n);
                check_input_output(&p, &output)?;
                match decode_pcm_mono(&p, rate) {
                    Ok(pcm) => {
                        levels.push(rms_windows(&pcm, rate, window_ms, duration_ms));
                        audio_paths.push(Some(p));
                    }
                    Err(_) => {
                        levels.push(vec![0.0; (duration_ms / window_ms).max(1) as usize]);
                        audio_paths.push(None);
                    }
                }
            }
            None => {
                levels.push(vec![0.0; (duration_ms / window_ms).max(1) as usize]);
                audio_paths.push(None);
            }
        }
    }
    let hold = if req.switch_hold_ms == 0 { 1400 } else { req.switch_hold_ms.clamp(300, 30_000) };
    let ratio = if req.threshold_ratio == 0.0 {
        1.45
    } else if (1.01..=10.0).contains(&req.threshold_ratio) {
        req.threshold_ratio
    } else {
        return Err(inp("interview threshold_ratio outside 1.01..=10"));
    };
    let mut notes = vec![
        "auto-switch is measured audio level only; speakers are not identified".into(),
        "cameras are assumed caller-synced (offset_b_ms shifts camera B)".into(),
    ];
    let mut switches = if matches!(action, "auto-switch" | "full") {
        let peak_a = levels[0].iter().copied().fold(0f32, f32::max);
        let peak_b = levels[1].iter().copied().fold(0f32, f32::max);
        if peak_a < 0.008 && peak_b < 0.008 {
            return Err(DriverError::NotMeasured(
                "both camera audios are near-silent; auto-switch not measured".into(),
            ));
        }
        plan_switches(&levels[0], &levels[1], window_ms, duration_ms, hold, ratio)
    } else if clips[1].is_some() && action == "lower-thirds" {
        // Alternate lower-third showcases when both cams exist.
        let half = duration_ms / 2;
        vec![
            SwitchSegment { start_ms: 0, end_ms: half, camera: "a".into(), speaker: String::new() },
            SwitchSegment { start_ms: half, end_ms: duration_ms, camera: "b".into(), speaker: String::new() },
        ]
    } else {
        vec![SwitchSegment {
            start_ms: 0, end_ms: duration_ms,
            camera: if clips[0].is_some() { "a".into() } else { "b".into() },
            speaker: String::new(),
        }]
    };
    for seg in &mut switches {
        seg.speaker = if seg.camera == "b" {
            if req.name_b.trim().is_empty() { "Guest".into() } else { req.name_b.clone() }
        } else if req.name_a.trim().is_empty() {
            "Host".into()
        } else {
            req.name_a.clone()
        };
    }
    let speaker_a_ms: u64 = switches.iter().filter(|s| s.camera == "a")
        .map(|s| s.end_ms - s.start_ms).sum();
    let speaker_b_ms: u64 = switches.iter().filter(|s| s.camera == "b")
        .map(|s| s.end_ms - s.start_ms).sum();
    if !req.lines.is_empty() {
        notes.push("transcript/quote cards are caller-supplied, never transcribed".into());
    }

    // Interview audio is always pre-mixed/padded 1 s past the
    // render: encode_rgba muxes with -shortest, and an audio
    // stream ending first breaks the raw-video pipe.
    let mut mix_path: Option<PathBuf> = None;
    let mut audio_source: Option<PathBuf> = None;
    let caller_audio = req.audio_path.clone()
        .filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    let inputs: Vec<PathBuf> = if let Some(a) = caller_audio {
        vec![a]
    } else {
        match (&audio_paths[0], &audio_paths[1]) {
            (Some(a), Some(b)) if a != b => vec![a.clone(), b.clone()],
            (Some(a), _) => vec![a.clone()],
            (_, Some(b)) => vec![b.clone()],
            _ => Vec::new(),
        }
    };
    if inputs.is_empty() {
        notes.push("no caller audio decoded; silent render".into());
    } else {
        let mix = output.with_extension("interview-mix.wav");
        let padded_s = duration_ms as f64 / 1000.0 + 1.0;
        let mut args: Vec<String> = vec!["-y".into(), "-v".into(), "error".into()];
        for input in &inputs {
            args.push("-i".into());
            args.push(input.to_string_lossy().into_owned());
        }
        let filter = if inputs.len() == 2 {
            format!("[0:a][1:a]amix=inputs=2:normalize=0,loudnorm=I=-16:TP=-1.5:LRA=11,apad,atrim=0:{padded_s:.3}[a]")
        } else {
            format!("[0:a]loudnorm=I=-16:TP=-1.5:LRA=11,apad,atrim=0:{padded_s:.3}[a]")
        };
        args.extend([
            "-filter_complex".into(), filter,
            "-map".into(), "[a]".into(),
            "-t".into(), format!("{padded_s:.3}"),
            mix.to_string_lossy().into_owned(),
        ]);
        run_ffmpeg(&args, "interview audio mix")?;
        notes.push(if inputs.len() == 2 {
            "both camera audios mixed, loudnorm -16 LUFS".into()
        } else {
            "caller audio loudnorm -16 LUFS".into()
        });
        audio_source = Some(mix.clone());
        mix_path = Some(mix);
    }

    let show_pip = req.show_pip.unwrap_or(matches!(action, "auto-switch" | "full"));
    let name_a = if req.name_a.trim().is_empty() { "Host".to_string() } else { req.name_a.clone() };
    let name_b = if req.name_b.trim().is_empty() { "Guest".to_string() } else { req.name_b.clone() };
    let role_a = req.role_a.clone();
    let role_b = req.role_b.clone();
    let title = req.title.clone();
    let all_lines = req.lines.clone();
    let action_owned = action.to_string();
    let offset_b = req.offset_b_ms;

    let render = |frame: u32| -> Vec<u8> {
        let at_ms = frame as u64 * 1000 / fps.max(1) as u64;
        let seg = switches.iter().find(|s| at_ms >= s.start_ms && at_ms < s.end_ms)
            .or_else(|| switches.last());
        let active_b = seg.map(|s| s.camera == "b").unwrap_or(false);
        let seg_start = seg.map(|s| s.start_ms).unwrap_or(0);
        let mut cv = Canvas::new(w, h, [pal.bg[0], pal.bg[1], pal.bg[2], 255]);
        let draw_cam = |cv: &mut Canvas, idx: usize, x0: f32, y0: f32, x1: f32, y1: f32| {
            if let Some(clip) = &clips[idx] {
                let shifted = if idx == 1 {
                    (at_ms as i64 + offset_b).clamp(0, clip.duration_ms as i64) as u64
                } else {
                    at_ms.min(clip.duration_ms)
                };
                let fi = ((shifted as f64 * clip.fps / 1000.0) as usize)
                    .min(clip.frames.len().saturating_sub(1));
                let rgba = Canvas::from_rgb(clip.width, clip.height, &clip.frames[fi]).px;
                cv.blit_rgba(&rgba, clip.width, clip.height, x0, y0, x1, y1,
                    "cover", 1.0, 0.0, 0.0, 1.0);
            }
        };
        let active_idx = if active_b && clips[1].is_some() { 1 } else { 0 };
        if clips[active_idx].is_some() {
            draw_cam(&mut cv, active_idx, 0.0, 0.0, w as f32, h as f32);
        } else {
            // Drawn studio backdrop for quote-card-only renders.
            for y in 0..h {
                let t = y as f32 / h.max(1) as f32;
                cv.rect(0.0, y as f32, w as f32, y as f32 + 1.0,
                    [pal.bg[0], pal.bg[1], pal.bg[2]], 1.0 - t * 0.25);
            }
            cv.disc(w as f32 * 0.82, h as f32 * 0.20, h as f32 * 0.16, pal.a, 0.20);
            cv.disc(w as f32 * 0.14, h as f32 * 0.82, h as f32 * 0.20, pal.b, 0.18);
        }
        if show_pip && clips[0].is_some() && clips[1].is_some() {
            let other = 1 - active_idx;
            let pw = w as f32 * 0.24;
            let ph = pw * 9.0 / 16.0;
            let (x0, y0) = (w as f32 * 0.735, h as f32 * 0.055);
            cv.rounded_rect(x0 - 5.0, y0 - 5.0, x0 + pw + 5.0, y0 + ph + 5.0,
                12.0, pal.panel, 0.95);
            draw_cam(&mut cv, other, x0, y0, x0 + pw, y0 + ph);
            let label = if other == 1 { &name_b } else { &name_a };
            cv.text(label, x0 + pw / 2.0, y0 + ph + h as f32 * 0.028,
                (h as f32 * 0.030).clamp(14.0, 34.0), pal.ink);
        }

        if !title.trim().is_empty() && at_ms < 2800 {
            cv.rounded_rect(w as f32 * 0.18, h as f32 * 0.055,
                w as f32 * 0.82, h as f32 * 0.17, 16.0, pal.panel, 0.90);
            draw_wrapped(&mut cv, &title, w as f32 / 2.0, h as f32 * 0.112,
                (h as f32 * 0.052).clamp(22.0, 64.0), w as f32 * 0.58, pal.ink);
        }

        let active_line = all_lines.iter()
            .find(|l| at_ms >= l.start_ms && at_ms < l.end_ms);
        let quote_active = active_line.filter(|l| {
            action_owned == "quote-cards" || l.quote
        });
        if let Some(line) = quote_active {
            let is_b = speaker_is_b(&line.speaker, &name_a, &name_b)
                .unwrap_or(active_b);
            let accent = if is_b { pal.b } else { pal.a };
            let speaker = if is_b { &name_b } else { &name_a };
            let prog = ((at_ms - line.start_ms) as f64 / 450.0).min(1.0);
            let slide = ease_out(prog) as f32;
            let y0 = h as f32 * (0.58 + (1.0 - slide) * 0.05);
            cv.rounded_rect(w as f32 * 0.10, y0, w as f32 * 0.90,
                h as f32 * 0.90, 20.0, pal.panel, 0.96);
            cv.rect(w as f32 * 0.10, y0, w as f32 * 0.118, h as f32 * 0.90, accent, 1.0);
            cv.text("“", w as f32 * 0.16, y0 + h as f32 * 0.075,
                (h as f32 * 0.11).clamp(36.0, 120.0), accent);
            draw_wrapped(&mut cv, &line.text, w as f32 * 0.53, y0 + h as f32 * 0.14,
                (h as f32 * 0.052).clamp(22.0, 64.0), w as f32 * 0.66, pal.ink);
            cv.text(&format!("— {speaker}"), w as f32 * 0.53, h as f32 * 0.855,
                (h as f32 * 0.034).clamp(16.0, 42.0), accent);
        } else if matches!(action_owned.as_str(), "lower-thirds" | "full" | "auto-switch") {
            let since = at_ms.saturating_sub(seg_start);
            if since < 3600 || action_owned == "lower-thirds" {
                let prog = (since as f64 / 450.0).min(1.0);
                if active_b {
                    lower_third(&mut cv, &pal, &name_b, &role_b, pal.b, prog);
                } else {
                    lower_third(&mut cv, &pal, &name_a, &role_a, pal.a, prog);
                }
            }
            if let Some(line) = active_line {
                // Caller transcript caption strip.
                cv.rounded_rect(w as f32 * 0.14, h as f32 * 0.895,
                    w as f32 * 0.86, h as f32 * 0.965, 12.0, [5, 5, 10], 0.72);
                draw_wrapped(&mut cv, &line.text, w as f32 / 2.0, h as f32 * 0.93,
                    (h as f32 * 0.036).clamp(16.0, 44.0), w as f32 * 0.66, [255, 255, 255]);
            }
        }
        cv.px
    };

    let encode = encode_rgba(
        &output, w, h, fps, frames, false, "qtrle",
        audio_source.as_deref(), render,
    );
    if let Some(mix) = &mix_path {
        let _ = std::fs::remove_file(mix);
    }
    encode?;
    let info = probe_media(&output)?;
    Ok(InterviewResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        switches,
        speaker_a_ms,
        speaker_b_ms,
        quote_cards: quote_lines.len() as u32,
        transcript_lines: req.lines.len() as u32,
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
    fn switch_plan_follows_louder_camera() {
        // A loud 0-3s, B loud 3-6s, A loud 6-8s (100 ms windows).
        let mut a = vec![0.02f32; 80];
        let mut b = vec![0.02f32; 80];
        for i in 0..30 { a[i] = 0.30; }
        for i in 30..60 { b[i] = 0.30; }
        for i in 60..80 { a[i] = 0.30; }
        let plan = plan_switches(&a, &b, 100, 8000, 1400, 1.45);
        assert_eq!(plan.len(), 3, "{plan:?}");
        assert_eq!(plan[0].camera, "a");
        assert_eq!(plan[1].camera, "b");
        assert!((2900..=3300).contains(&plan[1].start_ms), "{plan:?}");
        assert_eq!(plan[2].camera, "a");
        // Equal levels never switch.
        let flat = plan_switches(&vec![0.2; 50], &vec![0.2; 50], 100, 5000, 1400, 1.45);
        assert_eq!(flat.len(), 1);
    }

    #[test]
    fn refusals_are_named() {
        let one_cam = run_interview(&InterviewRequest {
            action: "auto-switch".into(), output: "x.mp4".into(),
            cam_a: Some("a.mp4".into()), ..Default::default()
        });
        assert!(format!("{:?}", one_cam.unwrap_err()).contains("cam_a and cam_b"));
        let no_quotes = run_interview(&InterviewRequest {
            action: "quote-cards".into(), output: "x.mp4".into(),
            ..Default::default()
        });
        assert!(format!("{:?}", no_quotes.unwrap_err()).contains("caller transcript"));
    }
}
