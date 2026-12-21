//! Multi-round-17 Round AY: language learning, native Rust.
//! Shadowing loops from caller sentences/recordings, dual
//! subtitles (caller text + caller translation), caller vocab
//! cards and pronunciation waveform/pitch comparison. Nothing is
//! transcribed or translated by a model; no weights.

use crate::frameio::decode_rgba_image;
use crate::music_practice::estimate_pitch;
use crate::presentation::{draw_wrapped, pad_audio};
use crate::raster::{check_canvas, decode_pcm_mono, encode_rgba, Canvas};
use crate::driver_common::DriverError;
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sentence {
    pub text: String,
    /// Caller translation (dual subtitle line).
    #[serde(default)]
    pub translation: String,
    /// Segment in the caller recording.
    #[serde(default)]
    pub start_ms: u64,
    #[serde(default)]
    pub end_ms: u64,
    #[serde(default)]
    pub repeats: u32,
    /// Silent gap after each play for the learner to shadow.
    #[serde(default)]
    pub gap_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VocabCard {
    pub word: String,
    #[serde(default)]
    pub meaning: String,
    #[serde(default)]
    pub example: String,
    #[serde(default)]
    pub hold_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanguageRequest {
    /// shadowing | dual-subtitles | vocab | pronunciation | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub title: String,
    /// Caller clip (video) or recording (audio) with the sentences.
    #[serde(default)]
    pub source_path: Option<String>,
    /// Caller learner recording for pronunciation compare.
    #[serde(default)]
    pub learner_path: Option<String>,
    #[serde(default)]
    pub sentences: Vec<Sentence>,
    #[serde(default)]
    pub vocab: Vec<VocabCard>,
    /// native | minimal | classroom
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

impl Default for LanguageRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), title: String::new(),
            source_path: None, learner_path: None, sentences: Vec::new(),
            vocab: Vec::new(), style: String::new(), width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LanguageResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub sentences: u32,
    pub shadow_plays: u32,
    pub vocab_cards: u32,
    pub dual_lines: u32,
    pub reference_pitch_hz: f64,
    pub learner_pitch_hz: f64,
    pub pitch_ratio: f64,
    pub duration_ratio: f64,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], accent: [u8; 3], muted: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "classroom" => Style { bg: [20, 32, 44, 255], panel: [30, 46, 62], ink: [242, 246, 250], accent: [250, 190, 70], muted: [165, 182, 200] },
        "native" => Style { bg: [14, 14, 18, 255], panel: [24, 24, 30], ink: [248, 248, 250], accent: [90, 220, 160], muted: [160, 162, 175] },
        "minimal" => Style { bg: [248, 248, 246, 255], panel: [255, 255, 255], ink: [32, 34, 40], accent: [40, 110, 220], muted: [110, 114, 124] },
        other => return Err(inp(format!("unknown style {other:?} (classroom|native|minimal)"))),
    })
}

/// Shadowing timeline: for each sentence, repeats of
/// (play segment, silent gap). Pure and unit-tested.
/// Returns (sentence idx, repeat, phase play|gap, start, end).
pub fn shadow_spans(sentences: &[Sentence]) -> Vec<(usize, u32, bool, u64, u64)> {
    let mut spans = Vec::new();
    let mut t = 0u64;
    for (i, s) in sentences.iter().enumerate() {
        let seg = if s.end_ms > s.start_ms { s.end_ms - s.start_ms } else { 3000 };
        let gap = if s.gap_ms == 0 { seg } else { s.gap_ms };
        for r in 0..s.repeats.max(1) {
            spans.push((i, r, true, t, t + seg));
            t += seg;
            spans.push((i, r, false, t, t + gap));
            t += gap;
        }
    }
    spans
}

fn build_shadow_audio(
    req: &LanguageRequest,
    spans: &[(usize, u32, bool, u64, u64)],
    duration_ms: u64,
) -> Result<Option<PathBuf>> {
    let Some(src) = req.source_path.clone().filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let tmp = std::env::temp_dir().join(format!("ali-studio-lang-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
    let out = tmp.join("shadow.wav");
    let mut filters: Vec<String> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    for (k, &(idx, _r, play, a, b)) in spans.iter().enumerate() {
        if play {
            let s = &req.sentences[idx];
            let (start, end) = if s.end_ms > s.start_ms {
                (s.start_ms, s.end_ms)
            } else {
                (0, b - a)
            };
            filters.push(format!(
                "[0:a]atrim={:.3}:{:.3},asetpts=PTS-STARTPTS,aresample=44100[seg{k}]",
                start as f64 / 1000.0,
                end as f64 / 1000.0
            ));
        } else {
            filters.push(format!(
                "anullsrc=r=44100:cl=stereo,atrim=0:{:.3}[seg{k}]",
                (b - a) as f64 / 1000.0
            ));
        }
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
    run_ffmpeg(&args, "shadowing audio")?;
    Ok(Some(out))
}

/// Waveform peaks (max abs per bucket) for drawing/comparison.
pub fn peaks(samples: &[f32], buckets: usize) -> Vec<f32> {
    if samples.is_empty() || buckets == 0 {
        return vec![0.0; buckets];
    }
    (0..buckets)
        .map(|b| {
            let a = b * samples.len() / buckets;
            let z = ((b + 1) * samples.len() / buckets).max(a + 1).min(samples.len());
            samples[a..z].iter().map(|s| s.abs()).fold(0f32, f32::max)
        })
        .collect()
}

fn draw_wave(cv: &mut Canvas, peaks: &[f32], x0: f32, x1: f32, cy: f32, amp: f32, color: [u8; 3], progress: f32) {
    if peaks.is_empty() { return; }
    let bw = (x1 - x0) / peaks.len() as f32;
    for (i, p) in peaks.iter().enumerate() {
        let x = x0 + i as f32 * bw;
        let played = (i as f32 / peaks.len() as f32) <= progress;
        let hgt = (p * amp).max(2.0);
        cv.rect(x, cy - hgt, x + bw * 0.7, cy + hgt, color, if played { 1.0 } else { 0.35 });
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Seg { Shadow(usize), Dual(usize), Vocab(usize), Pronounce }

pub fn run_language(req: &LanguageRequest) -> Result<LanguageResult> {
    let action = req.action.as_str();
    if !matches!(action, "shadowing" | "dual-subtitles" | "vocab" | "pronunciation" | "full") {
        return Err(inp(format!(
            "unknown language action {action:?} (shadowing|dual-subtitles|vocab|pronunciation|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("language needs output"));
    }
    if req.sentences.len() > 64 || req.vocab.len() > 64 {
        return Err(inp("language caps: sentences/vocab 64"));
    }
    let has_source = req.source_path.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    let has_learner = req.learner_path.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    for (label, p) in [("source_path", &req.source_path), ("learner_path", &req.learner_path)] {
        if let Some(p) = p.as_deref().filter(|s| !s.trim().is_empty()) {
            if !Path::new(p).exists() {
                return Err(inp(format!("{label} {p} not found")));
            }
        }
    }
    let dual_lines = req.sentences.iter().filter(|s| !s.translation.trim().is_empty()).count() as u32;
    match action {
        "shadowing" if req.sentences.is_empty() => {
            return Err(inp("language shadowing needs sentences[] (caller text/timings)"));
        }
        "dual-subtitles" if dual_lines == 0 => {
            return Err(inp("language dual-subtitles needs sentences[] with caller translation"));
        }
        "vocab" if req.vocab.is_empty() => {
            return Err(inp("language vocab needs vocab[] cards (caller words)"));
        }
        "pronunciation" if !has_source || !has_learner => {
            return Err(inp("language pronunciation needs source_path (reference) and learner_path (caller recordings)"));
        }
        "full" if req.sentences.is_empty() && req.vocab.is_empty() => {
            return Err(inp("language full needs sentences[] or vocab[]"));
        }
        _ => {}
    }
    let style_name = if req.style.is_empty() { "classroom" } else { &req.style };
    let st = style_colors(style_name)?;

    // Pronunciation analysis.
    let mut pron = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let mut ref_peaks: Vec<f32> = Vec::new();
    let mut learner_peaks: Vec<f32> = Vec::new();
    if action == "pronunciation" {
        let ref_pcm = decode_pcm_mono(Path::new(req.source_path.as_ref().unwrap()), 44100)?;
        let learner_pcm = decode_pcm_mono(Path::new(req.learner_path.as_ref().unwrap()), 44100)?;
        let ref_pitch = estimate_pitch(&ref_pcm, 44100).map(|p| p.0).unwrap_or(0.0);
        let learner_pitch = estimate_pitch(&learner_pcm, 44100).map(|p| p.0).unwrap_or(0.0);
        if ref_pitch == 0.0 && learner_pitch == 0.0 {
            return Err(DriverError::NotMeasured(
                "no stable pitch in either recording; pronunciation compare refuses to guess".into(),
            ));
        }
        pron = (
            ref_pitch,
            learner_pitch,
            if ref_pitch > 0.0 { learner_pitch / ref_pitch } else { 0.0 },
            learner_pcm.len() as f64 / ref_pcm.len().max(1) as f64,
        );
        ref_peaks = peaks(&ref_pcm, 120);
        learner_peaks = peaks(&learner_pcm, 120);
    }

    // Segment plan.
    let shadow = shadow_spans(&req.sentences);
    let mut segs: Vec<(Seg, u64, u64)> = Vec::new();
    let mut t = 0u64;
    if matches!(action, "shadowing" | "full") && !req.sentences.is_empty() {
        for &(idx, _r, _play, a, b) in &shadow {
            segs.push((Seg::Shadow(idx), a, b));
        }
        t = shadow.last().map(|s| s.4).unwrap_or(0);
    }
    if action == "dual-subtitles" {
        for (i, s) in req.sentences.iter().enumerate() {
            let hold = if s.end_ms > s.start_ms { (s.end_ms - s.start_ms).max(1500) } else { 3500 };
            segs.push((Seg::Dual(i), t, t + hold));
            t += hold;
        }
    }
    if matches!(action, "vocab" | "full") && !req.vocab.is_empty() {
        for (i, v) in req.vocab.iter().enumerate() {
            let hold = if v.hold_ms == 0 { 3000 } else { v.hold_ms.max(1000) };
            segs.push((Seg::Vocab(i), t, t + hold));
            t += hold;
        }
    }
    if action == "pronunciation" {
        let hold = if req.duration_ms > 0 { req.duration_ms } else { 6000 };
        segs.push((Seg::Pronounce, 0, hold));
        t = hold;
    }
    if segs.is_empty() {
        return Err(inp("language: nothing to render for this action"));
    }
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        t.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;

    // Source still (first frame) as backdrop when video.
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

    // Audio.
    let mut audio: Option<PathBuf> = None;
    if matches!(action, "shadowing" | "full") && !req.sentences.is_empty() {
        audio = build_shadow_audio(req, &shadow, duration_ms)?;
    } else if action == "pronunciation" {
        // Reference then learner, padded to the visual length.
        let tmp = std::env::temp_dir().join(format!("ali-studio-lang-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| inp(format!("temp dir: {e}")))?;
        let out = tmp.join("pronounce.wav");
        let secs = duration_ms as f64 / 1000.0;
        let half = secs / 2.0;
        let args: Vec<String> = vec![
            "-y".into(), "-v".into(), "error".into(),
            "-i".into(), req.source_path.clone().unwrap(),
            "-i".into(), req.learner_path.clone().unwrap(),
            "-filter_complex".into(),
            format!("[0:a]aresample=44100,apad,atrim=0:{half:.3}[a];[1:a]aresample=44100,apad,atrim=0:{half:.3}[b];[a][b]concat=n=2:v=0:a=1[out]"),
            "-map".into(), "[out]".into(),
            "-c:a".into(), "pcm_s16le".into(),
            out.to_string_lossy().into_owned(),
        ];
        run_ffmpeg(&args, "pronunciation audio")?;
        audio = Some(out);
    } else if has_source && action == "dual-subtitles" {
        audio = Some(pad_audio(Path::new(req.source_path.as_ref().unwrap()), duration_ms, "lang")?);
    }

    let output = PathBuf::from(&req.output);
    let sentences = req.sentences.clone();
    let vocab = req.vocab.clone();
    let title = req.title.clone();
    let fa = req.fa_digits;
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let mut cv = Canvas::new(w, h, st.bg);
        let (fw, fh) = (w as f32, h as f32);
        if let Some(img) = &backdrop {
            cv.blit_rgba(img, w, h, 0.0, 0.0, fw, fh, "cover", 1.0, 0.0, 0.0, 0.45);
            cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], 0.35);
        }
        if !title.trim().is_empty() {
            cv.text(&title, fw / 2.0, fh * 0.08, (fh * 0.05).clamp(20.0, 56.0), st.ink);
        }
        let (seg, a, b) = segs.iter().find(|&&(_, a, b)| ms >= a && ms < b)
            .copied().unwrap_or(*segs.last().unwrap());
        let prog = (ms - a) as f32 / (b - a).max(1) as f32;
        match seg {
            Seg::Shadow(idx) => {
                let s = &sentences[idx];
                let (_, rep, play, _, _) = shadow.iter()
                    .find(|&&(_, _, _, x, y)| ms >= x && ms < y)
                    .copied().unwrap_or((idx, 0, true, a, b));
                let badge = if play { "LISTEN" } else { "YOUR TURN" };
                let badge_color = if play { st.accent } else { [90, 220, 140] };
                cv.rounded_rect(fw * 0.38, fh * 0.14, fw * 0.62, fh * 0.22, 16.0, badge_color, 1.0);
                cv.text(badge, fw / 2.0, fh * 0.18, (fh * 0.045).clamp(18.0, 50.0), [18, 22, 30]);
                draw_wrapped(&mut cv, &s.text, fw / 2.0, fh * 0.42, (fh * 0.075).clamp(28.0, 86.0), fw * 0.86, st.ink);
                if !s.translation.trim().is_empty() {
                    draw_wrapped(&mut cv, &s.translation, fw / 2.0, fh * 0.60, (fh * 0.05).clamp(20.0, 56.0), fw * 0.82, st.muted);
                }
                // Gap countdown ring / play progress.
                let (cx, cy, r) = (fw / 2.0, fh * 0.80, fh * 0.085);
                cv.ring(cx, cy, r, 6.0, st.muted, 0.4);
                let steps = 40;
                for i in 0..(prog * steps as f32) as usize {
                    let ang = (-90.0 + 360.0 * i as f32 / steps as f32).to_radians();
                    cv.disc(cx + r * ang.cos(), cy + r * ang.sin(), 5.0, badge_color, 1.0);
                }
                let counter = format!("{} · {} / {}", idx + 1, rep + 1, s.repeats.max(1));
                let counter = if fa { crate::dataviz::fa_digits(&counter) } else { counter };
                cv.text(&counter, fw / 2.0, fh * 0.94, (fh * 0.04).clamp(16.0, 44.0), st.muted);
            }
            Seg::Dual(idx) => {
                let s = &sentences[idx];
                cv.rounded_rect(fw * 0.06, fh * 0.58, fw * 0.94, fh * 0.94, 20.0, [0, 0, 0], 0.62);
                draw_wrapped(&mut cv, &s.text, fw / 2.0, fh * 0.70, (fh * 0.065).clamp(24.0, 74.0), fw * 0.84, [255, 255, 255]);
                if !s.translation.trim().is_empty() {
                    draw_wrapped(&mut cv, &s.translation, fw / 2.0, fh * 0.85, (fh * 0.05).clamp(20.0, 56.0), fw * 0.84, st.accent);
                }
            }
            Seg::Vocab(idx) => {
                let v = &vocab[idx];
                cv.rounded_rect(fw * 0.14, fh * 0.18, fw * 0.86, fh * 0.84, 28.0, st.panel, 1.0);
                cv.rect(fw * 0.14, fh * 0.18, fw * 0.86, fh * 0.24, st.accent, 1.0);
                draw_wrapped(&mut cv, &v.word, fw / 2.0, fh * 0.40, (fh * 0.10).clamp(36.0, 112.0), fw * 0.66, st.ink);
                if !v.meaning.trim().is_empty() {
                    draw_wrapped(&mut cv, &v.meaning, fw / 2.0, fh * 0.57, (fh * 0.055).clamp(22.0, 62.0), fw * 0.66, st.accent);
                }
                if !v.example.trim().is_empty() {
                    draw_wrapped(&mut cv, &v.example, fw / 2.0, fh * 0.72, (fh * 0.045).clamp(18.0, 50.0), fw * 0.66, st.muted);
                }
                let counter = format!("{} / {}", idx + 1, vocab.len());
                let counter = if fa { crate::dataviz::fa_digits(&counter) } else { counter };
                cv.text(&counter, fw / 2.0, fh * 0.92, (fh * 0.04).clamp(16.0, 44.0), st.muted);
            }
            Seg::Pronounce => {
                let half = prog < 0.5;
                cv.text("Reference", fw * 0.14, fh * 0.24, (fh * 0.045).clamp(18.0, 50.0), st.accent);
                draw_wave(&mut cv, &ref_peaks, fw * 0.08, fw * 0.92, fh * 0.36, fh * 0.10,
                    st.accent, if half { prog * 2.0 } else { 1.0 });
                cv.text("You", fw * 0.14, fh * 0.56, (fh * 0.045).clamp(18.0, 50.0), [90, 220, 140]);
                draw_wave(&mut cv, &learner_peaks, fw * 0.08, fw * 0.92, fh * 0.68, fh * 0.10,
                    [90, 220, 140], if half { 0.0 } else { (prog - 0.5) * 2.0 });
                let label = format!(
                    "pitch {:.0} Hz vs {:.0} Hz · duration x{:.2}",
                    pron.0, pron.1, pron.3
                );
                let label = if fa { crate::dataviz::fa_digits(&label) } else { label };
                cv.text(&label, fw / 2.0, fh * 0.88, (fh * 0.045).clamp(18.0, 50.0), st.ink);
            }
        }
        cv.px
    })?;

    let info = probe_media(&output)?;
    let notes = vec![
        "caller sentences/translations/vocab/recordings only; never transcribed or translated by a model".into(),
        "shadowing gaps are silent for the learner to repeat aloud".into(),
        "pronunciation pitch by classical autocorrelation, waveform peaks measured".into(),
    ];
    Ok(LanguageResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        sentences: req.sentences.len() as u32,
        shadow_plays: shadow.iter().filter(|s| s.2).count() as u32,
        vocab_cards: req.vocab.len() as u32,
        dual_lines,
        reference_pitch_hz: pron.0,
        learner_pitch_hz: pron.1,
        pitch_ratio: pron.2,
        duration_ratio: pron.3,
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
    fn shadow_spans_peaks_and_refusals() {
        let sentences = vec![
            Sentence { text: "Hello".into(), start_ms: 0, end_ms: 2000, repeats: 2, gap_ms: 1500, ..Default::default() },
            Sentence { text: "World".into(), ..Default::default() },
        ];
        let spans = shadow_spans(&sentences);
        assert_eq!(spans.len(), 6);
        assert_eq!(spans[0], (0, 0, true, 0, 2000));
        assert_eq!(spans[1], (0, 0, false, 2000, 3500));
        assert_eq!(spans.last().unwrap().4, 7000 + 6000);
        let p = peaks(&[0.0, 0.5, -1.0, 0.25], 2);
        assert_eq!(p, vec![0.5, 1.0]);
        for req in [
            LanguageRequest { action: "shadowing".into(), output: "o.mp4".into(), ..Default::default() },
            LanguageRequest { action: "dual-subtitles".into(), output: "o.mp4".into(), sentences: sentences.clone(), ..Default::default() },
            LanguageRequest { action: "vocab".into(), output: "o.mp4".into(), ..Default::default() },
            LanguageRequest { action: "pronunciation".into(), output: "o.mp4".into(), ..Default::default() },
        ] {
            assert!(run_language(&req).is_err());
        }
    }
}
