//! Wave 15 (lane N): native media operations that convert feasible
//! engine calls to pure Rust, plus an honest registry of what stays
//! engine-driven.
//!
//! Converted here (no subprocess): WAV trim/crossfade/reverse/speed,
//! channel mapping, DC removal, noise gate, compressor, limiter,
//! gated-RMS loudness estimate, native silence trim/split, clipping /
//! crest / zero-crossing / Goertzel analysis; image resize (nearest
//! and bilinear), crop, flip, rotate, grayscale, invert, brightness/
//! contrast, box blur, unsharp mask, histogram, dominant colour,
//! letterbox fit and alpha overlay; container probing for WAV, PNG,
//! PPM and MP4/MOV box structure (the ffprobe subset that needs no
//! codec); SRT parse/shift/scale/format.
//!
//! Still engine-driven, labelled as such in [`OP_REGISTRY`] and never
//! disguised: video/audio codec encode and decode (ffmpeg), caption
//! rasterisation (libass via ffmpeg), speech synthesis (local TTS
//! engine), and pitch-preserving time-stretch (ffmpeg `atempo`; the
//! native speed change here resamples, so pitch moves with speed).
//! The gated-RMS figure is an estimate, not BS.1770 LUFS.

use crate::studio_native::{PcmAudio, RgbImage};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// One operation and where it actually runs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OpInfo {
    pub id: &'static str,
    /// The engine call this replaces, or the engine it still needs.
    pub replaces: &'static str,
    /// `native-rust` or `ffmpeg-engine` / `tts-engine`.
    pub engine: &'static str,
}

const fn native(id: &'static str, replaces: &'static str) -> OpInfo {
    OpInfo { id, replaces, engine: "native-rust" }
}

/// Every operation this module (and the render path it feeds) offers,
/// with its real engine. Count native vs engine from this list; do
/// not hard-code totals elsewhere.
pub const OP_REGISTRY: &[OpInfo] = &[
    native("audio-trim", "ffmpeg atrim (WAV/PCM)"),
    native("audio-crossfade-concat", "ffmpeg acrossfade (WAV/PCM)"),
    native("audio-reverse", "ffmpeg areverse (WAV/PCM)"),
    native("audio-speed-resample", "ffmpeg asetrate+aresample (pitch moves)"),
    native("audio-channel-map", "ffmpeg pan/channelmap (WAV/PCM)"),
    native("audio-dc-remove", "ffmpeg dcshift/highpass (WAV/PCM)"),
    native("audio-noise-gate", "ffmpeg agate (WAV/PCM)"),
    native("audio-compressor", "ffmpeg acompressor (WAV/PCM)"),
    native("audio-limiter", "ffmpeg alimiter (WAV/PCM)"),
    native("audio-gated-rms", "ffmpeg loudnorm measure (estimate, not LUFS)"),
    native("audio-silence-trim", "ffmpeg silencedetect+atrim (WAV/PCM)"),
    native("audio-silence-split", "ffmpeg silencedetect segmentation (WAV/PCM)"),
    native("audio-clipping-scan", "ffmpeg astats clipping count (WAV/PCM)"),
    native("audio-crest-dc-zcr", "ffmpeg astats (WAV/PCM)"),
    native("audio-goertzel-tone", "ffmpeg aspectralstats subset (single tone)"),
    native("image-resize", "ffmpeg scale (RGB buffer)"),
    native("image-crop", "ffmpeg crop (RGB buffer)"),
    native("image-flip-rotate", "ffmpeg hflip/vflip/transpose (RGB buffer)"),
    native("image-grayscale-invert", "ffmpeg hue/format gray, negate (RGB buffer)"),
    native("image-brightness-contrast", "ffmpeg eq (RGB buffer)"),
    native("image-box-blur", "ffmpeg boxblur (RGB buffer)"),
    native("image-unsharp", "ffmpeg unsharp (RGB buffer)"),
    native("image-histogram-dominant", "ffmpeg histogram/signalstats subset"),
    native("image-letterbox-fit", "ffmpeg scale+pad (RGB buffer)"),
    native("image-alpha-overlay", "ffmpeg overlay (RGB buffer, constant alpha)"),
    native("probe-wav", "ffprobe (WAV header)"),
    native("probe-png-ppm", "ffprobe (PNG IHDR / PPM header)"),
    native("probe-mp4-boxes", "ffprobe (MP4/MOV boxes, no codec decode)"),
    native("srt-parse-shift-scale", "ffmpeg subtitles timing filters (SRT)"),
    // Wave 16 native additions (wave16.rs + probe formats below).
    native("audio-biquad-eq", "ffmpeg equalizer/highpass/lowpass/shelves (WAV/PCM)"),
    native("audio-de-ess", "ffmpeg dynamic high-band attenuation (WAV/PCM)"),
    native("audio-stereo-width-mono-compat", "ffmpeg stereotools (WAV/PCM)"),
    native("audio-true-peak-approx", "ffmpeg loudnorm true-peak subset (4x cubic, approx)"),
    native("audio-loudness-range", "ffmpeg loudnorm LRA subset (gated percentiles, estimate)"),
    native("audio-waveform-peaks", "ffmpeg showwavespic peak buckets (WAV/PCM)"),
    native("audio-band-energies", "ffmpeg aspectralstats subset (Goertzel bank)"),
    native("audio-pitch-estimate", "autocorrelation pitch (WAV/PCM)"),
    native("audio-onset-detect", "energy-flux onset detection (WAV/PCM)"),
    native("audio-fade-curves", "ffmpeg afade curves (WAV/PCM)"),
    native("image-saturation-hue", "ffmpeg hue (RGB buffer)"),
    native("image-vignette", "ffmpeg vignette (RGB buffer)"),
    native("image-histogram-equalize", "ffmpeg histeq (RGB buffer)"),
    native("image-sobel-edges", "ffmpeg edgedetect subset (RGB buffer)"),
    native("image-palette-extract", "ffmpeg palettegen subset (RGB buffer)"),
    native("image-smart-crop", "saliency-centred crop to aspect (RGB buffer)"),
    native("image-border-tint", "ffmpeg drawbox/colorbalance subset (RGB buffer)"),
    native("caption-vtt-ass-parse", "ffmpeg subtitle demux subset (VTT/ASS text)"),
    native("caption-lint-audience", "editorial caption lint + reading-speed profiles"),
    native("caption-drift-fit", "two-anchor linear subtitle drift correction"),
    native("probe-gif-bmp-jpeg-webp", "ffprobe (GIF/BMP/JPEG SOF/WebP headers)"),
    native("probe-flac-mp3-ogg", "ffprobe (FLAC STREAMINFO / MP3 frame / OGG header)"),
    OpInfo { id: "video-encode", replaces: "libx264/AAC encode", engine: "ffmpeg-engine" },
    OpInfo { id: "video-decode", replaces: "codec decode of user clips", engine: "ffmpeg-engine" },
    OpInfo { id: "caption-burn-in", replaces: "libass rasterisation", engine: "ffmpeg-engine" },
    OpInfo { id: "soft-subtitle-mux", replaces: "mov_text mux", engine: "ffmpeg-engine" },
    OpInfo { id: "speech-synthesis", replaces: "flite/espeak/piper voice", engine: "tts-engine" },
    OpInfo { id: "atempo-pitch-preserve", replaces: "ffmpeg atempo", engine: "ffmpeg-engine" },
];

pub fn native_op_count() -> usize {
    OP_REGISTRY.iter().filter(|o| o.engine == "native-rust").count()
}
pub fn engine_op_count() -> usize {
    OP_REGISTRY.len() - native_op_count()
}

// ---------------------------------------------------------------- audio

fn clamp16(v: f64) -> i16 {
    v.round().clamp(-32768.0, 32767.0) as i16
}

/// Trim to `[start_secs, end_secs)` (end clamped to duration).
pub fn audio_trim(a: &PcmAudio, start_secs: f64, end_secs: f64) -> PcmAudio {
    let ch = a.channels.max(1) as usize;
    let sr = a.sample_rate as f64;
    let start = ((start_secs.max(0.0) * sr).round() as usize).min(a.frames());
    let end = ((end_secs.max(0.0) * sr).round() as usize).clamp(start, a.frames());
    PcmAudio {
        sample_rate: a.sample_rate,
        channels: a.channels,
        samples: a.samples[start * ch..end * ch].to_vec(),
    }
}

/// Concatenate with an equal-power crossfade. Both inputs must share
/// sample rate and channel count (resample/map natively first).
pub fn audio_concat_crossfade(a: &PcmAudio, b: &PcmAudio, fade_secs: f64) -> Result<PcmAudio, String> {
    if a.sample_rate != b.sample_rate || a.channels != b.channels {
        return Err("crossfade needs matching sample rate and channels".into());
    }
    let ch = a.channels.max(1) as usize;
    let fade = ((fade_secs.max(0.0) * a.sample_rate as f64).round() as usize)
        .min(a.frames()).min(b.frames());
    let mut samples = a.samples[..(a.frames() - fade) * ch].to_vec();
    for i in 0..fade {
        let t = if fade <= 1 { 1.0 } else { i as f64 / (fade - 1) as f64 };
        let (ga, gb) = ((1.0 - t).sqrt(), t.sqrt());
        for c in 0..ch {
            let va = a.samples[(a.frames() - fade + i) * ch + c] as f64;
            let vb = b.samples[i * ch + c] as f64;
            samples.push(clamp16(va * ga + vb * gb));
        }
    }
    samples.extend_from_slice(&b.samples[fade * ch..]);
    Ok(PcmAudio { sample_rate: a.sample_rate, channels: a.channels, samples })
}

pub fn audio_reverse(a: &PcmAudio) -> PcmAudio {
    let ch = a.channels.max(1) as usize;
    let mut samples = Vec::with_capacity(a.samples.len());
    for f in (0..a.frames()).rev() {
        samples.extend_from_slice(&a.samples[f * ch..(f + 1) * ch]);
    }
    PcmAudio { sample_rate: a.sample_rate, channels: a.channels, samples }
}

/// Speed change by resampling: duration divides by `factor`, pitch
/// moves with it. Pitch-preserving stretch stays ffmpeg `atempo`.
pub fn audio_speed_resample(a: &PcmAudio, factor: f64) -> Result<PcmAudio, String> {
    if !(0.25..=4.0).contains(&factor) || !factor.is_finite() {
        return Err(format!("speed factor {factor} out of range 0.25..=4"));
    }
    // Fewer samples at the same rate = faster (and higher pitch).
    let target = ((a.sample_rate as f64 / factor).round() as u32).max(1);
    let mut out = a.resample_linear(target);
    out.sample_rate = a.sample_rate;
    Ok(out)
}

pub fn audio_to_mono(a: &PcmAudio) -> PcmAudio {
    let ch = a.channels.max(1) as usize;
    if ch == 1 { return a.clone(); }
    let samples = (0..a.frames()).map(|f| {
        let sum: f64 = (0..ch).map(|c| a.samples[f * ch + c] as f64).sum();
        clamp16(sum / ch as f64)
    }).collect();
    PcmAudio { sample_rate: a.sample_rate, channels: 1, samples }
}

pub fn audio_to_stereo(a: &PcmAudio) -> PcmAudio {
    if a.channels == 2 { return a.clone(); }
    let mono = audio_to_mono(a);
    let mut samples = Vec::with_capacity(mono.samples.len() * 2);
    for s in &mono.samples { samples.push(*s); samples.push(*s); }
    PcmAudio { sample_rate: a.sample_rate, channels: 2, samples }
}

/// Per-channel gain in dB; `gains_db.len()` must equal channel count.
pub fn audio_channel_gain(a: &PcmAudio, gains_db: &[f64]) -> Result<PcmAudio, String> {
    let ch = a.channels.max(1) as usize;
    if gains_db.len() != ch {
        return Err(format!("need {ch} channel gains, got {}", gains_db.len()));
    }
    let mut out = a.clone();
    for (i, s) in out.samples.iter_mut().enumerate() {
        *s = clamp16(*s as f64 * 10f64.powf(gains_db[i % ch] / 20.0));
    }
    Ok(out)
}

pub fn audio_dc_offset(a: &PcmAudio) -> f64 {
    if a.samples.is_empty() { return 0.0; }
    a.samples.iter().map(|s| *s as f64 / 32768.0).sum::<f64>() / a.samples.len() as f64
}

/// Remove the measured DC offset; returns (audio, offset removed).
pub fn audio_remove_dc(a: &PcmAudio) -> (PcmAudio, f64) {
    let ch = a.channels.max(1) as usize;
    let mut means = vec![0.0f64; ch];
    for (i, s) in a.samples.iter().enumerate() { means[i % ch] += *s as f64; }
    if a.frames() > 0 { for m in &mut means { *m /= a.frames() as f64; } }
    let mut out = a.clone();
    for (i, s) in out.samples.iter_mut().enumerate() {
        *s = clamp16(*s as f64 - means[i % ch]);
    }
    (out, audio_dc_offset(a))
}

/// Envelope noise gate: frames whose smoothed level is below
/// `threshold_dbfs` are attenuated by `floor_db` (negative).
pub fn audio_noise_gate(a: &PcmAudio, threshold_dbfs: f64, floor_db: f64) -> PcmAudio {
    let ch = a.channels.max(1) as usize;
    let floor = 10f64.powf(floor_db.min(0.0) / 20.0);
    let coeff = 1.0 - (-1.0 / (0.01 * a.sample_rate.max(1) as f64)).exp();
    let mut env = 0.0f64;
    let mut gain = floor;
    let mut out = a.clone();
    for f in 0..a.frames() {
        let level = (0..ch).map(|c| (a.samples[f * ch + c] as f64 / 32768.0).abs())
            .fold(0.0f64, f64::max);
        env += (level - env) * coeff;
        let env_db = if env > 0.0 { 20.0 * env.log10() } else { -120.0 };
        let target = if env_db >= threshold_dbfs { 1.0 } else { floor };
        gain += (target - gain) * coeff;
        for c in 0..ch {
            out.samples[f * ch + c] = clamp16(a.samples[f * ch + c] as f64 * gain);
        }
    }
    out
}

/// Feed-forward compressor with attack/release envelope smoothing.
pub fn audio_compressor(a: &PcmAudio, threshold_db: f64, ratio: f64) -> PcmAudio {
    let ch = a.channels.max(1) as usize;
    let ratio = ratio.clamp(1.0, 20.0);
    let sr = a.sample_rate.max(1) as f64;
    let attack = 1.0 - (-1.0 / (0.003 * sr)).exp();
    let release = 1.0 - (-1.0 / (0.15 * sr)).exp();
    let mut env_db = -120.0f64;
    let mut out = a.clone();
    for f in 0..a.frames() {
        let level = (0..ch).map(|c| (a.samples[f * ch + c] as f64 / 32768.0).abs())
            .fold(0.0f64, f64::max);
        let level_db = if level > 0.0 { 20.0 * level.log10() } else { -120.0 };
        let coeff = if level_db > env_db { attack } else { release };
        env_db += (level_db - env_db) * coeff;
        let over = (env_db - threshold_db).max(0.0);
        let gain_db = -over * (1.0 - 1.0 / ratio);
        let gain = 10f64.powf(gain_db / 20.0);
        for c in 0..ch {
            out.samples[f * ch + c] = clamp16(a.samples[f * ch + c] as f64 * gain);
        }
    }
    out
}

/// Hard limiter at `ceiling` (0..1 linear); returns samples limited.
pub fn audio_limiter(a: &PcmAudio, ceiling: f64) -> (PcmAudio, usize) {
    let cap = (ceiling.clamp(0.01, 1.0) * 32767.0) as i32;
    let mut limited = 0usize;
    let samples = a.samples.iter().map(|s| {
        let v = (*s as i32).clamp(-cap, cap);
        if v != *s as i32 { limited += 1; }
        v as i16
    }).collect();
    (PcmAudio { sample_rate: a.sample_rate, channels: a.channels, samples }, limited)
}

/// Gated RMS loudness estimate: 400 ms blocks, absolute gate at
/// -70 dBFS and relative gate 10 dB below the ungated mean (the
/// BS.1770 gating shape without K-weighting). Labelled estimate.
pub fn audio_gated_rms_dbfs(a: &PcmAudio) -> f64 {
    let ch = a.channels.max(1) as usize;
    let block = ((a.sample_rate as f64 * 0.4) as usize).max(1);
    let mut powers: Vec<f64> = Vec::new();
    let mut f = 0;
    while f < a.frames() {
        let end = (f + block).min(a.frames());
        let mut sq = 0.0;
        for i in f..end {
            for c in 0..ch {
                let v = a.samples[i * ch + c] as f64 / 32768.0;
                sq += v * v;
            }
        }
        powers.push(sq / ((end - f) * ch) as f64);
        f = end;
    }
    let gated_mean = |ps: &[f64]| -> Option<f64> {
        if ps.is_empty() { None } else { Some(ps.iter().sum::<f64>() / ps.len() as f64) }
    };
    let abs: Vec<f64> = powers.iter().copied()
        .filter(|p| *p > 0.0 && 10.0 * p.log10() > -70.0).collect();
    let Some(first) = gated_mean(&abs) else { return -120.0 };
    let rel_threshold = 10.0 * first.log10() - 10.0;
    let rel: Vec<f64> = abs.iter().copied()
        .filter(|p| 10.0 * p.log10() > rel_threshold).collect();
    match gated_mean(&rel) {
        Some(p) if p > 0.0 => 10.0 * p.log10(),
        _ => -120.0,
    }
}

/// Trim leading/trailing silence natively; returns
/// (audio, seconds removed from start, seconds removed from end).
pub fn audio_silence_trim(a: &PcmAudio, threshold_dbfs: f64, pad_secs: f64)
    -> (PcmAudio, f64, f64)
{
    let ch = a.channels.max(1) as usize;
    let thresh = 10f64.powf(threshold_dbfs / 20.0) * 32768.0;
    let loud = |f: usize| (0..ch).any(|c| (a.samples[f * ch + c] as f64).abs() >= thresh);
    let first = (0..a.frames()).find(|f| loud(*f));
    let last = (0..a.frames()).rev().find(|f| loud(*f));
    let (Some(first), Some(last)) = (first, last) else {
        return (PcmAudio { sample_rate: a.sample_rate, channels: a.channels, samples: vec![] },
                a.duration_secs(), 0.0);
    };
    let pad = (pad_secs.max(0.0) * a.sample_rate as f64).round() as usize;
    let start = first.saturating_sub(pad);
    let end = (last + 1 + pad).min(a.frames());
    let sr = a.sample_rate.max(1) as f64;
    (PcmAudio { sample_rate: a.sample_rate, channels: a.channels,
                samples: a.samples[start * ch..end * ch].to_vec() },
     start as f64 / sr, (a.frames() - end) as f64 / sr)
}

/// Split at silences of at least `min_silence_secs`; segments keep
/// `pad_secs` of context on each side.
pub fn audio_split_at_silences(a: &PcmAudio, threshold_dbfs: f64,
                               min_silence_secs: f64, pad_secs: f64) -> Vec<PcmAudio> {
    let ranges = a.silence_ranges(threshold_dbfs, min_silence_secs);
    let total = a.duration_secs();
    let mut cuts: Vec<(f64, f64)> = Vec::new();
    let mut cursor = 0.0;
    for (s, e) in ranges {
        if s > cursor { cuts.push((cursor, s)); }
        cursor = cursor.max(e);
    }
    if cursor < total { cuts.push((cursor, total)); }
    cuts.iter()
        .map(|(s, e)| audio_trim(a, (s - pad_secs).max(0.0), (e + pad_secs).min(total)))
        .filter(|seg| seg.frames() > 0)
        .collect()
}

pub fn audio_clipped_samples(a: &PcmAudio) -> usize {
    a.samples.iter().filter(|s| **s >= 32767 || **s <= -32768).count()
}

pub fn audio_crest_factor_db(a: &PcmAudio) -> f64 {
    let peak_db = if a.peak() > 0.0 { 20.0 * a.peak().log10() } else { -120.0 };
    peak_db - a.rms_dbfs()
}

/// Zero crossings per second, averaged over channels.
pub fn audio_zero_crossing_rate(a: &PcmAudio) -> f64 {
    let ch = a.channels.max(1) as usize;
    if a.frames() < 2 || a.duration_secs() <= 0.0 { return 0.0; }
    let mut crossings = 0usize;
    for c in 0..ch {
        let mut prev = a.samples[c] >= 0;
        for f in 1..a.frames() {
            let cur = a.samples[f * ch + c] >= 0;
            if cur != prev { crossings += 1; }
            prev = cur;
        }
    }
    crossings as f64 / ch as f64 / a.duration_secs()
}

/// Goertzel power at one frequency (mono mix), normalised 0..~1.
pub fn audio_goertzel_power(a: &PcmAudio, freq_hz: f64) -> f64 {
    let mono = audio_to_mono(a);
    let n = mono.samples.len();
    if n == 0 || a.sample_rate == 0 { return 0.0; }
    let w = 2.0 * std::f64::consts::PI * freq_hz / a.sample_rate as f64;
    let coeff = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for s in &mono.samples {
        let s0 = *s as f64 / 32768.0 + coeff * s1 - s2;
        s2 = s1; s1 = s0;
    }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    (power / (n as f64 * n as f64) * 4.0).max(0.0)
}

// ---------------------------------------------------------------- image

pub fn image_resize_nearest(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    let mut out = RgbImage::solid(w.max(1), h.max(1), (0, 0, 0));
    for y in 0..out.height {
        for x in 0..out.width {
            let sx = (x as u64 * img.width as u64 / out.width as u64) as u32;
            let sy = (y as u64 * img.height as u64 / out.height as u64) as u32;
            out.set_pixel(x, y, img.pixel(sx.min(img.width - 1), sy.min(img.height - 1)));
        }
    }
    out
}

pub fn image_resize_bilinear(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    let mut out = RgbImage::solid(w.max(1), h.max(1), (0, 0, 0));
    for y in 0..out.height {
        let fy = if out.height <= 1 { 0.0 }
            else { y as f64 * (img.height - 1) as f64 / (out.height - 1) as f64 };
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(img.height - 1);
        let ty = fy - y0 as f64;
        for x in 0..out.width {
            let fx = if out.width <= 1 { 0.0 }
                else { x as f64 * (img.width - 1) as f64 / (out.width - 1) as f64 };
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(img.width - 1);
            let tx = fx - x0 as f64;
            let p = |px: u32, py: u32| img.pixel(px, py);
            let mix = |a: u8, b: u8, c: u8, d: u8| -> u8 {
                let top = a as f64 * (1.0 - tx) + b as f64 * tx;
                let bot = c as f64 * (1.0 - tx) + d as f64 * tx;
                (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8
            };
            let (p00, p10, p01, p11) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
            out.set_pixel(x, y, (
                mix(p00.0, p10.0, p01.0, p11.0),
                mix(p00.1, p10.1, p01.1, p11.1),
                mix(p00.2, p10.2, p01.2, p11.2),
            ));
        }
    }
    out
}

pub fn image_crop(img: &RgbImage, x: u32, y: u32, w: u32, h: u32) -> Result<RgbImage, String> {
    if x + w > img.width || y + h > img.height || w == 0 || h == 0 {
        return Err(format!("crop {x},{y} {w}x{h} outside {}x{}", img.width, img.height));
    }
    let mut out = RgbImage::solid(w, h, (0, 0, 0));
    for dy in 0..h {
        for dx in 0..w { out.set_pixel(dx, dy, img.pixel(x + dx, y + dy)); }
    }
    Ok(out)
}

pub fn image_flip_horizontal(img: &RgbImage) -> RgbImage {
    let mut out = img.clone();
    for y in 0..img.height {
        for x in 0..img.width {
            out.set_pixel(x, y, img.pixel(img.width - 1 - x, y));
        }
    }
    out
}

pub fn image_flip_vertical(img: &RgbImage) -> RgbImage {
    let mut out = img.clone();
    for y in 0..img.height {
        for x in 0..img.width {
            out.set_pixel(x, y, img.pixel(x, img.height - 1 - y));
        }
    }
    out
}

pub fn image_rotate90_cw(img: &RgbImage) -> RgbImage {
    let mut out = RgbImage::solid(img.height, img.width, (0, 0, 0));
    for y in 0..img.height {
        for x in 0..img.width {
            out.set_pixel(img.height - 1 - y, x, img.pixel(x, y));
        }
    }
    out
}

fn map_pixels(img: &RgbImage, f: impl Fn((u8, u8, u8)) -> (u8, u8, u8)) -> RgbImage {
    let mut out = img.clone();
    for px in out.pixels.chunks_exact_mut(3) {
        let (r, g, b) = f((px[0], px[1], px[2]));
        px[0] = r; px[1] = g; px[2] = b;
    }
    out
}

pub fn image_grayscale(img: &RgbImage) -> RgbImage {
    map_pixels(img, |(r, g, b)| {
        let y = (0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64).round() as u8;
        (y, y, y)
    })
}

pub fn image_invert(img: &RgbImage) -> RgbImage {
    map_pixels(img, |(r, g, b)| (255 - r, 255 - g, 255 - b))
}

/// Brightness in -1..1, contrast factor around mid-grey (1 = unchanged).
pub fn image_brightness_contrast(img: &RgbImage, brightness: f64, contrast: f64) -> RgbImage {
    map_pixels(img, |(r, g, b)| {
        let f = |v: u8| -> u8 {
            (((v as f64 / 255.0 - 0.5) * contrast + 0.5 + brightness) * 255.0)
                .round().clamp(0.0, 255.0) as u8
        };
        (f(r), f(g), f(b))
    })
}

/// Separable box blur, edge-clamped.
pub fn image_box_blur(img: &RgbImage, radius: u32) -> RgbImage {
    if radius == 0 { return img.clone(); }
    let r = radius as i64;
    let pass = |src: &RgbImage, horizontal: bool| -> RgbImage {
        let mut out = src.clone();
        for y in 0..src.height as i64 {
            for x in 0..src.width as i64 {
                let mut sum = [0u64; 3];
                let mut n = 0u64;
                for d in -r..=r {
                    let (sx, sy) = if horizontal {
                        ((x + d).clamp(0, src.width as i64 - 1), y)
                    } else {
                        (x, (y + d).clamp(0, src.height as i64 - 1))
                    };
                    let p = src.pixel(sx as u32, sy as u32);
                    sum[0] += p.0 as u64; sum[1] += p.1 as u64; sum[2] += p.2 as u64;
                    n += 1;
                }
                out.set_pixel(x as u32, y as u32,
                    ((sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8));
            }
        }
        out
    };
    pass(&pass(img, true), false)
}

/// Unsharp mask: original + amount * (original - blurred).
pub fn image_unsharp(img: &RgbImage, radius: u32, amount: f64) -> RgbImage {
    let blurred = image_box_blur(img, radius.max(1));
    let mut out = img.clone();
    for (o, b) in out.pixels.iter_mut().zip(blurred.pixels.iter()) {
        *o = (*o as f64 + amount * (*o as f64 - *b as f64)).round().clamp(0.0, 255.0) as u8;
    }
    out
}

pub fn image_luma_histogram(img: &RgbImage) -> [u64; 256] {
    let mut hist = [0u64; 256];
    for px in img.pixels.chunks_exact(3) {
        let y = (0.299 * px[0] as f64 + 0.587 * px[1] as f64 + 0.114 * px[2] as f64)
            .round().clamp(0.0, 255.0) as usize;
        hist[y] += 1;
    }
    hist
}

/// Most common 4-bit-per-channel colour bucket, returned as its centre.
pub fn image_dominant_color(img: &RgbImage) -> (u8, u8, u8) {
    let mut counts = std::collections::HashMap::new();
    for px in img.pixels.chunks_exact(3) {
        *counts.entry((px[0] >> 4, px[1] >> 4, px[2] >> 4)).or_insert(0u64) += 1;
    }
    let best = counts.into_iter().max_by_key(|(_, n)| *n)
        .map(|(k, _)| k).unwrap_or((0, 0, 0));
    (best.0 * 16 + 8, best.1 * 16 + 8, best.2 * 16 + 8)
}

/// Fit inside `w`x`h` preserving aspect, centred on `background`.
pub fn image_letterbox(img: &RgbImage, w: u32, h: u32, background: (u8, u8, u8)) -> RgbImage {
    let scale = (w as f64 / img.width as f64).min(h as f64 / img.height as f64);
    let nw = ((img.width as f64 * scale).round() as u32).clamp(1, w);
    let nh = ((img.height as f64 * scale).round() as u32).clamp(1, h);
    let resized = image_resize_bilinear(img, nw, nh);
    let mut out = RgbImage::solid(w, h, background);
    let (ox, oy) = ((w - nw) / 2, (h - nh) / 2);
    for y in 0..nh {
        for x in 0..nw { out.set_pixel(ox + x, oy + y, resized.pixel(x, y)); }
    }
    out
}

/// Constant-alpha overlay of `top` onto `base` at (x, y), clipped.
pub fn image_overlay_alpha(base: &RgbImage, top: &RgbImage, x: u32, y: u32, alpha: f64)
    -> RgbImage
{
    let alpha = alpha.clamp(0.0, 1.0);
    let mut out = base.clone();
    for ty in 0..top.height {
        for tx in 0..top.width {
            let (bx, by) = (x + tx, y + ty);
            if bx >= base.width || by >= base.height { continue; }
            let b = base.pixel(bx, by);
            let t = top.pixel(tx, ty);
            let mix = |bv: u8, tv: u8| {
                (bv as f64 * (1.0 - alpha) + tv as f64 * alpha).round() as u8
            };
            out.set_pixel(bx, by, (mix(b.0, t.0), mix(b.1, t.1), mix(b.2, t.2)));
        }
    }
    out
}

// ---------------------------------------------------------------- probe

/// Native container probe: everything readable without a codec.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaProbe {
    pub format: String,
    pub duration_secs: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub channels: Option<u16>,
    pub sample_rate: Option<u32>,
    /// MP4 handler types in order: vide / soun / text / subt ...
    pub track_kinds: Vec<String>,
    /// First codec fourcc per track (avc1, mp4a, tx3g, ...).
    pub track_codecs: Vec<String>,
    pub major_brand: Option<String>,
    /// moov appears before mdat (streamable without seeking to end).
    pub faststart: Option<bool>,
    pub file_bytes: u64,
    pub engine: String,
}

fn probe_base(format: &str, bytes: u64) -> MediaProbe {
    MediaProbe {
        format: format.into(), file_bytes: bytes,
        engine: "native-rust (no codec decode)".into(), ..Default::default()
    }
}

pub fn probe_bytes(data: &[u8]) -> Result<MediaProbe, String> {
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WAVE" {
        let audio = PcmAudio::from_wav_bytes(data)?;
        let mut p = probe_base("wav", data.len() as u64);
        p.duration_secs = Some(audio.duration_secs());
        p.channels = Some(audio.channels);
        p.sample_rate = Some(audio.sample_rate);
        p.track_kinds = vec!["soun".into()];
        p.track_codecs = vec!["pcm_s16le".into()];
        return Ok(p);
    }
    if data.len() >= 24 && &data[0..8] == b"\x89PNG\r\n\x1a\n" {
        let mut p = probe_base("png", data.len() as u64);
        p.width = Some(u32::from_be_bytes(data[16..20].try_into().unwrap()));
        p.height = Some(u32::from_be_bytes(data[20..24].try_into().unwrap()));
        p.track_kinds = vec!["vide".into()];
        p.track_codecs = vec!["png".into()];
        return Ok(p);
    }
    if data.len() >= 2 && &data[0..2] == b"P6" {
        let img = RgbImage::from_ppm_bytes(data)?;
        let mut p = probe_base("ppm", data.len() as u64);
        p.width = Some(img.width);
        p.height = Some(img.height);
        p.track_kinds = vec!["vide".into()];
        p.track_codecs = vec!["ppm".into()];
        return Ok(p);
    }

    // Wave 16: header-only probes for more containers (no decode).
    if data.len() >= 10 && (&data[0..6] == b"GIF87a" || &data[0..6] == b"GIF89a") {
        let mut p = probe_base("gif", data.len() as u64);
        p.width = Some(u16::from_le_bytes(data[6..8].try_into().unwrap()) as u32);
        p.height = Some(u16::from_le_bytes(data[8..10].try_into().unwrap()) as u32);
        p.track_kinds = vec!["vide".into()];
        p.track_codecs = vec!["gif".into()];
        return Ok(p);
    }
    if data.len() >= 26 && &data[0..2] == b"BM" {
        let dib = u32::from_le_bytes(data[14..18].try_into().unwrap());
        let mut p = probe_base("bmp", data.len() as u64);
        if dib >= 40 && data.len() >= 26 {
            p.width = Some(i32::from_le_bytes(data[18..22].try_into().unwrap()).unsigned_abs());
            p.height = Some(i32::from_le_bytes(data[22..26].try_into().unwrap()).unsigned_abs());
        }
        p.track_kinds = vec!["vide".into()];
        p.track_codecs = vec!["bmp".into()];
        return Ok(p);
    }
    if data.len() >= 4 && data[0] == 0xFF && data[1] == 0xD8 {
        // Walk JPEG markers to a Start-Of-Frame segment.
        let mut i = 2usize;
        while i + 4 <= data.len() {
            if data[i] != 0xFF { break; }
            let marker = data[i + 1];
            if marker == 0xD9 || marker == 0xDA { break; }
            let seg_len = u16::from_be_bytes(data[i + 2..i + 4].try_into().unwrap()) as usize;
            if seg_len < 2 || i + 2 + seg_len > data.len() { break; }
            if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC)
                && seg_len >= 7 {
                let mut p = probe_base("jpeg", data.len() as u64);
                p.height = Some(u16::from_be_bytes(data[i + 5..i + 7].try_into().unwrap()) as u32);
                p.width = Some(u16::from_be_bytes(data[i + 7..i + 9].try_into().unwrap()) as u32);
                p.track_kinds = vec!["vide".into()];
                p.track_codecs = vec!["mjpeg".into()];
                return Ok(p);
            }
            i += 2 + seg_len;
        }
        return Err("jpeg without a start-of-frame segment".into());
    }
    if data.len() >= 21 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        let mut p = probe_base("webp", data.len() as u64);
        match &data[12..16] {
            b"VP8 " if data.len() >= 30 => {
                p.width = Some((u16::from_le_bytes(data[26..28].try_into().unwrap()) & 0x3FFF) as u32);
                p.height = Some((u16::from_le_bytes(data[28..30].try_into().unwrap()) & 0x3FFF) as u32);
            }
            b"VP8L" if data.len() >= 25 => {
                let bits = u32::from_le_bytes(data[21..25].try_into().unwrap());
                p.width = Some((bits & 0x3FFF) + 1);
                p.height = Some(((bits >> 14) & 0x3FFF) + 1);
            }
            b"VP8X" if data.len() >= 30 => {
                p.width = Some(u32::from_le_bytes([data[24], data[25], data[26], 0]) + 1);
                p.height = Some(u32::from_le_bytes([data[27], data[28], data[29], 0]) + 1);
            }
            _ => {}
        }
        p.track_kinds = vec!["vide".into()];
        p.track_codecs = vec!["webp".into()];
        return Ok(p);
    }
    if data.len() >= 42 && &data[0..4] == b"fLaC" {
        // STREAMINFO is the first metadata block: sample rate (20 bits),
        // channels-1 (3 bits) and total samples (36 bits) are packed
        // from byte 18 of the file.
        let packed = &data[18..26];
        let sample_rate = ((packed[0] as u32) << 12) | ((packed[1] as u32) << 4)
            | ((packed[2] as u32) >> 4);
        let channels = ((packed[2] >> 1) & 0x07) + 1;
        let total_samples = (((packed[3] & 0x0F) as u64) << 32)
            | u32::from_be_bytes(packed[4..8].try_into().unwrap()) as u64;
        let mut p = probe_base("flac", data.len() as u64);
        p.sample_rate = Some(sample_rate);
        p.channels = Some(channels as u16);
        if sample_rate > 0 && total_samples > 0 {
            p.duration_secs = Some(total_samples as f64 / sample_rate as f64);
        }
        p.track_kinds = vec!["soun".into()];
        p.track_codecs = vec!["flac".into()];
        return Ok(p);
    }
    if data.len() >= 27 && &data[0..4] == b"OggS" {
        let mut p = probe_base("ogg", data.len() as u64);
        let head = &data[..data.len().min(128)];
        let codec = if head.windows(7).any(|w| w == b"\x01vorbis") {
            "vorbis"
        } else if head.windows(8).any(|w| w == b"OpusHead") {
            "opus"
        } else { "ogg" };
        p.track_kinds = vec!["soun".into()];
        p.track_codecs = vec![codec.into()];
        return Ok(p);
    }
    {
        // MP3: optional ID3v2 tag, then an MPEG audio frame header.
        let mut offset = 0usize;
        if data.len() >= 10 && &data[0..3] == b"ID3" {
            let size = ((data[6] as usize & 0x7F) << 21) | ((data[7] as usize & 0x7F) << 14)
                | ((data[8] as usize & 0x7F) << 7) | (data[9] as usize & 0x7F);
            offset = 10 + size;
        }
        if data.len() >= offset + 4 && data[offset] == 0xFF
            && (data[offset + 1] & 0xE0) == 0xE0 {
            let version_bits = (data[offset + 1] >> 3) & 0x03;
            let layer_bits = (data[offset + 1] >> 1) & 0x03;
            let rate_index = (data[offset + 2] >> 2) & 0x03;
            let channel_mode = (data[offset + 3] >> 6) & 0x03;
            let base_rates = [44100u32, 48000, 32000];
            if version_bits != 1 && layer_bits != 0 && rate_index != 3 {
                let divisor = match version_bits { 3 => 1, 2 => 2, _ => 4 };
                let mut p = probe_base("mp3", data.len() as u64);
                p.sample_rate = Some(base_rates[rate_index as usize] / divisor);
                p.channels = Some(if channel_mode == 3 { 1 } else { 2 });
                p.track_kinds = vec!["soun".into()];
                p.track_codecs = vec!["mp3".into()];
                return Ok(p);
            }
        }
    }
    if data.len() >= 8 && &data[4..8] == b"ftyp" {
        return probe_mp4(data);
    }
    Err("unrecognised container (native probe covers wav/png/ppm/mp4/gif/bmp/jpeg/webp/flac/mp3/ogg)".into())
}

pub fn probe_file(path: &Path) -> Result<MediaProbe, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    probe_bytes(&data)
}

struct BoxHead { kind: [u8; 4], start: usize, size: usize, header: usize }

fn box_head(data: &[u8], offset: usize, limit: usize) -> Option<BoxHead> {
    if offset + 8 > limit || offset + 8 > data.len() { return None; }
    let size32 = u32::from_be_bytes(data[offset..offset + 4].try_into().ok()?) as usize;
    let kind: [u8; 4] = data[offset + 4..offset + 8].try_into().ok()?;
    let (size, header) = match size32 {
        1 => {
            if offset + 16 > data.len() { return None; }
            (u64::from_be_bytes(data[offset + 8..offset + 16].try_into().ok()?) as usize, 16)
        }
        0 => (limit - offset, 8),
        s => (s, 8),
    };
    if size < header || offset + size > limit.max(data.len()).min(data.len()) && offset + size > data.len() {
        // Tolerate a truncated final box by clamping to the file.
        if offset + header > data.len() { return None; }
    }
    Some(BoxHead { kind, start: offset, size: size.min(data.len() - offset), header })
}

fn walk_boxes(data: &[u8], start: usize, end: usize, depth: usize,
              out: &mut Vec<(String, usize, usize, usize, usize)>) {
    // (kind, start, size, header, depth)
    let mut offset = start;
    while let Some(b) = box_head(data, offset, end) {
        if b.size == 0 { break; }
        let kind = String::from_utf8_lossy(&b.kind).into_owned();
        out.push((kind.clone(), b.start, b.size, b.header, depth));
        if matches!(kind.as_str(), "moov" | "trak" | "mdia" | "minf" | "stbl" | "edts" | "dinf")
            && depth < 8
        {
            walk_boxes(data, b.start + b.header, b.start + b.size, depth + 1, out);
        }
        offset = b.start + b.size;
        if offset >= end { break; }
    }
}

fn probe_mp4(data: &[u8]) -> Result<MediaProbe, String> {
    let mut boxes = Vec::new();
    walk_boxes(data, 0, data.len(), 0, &mut boxes);
    let mut p = probe_base("mp4", data.len() as u64);
    let mut moov_at: Option<usize> = None;
    let mut mdat_at: Option<usize> = None;
    for (kind, start, size, header, _) in &boxes {
        let body = &data[start + header..start + size];
        match kind.as_str() {
            "ftyp" if body.len() >= 4 => {
                p.major_brand = Some(String::from_utf8_lossy(&body[0..4]).into_owned());
            }
            "moov" => moov_at = Some(*start),
            "mdat" => mdat_at = Some(*start),
            "mvhd" if body.len() >= 20 => {
                let version = body[0];
                let (timescale, duration) = if version == 1 && body.len() >= 32 {
                    (u32::from_be_bytes(body[20..24].try_into().unwrap()),
                     u64::from_be_bytes(body[24..32].try_into().unwrap()))
                } else {
                    (u32::from_be_bytes(body[12..16].try_into().unwrap()),
                     u32::from_be_bytes(body[16..20].try_into().unwrap()) as u64)
                };
                if timescale > 0 {
                    p.duration_secs = Some(duration as f64 / timescale as f64);
                }
            }
            "tkhd" if body.len() >= 8 => {
                let w = u32::from_be_bytes(body[body.len() - 8..body.len() - 4].try_into().unwrap());
                let h = u32::from_be_bytes(body[body.len() - 4..].try_into().unwrap());
                if w > 0 && p.width.is_none() {
                    p.width = Some(w >> 16);
                    p.height = Some(h >> 16);
                }
            }
            "hdlr" if body.len() >= 12 => {
                p.track_kinds.push(String::from_utf8_lossy(&body[8..12]).into_owned());
            }
            "stsd" if body.len() >= 16 => {
                p.track_codecs.push(String::from_utf8_lossy(&body[12..16]).into_owned());
            }
            _ => {}
        }
    }
    p.faststart = match (moov_at, mdat_at) {
        (Some(moov), Some(mdat)) => Some(moov < mdat),
        _ => None,
    };
    if moov_at.is_none() {
        return Err("mp4 without moov box (truncated or not an mp4)".into());
    }
    Ok(p)
}

// ------------------------------------------------------------------ SRT

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SrtCue {
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
}

fn parse_srt_time(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let mut parts = s.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let sec: f64 = parts.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

pub fn parse_srt(text: &str) -> Result<Vec<SrtCue>, String> {
    let mut cues = Vec::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let lines: Vec<&str> = block.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() { continue; }
        let timing = lines.iter().find(|l| l.contains("-->"))
            .ok_or_else(|| format!("srt block without timing: {:?}", lines[0]))?;
        let (a, b) = timing.split_once("-->").unwrap();
        let start = parse_srt_time(a).ok_or("bad srt start time")?;
        let end = parse_srt_time(b.split_whitespace().next().unwrap_or(""))
            .ok_or("bad srt end time")?;
        let idx = lines.iter().position(|l| l.contains("-->")).unwrap();
        cues.push(SrtCue { start_secs: start, end_secs: end,
                           text: lines[idx + 1..].join("\n") });
    }
    Ok(cues)
}

fn format_srt_time(secs: f64) -> String {
    let secs = secs.max(0.0);
    let ms = (secs.fract() * 1000.0).round() as u64;
    let total = secs.floor() as u64 + ms / 1000;
    format!("{:02}:{:02}:{:02},{:03}",
            total / 3600, (total / 60) % 60, total % 60, ms % 1000)
}

pub fn format_srt(cues: &[SrtCue]) -> String {
    cues.iter().enumerate().map(|(i, c)| format!(
        "{}\n{} --> {}\n{}\n", i + 1,
        format_srt_time(c.start_secs), format_srt_time(c.end_secs), c.text))
        .collect::<Vec<_>>().join("\n")
}

/// Shift every cue by `offset_secs` (clamped at zero, order kept).
pub fn srt_shift(cues: &[SrtCue], offset_secs: f64) -> Vec<SrtCue> {
    cues.iter().map(|c| SrtCue {
        start_secs: (c.start_secs + offset_secs).max(0.0),
        end_secs: (c.end_secs + offset_secs).max(0.0),
        text: c.text.clone(),
    }).collect()
}

/// Scale timings around an anchor (frame-rate conversion shape).
pub fn srt_scale(cues: &[SrtCue], factor: f64, anchor_secs: f64) -> Vec<SrtCue> {
    cues.iter().map(|c| SrtCue {
        start_secs: anchor_secs + (c.start_secs - anchor_secs) * factor,
        end_secs: anchor_secs + (c.end_secs - anchor_secs) * factor,
        text: c.text.clone(),
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_with_silence() -> PcmAudio {
        let mut a = PcmAudio::silence(8000, 1, 0.5);
        a.samples.extend(PcmAudio::tone(440.0, 1.0, 8000).samples);
        a.samples.extend(PcmAudio::silence(8000, 1, 0.5).samples);
        a
    }

    #[test]
    fn registry_labels_engines_honestly() {
        assert!(native_op_count() >= 25, "{}", native_op_count());
        assert!(engine_op_count() >= 5);
        assert!(OP_REGISTRY.iter().any(|o| o.id == "video-encode" && o.engine == "ffmpeg-engine"));
        assert!(OP_REGISTRY.iter().all(|o| o.engine == "native-rust"
            || o.engine.ends_with("-engine")));
    }

    #[test]
    fn audio_ops_trim_gate_compress_limit_silence() {
        let a = tone_with_silence();
        let (trimmed, head, tail) = audio_silence_trim(&a, -45.0, 0.05);
        assert!((head - 0.45).abs() < 0.03 && (tail - 0.45).abs() < 0.03, "{head} {tail}");
        assert!((trimmed.duration_secs() - 1.1).abs() < 0.05);
        let segments = audio_split_at_silences(&a, -45.0, 0.3, 0.0);
        assert_eq!(segments.len(), 1);
        let loud = PcmAudio::tone(440.0, 0.5, 8000);
        let gated = audio_noise_gate(&a, -20.0, -40.0);
        assert!(gated.samples[..100].iter().all(|s| s.abs() < 200));
        let compressed = audio_compressor(&loud, -20.0, 4.0);
        assert!(compressed.peak() < loud.peak());
        let (limited, n) = audio_limiter(&loud, 0.1);
        assert!(n > 0 && limited.peak() <= 0.11);
        assert!(audio_gated_rms_dbfs(&loud) > audio_gated_rms_dbfs(&a));
        assert!(audio_goertzel_power(&loud, 440.0) > audio_goertzel_power(&loud, 880.0) * 5.0);
        assert!(audio_zero_crossing_rate(&loud) > 700.0);
        assert_eq!(audio_reverse(&loud).frames(), loud.frames());
        let faster = audio_speed_resample(&loud, 2.0).unwrap();
        assert!((faster.duration_secs() - 0.25).abs() < 0.01);
        assert!(audio_speed_resample(&loud, 9.0).is_err());
        let joined = audio_concat_crossfade(&loud, &loud, 0.1).unwrap();
        assert!((joined.duration_secs() - 0.9).abs() < 0.01);
        let stereo = audio_to_stereo(&loud);
        assert_eq!(audio_to_mono(&stereo).channels, 1);
        assert!(audio_channel_gain(&stereo, &[0.0]).is_err());
        let mut dc = loud.clone();
        for s in &mut dc.samples { *s = clamp16(*s as f64 + 3000.0); }
        let (fixed, offset) = audio_remove_dc(&dc);
        assert!(offset > 0.05 && audio_dc_offset(&fixed).abs() < 0.01);
        assert!(audio_crest_factor_db(&loud) > 2.0 && audio_crest_factor_db(&loud) < 5.0);
    }

    #[test]
    fn image_ops_resize_crop_flip_blur_letterbox() {
        let img = RgbImage::gradient(64, 48, &["102030", "e0f0ff"]);
        assert_eq!(image_resize_bilinear(&img, 32, 24).width, 32);
        assert_eq!(image_resize_nearest(&img, 16, 16).height, 16);
        assert_eq!(image_crop(&img, 4, 4, 20, 10).unwrap().width, 20);
        assert!(image_crop(&img, 60, 0, 20, 10).is_err());
        assert_eq!(image_rotate90_cw(&img).width, 48);
        assert_eq!(image_flip_horizontal(&image_flip_horizontal(&img)), img);
        assert_eq!(image_flip_vertical(&image_flip_vertical(&img)), img);
        let gray = image_grayscale(&img);
        assert!(gray.pixels.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]));
        assert_eq!(image_invert(&image_invert(&img)), img);
        let blurred = image_box_blur(&img, 2);
        assert_eq!(blurred.width, 64);
        assert_eq!(image_unsharp(&img, 1, 0.5).height, 48);
        assert_eq!(image_luma_histogram(&img).iter().sum::<u64>(), 64 * 48);
        let boxed = image_letterbox(&img, 64, 64, (0, 0, 0));
        assert_eq!(boxed.pixel(0, 0), (0, 0, 0));
        let over = image_overlay_alpha(&img, &RgbImage::solid(8, 8, (255, 0, 0)), 0, 0, 1.0);
        assert_eq!(over.pixel(0, 0), (255, 0, 0));
        let _ = image_dominant_color(&img);
        let bright = image_brightness_contrast(&img, 0.2, 1.0);
        assert!(bright.pixel(0, 47).0 >= img.pixel(0, 47).0);
    }

    #[test]
    fn probe_and_srt_native() {
        let img = RgbImage::solid(20, 10, (9, 9, 9));
        let p = probe_bytes(&img.to_png_bytes()).unwrap();
        assert_eq!((p.format.as_str(), p.width, p.height), ("png", Some(20), Some(10)));
        // Synthetic MP4: ftyp + moov(mvhd, trak(tkhd, mdia(hdlr, minf(stbl(stsd)))))) + mdat.
        fn bx(kind: &str, body: &[u8]) -> Vec<u8> {
            let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            v.extend_from_slice(kind.as_bytes());
            v.extend_from_slice(body);
            v
        }
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&12500u32.to_be_bytes());
        let mut tkhd = vec![0u8; 92];
        tkhd[84..88].copy_from_slice(&(540u32 << 16).to_be_bytes());
        tkhd[88..92].copy_from_slice(&(960u32 << 16).to_be_bytes());
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(b"vide");
        let mut stsd = vec![0u8; 16];
        stsd[12..16].copy_from_slice(b"avc1");
        let trak = bx("trak", &[bx("tkhd", &tkhd),
            bx("mdia", &[bx("hdlr", &hdlr),
                bx("minf", &bx("stbl", &bx("stsd", &stsd)))].concat())].concat());
        let mp4 = [bx("ftyp", b"isom\x00\x00\x02\x00isomiso2"),
                   bx("moov", &[bx("mvhd", &mvhd), trak].concat()),
                   bx("mdat", &[0u8; 16])].concat();
        let p = probe_bytes(&mp4).unwrap();
        assert_eq!(p.duration_secs, Some(12.5));
        assert_eq!((p.width, p.height), (Some(540), Some(960)));
        assert_eq!(p.track_kinds, vec!["vide"]);
        assert_eq!(p.track_codecs, vec!["avc1"]);
        assert_eq!(p.faststart, Some(true));
        assert!(probe_bytes(b"not media at all").is_err());

        // Wave 16 header probes: GIF, BMP, JPEG, WebP, FLAC, MP3, OGG.
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&240u16.to_le_bytes());
        gif.extend_from_slice(&[0u8; 16]);
        let p = probe_bytes(&gif).unwrap();
        assert_eq!((p.format.as_str(), p.width, p.height), ("gif", Some(320), Some(240)));
        let mut bmp = vec![0u8; 54];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&640i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-480i32).to_le_bytes());
        let p = probe_bytes(&bmp).unwrap();
        assert_eq!((p.width, p.height), (Some(640), Some(480)));
        // JPEG: SOI + APP0 + SOF0 (height 480, width 640).
        let jpeg: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00,
            0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x01, 0xE0, 0x02, 0x80, 0x01, 0x01, 0x11, 0x00];
        let p = probe_bytes(&jpeg).unwrap();
        assert_eq!((p.format.as_str(), p.width, p.height), ("jpeg", Some(640), Some(480)));
        // WebP VP8X canvas 800x600 (stored minus one, 24-bit LE).
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&22u32.to_le_bytes());
        webp.extend_from_slice(b"WEBPVP8X");
        webp.extend_from_slice(&10u32.to_le_bytes());
        webp.extend_from_slice(&[0u8; 4]);
        webp.extend_from_slice(&799u32.to_le_bytes()[..3]);
        webp.extend_from_slice(&599u32.to_le_bytes()[..3]);
        let p = probe_bytes(&webp).unwrap();
        assert_eq!((p.width, p.height), (Some(800), Some(600)));
        // FLAC STREAMINFO: 44100 Hz, stereo, 44100 total samples.
        let mut flac = b"fLaC".to_vec();
        flac.extend_from_slice(&[0x00, 0x00, 0x00, 34]); // block header
        flac.extend_from_slice(&[0u8; 10]); // min/max block+frame sizes
        let sr = 44100u32;
        let total = 44100u64;
        flac.push((sr >> 12) as u8);
        flac.push((sr >> 4) as u8);
        flac.push((((sr & 0xF) << 4) | (1 << 1) | 0) as u8); // sr low, ch-1=1, bps hi
        flac.push(((total >> 32) & 0xF) as u8);
        flac.extend_from_slice(&(total as u32).to_be_bytes());
        flac.extend_from_slice(&[0u8; 16]); // MD5
        let p = probe_bytes(&flac).unwrap();
        assert_eq!(p.sample_rate, Some(44100));
        assert_eq!(p.channels, Some(2));
        assert_eq!(p.duration_secs, Some(1.0));
        // MP3 frame header: MPEG1 Layer III, 44100 Hz, stereo.
        let mp3 = [0xFF, 0xFB, 0x90, 0x00, 0, 0, 0, 0];
        let p = probe_bytes(&mp3).unwrap();
        assert_eq!((p.format.as_str(), p.sample_rate, p.channels),
                   ("mp3", Some(44100), Some(2)));
        let mut ogg = b"OggS".to_vec();
        ogg.extend_from_slice(&[0u8; 23]);
        ogg.extend_from_slice(b"\x01vorbis");
        ogg.extend_from_slice(&[0u8; 16]);
        let p = probe_bytes(&ogg).unwrap();
        assert_eq!(p.track_codecs, vec!["vorbis"]);

        let cues = parse_srt("1\n00:00:01,000 --> 00:00:03,500\nHello world\n\n\
                              2\n00:00:04,000 --> 00:00:05,000\nSecond line\n").unwrap();
        assert_eq!(cues.len(), 2);
        let shifted = srt_shift(&cues, 1.5);
        assert_eq!(shifted[0].start_secs, 2.5);
        let scaled = srt_scale(&cues, 2.0, 0.0);
        assert_eq!(scaled[1].end_secs, 10.0);
        assert_eq!(parse_srt(&format_srt(&cues)).unwrap(), cues);
    }
}
