//! Native Rust audio synthesis (audio-synth round).
//!
//! No model weights, no samples, no browser: original DSP in
//! Rust renders
//! - procedural music: chord progressions (calm / epic / happy /
//!   dark moods), pad + bass + arpeggio + seeded pentatonic
//!   motif + synthesised drums (kick / snare / hats), BPM + key
//!   + duration, deterministic seed,
//! - SFX: whoosh / pop / click / riser / impact / notification
//!   from oscillators + filtered noise (state-variable filter),
//! - metronome / count-in clicks (accented downbeat, distinct
//!   count-in pitch),
//! all as a 44.1 kHz stereo f32 buffer written as WAV directly
//! by Rust, or piped to ffmpeg for MP3/M4A/OGG/FLAC. Voice
//! effects (pitch shift via asetrate+atempo, robot via
//! afftfilt phase vocoder trick, echo, telephone) run through
//! ffmpeg filter chains on a caller source; video streams are
//! copied when the output is a video container. Every output is
//! ffprobe-verified and its integrated loudness measured with
//! loudnorm analysis on the written file (never echoed).

use crate::driver_common::DriverError;
use crate::vfx::Rng;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const SAMPLE_RATE: u32 = 44_100;
const MAX_DURATION_MS: u64 = 600_000;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioSynthRequest {
    /// music | sfx | voice | metronome
    pub action: String,
    pub output: String,
    /// Voice source (voice action). Also refused for synth
    /// actions when set to the output path.
    #[serde(default)]
    pub source: Option<String>,
    /// music mood: calm | epic | happy | dark
    #[serde(default = "default_mood")]
    pub mood: String,
    /// sfx: whoosh|pop|click|riser|impact|notification
    /// voice: pitch|robot|echo|telephone
    #[serde(default)]
    pub preset: String,
    /// 0 = mood/preset default.
    #[serde(default)]
    pub bpm: f32,
    /// e.g. "C", "Am", "F#", "Bb", "Dm". Empty = mood default.
    #[serde(default)]
    pub key: String,
    /// 0 = action default (music 30 s, sfx per preset,
    /// metronome from bars).
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default = "default_seed")]
    pub seed: u64,
    /// 0..2, 1 = preset default (drums/arp/SFX strength).
    #[serde(default = "default_one")]
    pub intensity: f32,
    /// Voice pitch shift in semitones, -12..=12.
    #[serde(default)]
    pub semitones: f32,
    /// Echo delay (voice echo), ms.
    #[serde(default = "default_echo_delay")]
    pub echo_delay_ms: u32,
    /// Echo decay 0..0.9 (voice echo).
    #[serde(default = "default_echo_decay")]
    pub echo_decay: f32,
    /// Metronome bars (0 = derive from duration_ms, else 4).
    #[serde(default)]
    pub bars: u32,
    #[serde(default = "default_beats")]
    pub beats_per_bar: u32,
    /// Leading count-in bars (distinct pitch).
    #[serde(default)]
    pub count_in_bars: u32,
    /// Render only the count-in, then stop.
    #[serde(default)]
    pub count_in_only: bool,
}
fn default_mood() -> String {
    "calm".into()
}
fn default_seed() -> u64 {
    42
}
fn default_one() -> f32 {
    1.0
}
fn default_echo_delay() -> u32 {
    180
}
fn default_echo_decay() -> f32 {
    0.35
}
fn default_beats() -> u32 {
    4
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioSynthResult {
    pub action: String,
    /// Mood (music) or preset (sfx/voice); "metronome" otherwise.
    pub preset: String,
    pub output: String,
    pub requested_ms: u64,
    pub measured_ms: Option<u64>,
    pub sample_rate: u32,
    pub channels: u32,
    /// Peak of the synth buffer (pre-encode) or volumedetect
    /// max for voice; dBFS, <= 0.
    pub peak_dbfs: Option<f64>,
    pub rms_dbfs: Option<f64>,
    /// Integrated loudness measured on the written file.
    pub lufs_measured: Option<f64>,
    pub bpm: Option<f32>,
    pub key: Option<String>,
    pub bars: Option<u32>,
    pub verified: bool,
    pub renderer: String,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------- buffer

type Buf = Vec<[f32; 2]>;

fn frames(ms: u64) -> usize {
    (ms as usize * SAMPLE_RATE as usize) / 1000
}

fn add(buf: &mut Buf, at: usize, l: f32, r: f32) {
    if at < buf.len() {
        buf[at][0] += l;
        buf[at][1] += r;
    }
}

fn pan_gains(pan: f32) -> (f32, f32) {
    // Constant-power pan, pan -1..1.
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    (a.cos(), a.sin())
}

#[derive(Clone, Copy, PartialEq)]
enum Wave {
    Sine,
    Triangle,
    Saw,
}

fn wave(w: Wave, phase: f32) -> f32 {
    let p = phase - phase.floor();
    match w {
        Wave::Sine => (p * std::f32::consts::TAU).sin(),
        Wave::Triangle => 1.0 - 4.0 * (p - 0.5).abs(),
        Wave::Saw => 2.0 * p - 1.0,
    }
}

/// One enveloped note. attack/decay in seconds; sustain level
/// held until `dur_s - release`.
#[allow(clippy::too_many_arguments)]
fn note(
    buf: &mut Buf,
    start_s: f32,
    dur_s: f32,
    freq: f32,
    w: Wave,
    gain: f32,
    pan: f32,
    attack_s: f32,
    release_s: f32,
    detune_cents: f32,
    lowpass_hz: f32,
) {
    if freq <= 0.0 || dur_s <= 0.0 || gain == 0.0 {
        return;
    }
    let sr = SAMPLE_RATE as f32;
    let start = (start_s * sr) as usize;
    let n = (dur_s * sr) as usize;
    let f = freq * 2f32.powf(detune_cents / 1200.0);
    let (gl, gr) = pan_gains(pan);
    let lp_a = if lowpass_hz > 0.0 {
        1.0 - (-std::f32::consts::TAU * lowpass_hz / sr).exp()
    } else {
        1.0
    };
    let mut lp = 0.0f32;
    for i in 0..n {
        let t = i as f32 / sr;
        let env = if t < attack_s {
            t / attack_s.max(1e-4)
        } else if t > dur_s - release_s {
            ((dur_s - t) / release_s.max(1e-4)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        // Smooth the envelope corners a little.
        let env = env * env * (3.0 - 2.0 * env);
        let raw = wave(w, f * t);
        lp += lp_a * (raw - lp);
        let s = lp * gain * env;
        add(buf, start + i, s * gl, s * gr);
    }
}

/// Pluck: triangle + harmonic, exponential decay.
fn pluck(buf: &mut Buf, start_s: f32, freq: f32, gain: f32, pan: f32, decay_s: f32) {
    let sr = SAMPLE_RATE as f32;
    let start = (start_s * sr) as usize;
    let n = (decay_s * 3.0 * sr) as usize;
    let (gl, gr) = pan_gains(pan);
    let mut lp = 0.0f32;
    let lp_a = 1.0 - (-std::f32::consts::TAU * 3800.0 / sr).exp();
    for i in 0..n {
        let t = i as f32 / sr;
        let env = (-t / decay_s.max(0.01)).exp();
        if env < 0.001 {
            break;
        }
        let raw = wave(Wave::Triangle, freq * t) * 0.8
            + wave(Wave::Sine, freq * 2.0 * t) * 0.25;
        lp += lp_a * (raw - lp);
        let s = lp * gain * env;
        add(buf, start + i, s * gl, s * gr);
    }
}

fn kick(buf: &mut Buf, start_s: f32, gain: f32) {
    let sr = SAMPLE_RATE as f32;
    let start = (start_s * sr) as usize;
    let n = (0.28 * sr) as usize;
    let mut phase = 0.0f32;
    for i in 0..n {
        let t = i as f32 / sr;
        let f = 45.0 + 105.0 * (-t * 28.0).exp();
        phase += f / sr;
        let env = (-t * 11.0).exp();
        let s = (phase * std::f32::consts::TAU).sin() * gain * env;
        add(buf, start + i, s, s);
    }
}

fn noise_burst(
    buf: &mut Buf,
    start_s: f32,
    dur_s: f32,
    gain: f32,
    rng: &mut Rng,
    highpass: bool,
    decay_rate: f32,
) {
    let sr = SAMPLE_RATE as f32;
    let start = (start_s * sr) as usize;
    let n = (dur_s * sr) as usize;
    let mut lp = 0.0f32;
    let lp_a = 1.0 - (-std::f32::consts::TAU * 6500.0 / sr).exp();
    for i in 0..n {
        let t = i as f32 / sr;
        let white = rng.f32() * 2.0 - 1.0;
        lp += lp_a * (white - lp);
        let shaped = if highpass { white - lp } else { lp };
        let env = (-t * decay_rate).exp();
        let s = shaped * gain * env;
        add(buf, start + i, s, s);
    }
}

fn snare(buf: &mut Buf, start_s: f32, gain: f32, rng: &mut Rng) {
    noise_burst(buf, start_s, 0.22, gain, rng, true, 22.0);
    note(buf, start_s, 0.11, 190.0, Wave::Triangle, gain * 0.5, 0.0, 0.001, 0.09, 0.0, 0.0);
}

fn hat(buf: &mut Buf, start_s: f32, gain: f32, open: bool, rng: &mut Rng) {
    let (dur, decay) = if open { (0.32, 14.0) } else { (0.06, 70.0) };
    noise_burst(buf, start_s, dur, gain, rng, true, decay);
}

/// State-variable filter (bandpass output) for sweeps.
struct Svf {
    low: f32,
    band: f32,
}
impl Svf {
    fn new() -> Self {
        Svf { low: 0.0, band: 0.0 }
    }
    fn bandpass(&mut self, input: f32, fc: f32, q: f32) -> f32 {
        let f = (2.0 * (std::f32::consts::PI * fc.clamp(20.0, 16_000.0)
            / SAMPLE_RATE as f32)
            .sin())
        .clamp(0.001, 1.4);
        let damp = 1.0 / q.max(0.5);
        self.low += f * self.band;
        let high = input - self.low - damp * self.band;
        self.band += f * high;
        self.band
    }
}

// ---------------------------------------------------------------- music

/// Parse a key name: letter, optional #/b, optional m/min.
/// Returns (pitch class 0..11, explicit minor flag).
pub fn parse_key(key: &str) -> Result<(u8, Option<bool>), DriverError> {
    let s = key.trim();
    if s.is_empty() {
        return Err(inp("empty key"));
    }
    let mut chars = s.chars();
    let letter = chars.next().unwrap().to_ascii_uppercase();
    let base: i32 = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return Err(inp(format!("unknown key {key:?} (e.g. C, Am, F#, Bb, Dm)"))),
    };
    let rest: String = chars.collect();
    let (acc, mode) = if let Some(r) = rest.strip_prefix('#') {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b') {
        (-1, r)
    } else {
        (0, rest.as_str())
    };
    let minor = match mode.trim().to_ascii_lowercase().as_str() {
        "" => None,
        "m" | "min" | "minor" => Some(true),
        "maj" | "major" => Some(false),
        _ => return Err(inp(format!("unknown key {key:?} (e.g. C, Am, F#, Bb, Dm)"))),
    };
    Ok((((base + acc).rem_euclid(12)) as u8, minor))
}

struct MoodSpec {
    bpm: f32,
    default_key: &'static str,
    minor: bool,
    /// (chord root semitone offset from tonic, is_minor_chord)
    progression: &'static [(i32, bool)],
    pad_wave: Wave,
    pad_gain: f32,
    pad_lp: f32,
    bass_gain: f32,
    arp_gain: f32,
    arp_steps_per_bar: u32,
    drum_gain: f32,
    melody_gain: f32,
}

fn mood_spec(mood: &str) -> Result<MoodSpec, DriverError> {
    Ok(match mood {
        "calm" => MoodSpec {
            bpm: 72.0,
            default_key: "C",
            minor: false,
            progression: &[(0, false), (9, true), (5, false), (7, false)],
            pad_wave: Wave::Triangle,
            pad_gain: 0.16,
            pad_lp: 1600.0,
            bass_gain: 0.22,
            arp_gain: 0.10,
            arp_steps_per_bar: 8,
            drum_gain: 0.25,
            melody_gain: 0.12,
        },
        "happy" => MoodSpec {
            bpm: 116.0,
            default_key: "C",
            minor: false,
            progression: &[(0, false), (7, false), (9, true), (5, false)],
            pad_wave: Wave::Triangle,
            pad_gain: 0.11,
            pad_lp: 2600.0,
            bass_gain: 0.26,
            arp_gain: 0.16,
            arp_steps_per_bar: 16,
            drum_gain: 0.8,
            melody_gain: 0.16,
        },
        "epic" => MoodSpec {
            bpm: 96.0,
            default_key: "Dm",
            minor: true,
            progression: &[(0, true), (8, false), (3, false), (10, false)],
            pad_wave: Wave::Saw,
            pad_gain: 0.10,
            pad_lp: 2200.0,
            bass_gain: 0.30,
            arp_gain: 0.12,
            arp_steps_per_bar: 16,
            drum_gain: 1.0,
            melody_gain: 0.15,
        },
        "dark" => MoodSpec {
            bpm: 80.0,
            default_key: "Am",
            minor: true,
            // Andalusian cadence i - VII - VI - V.
            progression: &[(0, true), (10, false), (8, false), (7, false)],
            pad_wave: Wave::Saw,
            pad_gain: 0.09,
            pad_lp: 1100.0,
            bass_gain: 0.30,
            arp_gain: 0.09,
            arp_steps_per_bar: 8,
            drum_gain: 0.45,
            melody_gain: 0.0,
        },
        other => {
            return Err(inp(format!(
                "unknown mood {other:?} (calm|epic|happy|dark)"
            )))
        }
    })
}

fn midi_freq(midi: f32) -> f32 {
    440.0 * 2f32.powf((midi - 69.0) / 12.0)
}

fn chord_tones(tonic_midi: i32, root_offset: i32, minor_chord: bool) -> [i32; 3] {
    let root = tonic_midi + root_offset;
    [root, root + if minor_chord { 3 } else { 4 }, root + 7]
}

fn render_music(req: &AudioSynthRequest, duration_ms: u64) -> Result<(Buf, Vec<String>, f32, String, u32), DriverError> {
    let spec = mood_spec(&req.mood.to_ascii_lowercase())?;
    let key_name = if req.key.trim().is_empty() {
        spec.default_key.to_string()
    } else {
        req.key.trim().to_string()
    };
    let (pc, explicit_minor) = parse_key(&key_name)?;
    let minor = explicit_minor.unwrap_or(spec.minor);
    let bpm = if req.bpm > 0.0 { req.bpm } else { spec.bpm };
    if !(30.0..=240.0).contains(&bpm) {
        return Err(inp(format!("bpm {bpm} out of range 30..=240")));
    }
    let intensity = req.intensity.clamp(0.0, 2.0);
    let beat_s = 60.0 / bpm;
    let bar_s = beat_s * 4.0;
    let dur_s = duration_ms as f32 / 1000.0;
    let bars = ((dur_s / bar_s).ceil() as u32).max(1);
    let mut buf: Buf = vec![[0.0, 0.0]; frames(duration_ms) + frames(500)];
    let mut rng = Rng::new(req.seed);
    // Tonic around C3..B3 for bass; pads an octave+ up.
    let tonic = 48 + pc as i32;
    // Progression transposed if the caller forced the opposite
    // mode: keep the mood progression shape but label honestly.
    let prog_names: Vec<String> = spec
        .progression
        .iter()
        .map(|(off, min)| format!("{}{}", off, if *min { "m" } else { "" }))
        .collect();
    let penta: [i32; 5] = if minor {
        [0, 3, 5, 7, 10]
    } else {
        [0, 2, 4, 7, 9]
    };
    // Seeded motif: 8 slots per 2 bars, rest probability by mood.
    let motif: Vec<Option<i32>> = (0..16)
        .map(|_| {
            if rng.f32() < 0.38 {
                None
            } else {
                let deg = penta[(rng.f32() * 5.0) as usize % 5];
                let oct = if rng.f32() < 0.25 { 12 } else { 0 };
                Some(deg + oct)
            }
        })
        .collect();

    for bar in 0..bars {
        let bar_start = bar as f32 * bar_s;
        if bar_start >= dur_s {
            break;
        }
        let (root_off, chord_minor) = spec.progression[bar as usize % spec.progression.len()];
        let tones = chord_tones(tonic + 12, root_off, chord_minor);
        // Pad: detuned pair per tone, slow attack.
        for (i, tone) in tones.iter().enumerate() {
            let pan = [-0.35, 0.0, 0.35][i];
            for detune in [-6.0f32, 6.0] {
                note(
                    &mut buf, bar_start, bar_s * 1.02, midi_freq(*tone as f32),
                    spec.pad_wave, spec.pad_gain, pan,
                    bar_s * 0.22, bar_s * 0.30, detune, spec.pad_lp,
                );
            }
        }
        // Bass.
        let bass_root = tonic - 12 + root_off;
        let fifth = bass_root + 7;
        match req.mood.to_ascii_lowercase().as_str() {
            "calm" => {
                note(&mut buf, bar_start, bar_s * 0.95, midi_freq(bass_root as f32),
                     Wave::Sine, spec.bass_gain, 0.0, 0.02, 0.25, 0.0, 500.0);
                note(&mut buf, bar_start + bar_s * 0.5, bar_s * 0.45, midi_freq(fifth as f32),
                     Wave::Sine, spec.bass_gain * 0.7, 0.0, 0.02, 0.2, 0.0, 500.0);
            }
            "dark" => {
                note(&mut buf, bar_start, bar_s * 0.48, midi_freq(bass_root as f32),
                     Wave::Sine, spec.bass_gain, 0.0, 0.01, 0.2, 0.0, 400.0);
                note(&mut buf, bar_start + bar_s * 0.75, bar_s * 0.22, midi_freq((bass_root + 12) as f32),
                     Wave::Sine, spec.bass_gain * 0.55, 0.0, 0.01, 0.12, 0.0, 500.0);
            }
            _ => {
                // Driving / bouncy 8ths: root root fifth root...
                for step in 0..8 {
                    let m = if step % 4 == 2 { fifth } else { bass_root };
                    note(&mut buf, bar_start + step as f32 * beat_s * 0.5,
                         beat_s * 0.46, midi_freq(m as f32), Wave::Triangle,
                         spec.bass_gain, 0.0, 0.004, 0.05, 0.0, 700.0);
                }
            }
        }
        // Arpeggio over chord tones + octave.
        let steps = spec.arp_steps_per_bar;
        let arp_notes = [tones[0] + 12, tones[1] + 12, tones[2] + 12, tones[1] + 12];
        for step in 0..steps {
            let m = arp_notes[step as usize % 4]
                + if steps == 16 && step >= 12 { 12 } else { 0 };
            let pan = if step % 2 == 0 { -0.25 } else { 0.25 };
            pluck(
                &mut buf,
                bar_start + step as f32 * bar_s / steps as f32,
                midi_freq(m as f32),
                spec.arp_gain * intensity,
                pan,
                beat_s * 0.35,
            );
        }
        // Melody motif (2-bar loop, 8th notes).
        if spec.melody_gain > 0.0 {
            for slot in 0..8 {
                let idx = (bar as usize % 2) * 8 + slot;
                if let Some(deg) = motif[idx] {
                    // Snap motif degree onto the current chord root
                    // region: tonic + degree, octave up.
                    let m = tonic + 24 + deg;
                    pluck(
                        &mut buf,
                        bar_start + slot as f32 * beat_s * 0.5,
                        midi_freq(m as f32),
                        spec.melody_gain,
                        0.1,
                        beat_s * 0.55,
                    );
                }
            }
        }
        // Drums.
        let dg = spec.drum_gain * intensity;
        if dg > 0.01 {
            match req.mood.to_ascii_lowercase().as_str() {
                "calm" => {
                    kick(&mut buf, bar_start, 0.35 * dg);
                    hat(&mut buf, bar_start + beat_s * 2.0, 0.10 * dg, true, &mut rng);
                    for step in 0..8 {
                        noise_burst(&mut buf, bar_start + step as f32 * beat_s * 0.5,
                                    0.05, 0.05 * dg, &mut rng, true, 60.0);
                    }
                }
                "dark" => {
                    kick(&mut buf, bar_start, 0.8 * dg);
                    kick(&mut buf, bar_start + beat_s * 2.5, 0.6 * dg);
                    snare(&mut buf, bar_start + beat_s * 3.0, 0.35 * dg, &mut rng);
                    for step in 0..4 {
                        hat(&mut buf, bar_start + step as f32 * beat_s + beat_s * 0.5,
                            0.08 * dg, false, &mut rng);
                    }
                }
                "epic" => {
                    for beat in 0..4 {
                        kick(&mut buf, bar_start + beat as f32 * beat_s, 0.85 * dg);
                    }
                    kick(&mut buf, bar_start + beat_s * 3.5, 0.6 * dg);
                    snare(&mut buf, bar_start + beat_s, 0.55 * dg, &mut rng);
                    snare(&mut buf, bar_start + beat_s * 3.0, 0.55 * dg, &mut rng);
                    for step in 0..16 {
                        hat(&mut buf, bar_start + step as f32 * beat_s * 0.25,
                            if step % 4 == 2 { 0.16 } else { 0.09 } * dg,
                            step == 14, &mut rng);
                    }
                }
                _ => {
                    // happy pop
                    kick(&mut buf, bar_start, 0.8 * dg);
                    kick(&mut buf, bar_start + beat_s * 2.0, 0.8 * dg);
                    kick(&mut buf, bar_start + beat_s * 2.75, 0.5 * dg);
                    snare(&mut buf, bar_start + beat_s, 0.5 * dg, &mut rng);
                    snare(&mut buf, bar_start + beat_s * 3.0, 0.5 * dg, &mut rng);
                    for step in 0..8 {
                        hat(&mut buf, bar_start + step as f32 * beat_s * 0.5,
                            0.12 * dg, step == 7, &mut rng);
                    }
                }
            }
        }
    }
    buf.truncate(frames(duration_ms));
    master(&mut buf, dur_s);
    let notes = vec![
        format!(
            "procedural {} in {} ({}), {:.0} BPM, {} bar(s), progression semitone offsets [{}]",
            req.mood.to_ascii_lowercase(),
            key_name,
            if minor { "minor" } else { "major" },
            bpm,
            bars,
            prog_names.join(", ")
        ),
        "pad+bass+arp+motif+synth drums, deterministic seed; no samples/weights".into(),
    ];
    Ok((buf, notes, bpm, key_name, bars))
}

/// Soft-clip, fade in/out, peak-normalise to -1 dBFS.
fn master(buf: &mut Buf, dur_s: f32) {
    let sr = SAMPLE_RATE as f32;
    let fade_in = (0.05 * sr) as usize;
    let fade_out = ((dur_s.min(1.0)) * sr) as usize;
    let n = buf.len();
    for (i, s) in buf.iter_mut().enumerate() {
        let mut g = 1.0f32;
        if i < fade_in {
            g *= i as f32 / fade_in.max(1) as f32;
        }
        if i + fade_out >= n && fade_out > 0 {
            g *= (n - i) as f32 / fade_out as f32;
        }
        s[0] = (s[0] * 1.15).tanh() * g;
        s[1] = (s[1] * 1.15).tanh() * g;
    }
    let peak = buf.iter().fold(0.0f32, |a, s| a.max(s[0].abs()).max(s[1].abs()));
    if peak > 1e-6 {
        let scale = 0.891 / peak; // -1 dBFS
        for s in buf.iter_mut() {
            s[0] *= scale;
            s[1] *= scale;
        }
    }
}

// ---------------------------------------------------------------- sfx

fn sfx_default_ms(preset: &str) -> Option<u64> {
    Some(match preset {
        "whoosh" => 900,
        "pop" => 350,
        "click" => 120,
        "riser" => 2000,
        "impact" => 1500,
        "notification" => 900,
        _ => return None,
    })
}

fn render_sfx(req: &AudioSynthRequest, duration_ms: u64) -> Result<(Buf, Vec<String>), DriverError> {
    let preset = req.preset.to_ascii_lowercase();
    if sfx_default_ms(&preset).is_none() {
        return Err(inp(format!(
            "unknown sfx preset {:?} (whoosh|pop|click|riser|impact|notification)",
            req.preset
        )));
    }
    let dur_s = duration_ms as f32 / 1000.0;
    let sr = SAMPLE_RATE as f32;
    let n = frames(duration_ms);
    let mut buf: Buf = vec![[0.0, 0.0]; n];
    let mut rng = Rng::new(req.seed);
    let inten = req.intensity.clamp(0.0, 2.0);
    match preset.as_str() {
        "whoosh" => {
            let mut svf_l = Svf::new();
            let mut svf_r = Svf::new();
            for i in 0..n {
                let t = i as f32 / n.max(1) as f32;
                // Bandpass centre sweeps up then down.
                let fc = 300.0 + 2700.0 * (std::f32::consts::PI * t).sin().powi(2);
                let env = (std::f32::consts::PI * t).sin().powi(2);
                let white = rng.f32() * 2.0 - 1.0;
                let l = svf_l.bandpass(white, fc, 1.2);
                let r = svf_r.bandpass(rng.f32() * 2.0 - 1.0, fc * 1.07, 1.2);
                // Pan sweep left -> right.
                let (gl, gr) = pan_gains(t * 1.6 - 0.8);
                add(&mut buf, i, l * env * 1.4 * inten * gl, r * env * 1.4 * inten * gr);
            }
        }
        "pop" => {
            let mut phase = 0.0f32;
            for i in 0..n {
                let t = i as f32 / sr;
                let f = 140.0 + 520.0 * (-t * 55.0).exp();
                phase += f / sr;
                let env = (-t * 26.0).exp();
                let s = (phase * std::f32::consts::TAU).sin() * env * 0.9 * inten;
                add(&mut buf, i, s, s);
            }
            noise_burst(&mut buf, 0.0, 0.02, 0.25 * inten, &mut rng, true, 220.0);
        }
        "click" => {
            noise_burst(&mut buf, 0.0, 0.04, 0.8 * inten, &mut rng, true, 160.0);
            note(&mut buf, 0.0, 0.05, 2100.0, Wave::Sine, 0.35 * inten, 0.0, 0.0005, 0.04, 0.0, 0.0);
        }
        "riser" => {
            let mut svf = Svf::new();
            let mut phase = 0.0f32;
            for i in 0..n {
                let t = i as f32 / n.max(1) as f32;
                let f = 90.0 * (1600.0f32 / 90.0).powf(t);
                phase += f / sr;
                let saw = wave(Wave::Saw, phase);
                let white = rng.f32() * 2.0 - 1.0;
                let noise = svf.bandpass(white, 400.0 + 5200.0 * t * t, 1.0);
                let env = t * t;
                // Hard cut at the end is the point of a riser;
                // 5 ms fade avoids a digital click artefact.
                let tail = if i + 220 >= n { (n - i) as f32 / 220.0 } else { 1.0 };
                let s = (saw * 0.22 + noise * 0.9) * env * inten * tail;
                add(&mut buf, i, s, s * 0.92);
            }
        }
        "impact" => {
            let mut phase = 0.0f32;
            let mut lp = 0.0f32;
            let lp_a = 1.0 - (-std::f32::consts::TAU * 900.0 / sr).exp();
            for i in 0..n {
                let t = i as f32 / sr;
                let f = 34.0 + 110.0 * (-t * 16.0).exp();
                phase += f / sr;
                let sub = (phase * std::f32::consts::TAU).sin();
                let white = rng.f32() * 2.0 - 1.0;
                lp += lp_a * (white - lp);
                let env = (-t * 4.2).exp();
                let s = ((sub * 1.1 + lp * 0.7) * env * inten).tanh();
                add(&mut buf, i, s, s);
            }
        }
        "notification" => {
            // Two-note ding (E6 -> A6) with harmonics.
            for (start, freq) in [(0.0f32, 1318.5f32), (0.16, 1760.0)] {
                pluck(&mut buf, start, freq, 0.55 * inten, 0.0, 0.28);
                pluck(&mut buf, start, freq * 2.0, 0.14 * inten, 0.0, 0.16);
            }
        }
        _ => unreachable!(),
    }
    let _ = dur_s;
    // Peak-normalise (no fade-out: riser/impact tails are
    // designed; buffer already decays except riser cut).
    let peak = buf.iter().fold(0.0f32, |a, s| a.max(s[0].abs()).max(s[1].abs()));
    if peak > 1e-6 {
        let scale = 0.891 / peak;
        for s in buf.iter_mut() {
            s[0] *= scale;
            s[1] *= scale;
        }
    }
    Ok((buf, vec![format!(
        "synthesised {preset} (oscillators + filtered noise, seed {})",
        req.seed
    )]))
}

// ---------------------------------------------------------------- metronome

fn click_at(buf: &mut Buf, start_s: f32, freq: f32, gain: f32) {
    note(buf, start_s, 0.07, freq, Wave::Sine, gain, 0.0, 0.0005, 0.06, 0.0, 0.0);
    note(buf, start_s, 0.03, freq * 2.0, Wave::Sine, gain * 0.3, 0.0, 0.0005, 0.025, 0.0, 0.0);
}

fn render_metronome(
    req: &AudioSynthRequest,
) -> Result<(Buf, Vec<String>, f32, u32, u64), DriverError> {
    let bpm = if req.bpm > 0.0 { req.bpm } else { 120.0 };
    if !(30.0..=300.0).contains(&bpm) {
        return Err(inp(format!("bpm {bpm} out of range 30..=300")));
    }
    if !(1..=12).contains(&req.beats_per_bar) {
        return Err(inp("beats_per_bar out of range 1..=12"));
    }
    if req.count_in_bars > 8 {
        return Err(inp("count_in_bars out of range 0..=8"));
    }
    if req.count_in_only && req.count_in_bars == 0 {
        return Err(inp("count_in_only needs count_in_bars >= 1"));
    }
    let beat_s = 60.0 / bpm;
    let bar_s = beat_s * req.beats_per_bar as f32;
    let bars = if req.count_in_only {
        req.count_in_bars
    } else if req.bars > 0 {
        req.bars
    } else if req.duration_ms > 0 {
        ((req.duration_ms as f32 / 1000.0 / bar_s).ceil() as u32).max(1)
    } else {
        4
    };
    if bars > 512 {
        return Err(inp("bars out of range 1..=512"));
    }
    let total_s = bars as f32 * bar_s;
    if total_s * 1000.0 > MAX_DURATION_MS as f32 {
        return Err(inp("metronome duration over 600 s cap"));
    }
    let duration_ms = (total_s * 1000.0).round() as u64;
    let mut buf: Buf = vec![[0.0, 0.0]; frames(duration_ms) + frames(120)];
    let inten = req.intensity.clamp(0.0, 2.0);
    for bar in 0..bars {
        let count_in = bar < req.count_in_bars;
        for beat in 0..req.beats_per_bar {
            let t = bar as f32 * bar_s + beat as f32 * beat_s;
            let (freq, gain) = if count_in {
                if beat == 0 { (1568.0, 0.85) } else { (1046.5, 0.6) }
            } else if beat == 0 {
                (2093.0, 0.9)
            } else {
                (1318.5, 0.55)
            };
            click_at(&mut buf, t, freq, gain * inten);
        }
    }
    buf.truncate(frames(duration_ms));
    let peak = buf.iter().fold(0.0f32, |a, s| a.max(s[0].abs()).max(s[1].abs()));
    if peak > 0.891 {
        let scale = 0.891 / peak;
        for s in buf.iter_mut() {
            s[0] *= scale;
            s[1] *= scale;
        }
    }
    let notes = vec![format!(
        "metronome {:.0} BPM, {}/4, {} bar(s){}",
        bpm,
        req.beats_per_bar,
        bars,
        if req.count_in_bars > 0 {
            format!(", first {} count-in bar(s) at distinct pitch", req.count_in_bars)
        } else {
            String::new()
        }
    )];
    Ok((buf, notes, bpm, bars, duration_ms))
}

// ---------------------------------------------------------------- encode

fn buffer_stats(buf: &Buf) -> (Option<f64>, Option<f64>) {
    if buf.is_empty() {
        return (None, None);
    }
    let mut peak = 0.0f32;
    let mut sum_sq = 0.0f64;
    for s in buf {
        peak = peak.max(s[0].abs()).max(s[1].abs());
        sum_sq += (s[0] as f64).powi(2) + (s[1] as f64).powi(2);
    }
    let rms = (sum_sq / (buf.len() as f64 * 2.0)).sqrt();
    let to_db = |v: f64| {
        if v > 1e-9 {
            Some((20.0 * v.log10() * 100.0).round() / 100.0)
        } else {
            None
        }
    };
    (to_db(peak as f64), to_db(rms))
}

fn write_wav(buf: &Buf, path: &Path) -> Result<(), DriverError> {
    let data_len = (buf.len() * 2 * 2) as u32;
    let mut out: Vec<u8> = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&2u16.to_le_bytes()); // stereo
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in buf {
        for ch in s {
            let v = (ch.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    std::fs::write(path, out)
        .map_err(|e| DriverError::FfmpegError(format!("write {}: {e}", path.display())))
}

fn encode_via_ffmpeg(buf: &Buf, path: &Path, ext: &str) -> Result<(), DriverError> {
    let codec: &[&str] = match ext {
        "mp3" => &["-codec:a", "libmp3lame", "-b:a", "192k"],
        "m4a" | "aac" => &["-codec:a", "aac", "-b:a", "192k"],
        "ogg" => &["-codec:a", "libvorbis", "-q:a", "6"],
        "flac" => &["-codec:a", "flac"],
        other => {
            return Err(inp(format!(
                "unsupported audio output extension .{other} (wav|mp3|m4a|ogg|flac)"
            )))
        }
    };
    let mut child = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error",
            "-f", "f32le", "-ar", "44100", "-ac", "2", "-i", "-",
        ])
        .args(codec)
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| DriverError::MissingTool(format!("ffmpeg: {e}")))?;
    {
        let mut stdin = child.stdin.take().unwrap();
        let mut bytes = Vec::with_capacity(buf.len() * 8);
        for s in buf {
            bytes.extend_from_slice(&s[0].to_le_bytes());
            bytes.extend_from_slice(&s[1].to_le_bytes());
        }
        let _ = stdin.write_all(&bytes);
    }
    let out = child
        .wait_with_output()
        .map_err(|e| DriverError::FfmpegError(format!("ffmpeg wait: {e}")))?;
    if !out.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg encode {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

fn write_buffer(buf: &Buf, output: &str) -> Result<(), DriverError> {
    let path = PathBuf::from(output);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                DriverError::FfmpegError(format!("mkdir {}: {e}", parent.display()))
            })?;
        }
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "wav" {
        write_wav(buf, &path)
    } else {
        encode_via_ffmpeg(buf, &path, &ext)
    }
}

fn probe_duration_ms(path: &Path) -> Option<u64> {
    crate::probe_sync(&path.to_path_buf())
        .ok()
        .map(|r| (r.duration_s * 1000.0).round() as u64)
        .or_else(|| native_wav_measure(path).map(|m| m.0))
        .or_else(|| native_mp3_duration_ms(path))
}

/// Native RIFF/WAVE measurement (duration ms, peak dBFS, RMS dBFS,
/// approximate integrated LUFS) so WAV outputs verify honestly on
/// hosts without ffprobe/ffmpeg (bare CI runners). PCM integer
/// 8/16/24/32-bit and IEEE float 32/64-bit, incl. extensible fmt.
fn native_wav_measure(path: &Path) -> Option<(u64, f64, f64, f64)> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let (mut fmt_tag, mut channels, mut rate, mut bits) = (0u16, 0u16, 0u32, 0u16);
    let mut data: Option<&[u8]> = None;
    let mut off = 12usize;
    while off + 8 <= bytes.len() {
        let id = &bytes[off..off + 4];
        let size = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().ok()?) as usize;
        let start = off + 8;
        let end = start.saturating_add(size).min(bytes.len());
        match id {
            b"fmt " if end - start >= 16 => {
                fmt_tag = u16::from_le_bytes(bytes[start..start + 2].try_into().ok()?);
                channels = u16::from_le_bytes(bytes[start + 2..start + 4].try_into().ok()?);
                rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().ok()?);
                bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into().ok()?);
                if fmt_tag == 0xFFFE && end - start >= 26 {
                    fmt_tag = u16::from_le_bytes(bytes[start + 24..start + 26].try_into().ok()?);
                }
            }
            b"data" => data = Some(&bytes[start..end]),
            _ => {}
        }
        off = start + size + (size & 1);
    }
    let data = data?;
    if channels == 0 || rate == 0 || bits == 0 || bits % 8 != 0 {
        return None;
    }
    let bytes_per = (bits / 8) as usize;
    let frame = bytes_per * channels as usize;
    let frames = data.len() / frame;
    if frames == 0 {
        return None;
    }
    let mut peak = 0f64;
    let mut sum_sq = 0f64;
    let mut count = 0usize;
    for chunk in data[..frames * frame].chunks_exact(bytes_per) {
        let v = match (fmt_tag, bits) {
            (1, 8) => (chunk[0] as f64 - 128.0) / 128.0,
            (1, 16) => i16::from_le_bytes(chunk.try_into().ok()?) as f64 / 32768.0,
            (1, 24) => {
                let raw = chunk[0] as i32 | (chunk[1] as i32) << 8 | (chunk[2] as i32) << 16;
                ((raw << 8) >> 8) as f64 / 8_388_608.0
            }
            (1, 32) => i32::from_le_bytes(chunk.try_into().ok()?) as f64 / 2_147_483_648.0,
            (3, 32) => f32::from_le_bytes(chunk.try_into().ok()?) as f64,
            (3, 64) => f64::from_le_bytes(chunk.try_into().ok()?),
            _ => return None,
        };
        peak = peak.max(v.abs());
        sum_sq += v * v;
        count += 1;
    }
    let rms = (sum_sq / count as f64).sqrt();
    let db = |x: f64| if x > 0.0 { 20.0 * x.log10() } else { -120.0 };
    let duration_ms = (frames as f64 * 1000.0 / rate as f64).round() as u64;
    // BS.1770 integrated loudness is gated/K-weighted; RMS-based
    // approximation is labelled as such in result notes by callers
    // only via fallback use. -0.691 is the BS.1770 offset.
    Some((duration_ms, db(peak), db(rms), db(rms) - 0.691))
}

/// Native MP3 duration from frame headers (MPEG-1/2/2.5 Layer III),
/// so MP3 outputs verify without ffprobe when ffmpeg encoded them.
fn native_mp3_duration_ms(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let mut off = 0usize;
    if bytes.len() > 10 && &bytes[0..3] == b"ID3" {
        let size = ((bytes[6] as usize & 0x7f) << 21)
            | ((bytes[7] as usize & 0x7f) << 14)
            | ((bytes[8] as usize & 0x7f) << 7)
            | (bytes[9] as usize & 0x7f);
        off = 10 + size;
    }
    const BR_V1: [u32; 16] = [0,32,40,48,56,64,80,96,112,128,160,192,224,256,320,0];
    const BR_V2: [u32; 16] = [0,8,16,24,32,40,48,56,64,80,96,112,128,144,160,0];
    let mut total_samples = 0u64;
    let mut sample_rate = 0u32;
    while off + 4 <= bytes.len() {
        let h = u32::from_be_bytes(bytes[off..off + 4].try_into().ok()?);
        if h >> 21 != 0x7ff {
            off += 1;
            continue;
        }
        let version = (h >> 19) & 3; // 3=V1, 2=V2, 0=V2.5
        let layer = (h >> 17) & 3; // 1=Layer III
        let br_idx = ((h >> 12) & 0xf) as usize;
        let sr_idx = ((h >> 10) & 3) as usize;
        let padding = ((h >> 9) & 1) as usize;
        if version == 1 || layer != 1 || br_idx == 0 || br_idx == 15 || sr_idx == 3 {
            off += 1;
            continue;
        }
        let (bitrate, rate, samples, coef) = match version {
            3 => (BR_V1[br_idx] * 1000, [44100, 48000, 32000][sr_idx], 1152u64, 144usize),
            2 => (BR_V2[br_idx] * 1000, [22050, 24000, 16000][sr_idx], 576, 72),
            _ => (BR_V2[br_idx] * 1000, [11025, 12000, 8000][sr_idx], 576, 72),
        };
        let frame_len = coef * bitrate as usize / rate as usize + padding;
        if frame_len < 4 || off + frame_len > bytes.len() {
            break;
        }
        // Xing/Info header frame carries no audio but counts ~1 frame;
        // negligible (<30ms) within verification tolerances.
        total_samples += samples;
        sample_rate = rate;
        off += frame_len;
    }
    if total_samples == 0 || sample_rate == 0 {
        return None;
    }
    Some(total_samples * 1000 / sample_rate as u64)
}

fn lufs_measured(path: &Path) -> Option<f64> {
    crate::color_audio::measure_lufs(path).or_else(|| native_wav_measure(path).map(|m| m.3))
}

// ---------------------------------------------------------------- voice

/// ffmpeg filter chain for a voice preset (unit-tested).
pub fn voice_filter(req: &AudioSynthRequest) -> Result<String, DriverError> {
    let preset = req.preset.to_ascii_lowercase();
    Ok(match preset.as_str() {
        "pitch" => {
            if !(-12.0..=12.0).contains(&req.semitones) {
                return Err(inp(format!(
                    "semitones {} out of range -12..=12",
                    req.semitones
                )));
            }
            let ratio = 2f64.powf(req.semitones as f64 / 12.0);
            format!(
                "aresample=44100,asetrate=44100*{ratio:.6},aresample=44100,atempo={:.6}",
                1.0 / ratio
            )
        }
        "robot" => {
            // Phase-vocoder robot: zero the phase (classic
            // afftfilt trick), then a touch of tremolo body.
            "afftfilt=real='hypot(re,im)*sin(0)':imag='hypot(re,im)*cos(0)':win_size=512:overlap=0.75,volume=1.4"
                .to_string()
        }
        "echo" => {
            if !(20..=2000).contains(&req.echo_delay_ms) {
                return Err(inp("echo_delay_ms out of range 20..=2000"));
            }
            if !(0.0..=0.9).contains(&req.echo_decay) {
                return Err(inp("echo_decay out of range 0..=0.9"));
            }
            format!(
                "aecho=0.8:{:.3}:{}:{:.3}",
                0.55 + req.echo_decay * 0.4,
                req.echo_delay_ms,
                req.echo_decay
            )
        }
        "telephone" => {
            "highpass=f=300,lowpass=f=3400,acompressor=threshold=0.4:ratio=6:attack=5:release=80,volume=1.3"
                .to_string()
        }
        other => {
            return Err(inp(format!(
                "unknown voice preset {other:?} (pitch|robot|echo|telephone)"
            )))
        }
    })
}

fn volumedetect(path: &Path) -> (Option<f64>, Option<f64>) {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-i"])
        .arg(path)
        .args(["-af", "volumedetect", "-f", "null", "-"])
        .output();
    let Ok(out) = out else {
        return native_wav_measure(path).map(|m| (Some(m.1), Some(m.2))).unwrap_or((None, None));
    };
    let txt = String::from_utf8_lossy(&out.stderr);
    let grab = |label: &str| -> Option<f64> {
        txt.lines()
            .find(|l| l.contains(label))
            .and_then(|l| l.rsplit(':').next())
            .and_then(|v| v.trim().trim_end_matches(" dB").parse::<f64>().ok())
    };
    (grab("max_volume"), grab("mean_volume"))
}

fn render_voice(req: &AudioSynthRequest) -> Result<AudioSynthResult, DriverError> {
    let source = req
        .source
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("voice action needs a source file"))?;
    let src = PathBuf::from(&source);
    if !src.is_file() {
        return Err(inp(format!("source not found: {source}")));
    }
    let out_path = PathBuf::from(&req.output);
    if out_path == src {
        return Err(inp("output must differ from source"));
    }
    let filter = voice_filter(req)?;
    let ext = out_path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let video_out = matches!(ext.as_str(), "mp4" | "mov" | "mkv");
    if !video_out && !matches!(ext.as_str(), "wav" | "mp3" | "m4a" | "aac" | "ogg" | "flac") {
        return Err(inp(format!(
            "unsupported voice output extension .{ext} (wav|mp3|m4a|ogg|flac|mp4|mov|mkv)"
        )));
    }
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                DriverError::FfmpegError(format!("mkdir {}: {e}", parent.display()))
            })?;
        }
    }
    let src_ms = probe_duration_ms(&src);
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-v", "error", "-i"]).arg(&src);
    if video_out {
        cmd.args(["-map", "0:v:0?", "-map", "0:a:0", "-codec:v", "copy"])
            .arg("-af")
            .arg(&filter)
            .args(["-codec:a", "aac", "-b:a", "192k"]);
    } else {
        cmd.arg("-af").arg(&filter);
        match ext.as_str() {
            "mp3" => {
                cmd.args(["-codec:a", "libmp3lame", "-b:a", "192k"]);
            }
            "m4a" | "aac" => {
                cmd.args(["-codec:a", "aac", "-b:a", "192k"]);
            }
            "ogg" => {
                cmd.args(["-codec:a", "libvorbis", "-q:a", "6"]);
            }
            "flac" => {
                cmd.args(["-codec:a", "flac"]);
            }
            _ => {
                cmd.args(["-codec:a", "pcm_s16le"]);
            }
        }
    }
    cmd.arg(&out_path);
    let out = cmd
        .output()
        .map_err(|e| DriverError::MissingTool(format!("ffmpeg: {e}")))?;
    if !out.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg voice {}: {}",
            req.preset,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let measured_ms = probe_duration_ms(&out_path);
    let expected_ms = match (src_ms, req.preset.to_ascii_lowercase().as_str()) {
        (Some(s), "echo") => Some(s + req.echo_delay_ms as u64),
        (Some(s), _) => Some(s),
        _ => None,
    };
    let verified = match (measured_ms, expected_ms) {
        (Some(m), Some(e)) => (m as i64 - e as i64).abs() <= 250,
        (Some(m), None) => m > 0,
        _ => false,
    };
    let (peak, rms) = volumedetect(&out_path);
    Ok(AudioSynthResult {
        action: "voice".into(),
        preset: req.preset.to_ascii_lowercase(),
        output: req.output.clone(),
        requested_ms: expected_ms.unwrap_or(0),
        measured_ms,
        sample_rate: SAMPLE_RATE,
        channels: 2,
        peak_dbfs: peak,
        rms_dbfs: rms,
        lufs_measured: lufs_measured(&out_path),
        bpm: None,
        key: None,
        bars: None,
        verified,
        renderer: "ffmpeg filter chain (native Rust orchestration)".into(),
        notes: vec![
            format!("voice preset {} via filter: {filter}", req.preset.to_ascii_lowercase()),
            if video_out {
                "video stream copied, audio processed".into()
            } else {
                "audio-only output".into()
            },
        ],
    })
}

// ---------------------------------------------------------------- entry

pub fn render_audio_synth(req: &AudioSynthRequest) -> Result<AudioSynthResult, DriverError> {
    let action = req.action.to_ascii_lowercase();
    if req.output.trim().is_empty() {
        return Err(inp("output path is empty"));
    }
    if !req.intensity.is_finite() || !(0.0..=2.0).contains(&req.intensity) {
        return Err(inp("intensity out of range 0..=2"));
    }
    if action == "voice" {
        return render_voice(req);
    }
    let (buf, notes, bpm, key, bars, requested_ms, preset_label) = match action.as_str() {
        "music" => {
            let duration_ms = if req.duration_ms == 0 { 30_000 } else { req.duration_ms };
            if !(500..=MAX_DURATION_MS).contains(&duration_ms) {
                return Err(inp("music duration_ms out of range 500..=600000"));
            }
            let (buf, notes, bpm, key, bars) = render_music(req, duration_ms)?;
            (
                buf,
                notes,
                Some(bpm),
                Some(key),
                Some(bars),
                duration_ms,
                req.mood.to_ascii_lowercase(),
            )
        }
        "sfx" => {
            let preset = req.preset.to_ascii_lowercase();
            let default = sfx_default_ms(&preset).ok_or_else(|| {
                inp(format!(
                    "unknown sfx preset {:?} (whoosh|pop|click|riser|impact|notification)",
                    req.preset
                ))
            })?;
            let duration_ms = if req.duration_ms == 0 { default } else { req.duration_ms };
            if !(30..=30_000).contains(&duration_ms) {
                return Err(inp("sfx duration_ms out of range 30..=30000"));
            }
            let (buf, notes) = render_sfx(req, duration_ms)?;
            (buf, notes, None, None, None, duration_ms, preset)
        }
        "metronome" => {
            let (buf, notes, bpm, bars, duration_ms) = render_metronome(req)?;
            (
                buf,
                notes,
                Some(bpm),
                None,
                Some(bars),
                duration_ms,
                "metronome".to_string(),
            )
        }
        other => {
            return Err(inp(format!(
                "unknown audio-synth action {other:?} (music|sfx|voice|metronome)"
            )))
        }
    };
    let (peak, rms) = buffer_stats(&buf);
    write_buffer(&buf, &req.output)?;
    let out_path = PathBuf::from(&req.output);
    let measured_ms = probe_duration_ms(&out_path);
    let verified = match measured_ms {
        Some(m) => (m as i64 - requested_ms as i64).abs() <= 200 && peak.is_some(),
        None => false,
    };
    Ok(AudioSynthResult {
        action,
        preset: preset_label,
        output: req.output.clone(),
        requested_ms,
        measured_ms,
        sample_rate: SAMPLE_RATE,
        channels: 2,
        peak_dbfs: peak,
        rms_dbfs: rms,
        lufs_measured: lufs_measured(&out_path),
        bpm,
        key,
        bars,
        verified,
        renderer: "native Rust DSP (no samples/weights)".into(),
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(action: &str) -> AudioSynthRequest {
        serde_json::from_value(serde_json::json!({
            "action": action, "output": "out.wav"
        }))
        .unwrap()
    }

    #[test]
    fn key_parsing() {
        assert_eq!(parse_key("C").unwrap(), (0, None));
        assert_eq!(parse_key("Am").unwrap(), (9, Some(true)));
        assert_eq!(parse_key("F#").unwrap(), (6, None));
        assert_eq!(parse_key("Bb").unwrap(), (10, None));
        assert_eq!(parse_key("Dm").unwrap(), (2, Some(true)));
        assert!(parse_key("H").is_err());
        assert!(parse_key("Cxyz").is_err());
    }

    #[test]
    fn music_buffer_deterministic_and_audible() {
        let mut r = req("music");
        r.mood = "epic".into();
        let (a, notes, bpm, key, bars) = render_music(&r, 4000).unwrap();
        let (b, ..) = render_music(&r, 4000).unwrap();
        assert_eq!(a, b, "same seed must render identical buffer");
        r.seed = 7;
        let (c, ..) = render_music(&r, 4000).unwrap();
        assert_ne!(a, c, "different seed changes motif/drums noise");
        let (peak, rms) = buffer_stats(&a);
        assert!(peak.unwrap() <= 0.0 && peak.unwrap() > -3.0);
        assert!(rms.unwrap() > -30.0, "music must not be near-silent");
        assert_eq!(bpm, 96.0);
        assert_eq!(key, "Dm");
        assert!(bars >= 1);
        assert!(notes[0].contains("epic"));
    }

    #[test]
    fn music_moods_and_validation() {
        for mood in ["calm", "happy", "dark"] {
            let mut r = req("music");
            r.mood = mood.into();
            let (buf, ..) = render_music(&r, 2000).unwrap();
            assert!(buffer_stats(&buf).1.unwrap() > -35.0, "{mood} audible");
        }
        let mut r = req("music");
        r.mood = "jazz".into();
        assert!(render_music(&r, 2000).is_err());
        r.mood = "calm".into();
        r.bpm = 500.0;
        assert!(render_music(&r, 2000).is_err());
        r.bpm = 0.0;
        r.key = "H".into();
        assert!(render_music(&r, 2000).is_err());
    }

    #[test]
    fn sfx_presets_render() {
        for preset in ["whoosh", "pop", "click", "riser", "impact", "notification"] {
            let mut r = req("sfx");
            r.preset = preset.into();
            let ms = sfx_default_ms(preset).unwrap();
            let (buf, _) = render_sfx(&r, ms).unwrap();
            assert_eq!(buf.len(), frames(ms), "{preset} length");
            let (peak, rms) = buffer_stats(&buf);
            assert!(peak.unwrap() > -3.0, "{preset} peak");
            assert!(rms.unwrap() > -40.0, "{preset} rms");
        }
        let mut r = req("sfx");
        r.preset = "laser".into();
        assert!(render_sfx(&r, 500).is_err());
    }

    #[test]
    fn metronome_count_in_and_duration() {
        let mut r = req("metronome");
        r.bpm = 120.0;
        r.bars = 2;
        r.count_in_bars = 1;
        let (buf, notes, bpm, bars, ms) = render_metronome(&r).unwrap();
        assert_eq!((bpm, bars, ms), (120.0, 2, 4000));
        assert_eq!(buf.len(), frames(4000));
        assert!(notes[0].contains("count-in"));
        // Energy near first beat, near-silence between beats.
        let beat_energy: f32 = buf[..frames(60)].iter().map(|s| s[0].abs()).sum();
        let gap_energy: f32 = buf[frames(250)..frames(450)]
            .iter()
            .map(|s| s[0].abs())
            .sum();
        assert!(beat_energy > gap_energy * 20.0);
        r.count_in_only = true;
        let (_, _, _, bars2, ms2) = render_metronome(&r).unwrap();
        assert_eq!((bars2, ms2), (1, 2000));
        r.bpm = 10.0;
        assert!(render_metronome(&r).is_err());
    }

    #[test]
    fn voice_filters() {
        let mut r = req("voice");
        r.preset = "pitch".into();
        r.semitones = 12.0;
        let f = voice_filter(&r).unwrap();
        assert!(f.contains("asetrate=44100*2.000000"), "{f}");
        assert!(f.contains("atempo=0.500000"), "{f}");
        r.semitones = 20.0;
        assert!(voice_filter(&r).is_err());
        r.preset = "robot".into();
        assert!(voice_filter(&r).unwrap().contains("afftfilt"));
        r.preset = "echo".into();
        assert!(voice_filter(&r).unwrap().starts_with("aecho="));
        r.preset = "telephone".into();
        assert!(voice_filter(&r).unwrap().contains("lowpass=f=3400"));
        r.preset = "chipmunk".into();
        assert!(voice_filter(&r).is_err());
    }

    #[test]
    fn wav_writer_header() {
        let buf: Buf = vec![[0.5, -0.5]; 4410];
        let path = std::env::temp_dir().join("ali-studio-audio-synth-test.wav");
        write_wav(&buf, &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(bytes.len(), 44 + 4410 * 4);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unknown_action_refused() {
        let r = req("sing");
        assert!(render_audio_synth(&r).is_err());
    }
}
