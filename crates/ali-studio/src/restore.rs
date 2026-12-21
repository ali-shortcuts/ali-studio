//! Multi-round-2 Round E: audio restoration.
//!
//! Declip (`adeclip`), declick (`adeclick`), mains-hum removal
//! (highpass + `bandreject` at the fundamental and harmonics),
//! wind/rumble reduction (highpass + `afftdn`), broadband
//! denoise (`afftdn`) and dialogue-intelligibility EQ presets
//! (highpass + presence EQ + compressor + de-esser approx +
//! loudnorm target), composable as a `chain` in one ffmpeg
//! pass. No model weights: every step is a classic DSP filter
//! and is labelled as such.
//!
//! Before/after are measured in Rust from decoded PCM
//! (peak/RMS dBFS, clipped-sample %, a second-difference click
//! estimate, Goertzel energy at 50/60 Hz harmonics) plus
//! loudnorm integrated LUFS on the written file. The click
//! count is an estimate (impulse-like transients), not a
//! ground-truth click detector — labelled in the result.

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, DriverError>;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

const TIMEOUT: u64 = 1800;

// ------------------------------------------------------------------ request

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreRequest {
    /// declip | declick | hum | wind | denoise | dialogue |
    /// chain | analyze
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    /// Restored media output (not needed for analyze).
    #[serde(default)]
    pub output: String,
    /// hum: mains frequency 50 or 60 (0 = 50).
    #[serde(default)]
    pub hum_hz: f64,
    /// denoise/wind noise reduction dB (0 = default per action).
    #[serde(default)]
    pub nr_db: f64,
    /// dialogue preset: clarity | warm | podcast | broadcast.
    #[serde(default)]
    pub preset: String,
    /// chain steps, e.g. ["declip","declick","hum","dialogue:clarity"].
    #[serde(default)]
    pub steps: Vec<String>,
    /// Final loudnorm target LUFS (0 = only dialogue presets
    /// apply their own; negative value applies to any action).
    #[serde(default)]
    pub target_lufs: f64,
}

impl Default for RestoreRequest {
    fn default() -> Self {
        Self {
            action: "analyze".into(),
            source: None,
            output: String::new(),
            hum_hz: 0.0,
            nr_db: 0.0,
            preset: String::new(),
            steps: Vec::new(),
            target_lufs: 0.0,
        }
    }
}

// ------------------------------------------------------------------- result

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioStats {
    pub duration_ms: u64,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
    /// % of samples at/near full scale (|s| >= 32760/32768).
    pub clipped_pct: f64,
    /// Impulse-like transients per minute (second-difference
    /// estimate, labelled — not ground truth).
    pub clicks_per_min_est: f64,
    /// Goertzel level at 50 Hz fundamental+harmonics, dBFS-ish
    /// (relative to full-scale sine at that frequency).
    pub hum50_db: f64,
    pub hum60_db: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lufs: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RestoreResult {
    pub action: String,
    pub output: String,
    pub duration_ms: u64,
    pub verified: bool,
    pub steps_applied: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<AudioStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<AudioStats>,
    pub notes: Vec<String>,
}

// --------------------------------------------------------------- measurement

struct Goertzel {
    coeff: f64,
    s1: f64,
    s2: f64,
    n: u64,
}
impl Goertzel {
    fn new(freq: f64, sample_rate: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * freq / sample_rate;
        Self { coeff: 2.0 * w.cos(), s1: 0.0, s2: 0.0, n: 0 }
    }
    fn push(&mut self, x: f64) {
        let s = x + self.coeff * self.s1 - self.s2;
        self.s2 = self.s1;
        self.s1 = s;
        self.n += 1;
    }
    /// Amplitude estimate (full-scale sine at freq -> ~1.0).
    fn amplitude(&self) -> f64 {
        if self.n == 0 {
            return 0.0;
        }
        let power = self.s1 * self.s1 + self.s2 * self.s2 - self.coeff * self.s1 * self.s2;
        (2.0 * power.max(0.0).sqrt()) / self.n as f64
    }
}

fn dbfs(x: f64) -> f64 {
    if x <= 1e-12 {
        -120.0
    } else {
        20.0 * x.log10()
    }
}

/// Stream-decode mono 48 kHz s16 PCM and measure it in Rust.
pub fn measure_audio(source: &Path) -> Result<AudioStats> {
    let mut child = std::process::Command::new("ffmpeg")
        .args([
            "-v", "error",
            "-i", &source.to_string_lossy(),
            "-vn", "-ac", "1", "-ar", "48000",
            "-f", "s16le", "pipe:1",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| DriverError::MissingTool(format!("failed to spawn ffmpeg: {e}")))?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let freqs = [50.0, 100.0, 150.0, 200.0, 60.0, 120.0, 180.0, 240.0];
    let mut goertz: Vec<Goertzel> = freqs.iter().map(|f| Goertzel::new(*f, 48000.0)).collect();
    let (mut n, mut clipped, mut clicks) = (0u64, 0u64, 0u64);
    let (mut peak, mut sumsq) = (0f64, 0f64);
    let (mut prev1, mut prev2) = (0f64, 0f64);
    let mut last_click_at: i64 = -4800;
    let mut buf = [0u8; 65536];
    let mut carry: Option<u8> = None;
    loop {
        let read = stdout.read(&mut buf).map_err(|e| inp(format!("read decoded audio: {e}")))?;
        if read == 0 {
            break;
        }
        let mut bytes: Vec<u8> = Vec::with_capacity(read + 1);
        if let Some(c) = carry.take() {
            bytes.push(c);
        }
        bytes.extend_from_slice(&buf[..read]);
        if bytes.len() % 2 == 1 {
            carry = bytes.pop();
        }
        for pair in bytes.chunks_exact(2) {
            let s = i16::from_le_bytes([pair[0], pair[1]]) as f64 / 32768.0;
            n += 1;
            peak = peak.max(s.abs());
            sumsq += s * s;
            if s.abs() >= 32760.0 / 32768.0 {
                clipped += 1;
            }
            // Click estimate: sharp second-difference spike,
            // debounced 5 ms. Drums/plosives can count too —
            // labelled an estimate in the result notes.
            let d2 = (s - 2.0 * prev1 + prev2).abs();
            if d2 > 0.45 && (n as i64 - last_click_at) > 240 {
                clicks += 1;
                last_click_at = n as i64;
            }
            prev2 = prev1;
            prev1 = s;
            for g in goertz.iter_mut() {
                g.push(s);
            }
        }
    }
    let status = child.wait().map_err(|e| inp(format!("wait ffmpeg: {e}")))?;
    if n == 0 {
        return Err(DriverError::Unsupported(format!(
            "no audio stream decoded from {} — restoration needs audio",
            source.display()
        )));
    }
    if !status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg audio decode exit {}",
            status.code().unwrap_or(-1)
        )));
    }
    let dur_s = n as f64 / 48000.0;
    let hum = |idx: &[usize]| -> f64 {
        let e: f64 = idx.iter().map(|i| goertz[*i].amplitude().powi(2)).sum();
        dbfs(e.sqrt())
    };
    Ok(AudioStats {
        duration_ms: (dur_s * 1000.0).round() as u64,
        peak_dbfs: dbfs(peak),
        rms_dbfs: dbfs((sumsq / n as f64).sqrt()),
        clipped_pct: 100.0 * clipped as f64 / n as f64,
        clicks_per_min_est: if dur_s > 0.0 { clicks as f64 * 60.0 / dur_s } else { 0.0 },
        hum50_db: hum(&[0, 1, 2, 3]),
        hum60_db: hum(&[4, 5, 6, 7]),
        lufs: crate::color_audio::measure_lufs(source),
    })
}

// ------------------------------------------------------------------- filters

fn hum_hz(req: &RestoreRequest) -> Result<f64> {
    let hz = if req.hum_hz == 0.0 { 50.0 } else { req.hum_hz };
    if hz != 50.0 && hz != 60.0 {
        return Err(inp(format!("hum_hz {hz} (mains is 50 or 60)")));
    }
    Ok(hz)
}

fn dialogue_chain(preset: &str) -> Result<(Vec<String>, f64, &'static str)> {
    // (filters, loudnorm target LUFS, label)
    match preset {
        "" | "clarity" => Ok((
            vec![
                "highpass=f=80".into(),
                "equalizer=f=3000:width_type=o:width=1.2:g=4".into(),
                "equalizer=f=8000:width_type=o:width=1:g=2".into(),
                "equalizer=f=250:width_type=o:width=1:g=-2".into(),
                "deesser=i=0.4".into(),
                "acompressor=threshold=-18dB:ratio=3:attack=5:release=150:makeup=1.26".into(),
            ],
            -14.0,
            "clarity: 80Hz HP, +4dB@3kHz presence, +2dB@8kHz air, -2dB@250Hz mud, de-esser approx, 3:1 comp, loudnorm -14",
        )),
        "warm" => Ok((
            vec![
                "highpass=f=60".into(),
                "equalizer=f=150:width_type=o:width=1:g=2".into(),
                "equalizer=f=6000:width_type=o:width=1:g=-2".into(),
                "acompressor=threshold=-20dB:ratio=2.5:attack=10:release=200:makeup=1.26".into(),
            ],
            -14.0,
            "warm: 60Hz HP, +2dB@150Hz body, -2dB@6kHz soften, 2.5:1 comp, loudnorm -14",
        )),
        "podcast" => Ok((
            vec![
                "highpass=f=70".into(),
                "afftdn=nr=8:nf=-30".into(),
                "equalizer=f=3500:width_type=o:width=1.2:g=3".into(),
                "deesser=i=0.4".into(),
                "acompressor=threshold=-18dB:ratio=4:attack=5:release=120:makeup=1.41".into(),
            ],
            -16.0,
            "podcast: 70Hz HP, light FFT denoise, +3dB@3.5kHz, de-esser approx, 4:1 comp, loudnorm -16 (Apple Podcasts norm)",
        )),
        "broadcast" => Ok((
            vec![
                "highpass=f=60".into(),
                "equalizer=f=3000:width_type=o:width=1.2:g=2".into(),
                "acompressor=threshold=-20dB:ratio=2:attack=10:release=250:makeup=1.12".into(),
            ],
            -23.0,
            "broadcast: 60Hz HP, +2dB@3kHz, gentle 2:1 comp, loudnorm -23 (EBU R128)",
        )),
        other => Err(inp(format!(
            "unknown dialogue preset {other:?} (clarity|warm|podcast|broadcast)"
        ))),
    }
}

/// Filter list + notes for one step name. `dialogue` may carry
/// `:preset`. Returns (filters, loudnorm_target_or_0, note).
fn step_filters(step: &str, req: &RestoreRequest) -> Result<(Vec<String>, f64, String)> {
    let (name, arg) = match step.split_once(':') {
        Some((n, a)) => (n, a),
        None => (step, ""),
    };
    match name {
        // Prep-lane proof: adeclip defaults are a CPU trap on
        // heavily clipped audio (2 s hung); w=10:o=50 is fast
        // and reconstructs better but can overshoot >1, so limit.
        "declip" => Ok((vec!["adeclip=w=10:o=50".into(), "alimiter=limit=0.98".into()], 0.0,
            "adeclip w=10/o=50 interpolation of clipped peaks + limiter (classic DSP, not a model)".into())),
        "declick" => Ok((vec!["adeclick".into()], 0.0,
            "adeclick impulsive-noise removal".into())),
        "hum" => {
            let hz = hum_hz(req)?;
            let mut f = vec!["highpass=f=35".to_string()];
            for k in 1..=4 {
                f.push(format!("bandreject=f={}:width_type=q:w=25", hz * k as f64));
            }
            Ok((f, 0.0, format!("mains hum: 35Hz HP + bandreject at {hz}/{} /{} /{} Hz (Q=25)",
                hz * 2.0, hz * 3.0, hz * 4.0)))
        }
        "wind" => {
            let nr = if req.nr_db == 0.0 { 10.0 } else { req.nr_db };
            if !(0.0..=40.0).contains(&nr) {
                return Err(inp(format!("nr_db {nr} outside 0..=40")));
            }
            Ok((vec![
                "highpass=f=140".into(),
                "equalizer=f=200:width_type=o:width=1:g=-4".into(),
                format!("afftdn=nr={nr}:nf=-28"),
            ], 0.0, format!("wind/rumble: 140Hz HP (speech fundamentals below this are cut — labelled), -4dB@200Hz, FFT denoise nr={nr}")))
        }
        "denoise" => {
            let nr = if req.nr_db == 0.0 { 12.0 } else { req.nr_db };
            if !(0.0..=40.0).contains(&nr) {
                return Err(inp(format!("nr_db {nr} outside 0..=40")));
            }
            Ok((vec![format!("afftdn=nr={nr}:nf=-25")], 0.0,
                format!("broadband FFT denoise afftdn nr={nr} (can warble on music — labelled)")))
        }
        "dialogue" => {
            let preset = if arg.is_empty() { req.preset.as_str() } else { arg };
            let (f, target, label) = dialogue_chain(preset)?;
            Ok((f, target, label.into()))
        }
        other => Err(inp(format!(
            "unknown restore step {other:?} (declip|declick|hum|wind|denoise|dialogue[:preset])"
        ))),
    }
}

pub fn run_restore(req: &RestoreRequest) -> Result<RestoreResult> {
    let source = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| inp(format!("restore action {:?} needs source", req.action)))?;
    if !source.is_file() {
        return Err(inp(format!("source not found: {}", source.display())));
    }
    if req.target_lufs != 0.0 && !(-40.0..=-5.0).contains(&req.target_lufs) {
        return Err(inp(format!("target_lufs {} outside -40..=-5", req.target_lufs)));
    }
    let before = measure_audio(&source)?;

    if req.action == "analyze" {
        return Ok(RestoreResult {
            action: req.action.clone(),
            duration_ms: before.duration_ms,
            verified: true,
            before: Some(before),
            notes: vec![
                "measured in Rust from decoded PCM; clicks/min is a second-difference estimate (drums/plosives can count)".into(),
                "hum levels are Goertzel energy at 50/60Hz harmonics vs full-scale sine".into(),
            ],
            ..Default::default()
        });
    }

    let steps: Vec<String> = if req.action == "chain" {
        if req.steps.is_empty() {
            return Err(inp("chain action needs steps, e.g. [\"declip\",\"hum\",\"dialogue:clarity\"]"));
        }
        if req.steps.len() > 8 {
            return Err(inp(format!("chain has {} steps (max 8)", req.steps.len())));
        }
        req.steps.clone()
    } else {
        vec![req.action.clone()]
    };

    if req.output.trim().is_empty() {
        return Err(inp(format!("restore action {:?} needs output", req.action)));
    }
    let output = PathBuf::from(&req.output);
    check_input_output(&source, &output)?;

    let mut filters: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut loudnorm_target = 0.0f64;
    for step in &steps {
        let (f, target, note) = step_filters(step, req)?;
        filters.extend(f);
        if target != 0.0 {
            loudnorm_target = target;
        }
        notes.push(format!("{step}: {note}"));
    }
    if req.target_lufs != 0.0 {
        loudnorm_target = req.target_lufs;
    }
    if loudnorm_target != 0.0 {
        filters.push(format!("loudnorm=I={loudnorm_target}:TP=-1:LRA=11"));
        notes.push(format!("final loudnorm target {loudnorm_target} LUFS (single-pass; after-LUFS re-measured)"));
    }

    // Keep video when both source and output are video containers.
    let probe = crate::probe_sync(&source)
        .map_err(|e| DriverError::FfmpegError(format!("probe: {e}")))?;
    let ext = output
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let keep_video = probe.video_codec.is_some() && matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "webm");
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
    ];
    if keep_video {
        args.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a:0".into(),
                     "-c:v".into(), "copy".into()]);
    } else {
        args.push("-vn".into());
    }
    args.extend(["-af".into(), filters.join(",")]);
    match ext.as_str() {
        "mp3" => args.extend(["-c:a".into(), "libmp3lame".into(), "-b:a".into(), "192k".into()]),
        "wav" => args.extend(["-c:a".into(), "pcm_s16le".into()]),
        "flac" => args.extend(["-c:a".into(), "flac".into()]),
        "ogg" => args.extend(["-c:a".into(), "libvorbis".into(), "-q:a".into(), "5".into()]),
        "m4a" | "aac" => args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]),
        "mp4" | "mov" | "mkv" => args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]),
        "webm" => args.extend(["-c:a".into(), "libopus".into(), "-b:a".into(), "160k".into()]),
        other => {
            return Err(inp(format!(
                "restore output extension .{other} unsupported (mp3|wav|flac|ogg|m4a|mp4|mov|mkv|webm)"
            )))
        }
    }
    args.push(output.to_string_lossy().into_owned());
    let (code, _out, err) = run_with_timeout("ffmpeg", &args, None, TIMEOUT, None)?;
    if code != 0 {
        let tail: String = err.chars().rev().take(700).collect::<String>().chars().rev().collect();
        return Err(DriverError::FfmpegError(format!("ffmpeg restore exit {code}: {tail}")));
    }
    let after = measure_audio(&output)?;
    let verified = (after.duration_ms as i64 - before.duration_ms as i64).abs() <= 350;
    notes.push("before/after measured in Rust from decoded PCM; clicks/min is an estimate".into());
    if keep_video {
        notes.push("video stream copied, audio restored".into());
    }
    Ok(RestoreResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        duration_ms: after.duration_ms,
        verified,
        steps_applied: steps,
        before: Some(before),
        after: Some(after),
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goertzel_finds_sine() {
        let mut g = Goertzel::new(50.0, 48000.0);
        for i in 0..48000 {
            g.push((2.0 * std::f64::consts::PI * 50.0 * i as f64 / 48000.0).sin() * 0.5);
        }
        assert!((g.amplitude() - 0.5).abs() < 0.02, "amp {}", g.amplitude());
        let mut g2 = Goertzel::new(60.0, 48000.0);
        for i in 0..48000 {
            g2.push((2.0 * std::f64::consts::PI * 50.0 * i as f64 / 48000.0).sin() * 0.5);
        }
        assert!(g2.amplitude() < 0.05, "leakage {}", g2.amplitude());
    }

    #[test]
    fn step_filters_and_refusals() {
        let req = RestoreRequest::default();
        let (f, t, _) = step_filters("hum", &req).unwrap();
        assert_eq!(f.len(), 5);
        assert_eq!(t, 0.0);
        let (_, t, _) = step_filters("dialogue:podcast", &req).unwrap();
        assert_eq!(t, -16.0);
        assert!(step_filters("magic", &req).is_err());
        assert!(step_filters("dialogue:bogus", &req).is_err());
        let mut bad = RestoreRequest::default();
        bad.hum_hz = 55.0;
        assert!(step_filters("hum", &bad).is_err());
    }

    #[test]
    fn analyze_needs_source() {
        let e = run_restore(&RestoreRequest::default()).unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
    }
}
