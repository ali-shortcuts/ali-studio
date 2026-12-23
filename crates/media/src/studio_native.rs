//! Native Rust media operations for the studio (wave 11, lane 2).
//!
//! Ali's rule: tools are coded natively inside the one pipeline and are
//! agent-accessible; external engines (ffmpeg, flite, piper) are used
//! only where a native implementation is not feasible (video codecs,
//! speech synthesis, subtitle rasterisation). Everything in this
//! module is pure Rust with no subprocess and no new dependency:
//!
//! - SHA-256 hashing (asset dedup),
//! - PCM16 WAV read/write, tone generation, gain / fade / normalize,
//!   pad-or-trim to an exact duration, mixing with ducking, linear
//!   resampling, RMS/peak loudness measurement, silence detection,
//! - RGB image buffers, palette gradients, layout rectangles, PPM
//!   read/write, PNG write (stored-deflate zlib + CRC32), caption-band
//!   pixel statistics and image-difference statistics for verifying
//!   burned-in captions on extracted frames.
//!
//! `docs/studio-wave11.md` carries the per-operation native vs
//! engine-driven table.

use serde::{Deserialize, Serialize};
use std::path::Path;

// ---------------------------------------------------------------- SHA-256

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 of a byte slice, lowercase hex. Native implementation of
/// FIPS 180-4 (verified against the standard test vectors in tests).
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(v);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

/// SHA-256 of a file's contents, lowercase hex.
pub fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    // Files in the asset library are media-sized; a streaming hasher
    // would need the compression state exposed. Reading whole files is
    // acceptable for the local library and keeps the code auditable.
    let data = std::fs::read(path)?;
    Ok(sha256_hex(&data))
}

// ------------------------------------------------------------------- audio

/// Interleaved PCM16 audio, the studio's native audio buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct PcmAudio {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}

impl PcmAudio {
    pub fn frames(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / self.channels as usize
        }
    }

    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames() as f64 / self.sample_rate as f64
        }
    }

    pub fn silence(sample_rate: u32, channels: u16, duration_secs: f64) -> Self {
        let frames = (sample_rate as f64 * duration_secs.max(0.0)).round() as usize;
        Self {
            sample_rate,
            channels,
            samples: vec![0; frames * channels.max(1) as usize],
        }
    }

    /// Labelled placeholder tone, generated natively (sine with a
    /// raised-cosine envelope so scene cuts do not click). This is the
    /// honest non-speech fallback; it is never presented as a voice.
    pub fn tone(freq_hz: f64, duration_secs: f64, sample_rate: u32) -> Self {
        let frames = (sample_rate as f64 * duration_secs.max(0.0)).round() as usize;
        let fade = (sample_rate as f64 * 0.03).round() as usize;
        let mut samples = Vec::with_capacity(frames);
        for i in 0..frames {
            let t = i as f64 / sample_rate as f64;
            let mut env = 1.0f64;
            if i < fade && fade > 0 {
                env = 0.5 - 0.5 * (std::f64::consts::PI * i as f64 / fade as f64).cos();
            } else if frames - i < fade && fade > 0 {
                let j = frames - i;
                env = 0.5 - 0.5 * (std::f64::consts::PI * j as f64 / fade as f64).cos();
            }
            let v = (2.0 * std::f64::consts::PI * freq_hz * t).sin() * 0.25 * env;
            samples.push((v * i16::MAX as f64) as i16);
        }
        Self { sample_rate, channels: 1, samples }
    }

    pub fn peak(&self) -> f64 {
        self.samples
            .iter()
            .map(|s| (*s as f64).abs() / 32768.0)
            .fold(0.0, f64::max)
    }

    /// RMS level in dBFS (`-inf` for digital silence).
    pub fn rms_dbfs(&self) -> f64 {
        if self.samples.is_empty() {
            return f64::NEG_INFINITY;
        }
        let mean_sq: f64 = self
            .samples
            .iter()
            .map(|s| {
                let v = *s as f64 / 32768.0;
                v * v
            })
            .sum::<f64>()
            / self.samples.len() as f64;
        if mean_sq <= 0.0 {
            f64::NEG_INFINITY
        } else {
            10.0 * mean_sq.log10()
        }
    }

    pub fn apply_gain_db(&mut self, gain_db: f64) {
        let factor = 10f64.powf(gain_db / 20.0);
        for s in &mut self.samples {
            *s = ((*s as f64) * factor).clamp(-32768.0, 32767.0) as i16;
        }
    }

    /// Scale so the peak lands at `target_peak` (0..=1). Returns the
    /// gain applied in dB (0.0 for silence).
    pub fn normalize_to_peak(&mut self, target_peak: f64) -> f64 {
        let peak = self.peak();
        if peak <= 0.0 || target_peak <= 0.0 {
            return 0.0;
        }
        let gain_db = 20.0 * (target_peak.min(1.0) / peak).log10();
        self.apply_gain_db(gain_db);
        gain_db
    }

    pub fn fade_in(&mut self, secs: f64) {
        let ch = self.channels.max(1) as usize;
        let fade_frames = ((self.sample_rate as f64 * secs.max(0.0)).round() as usize)
            .min(self.frames());
        for frame in 0..fade_frames {
            let g = frame as f64 / fade_frames.max(1) as f64;
            for c in 0..ch {
                let idx = frame * ch + c;
                self.samples[idx] = (self.samples[idx] as f64 * g) as i16;
            }
        }
    }

    pub fn fade_out(&mut self, secs: f64) {
        let ch = self.channels.max(1) as usize;
        let total = self.frames();
        let fade_frames = ((self.sample_rate as f64 * secs.max(0.0)).round() as usize).min(total);
        for i in 0..fade_frames {
            let frame = total - fade_frames + i;
            let g = 1.0 - (i as f64 / fade_frames.max(1) as f64);
            for c in 0..ch {
                let idx = frame * ch + c;
                self.samples[idx] = (self.samples[idx] as f64 * g) as i16;
            }
        }
    }

    /// Exact-duration fit: pad with silence or trim (with a short fade
    /// at a trim point so speech never clicks). This replaces the old
    /// ffmpeg `apad,atrim` chain for scene audio.
    pub fn pad_or_trim_to(&mut self, duration_secs: f64) {
        let ch = self.channels.max(1) as usize;
        let target_frames = (self.sample_rate as f64 * duration_secs.max(0.0)).round() as usize;
        let current = self.frames();
        if current < target_frames {
            self.samples.resize(target_frames * ch, 0);
        } else if current > target_frames {
            self.samples.truncate(target_frames * ch);
            self.fade_out(0.02);
        }
    }

    /// Linear-interpolation resample (adequate for speech-rate fitting;
    /// labelled as such, not a mastering-grade resampler).
    pub fn resample_linear(&self, target_rate: u32) -> PcmAudio {
        if target_rate == 0 || target_rate == self.sample_rate || self.frames() == 0 {
            return self.clone();
        }
        let ch = self.channels.max(1) as usize;
        let out_frames =
            (self.frames() as f64 * target_rate as f64 / self.sample_rate as f64).round() as usize;
        let mut samples = Vec::with_capacity(out_frames * ch);
        for frame in 0..out_frames {
            let src = frame as f64 * self.sample_rate as f64 / target_rate as f64;
            let lo = src.floor() as usize;
            let hi = (lo + 1).min(self.frames() - 1);
            let frac = src - lo as f64;
            for c in 0..ch {
                let a = self.samples[lo * ch + c] as f64;
                let b = self.samples[hi * ch + c] as f64;
                samples.push((a + (b - a) * frac) as i16);
            }
        }
        PcmAudio { sample_rate: target_rate, channels: self.channels, samples }
    }

    /// Mix `other` into self at `other_gain_db`, soft-clipping the sum.
    /// When `duck_db` is set, `other` is attenuated by that many dB in
    /// frames where self is above `duck_threshold_dbfs` (voice-over
    /// music ducking). Sample rates must match; channels are folded to
    /// self's layout (mono duplicates, stereo averages to mono).
    pub fn mix_in(&mut self, other: &PcmAudio, other_gain_db: f64, duck: Option<(f64, f64)>) {
        if other.sample_rate != self.sample_rate || self.channels == 0 {
            return;
        }
        let ch = self.channels as usize;
        let other_ch = other.channels.max(1) as usize;
        let gain = 10f64.powf(other_gain_db / 20.0);
        let frames = self.frames().min(other.frames());
        for frame in 0..frames {
            let mut g = gain;
            if let Some((duck_db, threshold_dbfs)) = duck {
                let voice_peak = (0..ch)
                    .map(|c| (self.samples[frame * ch + c] as f64).abs() / 32768.0)
                    .fold(0.0, f64::max);
                let voice_db = if voice_peak > 0.0 {
                    20.0 * voice_peak.log10()
                } else {
                    f64::NEG_INFINITY
                };
                if voice_db > threshold_dbfs {
                    g *= 10f64.powf(-duck_db.abs() / 20.0);
                }
            }
            for c in 0..ch {
                let src = if other_ch == 1 {
                    other.samples[frame] as f64
                } else if ch == 1 {
                    (0..other_ch).map(|oc| other.samples[frame * other_ch + oc] as f64).sum::<f64>()
                        / other_ch as f64
                } else {
                    other.samples[frame * other_ch + c.min(other_ch - 1)] as f64
                };
                let idx = frame * ch + c;
                let mixed = self.samples[idx] as f64 + src * g;
                // Soft clip: tanh knee above 0.9 full scale.
                let norm = mixed / 32768.0;
                let clipped = if norm.abs() > 0.9 {
                    norm.signum() * (0.9 + 0.1 * ((norm.abs() - 0.9) * 10.0).tanh())
                } else {
                    norm
                };
                self.samples[idx] = (clipped * 32767.0).clamp(-32768.0, 32767.0) as i16;
            }
        }
    }


    /// Loop (with a short crossfade at each join so loops do not
    /// click) or trim to an exact duration. Native.
    pub fn loop_to_duration(&self, duration_secs: f64) -> PcmAudio {
        let ch = self.channels.max(1) as usize;
        let target = (self.sample_rate as f64 * duration_secs.max(0.0)).round() as usize;
        let mut out = PcmAudio { sample_rate: self.sample_rate,
            channels: self.channels, samples: vec![0; target * ch] };
        if self.frames() == 0 || target == 0 { return out; }
        let fade = ((self.sample_rate as f64 * 0.05) as usize)
            .min(self.frames() / 2).max(1);
        for frame in 0..target {
            let pos = frame % self.frames();
            for c in 0..ch {
                let mut v = self.samples[pos * ch + c] as f64;
                // Crossfade the loop seam: blend tail into head.
                if pos >= self.frames() - fade && frame + fade >= self.frames() {
                    let head = self.samples[(pos - (self.frames() - fade)) * ch + c] as f64;
                    let t = (pos - (self.frames() - fade)) as f64 / fade as f64;
                    v = v * (1.0 - t) + head * t;
                }
                out.samples[frame * ch + c] = v.clamp(-32768.0, 32767.0) as i16;
            }
        }
        out
    }

    /// Concatenate same-format buffers (scene voice tracks into one
    /// programme track for music mixing). Mismatched parts are
    /// resampled/folded to the first part's format. Native.
    pub fn concat(parts: &[PcmAudio]) -> PcmAudio {
        let Some(first) = parts.first() else {
            return PcmAudio { sample_rate: 48000, channels: 2, samples: Vec::new() };
        };
        let ch = first.channels.max(1) as usize;
        let mut samples = Vec::new();
        for part in parts {
            let p = part.resample_linear(first.sample_rate);
            let pch = p.channels.max(1) as usize;
            for frame in 0..p.frames() {
                for c in 0..ch {
                    samples.push(if pch == 1 { p.samples[frame] }
                        else { p.samples[frame * pch + c.min(pch - 1)] });
                }
            }
        }
        PcmAudio { sample_rate: first.sample_rate, channels: first.channels, samples }
    }

    /// Silence ranges (start, end) in seconds at or below
    /// `threshold_dbfs`, at least `min_secs` long.
    pub fn silence_ranges(&self, threshold_dbfs: f64, min_secs: f64) -> Vec<(f64, f64)> {
        let ch = self.channels.max(1) as usize;
        let threshold = 32768.0 * 10f64.powf(threshold_dbfs / 20.0);
        let mut ranges = Vec::new();
        let mut start: Option<usize> = None;
        for frame in 0..=self.frames() {
            let silent = frame < self.frames()
                && (0..ch).all(|c| (self.samples[frame * ch + c] as f64).abs() <= threshold);
            match (silent, start) {
                (true, None) => start = Some(frame),
                (false, Some(s)) => {
                    let (a, b) = (
                        s as f64 / self.sample_rate as f64,
                        frame as f64 / self.sample_rate as f64,
                    );
                    if b - a >= min_secs {
                        ranges.push((a, b));
                    }
                    start = None;
                }
                _ => {}
            }
        }
        ranges
    }

    pub fn write_wav(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let ch = self.channels.max(1);
        let byte_rate = self.sample_rate * ch as u32 * 2;
        let data_len = (self.samples.len() * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_len as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&ch.to_le_bytes());
        out.extend_from_slice(&self.sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&(ch * 2).to_le_bytes()); // block align
        out.extend_from_slice(&16u16.to_le_bytes()); // bits
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for s in &self.samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(path, out)
    }

    /// Read a PCM16 WAV (the format every local TTS engine here emits).
    pub fn read_wav(path: &Path) -> Result<PcmAudio, String> {
        let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        Self::from_wav_bytes(&data)
    }

    pub fn from_wav_bytes(data: &[u8]) -> Result<PcmAudio, String> {
        if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
            return Err("not a RIFF/WAVE file".to_string());
        }
        let mut channels = 0u16;
        let mut sample_rate = 0u32;
        let mut bits = 0u16;
        let mut audio_format = 0u16;
        let mut pcm: Option<&[u8]> = None;
        let mut pos = 12usize;
        while pos + 8 <= data.len() {
            let id = &data[pos..pos + 4];
            let size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
            let body = pos + 8;
            let avail = size.min(data.len().saturating_sub(body));
            if id == b"fmt " && avail >= 16 {
                audio_format = u16::from_le_bytes(data[body..body + 2].try_into().unwrap());
                channels = u16::from_le_bytes(data[body + 2..body + 4].try_into().unwrap());
                sample_rate = u32::from_le_bytes(data[body + 4..body + 8].try_into().unwrap());
                bits = u16::from_le_bytes(data[body + 14..body + 16].try_into().unwrap());
            } else if id == b"data" {
                pcm = Some(&data[body..body + avail]);
            }
            pos = body + size + (size % 2);
        }
        if audio_format != 1 || bits != 16 || channels == 0 || sample_rate == 0 {
            return Err(format!(
                "unsupported WAV (format={audio_format} bits={bits} channels={channels} rate={sample_rate}); PCM16 expected"
            ));
        }
        let pcm = pcm.ok_or("WAV has no data chunk")?;
        let samples = pcm
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        Ok(PcmAudio { sample_rate, channels, samples })
    }
}


// ------------------------------------------------- music bed + ducking

/// Built-in native music beds (wave 13): synthesized chord-pad
/// progressions, generated in Rust. Honest label: these are simple
/// synthesized pads for background use, NOT recorded music and not
/// a substitute for a licensed track the user supplies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MusicBed {
    CalmPad,
    BrightPad,
    DeepPad,
}

impl MusicBed {
    pub fn id(&self) -> &'static str {
        match self { MusicBed::CalmPad => "calm-pad",
            MusicBed::BrightPad => "bright-pad", MusicBed::DeepPad => "deep-pad" }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        [MusicBed::CalmPad, MusicBed::BrightPad, MusicBed::DeepPad]
            .into_iter().find(|b| b.id() == id.trim().to_lowercase())
    }
    pub fn all() -> [MusicBed; 3] {
        [MusicBed::CalmPad, MusicBed::BrightPad, MusicBed::DeepPad]
    }
    /// Chord roots (Hz) of the 4-chord loop + chord quality.
    fn chords(&self) -> ([f64; 4], bool) {
        match self {
            // C - G - Am - F (major, major, minor, major)
            MusicBed::CalmPad => ([130.81, 98.00, 110.00, 87.31], false),
            // D - A - Bm - G, brighter register
            MusicBed::BrightPad => ([146.83, 110.00, 123.47, 98.00], false),
            // A - F - C - G, low register
            MusicBed::DeepPad => ([55.00, 43.65, 65.41, 49.00], true),
        }
    }
    pub fn label(&self) -> String {
        format!("native synthesized {} (chord pad, not recorded music)", self.id())
    }
}

/// Synthesize a stereo chord-pad bed: each chord is root+fifth+
/// third+octave sines with slow attack/release and a gentle tremolo,
/// chords crossfading every `chord_secs`. Native, deterministic.
pub fn synthesize_music_bed(bed: MusicBed, duration_secs: f64, sample_rate: u32) -> PcmAudio {
    let frames = (sample_rate as f64 * duration_secs.max(0.0)).round() as usize;
    let (roots, _low) = bed.chords();
    let minor = [false, false, true, false];
    let chord_secs = 2.0f64;
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f64 / sample_rate as f64;
        let idx = ((t / chord_secs) as usize) % 4;
        let local = t % chord_secs;
        // Crossfade window at chord boundaries.
        let (a_idx, b_idx, mix) = if local > chord_secs - 0.4 {
            (idx, (idx + 1) % 4, (local - (chord_secs - 0.4)) / 0.4)
        } else { (idx, idx, 0.0) };
        let chord = |ci: usize, tt: f64| -> f64 {
            let root = roots[ci];
            let third = if minor[ci] { root * 1.1892 } else { root * 1.2599 };
            let notes = [root, root * 1.5, third * 2.0, root * 2.0];
            let gains = [0.30, 0.20, 0.14, 0.10];
            notes.iter().zip(gains).map(|(f, g)|
                g * (2.0 * std::f64::consts::PI * f * tt).sin()).sum::<f64>()
        };
        let tremolo = 0.85 + 0.15 * (2.0 * std::f64::consts::PI * 0.25 * t).sin();
        let v = (chord(a_idx, t) * (1.0 - mix) + chord(b_idx, t) * mix) * tremolo * 0.5;
        // Slight stereo width: right channel a touch quieter/detuned.
        let vr = v * 0.92;
        samples.push((v.clamp(-1.0, 1.0) * 32767.0) as i16);
        samples.push((vr.clamp(-1.0, 1.0) * 32767.0) as i16);
    }
    let mut audio = PcmAudio { sample_rate, channels: 2, samples };
    audio.fade_in(0.3);
    audio.fade_out(0.5);
    audio
}

/// Sidechain ducking options (wave 13): music level under voice.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DuckOptions {
    /// Music gain with no voice present (dB, typically -14).
    pub music_gain_db: f64,
    /// Extra attenuation while voice is present (dB, positive).
    pub duck_db: f64,
    /// Voice RMS threshold that counts as speaking (dBFS).
    pub threshold_dbfs: f64,
    /// Envelope attack / release (seconds): fast down, slow up, so
    /// the music does not pump between words.
    pub attack_secs: f64,
    pub release_secs: f64,
    pub fade_in_secs: f64,
    pub fade_out_secs: f64,
}

impl Default for DuckOptions {
    fn default() -> Self {
        Self { music_gain_db: -14.0, duck_db: 9.0, threshold_dbfs: -38.0,
            attack_secs: 0.03, release_secs: 0.35,
            fade_in_secs: 0.4, fade_out_secs: 0.8 }
    }
}

impl DuckOptions {
    pub fn validate(&self) -> Result<(), String> {
        if !(-40.0..=0.0).contains(&self.music_gain_db) {
            return Err(format!("music_gain_db {} out of range -40..=0", self.music_gain_db));
        }
        if !(0.0..=24.0).contains(&self.duck_db) {
            return Err(format!("duck_db {} out of range 0..=24", self.duck_db));
        }
        if !(-70.0..=-10.0).contains(&self.threshold_dbfs) {
            return Err(format!("threshold_dbfs {} out of range -70..=-10", self.threshold_dbfs));
        }
        for (name, v) in [("attack_secs", self.attack_secs),
                          ("release_secs", self.release_secs),
                          ("fade_in_secs", self.fade_in_secs),
                          ("fade_out_secs", self.fade_out_secs)] {
            if !(0.0..=5.0).contains(&v) || !v.is_finite() {
                return Err(format!("{name} {v} out of range 0..=5"));
            }
        }
        Ok(())
    }
}

/// Measured result of a ducked mix (for reports/evidence).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DuckReport {
    pub music_gain_db: f64,
    pub duck_db: f64,
    /// Mean music attenuation applied while voice was present (dB).
    pub mean_duck_applied_db: f64,
    pub voice_active_fraction: f64,
    pub mixed_peak: f64,
    pub mixed_rms_dbfs: f64,
}

/// Mix music under a voice track with a smoothed sidechain envelope
/// (native): 10ms voice-RMS windows drive a one-pole attack/release
/// gain, music is looped/trimmed to the voice length, faded at the
/// ends, and the sum is soft-clipped. Returns mix + measurements.
pub fn mix_music_under_voice(
    voice: &PcmAudio, music: &PcmAudio, opts: &DuckOptions,
) -> Result<(PcmAudio, DuckReport), String> {
    opts.validate()?;
    if voice.frames() == 0 { return Err("voice track is empty".into()); }
    if music.frames() == 0 { return Err("music track is empty".into()); }
    let music = music.resample_linear(voice.sample_rate)
        .loop_to_duration(voice.duration_secs());
    let ch = voice.channels.max(1) as usize;
    let mch = music.channels.max(1) as usize;
    let sr = voice.sample_rate as f64;
    let win = ((sr * 0.01) as usize).max(1);
    let base_gain = 10f64.powf(opts.music_gain_db / 20.0);
    let duck_gain = 10f64.powf(-opts.duck_db / 20.0);
    let attack = 1.0 - (-1.0 / (opts.attack_secs.max(0.001) * sr / win as f64)).exp();
    let release = 1.0 - (-1.0 / (opts.release_secs.max(0.001) * sr / win as f64)).exp();
    let mut envelope = 1.0f64; // 1 = full music, duck_gain = ducked
    let mut duck_sum = 0.0f64; let mut duck_windows = 0u64;
    let mut active_windows = 0u64; let mut windows = 0u64;
    let mut out = voice.clone();
    let frames = voice.frames();
    for start in (0..frames).step_by(win) {
        let end = (start + win).min(frames);
        let mut sq = 0.0f64;
        for f in start..end {
            for c in 0..ch {
                let v = voice.samples[f * ch + c] as f64 / 32768.0;
                sq += v * v;
            }
        }
        let rms = (sq / ((end - start) * ch) as f64).sqrt();
        let rms_db = if rms > 0.0 { 20.0 * rms.log10() } else { f64::NEG_INFINITY };
        let target = if rms_db > opts.threshold_dbfs { duck_gain } else { 1.0 };
        let coeff = if target < envelope { attack } else { release };
        envelope += (target - envelope) * coeff;
        windows += 1;
        if target < 1.0 {
            active_windows += 1;
            duck_sum += -20.0 * envelope.max(1e-6).log10();
            duck_windows += 1;
        }
        for f in start..end {
            let fade = {
                let t = f as f64 / sr;
                let total = frames as f64 / sr;
                let fi = if opts.fade_in_secs > 0.0 {
                    (t / opts.fade_in_secs).min(1.0) } else { 1.0 };
                let fo = if opts.fade_out_secs > 0.0 {
                    ((total - t) / opts.fade_out_secs).min(1.0) } else { 1.0 };
                fi.min(fo).clamp(0.0, 1.0)
            };
            for c in 0..ch {
                let m = if mch == 1 { music.samples[f] as f64 }
                    else { music.samples[f * mch + c.min(mch - 1)] as f64 };
                let idx = f * ch + c;
                let mixed = voice.samples[idx] as f64
                    + m * base_gain * envelope * fade;
                let norm = mixed / 32768.0;
                let clipped = if norm.abs() > 0.9 {
                    norm.signum() * (0.9 + 0.1 * ((norm.abs() - 0.9) * 10.0).tanh())
                } else { norm };
                out.samples[idx] = (clipped * 32767.0).clamp(-32768.0, 32767.0) as i16;
            }
        }
    }
    let report = DuckReport {
        music_gain_db: opts.music_gain_db, duck_db: opts.duck_db,
        mean_duck_applied_db: if duck_windows > 0 {
            duck_sum / duck_windows as f64 } else { 0.0 },
        voice_active_fraction: if windows > 0 {
            active_windows as f64 / windows as f64 } else { 0.0 },
        mixed_peak: out.peak(), mixed_rms_dbfs: out.rms_dbfs(),
    };
    Ok((out, report))
}

// ------------------------------------------------------------------- image

/// Packed RGB8 image buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct RgbImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>, // RGBRGB..., len = width*height*3
}

pub fn parse_hex_color(hex: &str) -> Option<(u8, u8, u8)> {
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((
        u8::from_str_radix(&hex[0..2], 16).ok()?,
        u8::from_str_radix(&hex[2..4], 16).ok()?,
        u8::from_str_radix(&hex[4..6], 16).ok()?,
    ))
}

impl RgbImage {
    pub fn solid(width: u32, height: u32, rgb: (u8, u8, u8)) -> Self {
        let mut pixels = Vec::with_capacity((width * height * 3) as usize);
        for _ in 0..(width * height) {
            pixels.extend_from_slice(&[rgb.0, rgb.1, rgb.2]);
        }
        Self { width, height, pixels }
    }

    /// Vertical multi-stop gradient through palette colours.
    pub fn gradient(width: u32, height: u32, palette_hex: &[&str]) -> Self {
        let stops: Vec<(u8, u8, u8)> = palette_hex
            .iter()
            .filter_map(|h| parse_hex_color(h))
            .collect();
        let stops = if stops.is_empty() { vec![(16, 24, 40)] } else { stops };
        let mut img = Self::solid(width, height, stops[0]);
        for y in 0..height {
            let t = if height <= 1 { 0.0 } else { y as f64 / (height - 1) as f64 };
            let scaled = t * (stops.len() - 1) as f64;
            let lo = scaled.floor() as usize;
            let hi = (lo + 1).min(stops.len() - 1);
            let frac = scaled - lo as f64;
            let mix = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * frac).round() as u8;
            let rgb = (
                mix(stops[lo].0, stops[hi].0),
                mix(stops[lo].1, stops[hi].1),
                mix(stops[lo].2, stops[hi].2),
            );
            for x in 0..width {
                img.set_pixel(x, y, rgb);
            }
        }
        img
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, rgb: (u8, u8, u8)) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = ((y * self.width + x) * 3) as usize;
        self.pixels[idx] = rgb.0;
        self.pixels[idx + 1] = rgb.1;
        self.pixels[idx + 2] = rgb.2;
    }

    pub fn pixel(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let idx = ((y.min(self.height - 1) * self.width + x.min(self.width - 1)) * 3) as usize;
        (self.pixels[idx], self.pixels[idx + 1], self.pixels[idx + 2])
    }

    /// Filled rectangle, clipped to the image. Used for preview layout
    /// blocks (accent bar, title block, caption safe-zone).
    pub fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, rgb: (u8, u8, u8)) {
        for yy in y..(y + h).min(self.height) {
            for xx in x..(x + w).min(self.width) {
                self.set_pixel(xx, yy, rgb);
            }
        }
    }

    /// Rectangle outline (border thickness in px).
    pub fn stroke_rect(&mut self, x: u32, y: u32, w: u32, h: u32, thickness: u32, rgb: (u8, u8, u8)) {
        self.fill_rect(x, y, w, thickness, rgb);
        self.fill_rect(x, y + h.saturating_sub(thickness), w, thickness, rgb);
        self.fill_rect(x, y, thickness, h, rgb);
        self.fill_rect(x + w.saturating_sub(thickness), y, thickness, h, rgb);
    }

    pub fn write_ppm(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut out = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend_from_slice(&self.pixels);
        std::fs::write(path, out)
    }

    pub fn read_ppm(path: &Path) -> Result<RgbImage, String> {
        let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        Self::from_ppm_bytes(&data)
    }

    /// Parse a binary PPM (P6, maxval 255) -- the frame format ffmpeg
    /// extracts for caption verification.
    pub fn from_ppm_bytes(data: &[u8]) -> Result<RgbImage, String> {
        let mut tokens: Vec<String> = Vec::new();
        let mut pos = 0usize;
        while tokens.len() < 4 {
            // Skip whitespace and comments.
            while pos < data.len() && (data[pos] as char).is_whitespace() {
                pos += 1;
            }
            if pos < data.len() && data[pos] == b'#' {
                while pos < data.len() && data[pos] != b'\n' {
                    pos += 1;
                }
                continue;
            }
            let start = pos;
            while pos < data.len() && !(data[pos] as char).is_whitespace() {
                pos += 1;
            }
            if start == pos {
                return Err("truncated PPM header".to_string());
            }
            tokens.push(String::from_utf8_lossy(&data[start..pos]).into_owned());
        }
        if tokens[0] != "P6" {
            return Err(format!("unsupported PPM magic {:?}", tokens[0]));
        }
        let width: u32 = tokens[1].parse().map_err(|_| "bad PPM width")?;
        let height: u32 = tokens[2].parse().map_err(|_| "bad PPM height")?;
        let maxval: u32 = tokens[3].parse().map_err(|_| "bad PPM maxval")?;
        if maxval != 255 {
            return Err(format!("unsupported PPM maxval {maxval}"));
        }
        pos += 1; // single whitespace after maxval
        let need = (width * height * 3) as usize;
        if data.len() < pos + need {
            return Err("truncated PPM pixel data".to_string());
        }
        Ok(RgbImage {
            width,
            height,
            pixels: data[pos..pos + need].to_vec(),
        })
    }

    /// Write a PNG with stored (uncompressed) zlib blocks. Larger than
    /// a compressed PNG but dependency-free and exactly correct; used
    /// for template previews and evidence frames.
    pub fn write_png(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(path, self.to_png_bytes())
    }

    pub fn to_png_bytes(&self) -> Vec<u8> {
        // Raw scanlines, filter byte 0 per row.
        let row = (self.width * 3) as usize;
        let mut raw = Vec::with_capacity((row + 1) * self.height as usize);
        for y in 0..self.height as usize {
            raw.push(0);
            raw.extend_from_slice(&self.pixels[y * row..(y + 1) * row]);
        }
        let idat = zlib_stored(&raw);
        let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&self.width.to_be_bytes());
        ihdr.extend_from_slice(&self.height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
        png.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
        png.extend_from_slice(&png_chunk(b"IDAT", &idat));
        png.extend_from_slice(&png_chunk(b"IEND", &[]));
        png
    }

    /// Fraction of near-white pixels in the bottom `band_fraction` of
    /// the frame -- burned-in caption text shows up here.
    pub fn bright_pixel_ratio_in_bottom_band(&self, band_fraction: f64) -> f64 {
        let band_h = ((self.height as f64 * band_fraction.clamp(0.0, 1.0)).round() as u32).max(1);
        let y0 = self.height.saturating_sub(band_h);
        let mut bright = 0u64;
        let mut total = 0u64;
        for y in y0..self.height {
            for x in 0..self.width {
                let (r, g, b) = self.pixel(x, y);
                total += 1;
                if r > 200 && g > 200 && b > 200 {
                    bright += 1;
                }
            }
        }
        if total == 0 { 0.0 } else { bright as f64 / total as f64 }
    }

    /// Mean absolute per-channel difference against another image of
    /// the same size, restricted to rows `y0..y1`. Used to prove the
    /// caption band changed between burned and unburned renders while
    /// the rest of the frame did not.
    pub fn mean_abs_diff_rows(&self, other: &RgbImage, y0: u32, y1: u32) -> Option<f64> {
        if self.width != other.width || self.height != other.height {
            return None;
        }
        let (y0, y1) = (y0.min(self.height), y1.min(self.height));
        if y1 <= y0 {
            return None;
        }
        let row = (self.width * 3) as usize;
        let mut sum = 0u64;
        for y in y0..y1 {
            let start = y as usize * row;
            for i in 0..row {
                sum += (self.pixels[start + i] as i32 - other.pixels[start + i] as i32)
                    .unsigned_abs() as u64;
            }
        }
        Some(sum as f64 / ((y1 - y0) as usize * row) as f64)
    }

    /// Thumbnail candidate score (wave 13, native): rewards mid
    /// brightness (not a fade-to-black frame), contrast, colour
    /// saturation and edge detail (sharpness); penalises near-black
    /// and blown-out frames. Higher is better, roughly 0..=1.
    pub fn thumbnail_score(&self) -> FrameScore {
        let n = (self.width as usize * self.height as usize).max(1);
        let (mut lum_sum, mut lum_sq, mut sat_sum, mut dark, mut blown) =
            (0.0f64, 0.0f64, 0.0f64, 0u64, 0u64);
        for px in self.pixels.chunks_exact(3) {
            let (r, g, b) = (px[0] as f64, px[1] as f64, px[2] as f64);
            let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
            lum_sum += lum; lum_sq += lum * lum;
            let mx = r.max(g).max(b); let mn = r.min(g).min(b);
            sat_sum += if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
            if lum < 0.05 { dark += 1; }
            if lum > 0.97 { blown += 1; }
        }
        let mean_lum = lum_sum / n as f64;
        let contrast = ((lum_sq / n as f64) - mean_lum * mean_lum).max(0.0).sqrt();
        // Edge detail: mean horizontal luminance step, sampled.
        let (mut edge, mut edge_n) = (0.0f64, 0u64);
        let step = (self.width / 64).max(1);
        let mut y = 0;
        while y < self.height {
            let mut x = step;
            while x < self.width {
                let a = self.pixel(x - step, y); let b = self.pixel(x, y);
                edge += ((a.0 as i32 - b.0 as i32).abs()
                    + (a.1 as i32 - b.1 as i32).abs()
                    + (a.2 as i32 - b.2 as i32).abs()) as f64 / (3.0 * 255.0);
                edge_n += 1; x += step;
            }
            y += (self.height / 64).max(1);
        }
        let sharpness = if edge_n > 0 { edge / edge_n as f64 } else { 0.0 };
        let brightness_fit = 1.0 - (mean_lum - 0.45).abs() * 1.6;
        let score = (0.30 * brightness_fit.clamp(0.0, 1.0)
            + 0.25 * (contrast * 3.0).clamp(0.0, 1.0)
            + 0.20 * (sat_sum / n as f64).clamp(0.0, 1.0)
            + 0.25 * (sharpness * 6.0).clamp(0.0, 1.0)
            - 0.5 * (dark as f64 / n as f64)
            - 0.3 * (blown as f64 / n as f64)).clamp(0.0, 1.0);
        FrameScore { score, mean_luminance: mean_lum, contrast,
            saturation: sat_sum / n as f64, sharpness,
            dark_fraction: dark as f64 / n as f64,
            blown_fraction: blown as f64 / n as f64 }
    }
}

/// Native per-frame thumbnail statistics (wave 13).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FrameScore {
    pub score: f64,
    pub mean_luminance: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub sharpness: f64,
    pub dark_fraction: f64,
    pub blown_fraction: f64,
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01]; // zlib header, no compression
    for (i, chunk) in data.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= data.len();
        out.push(if last { 1 } else { 0 });
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    if data.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 12);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_data = kind.to_vec();
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_fips_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // One million 'a' -- multi-block + padding edge.
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn native_audio_chain_tone_gain_fade_pad_mix() {
        let mut tone = PcmAudio::tone(440.0, 1.0, 48000);
        assert_eq!(tone.frames(), 48000);
        assert!(tone.peak() > 0.2 && tone.peak() <= 0.26);
        assert!(tone.rms_dbfs() > -20.0 && tone.rms_dbfs() < -10.0);

        tone.pad_or_trim_to(2.0);
        assert!((tone.duration_secs() - 2.0).abs() < 1e-9);
        tone.pad_or_trim_to(0.5);
        assert!((tone.duration_secs() - 0.5).abs() < 1e-9);

        let mut quiet = PcmAudio::tone(440.0, 0.5, 48000);
        quiet.apply_gain_db(-20.0);
        let gained = quiet.normalize_to_peak(0.9);
        assert!(gained > 10.0);
        assert!((quiet.peak() - 0.9).abs() < 0.01);

        // Ducking: loud voice bed attenuates the music bed.
        let mut voice = PcmAudio::tone(220.0, 0.5, 48000);
        voice.normalize_to_peak(0.9);
        let music = PcmAudio::tone(880.0, 0.5, 48000);
        let mut ducked = voice.clone();
        ducked.mix_in(&music, 0.0, Some((12.0, -30.0)));
        let mut unducked = voice.clone();
        unducked.mix_in(&music, 0.0, None);
        assert!(ducked.rms_dbfs() < unducked.rms_dbfs());

        // Resample halves the frame count, keeps duration.
        let half = voice.resample_linear(24000);
        assert_eq!(half.sample_rate, 24000);
        assert!((half.duration_secs() - voice.duration_secs()).abs() < 0.01);

        // Silence detection finds the padded tail.
        let mut padded = PcmAudio::tone(440.0, 0.5, 48000);
        padded.pad_or_trim_to(1.5);
        let ranges = padded.silence_ranges(-60.0, 0.2);
        assert_eq!(ranges.len(), 1);
        assert!(ranges[0].0 > 0.4 && (ranges[0].1 - 1.5).abs() < 0.05);
    }

    #[test]
    fn wav_round_trip_is_exact() {
        let dir = std::env::temp_dir().join(format!("studio-native-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tone.wav");
        let audio = PcmAudio::tone(330.0, 0.25, 44100);
        audio.write_wav(&path).unwrap();
        let back = PcmAudio::read_wav(&path).unwrap();
        assert_eq!(audio, back);
        assert!(PcmAudio::from_wav_bytes(b"junk").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn native_image_gradient_png_ppm_and_caption_stats() {
        let mut img = RgbImage::gradient(64, 48, &["0b1e3a", "163a66"]);
        assert_eq!(img.pixel(0, 0), (0x0b, 0x1e, 0x3a));
        assert_eq!(img.pixel(0, 47), (0x16, 0x3a, 0x66));
        assert_eq!(img.bright_pixel_ratio_in_bottom_band(0.25), 0.0);
        // Simulated burned caption: white block in the bottom band.
        let plain = img.clone();
        img.fill_rect(8, 40, 48, 5, (255, 255, 255));
        assert!(img.bright_pixel_ratio_in_bottom_band(0.25) > 0.2);
        let band_diff = img.mean_abs_diff_rows(&plain, 36, 48).unwrap();
        let top_diff = img.mean_abs_diff_rows(&plain, 0, 24).unwrap();
        assert!(band_diff > 20.0 && top_diff == 0.0);

        // PNG signature + IHDR, PPM round trip.
        let png = img.to_png_bytes();
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        let dir = std::env::temp_dir().join(format!("studio-native-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ppm = dir.join("frame.ppm");
        img.write_ppm(&ppm).unwrap();
        assert_eq!(RgbImage::read_ppm(&ppm).unwrap(), img);
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn wave13_music_bed_ducking_and_loop() {
        let bed = synthesize_music_bed(MusicBed::CalmPad, 4.0, 48000);
        assert_eq!(bed.channels, 2);
        assert!((bed.duration_secs() - 4.0).abs() < 0.01);
        assert!(bed.peak() > 0.05 && bed.peak() <= 1.0, "peak {}", bed.peak());
        assert!(bed.rms_dbfs() > -40.0);
        assert_eq!(MusicBed::from_id("bright-pad"), Some(MusicBed::BrightPad));
        assert!(MusicBed::from_id("orchestra").is_none());
        assert!(MusicBed::CalmPad.label().contains("not recorded music"));
        // Voice: 1s loud, 1s silence, 1s loud. Music must duck under
        // voice and recover in the gap (smoothed, not pumping).
        let mut voice = PcmAudio::silence(48000, 2, 3.0);
        for f in 0..48000 {
            let v = ((f as f64 * 0.05).sin() * 0.6 * 32767.0) as i16;
            voice.samples[f * 2] = v; voice.samples[f * 2 + 1] = v;
            voice.samples[(f + 96000) * 2] = v;
            voice.samples[(f + 96000) * 2 + 1] = v;
        }
        let music = synthesize_music_bed(MusicBed::BrightPad, 2.0, 48000);
        let opts = DuckOptions::default();
        let (mixed, report) = mix_music_under_voice(&voice, &music, &opts).unwrap();
        assert_eq!(mixed.frames(), voice.frames());
        assert!(report.voice_active_fraction > 0.5
            && report.voice_active_fraction < 0.85, "{report:?}");
        assert!(report.mean_duck_applied_db > 3.0, "{report:?}");
        assert!(report.mixed_peak <= 1.0);
        // Music audible in the silent gap, quieter under voice:
        // compare gap RMS of (mixed-voice) against voice-section RMS.
        let resid = |a: usize, b: usize| -> f64 {
            let mut sq = 0.0; let mut n = 0u64;
            for f in a..b { for c in 0..2 {
                let d = (mixed.samples[f * 2 + c] as f64
                    - voice.samples[f * 2 + c] as f64) / 32768.0;
                sq += d * d; n += 1;
            }}
            (sq / n as f64).sqrt()
        };
        let under_voice = resid(24000, 44000);
        let in_gap = resid(60000, 90000);
        assert!(in_gap > under_voice * 1.5,
            "gap {in_gap} vs under voice {under_voice}");
        // Invalid options and empty tracks refused.
        assert!(DuckOptions { duck_db: 99.0, ..opts }.validate().is_err());
        assert!(mix_music_under_voice(&PcmAudio::silence(48000, 2, 0.0), &music, &opts).is_err());
        // Loop + concat exactness.
        let looped = PcmAudio::tone(440.0, 1.0, 48000).loop_to_duration(2.5);
        assert!((looped.duration_secs() - 2.5).abs() < 0.001);
        let joined = PcmAudio::concat(&[bed.clone(), bed.clone()]);
        assert!((joined.duration_secs() - 8.0).abs() < 0.01);
    }

    #[test]
    fn wave13_thumbnail_score_prefers_real_frame() {
        let black = RgbImage::solid(64, 64, (0, 0, 0));
        let white = RgbImage::solid(64, 64, (255, 255, 255));
        let mut rich = RgbImage::gradient(64, 64, &["0b1e3a", "ffe600", "72195c"]);
        rich.fill_rect(10, 10, 20, 20, (255, 255, 255));
        rich.fill_rect(40, 40, 16, 16, (20, 200, 90));
        assert!(rich.thumbnail_score().score > black.thumbnail_score().score);
        assert!(rich.thumbnail_score().score > white.thumbnail_score().score);
        assert!(black.thumbnail_score().dark_fraction > 0.99);
        assert!(white.thumbnail_score().blown_fraction > 0.99);
    }
}
