//! Multi-round-17 Round AX: music practice, native Rust.
//! Slow loop sections from a caller recording (atempo chain,
//! pitch preserved), a synthesised metronome, caller chord cards
//! with a drawn piano keyboard, and a tuner whose pitch estimate
//! is classical autocorrelation in Rust — no model, no weights.

use crate::audio_synth::{render_audio_synth, AudioSynthRequest};
use crate::presentation::{draw_wrapped, pad_audio};
use crate::raster::{check_canvas, decode_pcm_mono, encode_rgba, Canvas};
use crate::driver_common::DriverError;
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PracticeSection {
    pub name: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Playback speed 0.25..=1.5 (default 0.7 slow practice).
    #[serde(default)]
    pub speed: f64,
    #[serde(default)]
    pub repeats: u32,
    /// Chord card shown during the section (caller).
    #[serde(default)]
    pub chord: String,
    /// Chord notes e.g. ["C","E","G"] (caller).
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChordCard {
    pub name: String,
    #[serde(default)]
    pub notes: Vec<String>,
    /// Caller fingering text, e.g. "x32010".
    #[serde(default)]
    pub fingering: String,
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MusicPracticeRequest {
    /// loop | metronome | chords | tuner | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    /// Caller recording to loop / tune against.
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub sections: Vec<PracticeSection>,
    #[serde(default)]
    pub chords: Vec<ChordCard>,
    #[serde(default)]
    pub bpm: f64,
    #[serde(default)]
    pub beats_per_bar: u32,
    /// Mix metronome clicks over loops (full/loop).
    #[serde(default)]
    pub with_metronome: bool,
    /// Target note for the tuner, e.g. "A4" (default nearest).
    #[serde(default)]
    pub target_note: String,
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

impl Default for MusicPracticeRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            audio_path: None, sections: Vec::new(), chords: Vec::new(),
            bpm: 0.0, beats_per_bar: 0, with_metronome: false,
            target_note: String::new(), width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MusicPracticeResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub sections: u32,
    pub loops: u32,
    pub chords: u32,
    pub bpm: f64,
    pub pitch_hz: f64,
    pub pitch_note: String,
    pub pitch_cents: f64,
    pub pitch_confidence: f64,
    pub verified: bool,
    pub notes: Vec<String>,
}

const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// Parse a note name ("A4", "F#3", "Bb2", or bare "G") to MIDI.
pub fn note_to_midi(name: &str) -> Option<i32> {
    let s = name.trim();
    if s.is_empty() { return None; }
    let mut chars = s.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    let base = match letter {
        'C' => 0, 'D' => 2, 'E' => 4, 'F' => 5, 'G' => 7, 'A' => 9, 'B' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let (acc, digits) = if let Some(r) = rest.strip_prefix('#') {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b') {
        (-1, r)
    } else {
        (0, rest.as_str())
    };
    let octave: i32 = if digits.is_empty() { 4 } else { digits.parse().ok()? };
    Some((octave + 1) * 12 + base + acc)
}

pub fn midi_to_hz(midi: f64) -> f64 {
    440.0 * ((midi - 69.0) / 12.0).exp2()
}

/// Nearest note + cents deviation for a frequency.
pub fn hz_to_note(hz: f64) -> (String, f64) {
    if hz <= 0.0 {
        return (String::new(), 0.0);
    }
    let midi_f = 69.0 + 12.0 * (hz / 440.0).log2();
    let midi = midi_f.round() as i32;
    let cents = (midi_f - midi as f64) * 100.0;
    let name = format!("{}{}", NOTE_NAMES[midi.rem_euclid(12) as usize], midi.div_euclid(12) - 1);
    (name, cents)
}

/// Classical autocorrelation pitch estimate over mono PCM.
/// Returns (hz, confidence 0..1); None when silent/unvoiced.
/// Octave errors are mitigated by preferring the first strong
/// peak after the initial fall.
pub fn estimate_pitch(samples: &[f32], rate: u32) -> Option<(f64, f64)> {
    if samples.len() < rate as usize / 10 {
        return None;
    }
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    if rms < 0.01 {
        return None;
    }
    // Analyse the loudest 0.5 s window.
    let win = (rate as usize / 2).min(samples.len());
    let mut best_start = 0usize;
    let mut best_energy = 0f32;
    let step = (rate as usize / 20).max(1);
    let mut start = 0;
    while start + win <= samples.len() {
        let e: f32 = samples[start..start + win].iter().map(|s| s * s).sum();
        if e > best_energy {
            best_energy = e;
            best_start = start;
        }
        start += step;
    }
    let x = &samples[best_start..best_start + win];
    let mean = x.iter().sum::<f32>() / x.len() as f32;
    let x: Vec<f32> = x.iter().map(|s| s - mean).collect();
    let min_lag = (rate as f64 / 1000.0) as usize; // 1000 Hz
    let max_lag = ((rate as f64 / 50.0) as usize).min(x.len() / 2); // 50 Hz
    if max_lag <= min_lag + 2 {
        return None;
    }
    let energy: f32 = x.iter().map(|s| s * s).sum();
    if energy <= 0.0 {
        return None;
    }
    let mut corr = vec![0f32; max_lag + 2];
    for lag in min_lag..=max_lag + 1 {
        let mut sum = 0f32;
        for i in 0..x.len() - lag {
            sum += x[i] * x[i + lag];
        }
        corr[lag] = sum / energy;
    }
    // First peak above 0.9 * global max after falling below 0.5.
    let global_max = corr[min_lag..=max_lag].iter().cloned().fold(0f32, f32::max);
    if global_max < 0.35 {
        return None;
    }
    let mut lag = min_lag;
    let mut fell = false;
    for l in min_lag..=max_lag {
        if corr[l] < 0.5 * global_max {
            fell = true;
        }
        if fell && corr[l] >= corr[l - 1] && corr[l] >= corr[l + 1] && corr[l] > 0.9 * global_max {
            lag = l;
            break;
        }
        if l == max_lag {
            lag = (min_lag..=max_lag)
                .max_by(|&a, &b| corr[a].partial_cmp(&corr[b]).unwrap())
                .unwrap();
        }
    }
    // Parabolic interpolation for sub-sample lag.
    let (a, b, c) = (corr[lag - 1] as f64, corr[lag] as f64, corr[lag + 1] as f64);
    let denom = a - 2.0 * b + c;
    let shift = if denom.abs() > 1e-9 { 0.5 * (a - c) / denom } else { 0.0 };
    let hz = rate as f64 / (lag as f64 + shift.clamp(-1.0, 1.0));
    Some((hz, (b).clamp(0.0, 1.0)))
}

fn atempo_chain(speed: f64) -> String {
    // atempo accepts 0.5..=100 per instance in modern ffmpeg;
    // chain to stay inside 0.5..=2 for old builds.
    let mut parts = Vec::new();
    let mut s = speed;
    while s < 0.5 {
        parts.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    while s > 2.0 {
        parts.push("atempo=2.0".to_string());
        s /= 2.0;
    }
    parts.push(format!("atempo={s:.4}"));
    parts.join(",")
}

/// Build looped/slowed practice audio from caller sections.
fn build_loop_audio(
    req: &MusicPracticeRequest,
    spans: &[(usize, u32, u64, u64)], // section idx, repeat, out start, out end
    duration_ms: u64,
) -> Result<PathBuf> {
    let src = req.audio_path.clone().unwrap();
    let tmp = std::env::temp_dir().join(format!("ali-studio-practice-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
    let out = tmp.join("loops.wav");
    let mut filters: Vec<String> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    for (k, &(idx, _rep, _a, _b)) in spans.iter().enumerate() {
        let s = &req.sections[idx];
        let speed = if s.speed == 0.0 { 0.7 } else { s.speed };
        filters.push(format!(
            "[0:a]atrim={:.3}:{:.3},asetpts=PTS-STARTPTS,aresample=44100,{}[seg{k}]",
            s.start_ms as f64 / 1000.0,
            s.end_ms as f64 / 1000.0,
            atempo_chain(speed)
        ));
        labels.push(format!("[seg{k}]"));
    }
    let secs = duration_ms as f64 / 1000.0;
    filters.push(format!(
        "{}concat=n={}:v=0:a=1,apad,atrim=0:{secs:.3}[out]",
        labels.join(""),
        labels.len()
    ));
    let args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), src,
        "-filter_complex".into(), filters.join(";"),
        "-map".into(), "[out]".into(),
        "-c:a".into(), "pcm_s16le".into(),
        out.to_string_lossy().into_owned(),
    ];
    run_ffmpeg(&args, "practice loop audio")?;
    Ok(out)
}

fn mix_metronome(base: Option<&Path>, bpm: f64, beats: u32, duration_ms: u64) -> Result<PathBuf> {
    let tmp = std::env::temp_dir().join(format!("ali-studio-practice-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
    let click = tmp.join("metronome.wav");
    let sreq: AudioSynthRequest = serde_json::from_value(serde_json::json!({
        "action": "metronome",
        "output": click.to_string_lossy(),
        "bpm": bpm,
        "beats_per_bar": beats,
        "duration_ms": duration_ms,
    }))
    .map_err(|e| inp(format!("metronome request: {e}")))?;
    render_audio_synth(&sreq)?;
    match base {
        None => Ok(click),
        Some(base) => {
            let out = tmp.join("with-click.wav");
            let secs = duration_ms as f64 / 1000.0;
            let args: Vec<String> = vec![
                "-y".into(), "-v".into(), "error".into(),
                "-i".into(), base.to_string_lossy().into_owned(),
                "-i".into(), click.to_string_lossy().into_owned(),
                "-filter_complex".into(),
                format!("[0:a]aresample=44100[a];[1:a]aresample=44100,volume=0.5[b];[a][b]amix=inputs=2:normalize=0,apad,atrim=0:{secs:.3}[out]"),
                "-map".into(), "[out]".into(),
                "-c:a".into(), "pcm_s16le".into(),
                out.to_string_lossy().into_owned(),
            ];
            run_ffmpeg(&args, "practice metronome mix")?;
            Ok(out)
        }
    }
}

fn draw_keyboard(cv: &mut Canvas, cx: f32, cy: f32, width: f32, height: f32, notes: &[String], accent: [u8; 3]) {
    // Two octaves C..B from C4.
    let whites = 14;
    let kw = width / whites as f32;
    let x0 = cx - width / 2.0;
    let highlighted: Vec<i32> = notes.iter().filter_map(|n| note_to_midi(n)).collect();
    let white_midis: Vec<i32> = (0..24)
        .map(|i| 60 + i)
        .filter(|m| !matches!(m % 12, 1 | 3 | 6 | 8 | 10))
        .collect();
    for (i, midi) in white_midis.iter().enumerate() {
        let on = highlighted.iter().any(|h| h % 12 == midi % 12);
        cv.rounded_rect(
            x0 + i as f32 * kw + 1.0, cy - height / 2.0,
            x0 + (i + 1) as f32 * kw - 1.0, cy + height / 2.0,
            4.0, if on { accent } else { [245, 245, 248] }, 1.0,
        );
    }
    for midi in 60..84 {
        if !matches!(midi % 12, 1 | 3 | 6 | 8 | 10) {
            continue;
        }
        let whites_before = white_midis.iter().filter(|&&m| m < midi).count() as f32;
        let on = highlighted.iter().any(|h| h % 12 == midi % 12);
        cv.rounded_rect(
            x0 + whites_before * kw - kw * 0.32, cy - height / 2.0,
            x0 + whites_before * kw + kw * 0.32, cy + height * 0.08,
            3.0, if on { accent } else { [24, 24, 30] }, 1.0,
        );
    }
}

pub fn run_music_practice(req: &MusicPracticeRequest) -> Result<MusicPracticeResult> {
    let action = req.action.as_str();
    if !matches!(action, "loop" | "metronome" | "chords" | "tuner" | "full") {
        return Err(inp(format!(
            "unknown music-practice action {action:?} (loop|metronome|chords|tuner|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("music-practice needs output"));
    }
    if req.sections.len() > 32 || req.chords.len() > 64 {
        return Err(inp("music-practice caps: sections 32, chords 64"));
    }
    let bpm = if req.bpm == 0.0 { 90.0 } else { req.bpm };
    if !(30.0..=240.0).contains(&bpm) {
        return Err(inp(format!("bpm {bpm} outside 30..=240")));
    }
    let beats = if req.beats_per_bar == 0 { 4 } else { req.beats_per_bar };
    if !(1..=12).contains(&beats) {
        return Err(inp("beats_per_bar outside 1..=12"));
    }
    let has_audio = req.audio_path.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    if has_audio && !Path::new(req.audio_path.as_ref().unwrap()).exists() {
        return Err(inp(format!("audio_path {} not found", req.audio_path.as_ref().unwrap())));
    }
    for (i, s) in req.sections.iter().enumerate() {
        if s.end_ms <= s.start_ms {
            return Err(inp(format!("section {} end_ms must exceed start_ms", i + 1)));
        }
        let speed = if s.speed == 0.0 { 0.7 } else { s.speed };
        if !(0.25..=1.5).contains(&speed) {
            return Err(inp(format!("section {} speed {speed} outside 0.25..=1.5", i + 1)));
        }
    }
    match action {
        "loop" if !has_audio || req.sections.is_empty() => {
            return Err(inp("music-practice loop needs audio_path and sections[] (caller recording)"));
        }
        "chords" if req.chords.is_empty() && req.sections.iter().all(|s| s.chord.is_empty()) => {
            return Err(inp("music-practice chords needs chords[] or section chord cards (caller)"));
        }
        "tuner" if !has_audio => {
            return Err(inp("music-practice tuner needs audio_path (caller recording)"));
        }
        "full" if req.sections.is_empty() && req.chords.is_empty() => {
            return Err(inp("music-practice full needs sections[] or chords[]"));
        }
        _ => {}
    }

    // Tuner analysis first (refuses silent/unvoiced by name).
    let mut pitch = (0.0f64, String::new(), 0.0f64, 0.0f64);
    if action == "tuner" || (action == "full" && has_audio && req.sections.is_empty()) {
        let pcm = decode_pcm_mono(Path::new(req.audio_path.as_ref().unwrap()), 44100)?;
        match estimate_pitch(&pcm, 44100) {
            Some((hz, conf)) => {
                let (note, cents) = if req.target_note.trim().is_empty() {
                    hz_to_note(hz)
                } else {
                    let midi = note_to_midi(&req.target_note)
                        .ok_or_else(|| inp(format!("unknown target_note {:?}", req.target_note)))?;
                    let target = midi_to_hz(midi as f64);
                    (req.target_note.trim().to_string(), 1200.0 * (hz / target).log2())
                };
                pitch = (hz, note, cents, conf);
            }
            None => {
                return Err(DriverError::NotMeasured(
                    "no stable pitch measured (silent or unvoiced caller audio); tuner refuses to guess".into(),
                ));
            }
        }
    }

    // Segment spans for loop sections / chord cards.
    let mut spans: Vec<(usize, u32, u64, u64)> = Vec::new();
    let mut t = 0u64;
    let want_loop = matches!(action, "loop" | "full") && has_audio && !req.sections.is_empty();
    if want_loop {
        for (i, s) in req.sections.iter().enumerate() {
            let speed = if s.speed == 0.0 { 0.7 } else { s.speed };
            let seg_ms = ((s.end_ms - s.start_ms) as f64 / speed) as u64;
            for r in 0..s.repeats.max(1) {
                spans.push((i, r, t, t + seg_ms));
                t += seg_ms;
            }
        }
    }
    let chord_cards: Vec<ChordCard> = if !req.chords.is_empty() {
        req.chords.clone()
    } else {
        req.sections.iter().filter(|s| !s.chord.is_empty()).map(|s| ChordCard {
            name: s.chord.clone(), notes: s.notes.clone(), fingering: String::new(), hold_ms: 0,
        }).collect()
    };
    let mut chord_spans: Vec<(usize, u64, u64)> = Vec::new();
    if matches!(action, "chords") || (action == "full" && !want_loop) {
        let mut ct = 0u64;
        for (i, c) in chord_cards.iter().enumerate() {
            let hold = if c.hold_ms == 0 { 2500 } else { c.hold_ms.max(800) };
            chord_spans.push((i, ct, ct + hold));
            ct += hold;
        }
        t = ct;
    }
    let natural_ms = if t > 0 {
        t
    } else if req.duration_ms > 0 {
        req.duration_ms
    } else {
        8000
    };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        natural_ms.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    // Audio.
    let mut audio: Option<PathBuf> = None;
    if want_loop {
        audio = Some(build_loop_audio(req, &spans, duration_ms)?);
    } else if action == "tuner" {
        audio = Some(pad_audio(Path::new(req.audio_path.as_ref().unwrap()), duration_ms, "practice")?);
    }
    if action == "metronome" || req.with_metronome || action == "chords" {
        audio = Some(mix_metronome(audio.as_deref(), bpm, beats, duration_ms)?);
    }

    let output = PathBuf::from(&req.output);
    let sections = req.sections.clone();
    let title = req.title.clone();
    let fa = req.fa_digits;
    let beat_ms = 60000.0 / bpm;
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let bg = [16, 20, 30, 255];
        let ink = [240, 244, 252];
        let accent = [250, 180, 60];
        let muted = [150, 162, 185];
        let mut cv = Canvas::new(w, h, bg);
        let (fw, fh) = (w as f32, h as f32);
        if !title.trim().is_empty() {
            cv.text(&title, fw / 2.0, fh * 0.08, (fh * 0.05).clamp(20.0, 56.0), ink);
        }
        // Beat dots.
        let beat_idx = (ms as f64 / beat_ms) as u64;
        for b in 0..beats {
            let x = fw / 2.0 + (b as f32 - (beats - 1) as f32 / 2.0) * fh * 0.07;
            let on = beat_idx % beats as u64 == b as u64;
            cv.disc(x, fh * 0.16, if on { 13.0 } else { 8.0 },
                if b == 0 { [240, 90, 90] } else { accent }, if on { 1.0 } else { 0.35 });
        }
        let bpm_label = format!("{} BPM", bpm as u64);
        let bpm_label = if fa { crate::dataviz::fa_digits(&bpm_label) } else { bpm_label };
        cv.text(&bpm_label, fw * 0.90, fh * 0.08, (fh * 0.04).clamp(16.0, 44.0), muted);

        if action == "tuner" || (pitch.0 > 0.0 && spans.is_empty() && chord_spans.is_empty()) {
            // Tuner dial: cents -50..+50 needle.
            let (cx, cy, r) = (fw / 2.0, fh * 0.58, fh * 0.34);
            cv.ring(cx, cy, r, 4.0, muted, 0.6);
            for c in [-50, -25, 0, 25, 50] {
                let ang = (-90.0 + c as f32 * 1.6).to_radians();
                cv.line(cx + (r - 18.0) * ang.cos(), cy + (r - 18.0) * ang.sin(),
                        cx + r * ang.cos(), cy + r * ang.sin(), 3.0,
                        if c == 0 { [90, 220, 130] } else { muted }, 0.9);
            }
            let cents = pitch.2.clamp(-50.0, 50.0) as f32;
            let ang = (-90.0 + cents * 1.6).to_radians();
            let in_tune = pitch.2.abs() <= 5.0;
            cv.line(cx, cy, cx + (r - 26.0) * ang.cos(), cy + (r - 26.0) * ang.sin(), 6.0,
                if in_tune { [90, 220, 130] } else { accent }, 1.0);
            cv.disc(cx, cy, 12.0, ink, 1.0);
            cv.text(&pitch.1, cx, cy + r * 0.45, (fh * 0.09).clamp(32.0, 100.0), ink);
            let hz_label = format!("{:.1} Hz  {:+.0} cents", pitch.0, pitch.2);
            let hz_label = if fa { crate::dataviz::fa_digits(&hz_label) } else { hz_label };
            cv.text(&hz_label, cx, fh * 0.93, (fh * 0.045).clamp(18.0, 50.0), if in_tune { [90, 220, 130] } else { muted });
        } else if !spans.is_empty() {
            let (idx, rep, a, b) = spans.iter().find(|&&(_, _, a, b)| ms >= a && ms < b)
                .copied().unwrap_or(*spans.last().unwrap());
            let s = &sections[idx];
            let speed = if s.speed == 0.0 { 0.7 } else { s.speed };
            draw_wrapped(&mut cv, &s.name, fw / 2.0, fh * 0.30, (fh * 0.07).clamp(26.0, 80.0), fw * 0.84, ink);
            let info = format!("{:.2}x speed · loop {} / {}", speed, rep + 1, s.repeats.max(1));
            let info = if fa { crate::dataviz::fa_digits(&info) } else { info };
            cv.text(&info, fw / 2.0, fh * 0.40, (fh * 0.045).clamp(18.0, 50.0), muted);
            // Section progress bar.
            let prog = (ms - a) as f32 / (b - a).max(1) as f32;
            cv.rounded_rect(fw * 0.15, fh * 0.47, fw * 0.85, fh * 0.47 + 14.0, 7.0, [50, 58, 76], 1.0);
            cv.rounded_rect(fw * 0.15, fh * 0.47, fw * 0.15 + fw * 0.70 * prog, fh * 0.47 + 14.0, 7.0, accent, 1.0);
            if !s.chord.is_empty() {
                cv.text(&s.chord, fw / 2.0, fh * 0.58, (fh * 0.08).clamp(30.0, 90.0), accent);
                draw_keyboard(&mut cv, fw / 2.0, fh * 0.76, fw * 0.62, fh * 0.20, &s.notes, accent);
            }
        } else if !chord_spans.is_empty() {
            let (idx, _a, _b) = chord_spans.iter().find(|&&(_, a, b)| ms >= a && ms < b)
                .copied().unwrap_or(*chord_spans.last().unwrap());
            let c = &chord_cards[idx];
            cv.text(&c.name, fw / 2.0, fh * 0.34, (fh * 0.11).clamp(40.0, 124.0), accent);
            if !c.notes.is_empty() {
                cv.text(&c.notes.join("  "), fw / 2.0, fh * 0.47, (fh * 0.05).clamp(20.0, 56.0), ink);
            }
            if !c.fingering.trim().is_empty() {
                cv.text(&c.fingering, fw / 2.0, fh * 0.55, (fh * 0.045).clamp(18.0, 50.0), muted);
            }
            draw_keyboard(&mut cv, fw / 2.0, fh * 0.76, fw * 0.66, fh * 0.22, &c.notes, accent);
        } else {
            // Metronome-only visual: big beat pulse.
            let phase = (ms as f64 % beat_ms) / beat_ms;
            let r = fh * (0.16 + 0.10 * (1.0 - phase)) as f32;
            cv.disc(fw / 2.0, fh * 0.55, r, accent, 0.9);
            let count = format!("{}", beat_idx % beats as u64 + 1);
            let count = if fa { crate::dataviz::fa_digits(&count) } else { count };
            cv.text(&count, fw / 2.0, fh * 0.55, fh * 0.14, [20, 22, 30]);
        }
        cv.px
    })?;

    let info = probe_media(&output)?;
    let mut notes = vec![
        "caller recording/sections/chords only; slow loops keep pitch (atempo)".into(),
        "metronome clicks synthesised natively".into(),
    ];
    if pitch.0 > 0.0 {
        notes.push(format!(
            "tuner pitch by classical autocorrelation: {:.1} Hz {} {:+.0} cents (confidence {:.2})",
            pitch.0, pitch.1, pitch.2, pitch.3
        ));
    }
    Ok(MusicPracticeResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        sections: req.sections.len() as u32,
        loops: spans.len() as u32,
        chords: chord_cards.len() as u32,
        bpm,
        pitch_hz: pitch.0,
        pitch_note: pitch.1.clone(),
        pitch_cents: pitch.2,
        pitch_confidence: pitch.3,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_autocorrelation_and_notes() {
        assert_eq!(note_to_midi("A4"), Some(69));
        assert_eq!(note_to_midi("Bb2"), Some(46));
        assert_eq!(note_to_midi("G"), Some(67));
        assert_eq!(note_to_midi("H2"), None);
        let (name, cents) = hz_to_note(440.0);
        assert_eq!(name, "A4");
        assert!(cents.abs() < 1.0);
        // Synthetic 220 Hz sine + harmonic.
        let rate = 44100u32;
        let samples: Vec<f32> = (0..rate as usize)
            .map(|i| {
                let t = i as f64 / rate as f64;
                (0.7 * (2.0 * std::f64::consts::PI * 220.0 * t).sin()
                    + 0.3 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as f32
            })
            .collect();
        let (hz, conf) = estimate_pitch(&samples, rate).expect("pitch");
        assert!((hz - 220.0).abs() < 3.0, "hz {hz}");
        assert!(conf > 0.5);
        assert!(estimate_pitch(&vec![0.0; rate as usize], rate).is_none());
        for req in [
            MusicPracticeRequest { action: "loop".into(), output: "o.mp4".into(), ..Default::default() },
            MusicPracticeRequest { action: "chords".into(), output: "o.mp4".into(), ..Default::default() },
            MusicPracticeRequest { action: "tuner".into(), output: "o.mp4".into(), ..Default::default() },
        ] {
            assert!(run_music_practice(&req).is_err());
        }
    }
}
