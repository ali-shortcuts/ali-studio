//! Wave 16 (lane I): deeper native media operations, caption tools,
//! QC and recipes for the studio.
//!
//! Everything in this module is native Rust over PCM/RGB buffers and
//! text: RBJ biquad EQ, de-essing, stereo width and mono
//! compatibility, true-peak approximation (4x cubic oversampling,
//! labelled an approximation, not a certified BS.1770 meter),
//! loudness range from gated block percentiles (estimate, not LUFS),
//! waveform peaks for UI drawing, Goertzel band energies,
//! autocorrelation pitch, onset detection; image saturation, hue
//! rotation (YIQ approximation), vignette, histogram equalisation,
//! Sobel edges, palette extraction, saliency smart-crop, border and
//! colour-temperature tint; WebVTT/ASS caption parsing, caption lint,
//! audience reading-speed profiles, two-anchor drift fitting and
//! proportional cue splitting; plus a 24-check QC extension and four
//! runnable native recipes. Codec encode/decode, caption
//! rasterisation and speech synthesis stay labelled engines in the
//! render path (see `native_ops::OP_REGISTRY`); nothing here shells
//! out.

use crate::native_ops::{audio_gated_rms_dbfs, audio_goertzel_power, format_srt,
                        parse_srt, SrtCue};
use crate::qc::{qc_audio, qc_image, qc_srt, QcCheck, QcReport, QcStatus};
use crate::studio_native::{PcmAudio, RgbImage};
use serde::{Deserialize, Serialize};
use std::path::Path;

fn clamp16(v: f64) -> i16 { v.round().clamp(-32768.0, 32767.0) as i16 }

// ------------------------------------------------------------------ audio

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum BiquadKind { LowPass, HighPass, Peaking, LowShelf, HighShelf }

/// One RBJ-cookbook biquad section, applied per channel with its own
/// state. Coefficients are computed natively; this replaces the
/// ffmpeg `equalizer`/`highpass`/`lowpass` filters for WAV/PCM.
pub fn audio_biquad(a: &PcmAudio, kind: BiquadKind, freq_hz: f64, q: f64,
                    gain_db: f64) -> Result<PcmAudio, String> {
    let sr = a.sample_rate as f64;
    if sr <= 0.0 || !(20.0..sr / 2.0).contains(&freq_hz) {
        return Err(format!("biquad frequency {freq_hz} Hz outside 20..{}", sr / 2.0));
    }
    let q = q.clamp(0.1, 18.0);
    let w0 = 2.0 * std::f64::consts::PI * freq_hz / sr;
    let (cos_w, sin_w) = (w0.cos(), w0.sin());
    let alpha = sin_w / (2.0 * q);
    let big_a = 10f64.powf(gain_db / 40.0);
    let (b0, b1, b2, a0, a1, a2) = match kind {
        BiquadKind::LowPass => ((1.0 - cos_w) / 2.0, 1.0 - cos_w, (1.0 - cos_w) / 2.0,
                                1.0 + alpha, -2.0 * cos_w, 1.0 - alpha),
        BiquadKind::HighPass => ((1.0 + cos_w) / 2.0, -(1.0 + cos_w), (1.0 + cos_w) / 2.0,
                                 1.0 + alpha, -2.0 * cos_w, 1.0 - alpha),
        BiquadKind::Peaking => (1.0 + alpha * big_a, -2.0 * cos_w, 1.0 - alpha * big_a,
                                1.0 + alpha / big_a, -2.0 * cos_w, 1.0 - alpha / big_a),
        BiquadKind::LowShelf => {
            let s = 2.0 * big_a.sqrt() * alpha;
            (big_a * ((big_a + 1.0) - (big_a - 1.0) * cos_w + s),
             2.0 * big_a * ((big_a - 1.0) - (big_a + 1.0) * cos_w),
             big_a * ((big_a + 1.0) - (big_a - 1.0) * cos_w - s),
             (big_a + 1.0) + (big_a - 1.0) * cos_w + s,
             -2.0 * ((big_a - 1.0) + (big_a + 1.0) * cos_w),
             (big_a + 1.0) + (big_a - 1.0) * cos_w - s)
        }
        BiquadKind::HighShelf => {
            let s = 2.0 * big_a.sqrt() * alpha;
            (big_a * ((big_a + 1.0) + (big_a - 1.0) * cos_w + s),
             -2.0 * big_a * ((big_a - 1.0) + (big_a + 1.0) * cos_w),
             big_a * ((big_a + 1.0) + (big_a - 1.0) * cos_w - s),
             (big_a + 1.0) - (big_a - 1.0) * cos_w + s,
             2.0 * ((big_a - 1.0) - (big_a + 1.0) * cos_w),
             (big_a + 1.0) - (big_a - 1.0) * cos_w - s)
        }
    };
    let (b0, b1, b2, a1, a2) = (b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0);
    let ch = a.channels.max(1) as usize;
    let mut out = a.clone();
    for c in 0..ch {
        let (mut x1, mut x2, mut y1, mut y2) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for f in 0..a.frames() {
            let x = a.samples[f * ch + c] as f64;
            let y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
            x2 = x1; x1 = x; y2 = y1; y1 = y;
            out.samples[f * ch + c] = clamp16(y);
        }
    }
    Ok(out)
}

/// Three-band EQ: low shelf 200 Hz, peaking 1 kHz, high shelf 6 kHz.
pub fn audio_three_band_eq(a: &PcmAudio, low_db: f64, mid_db: f64, high_db: f64)
    -> Result<PcmAudio, String>
{
    let a = audio_biquad(a, BiquadKind::LowShelf, 200.0, 0.7, low_db.clamp(-15.0, 15.0))?;
    let a = audio_biquad(&a, BiquadKind::Peaking, 1000.0, 0.9, mid_db.clamp(-15.0, 15.0))?;
    audio_biquad(&a, BiquadKind::HighShelf, 6000.0, 0.7, high_db.clamp(-15.0, 15.0))
}

/// De-esser: split at 5 kHz with native biquads; the high band is
/// compressed when its smoothed level passes `threshold_dbfs`, then
/// recombined. Simple and honest: a dynamic high-band attenuator,
/// not a look-ahead mastering de-esser.
pub fn audio_de_ess(a: &PcmAudio, threshold_dbfs: f64, max_reduction_db: f64)
    -> Result<(PcmAudio, f64), String>
{
    let low = audio_biquad(a, BiquadKind::LowPass, 5000.0, 0.7, 0.0)?;
    let high = audio_biquad(a, BiquadKind::HighPass, 5000.0, 0.7, 0.0)?;
    let ch = a.channels.max(1) as usize;
    let coeff = 1.0 - (-1.0 / (0.005 * a.sample_rate.max(1) as f64)).exp();
    let (mut env, mut gain, mut worst) = (0.0f64, 1.0f64, 0.0f64);
    let mut out = a.clone();
    for f in 0..a.frames() {
        let level = (0..ch).map(|c| (high.samples[f * ch + c] as f64 / 32768.0).abs())
            .fold(0.0f64, f64::max);
        env += (level - env) * coeff;
        let env_db = if env > 0.0 { 20.0 * env.log10() } else { -120.0 };
        let over = (env_db - threshold_dbfs).max(0.0);
        let reduction_db = over.min(max_reduction_db.abs());
        worst = worst.max(reduction_db);
        let target = 10f64.powf(-reduction_db / 20.0);
        gain += (target - gain) * coeff;
        for c in 0..ch {
            out.samples[f * ch + c] = clamp16(
                low.samples[f * ch + c] as f64 + high.samples[f * ch + c] as f64 * gain);
        }
    }
    Ok((out, worst))
}

/// Stereo width by mid/side scaling: 0 = mono, 1 = unchanged, 2 = wide.
pub fn audio_stereo_width(a: &PcmAudio, width: f64) -> Result<PcmAudio, String> {
    if a.channels != 2 {
        return Err("stereo width needs a stereo buffer".into());
    }
    let width = width.clamp(0.0, 2.0);
    let mut out = a.clone();
    for f in 0..a.frames() {
        let (l, r) = (a.samples[f * 2] as f64, a.samples[f * 2 + 1] as f64);
        let (mid, side) = ((l + r) / 2.0, (l - r) / 2.0 * width);
        out.samples[f * 2] = clamp16(mid + side);
        out.samples[f * 2 + 1] = clamp16(mid - side);
    }
    Ok(out)
}

/// L/R correlation coefficient: 1 = identical, 0 = unrelated,
/// negative = out of phase (mono fold-down will cancel).
pub fn audio_mono_compatibility(a: &PcmAudio) -> f64 {
    if a.channels != 2 || a.frames() == 0 { return 1.0; }
    let (mut ll, mut rr, mut lr) = (0.0f64, 0.0f64, 0.0f64);
    for f in 0..a.frames() {
        let (l, r) = (a.samples[f * 2] as f64, a.samples[f * 2 + 1] as f64);
        ll += l * l; rr += r * r; lr += l * r;
    }
    if ll <= 0.0 || rr <= 0.0 { return 1.0; }
    (lr / (ll.sqrt() * rr.sqrt())).clamp(-1.0, 1.0)
}

/// True-peak approximation: Catmull-Rom interpolation at 4x between
/// samples, per channel. Catches inter-sample overshoot a plain
/// sample-peak meter misses; still an approximation, not a
/// certified oversampling meter.
pub fn audio_true_peak_dbfs(a: &PcmAudio) -> f64 {
    let ch = a.channels.max(1) as usize;
    let mut peak = a.peak();
    if a.frames() >= 4 {
        let at = |f: isize, c: usize| -> f64 {
            let f = f.clamp(0, a.frames() as isize - 1) as usize;
            a.samples[f * ch + c] as f64 / 32768.0
        };
        for c in 0..ch {
            for f in 0..a.frames() as isize - 1 {
                let (p0, p1, p2, p3) = (at(f - 1, c), at(f, c), at(f + 1, c), at(f + 2, c));
                for step in 1..4 {
                    let t = step as f64 / 4.0;
                    let v = 0.5 * ((2.0 * p1) + (-p0 + p2) * t
                        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t);
                    peak = peak.max(v.abs());
                }
            }
        }
    }
    if peak > 0.0 { 20.0 * peak.log10() } else { -120.0 }
}

/// Loudness range estimate: 10th..95th percentile spread of gated
/// 400 ms block levels (the EBU LRA shape without K-weighting).
pub fn audio_loudness_range_db(a: &PcmAudio) -> f64 {
    let ch = a.channels.max(1) as usize;
    let block = ((a.sample_rate as f64 * 0.4) as usize).max(1);
    let mut levels: Vec<f64> = Vec::new();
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
        let power = sq / ((end - f) * ch) as f64;
        if power > 0.0 {
            let db = 10.0 * power.log10();
            if db > -70.0 { levels.push(db); }
        }
        f = end;
    }
    if levels.len() < 4 { return 0.0; }
    levels.sort_by(|x, y| x.partial_cmp(y).unwrap());
    let pct = |p: f64| levels[((levels.len() - 1) as f64 * p).round() as usize];
    (pct(0.95) - pct(0.10)).max(0.0)
}

/// Min/max peak buckets for drawing a waveform in the UI.
pub fn audio_waveform_peaks(a: &PcmAudio, buckets: usize) -> Vec<(f32, f32)> {
    let buckets = buckets.clamp(1, 4096);
    let ch = a.channels.max(1) as usize;
    (0..buckets).map(|b| {
        let start = b * a.frames() / buckets;
        let end = ((b + 1) * a.frames() / buckets).max(start);
        let (mut lo, mut hi) = (0.0f32, 0.0f32);
        for f in start..end.min(a.frames()) {
            for c in 0..ch {
                let v = a.samples[f * ch + c] as f32 / 32768.0;
                lo = lo.min(v); hi = hi.max(v);
            }
        }
        (lo, hi)
    }).collect()
}

/// Normalised Goertzel band energies at eight log-spaced centres.
pub fn audio_band_energies(a: &PcmAudio) -> Vec<(f64, f64)> {
    let centres = [60.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
    let raw: Vec<(f64, f64)> = centres.iter()
        .filter(|f| **f < a.sample_rate as f64 / 2.0)
        .map(|f| (*f, audio_goertzel_power(a, *f))).collect();
    let total: f64 = raw.iter().map(|(_, p)| p).sum();
    if total <= 0.0 { return raw.into_iter().map(|(f, _)| (f, 0.0)).collect(); }
    raw.into_iter().map(|(f, p)| (f, p / total)).collect()
}

/// Autocorrelation pitch estimate over the loudest 0.25 s window.
/// Returns (Hz, confidence 0..1); confidence below ~0.3 means the
/// material is probably not a single voiced pitch.
pub fn audio_pitch_estimate_hz(a: &PcmAudio) -> (f64, f64) {
    let mono = crate::native_ops::audio_to_mono(a);
    let sr = a.sample_rate as f64;
    if sr <= 0.0 || mono.frames() < 512 { return (0.0, 0.0); }
    let win = ((sr * 0.25) as usize).min(mono.frames());
    // Loudest window start, scanned in 50 ms hops.
    let hop = ((sr * 0.05) as usize).max(1);
    let (mut best_start, mut best_energy) = (0usize, -1.0f64);
    let mut start = 0;
    while start + win <= mono.frames() {
        let energy: f64 = mono.samples[start..start + win].iter()
            .map(|s| (*s as f64).powi(2)).sum();
        if energy > best_energy { best_energy = energy; best_start = start; }
        start += hop;
    }
    let seg: Vec<f64> = mono.samples[best_start..best_start + win].iter()
        .map(|s| *s as f64 / 32768.0).collect();
    let mean = seg.iter().sum::<f64>() / seg.len() as f64;
    let seg: Vec<f64> = seg.iter().map(|v| v - mean).collect();
    let energy0: f64 = seg.iter().map(|v| v * v).sum();
    if energy0 <= 1e-9 { return (0.0, 0.0); }
    let min_lag = (sr / 400.0) as usize;   // 400 Hz ceiling
    let max_lag = ((sr / 60.0) as usize).min(win / 2); // 60 Hz floor
    let (mut best_lag, mut best_corr) = (0usize, 0.0f64);
    for lag in min_lag..=max_lag {
        let corr: f64 = (0..win - lag).map(|i| seg[i] * seg[i + lag]).sum::<f64>() / energy0;
        if corr > best_corr { best_corr = corr; best_lag = lag; }
    }
    if best_lag == 0 { return (0.0, 0.0); }
    (sr / best_lag as f64, best_corr.clamp(0.0, 1.0))
}

/// Onset times (seconds) from short-time energy flux peaks.
pub fn audio_onset_times(a: &PcmAudio, sensitivity: f64) -> Vec<f64> {
    let mono = crate::native_ops::audio_to_mono(a);
    let sr = a.sample_rate.max(1) as f64;
    let win = ((sr * 0.02) as usize).max(1);
    let mut energies: Vec<f64> = Vec::new();
    let mut f = 0;
    while f < mono.frames() {
        let end = (f + win).min(mono.frames());
        let e: f64 = mono.samples[f..end].iter()
            .map(|s| (*s as f64 / 32768.0).powi(2)).sum::<f64>() / (end - f) as f64;
        energies.push(e.sqrt());
        f = end;
    }
    if energies.len() < 3 { return Vec::new(); }
    let flux: Vec<f64> = energies.windows(2).map(|w| (w[1] - w[0]).max(0.0)).collect();
    let mean = flux.iter().sum::<f64>() / flux.len() as f64;
    let var = flux.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / flux.len() as f64;
    let threshold = mean + sensitivity.clamp(0.5, 4.0) * var.sqrt();
    let min_gap = 5usize; // 100 ms between onsets
    let mut onsets = Vec::new();
    let mut last = 0usize;
    for (i, v) in flux.iter().enumerate() {
        let is_peak = *v > threshold
            && (i == 0 || *v >= flux[i - 1])
            && (i + 1 >= flux.len() || *v >= flux[i + 1]);
        if is_peak && (onsets.is_empty() || i - last >= min_gap) {
            onsets.push((i + 1) as f64 * win as f64 / sr);
            last = i;
        }
    }
    onsets
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum FadeCurve { Linear, EqualPower, Logarithmic }

/// Apply a shaped fade-in and fade-out (native; replaces ffmpeg
/// `afade` curve options for PCM).
pub fn audio_fade_curve(a: &PcmAudio, fade_in_secs: f64, fade_out_secs: f64,
                        curve: FadeCurve) -> PcmAudio {
    let ch = a.channels.max(1) as usize;
    let shape = |t: f64| -> f64 {
        let t = t.clamp(0.0, 1.0);
        match curve {
            FadeCurve::Linear => t,
            FadeCurve::EqualPower => (t * std::f64::consts::FRAC_PI_2).sin(),
            FadeCurve::Logarithmic => (1.0 + 9.0 * t).log10(),
        }
    };
    let mut out = a.clone();
    let in_frames = ((fade_in_secs.max(0.0) * a.sample_rate as f64).round() as usize)
        .min(a.frames());
    let out_frames = ((fade_out_secs.max(0.0) * a.sample_rate as f64).round() as usize)
        .min(a.frames());
    for f in 0..a.frames() {
        let mut g = 1.0;
        if f < in_frames && in_frames > 0 { g *= shape(f as f64 / in_frames as f64); }
        if out_frames > 0 && f >= a.frames() - out_frames {
            let t = (a.frames() - 1 - f) as f64 / out_frames as f64;
            g *= shape(t);
        }
        if g != 1.0 {
            for c in 0..ch {
                out.samples[f * ch + c] = clamp16(a.samples[f * ch + c] as f64 * g);
            }
        }
    }
    out
}

// ------------------------------------------------------------------ image

fn map_rgb(img: &RgbImage, f: impl Fn((u8, u8, u8)) -> (u8, u8, u8)) -> RgbImage {
    let mut out = img.clone();
    for px in out.pixels.chunks_exact_mut(3) {
        let (r, g, b) = f((px[0], px[1], px[2]));
        px[0] = r; px[1] = g; px[2] = b;
    }
    out
}

fn clamp_u8(v: f64) -> u8 { v.round().clamp(0.0, 255.0) as u8 }

/// Saturation scale: 0 = greyscale, 1 = unchanged, 2 = vivid.
pub fn image_saturation(img: &RgbImage, factor: f64) -> RgbImage {
    let factor = factor.clamp(0.0, 3.0);
    map_rgb(img, |(r, g, b)| {
        let luma = 0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64;
        (clamp_u8(luma + (r as f64 - luma) * factor),
         clamp_u8(luma + (g as f64 - luma) * factor),
         clamp_u8(luma + (b as f64 - luma) * factor))
    })
}

/// Hue rotation in degrees via the YIQ rotation approximation.
pub fn image_hue_shift(img: &RgbImage, degrees: f64) -> RgbImage {
    let theta = degrees.to_radians();
    let (cos_t, sin_t) = (theta.cos(), theta.sin());
    // Standard hue-rotate matrix (luma-preserving approximation).
    let m = [
        [0.299 + 0.701 * cos_t + 0.168 * sin_t,
         0.587 - 0.587 * cos_t + 0.330 * sin_t,
         0.114 - 0.114 * cos_t - 0.500 * sin_t],
        [0.299 - 0.299 * cos_t - 0.328 * sin_t,
         0.587 + 0.413 * cos_t + 0.035 * sin_t,
         0.114 - 0.114 * cos_t + 0.292 * sin_t],
        [0.299 - 0.300 * cos_t + 1.250 * sin_t,
         0.587 - 0.588 * cos_t - 1.050 * sin_t,
         0.114 + 0.886 * cos_t - 0.203 * sin_t],
    ];
    map_rgb(img, |(r, g, b)| {
        let (r, g, b) = (r as f64, g as f64, b as f64);
        (clamp_u8(m[0][0] * r + m[0][1] * g + m[0][2] * b),
         clamp_u8(m[1][0] * r + m[1][1] * g + m[1][2] * b),
         clamp_u8(m[2][0] * r + m[2][1] * g + m[2][2] * b))
    })
}

/// Radial darkening toward the corners; `strength` 0..1.
pub fn image_vignette(img: &RgbImage, strength: f64) -> RgbImage {
    let strength = strength.clamp(0.0, 1.0);
    let (cx, cy) = (img.width as f64 / 2.0, img.height as f64 / 2.0);
    let max_d = (cx * cx + cy * cy).sqrt().max(1.0);
    let mut out = img.clone();
    for y in 0..img.height {
        for x in 0..img.width {
            let d = ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt() / max_d;
            let g = 1.0 - strength * d * d;
            let (r, gg, b) = img.pixel(x, y);
            out.set_pixel(x, y, (clamp_u8(r as f64 * g), clamp_u8(gg as f64 * g),
                                 clamp_u8(b as f64 * g)));
        }
    }
    out
}

/// Per-channel histogram equalisation (contrast stretch by CDF).
pub fn image_histogram_equalize(img: &RgbImage) -> RgbImage {
    let total = (img.width * img.height).max(1) as f64;
    let mut luts = [[0u8; 256]; 3];
    for c in 0..3 {
        let mut hist = [0u64; 256];
        for px in img.pixels.chunks_exact(3) { hist[px[c] as usize] += 1; }
        let cdf_min = hist.iter().find(|n| **n > 0).copied().unwrap_or(0) as f64;
        let mut cdf = 0u64;
        for (v, n) in hist.iter().enumerate() {
            cdf += n;
            let t = if total > cdf_min {
                (cdf as f64 - cdf_min) / (total - cdf_min)
            } else { v as f64 / 255.0 };
            luts[c][v] = clamp_u8(t.clamp(0.0, 1.0) * 255.0);
        }
    }
    map_rgb(img, |(r, g, b)| (luts[0][r as usize], luts[1][g as usize], luts[2][b as usize]))
}

/// Sobel edge magnitude as a greyscale image (for QC/preview).
pub fn image_sobel_edges(img: &RgbImage) -> RgbImage {
    let luma = |x: i64, y: i64| -> f64 {
        let x = x.clamp(0, img.width as i64 - 1) as u32;
        let y = y.clamp(0, img.height as i64 - 1) as u32;
        let (r, g, b) = img.pixel(x, y);
        0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64
    };
    let mut out = RgbImage::solid(img.width, img.height, (0, 0, 0));
    for y in 0..img.height as i64 {
        for x in 0..img.width as i64 {
            let gx = -luma(x - 1, y - 1) - 2.0 * luma(x - 1, y) - luma(x - 1, y + 1)
                + luma(x + 1, y - 1) + 2.0 * luma(x + 1, y) + luma(x + 1, y + 1);
            let gy = -luma(x - 1, y - 1) - 2.0 * luma(x, y - 1) - luma(x + 1, y - 1)
                + luma(x - 1, y + 1) + 2.0 * luma(x, y + 1) + luma(x + 1, y + 1);
            let mag = clamp_u8((gx * gx + gy * gy).sqrt() / 4.0);
            out.set_pixel(x as u32, y as u32, (mag, mag, mag));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaletteColor {
    pub hex: String,
    pub share: f64,
}

/// Top palette colours by 4-bit-per-channel buckets, with shares.
pub fn image_palette(img: &RgbImage, count: usize) -> Vec<PaletteColor> {
    let mut counts: std::collections::HashMap<(u8, u8, u8), u64> =
        std::collections::HashMap::new();
    for px in img.pixels.chunks_exact(3) {
        *counts.entry((px[0] >> 4, px[1] >> 4, px[2] >> 4)).or_insert(0) += 1;
    }
    let total = (img.width * img.height).max(1) as f64;
    let mut ranked: Vec<((u8, u8, u8), u64)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    ranked.into_iter().take(count.clamp(1, 16)).map(|((r, g, b), n)| PaletteColor {
        hex: format!("{:02x}{:02x}{:02x}", r * 16 + 8, g * 16 + 8, b * 16 + 8),
        share: n as f64 / total,
    }).collect()
}

/// Saliency centroid (edge-energy weighted centre), normalised 0..1.
pub fn image_saliency_centroid(img: &RgbImage) -> (f64, f64) {
    let edges = image_sobel_edges(img);
    let (mut sx, mut sy, mut sw) = (0.0f64, 0.0f64, 0.0f64);
    for y in 0..img.height {
        for x in 0..img.width {
            let w = edges.pixel(x, y).0 as f64;
            sx += x as f64 * w; sy += y as f64 * w; sw += w;
        }
    }
    if sw <= 0.0 { return (0.5, 0.5); }
    ((sx / sw) / img.width.max(1) as f64, (sy / sw) / img.height.max(1) as f64)
}

/// Crop to `aspect` (w/h) centred on the saliency centroid instead
/// of the frame centre, clamped inside the image.
pub fn image_smart_crop_aspect(img: &RgbImage, aspect: f64) -> Result<RgbImage, String> {
    if !(0.1..=10.0).contains(&aspect) || img.width == 0 || img.height == 0 {
        return Err(format!("smart crop aspect {aspect} out of range"));
    }
    let (mut w, mut h) = (img.width, img.height);
    if img.width as f64 / img.height as f64 > aspect {
        w = ((img.height as f64 * aspect).round() as u32).clamp(1, img.width);
    } else {
        h = ((img.width as f64 / aspect).round() as u32).clamp(1, img.height);
    }
    let (cx, cy) = image_saliency_centroid(img);
    let x = ((cx * img.width as f64) as i64 - w as i64 / 2)
        .clamp(0, (img.width - w) as i64) as u32;
    let y = ((cy * img.height as f64) as i64 - h as i64 / 2)
        .clamp(0, (img.height - h) as i64) as u32;
    crate::native_ops::image_crop(img, x, y, w, h)
}

/// Solid border frame of `thickness` px inside the image edges.
pub fn image_border(img: &RgbImage, thickness: u32, rgb: (u8, u8, u8)) -> RgbImage {
    let mut out = img.clone();
    let t = thickness.min(img.width / 2).min(img.height / 2);
    for y in 0..img.height {
        for x in 0..img.width {
            if x < t || y < t || x >= img.width - t || y >= img.height - t {
                out.set_pixel(x, y, rgb);
            }
        }
    }
    out
}

/// Warm/cool tint: `warmth` -1 (cool blue) .. 1 (warm amber).
pub fn image_temperature_tint(img: &RgbImage, warmth: f64) -> RgbImage {
    let w = warmth.clamp(-1.0, 1.0);
    map_rgb(img, |(r, g, b)| (
        clamp_u8(r as f64 * (1.0 + 0.18 * w)),
        clamp_u8(g as f64 * (1.0 + 0.04 * w)),
        clamp_u8(b as f64 * (1.0 - 0.22 * w)),
    ))
}

// ---------------------------------------------------------------- captions

fn parse_vtt_time(s: &str) -> Option<f64> {
    let s = s.trim();
    let mut parts = s.split(':');
    let first: f64 = parts.next()?.parse().ok()?;
    let second: f64 = parts.next()?.parse().ok()?;
    match parts.next() {
        Some(third) => Some(first * 3600.0 + second * 60.0 + third.parse::<f64>().ok()?),
        None => Some(first * 60.0 + second),
    }
}

/// Parse WebVTT (header, NOTE/STYLE blocks and cue settings handled).
pub fn parse_vtt(text: &str) -> Result<Vec<SrtCue>, String> {
    let text = text.replace("\r\n", "\n");
    if !text.trim_start().starts_with("WEBVTT") {
        return Err("not a WebVTT file (missing WEBVTT header)".into());
    }
    let mut cues = Vec::new();
    for block in text.split("\n\n") {
        let lines: Vec<&str> = block.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() || lines[0].starts_with("WEBVTT")
            || lines[0].starts_with("NOTE") || lines[0].starts_with("STYLE")
            || lines[0].starts_with("REGION") {
            continue;
        }
        let Some(idx) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let (a, b) = lines[idx].split_once("-->").unwrap();
        let start = parse_vtt_time(a).ok_or("bad vtt start time")?;
        let end = parse_vtt_time(b.split_whitespace().next().unwrap_or(""))
            .ok_or("bad vtt end time")?;
        // Strip simple markup tags (<b>, <i>, <c.class>, timestamps).
        let clean: Vec<String> = lines[idx + 1..].iter().map(|line| {
            let mut out = String::new();
            let mut in_tag = false;
            for ch in line.chars() {
                match ch {
                    '<' => in_tag = true,
                    '>' => in_tag = false,
                    _ if !in_tag => out.push(ch),
                    _ => {}
                }
            }
            out
        }).collect();
        cues.push(SrtCue { start_secs: start, end_secs: end, text: clean.join("\n") });
    }
    Ok(cues)
}

fn format_vtt_time(secs: f64) -> String {
    let secs = secs.max(0.0);
    let ms = (secs.fract() * 1000.0).round() as u64;
    let total = secs.floor() as u64 + ms / 1000;
    format!("{:02}:{:02}:{:02}.{:03}", total / 3600, (total / 60) % 60, total % 60, ms % 1000)
}

pub fn format_vtt(cues: &[SrtCue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for c in cues {
        out.push_str(&format!("{} --> {}\n{}\n\n",
            format_vtt_time(c.start_secs), format_vtt_time(c.end_secs), c.text));
    }
    out
}

/// Parse ASS/SSA `Dialogue:` events (override tags stripped).
pub fn parse_ass_dialogue(text: &str) -> Result<Vec<SrtCue>, String> {
    let mut cues = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("Dialogue:") else { continue };
        let fields: Vec<&str> = rest.splitn(10, ',').collect();
        if fields.len() < 10 {
            return Err(format!("ass dialogue with {} fields", fields.len()));
        }
        let start = parse_vtt_time(fields[1]).ok_or("bad ass start time")?;
        let end = parse_vtt_time(fields[2]).ok_or("bad ass end time")?;
        let mut clean = String::new();
        let mut in_tag = false;
        for ch in fields[9].chars() {
            match ch {
                '{' => in_tag = true,
                '}' => in_tag = false,
                _ if !in_tag => clean.push(ch),
                _ => {}
            }
        }
        let clean = clean.replace("\\N", "\n").replace("\\n", "\n")
            .replace("\\h", " ");
        cues.push(SrtCue { start_secs: start, end_secs: end,
                           text: clean.trim().to_string() });
    }
    if cues.is_empty() {
        return Err("no Dialogue events in ASS text".into());
    }
    Ok(cues)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AudienceProfile { Kids, Adult, FastReader }

impl AudienceProfile {
    pub fn max_cps(&self) -> f64 {
        match self { Self::Kids => 12.0, Self::Adult => 20.0, Self::FastReader => 25.0 }
    }
    pub fn min_cue_secs(&self) -> f64 {
        match self { Self::Kids => 1.4, Self::Adult => 0.9, Self::FastReader => 0.7 }
    }
    pub fn id(&self) -> &'static str {
        match self { Self::Kids => "kids", Self::Adult => "adult",
                     Self::FastReader => "fast-reader" }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptionLintIssue {
    pub cue_index: usize,
    pub kind: String,
    pub detail: String,
}

/// Lint cues for editorial problems timing QC cannot see: double
/// spaces, shouting (all-caps), unbalanced brackets, over-long
/// words, missing terminal punctuation and audience CPS breaches.
pub fn caption_lint(cues: &[SrtCue], profile: AudienceProfile) -> Vec<CaptionLintIssue> {
    let mut issues = Vec::new();
    let mut push = |i: usize, kind: &str, detail: String| {
        issues.push(CaptionLintIssue { cue_index: i, kind: kind.into(), detail });
    };
    for (i, cue) in cues.iter().enumerate() {
        let text = cue.text.trim();
        if text.contains("  ") {
            push(i, "double-space", "cue contains a double space".into());
        }
        let letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).collect();
        if letters.len() >= 8
            && letters.iter().filter(|c| c.is_uppercase()).count() as f64
                / letters.len() as f64 > 0.9 {
            push(i, "shouting", "cue is almost entirely uppercase".into());
        }
        let opens = text.matches(['(', '[']).count();
        let closes = text.matches([')', ']']).count();
        if opens != closes {
            push(i, "unbalanced-brackets",
                 format!("{opens} opening vs {closes} closing brackets"));
        }
        if let Some(word) = text.split_whitespace().find(|w| w.chars().count() > 24) {
            push(i, "overlong-word", format!("word longer than 24 chars: {word}"));
        }
        if !text.is_empty()
            && !text.ends_with(['.', '!', '?', ':', ';', ',', '"', ')', ']']) {
            push(i, "missing-terminal-punctuation",
                 "cue does not end with punctuation".into());
        }
        let duration = (cue.end_secs - cue.start_secs).max(0.01);
        let cps = text.chars().count() as f64 / duration;
        if cps > profile.max_cps() {
            push(i, "reading-speed", format!(
                "{cps:.1} chars/s over {} limit {:.0}", profile.id(), profile.max_cps()));
        }
        if duration < profile.min_cue_secs() {
            push(i, "flash-cue", format!(
                "{duration:.2}s under {} minimum {:.1}s",
                profile.id(), profile.min_cue_secs()));
        }
    }
    issues
}

/// Fit a linear timing correction from two anchor pairs
/// (observed -> true). Returns (scale, offset) for `drift_apply`.
pub fn caption_drift_fit(observed_a: f64, true_a: f64, observed_b: f64, true_b: f64)
    -> Result<(f64, f64), String>
{
    if (observed_b - observed_a).abs() < 1.0 {
        return Err("drift anchors must be at least 1s apart".into());
    }
    let scale = (true_b - true_a) / (observed_b - observed_a);
    if !(0.5..=2.0).contains(&scale) {
        return Err(format!("drift scale {scale:.3} implausible (0.5..=2)"));
    }
    Ok((scale, true_a - scale * observed_a))
}

pub fn caption_drift_apply(cues: &[SrtCue], scale: f64, offset: f64) -> Vec<SrtCue> {
    cues.iter().map(|c| SrtCue {
        start_secs: (c.start_secs * scale + offset).max(0.0),
        end_secs: (c.end_secs * scale + offset).max(0.0),
        text: c.text.clone(),
    }).collect()
}

/// Split one cue into word groups of at most `max_words`, timing
/// shared proportionally to spoken weight (word length).
pub fn caption_split_cue(cue: &SrtCue, max_words: usize) -> Vec<SrtCue> {
    let words: Vec<&str> = cue.text.split_whitespace().collect();
    let max_words = max_words.max(1);
    if words.len() <= max_words { return vec![cue.clone()]; }
    let groups: Vec<Vec<&str>> = words.chunks(max_words).map(|c| c.to_vec()).collect();
    let weights: Vec<f64> = groups.iter()
        .map(|g| g.iter().map(|w| w.chars().count() as f64 + 1.0).sum()).collect();
    let total: f64 = weights.iter().sum();
    let span = (cue.end_secs - cue.start_secs).max(0.0);
    let mut cursor = cue.start_secs;
    groups.iter().zip(&weights).enumerate().map(|(i, (g, w))| {
        let dur = if i + 1 == groups.len() { cue.end_secs - cursor }
                  else { span * w / total };
        let out = SrtCue { start_secs: cursor, end_secs: cursor + dur,
                           text: g.join(" ") };
        cursor += dur;
        out
    }).collect()
}

// ---------------------------------------------------------------------- QC

/// Wave-16 QC extension catalogue (24 checks, native only).
pub const QC16_CATALOGUE: &[&str] = &[
    "audio16.true-peak", "audio16.loudness-range", "audio16.mono-compatibility",
    "audio16.band-balance", "audio16.pitch-voiced", "audio16.onset-density",
    "audio16.waveform-peaks", "audio16.sibilance-band",
    "image16.palette-size", "image16.palette-share", "image16.saliency-centred",
    "image16.edge-present", "image16.saturation-sane", "image16.vignette-safe",
    "caption16.vtt-roundtrip", "caption16.lint-clean", "caption16.audience-cps",
    "caption16.no-shouting", "caption16.brackets-balanced",
    "caption16.terminal-punctuation",
    "recipe16.output-exists", "recipe16.engine-labelled",
    "recipe16.measurements-present", "recipe16.qc-attached",
];

pub fn qc16_check_count() -> usize { QC16_CATALOGUE.len() }

fn check(id: &str, category: &str, ok: bool, warn_only: bool, detail: String) -> QcCheck {
    QcCheck {
        id: id.into(), category: category.into(),
        status: if ok { QcStatus::Pass }
                else if warn_only { QcStatus::Warn } else { QcStatus::Fail },
        detail,
    }
}

pub fn qc16_audio(a: &PcmAudio) -> QcReport {
    let true_peak = audio_true_peak_dbfs(a);
    let lra = audio_loudness_range_db(a);
    let mono = audio_mono_compatibility(a);
    let bands = audio_band_energies(a);
    let max_band = bands.iter().map(|(_, s)| *s).fold(0.0f64, f64::max);
    let sibilance: f64 = bands.iter().filter(|(f, _)| *f >= 4000.0)
        .map(|(_, s)| s).sum();
    let (pitch, confidence) = audio_pitch_estimate_hz(a);
    let onsets = audio_onset_times(a, 1.5);
    let peaks = audio_waveform_peaks(a, 64);
    let peak_max = peaks.iter().map(|(_, hi)| *hi).fold(0.0f32, f32::max);
    QcReport::from_checks(vec![
        check("audio16.true-peak", "audio16", true_peak <= -0.3, true,
              format!("true-peak approx {true_peak:.1} dBFS")),
        check("audio16.loudness-range", "audio16", lra <= 20.0, true,
              format!("loudness range estimate {lra:.1} dB")),
        check("audio16.mono-compatibility", "audio16", mono > 0.0, true,
              format!("L/R correlation {mono:.2}")),
        check("audio16.band-balance", "audio16", max_band < 0.95, true,
              format!("largest band share {:.0}%", max_band * 100.0)),
        check("audio16.pitch-voiced", "audio16", confidence > 0.3, true,
              format!("pitch {pitch:.0} Hz confidence {confidence:.2}")),
        check("audio16.onset-density", "audio16",
              a.duration_secs() <= 0.0
                  || onsets.len() as f64 / a.duration_secs() < 12.0, true,
              format!("{} onsets", onsets.len())),
        check("audio16.waveform-peaks", "audio16", peak_max > 0.01, false,
              format!("waveform peak {peak_max:.2}")),
        check("audio16.sibilance-band", "audio16", sibilance < 0.6, true,
              format!("4-8 kHz share {:.0}%", sibilance * 100.0)),
    ])
}

pub fn qc16_image(img: &RgbImage) -> QcReport {
    let palette = image_palette(img, 5);
    let top_share = palette.first().map(|p| p.share).unwrap_or(1.0);
    let (cx, cy) = image_saliency_centroid(img);
    let edges = image_sobel_edges(img);
    let edge_mean: f64 = edges.pixels.iter().step_by(3).map(|v| *v as f64).sum::<f64>()
        / (img.width * img.height).max(1) as f64;
    let saturated = image_saturation(img, 1.0);
    let vignetted = image_vignette(img, 0.35);
    let corner = vignetted.pixel(0, 0);
    let centre = vignetted.pixel(img.width / 2, img.height / 2);
    QcReport::from_checks(vec![
        check("image16.palette-size", "image16", palette.len() >= 3, true,
              format!("{} palette colours", palette.len())),
        check("image16.palette-share", "image16", top_share < 0.95, true,
              format!("dominant share {:.0}%", top_share * 100.0)),
        check("image16.saliency-centred", "image16",
              (0.05..=0.95).contains(&cx) && (0.05..=0.95).contains(&cy), true,
              format!("saliency centroid {cx:.2},{cy:.2}")),
        check("image16.edge-present", "image16", edge_mean > 0.5, true,
              format!("mean Sobel magnitude {edge_mean:.1}")),
        check("image16.saturation-sane", "image16", saturated == *img, false,
              "saturation factor 1.0 is identity".into()),
        check("image16.vignette-safe", "image16",
              corner.0 <= img.pixel(0, 0).0 && centre == img.pixel(img.width / 2, img.height / 2),
              false, "vignette darkens corners, centre untouched".into()),
    ])
}

pub fn qc16_captions(cues: &[SrtCue], profile: AudienceProfile) -> QcReport {
    let roundtrip = parse_vtt(&format_vtt(cues))
        .map(|back| back.len() == cues.len()).unwrap_or(false);
    let issues = caption_lint(cues, profile);
    let has = |kind: &str| issues.iter().any(|i| i.kind == kind);
    QcReport::from_checks(vec![
        check("caption16.vtt-roundtrip", "caption16", roundtrip, false,
              format!("{} cues survive SRT->VTT->parse", cues.len())),
        check("caption16.lint-clean", "caption16", issues.is_empty(), true,
              format!("{} lint issues", issues.len())),
        check("caption16.audience-cps", "caption16", !has("reading-speed"), true,
              format!("{} profile, max {:.0} chars/s", profile.id(), profile.max_cps())),
        check("caption16.no-shouting", "caption16", !has("shouting"), true,
              "no all-caps cues".into()),
        check("caption16.brackets-balanced", "caption16",
              !has("unbalanced-brackets"), true, "brackets balanced".into()),
        check("caption16.terminal-punctuation", "caption16",
              !has("missing-terminal-punctuation"), true,
              "cues end with punctuation".into()),
    ])
}

pub fn qc16_recipe(result: &crate::recipes::NativeRecipeResult) -> QcReport {
    QcReport::from_checks(vec![
        check("recipe16.output-exists", "recipe16",
              result.output_path.is_empty()
                  || Path::new(&result.output_path).exists(), false,
              result.output_path.clone()),
        check("recipe16.engine-labelled", "recipe16",
              !result.engine.trim().is_empty(), false, result.engine.clone()),
        check("recipe16.measurements-present", "recipe16",
              result.measurements.as_object().map(|o| !o.is_empty()).unwrap_or(false),
              false, "measurements object present".into()),
        check("recipe16.qc-attached", "recipe16",
              !result.qc.checks.is_empty(), false,
              format!("{} QC checks attached", result.qc.checks.len())),
    ])
}

// ------------------------------------------------------------------ recipes

fn write_wav(audio: &PcmAudio, out: &Path) -> Result<(), String> {
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    audio.write_wav(out).map_err(|e| e.to_string())
}

use crate::recipes::NativeRecipeResult;

/// voice-polish: high-pass rumble, three-band EQ, de-ess, shaped
/// fades, true-peak-safe gain. Fully native.
pub fn run_voice_polish(input: &Path, output: &Path) -> Result<NativeRecipeResult, String> {
    let raw = PcmAudio::read_wav(input)?;
    let hp = audio_biquad(&raw, BiquadKind::HighPass, 80.0, 0.7, 0.0)?;
    let eq = audio_three_band_eq(&hp, -1.0, 1.5, 2.0)?;
    let (de_essed, reduction) = audio_de_ess(&eq, -28.0, 6.0)?;
    let mut faded = audio_fade_curve(&de_essed, 0.03, 0.08, FadeCurve::EqualPower);
    let tp_before = audio_true_peak_dbfs(&faded);
    if tp_before > -1.0 {
        faded.apply_gain_db(-1.0 - tp_before);
    }
    write_wav(&faded, output)?;
    let (pitch, confidence) = audio_pitch_estimate_hz(&faded);
    let result = NativeRecipeResult {
        recipe_id: "voice-polish".into(),
        output_path: output.to_string_lossy().into_owned(),
        measurements: serde_json::json!({
            "input_secs": raw.duration_secs(),
            "de_ess_max_reduction_db": reduction,
            "true_peak_before_dbfs_approx": tp_before,
            "true_peak_after_dbfs_approx": audio_true_peak_dbfs(&faded),
            "gated_rms_dbfs_estimate": audio_gated_rms_dbfs(&faded),
            "pitch_hz": pitch, "pitch_confidence": confidence,
            "onsets": audio_onset_times(&faded, 1.5).len(),
            "band_energies": audio_band_energies(&faded),
        }),
        qc: qc_audio(&faded).merge(qc16_audio(&faded)),
        engine: "native-rust".into(),
    };
    Ok(result)
}

/// audio-master: EQ + stereo width + loudness-range-aware gain to a
/// gated-RMS target with a true-peak ceiling. Fully native; the
/// loudness figures are estimates, labelled as such.
pub fn run_audio_master(input: &Path, output: &Path, target_gated_dbfs: f64)
    -> Result<NativeRecipeResult, String>
{
    if !(-30.0..=-6.0).contains(&target_gated_dbfs) {
        return Err(format!("target {target_gated_dbfs} dBFS out of range -30..=-6"));
    }
    let raw = PcmAudio::read_wav(input)?;
    let stereo = crate::native_ops::audio_to_stereo(&raw);
    let eq = audio_three_band_eq(&stereo, 1.0, 0.0, 1.5)?;
    let wide = audio_stereo_width(&eq, 1.15)?;
    let gated = audio_gated_rms_dbfs(&wide);
    let mut out_audio = wide;
    if gated > -100.0 {
        out_audio.apply_gain_db((target_gated_dbfs - gated).clamp(-12.0, 12.0));
    }
    let tp = audio_true_peak_dbfs(&out_audio);
    if tp > -1.0 {
        out_audio.apply_gain_db(-1.0 - tp);
    }
    write_wav(&out_audio, output)?;
    Ok(NativeRecipeResult {
        recipe_id: "audio-master".into(),
        output_path: output.to_string_lossy().into_owned(),
        measurements: serde_json::json!({
            "target_gated_dbfs_estimate": target_gated_dbfs,
            "gated_rms_after_dbfs_estimate": audio_gated_rms_dbfs(&out_audio),
            "loudness_range_db_estimate": audio_loudness_range_db(&out_audio),
            "true_peak_dbfs_approx": audio_true_peak_dbfs(&out_audio),
            "mono_compatibility": audio_mono_compatibility(&out_audio),
            "channels": out_audio.channels,
        }),
        qc: qc_audio(&out_audio).merge(qc16_audio(&out_audio)),
        engine: "native-rust (loudness figures are estimates, not LUFS)".into(),
    })
}

/// caption-repair: parse SRT/VTT/ASS, lint, fix double spaces and
/// shouting, split over-long cues, optionally drift-correct, and
/// write repaired SRT + WebVTT. Fully native.
pub fn run_caption_repair(input_text: &str, out_dir: &Path, profile: AudienceProfile,
                          drift: Option<(f64, f64)>)
    -> Result<NativeRecipeResult, String>
{
    let cues = if input_text.trim_start().starts_with("WEBVTT") {
        parse_vtt(input_text)?
    } else if input_text.contains("Dialogue:") {
        parse_ass_dialogue(input_text)?
    } else {
        parse_srt(input_text)?
    };
    if cues.is_empty() {
        return Err("no cues found in caption input".into());
    }
    let issues_before = caption_lint(&cues, profile);
    let mut repaired: Vec<SrtCue> = Vec::new();
    for cue in &cues {
        let mut text = cue.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).collect();
        if letters.len() >= 8
            && letters.iter().filter(|c| c.is_uppercase()).count() as f64
                / letters.len() as f64 > 0.9 {
            text = text.to_lowercase();
            let mut chars = text.chars();
            if let Some(first) = chars.next() {
                text = first.to_uppercase().collect::<String>() + chars.as_str();
            }
        }
        if !text.is_empty() && !text.ends_with(['.', '!', '?', ':', ';', ',']) {
            text.push('.');
        }
        let fixed = SrtCue { text, ..cue.clone() };
        repaired.extend(caption_split_cue(&fixed, 12));
    }
    if let Some((scale, offset)) = drift {
        repaired = caption_drift_apply(&repaired, scale, offset);
    }
    let issues_after = caption_lint(&repaired, profile);
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let srt_path = out_dir.join("repaired.srt");
    let vtt_path = out_dir.join("repaired.vtt");
    std::fs::write(&srt_path, format_srt(&repaired)).map_err(|e| e.to_string())?;
    std::fs::write(&vtt_path, format_vtt(&repaired)).map_err(|e| e.to_string())?;
    Ok(NativeRecipeResult {
        recipe_id: "caption-repair".into(),
        output_path: srt_path.to_string_lossy().into_owned(),
        measurements: serde_json::json!({
            "cues_before": cues.len(), "cues_after": repaired.len(),
            "lint_issues_before": issues_before.len(),
            "lint_issues_after": issues_after.len(),
            "profile": profile.id(),
            "srt_path": srt_path.to_string_lossy(),
            "vtt_path": vtt_path.to_string_lossy(),
        }),
        qc: qc_srt(&format_srt(&repaired)).merge(qc16_captions(&repaired, profile)),
        engine: "native-rust".into(),
    })
}

/// poster-grade: smart-crop to aspect, histogram equalise lightly
/// (blend), saturation, warm tint, vignette and border. Native PNG.
pub fn run_poster_grade(image: &RgbImage, output: &Path, aspect: f64)
    -> Result<NativeRecipeResult, String>
{
    let cropped = image_smart_crop_aspect(image, aspect)?;
    let equalized = image_histogram_equalize(&cropped);
    // 50% blend so equalisation lifts shadows without blowing out.
    let mut blended = cropped.clone();
    for (o, e) in blended.pixels.iter_mut().zip(equalized.pixels.iter()) {
        *o = ((*o as u16 + *e as u16) / 2) as u8;
    }
    let graded = image_border(
        &image_vignette(&image_temperature_tint(&image_saturation(&blended, 1.25), 0.3), 0.35),
        6, (12, 12, 18));
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    graded.write_png(output).map_err(|e| e.to_string())?;
    let (cx, cy) = image_saliency_centroid(image);
    Ok(NativeRecipeResult {
        recipe_id: "poster-grade".into(),
        output_path: output.to_string_lossy().into_owned(),
        measurements: serde_json::json!({
            "input_size": [image.width, image.height],
            "output_size": [graded.width, graded.height],
            "aspect": aspect,
            "saliency_centroid": [cx, cy],
            "palette": image_palette(&graded, 5),
        }),
        qc: qc_image(&graded).merge(qc16_image(&graded)),
        engine: "native-rust".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice_like() -> PcmAudio {
        // 150 Hz fundamental with harmonics + sibilant bursts.
        let sr = 44100u32;
        let mut samples = Vec::new();
        for i in 0..sr as usize {
            let t = i as f64 / sr as f64;
            let mut v = 0.3 * (2.0 * std::f64::consts::PI * 150.0 * t).sin()
                + 0.15 * (2.0 * std::f64::consts::PI * 300.0 * t).sin()
                + 0.08 * (2.0 * std::f64::consts::PI * 450.0 * t).sin();
            if (0.4..0.55).contains(&(t % 1.0)) {
                v += 0.25 * (2.0 * std::f64::consts::PI * 6500.0 * t).sin();
            }
            samples.push(clamp16(v * 32768.0));
        }
        PcmAudio { sample_rate: sr, channels: 1, samples }
    }

    #[test]
    fn biquad_eq_deess_and_width() {
        let a = voice_like();
        let lp = audio_biquad(&a, BiquadKind::LowPass, 500.0, 0.7, 0.0).unwrap();
        assert!(audio_goertzel_power(&lp, 6500.0) < audio_goertzel_power(&a, 6500.0) * 0.2);
        let hp = audio_biquad(&a, BiquadKind::HighPass, 1000.0, 0.7, 0.0).unwrap();
        assert!(audio_goertzel_power(&hp, 150.0) < audio_goertzel_power(&a, 150.0) * 0.2);
        assert!(audio_biquad(&a, BiquadKind::LowPass, 30000.0, 0.7, 0.0).is_err());
        let eq = audio_three_band_eq(&a, 0.0, 0.0, 6.0).unwrap();
        assert!(audio_goertzel_power(&eq, 6500.0) > audio_goertzel_power(&a, 6500.0));
        let (de_essed, reduction) = audio_de_ess(&a, -30.0, 6.0).unwrap();
        assert!(reduction > 0.0, "de-esser should engage on sibilance");
        assert!(audio_goertzel_power(&de_essed, 6500.0)
                < audio_goertzel_power(&a, 6500.0));
        let stereo = crate::native_ops::audio_to_stereo(&a);
        assert!((audio_mono_compatibility(&stereo) - 1.0).abs() < 0.01);
        let mono = audio_stereo_width(&stereo, 0.0).unwrap();
        assert!(mono.samples.chunks_exact(2).all(|p| p[0] == p[1]));
        assert!(audio_stereo_width(&a, 1.0).is_err());
        // Out-of-phase stereo is flagged by correlation.
        let mut oop = stereo.clone();
        for f in 0..oop.frames() { oop.samples[f * 2 + 1] = -oop.samples[f * 2 + 1]; }
        assert!(audio_mono_compatibility(&oop) < -0.9);
    }

    #[test]
    fn analysis_true_peak_pitch_onsets_bands() {
        let a = voice_like();
        let (pitch, confidence) = audio_pitch_estimate_hz(&a);
        assert!((pitch - 150.0).abs() < 12.0, "pitch {pitch}");
        assert!(confidence > 0.4, "confidence {confidence}");
        let tp = audio_true_peak_dbfs(&a);
        let sample_peak_db = 20.0 * a.peak().log10();
        assert!(tp >= sample_peak_db - 0.01 && tp < sample_peak_db + 3.0);
        assert!(audio_loudness_range_db(&a) >= 0.0);
        let peaks = audio_waveform_peaks(&a, 32);
        assert_eq!(peaks.len(), 32);
        assert!(peaks.iter().all(|(lo, hi)| lo <= hi && *hi <= 1.0));
        let bands = audio_band_energies(&a);
        let total: f64 = bands.iter().map(|(_, s)| s).sum();
        assert!((total - 1.0).abs() < 0.01, "band shares sum {total}");
        // Onsets: silence then bursts.
        let mut burst = PcmAudio::silence(44100, 1, 0.3);
        burst.samples.extend(PcmAudio::tone(440.0, 0.3, 44100).samples);
        burst.samples.extend(PcmAudio::silence(44100, 1, 0.3).samples);
        burst.samples.extend(PcmAudio::tone(440.0, 0.3, 44100).samples);
        let onsets = audio_onset_times(&burst, 1.0);
        assert!(onsets.len() >= 2, "onsets {onsets:?}");
        let faded = audio_fade_curve(&a, 0.1, 0.1, FadeCurve::EqualPower);
        assert_eq!(faded.samples[0], 0);
        assert!(faded.peak() <= a.peak() + 0.01);
    }

    #[test]
    fn image_grade_ops() {
        let img = RgbImage::gradient(96, 64, &["203040", "e8d8b0", "7a1f1f"]);
        assert_eq!(image_saturation(&img, 1.0), img);
        let gray = image_saturation(&img, 0.0);
        assert!(gray.pixels.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]));
        assert_eq!(image_hue_shift(&img, 0.0), img);
        let vig = image_vignette(&img, 0.6);
        assert!(vig.pixel(0, 0).0 <= img.pixel(0, 0).0);
        assert_eq!(vig.pixel(48, 32), img.pixel(48, 32));
        let eq = image_histogram_equalize(&img);
        assert_eq!((eq.width, eq.height), (96, 64));
        let edges = image_sobel_edges(&RgbImage::solid(16, 16, (10, 10, 10)));
        assert!(edges.pixels.iter().all(|v| *v == 0));
        let palette = image_palette(&img, 5);
        assert!(!palette.is_empty() && palette[0].share > 0.0);
        let (cx, cy) = image_saliency_centroid(&img);
        assert!((0.0..=1.0).contains(&cx) && (0.0..=1.0).contains(&cy));
        let cropped = image_smart_crop_aspect(&img, 9.0 / 16.0).unwrap();
        assert!((cropped.width as f64 / cropped.height as f64 - 9.0 / 16.0).abs() < 0.05);
        assert!(image_smart_crop_aspect(&img, 99.0).is_err());
        let bordered = image_border(&img, 4, (255, 0, 0));
        assert_eq!(bordered.pixel(0, 0), (255, 0, 0));
        assert_eq!(image_temperature_tint(&img, 0.0), img);
        assert!(image_temperature_tint(&img, 1.0).pixel(48, 32).0
                >= img.pixel(48, 32).0);
    }

    #[test]
    fn caption_vtt_ass_lint_drift_split() {
        let vtt = "WEBVTT\n\nNOTE ignore me\n\n00:00:01.000 --> 00:00:03.500 align:center\n\
                   Hello <b>world</b> today.\n\n00:04.000 --> 00:05.000\nSecond line here.\n";
        let cues = parse_vtt(vtt).unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "Hello world today.");
        assert_eq!(cues[1].start_secs, 4.0);
        assert_eq!(parse_vtt(&format_vtt(&cues)).unwrap(), cues);
        assert!(parse_vtt("not vtt").is_err());

        let ass = "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, \
                   MarginV, Effect, Text\n\
                   Dialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,{\\an8}Hello\\Nworld\n";
        let cues = parse_ass_dialogue(ass).unwrap();
        assert_eq!(cues[0].text, "Hello\nworld");
        assert!(parse_ass_dialogue("[Events]\n").is_err());

        let messy = vec![SrtCue { start_secs: 0.0, end_secs: 1.0,
            text: "THIS  IS SHOUTING (UNBALANCED".into() }];
        let issues = caption_lint(&messy, AudienceProfile::Kids);
        let kinds: Vec<&str> = issues.iter().map(|i| i.kind.as_str()).collect();
        assert!(kinds.contains(&"double-space"), "{kinds:?}");
        assert!(kinds.contains(&"shouting"), "{kinds:?}");
        assert!(kinds.contains(&"unbalanced-brackets"), "{kinds:?}");
        assert!(kinds.contains(&"reading-speed"), "{kinds:?}");
        let clean = vec![SrtCue { start_secs: 0.0, end_secs: 3.0,
            text: "A calm clean cue.".into() }];
        assert!(caption_lint(&clean, AudienceProfile::Adult).is_empty());

        let (scale, offset) = caption_drift_fit(10.0, 10.5, 110.0, 113.5).unwrap();
        assert!((scale - 1.03).abs() < 0.001 && (offset - 0.2).abs() < 0.01);
        assert!(caption_drift_fit(10.0, 10.0, 10.5, 10.5).is_err());
        let shifted = caption_drift_apply(&clean, scale, offset);
        assert!((shifted[0].start_secs - 0.2).abs() < 0.01);

        let long = SrtCue { start_secs: 0.0, end_secs: 6.0,
            text: "one two three four five six seven eight".into() };
        let parts = caption_split_cue(&long, 3);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts.last().unwrap().end_secs, 6.0);
        assert!(parts.windows(2).all(|w| w[0].end_secs <= w[1].start_secs + 1e-9));
    }

    #[test]
    fn qc16_and_recipes_run() {
        assert_eq!(qc16_check_count(), 24);
        let a = voice_like();
        let report = qc16_audio(&a);
        assert_eq!(report.checks.len(), 8);
        assert!(report.checks.iter().all(|c| QC16_CATALOGUE.contains(&c.id.as_str())));
        let img = RgbImage::gradient(160, 120, &["1a2b4c", "e8d8b0"]);
        assert_eq!(qc16_image(&img).checks.len(), 6);
        let cues = vec![SrtCue { start_secs: 0.0, end_secs: 3.0,
            text: "A calm clean cue.".into() }];
        assert_eq!(qc16_captions(&cues, AudienceProfile::Adult).failed, 0);

        let dir = std::env::temp_dir()
            .join(format!("unified-media-wave16-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let voice_path = dir.join("voice.wav");
        a.write_wav(&voice_path).unwrap();
        let polished = run_voice_polish(&voice_path, &dir.join("polished.wav")).unwrap();
        assert_eq!(polished.qc.failed, 0, "{:?}", polished.qc.checks);
        assert!(polished.measurements["true_peak_after_dbfs_approx"].as_f64().unwrap() <= -0.9);
        let mastered = run_audio_master(&voice_path, &dir.join("master.wav"), -16.0).unwrap();
        assert_eq!(mastered.measurements["channels"], 2);
        assert!(run_audio_master(&voice_path, &dir.join("x.wav"), 0.0).is_err());

        let repaired = run_caption_repair(
            "1\n00:00:01,000 --> 00:00:04,000\nHELLO  WORLD TODAY\n",
            &dir.join("caps"), AudienceProfile::Adult, None).unwrap();
        assert!(repaired.measurements["lint_issues_after"].as_u64().unwrap()
                < repaired.measurements["lint_issues_before"].as_u64().unwrap());
        let srt = std::fs::read_to_string(dir.join("caps/repaired.srt")).unwrap();
        assert!(srt.contains("Hello world today."), "{srt}");
        assert!(dir.join("caps/repaired.vtt").exists());

        let poster = run_poster_grade(&img, &dir.join("poster.png"), 9.0 / 16.0).unwrap();
        assert!(Path::new(&poster.output_path).exists());
        assert_eq!(qc16_recipe(&poster).failed, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
