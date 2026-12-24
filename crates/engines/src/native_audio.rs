//! Native audio filter equivalents (wave 17): the PCM-side
//! counterparts of FFmpeg's `amix`, `sidechaincompress` (ducking),
//! `acrossfade`, `atempo`, `aecho`, `equalizer`/`lowpass`/
//! `highpass`, `pan`, `areverse`, `atrim`/`afade` (in `wav.rs`)
//! and RMS gain staging. These operate on decoded PCM ([`Wav`]);
//! compressed-audio decode/encode and LUFS loudnorm stay
//! labelled engine work. Algorithms are textbook DSP written
//! here: envelope-follower ducking, WSOLA time-stretch, RBJ
//! biquad filters, feedback-delay echo.

use crate::native_media::err;
use crate::wav::Wav;
use crate::EResult;

fn check_same(a: &Wav, b: &Wav) -> EResult<()> {
    if a.sample_rate != b.sample_rate || a.channels != b.channels {
        return Err(err(format!(
            "audio format mismatch ({} Hz/{} ch vs {} Hz/{} ch); resample first \
             (wav::resample_linear native, or ffmpeg aresample)",
            a.sample_rate, a.channels, b.sample_rate, b.channels
        )));
    }
    Ok(())
}

fn clamp_count(samples: &mut [f32]) -> usize {
    let mut clamped = 0;
    for s in samples.iter_mut() {
        if s.abs() > 1.0 {
            clamped += 1;
            *s = s.clamp(-1.0, 1.0);
        }
    }
    clamped
}

/// `amix` equivalent with per-input dB gains (see also wav::mix).
pub fn mix(inputs: &[(&Wav, f64)]) -> EResult<(Wav, usize)> {
    let first = inputs.first().ok_or_else(|| err("amix needs at least one input"))?.0;
    for (w, _) in inputs {
        check_same(first, w)?;
    }
    let len = inputs.iter().map(|(w, _)| w.samples.len()).max().unwrap_or(0);
    let mut samples = vec![0f32; len];
    for (w, gain_db) in inputs {
        let factor = 10f64.powf(gain_db / 20.0) as f32;
        for (i, s) in w.samples.iter().enumerate() {
            samples[i] += s * factor;
        }
    }
    let clamped = clamp_count(&mut samples);
    Ok((
        Wav { sample_rate: first.sample_rate, channels: first.channels, samples },
        clamped,
    ))
}

/// Duck `music` under `voice`: an envelope follower on the voice
/// drives gain reduction on the music (the audible effect of
/// FFmpeg's sidechaincompress + amix ducking chain; not a
/// sample-identical clone). Returns mix + max gain reduction dB.
pub fn duck_native(
    voice: &Wav,
    music: &Wav,
    music_gain_db: f64,
    threshold: f64,
    ratio: f64,
    attack_ms: f64,
    release_ms: f64,
) -> EResult<(Wav, f64)> {
    check_same(voice, music)?;
    if !(0.0..=1.0).contains(&threshold) || threshold == 0.0 {
        return Err(err("ducking threshold must be in (0, 1]"));
    }
    if !(1.0..=20.0).contains(&ratio) {
        return Err(err("ducking ratio must be in 1..=20"));
    }
    let channels = voice.channels.max(1) as usize;
    let frames = voice.frames().max(music.frames());
    let sr = voice.sample_rate as f64;
    let attack = (-1.0 / (attack_ms.max(0.1) / 1000.0 * sr)).exp() as f32;
    let release = (-1.0 / (release_ms.max(1.0) / 1000.0 * sr)).exp() as f32;
    let music_factor = 10f64.powf(music_gain_db / 20.0) as f32;
    let mut envelope = 0f32;
    let mut max_reduction_db = 0f64;
    let mut samples = vec![0f32; frames * channels];
    for f in 0..frames {
        let mut level = 0f32;
        for c in 0..channels {
            level = level.max(voice.samples.get(f * channels + c).copied().unwrap_or(0.0).abs());
        }
        let coeff = if level > envelope { attack } else { release };
        envelope = coeff * envelope + (1.0 - coeff) * level;
        // Gain reduction: above threshold, excess is divided by ratio.
        let gain = if (envelope as f64) > threshold {
            let excess_db = 20.0 * ((envelope as f64) / threshold).log10();
            let reduction_db = excess_db * (1.0 - 1.0 / ratio);
            max_reduction_db = max_reduction_db.max(reduction_db);
            10f64.powf(-reduction_db / 20.0) as f32
        } else {
            1.0
        };
        for c in 0..channels {
            let v = voice.samples.get(f * channels + c).copied().unwrap_or(0.0);
            let m = music.samples.get(f * channels + c).copied().unwrap_or(0.0);
            samples[f * channels + c] = v + m * music_factor * gain;
        }
    }
    clamp_count(&mut samples);
    Ok((
        Wav { sample_rate: voice.sample_rate, channels: voice.channels, samples },
        (max_reduction_db * 100.0).round() / 100.0,
    ))
}

/// `acrossfade` equivalent: equal-power crossfade of `a` into
/// `b` over `fade_s` seconds (overlap region).
pub fn acrossfade(a: &Wav, b: &Wav, fade_s: f64) -> EResult<Wav> {
    check_same(a, b)?;
    let channels = a.channels.max(1) as usize;
    let fade_frames = (fade_s * a.sample_rate as f64).round() as usize;
    if fade_frames == 0 || fade_frames > a.frames() || fade_frames > b.frames() {
        return Err(err("acrossfade length must fit inside both clips"));
    }
    let out_frames = a.frames() + b.frames() - fade_frames;
    let mut samples = vec![0f32; out_frames * channels];
    for f in 0..out_frames {
        let (wa, wb) = if f < a.frames() - fade_frames {
            (1.0f32, 0.0f32)
        } else if f < a.frames() {
            let t = (f - (a.frames() - fade_frames)) as f32 / fade_frames as f32;
            ((1.0 - t).sqrt(), t.sqrt()) // equal-power
        } else {
            (0.0, 1.0)
        };
        for c in 0..channels {
            let sa = if f < a.frames() { a.samples[f * channels + c] } else { 0.0 };
            let bf = f + fade_frames - a.frames().min(f + fade_frames);
            let sb = if f >= a.frames() - fade_frames {
                b.samples.get(bf * channels + c).copied().unwrap_or(0.0)
            } else {
                0.0
            };
            samples[f * channels + c] = sa * wa + sb * wb;
        }
    }
    clamp_count(&mut samples);
    Ok(Wav { sample_rate: a.sample_rate, channels: a.channels, samples })
}

/// `atempo` equivalent: WSOLA time-stretch by `factor`
/// (0.5 = half speed / double length, pitch preserved).
pub fn atempo_wsola(wav: &Wav, factor: f64) -> EResult<Wav> {
    if !(0.25..=4.0).contains(&factor) {
        return Err(err("atempo factor must be in 0.25..=4.0 (chain for more)"));
    }
    let channels = wav.channels.max(1) as usize;
    let in_frames = wav.frames();
    if in_frames < 2048 {
        return Err(err("atempo needs at least 2048 frames"));
    }
    let window = 1024usize;
    let hop_out = window / 4;
    let hop_in = (hop_out as f64 * factor).max(1.0);
    let out_frames = ((in_frames as f64 / factor).round() as usize).max(window);
    let mut out = vec![0f32; (out_frames + window) * channels];
    let mut weight = vec![0f32; out_frames + window];
    let hann: Vec<f32> = (0..window)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / window as f32).cos())
        .collect();
    let search = 256isize;
    let mut out_pos = 0usize;
    let mut in_pos = 0.0f64;
    let mut prev_in_end: Option<usize> = None;
    while out_pos + window <= out.len() / channels && (in_pos as usize) + window < in_frames {
        // WSOLA: search around the nominal input position for the
        // segment most similar to the natural continuation.
        let nominal = in_pos as isize;
        let mut best = nominal.max(0) as usize;
        if let Some(prev_end) = prev_in_end {
            let overlap = window - hop_out;
            let mut best_score = f32::MIN;
            let mut candidate = (nominal - search).max(0);
            while candidate <= nominal + search {
                let c = candidate as usize;
                if c + overlap < in_frames && prev_end + overlap <= in_frames {
                    let mut score = 0f32;
                    for i in 0..overlap {
                        for ch in 0..channels {
                            score += wav.samples[(prev_end + i) * channels + ch]
                                * wav.samples[(c + i) * channels + ch];
                        }
                    }
                    if score > best_score {
                        best_score = score;
                        best = c;
                    }
                }
                candidate += 8; // coarse search keeps it fast
            }
        }
        for i in 0..window {
            let src = best + i;
            if src >= in_frames {
                break;
            }
            for ch in 0..channels {
                out[(out_pos + i) * channels + ch] +=
                    wav.samples[src * channels + ch] * hann[i];
            }
            weight[out_pos + i] += hann[i];
        }
        prev_in_end = Some(best + hop_out);
        out_pos += hop_out;
        in_pos += hop_in;
    }
    let mut samples = Vec::with_capacity(out_frames * channels);
    for f in 0..out_frames.min(out.len() / channels) {
        let w = weight[f].max(1e-6);
        for ch in 0..channels {
            samples.push((out[f * channels + ch] / w).clamp(-1.0, 1.0));
        }
    }
    Ok(Wav { sample_rate: wav.sample_rate, channels: wav.channels, samples })
}

/// `aecho` equivalent: feedback delay.
pub fn echo(wav: &Wav, delay_ms: f64, decay: f64, wet: f64) -> EResult<Wav> {
    if !(1.0..=2000.0).contains(&delay_ms) || !(0.0..0.95).contains(&decay) {
        return Err(err("echo needs delay 1..=2000 ms and decay in [0, 0.95)"));
    }
    let channels = wav.channels.max(1) as usize;
    let delay_frames = (delay_ms / 1000.0 * wav.sample_rate as f64).round() as usize;
    let tail = delay_frames * 4;
    let frames = wav.frames() + tail;
    let mut samples = vec![0f32; frames * channels];
    for f in 0..frames {
        for c in 0..channels {
            let dry = wav.samples.get(f * channels + c).copied().unwrap_or(0.0);
            let delayed = if f >= delay_frames {
                samples[(f - delay_frames) * channels + c]
            } else {
                0.0
            };
            samples[f * channels + c] = dry + wet as f32 * delayed * decay as f32
                + if f >= delay_frames && wet == 0.0 { 0.0 } else { 0.0 };
            // First echo tap at full wet level comes from dry via
            // the feedback path above on later frames; seed it:
            if f >= delay_frames {
                let dry_delayed =
                    wav.samples.get((f - delay_frames) * channels + c).copied().unwrap_or(0.0);
                samples[f * channels + c] +=
                    wet as f32 * dry_delayed * (1.0 - decay as f32);
            }
        }
    }
    clamp_count(&mut samples);
    Ok(Wav { sample_rate: wav.sample_rate, channels: wav.channels, samples })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BiquadKind {
    LowPass,
    HighPass,
    Peaking,
    LowShelf,
    HighShelf,
}

/// RBJ-cookbook biquad (`lowpass`/`highpass`/`equalizer`/
/// `bass`/`treble` equivalents).
pub fn biquad(wav: &Wav, kind: BiquadKind, freq_hz: f64, q: f64, gain_db: f64) -> EResult<Wav> {
    let sr = wav.sample_rate as f64;
    if freq_hz <= 10.0 || freq_hz >= sr / 2.0 || q <= 0.0 {
        return Err(err("biquad frequency must be inside (10, Nyquist), Q > 0"));
    }
    let a_amp = 10f64.powf(gain_db / 40.0);
    let w0 = 2.0 * std::f64::consts::PI * freq_hz / sr;
    let alpha = w0.sin() / (2.0 * q);
    let cos = w0.cos();
    let (b0, b1, b2, a0, a1, a2) = match kind {
        BiquadKind::LowPass => (
            (1.0 - cos) / 2.0,
            1.0 - cos,
            (1.0 - cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        ),
        BiquadKind::HighPass => (
            (1.0 + cos) / 2.0,
            -(1.0 + cos),
            (1.0 + cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        ),
        BiquadKind::Peaking => (
            1.0 + alpha * a_amp,
            -2.0 * cos,
            1.0 - alpha * a_amp,
            1.0 + alpha / a_amp,
            -2.0 * cos,
            1.0 - alpha / a_amp,
        ),
        BiquadKind::LowShelf => {
            let s = 2.0 * a_amp.sqrt() * alpha;
            (
                a_amp * ((a_amp + 1.0) - (a_amp - 1.0) * cos + s),
                2.0 * a_amp * ((a_amp - 1.0) - (a_amp + 1.0) * cos),
                a_amp * ((a_amp + 1.0) - (a_amp - 1.0) * cos - s),
                (a_amp + 1.0) + (a_amp - 1.0) * cos + s,
                -2.0 * ((a_amp - 1.0) + (a_amp + 1.0) * cos),
                (a_amp + 1.0) + (a_amp - 1.0) * cos - s,
            )
        }
        BiquadKind::HighShelf => {
            let s = 2.0 * a_amp.sqrt() * alpha;
            (
                a_amp * ((a_amp + 1.0) + (a_amp - 1.0) * cos + s),
                -2.0 * a_amp * ((a_amp - 1.0) + (a_amp + 1.0) * cos),
                a_amp * ((a_amp + 1.0) + (a_amp - 1.0) * cos - s),
                (a_amp + 1.0) - (a_amp - 1.0) * cos + s,
                2.0 * ((a_amp - 1.0) - (a_amp + 1.0) * cos),
                (a_amp + 1.0) - (a_amp - 1.0) * cos - s,
            )
        }
    };
    let channels = wav.channels.max(1) as usize;
    let mut samples = vec![0f32; wav.samples.len()];
    for c in 0..channels {
        let (mut x1, mut x2, mut y1, mut y2) = (0f64, 0f64, 0f64, 0f64);
        for f in 0..wav.frames() {
            let x = wav.samples[f * channels + c] as f64;
            let y = (b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2) / a0;
            samples[f * channels + c] = y.clamp(-1.0, 1.0) as f32;
            x2 = x1;
            x1 = x;
            y2 = y1;
            y1 = y;
        }
    }
    Ok(Wav { sample_rate: wav.sample_rate, channels: wav.channels, samples })
}

/// `pan` equivalent for stereo balance (-1 left .. +1 right),
/// and mono->stereo / stereo->mono helpers via wav::to_mono.
pub fn pan_stereo(wav: &Wav, pan: f64) -> EResult<Wav> {
    if wav.channels != 2 {
        return Err(err("pan_stereo needs stereo input"));
    }
    if !(-1.0..=1.0).contains(&pan) {
        return Err(err("pan must be in -1..=1"));
    }
    // Constant-power law.
    let angle = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
    let (gl, gr) = (angle.cos() as f32 * std::f32::consts::SQRT_2, angle.sin() as f32 * std::f32::consts::SQRT_2);
    let mut samples = wav.samples.clone();
    for frame in samples.chunks_exact_mut(2) {
        frame[0] = (frame[0] * gl.min(1.414)).clamp(-1.0, 1.0);
        frame[1] = (frame[1] * gr.min(1.414)).clamp(-1.0, 1.0);
    }
    Ok(Wav { sample_rate: wav.sample_rate, channels: 2, samples })
}

/// `areverse` equivalent.
pub fn reverse(wav: &Wav) -> Wav {
    let channels = wav.channels.max(1) as usize;
    let mut samples = Vec::with_capacity(wav.samples.len());
    for f in (0..wav.frames()).rev() {
        samples.extend_from_slice(&wav.samples[f * channels..(f + 1) * channels]);
    }
    Wav { sample_rate: wav.sample_rate, channels: wav.channels, samples }
}

/// RMS level in dBFS and gain-to-target-RMS staging. This is
/// *not* LUFS loudnorm (that stays engine-labelled); it is the
/// honest native level tool.
pub fn rms_dbfs(wav: &Wav) -> f64 {
    if wav.samples.is_empty() {
        return f64::NEG_INFINITY;
    }
    let mean_square =
        wav.samples.iter().map(|s| (*s as f64) * (*s as f64)).sum::<f64>()
            / wav.samples.len() as f64;
    10.0 * mean_square.log10()
}

pub fn gain_to_rms(wav: &Wav, target_dbfs: f64) -> EResult<(Wav, f64, usize)> {
    let current = rms_dbfs(wav);
    if !current.is_finite() {
        return Err(err("cannot gain-stage silence"));
    }
    let gain = target_dbfs - current;
    let (out, clamped) = crate::wav::gain_db(wav, gain);
    Ok((out, (gain * 100.0).round() / 100.0, clamped))
}

/// Trim leading/trailing silence below `threshold_db`
/// (`silenceremove` start/end equivalent).
pub fn trim_silence(wav: &Wav, threshold_db: f64) -> EResult<Wav> {
    let channels = wav.channels.max(1) as usize;
    let threshold = 10f64.powf(threshold_db / 20.0) as f32;
    let loud = |f: usize| {
        (0..channels).any(|c| wav.samples[f * channels + c].abs() > threshold)
    };
    let first = (0..wav.frames()).find(|f| loud(*f));
    let last = (0..wav.frames()).rev().find(|f| loud(*f));
    match (first, last) {
        (Some(a), Some(b)) => Ok(Wav {
            sample_rate: wav.sample_rate,
            channels: wav.channels,
            samples: wav.samples[a * channels..(b + 1) * channels].to_vec(),
        }),
        _ => Err(err("clip is silent at this threshold")),
    }
}


// ------------------------------------------------- wave 18 native filters

/// `dynaudnorm` equivalent: frame-wise (default 500 ms) RMS gain
/// toward `target_dbfs`, gains smoothed across frames and capped
/// at `max_gain_db` so silence is not pumped to full scale. This
/// is dynamic level normalisation, not LUFS loudnorm.
pub fn dynaudnorm(
    wav: &Wav,
    frame_ms: f64,
    target_dbfs: f64,
    max_gain_db: f64,
) -> EResult<Wav> {
    let channels = wav.channels.max(1) as usize;
    let frame_len = ((wav.sample_rate as f64 * frame_ms / 1000.0) as usize).max(1);
    let frames = wav.frames();
    if frames == 0 {
        return Err(err("dynaudnorm needs a non-empty clip"));
    }
    let n_frames = frames.div_ceil(frame_len);
    let mut gains: Vec<f64> = (0..n_frames)
        .map(|f| {
            let lo = f * frame_len;
            let hi = ((f + 1) * frame_len).min(frames);
            let mut sum = 0f64;
            for i in lo..hi {
                for c in 0..channels {
                    let s = wav.samples[i * channels + c] as f64;
                    sum += s * s;
                }
            }
            let rms = (sum / ((hi - lo) * channels) as f64).sqrt();
            if rms <= 1e-6 {
                0.0
            } else {
                (target_dbfs - 20.0 * rms.log10()).clamp(-max_gain_db, max_gain_db)
            }
        })
        .collect();
    // Smooth gains (3-frame moving average, two passes) to avoid pumping.
    for _ in 0..2 {
        let prev = gains.clone();
        for i in 0..gains.len() {
            let lo = i.saturating_sub(1);
            let hi = (i + 2).min(gains.len());
            gains[i] = prev[lo..hi].iter().sum::<f64>() / (hi - lo) as f64;
        }
    }
    let mut samples = wav.samples.clone();
    for f in 0..frames {
        // Interpolate gain between frame centres.
        let pos = f as f64 / frame_len as f64 - 0.5;
        let i0 = pos.floor().clamp(0.0, (n_frames - 1) as f64) as usize;
        let i1 = (i0 + 1).min(n_frames - 1);
        let t = (pos - i0 as f64).clamp(0.0, 1.0);
        let gain_db = gains[i0] * (1.0 - t) + gains[i1] * t;
        let factor = 10f64.powf(gain_db / 20.0) as f32;
        for c in 0..channels {
            samples[f * channels + c] = (samples[f * channels + c] * factor).clamp(-1.0, 1.0);
        }
    }
    Ok(Wav { sample_rate: wav.sample_rate, channels: wav.channels, samples })
}

fn fft(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let n = re.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = 2.0 * std::f64::consts::PI / len as f64 * if inverse { 1.0 } else { -1.0 };
        let (wr, wi) = (ang.cos(), ang.sin());
        for chunk in (0..n).step_by(len) {
            let (mut cwr, mut cwi) = (1.0, 0.0);
            for k in 0..len / 2 {
                let (a, b) = (chunk + k, chunk + k + len / 2);
                let (tr, ti) = (re[b] * cwr - im[b] * cwi, re[b] * cwi + im[b] * cwr);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let next = cwr * wr - cwi * wi;
                cwi = cwr * wi + cwi * wr;
                cwr = next;
            }
        }
        len <<= 1;
    }
    if inverse {
        for i in 0..n {
            re[i] /= n as f64;
            im[i] /= n as f64;
        }
    }
}

/// `afftdn` equivalent: FFT spectral gating. Each 2048-sample
/// Hann-windowed frame (50% overlap-add) has bins below
/// `noise_floor_db` relative to the frame's peak bin attenuated
/// by `reduction_db`. Own radix-2 FFT; steady hiss between
/// harmonics is reduced, transients are softened — labelled
/// equivalent, not FFmpeg's adaptive tracker.
pub fn afftdn(wav: &Wav, noise_floor_db: f64, reduction_db: f64) -> EResult<Wav> {
    let channels = wav.channels.max(1) as usize;
    const N: usize = 2048;
    const HOP: usize = N / 2;
    let frames = wav.frames();
    if frames == 0 {
        return Err(err("afftdn needs a non-empty clip"));
    }
    let atten = 10f64.powf(-reduction_db.abs() / 20.0);
    let mut out = vec![0f64; wav.samples.len()];
    let mut norm = vec![0f64; frames];
    let window: Vec<f64> = (0..N)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (N - 1) as f64).cos())
        .collect();
    for c in 0..channels {
        let mut start = 0usize;
        loop {
            let mut re = vec![0f64; N];
            let mut im = vec![0f64; N];
            for i in 0..N {
                let idx = start + i;
                if idx < frames {
                    re[i] = wav.samples[idx * channels + c] as f64 * window[i];
                }
            }
            fft(&mut re, &mut im, false);
            let peak = (0..N)
                .map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt())
                .fold(0f64, f64::max);
            if peak > 0.0 {
                let floor = peak * 10f64.powf(noise_floor_db / 20.0);
                for i in 0..N {
                    let mag = (re[i] * re[i] + im[i] * im[i]).sqrt();
                    if mag < floor {
                        // Soft knee: scale between atten and 1.
                        let t = mag / floor;
                        let g = atten + (1.0 - atten) * t * t;
                        re[i] *= g;
                        im[i] *= g;
                    }
                }
            }
            fft(&mut re, &mut im, true);
            for i in 0..N {
                let idx = start + i;
                if idx < frames {
                    out[idx * channels + c] += re[i] * window[i];
                    if c == 0 {
                        norm[idx] += window[i] * window[i];
                    }
                }
            }
            if start + HOP >= frames {
                break;
            }
            start += HOP;
        }
    }
    let samples = out
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let n = norm[i / channels].max(1e-6);
            (s / n).clamp(-1.0, 1.0) as f32
        })
        .collect();
    Ok(Wav { sample_rate: wav.sample_rate, channels: wav.channels, samples })
}

/// `rubberband` equivalent subset: pitch-preserving tempo change
/// (WSOLA, as `atempo`) plus optional pitch shift in semitones
/// (resample + WSOLA back to length). Quality is below the
/// Rubber Band library on polyphonic material — labelled.
pub fn rubberband(wav: &Wav, tempo: f64, pitch_semitones: f64) -> EResult<Wav> {
    let mut out = atempo_wsola(wav, tempo)?;
    if pitch_semitones.abs() > 0.01 {
        let ratio = 2f64.powf(pitch_semitones / 12.0);
        // Resampling at ratio*rate shifts pitch up by `ratio` and
        // shortens; WSOLA by 1/ratio restores duration.
        let shifted_rate = (out.sample_rate as f64 * ratio).round() as u32;
        let relabelled = Wav {
            sample_rate: shifted_rate,
            channels: out.channels,
            samples: out.samples.clone(),
        };
        let resampled = crate::wav::resample_linear(&relabelled, out.sample_rate)?;
        out = atempo_wsola(&resampled, 1.0 / ratio)?;
        out.sample_rate = wav.sample_rate;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f64, secs: f64, amp: f32) -> Wav {
        crate::wav::synthesize_tone(freq, secs, 44100, "sine", amp as f64).unwrap()
    }

    #[test]
    fn duck_reduces_music_under_voice() {
        let voice = tone(440.0, 1.0, 0.8);
        let music = tone(220.0, 1.0, 0.8);
        let (_, reduction) = duck_native(&voice, &music, 0.0, 0.1, 8.0, 20.0, 300.0).unwrap();
        assert!(reduction > 3.0, "expected ducking, got {reduction} dB");
        let silence = Wav { sample_rate: 44100, channels: 1, samples: vec![0.0; 44100] };
        let (_, none) = duck_native(&silence, &music, 0.0, 0.1, 8.0, 20.0, 300.0).unwrap();
        assert_eq!(none, 0.0);
    }

    #[test]
    fn atempo_and_acrossfade_and_filters() {
        let clip = tone(440.0, 1.0, 0.5);
        let slow = atempo_wsola(&clip, 0.5).unwrap();
        assert!((slow.duration_s() - 2.0).abs() < 0.15, "{}", slow.duration_s());
        let fast = atempo_wsola(&clip, 2.0).unwrap();
        assert!((fast.duration_s() - 0.5).abs() < 0.1);
        let joined = acrossfade(&clip, &clip, 0.2).unwrap();
        assert!((joined.duration_s() - 1.8).abs() < 0.01);
        let low = biquad(&tone(8000.0, 0.5, 0.8), BiquadKind::LowPass, 500.0, 0.707, 0.0).unwrap();
        assert!(rms_dbfs(&low) < rms_dbfs(&tone(8000.0, 0.5, 0.8)) - 10.0);
        let echoed = echo(&clip, 100.0, 0.5, 0.5).unwrap();
        assert!(echoed.duration_s() > clip.duration_s());
        let (mixed, _) = mix(&[(&clip, -6.0), (&clip, -6.0)]).unwrap();
        assert!((rms_dbfs(&mixed) - rms_dbfs(&clip)).abs() < 1.0);
        assert_eq!(reverse(&clip).samples.len(), clip.samples.len());
    }
}
