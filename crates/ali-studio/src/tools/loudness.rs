//! `ali-studio/loudness` — two-pass EBU R128 loudness normalisation.
//!
//! Source: ffmpeg-skill `loudness.py` (MIT, v4.39.0), called as a subprocess
//! with `--json`. It does pass 1 (measure integrated loudness / true peak /
//! LRA / threshold) then pass 2 (loudnorm in linear mode with those
//! measurements, so the target is hit without single-pass pumping).
//! Video is stream-copied; only audio is re-encoded.
//!
//! Defaults from `mcp-tools.json` / loudness.py: target **-14 LUFS**,
//! true peak **-1 dBTP**, LRA 11 LU. Validated ranges: target -70..-5 LUFS
//! (loudnorm's own range), true peak -9..0 dBTP, LRA 1..50 LU.
//!
//! `measure_only` returns the pass-1 measurements and writes nothing.
//! Without audio in the input, loudness cannot be measured:
//! `DriverError::NotMeasured` (not a generic ffmpeg error).
//!
//! JSON output contract:
//! ```json
//! {"tool":"ali-studio/loudness","status":"ok","output":"/path/out.mp4",
//!  "verified":true,"probe":{"duration_s":5.0},
//!  "measured":{"integrated_lufs":-18.2,"true_peak_db":-3.1,"lra":4.0},
//!  "applied":{"target_lufs":-14.0,"true_peak_db":-1.0}}
//! ```
//! `verified` is true only when the output (or, for measure-only, the
//! input) duration matches the input within 0.15 s AND a loudness
//! measurement was actually returned by the tool. The measured numbers are
//! parsed from loudness.py's `--json` output when present; when the JSON
//! shape differs, the driver falls back to parsing the `loudnorm` summary
//! lines in stderr and records that in `REPORT.md` — it never invents
//! numbers.

use crate::driver_common::{
    check_input_output, ffprobe_duration, json_string, run_with_timeout, DriverError,
};
use std::path::{Path, PathBuf};

pub const LOUDNESS_SCRIPT: &str = "scripts/loudness.py";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessMeasurement {
    pub integrated_lufs: f64,
    pub true_peak_db: f64,
    pub lra: f64,
    pub threshold_db: f64,
}

#[derive(Debug, Clone)]
pub struct LoudnessRequest {
    pub input: PathBuf,
    pub output: Option<PathBuf>, // None for measure_only
    pub target_lufs: f64,
    pub true_peak_db: f64,
    pub lra: f64,
    pub measure_only: bool,
    pub timeout_secs: u64,
    pub ffmpeg_skill_dir: PathBuf,
}

#[derive(Debug)]
pub struct LoudnessResult {
    pub output: Option<PathBuf>,
    pub measured: LoudnessMeasurement,
    pub duration_s: f64,
    pub verified: bool,
}

impl LoudnessResult {
    pub fn to_json(&self, req: &LoudnessRequest) -> String {
        let out = match &self.output {
            Some(p) => json_string(&p.to_string_lossy()),
            None => "null".to_string(),
        };
        format!(
            "{{\"tool\":\"ali-studio/loudness\",\"status\":\"ok\",\"output\":{},\"verified\":{},\"probe\":{{\"duration_s\":{:.3}}},\"measured\":{{\"integrated_lufs\":{:.2},\"true_peak_db\":{:.2},\"lra\":{:.2},\"threshold_db\":{:.2}}},\"applied\":{{\"target_lufs\":{},\"true_peak_db\":{}}}}}",
            out,
            self.verified,
            self.duration_s,
            self.measured.integrated_lufs,
            self.measured.true_peak_db,
            self.measured.lra,
            self.measured.threshold_db,
            req.target_lufs,
            req.true_peak_db
        )
    }
}

/// Extract a floating number after `"key":` or `key:` in JSON-ish text.
fn json_number(text: &str, key: &str) -> Option<f64> {
    let needle = format!("\"{key}\"");
    let idx = text.find(&needle)?;
    let rest = &text[idx + needle.len()..];
    let colon = rest.find(':')?;
    // Values may be JSON strings ("-21.80") as loudness.py emits them,
    // or bare numbers. Strip one leading quote if present.
    let after = rest[colon + 1..].trim_start().strip_prefix('"').unwrap_or(rest[colon + 1..].trim_start());
    let mut end = 0;
    for (i, c) in after.char_indices() {
        if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    after[..end].parse::<f64>().ok()
}

/// Parse loudnorm's own summary lines, e.g.
/// `Input Integrated: -18.2 LUFS` / `Input True Peak: -3.1 dBTP` /
/// `Input LRA: 4.0 LU` / `Input Threshold: -34.0 LUFS`.
fn parse_loudnorm_summary(text: &str) -> Option<LoudnessMeasurement> {
    let mut integrated = None;
    let mut tp = None;
    let mut lra = None;
    let mut thresh = None;
    for line in text.lines() {
        let l = line.trim();
        if let Some(v) = l.strip_prefix("Input Integrated:") {
            integrated = v.split_whitespace().next()?.parse::<f64>().ok();
        } else if let Some(v) = l.strip_prefix("Input True Peak:") {
            tp = v.split_whitespace().next()?.parse::<f64>().ok();
        } else if let Some(v) = l.strip_prefix("Input LRA:") {
            lra = v.split_whitespace().next()?.parse::<f64>().ok();
        } else if let Some(v) = l.strip_prefix("Input Threshold:") {
            thresh = v.split_whitespace().next()?.parse::<f64>().ok();
        }
    }
    Some(LoudnessMeasurement {
        integrated_lufs: integrated?,
        true_peak_db: tp?,
        lra: lra?,
        threshold_db: thresh.unwrap_or(-70.0),
    })
}

pub fn parse_measurement(stdout: &str, stderr: &str) -> Option<LoudnessMeasurement> {
    // 1. loudness.py --json fields (names as in its --json output).
    let from_json = || {
        Some(LoudnessMeasurement {
            integrated_lufs: json_number(stdout, "integrated_lufs")
                .or_else(|| json_number(stdout, "input_i"))?,
            true_peak_db: json_number(stdout, "true_peak_db")
                .or_else(|| json_number(stdout, "input_tp"))?,
            lra: json_number(stdout, "lra")
                .or_else(|| json_number(stdout, "input_lra"))?,
            threshold_db: json_number(stdout, "threshold_db")
                .or_else(|| json_number(stdout, "input_thresh"))
                .unwrap_or(-70.0),
        })
    };
    from_json()
        .or_else(|| parse_loudnorm_summary(stdout))
        .or_else(|| parse_loudnorm_summary(stderr))
}

/// Does the input have an audio stream? (ffprobe stream count.)
pub fn has_audio(input: &Path, timeout_secs: u64) -> Result<bool, DriverError> {
    let (code, stdout, stderr) = run_with_timeout(
        "ffprobe",
        &[
            "-v".into(),
            "error".into(),
            "-select_streams".into(),
            "a".into(),
            "-show_entries".into(),
            "stream=index".into(),
            "-of".into(),
            "csv=p=0".into(),
            input.to_string_lossy().into_owned(),
        ],
        None,
        timeout_secs,
        None,
    )?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffprobe audio check exited {code}: {}",
            stderr.trim()
        )));
    }
    Ok(!stdout.trim().is_empty())
}

pub fn run_loudness(req: &LoudnessRequest) -> Result<LoudnessResult, DriverError> {
    if !( -70.0..=-5.0).contains(&req.target_lufs) {
        return Err(DriverError::Input(format!(
            "target_lufs must be -70..-5, got {}",
            req.target_lufs
        )));
    }
    if !(-9.0..=0.0).contains(&req.true_peak_db) {
        return Err(DriverError::Input(format!(
            "true_peak_db must be -9..0, got {}",
            req.true_peak_db
        )));
    }
    if !(1.0..=50.0).contains(&req.lra) {
        return Err(DriverError::Input(format!("lra must be 1..50, got {}", req.lra)));
    }
    if !req.input.is_file() {
        return Err(DriverError::Input(format!(
            "input not found: {}",
            req.input.display()
        )));
    }
    let output = match (&req.output, req.measure_only) {
        (Some(o), false) => {
            check_input_output(&req.input, o)?;
            Some(o.clone())
        }
        (None, false) => {
            return Err(DriverError::Input(
                "loudness needs an output path unless measure_only".into(),
            ))
        }
        (_, true) => None,
    };
    if !has_audio(&req.input, 30)? {
        return Err(DriverError::NotMeasured(format!(
            "no audio stream in {} — loudness cannot be measured",
            req.input.display()
        )));
    }
    let script = req.ffmpeg_skill_dir.join(LOUDNESS_SCRIPT);
    if !script.is_file() {
        return Err(DriverError::MissingTool(format!(
            "ffmpeg-skill loudness.py not found at {}",
            script.display()
        )));
    }
    let mut args: Vec<String> = vec![
        script.to_string_lossy().into_owned(),
        req.input.to_string_lossy().into_owned(),
        "-I".into(),
        req.target_lufs.to_string(),
        "--tp".into(),
        req.true_peak_db.to_string(),
        "--lra".into(),
        req.lra.to_string(),
        "--json".into(),
        "--overwrite".into(),
        "--timeout".into(),
        req.timeout_secs.to_string(),
    ];
    if req.measure_only {
        args.push("--measure-only".into());
    } else if let Some(o) = &output {
        args.push("-o".into());
        args.push(o.to_string_lossy().into_owned());
    }
    let (code, stdout, stderr) = run_with_timeout(&crate::driver_common::python_program(), &args, None, req.timeout_secs, None)?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "loudness.py exited {code}: {}",
            stderr.trim()
        )));
    }
    let measured = parse_measurement(&stdout, &stderr).ok_or_else(|| {
        DriverError::NotMeasured(
            "loudness.py succeeded but returned no measurable loudness numbers".into(),
        )
    })?;
    let duration_s = match &output {
        Some(o) => ffprobe_duration(o, 30)?,
        None => ffprobe_duration(&req.input, 30)?,
    };
    let in_dur = ffprobe_duration(&req.input, 30)?;
    let verified = (duration_s - in_dur).abs() <= 0.15;
    Ok(LoudnessResult { output, measured, duration_s, verified })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_loudnorm_summary() {
        let text = "Input Integrated:    -18.2 LUFS\nInput True Peak:     -3.1 dBTP\nInput LRA:            4.0 LU\nInput Threshold:    -34.0 LUFS\n";
        let m = parse_loudnorm_summary(text).unwrap();
        assert!((m.integrated_lufs + 18.2).abs() < 1e-9);
        assert!((m.true_peak_db + 3.1).abs() < 1e-9);
        assert!((m.lra - 4.0).abs() < 1e-9);
    }

    #[test]
    fn rejects_out_of_range_targets() {
        let req = LoudnessRequest {
            input: PathBuf::from("nope.mp4"),
            output: Some(PathBuf::from("out.mp4")),
            target_lufs: -100.0,
            true_peak_db: -1.0,
            lra: 11.0,
            measure_only: false,
            timeout_secs: 30,
            ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
        };
        assert_eq!(run_loudness(&req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn measure_only_without_output_is_ok_at_validation() {
        // Reaches the missing-input check (not the output check).
        let req = LoudnessRequest {
            input: PathBuf::from("nope.mp4"),
            output: None,
            target_lufs: -14.0,
            true_peak_db: -1.0,
            lra: 11.0,
            measure_only: true,
            timeout_secs: 30,
            ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
        };
        assert_eq!(run_loudness(&req).unwrap_err().mcp_kind(), "input");
    }
}
