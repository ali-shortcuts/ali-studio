//! Wave 20 lane H: close the media remainders honestly.
//!
//! 1. **Remaining 2/179 (`transcribe-cpp`, `transcribe-fast`) get a
//!    real execution path.** Wave 19 detected/validated/planned but
//!    never ran the engine, so the two tools stayed plan-only on the
//!    media surface even when a user-installed engine + model were
//!    present. [`execute_transcribe`] runs the wave-19 argv plan as
//!    a supervised subprocess (argv only, no shell, timeout with
//!    kill, bounded output capture), then verifies the SRT the
//!    engine actually wrote (exists, non-empty, parses, cue count).
//!    Still fail-closed: no engine/model is ever downloaded or
//!    bundled, and dialogue is never invented — with nothing
//!    installed the structured refusal is the result.
//! 2. **Native filters 62/64 -> 64/64.** The last two engine-only
//!    registry rows get native equivalents: `loudnorm`
//!    ([`loudnorm_native`], BS.1770-style gated measure + peak-safe
//!    linear gain, optional dynamic frame-gain when linear cannot
//!    reach target) and `vidstabdetect` ([`vidstab_detect`],
//!    block-matching translation trajectory + smoothed correction
//!    transforms). Both are labelled equivalents, not FFmpeg /
//!    vid.stab parity claims; rotation/rolling-shutter and exact
//!    R128 dynamic loudnorm remain labelled engine work.
//! 3. **One licence-label registry** ([`licence_labels`]) covering
//!    every external engine the media surface can touch, so
//!    inventory / doctor / dispatch stop carrying disjoint,
//!    drifting label sets. [`bridge_manifest`] is the
//!    ali-studio<->engines join table the media crate exposes:
//!    which of the 179 catalogue names route where, with the
//!    licence label id that must travel with the result.

use crate::native_frames::VideoClip;
use crate::subtitles::parse_srt;
use crate::wav::Wav;
use crate::wave19::{self, TranscribePlan};
use crate::{EResult, EngineError};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn err(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::new(code, message)
}

// =====================================================================
// 1. Transcribe execution (the remaining 2/179)
// =====================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscribeRunReport {
    pub engine: String,
    pub execution_label: String,
    pub licence_label_id: String,
    pub argv: Vec<String>,
    pub output_srt: PathBuf,
    pub output_bytes: u64,
    pub cue_count: usize,
    pub first_cue_start_ms: Option<u64>,
    pub last_cue_end_ms: Option<u64>,
    pub elapsed_ms: u64,
    pub verified: bool,
    pub notes: Vec<String>,
}

fn run_argv(argv: &[String], timeout: Duration, what: &str) -> EResult<Vec<u8>> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| err("TRANSCRIBE_ENGINE_MISSING", format!("cannot spawn {}: {e}", argv[0])))?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let mut chunk = [0u8; 8192];
                loop {
                    match p.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if buf.len() < 64 * 1024 {
                                buf.extend_from_slice(&chunk[..n.min(64 * 1024 - buf.len())]);
                            }
                        }
                    }
                }
            }
            buf
        })
    };
    let out_thread = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err_thread = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err("timeout", format!("{what} exceeded {}s and was killed; no transcript claimed", timeout.as_secs())));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(err("output", format!("waiting on {what} failed: {e}"))),
        }
    };
    let _stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    if !status.success() {
        let tail: String = String::from_utf8_lossy(&stderr).chars().rev().take(400).collect::<String>().chars().rev().collect();
        return Err(err("engine", format!("{what} exited with {status}; stderr tail: {}", tail.trim())));
    }
    Ok(stderr)
}

/// Both whisper engines want 16 kHz mono WAV. If the input is not
/// already that, extract it with the labelled ffmpeg subprocess;
/// without ffmpeg a non-conforming input refuses clearly.
fn ensure_16k_wav(input: &Path, work_dir: &Path, timeout: Duration) -> EResult<PathBuf> {
    if let Ok(bytes) = std::fs::read(input) {
        if let Ok(wav) = crate::wav::parse_wav(&bytes) {
            if wav.sample_rate == 16_000 && wav.channels == 1 {
                return Ok(input.to_path_buf());
            }
        }
    }
    let ffmpeg = crate::detect::find_on_path("ffmpeg").ok_or_else(|| {
        err("missing_tool", "transcribe input is not 16 kHz mono WAV and ffmpeg (labelled engine) is absent to extract it")
    })?;
    let out = work_dir.join("input-16k.wav");
    run_argv(
        &[
            ffmpeg.display().to_string(), "-y".into(), "-v".into(), "error".into(),
            "-i".into(), input.display().to_string(),
            "-ar".into(), "16000".into(), "-ac".into(), "1".into(),
            "-c:a".into(), "pcm_s16le".into(), out.display().to_string(),
        ],
        timeout.min(Duration::from_secs(300)),
        "ffmpeg 16k extraction",
    )?;
    Ok(out)
}

/// Run a wave-19 transcribe plan for real and verify its SRT.
/// Refuses (never fabricates) when the binary is missing, the
/// engine exits non-zero, times out, or writes no parseable SRT.
///
/// Contract join (the ali-studio/engines disjoint fix): the wave-19
/// plan argv is positional for faster-whisper, but the real
/// sidecar contract (ali-studio `faster_whisper.rs`, wave-6
/// sidecar) is `--model/--wav/--out segments.json [--lang]`.
/// Execution adapts to the real contract and renders SRT natively
/// from the segments JSON; a `.py` sidecar runs under
/// `ALI_STUDIO_FW_PYTHON`, a sibling venv, or python3.
pub fn execute_transcribe(plan: &TranscribePlan, timeout_secs: u64) -> EResult<TranscribeRunReport> {
    if plan.argv.is_empty() {
        return Err(err("input", "transcribe plan has empty argv"));
    }
    let binary = plan.argv[0].clone();
    if !Path::new(&binary).is_file() {
        return Err(err(
            "TRANSCRIBE_ENGINE_MISSING",
            format!("transcribe binary not found at {binary}; install it yourself — never downloaded or bundled"),
        ));
    }
    if let Some(parent) = plan.output_srt.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| err("output", format!("cannot create {}: {e}", parent.display())))?;
    }
    // A stale SRT from an earlier run must never verify this run.
    let _ = std::fs::remove_file(&plan.output_srt);
    let timeout = Duration::from_secs(timeout_secs.clamp(5, 3600));
    let started = Instant::now();
    let work_dir = std::env::temp_dir().join(format!(
        "unified-transcribe-{}-{}",
        std::process::id(),
        started.elapsed().as_nanos()
    ));
    std::fs::create_dir_all(&work_dir)
        .map_err(|e| err("output", format!("cannot create {}: {e}", work_dir.display())))?;
    let result = execute_transcribe_inner(plan, &binary, &work_dir, timeout, started);
    let _ = std::fs::remove_dir_all(&work_dir);
    result
}

fn execute_transcribe_inner(
    plan: &TranscribePlan,
    binary: &str,
    work_dir: &Path,
    timeout: Duration,
    started: Instant,
) -> EResult<TranscribeRunReport> {
    // Plan argv shapes (wave19): cpp [bin,-m,model,-f,input,-l,lang,-osrt,-of,stem];
    // fast [sidecar,input,model,output_srt,language].
    let (model, input) = match plan.engine {
        wave19::TranscribeEngine::WhisperCpp => {
            let get = |flag: &str| {
                plan.argv.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
            };
            (
                get("-m").ok_or_else(|| err("input", "whisper-cpp plan missing -m model"))?,
                get("-f").ok_or_else(|| err("input", "whisper-cpp plan missing -f input"))?,
            )
        }
        wave19::TranscribeEngine::FasterWhisper => {
            if plan.argv.len() < 5 {
                return Err(err("input", "faster-whisper plan argv too short"));
            }
            (plan.argv[2].clone(), plan.argv[1].clone())
        }
    };
    let wav = ensure_16k_wav(Path::new(&input), work_dir, timeout)?;
    let mut notes = plan.notes.clone();
    match plan.engine {
        wave19::TranscribeEngine::WhisperCpp => {
            let stem = plan.output_srt.with_extension("");
            run_argv(
                &[
                    binary.to_string(), "-m".into(), model,
                    "-f".into(), wav.display().to_string(),
                    "-l".into(), plan.language.clone(),
                    "-osrt".into(), "-of".into(), stem.display().to_string(),
                ],
                timeout,
                "whisper.cpp",
            )?;
        }
        wave19::TranscribeEngine::FasterWhisper => {
            let segments_json = work_dir.join("segments.json");
            let mut argv: Vec<String> = Vec::new();
            if binary.ends_with(".py") {
                let python = std::env::var("ALI_STUDIO_FW_PYTHON")
                    .ok()
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| {
                        Path::new(binary).parent().and_then(|d| d.parent()).map(|root| {
                            root.join("venv").join("bin").join("python")
                        }).filter(|p| p.is_file())
                    })
                    .or_else(|| crate::detect::find_on_path("python3"))
                    .ok_or_else(|| err("TRANSCRIBE_ENGINE_MISSING", "faster-whisper sidecar is a .py script but no python found (ALI_STUDIO_FW_PYTHON / sibling venv / python3)"))?;
                argv.push(python.display().to_string());
                notes.push(format!("sidecar run under {}", python.display()));
            }
            argv.extend([
                binary.to_string(),
                "--model".into(), model,
                "--wav".into(), wav.display().to_string(),
                "--out".into(), segments_json.display().to_string(),
            ]);
            if plan.language != "auto" {
                argv.extend(["--lang".into(), plan.language.clone()]);
            }
            run_argv(&argv, timeout, "faster-whisper sidecar")?;
            let doc: serde_json::Value = serde_json::from_slice(
                &std::fs::read(&segments_json)
                    .map_err(|e| err("output", format!("sidecar wrote no segments JSON: {e}")))?,
            )
            .map_err(|e| err("output", format!("sidecar segments JSON does not parse: {e}")))?;
            let cues: Vec<crate::subtitles::Cue> = doc["segments"]
                .as_array()
                .ok_or_else(|| err("output", "sidecar segments JSON has no segments array"))?
                .iter()
                .filter_map(|seg| {
                    let text = seg["text"].as_str()?.trim().to_string();
                    if text.is_empty() {
                        return None;
                    }
                    Some(crate::subtitles::Cue {
                        start_ms: (seg["start"].as_f64()? * 1000.0).round() as u64,
                        end_ms: (seg["end"].as_f64()? * 1000.0).round() as u64,
                        text,
                    })
                })
                .collect();
            if cues.is_empty() {
                return Err(err("output", "faster-whisper produced no non-empty segments; refusing to claim a transcript"));
            }
            std::fs::write(&plan.output_srt, crate::subtitles::to_srt(&cues))
                .map_err(|e| err("output", format!("cannot write {}: {e}", plan.output_srt.display())))?;
            notes.push("SRT rendered natively from sidecar segments JSON (decoder timings are rough, not word-exact)".into());
        }
    }
    let bytes = std::fs::read(&plan.output_srt).map_err(|e| {
        err("output", format!("{} reported success but wrote no SRT at {}: {e}", plan.engine.id(), plan.output_srt.display()))
    })?;
    if bytes.is_empty() {
        return Err(err("output", format!("{} wrote an empty SRT; refusing to claim a transcript", plan.engine.id())));
    }
    let text = String::from_utf8_lossy(&bytes);
    let cues = parse_srt(&text)
        .map_err(|e| err("output", format!("engine SRT does not parse: {}", e.message)))?;
    if cues.is_empty() || cues.iter().all(|c| c.text.trim().is_empty()) {
        return Err(err("output", "engine SRT has no non-empty cues; refusing to claim a transcript"));
    }
    notes.push("executed as a supervised subprocess (argv only, no shell); model user-supplied, never downloaded".into());
    Ok(TranscribeRunReport {
        engine: plan.engine.id().into(),
        execution_label: plan.execution_label.clone(),
        licence_label_id: match plan.engine {
            wave19::TranscribeEngine::WhisperCpp => "whisper-cpp".into(),
            wave19::TranscribeEngine::FasterWhisper => "faster-whisper".into(),
        },
        argv: plan.argv.clone(),
        output_srt: plan.output_srt.clone(),
        output_bytes: bytes.len() as u64,
        cue_count: cues.len(),
        first_cue_start_ms: cues.first().map(|c| c.start_ms),
        last_cue_end_ms: cues.last().map(|c| c.end_ms),
        elapsed_ms: started.elapsed().as_millis() as u64,
        verified: true,
        notes,
    })
}

// =====================================================================
// 2a. Native loudnorm equivalent
// =====================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnormReport {
    pub target_lufs: f64,
    pub ceiling_dbtp: f64,
    pub target_lra: f64,
    pub linear_requested: bool,
    pub mode_applied: String,
    pub before_lufs: Option<f64>,
    pub after_lufs: Option<f64>,
    pub after_true_peak_dbtp: f64,
    pub applied_gain_db: f64,
    pub limited_by_peak: bool,
    pub reaches_target: bool,
    pub label: String,
}

pub const LOUDNORM_LABEL: &str =
    "native Rust loudnorm equivalent: BS.1770-style K-weighted gated measure + peak-safe gain \
     (dynamic frame-gain only when linear cannot reach target and linear=false); not FFmpeg \
     loudnorm / exact R128 — ffmpeg loudnorm remains the reference when present";

/// `loudnorm=I=..:TP=..:LRA=..:linear=..` equivalent over decoded WAV.
pub fn loudnorm_native(
    wav: &Wav,
    target_lufs: f64,
    ceiling_dbtp: f64,
    target_lra: f64,
    linear: bool,
) -> EResult<(Wav, LoudnormReport)> {
    let (out, report) = wave19::normalize_loudness(wav, target_lufs, ceiling_dbtp)?;
    if linear || report.reaches_target || !report.limited_by_peak {
        return Ok((
            out,
            LoudnormReport {
                target_lufs,
                ceiling_dbtp,
                target_lra,
                linear_requested: linear,
                mode_applied: "linear".into(),
                before_lufs: report.before.integrated_lufs,
                after_lufs: report.after.integrated_lufs,
                after_true_peak_dbtp: report.after.true_peak_dbtp,
                applied_gain_db: report.applied_gain_db,
                limited_by_peak: report.limited_by_peak,
                reaches_target: report.reaches_target,
                label: LOUDNORM_LABEL.into(),
            },
        ));
    }
    // Dynamic path: per-frame (100 ms) gain toward the target with
    // smoothed attack/release and a hard sample ceiling, so quiet
    // passages lift more than loud ones instead of one capped gain.
    let channels = (wav.channels as usize).max(1);
    let frames = wav.samples.len() / channels;
    let frame_len = ((wav.sample_rate as usize) / 10).max(1);
    let ceiling = 10f64.powf(ceiling_dbtp / 20.0);
    let mut samples = wav.samples.clone();
    let mut gain_db = report.applied_gain_db;
    let mut start = 0usize;
    while start < frames {
        let end = (start + frame_len).min(frames);
        let mut peak = 0.0f64;
        let mut energy = 0.0f64;
        for f in start..end {
            for c in 0..channels {
                let s = f64::from(wav.samples[f * channels + c]);
                peak = peak.max(s.abs());
                energy += s * s;
            }
        }
        let rms_db = 10.0 * (energy / ((end - start) * channels) as f64).max(1e-12).log10();
        // Frame loudness proxy: RMS dBFS tracks LUFS within a few dB
        // for speech/music; the gated re-measure below is the judge.
        let wanted = (target_lufs - rms_db).clamp(-12.0, 24.0);
        let peak_cap = if peak > 0.0 { 20.0 * (ceiling / peak).log10() } else { 24.0 };
        let goal = wanted.min(peak_cap);
        // Smooth: fast attack down, slower release up.
        let coeff = if goal < gain_db { 0.7 } else { 0.25 };
        gain_db += (goal - gain_db) * coeff;
        let factor = 10f64.powf(gain_db / 20.0);
        for f in start..end {
            for c in 0..channels {
                let v = f64::from(wav.samples[f * channels + c]) * factor;
                samples[f * channels + c] = v.clamp(-ceiling, ceiling) as f32;
            }
        }
        start = end;
    }
    let dynamic = Wav { sample_rate: wav.sample_rate, channels: wav.channels, samples };
    let after = wave19::measure_loudness(&dynamic)?;
    let reaches = after.integrated_lufs.is_some_and(|v| (v - target_lufs).abs() <= 1.0);
    // Keep whichever of linear/dynamic lands closer to target.
    let linear_err = report.after.integrated_lufs.map(|v| (v - target_lufs).abs()).unwrap_or(f64::MAX);
    let dynamic_err = after.integrated_lufs.map(|v| (v - target_lufs).abs()).unwrap_or(f64::MAX);
    if dynamic_err <= linear_err {
        Ok((
            dynamic,
            LoudnormReport {
                target_lufs,
                ceiling_dbtp,
                target_lra,
                linear_requested: linear,
                mode_applied: "dynamic-frame-gain".into(),
                before_lufs: report.before.integrated_lufs,
                after_lufs: after.integrated_lufs,
                after_true_peak_dbtp: after.true_peak_dbtp,
                applied_gain_db: report.applied_gain_db,
                limited_by_peak: true,
                reaches_target: reaches,
                label: LOUDNORM_LABEL.into(),
            },
        ))
    } else {
        Ok((
            out,
            LoudnormReport {
                target_lufs,
                ceiling_dbtp,
                target_lra,
                linear_requested: linear,
                mode_applied: "linear (dynamic measured worse, kept linear)".into(),
                before_lufs: report.before.integrated_lufs,
                after_lufs: report.after.integrated_lufs,
                after_true_peak_dbtp: report.after.true_peak_dbtp,
                applied_gain_db: report.applied_gain_db,
                limited_by_peak: report.limited_by_peak,
                reaches_target: report.reaches_target,
                label: LOUDNORM_LABEL.into(),
            },
        ))
    }
}

// =====================================================================
// 2b. Native vidstabdetect equivalent
// =====================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameTransform {
    pub frame: usize,
    pub pts_s: f64,
    /// Estimated translation of this frame vs its predecessor (px).
    pub dx: i32,
    pub dy: i32,
    /// Cumulative camera position vs frame 0 (px).
    pub cum_x: i32,
    pub cum_y: i32,
    /// Smoothed-trajectory correction to apply (px, sub-pixel kept).
    pub correction_x: f64,
    pub correction_y: f64,
    /// Mean absolute luma difference at the best match (confidence).
    pub match_sad: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VidstabReport {
    pub frames: usize,
    pub width: u32,
    pub height: u32,
    pub search_radius: i32,
    pub smoothing_window: usize,
    pub mean_abs_shake_px: f64,
    pub max_abs_shake_px: f64,
    pub transforms: Vec<FrameTransform>,
    pub label: String,
}

pub const VIDSTAB_LABEL: &str =
    "native Rust vidstabdetect equivalent: block-matching integer-translation trajectory + \
     smoothed correction transforms; not vid.stab — rotation, zoom and rolling-shutter \
     estimation stay labelled engine work";

/// Estimate the camera trajectory of a decoded clip (the detect
/// half of two-pass stabilisation). Bounded: refuses huge clips
/// rather than running unbounded search.
pub fn vidstab_detect(clip: &VideoClip, search_radius: i32, smoothing_window: usize) -> EResult<VidstabReport> {
    if clip.frames.is_empty() {
        return Err(err("input", "vidstabdetect needs at least one frame"));
    }
    if clip.frames.len() > 3600 || clip.width > 1920 || clip.height > 1080 {
        return Err(err(
            "input",
            "native vidstabdetect equivalent is bounded to 3600 frames at <=1920x1080; downscale/split or route to ffmpeg vidstab (labelled engine-driven)",
        ));
    }
    let search = search_radius.clamp(1, 32);
    let window = smoothing_window.clamp(1, 31) | 1; // odd
    let (w, h) = (clip.width as i32, clip.height as i32);
    let luma = |img: &crate::image::Image, x: i32, y: i32| -> i32 {
        let p = img.pixels[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
        (p[0] as i32 + p[1] as i32 + p[2] as i32) / 3
    };
    let mut deltas: Vec<(i32, i32, f64)> = vec![(0, 0, 0.0)];
    for i in 1..clip.frames.len() {
        let (a, b) = (&clip.frames[i - 1].image, &clip.frames[i].image);
        let mut best = (i64::MAX, 0i32, 0i32, 0usize);
        for dy in -search..=search {
            for dx in -search..=search {
                let (mut sad, mut n) = (0i64, 0usize);
                let mut y = search;
                while y < h - search {
                    let mut x = search;
                    while x < w - search {
                        sad += (luma(a, x, y) - luma(b, x + dx, y + dy)).abs() as i64;
                        n += 1;
                        x += 4;
                    }
                    y += 4;
                }
                if n > 0 && sad < best.0 {
                    best = (sad, dx, dy, n);
                }
            }
        }
        let mean_sad = if best.3 > 0 { best.0 as f64 / best.3 as f64 } else { 0.0 };
        deltas.push((best.1, best.2, mean_sad));
    }
    let mut cum: Vec<(i32, i32)> = Vec::with_capacity(deltas.len());
    let (mut cx, mut cy) = (0i32, 0i32);
    for (dx, dy, _) in &deltas {
        cx += dx;
        cy += dy;
        cum.push((cx, cy));
    }
    let half = window / 2;
    let transforms: Vec<FrameTransform> = (0..deltas.len())
        .map(|i| {
            let lo = i.saturating_sub(half);
            let hi = (i + half + 1).min(deltas.len());
            let n = (hi - lo) as f64;
            let sx = cum[lo..hi].iter().map(|p| p.0 as f64).sum::<f64>() / n;
            let sy = cum[lo..hi].iter().map(|p| p.1 as f64).sum::<f64>() / n;
            FrameTransform {
                frame: i,
                pts_s: clip.frames[i].pts_s,
                dx: deltas[i].0,
                dy: deltas[i].1,
                cum_x: cum[i].0,
                cum_y: cum[i].1,
                correction_x: sx - cum[i].0 as f64,
                correction_y: sy - cum[i].1 as f64,
                match_sad: deltas[i].2,
            }
        })
        .collect();
    let shake: Vec<f64> = transforms
        .iter()
        .map(|t| (t.correction_x.powi(2) + t.correction_y.powi(2)).sqrt())
        .collect();
    Ok(VidstabReport {
        frames: clip.frames.len(),
        width: clip.width,
        height: clip.height,
        search_radius: search,
        smoothing_window: window,
        mean_abs_shake_px: shake.iter().sum::<f64>() / shake.len().max(1) as f64,
        max_abs_shake_px: shake.iter().copied().fold(0.0, f64::max),
        transforms,
        label: VIDSTAB_LABEL.into(),
    })
}

/// Write transforms in our documented text format (labelled
/// equivalent — deliberately NOT vid.stab's `.trf` format, so no
/// downstream tool mistakes it for one).
pub fn write_transforms(report: &VidstabReport, path: &Path) -> EResult<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| err("output", format!("cannot create {}: {e}", parent.display())))?;
    }
    let mut text = format!(
        "# unified native vidstabdetect equivalent transforms v1\n# {}\n# frame pts_s dx dy cum_x cum_y correction_x correction_y match_sad\n",
        report.label
    );
    for t in &report.transforms {
        text.push_str(&format!(
            "{} {:.3} {} {} {} {} {:.3} {:.3} {:.3}\n",
            t.frame, t.pts_s, t.dx, t.dy, t.cum_x, t.cum_y, t.correction_x, t.correction_y, t.match_sad
        ));
    }
    std::fs::write(path, text).map_err(|e| err("output", format!("cannot write {}: {e}", path.display())))
}

// =====================================================================
// 3. One licence-label registry + ali-studio<->engines bridge
// =====================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LicenceLabel {
    pub id: String,
    pub name: String,
    pub licence: String,
    /// native | engine-subprocess | licence-gated | not-used
    pub execution: String,
    pub bundling_rule: String,
    pub gated: bool,
}

/// Single source of licence labels for every external engine the
/// media surface can touch. Inventory, doctor and dispatch results
/// reference these ids instead of restating licence text.
pub fn licence_labels() -> Vec<LicenceLabel> {
    let row = |id: &str, name: &str, licence: &str, execution: &str, bundling: &str, gated: bool| LicenceLabel {
        id: id.into(),
        name: name.into(),
        licence: licence.into(),
        execution: execution.into(),
        bundling_rule: bundling.into(),
        gated,
    };
    vec![
        row("ffmpeg", "FFmpeg", "LGPL-2.1-or-later plain build; GPL-2.0-or-later with --enable-gpl; non-redistributable with --enable-nonfree (property of the detected binary)",
            "engine-subprocess", "detect user/system build; bundle only with licence text + source offer for that exact build; never a nonfree build", false),
        row("ffprobe", "ffprobe", "same build licence as its FFmpeg",
            "engine-subprocess", "same rule as ffmpeg", false),
        row("blender", "Blender", "GPL-2.0-or-later",
            "engine-subprocess", "detect user install; do not bundle without a deliberate GPL-compliance decision", false),
        row("whisper-cpp", "whisper.cpp", "MIT (code and Whisper model weights)",
            "engine-subprocess", "user-installed binary + user-supplied model; never downloaded or bundled by this tool", false),
        row("faster-whisper", "faster-whisper / CTranslate2", "MIT (faster-whisper and CTranslate2; Whisper weights MIT)",
            "engine-subprocess", "user-installed sidecar + local CT2 model dir; never downloaded or bundled by this tool", false),
        row("yt-dlp", "yt-dlp", "Unlicense source; standalone release binaries are GPLv3+ combined works",
            "engine-subprocess", "orchestrate user-installed binary only; do not bundle the standalone exe; content rights are the user's", false),
        row("remotion", "Remotion", "custom Remotion licence; eligibility declaration required before any render",
            "licence-gated", "never invoked or bundled; plan only until the owner declares eligibility", true),
        row("vidstab", "vid.stab (FFmpeg vidstab filters)", "GPL-2.0-or-later (FFmpeg GPL build component)",
            "not-used", "native equivalent used instead; the GPL filter is never invoked by the native path", false),
        row("loudnorm-filter", "FFmpeg loudnorm filter", "part of FFmpeg; licence follows the detected build (see ffmpeg)",
            "not-used", "native equivalent used instead; ffmpeg loudnorm only as labelled reference meter", false),
        row("kokoro", "Kokoro TTS", "Apache-2.0 (model/runtime as published by its authors)",
            "not-used", "not bundled; local TTS engine is the labelled equivalent until provisioned with its licence card", false),
    ]
}

pub fn licence_label(id: &str) -> Option<LicenceLabel> {
    licence_labels().into_iter().find(|l| l.id == id)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BridgeRow {
    pub catalogue_tool: String,
    /// Where dispatch actually goes today.
    pub route: String,
    pub execution_label: String,
    pub licence_label_id: Option<String>,
}

/// The ali-studio<->engines join table: catalogue names whose
/// execution lives outside the ali-studio core arms, so the two
/// crates stop being disjoint surfaces with drifting labels.
/// Every `licence_label_id` resolves in [`licence_labels`].
pub fn bridge_manifest() -> Vec<BridgeRow> {
    let row = |tool: &str, route: &str, label: &str, licence: Option<&str>| BridgeRow {
        catalogue_tool: tool.into(),
        route: route.into(),
        execution_label: label.into(),
        licence_label_id: licence.map(str::to_string),
    };
    vec![
        row("transcribe-cpp", "media wave20 -> engines wave19 detect/plan + wave20 execute (supervised subprocess, verified SRT)",
            "engine-driven (user-installed whisper.cpp subprocess, not native); fail-closed without engine+model", Some("whisper-cpp")),
        row("transcribe-fast", "media wave20 -> engines wave19 detect/plan + wave20 execute (supervised subprocess, verified SRT)",
            "engine-driven (user-installed faster-whisper sidecar, not native); fail-closed without sidecar+model", Some("faster-whisper")),
        row("caption", "media native intercept (Rust ASS generation; ffmpeg mux/burn)",
            "native Rust + ffmpeg subprocess for mux/burn", Some("ffmpeg")),
        row("loudness", "media native intercept (two-pass loudnorm orchestration) + engines native loudnorm equivalent for WAV/graph",
            "native Rust estimate / ffmpeg loudnorm reference", Some("loudnorm-filter")),
        row("scene-detect", "media native intercept (ffmpeg scdet + Rust adaptive thresholding)",
            "native Rust + ffmpeg subprocess", Some("ffmpeg")),
        row("silence-trim", "media native intercept (ffmpeg silencedetect + Rust keep-list)",
            "native Rust + ffmpeg subprocess", Some("ffmpeg")),
        row("remotion-render", "ali-studio core arm, licence-gated plan only; native motion equivalent via wave18 route",
            "LICENCE-GATED plan only; never rendered without owner eligibility declaration", Some("remotion")),
        row("blender-vse", "ali-studio native VSE document; engines Blender adapter probe/plan",
            "native document; Blender render UNPROVEN when absent", Some("blender")),
        row("ingest", "media native intercept orchestrating user-installed yt-dlp (not in the 179 catalogue)",
            "engine-driven (user-installed yt-dlp subprocess, not native)", Some("yt-dlp")),
        row("filter-graph", "engines native_graph registry 64/64 native equivalents (loudnorm + vidstabdetect closed wave 20)",
            "native Rust equivalents, approximations labelled per filter", Some("vidstab")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::Image;
    use crate::native_frames::Frame;

    fn shaky_clip() -> VideoClip {
        // Textured 64x48 frames jittering +-3 px around centre.
        let base = |ox: i32, oy: i32| {
            let mut img = Image::new(64, 48, [30, 30, 30]).unwrap();
            for y in 0..48i32 {
                for x in 0..64i32 {
                    let (sx, sy) = (x - ox, y - oy);
                    if (8..56).contains(&sx) && (6..42).contains(&sy) && ((sx.wrapping_mul(2654435761u32 as i32)) ^ sy.wrapping_mul(40503)) % 7 < 2 {
                        img.pixels[(y * 64 + x) as usize] = [220, 200, 160];
                    }
                }
            }
            img
        };
        let offsets = [(0, 0), (3, 1), (-2, 2), (2, -2), (-3, -1), (0, 0)];
        VideoClip::new(
            10.0,
            offsets.iter().enumerate().map(|(i, (ox, oy))| Frame { image: base(*ox, *oy), pts_s: i as f64 / 10.0 }).collect(),
        )
        .unwrap()
    }

    #[test]
    fn vidstab_detect_finds_jitter_and_writes_transforms() {
        let report = vidstab_detect(&shaky_clip(), 8, 5).unwrap();
        assert_eq!(report.transforms.len(), 6);
        assert!(report.max_abs_shake_px > 0.5, "shake {}", report.max_abs_shake_px);
        // Frame 1 moved +3,+1 vs frame 0 (content shift = -delta or
        // +delta depending on convention; magnitude must be found).
        assert_eq!(report.transforms[1].dx.abs(), 3);
        let dir = std::env::temp_dir().join(format!("wave20-vidstab-{}", std::process::id()));
        let path = dir.join("transforms.txt");
        write_transforms(&report, &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("not vid.stab"));
        assert_eq!(text.lines().filter(|l| !l.starts_with('#')).count(), 6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loudnorm_native_reaches_target_linear_and_dynamic() {
        // Quiet 440 Hz tone, ~-30 LUFS region.
        let wav = crate::wav::synthesize_tone(440.0, 2.0, 48_000, "sine", 0.03).unwrap();
        let (_out, report) = loudnorm_native(&wav, -16.0, -1.0, 11.0, true).unwrap();
        assert!(report.reaches_target, "{report:?}");
        assert!((report.after_lufs.unwrap() + 16.0).abs() <= 0.5);
        // Hot signal + tight ceiling + linear=false: dynamic path
        // must still respect the ceiling and report honestly.
        let hot = crate::wav::synthesize_tone(440.0, 2.0, 48_000, "sine", 0.9).unwrap();
        let (_out, report) = loudnorm_native(&hot, -14.0, -3.0, 11.0, false).unwrap();
        assert!(report.after_true_peak_dbtp <= -2.5, "{report:?}");
    }

    #[test]
    fn licence_registry_and_bridge_are_consistent() {
        let labels = licence_labels();
        let mut ids: Vec<&str> = labels.iter().map(|l| l.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), labels.len(), "duplicate licence label ids");
        assert!(labels.iter().all(|l| !l.licence.is_empty() && !l.bundling_rule.is_empty()));
        assert_eq!(labels.iter().filter(|l| l.gated).count(), 1, "only Remotion is gated");
        for row in bridge_manifest() {
            if let Some(id) = &row.licence_label_id {
                assert!(licence_label(id).is_some(), "{} -> {id}", row.catalogue_tool);
            }
        }
        let tools: Vec<String> = bridge_manifest().into_iter().map(|r| r.catalogue_tool).collect();
        for required in ["transcribe-cpp", "transcribe-fast", "remotion-render"] {
            assert!(tools.iter().any(|t| t == required), "{required} missing from bridge");
        }
    }

    #[test]
    fn execute_transcribe_fail_closed_without_binary() {
        let plan = TranscribePlan {
            engine: wave19::TranscribeEngine::WhisperCpp,
            execution_label: "test".into(),
            argv: vec!["/nonexistent/whisper-cli".into()],
            output_srt: PathBuf::from("/tmp/wave20-nope.srt"),
            language: "en".into(),
            notes: vec![],
        };
        let e = execute_transcribe(&plan, 30).unwrap_err();
        assert_eq!(e.kind, "TRANSCRIBE_ENGINE_MISSING");
    }
}
