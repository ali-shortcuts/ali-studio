//! Native Rust WAV (PCM / IEEE-float) processing.
//!
//! Wave 12: a slice of work that previously needed the FFmpeg
//! subprocess is now done natively for uncompressed WAV audio:
//! parse, analyse (peak / RMS / silence / waveform buckets), trim,
//! gain, fades, peak-normalize, concat, mix, mono mixdown and
//! linear-interpolation resample. This is deliberately scoped:
//! compressed formats (MP3/AAC/Opus), sample-accurate loudness
//! (LUFS) and high-quality resampling remain engine-driven
//! (FFmpeg) and are labelled as such in the capability table.
//! Nothing here shells out and nothing pretends to be FFmpeg.

use crate::{EResult, EngineError};
use serde::{Deserialize, Serialize};

/// Decoded WAV audio: interleaved f32 samples in [-1.0, 1.0].
#[derive(Debug, Clone, PartialEq)]
pub struct Wav {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl Wav {
    pub fn frames(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / self.channels as usize
        }
    }
    pub fn duration_s(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames() as f64 / self.sample_rate as f64
        }
    }
}

fn err(message: impl Into<String>) -> EngineError {
    EngineError::input(message)
}

/// Parse a RIFF/WAVE file holding PCM (8/16/24/32-bit integer) or
/// IEEE float (32/64-bit) samples, including WAVE_FORMAT_EXTENSIBLE
/// wrappers around those. Compressed WAV codecs are refused with a
/// clear error: decoding them is engine work, not claimed here.
pub fn parse_wav(bytes: &[u8]) -> EResult<Wav> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(err("not a RIFF/WAVE file"));
    }
    let mut format: Option<(u16, u16, u32, u16)> = None; // codec, channels, rate, bits
    let mut data: Option<&[u8]> = None;
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let start = pos + 8;
        let end = start.saturating_add(size).min(bytes.len());
        match id {
            b"fmt " if end - start >= 16 => {
                let mut codec = u16::from_le_bytes(bytes[start..start + 2].try_into().unwrap());
                let channels =
                    u16::from_le_bytes(bytes[start + 2..start + 4].try_into().unwrap());
                let rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap());
                let bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into().unwrap());
                // WAVE_FORMAT_EXTENSIBLE: real codec is the first
                // two bytes of the SubFormat GUID at offset 24.
                if codec == 0xFFFE && end - start >= 40 {
                    codec = u16::from_le_bytes(
                        bytes[start + 24..start + 26].try_into().unwrap(),
                    );
                }
                format = Some((codec, channels, rate, bits));
            }
            b"data" => data = Some(&bytes[start..end]),
            _ => {}
        }
        pos = start + size + (size % 2); // chunks are word-aligned
    }
    let (codec, channels, rate, bits) =
        format.ok_or_else(|| err("WAV file has no fmt chunk"))?;
    let data = data.ok_or_else(|| err("WAV file has no data chunk"))?;
    if channels == 0 || rate == 0 {
        return Err(err("WAV file declares zero channels or sample rate"));
    }
    let bytes_per_sample = (bits as usize).div_ceil(8);
    if bytes_per_sample == 0 || data.len() < bytes_per_sample {
        return Err(err("WAV data chunk is empty"));
    }
    let mut samples = Vec::with_capacity(data.len() / bytes_per_sample);
    match (codec, bits) {
        (1, 8) => {
            // 8-bit PCM is unsigned.
            for &b in data {
                samples.push((b as f32 - 128.0) / 128.0);
            }
        }
        (1, 16) => {
            for c in data.chunks_exact(2) {
                samples.push(i16::from_le_bytes(c.try_into().unwrap()) as f32 / 32768.0);
            }
        }
        (1, 24) => {
            for c in data.chunks_exact(3) {
                let v = (c[0] as i32) | ((c[1] as i32) << 8) | ((c[2] as i32) << 16);
                let v = if v & 0x80_0000 != 0 { v - 0x100_0000 } else { v };
                samples.push(v as f32 / 8_388_608.0);
            }
        }
        (1, 32) => {
            for c in data.chunks_exact(4) {
                samples.push(i32::from_le_bytes(c.try_into().unwrap()) as f32 / 2_147_483_648.0);
            }
        }
        (3, 32) => {
            for c in data.chunks_exact(4) {
                samples.push(f32::from_le_bytes(c.try_into().unwrap()).clamp(-1.0, 1.0));
            }
        }
        (3, 64) => {
            for c in data.chunks_exact(8) {
                samples.push(f64::from_le_bytes(c.try_into().unwrap()).clamp(-1.0, 1.0) as f32);
            }
        }
        _ => {
            return Err(err(format!(
                "unsupported WAV codec {codec} at {bits} bits: only uncompressed PCM/float \
                 is decoded natively; compressed audio stays engine-driven (ffmpeg)"
            )));
        }
    }
    // Drop a trailing partial frame rather than inventing samples.
    let frame = channels as usize;
    samples.truncate(samples.len() / frame * frame);
    Ok(Wav { sample_rate: rate, channels, samples })
}

/// Encode as canonical 16-bit PCM WAV.
pub fn encode_wav_pcm16(wav: &Wav) -> Vec<u8> {
    let data_len = (wav.samples.len() * 2) as u32;
    let byte_rate = wav.sample_rate * wav.channels as u32 * 2;
    let block_align = wav.channels * 2;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&wav.channels.to_le_bytes());
    out.extend_from_slice(&wav.sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in &wav.samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WavAnalysis {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: usize,
    pub duration_s: f64,
    /// Peak absolute sample, 0.0..=1.0, and in dBFS.
    pub peak: f64,
    pub peak_db: f64,
    /// RMS level in dBFS over all samples (not LUFS; loudness
    /// measurement stays with the ffmpeg loudnorm engine path).
    pub rms_db: f64,
    pub dc_offset: f64,
    pub clipped_samples: usize,
    /// Silence segments {start_s, end_s} under the threshold.
    pub silence_segments: Vec<(f64, f64)>,
    /// Per-bucket peak amplitudes for waveform drawing.
    pub waveform_peaks: Vec<f64>,
}

fn dbfs(linear: f64) -> f64 {
    if linear <= 0.0 {
        -120.0
    } else {
        (20.0 * linear.log10()).max(-120.0)
    }
}

/// Analyse decoded WAV audio natively.
pub fn analyze(wav: &Wav, buckets: usize, silence_threshold_db: f64, min_silence_s: f64) -> WavAnalysis {
    let frames = wav.frames();
    let channels = wav.channels.max(1) as usize;
    let mut peak = 0f64;
    let mut sum_sq = 0f64;
    let mut sum = 0f64;
    let mut clipped = 0usize;
    for &s in &wav.samples {
        let a = (s as f64).abs();
        peak = peak.max(a);
        sum_sq += (s as f64) * (s as f64);
        sum += s as f64;
        if a >= 0.999 {
            clipped += 1;
        }
    }
    let n = wav.samples.len().max(1) as f64;
    let rms = (sum_sq / n).sqrt();

    // Silence: frame is silent when every channel is under threshold.
    let threshold = 10f64.powf(silence_threshold_db / 20.0);
    let mut silence = Vec::new();
    let mut run_start: Option<usize> = None;
    for f in 0..=frames {
        let silent = f < frames
            && (0..channels).all(|c| (wav.samples[f * channels + c] as f64).abs() <= threshold);
        match (silent, run_start) {
            (true, None) => run_start = Some(f),
            (false, Some(start)) => {
                let (s, e) = (
                    start as f64 / wav.sample_rate as f64,
                    f as f64 / wav.sample_rate as f64,
                );
                if e - s >= min_silence_s {
                    silence.push((round3(s), round3(e)));
                }
                run_start = None;
            }
            _ => {}
        }
    }

    let buckets = buckets.clamp(1, 4096);
    let mut peaks = vec![0f64; buckets];
    if frames > 0 {
        for f in 0..frames {
            let bucket = (f * buckets / frames).min(buckets - 1);
            for c in 0..channels {
                let a = (wav.samples[f * channels + c] as f64).abs();
                if a > peaks[bucket] {
                    peaks[bucket] = a;
                }
            }
        }
    }

    WavAnalysis {
        sample_rate: wav.sample_rate,
        channels: wav.channels,
        frames,
        duration_s: round3(wav.duration_s()),
        peak: round3(peak),
        peak_db: round3(dbfs(peak)),
        rms_db: round3(dbfs(rms)),
        dc_offset: round3(sum / n),
        clipped_samples: clipped,
        silence_segments: silence,
        waveform_peaks: peaks.iter().map(|p| round3(*p)).collect(),
    }
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Trim to [start_s, end_s). Out-of-range ends clamp to the file.
pub fn trim(wav: &Wav, start_s: f64, end_s: f64) -> EResult<Wav> {
    if start_s < 0.0 || end_s <= start_s {
        return Err(err("trim needs 0 <= start_s < end_s"));
    }
    let channels = wav.channels as usize;
    let start = ((start_s * wav.sample_rate as f64).round() as usize).min(wav.frames());
    let end = ((end_s * wav.sample_rate as f64).round() as usize).min(wav.frames());
    if end <= start {
        return Err(err("trim range is empty for this file"));
    }
    Ok(Wav {
        sample_rate: wav.sample_rate,
        channels: wav.channels,
        samples: wav.samples[start * channels..end * channels].to_vec(),
    })
}

/// Apply gain in dB, hard-clamping at full scale. Returns the new
/// audio and how many samples were clamped, so clipping is never
/// silent.
pub fn gain_db(wav: &Wav, db: f64) -> (Wav, usize) {
    let factor = 10f64.powf(db / 20.0) as f32;
    let mut clamped = 0usize;
    let samples = wav
        .samples
        .iter()
        .map(|s| {
            let v = s * factor;
            if v.abs() > 1.0 {
                clamped += 1;
            }
            v.clamp(-1.0, 1.0)
        })
        .collect();
    (Wav { sample_rate: wav.sample_rate, channels: wav.channels, samples }, clamped)
}

/// Linear fade-in and fade-out.
pub fn fade(wav: &Wav, fade_in_s: f64, fade_out_s: f64) -> EResult<Wav> {
    if fade_in_s < 0.0 || fade_out_s < 0.0 || fade_in_s + fade_out_s > wav.duration_s() {
        return Err(err("fades must be non-negative and fit inside the clip"));
    }
    let channels = wav.channels as usize;
    let frames = wav.frames();
    let in_frames = (fade_in_s * wav.sample_rate as f64).round() as usize;
    let out_frames = (fade_out_s * wav.sample_rate as f64).round() as usize;
    let mut samples = wav.samples.clone();
    for f in 0..frames {
        let mut factor = 1.0f32;
        if in_frames > 0 && f < in_frames {
            factor *= f as f32 / in_frames as f32;
        }
        if out_frames > 0 && f >= frames.saturating_sub(out_frames) {
            factor *= (frames - f) as f32 / out_frames as f32;
        }
        for c in 0..channels {
            samples[f * channels + c] *= factor;
        }
    }
    Ok(Wav { sample_rate: wav.sample_rate, channels: wav.channels, samples })
}

/// Peak-normalize to a target dBFS (<= 0). This is peak
/// normalization only; LUFS loudness normalization remains the
/// ffmpeg loudnorm engine path.
pub fn normalize_peak(wav: &Wav, target_db: f64) -> EResult<(Wav, f64)> {
    if target_db > 0.0 {
        return Err(err("peak target must be at most 0 dBFS"));
    }
    let peak = wav.samples.iter().fold(0f32, |m, s| m.max(s.abs())) as f64;
    if peak <= 0.0 {
        return Err(err("cannot peak-normalize silence"));
    }
    let applied_db = target_db - dbfs(peak);
    let (out, _) = gain_db(wav, applied_db);
    Ok((out, round3(applied_db)))
}

/// Concatenate clips that share sample rate and channel count.
/// Mismatched clips are refused, never silently resampled.
pub fn concat(clips: &[Wav]) -> EResult<Wav> {
    let first = clips.first().ok_or_else(|| err("concat needs at least one clip"))?;
    let mut samples = Vec::new();
    for clip in clips {
        if clip.sample_rate != first.sample_rate || clip.channels != first.channels {
            return Err(err(format!(
                "concat mismatch: {} Hz/{} ch vs {} Hz/{} ch; convert with the ffmpeg engine first",
                clip.sample_rate, clip.channels, first.sample_rate, first.channels
            )));
        }
        samples.extend_from_slice(&clip.samples);
    }
    Ok(Wav { sample_rate: first.sample_rate, channels: first.channels, samples })
}

/// Mix two clips of the same format with per-side gains in dB.
/// The result is as long as the longer clip.
pub fn mix(a: &Wav, b: &Wav, gain_a_db: f64, gain_b_db: f64) -> EResult<(Wav, usize)> {
    if a.sample_rate != b.sample_rate || a.channels != b.channels {
        return Err(err("mix needs matching sample rate and channels"));
    }
    let fa = 10f64.powf(gain_a_db / 20.0) as f32;
    let fb = 10f64.powf(gain_b_db / 20.0) as f32;
    let len = a.samples.len().max(b.samples.len());
    let mut clamped = 0usize;
    let samples = (0..len)
        .map(|i| {
            let v = a.samples.get(i).copied().unwrap_or(0.0) * fa
                + b.samples.get(i).copied().unwrap_or(0.0) * fb;
            if v.abs() > 1.0 {
                clamped += 1;
            }
            v.clamp(-1.0, 1.0)
        })
        .collect();
    Ok((Wav { sample_rate: a.sample_rate, channels: a.channels, samples }, clamped))
}

/// Mix all channels down to mono by averaging.
pub fn to_mono(wav: &Wav) -> Wav {
    let channels = wav.channels.max(1) as usize;
    let samples = (0..wav.frames())
        .map(|f| {
            (0..channels).map(|c| wav.samples[f * channels + c]).sum::<f32>() / channels as f32
        })
        .collect();
    Wav { sample_rate: wav.sample_rate, channels: 1, samples }
}

/// Resample by linear interpolation. Adequate for previews and
/// voice-rate conversion; for mastering quality use the ffmpeg
/// engine (aresample) -- that limit is stated, not hidden.
pub fn resample_linear(wav: &Wav, target_rate: u32) -> EResult<Wav> {
    if target_rate == 0 {
        return Err(err("target sample rate must be positive"));
    }
    if target_rate == wav.sample_rate {
        return Ok(wav.clone());
    }
    let channels = wav.channels as usize;
    let in_frames = wav.frames();
    if in_frames == 0 {
        return Err(err("cannot resample an empty clip"));
    }
    let out_frames =
        ((in_frames as f64 * target_rate as f64 / wav.sample_rate as f64).round() as usize).max(1);
    let mut samples = Vec::with_capacity(out_frames * channels);
    for f in 0..out_frames {
        let pos = f as f64 * wav.sample_rate as f64 / target_rate as f64;
        let lo = (pos.floor() as usize).min(in_frames - 1);
        let hi = (lo + 1).min(in_frames - 1);
        let frac = (pos - lo as f64) as f32;
        for c in 0..channels {
            let a = wav.samples[lo * channels + c];
            let b = wav.samples[hi * channels + c];
            samples.push(a + (b - a) * frac);
        }
    }
    Ok(Wav { sample_rate: target_rate, channels: wav.channels, samples })
}


// ---------------------------------------------------------------------------
// Wave 13 native additions: tone synthesis and spectrum peak analysis.
// ---------------------------------------------------------------------------

/// Synthesize a mono tone: waveform sine|square|triangle|sawtooth,
/// with a short raised-cosine edge fade to avoid clicks.
pub fn synthesize_tone(
    frequency_hz: f64, duration_s: f64, sample_rate: u32, waveform: &str, amplitude: f64,
) -> EResult<Wav> {
    if !(20.0..=20000.0).contains(&frequency_hz) {
        return Err(err("frequency_hz must be within 20..=20000"));
    }
    if !(0.01..=60.0).contains(&duration_s) || sample_rate == 0 || sample_rate > 192000 {
        return Err(err("duration_s must be within 0.01..=60 and sample_rate within 1..=192000"));
    }
    if !(0.0..=1.0).contains(&amplitude) || amplitude == 0.0 {
        return Err(err("amplitude must be within (0, 1]"));
    }
    let frames = (duration_s * sample_rate as f64).round() as usize;
    let fade = ((0.005 * sample_rate as f64) as usize).min(frames / 2).max(1);
    let mut samples = Vec::with_capacity(frames);
    for i in 0..frames {
        let phase = (frequency_hz * i as f64 / sample_rate as f64).fract();
        let v = match waveform {
            "sine" => (2.0 * std::f64::consts::PI * phase).sin(),
            "square" => if phase < 0.5 { 1.0 } else { -1.0 },
            "triangle" => 2.0 * (2.0 * phase - 1.0).abs() - 1.0,
            "sawtooth" => 2.0 * phase - 1.0,
            other => return Err(err(&format!(
                "unknown waveform '{other}' (sine|square|triangle|sawtooth)"))),
        };
        let edge = if i < fade {
            0.5 - 0.5 * (std::f64::consts::PI * i as f64 / fade as f64).cos()
        } else if i >= frames - fade {
            0.5 - 0.5 * (std::f64::consts::PI * (frames - 1 - i) as f64 / fade as f64).cos()
        } else {
            1.0
        };
        samples.push((v * amplitude * edge) as f32);
    }
    Ok(Wav { sample_rate, channels: 1, samples })
}

/// Dominant frequency peaks by Hann-windowed DFT over the mono
/// mixdown (first 16384 frames). Returns (frequency_hz, magnitude
/// relative to the strongest peak) sorted by magnitude, at most
/// `limit` local maxima above 5% of the strongest.
pub fn spectrum_peaks(wav: &Wav, limit: usize) -> Vec<(f64, f64)> {
    let mono = to_mono(wav);
    let n = mono.samples.len().min(16384);
    if n < 64 || mono.sample_rate == 0 {
        return Vec::new();
    }
    let windowed: Vec<f64> = mono.samples[..n].iter().enumerate().map(|(i, s)| {
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos();
        *s as f64 * w
    }).collect();
    let bins = n / 2;
    let mut mags = vec![0.0f64; bins];
    for (bin, mag) in mags.iter_mut().enumerate().skip(1) {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        let step = -2.0 * std::f64::consts::PI * bin as f64 / n as f64;
        for (i, x) in windowed.iter().enumerate() {
            let angle = step * i as f64;
            re += x * angle.cos();
            im += x * angle.sin();
        }
        *mag = (re * re + im * im).sqrt();
    }
    let strongest = mags.iter().cloned().fold(0.0f64, f64::max);
    if strongest == 0.0 {
        return Vec::new();
    }
    let mut peaks: Vec<(f64, f64)> = (1..bins - 1)
        .filter(|&b| mags[b] >= mags[b - 1] && mags[b] >= mags[b + 1]
            && mags[b] >= 0.05 * strongest)
        .map(|b| (b as f64 * mono.sample_rate as f64 / n as f64, mags[b] / strongest))
        .collect();
    peaks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    peaks.truncate(limit.max(1));
    peaks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f64, rate: u32, amplitude: f32) -> Wav {
        let frames = (seconds * rate as f64) as usize;
        let samples = (0..frames)
            .map(|i| amplitude * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin())
            .collect();
        Wav { sample_rate: rate, channels: 1, samples }
    }

    #[test]
    fn wav_round_trip_and_analysis_are_real() {
        let wav = tone(1.0, 8000, 0.5);
        let bytes = encode_wav_pcm16(&wav);
        let back = parse_wav(&bytes).unwrap();
        assert_eq!(back.sample_rate, 8000);
        assert_eq!(back.frames(), 8000);
        let a = analyze(&back, 16, -50.0, 0.3);
        assert!((a.peak - 0.5).abs() < 0.01, "peak {}", a.peak);
        assert!((a.rms_db - (-9.03)).abs() < 0.2, "rms {}", a.rms_db);
        assert_eq!(a.waveform_peaks.len(), 16);
        assert!(a.silence_segments.is_empty());
    }

    #[test]
    fn silence_trim_gain_normalize_concat_mix() {
        let mut samples = vec![0.0f32; 4000];
        samples.extend(tone(0.5, 8000, 0.25).samples);
        let wav = Wav { sample_rate: 8000, channels: 1, samples };
        let a = analyze(&wav, 8, -50.0, 0.3);
        assert_eq!(a.silence_segments.len(), 1);
        assert!((a.silence_segments[0].1 - 0.5).abs() < 0.01);

        let trimmed = trim(&wav, 0.5, 1.0).unwrap();
        assert_eq!(trimmed.frames(), 4000);
        let (normalized, applied) = normalize_peak(&trimmed, -1.0).unwrap();
        assert!(applied > 10.0, "applied {applied}");
        assert!((analyze(&normalized, 4, -50.0, 0.3).peak_db - (-1.0)).abs() < 0.05);

        let (loud, clamped) = gain_db(&trimmed, 24.0);
        assert!(clamped > 0, "clipping must be reported");
        assert!(loud.samples.iter().all(|s| s.abs() <= 1.0));

        let joined = concat(&[trimmed.clone(), trimmed.clone()]).unwrap();
        assert_eq!(joined.frames(), 8000);
        assert!(concat(&[trimmed.clone(), tone(0.1, 16000, 0.5)]).is_err());

        let (mixed, _) = mix(&trimmed, &trimmed, -6.0, -6.0).unwrap();
        assert_eq!(mixed.frames(), 4000);
        let faded = fade(&trimmed, 0.1, 0.1).unwrap();
        assert!(faded.samples[0].abs() < 0.001);
        let resampled = resample_linear(&trimmed, 16000).unwrap();
        assert_eq!(resampled.frames(), 8000);
    }

    #[test]
    fn compressed_or_garbage_wav_is_refused() {
        assert!(parse_wav(b"not a wav file at all, honestly.....").is_err());
        // Codec 85 (MP3-in-WAV) must refuse, not fake-decode.
        let mut bytes = encode_wav_pcm16(&tone(0.1, 8000, 0.5));
        bytes[20] = 85;
        bytes[21] = 0;
        let e = parse_wav(&bytes).unwrap_err();
        assert!(e.message.contains("engine-driven"), "{}", e.message);
    }

    #[test]
    fn tone_synthesis_and_spectrum_peaks_are_real() {
        let wav = synthesize_tone(440.0, 0.5, 8000, "sine", 0.5).unwrap();
        assert_eq!(wav.frames(), 4000);
        let back = parse_wav(&encode_wav_pcm16(&wav)).unwrap();
        let peaks = spectrum_peaks(&back, 3);
        assert!(!peaks.is_empty());
        assert!((peaks[0].0 - 440.0).abs() < 5.0, "peak {}", peaks[0].0);
        assert!((peaks[0].1 - 1.0).abs() < 0.01);
        let square = synthesize_tone(220.0, 0.25, 8000, "square", 0.3).unwrap();
        assert!(spectrum_peaks(&square, 5).iter().any(|(f, _)| (f - 660.0).abs() < 8.0),
            "square wave third harmonic present");
        assert!(synthesize_tone(440.0, 0.5, 8000, "bogus", 0.5).is_err());
        assert!(synthesize_tone(5.0, 0.5, 8000, "sine", 0.5).is_err());
    }
}
