//! Multi-round-9 Round AA: fitness pack, native Rust.
//! Caller exercises (never invented): interval timer with
//! work/rest phases, exercise cards, progress counter
//! (exercise x/y, round, elapsed/remaining), synthesized cue
//! beeps (countdown + start/end tones — beeps, not voice)
//! ducking caller music via sidechain. No weights.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::meme::wrap_text;
use crate::raster::{check_canvas, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Exercise {
    pub name: String,
    /// Work seconds (0 = 30).
    #[serde(default)]
    pub work_s: u64,
    /// Rest seconds after (0 = request default).
    #[serde(default)]
    pub rest_s: u64,
    #[serde(default)]
    pub reps: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FitnessRequest {
    /// full | timer | cards
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub music_path: Option<String>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub exercises: Vec<Exercise>,
    #[serde(default)]
    pub rounds: u32,
    /// Default rest seconds (0 = 15).
    #[serde(default)]
    pub rest_s: u64,
    /// Prepare countdown seconds (0 = 5, max 30).
    #[serde(default)]
    pub prepare_s: u64,
    /// energy | calm | minimal
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for FitnessRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), source: None, music_path: None,
            output: String::new(), title: String::new(), exercises: Vec::new(),
            rounds: 0, rest_s: 0, prepare_s: 0, style: String::new(),
            width: 0, height: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FitnessResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub exercises: u32,
    pub rounds: u32,
    pub work_s: u64,
    pub rest_s: u64,
    pub beeps: u32,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], work: [u8; 3], rest: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "energy" => Style { bg: [16, 18, 26, 255], panel: [28, 32, 44], ink: [248, 248, 252], work: [255, 90, 60], rest: [60, 200, 160] },
        "calm" => Style { bg: [20, 30, 40, 255], panel: [32, 46, 60], ink: [240, 248, 252], work: [90, 180, 255], rest: [150, 220, 190] },
        "minimal" => Style { bg: [246, 247, 249, 255], panel: [255, 255, 255], ink: [26, 28, 34], work: [220, 70, 50], rest: [40, 160, 110] },
        other => return Err(inp(format!("unknown style {other:?} (energy|calm|minimal)"))),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Phase {
    pub kind: String, // prepare | work | rest | done
    pub exercise: usize,
    pub round: u32,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Interval timeline: prepare, then per round/exercise work
/// (+rest except after the very last), then done card. Pure.
pub fn plan_phases(exercises: &[Exercise], rounds: u32, rest_default: u64, prepare_s: u64) -> Vec<Phase> {
    let rounds = rounds.max(1);
    let mut phases = Vec::new();
    let mut cursor = 0u64;
    if prepare_s > 0 {
        phases.push(Phase { kind: "prepare".into(), exercise: 0, round: 1, start_ms: 0, end_ms: prepare_s * 1000 });
        cursor = prepare_s * 1000;
    }
    let total = exercises.len() * rounds as usize;
    let mut done = 0usize;
    for round in 1..=rounds {
        for (i, ex) in exercises.iter().enumerate() {
            let work = if ex.work_s == 0 { 30 } else { ex.work_s.min(3600) };
            phases.push(Phase {
                kind: "work".into(), exercise: i, round,
                start_ms: cursor, end_ms: cursor + work * 1000,
            });
            cursor += work * 1000;
            done += 1;
            if done < total {
                let rest = if ex.rest_s == 0 { rest_default } else { ex.rest_s.min(3600) };
                if rest > 0 {
                    phases.push(Phase {
                        kind: "rest".into(), exercise: i, round,
                        start_ms: cursor, end_ms: cursor + rest * 1000,
                    });
                    cursor += rest * 1000;
                }
            }
        }
    }
    phases.push(Phase { kind: "done".into(), exercise: exercises.len().saturating_sub(1), round: rounds, start_ms: cursor, end_ms: cursor + 3000 });
    phases
}

/// Cue beep times + frequencies: 3-2-1 countdown before each
/// work phase, high tone at work start, low tone at rest/done.
pub fn cue_beeps(phases: &[Phase]) -> Vec<(u64, f64, u64)> {
    let mut beeps = Vec::new();
    for p in phases {
        match p.kind.as_str() {
            "work" => {
                for k in 1..=3u64 {
                    if p.start_ms >= k * 1000 {
                        beeps.push((p.start_ms - k * 1000, 880.0, 160));
                    }
                }
                beeps.push((p.start_ms, 1320.0, 420));
            }
            "rest" | "done" => beeps.push((p.start_ms, 587.0, 420)),
            _ => {}
        }
    }
    beeps.sort_by_key(|b| b.0);
    beeps
}

/// Synthesize cue beeps to a stereo WAV (native DSP, sine +
/// envelope). Returns beep count.
pub fn write_beep_wav(path: &Path, duration_ms: u64, beeps: &[(u64, f64, u64)]) -> Result<u32> {
    let rate = 44100u32;
    let total = (duration_ms as usize * rate as usize / 1000).max(rate as usize);
    let mut samples = vec![0f32; total];
    for &(at_ms, freq, dur_ms) in beeps {
        let start = at_ms as usize * rate as usize / 1000;
        let len = dur_ms as usize * rate as usize / 1000;
        for i in 0..len {
            if start + i >= total { break; }
            let t = i as f32 / rate as f32;
            let env = (i as f32 / (rate as f32 * 0.01)).min(1.0)
                * (1.0 - i as f32 / len as f32).powf(0.5);
            samples[start + i] += (2.0 * std::f32::consts::PI * freq as f32 * t).sin() * 0.55 * env;
        }
    }
    let mut bytes: Vec<u8> = Vec::with_capacity(44 + total * 4);
    let data_len = (total * 4) as u32;
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in &samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        bytes.extend_from_slice(&v.to_le_bytes());
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| inp(format!("create dir: {e}")))?;
    }
    std::fs::write(path, bytes).map_err(|e| inp(format!("write beeps: {e}")))?;
    Ok(beeps.len() as u32)
}

fn draw_wrapped(cv: &mut Canvas, text: &str, cx: f32, cy: f32, size: f32, max_w: f32, color: [u8; 3]) {
    let lines = wrap_text(cv, text, size, max_w);
    let lh = size * 1.25;
    let start = cy - lh * (lines.len().saturating_sub(1)) as f32 / 2.0;
    for (i, line) in lines.iter().enumerate() {
        cv.text(line, cx, start + i as f32 * lh, size, color);
    }
}

pub fn run_fitness(req: &FitnessRequest) -> Result<FitnessResult> {
    let action = req.action.as_str();
    if !matches!(action, "full" | "timer" | "cards") {
        return Err(inp(format!("unknown fitness action {action:?} (full|timer|cards)")));
    }
    if req.output.trim().is_empty() {
        return Err(inp("fitness needs output"));
    }
    let style_name = if req.style.is_empty() { "energy" } else { &req.style };
    let st = style_colors(style_name)?;
    if req.exercises.is_empty() {
        return Err(inp("fitness needs exercises[] (caller data, never invented)"));
    }
    if req.exercises.len() > 32 {
        return Err(inp("fitness exercises cap 32"));
    }
    for ex in &req.exercises {
        if ex.name.trim().is_empty() {
            return Err(inp("exercise name empty"));
        }
    }
    let rounds = if req.rounds == 0 { 1 } else { req.rounds.min(20) };
    let rest_default = if req.rest_s == 0 { 15 } else { req.rest_s.min(3600) };
    let prepare_s = if req.prepare_s == 0 { 5 } else { req.prepare_s.min(30) };
    let output = PathBuf::from(&req.output);
    let (w, h, fps) = {
        let (w, h, _, fps) = check_canvas(
            if req.width == 0 { 1280 } else { req.width },
            if req.height == 0 { 720 } else { req.height },
            4000,
            if req.fps == 0 { 30 } else { req.fps },
        )?;
        (w, h, fps)
    };
    let mut clip: Option<frameio::ClipFrames> = None;
    if let Some(src) = req.source.clone().filter(|s| !s.trim().is_empty()) {
        let sp = PathBuf::from(&src);
        check_input_output(&sp, &output)?;
        clip = Some(frameio::decode_clip(&sp, w, h)?);
    }
    let src_fps = clip.as_ref().map(|c| c.fps).unwrap_or(fps as f64);
    let src_duration = clip.as_ref().map(|c| c.duration_ms).unwrap_or(0);
    let music = req.music_path.clone().filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if let Some(mp) = &music {
        if !mp.exists() {
            return Err(inp(format!("music {} not found", mp.display())));
        }
    }

    let phases = if action == "cards" {
        // Card per exercise, 3 s each.
        req.exercises.iter().enumerate().map(|(i, _)| Phase {
            kind: "work".into(), exercise: i, round: 1,
            start_ms: i as u64 * 3000, end_ms: (i as u64 + 1) * 3000,
        }).collect::<Vec<_>>()
    } else {
        plan_phases(&req.exercises, rounds, rest_default, prepare_s)
    };
    let total_ms = phases.last().map(|p| p.end_ms).unwrap_or(0);
    let (_, _, duration_ms, _) = check_canvas(w, h, total_ms.max(500), fps)?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    // Audio: beeps, ducked over looped music when present.
    let tmp_dir = std::env::temp_dir().join(format!("ali-studio-fitness-{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).map_err(|e| inp(format!("temp dir: {e}")))?;
    let beeps = cue_beeps(&phases);
    let beep_wav = tmp_dir.join("beeps.wav");
    let beep_count = write_beep_wav(&beep_wav, duration_ms, &beeps)?;
    let mut audio_file = beep_wav.clone();
    if let Some(mp) = &music {
        let ducked = tmp_dir.join("ducked.wav");
        // Music looped, sidechain-ducked by the beep track.
        let filter = format!(
            "[0:a]aloop=loop=-1:size=2e9,atrim=0:{:.3},volume=0.8[mus];\
             [1:a]asplit=2[cue][key];\
             [mus][key]sidechaincompress=threshold=0.02:ratio=12:attack=10:release=350[duck];\
             [duck][cue]amix=inputs=2:duration=first:normalize=0,loudnorm=I=-14:TP=-1.5:LRA=11[out]",
            duration_ms as f64 / 1000.0
        );
        let r = run_ffmpeg(&[
            "-y".into(), "-v".into(), "error".into(),
            "-i".into(), mp.to_string_lossy().into_owned(),
            "-i".into(), beep_wav.to_string_lossy().into_owned(),
            "-filter_complex".into(), filter,
            "-map".into(), "[out]".into(),
            "-c:a".into(), "pcm_s16le".into(),
            ducked.to_string_lossy().into_owned(),
        ], "fitness music duck");
        match r {
            Ok(()) => audio_file = ducked,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&tmp_dir);
                return Err(e);
            }
        }
    }

    let title = req.title.clone();
    let exercises = req.exercises.clone();
    let phases_c = phases.clone();
    let fa = req.fa_digits;
    let num = move |n: u64| -> String {
        let s = n.to_string();
        if fa { crate::dataviz::fa_digits(&s) } else { s }
    };
    let work_total: u64 = req.exercises.iter().map(|e| if e.work_s == 0 { 30 } else { e.work_s }).sum::<u64>() * rounds as u64;

    let encode = encode_rgba(&output, w, h, fps, frames, false, "", Some(&audio_file), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        if let Some(c) = &clip {
            let fi = if src_duration > 0 {
                (((ms % src_duration) as f64 / 1000.0) * src_fps) as usize
            } else { 0 };
            let fi = fi.min(c.frames.len() - 1);
            let base = Canvas::from_rgb(c.width, c.height, &c.frames[fi]);
            cv.blit_rgba(&base.px, c.width, c.height, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 1.0);
            cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], 0.45);
        }
        let phase = phases_c.iter().find(|p| ms >= p.start_ms && ms < p.end_ms)
            .unwrap_or_else(|| phases_c.last().unwrap());
        let local = ms.saturating_sub(phase.start_ms);
        let phase_len = (phase.end_ms - phase.start_ms).max(1);
        let frac_left = 1.0 - local as f64 / phase_len as f64;
        let remain_s = ((phase.end_ms.saturating_sub(ms)) as f64 / 1000.0).ceil() as u64;
        let ex = &exercises[phase.exercise.min(exercises.len() - 1)];
        let accent = match phase.kind.as_str() {
            "work" => st.work,
            "rest" => st.rest,
            _ => st.ink,
        };
        // Header: title + progress counter.
        let hsize = (fh * 0.045).clamp(18.0, 44.0);
        if !title.trim().is_empty() {
            let tw = cv.text_width(&title, hsize);
            cv.text(&title, fw * 0.04 + tw / 2.0, fh * 0.06, hsize, st.ink);
        }
        let counter = format!(
            "{} / {}  •  R{} / {}",
            num(phase.exercise as u64 + 1), num(exercises.len() as u64),
            num(phase.round as u64), num(rounds as u64)
        );
        let tw = cv.text_width(&counter, hsize);
        cv.rounded_rect(fw - tw - 56.0, fh * 0.03, fw - 24.0, fh * 0.03 + hsize * 1.7, 10.0, st.panel, 0.9);
        cv.text(&counter, fw - 40.0 - tw / 2.0, fh * 0.03 + hsize * 0.85, hsize, accent);
        // Big timer ring.
        let cx = fw / 2.0;
        let cy = fh * 0.46;
        let r = fh * 0.27;
        cv.disc(cx, cy, r * 1.08, st.panel, 0.92);
        cv.ring(cx, cy, r, 12.0, st.ink, 0.25);
        let steps_n = 90;
        for i in 0..steps_n {
            let a = i as f64 / steps_n as f64;
            if a > frac_left { break; }
            let ang = -std::f64::consts::FRAC_PI_2 + a * std::f64::consts::TAU;
            cv.disc(cx + ang.cos() as f32 * r, cy + ang.sin() as f32 * r, 7.0, accent, 1.0);
        }
        let big = if phase.kind == "done" {
            "✓".to_string()
        } else {
            num(remain_s)
        };
        cv.text(&big, cx, cy, r * 0.85, st.ink);
        // Phase + exercise name.
        let phase_label = match phase.kind.as_str() {
            "prepare" => "GET READY",
            "work" => "WORK",
            "rest" => "REST",
            _ => "DONE",
        };
        let psize = (fh * 0.055).clamp(22.0, 56.0);
        let pw = cv.text_width(phase_label, psize);
        cv.rounded_rect(cx - pw / 2.0 - 26.0, fh * 0.78, cx + pw / 2.0 + 26.0, fh * 0.78 + psize * 1.6, 12.0, accent, 1.0);
        cv.text(phase_label, cx, fh * 0.78 + psize * 0.8, psize, [16, 16, 20]);
        let name = if phase.kind == "rest" {
            // Next exercise preview.
            let next = phases_c.iter().find(|p| p.start_ms >= phase.end_ms && p.kind == "work");
            match next {
                Some(n) => format!("Next: {}", exercises[n.exercise].name),
                None => ex.name.clone(),
            }
        } else if phase.kind == "done" {
            title.clone()
        } else {
            ex.name.clone()
        };
        let nsize = (fh * 0.07).clamp(26.0, 72.0);
        let p = ease_out((local as f64 / 400.0).min(1.0)) as f32;
        draw_wrapped(&mut cv, &name, cx, fh * (0.17 - 0.015 * (1.0 - p)), nsize, fw * 0.9, st.ink);
        if phase.kind == "work" && !ex.reps.trim().is_empty() {
            cv.text(&ex.reps, cx, fh * 0.245, nsize * 0.55, accent);
        }
        if phase.kind == "work" && !ex.note.trim().is_empty() {
            draw_wrapped(&mut cv, &ex.note, cx, fh * 0.93, psize * 0.8, fw * 0.9, st.ink);
        }
        // Overall progress bar + elapsed/remaining.
        let overall = ms as f32 / duration_ms.max(1) as f32;
        cv.rounded_rect(fw * 0.05, fh * 0.965, fw * 0.95, fh * 0.965 + 10.0, 5.0, st.ink, 0.3);
        cv.rounded_rect(fw * 0.05, fh * 0.965, fw * (0.05 + 0.90 * overall), fh * 0.965 + 10.0, 5.0, accent, 1.0);
        cv.px
    });
    let _ = std::fs::remove_dir_all(&tmp_dir);
    encode?;
    let info = probe_media(&output)?;
    Ok(FitnessResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        exercises: req.exercises.len() as u32,
        rounds,
        work_s: work_total,
        rest_s: rest_default,
        beeps: beep_count,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller exercises only, never invented".into(),
            format!("{} phases, {} cue beeps synthesized (beeps, not voice)", phases.len(), beep_count),
            if music.is_some() {
                "music sidechain-ducked under cue beeps, loudnorm -14 LUFS".into()
            } else {
                "cue beeps only, no music".into()
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_and_beeps() {
        let ex = vec![
            Exercise { name: "squat".into(), work_s: 20, rest_s: 10, ..Default::default() },
            Exercise { name: "push".into(), work_s: 20, ..Default::default() },
        ];
        let phases = plan_phases(&ex, 2, 15, 5);
        // prepare + (w r w r) x2 minus last rest + done
        assert_eq!(phases.first().unwrap().kind, "prepare");
        assert_eq!(phases.last().unwrap().kind, "done");
        assert_eq!(phases.iter().filter(|p| p.kind == "work").count(), 4);
        assert_eq!(phases.iter().filter(|p| p.kind == "rest").count(), 3);
        let beeps = cue_beeps(&phases);
        assert!(beeps.iter().any(|b| b.1 == 1320.0));
        let bad = FitnessRequest { action: "full".into(), output: "o.mp4".into(), ..Default::default() };
        assert!(run_fitness(&bad).is_err());
    }
}
