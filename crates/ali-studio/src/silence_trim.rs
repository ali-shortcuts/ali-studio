//! Silence-trim driver for Ali Studio (Agent J).
//!
//! Two stages, both as subprocesses — the Rust core never imports
//! torch/OpenCV/Python:
//!
//! 1. **Speech map (VAD, torch-free).** `ffmpeg` extracts 16 kHz mono
//!    audio, then `vad_sidecar.py` runs the bundled Silero VAD ONNX
//!    model (~2.2 MB, shipped in the silero-vad 6.3 wheel) with
//!    onnxruntime only. The silero-vad *Python package* is NOT used:
//!    it imports torch at module level and pulls a 539 MB CUDA wheel
//!    (Agent E, attempt 1–4). Speech segments become the keep-list.
//! 2. **Trim (auto-editor 31.11.0, Unlicense).** Runs last, as Agent C
//!    designed, with `--keep start,end ...` so any interval containing
//!    speech is left "as is", overriding the loudness cut. If the VAD
//!    map is empty (no speech found), auto-editor runs loudness-only
//!    and the result says so (`guard: "vad-empty-fallback-loudness"`)
//!    — it never pretends the VAD guarded anything.
//!
//! Exact commands (all paths absolute, cwd = work dir):
//! ```text
//! ffprobe -v error -show_entries format=duration -of csv=p=0 <input>
//! ffmpeg -y -v error -i <input> -ac 1 -ar 16000 -sample_fmt s16 <wav>
//! <python> vad_sidecar.py --wav <wav> --model <model.onnx> --out <vad.json>
//! <auto-editor> <input> -o <output> --no-open [--keep <s>,<e> ...]
//! ffprobe -v error -show_entries format=duration -of csv=p=0 <output>
//! ```
//!
//! Verified 2026-12-02: the `--keep` arg shape is proven on the
//! synthetic clip — `--keep 4s,6s` kept the silent 4–6 s range
//! (output 4.2 s vs 2.2 s without it; bare `4.000,6.000` does NOT
//! work, it is parsed as frames). What is NOT verified yet: the
//! keep-list on *real speech* — no real talking-head clip exists
//! here yet, and Whisper weights were not downloaded.

use crate::driver_common::{
    check_input_output, ffprobe_duration, json_string, run_with_timeout, DriverError,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// One speech segment from the VAD, seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeechSegment {
    pub start: f64,
    pub end: f64,
}

impl SpeechSegment {
    pub fn duration(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }

    pub fn to_json(&self) -> String {
        format!("{{\"start\":{:.3},\"end\":{:.3}}}", self.start, self.end)
    }
}

/// Parse the VAD sidecar JSON: `[{"start": 1.234, "end": 2.345}, ...]`.
///
/// Hand-rolled (std-only): scans for `"start"` / `"end"` keys and the
/// number that follows each `:`. Fails closed — a missing key, a
/// non-numeric value, `end <= start`, or non-monotonic segments are
/// `Input` (the sidecar's output is our input, and we name it).
pub fn parse_vad_json(json: &str) -> Result<Vec<SpeechSegment>, DriverError> {
    let trimmed = json.trim();
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return Err(DriverError::Input(format!(
            "VAD output is not a JSON array: {trimmed:.120}"
        )));
    }
    let mut segments = Vec::new();
    let mut rest = trimmed;
    loop {
        let Some(s_pos) = rest.find("\"start\"") else {
            break;
        };
        rest = &rest[s_pos + 7..];
        let start = parse_number_after_colon(rest, "start")?;
        let Some(e_pos) = rest.find("\"end\"") else {
            return Err(DriverError::Input(
                "VAD segment has \"start\" but no \"end\"".into(),
            ));
        };
        rest = &rest[e_pos + 5..];
        let end = parse_number_after_colon(rest, "end")?;
        if !(end > start) || start < 0.0 {
            return Err(DriverError::Input(format!(
                "VAD segment is not ordered: start {start} end {end}"
            )));
        }
        if let Some(prev) = segments.last() {
            let prev: &SpeechSegment = prev;
            if start < prev.end - 0.001 {
                return Err(DriverError::Input(format!(
                    "VAD segments overlap: {start} starts before previous end {}",
                    prev.end
                )));
            }
        }
        segments.push(SpeechSegment { start, end });
    }
    Ok(segments)
}

fn parse_number_after_colon(rest: &str, what: &str) -> Result<f64, DriverError> {
    let after = rest
        .split_once(':')
        .ok_or_else(|| {
            DriverError::Input(format!("VAD output: no ':' after \"{what}\""))
        })?
        .1
        .trim_start();
    let num_end = after
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E'))
        .unwrap_or(after.len());
    after[..num_end].parse::<f64>().map_err(|_| {
        DriverError::Input(format!(
            "VAD output: unparsable {what} value {:?}", 
            &after[..num_end.min(24)]
        ))
    })
}

/// Build the keep-list from speech segments: pad each by `margin_s`,
/// clamp to `[0, duration_s]`, merge overlaps/adjacency. The result
/// is what gets passed to auto-editor as `--keep`.
pub fn build_keep_intervals(
    speech: &[SpeechSegment],
    margin_s: f64,
    duration_s: f64,
) -> Vec<SpeechSegment> {
    let mut kept: Vec<SpeechSegment> = speech
        .iter()
        .map(|s| SpeechSegment {
            start: (s.start - margin_s).max(0.0),
            end: (s.end + margin_s).min(duration_s),
        })
        .filter(|s| s.end > s.start)
        .collect();
    kept.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap());
    let mut merged: Vec<SpeechSegment> = Vec::new();
    for seg in kept {
        if let Some(last) = merged.last_mut() {
            if seg.start <= last.end + 0.001 {
                last.end = last.end.max(seg.end);
                continue;
            }
        }
        merged.push(seg);
    }
    merged
}

pub fn total_duration(intervals: &[SpeechSegment]) -> f64 {
    intervals.iter().map(|s| s.duration()).sum()
}

/// Options for one silence-trim job. All tool paths are explicit so
/// the caller (and the merge) can see exactly what runs.
#[derive(Debug, Clone)]
pub struct SilenceTrimOptions {
    /// Python with onnxruntime (Agent E venv python).
    pub python: PathBuf,
    /// `vad_sidecar.py` in this work dir.
    pub vad_sidecar: PathBuf,
    /// Bundled Silero VAD ONNX model (~2.2 MB).
    pub vad_model: PathBuf,
    /// auto-editor binary (Agent E venv: `venv/bin/auto-editor`).
    pub auto_editor: PathBuf,
    /// Working directory for temp files (wav, vad json).
    pub work_dir: PathBuf,
    /// Margin auto-editor adds around loud sections (default 0.2 s,
    /// also used to pad the VAD keep-list).
    pub margin_s: f64,
    /// Per-step timeout in seconds (0 = none).
    pub timeout_secs: u64,
}

impl SilenceTrimOptions {
    pub fn new(python: PathBuf, vad_sidecar: PathBuf, vad_model: PathBuf, auto_editor: PathBuf, work_dir: PathBuf) -> Self {
        Self { python, vad_sidecar, vad_model, auto_editor, work_dir, margin_s: 0.2, timeout_secs: 300 }
    }
}

/// The JSON contract for `silence-trim`.
#[derive(Debug, Clone)]
pub struct SilenceTrimResult {
    pub input: PathBuf,
    pub output: PathBuf,
    pub input_duration_s: f64,
    pub output_duration_s: f64,
    pub speech_segments: Vec<SpeechSegment>,
    pub keep_intervals: Vec<SpeechSegment>,
    /// "vad-keep-enforced" | "vad-empty-fallback-loudness"
    pub guard: &'static str,
    pub verified: bool,
}

impl SilenceTrimResult {
    pub fn to_json(&self) -> String {
        let segs: Vec<String> = self.speech_segments.iter().map(|s| s.to_json()).collect();
        let keeps: Vec<String> = self.keep_intervals.iter().map(|s| s.to_json()).collect();
        // Normalise -0.0 (empty sum) so the JSON never says -0.000.
        let keep_total = total_duration(&self.keep_intervals);
        let keep_total = if keep_total == 0.0 { 0.0 } else { keep_total };
        format!(
            "{{\"tool\":\"silence-trim\",\"input\":{},\"output\":{},\"input_duration_s\":{:.3},\"output_duration_s\":{:.3},\"speech_segments\":[{}],\"keep_intervals\":[{}],\"keep_total_s\":{:.3},\"guard\":\"{}\",\"verified\":{}}}",
            json_string(&self.input.to_string_lossy()),
            json_string(&self.output.to_string_lossy()),
            self.input_duration_s,
            self.output_duration_s,
            segs.join(","),
            keeps.join(","),
            keep_total,
            self.guard,
            self.verified
        )
    }
}

/// Run the full silence-trim pipeline on `input`, writing `output`.
pub fn trim_silence(
    input: &Path,
    output: &Path,
    opts: &SilenceTrimOptions,
    cancel: Option<&AtomicBool>,
) -> Result<SilenceTrimResult, DriverError> {
    check_input_output(input, output)?;
    if !opts.work_dir.is_dir() {
        return Err(DriverError::Input(format!(
            "work directory does not exist: {}",
            opts.work_dir.display()
        )));
    }
    let input_abs = input.canonicalize().map_err(|e| {
        DriverError::Input(format!("cannot resolve {}: {e}", input.display()))
    })?;
    let output_abs = if output.is_absolute() {
        output.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| DriverError::Input(format!("cannot resolve cwd: {e}")))?
            .join(output)
    };
    let input_duration_s = ffprobe_duration(&input_abs, opts.timeout_secs)?;

    // Stage 1a: extract 16 kHz mono audio for the VAD.
    let wav_path = opts.work_dir.join("silence_trim_16k.wav");
    let (code, _out, stderr) = run_with_timeout(
        "ffmpeg",
        &[
            "-y".into(),
            "-v".into(),
            "error".into(),
            "-i".into(),
            input_abs.to_string_lossy().into_owned(),
            "-ac".into(),
            "1".into(),
            "-ar".into(),
            "16000".into(),
            "-sample_fmt".into(),
            "s16".into(),
            wav_path.to_string_lossy().into_owned(),
        ],
        None,
        opts.timeout_secs,
        cancel,
    )?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg audio extract exited {code}: {}",
            stderr.trim()
        )));
    }

    // Stage 1b: torch-free VAD sidecar.
    let vad_json_path = opts.work_dir.join("silence_trim_vad.json");
    let (code, stdout, stderr) = run_with_timeout(
        &opts.python.to_string_lossy(),
        &[
            opts.vad_sidecar.to_string_lossy().into_owned(),
            "--wav".into(),
            wav_path.to_string_lossy().into_owned(),
            "--model".into(),
            opts.vad_model.to_string_lossy().into_owned(),
            "--out".into(),
            vad_json_path.to_string_lossy().into_owned(),
        ],
        Some(&opts.work_dir),
        opts.timeout_secs,
        cancel,
    )?;
    if code != 0 {
        return Err(DriverError::NotMeasured(format!(
            "VAD sidecar exited {code}: stdout={} stderr={}",
            stdout.trim(),
            stderr.trim()
        )));
    }
    let vad_text = std::fs::read_to_string(&vad_json_path).map_err(|e| {
        DriverError::NotMeasured(format!("cannot read {}: {e}", vad_json_path.display()))
    })?;
    let speech_segments = parse_vad_json(&vad_text)?;
    let keep_intervals = build_keep_intervals(&speech_segments, opts.margin_s, input_duration_s);
    let guard = if keep_intervals.is_empty() {
        "vad-empty-fallback-loudness"
    } else {
        "vad-keep-enforced"
    };

    // Stage 2: auto-editor, last, guarded by the keep-list.
    let mut ae_args: Vec<String> = vec![
        input_abs.to_string_lossy().into_owned(),
        "-o".into(),
        output_abs.to_string_lossy().into_owned(),
        "--no-open".into(),
    ];
    if !keep_intervals.is_empty() {
        ae_args.push("--keep".into());
        for k in &keep_intervals {
            // auto-editor parses bare numbers as FRAMES (or near-zero
            // ranges), not seconds: `--keep 4.000,6.000` was accepted
            // but kept nothing (output 2.2 s, same as no --keep).
            // With units it works: `--keep 4s,6s` kept the silent
            // range (output 4.2 s). Verified 2026-12-02, see REPORT.md.
            ae_args.push(format!("{:.3}s,{:.3}s", k.start, k.end));
        }
    }
    let (code, _out, stderr) = run_with_timeout(
        &opts.auto_editor.to_string_lossy(),
        &ae_args,
        Some(&opts.work_dir),
        opts.timeout_secs,
        cancel,
    )?;
    if code != 0 {
        return Err(DriverError::Input(format!(
            "auto-editor exited {code} on {}: {}",
            input.display(),
            stderr.trim()
        )));
    }

    // Stage 3: verify the output.
    if !output_abs.is_file() {
        return Err(DriverError::NotMeasured(format!(
            "auto-editor exited 0 but wrote no {}",
            output_abs.display()
        )));
    }
    let output_duration_s = ffprobe_duration(&output_abs, opts.timeout_secs)?;
    let mut verified = output_duration_s > 0.0 && output_duration_s <= input_duration_s + 0.05;
    if !keep_intervals.is_empty() && verified {
        // Kept speech must survive the trim (margin may add more).
        verified = output_duration_s + 0.05 >= total_duration(&keep_intervals);
    }
    Ok(SilenceTrimResult {
        input: input_abs,
        output: output_abs,
        input_duration_s,
        output_duration_s,
        speech_segments,
        keep_intervals,
        guard,
        verified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vad_json() {
        let segs = parse_vad_json("[{\"start\": 1.234, \"end\": 2.345}, {\"start\": 4.0, \"end\": 5.5}]").unwrap();
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0], SpeechSegment { start: 1.234, end: 2.345 });
    }

    #[test]
    fn parses_empty_vad_json() {
        assert!(parse_vad_json("[]").unwrap().is_empty());
        assert!(parse_vad_json("[\n]").unwrap().is_empty());
    }

    #[test]
    fn vad_json_must_be_array() {
        assert_eq!(parse_vad_json("{\"start\": 1}").unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn vad_unordered_segment_is_input() {
        let err = parse_vad_json("[{\"start\": 2.0, \"end\": 1.0}]").unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn keep_intervals_pad_merge_and_clamp() {
        let speech = vec![
            SpeechSegment { start: 1.0, end: 2.0 },
            SpeechSegment { start: 2.1, end: 3.0 },
            SpeechSegment { start: 5.8, end: 6.0 },
        ];
        let kept = build_keep_intervals(&speech, 0.2, 6.0);
        // First two merge (2.0+0.2 >= 2.1-0.2); third clamps at 6.0.
        assert_eq!(kept.len(), 2);
        assert!((kept[0].start - 0.8).abs() < 1e-9);
        assert!((kept[0].end - 3.2).abs() < 1e-9);
        assert!((kept[1].start - 5.6).abs() < 1e-9);
        assert!((kept[1].end - 6.0).abs() < 1e-9);
        // [0.8, 3.2] = 2.4 s + [5.6, 6.0] = 0.4 s → 2.8 s total.
        assert!((total_duration(&kept) - 2.8).abs() < 1e-9);
    }

    /// Fresh temp dir for one integration test (merge note, Agent K:
    /// paths resolve from the merged crate's manifest dir, two levels
    /// up to the project root, then into `work/`; outputs go to the
    /// temp dir, never into the crate dir).
    fn test_tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ali-studio-silence-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn integration_real_trim_on_test_clip() {
        // Real pipeline on the copied 6 s fixture (2 s tone + 4 s silence).
        // VAD finds no speech on a sine tone (correct — Agent E), so the
        // guard is the loudness fallback and auto-editor should cut to 2.2 s.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let venv_dir = manifest.join("../../work/install-audio-scene/venv");
        let venv_python = crate::driver_common::venv_program(&venv_dir, "python");
        let venv_auto = crate::driver_common::venv_program(&venv_dir, "auto-editor");
        if !venv_python.is_file() || !venv_auto.is_file() {
            eprintln!("SKIP: Agent E venv not present");
            return;
        }
        let drivers = manifest.join("../../work/drivers-scene-silence");
        let input = drivers.join("test.mp4");
        if !input.is_file() {
            eprintln!("SKIP: Agent J fixture test.mp4 not present");
            return;
        }
        let tmp = test_tmp_dir("trim");
        let opts = SilenceTrimOptions::new(
            venv_python,
            drivers.join("vad_sidecar.py"),
            drivers.join("silero_vad.onnx"),
            venv_auto,
            tmp.clone(),
        );
        let out = tmp.join("test-trimmed.mp4");
        let result =
            trim_silence(&input, &out, &opts, None).expect("silence trim on test.mp4");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(result.speech_segments.is_empty(), "sine tone is not speech");
        assert_eq!(result.guard, "vad-empty-fallback-loudness");
        assert!(result.verified);
        assert!((result.output_duration_s - 2.2).abs() < 0.05, "got {}", result.output_duration_s);
    }

    #[test]
    fn integration_keep_flag_keeps_silence() {
        // --keep semantics check: keep the SILENT 4-6 s range. If --keep
        // works, auto-editor must keep it despite the loudness cut.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let venv_auto = crate::driver_common::venv_program(
            &manifest.join("../../work/install-audio-scene/venv"),
            "auto-editor",
        );
        if !venv_auto.is_file() {
            eprintln!("SKIP: Agent E venv not present");
            return;
        }
        let input = manifest.join("../../work/drivers-scene-silence/test.mp4");
        if !input.is_file() {
            eprintln!("SKIP: Agent J fixture test.mp4 not present");
            return;
        }
        let tmp = test_tmp_dir("keep");
        let out = tmp.join("test-kept.mp4");
        let (code, _o, err) = crate::driver_common::run_with_timeout(
            &venv_auto.to_string_lossy(),
            &[
                input.to_string_lossy().into_owned(),
                "-o".into(),
                out.to_string_lossy().into_owned(),
                "--no-open".into(),
                "--keep".into(),
                "4s,6s".into(),
            ],
            Some(&tmp),
            300,
            None,
        )
        .expect("spawn auto-editor");
        assert_eq!(code, 0, "stderr: {err}");
        let dur = crate::driver_common::ffprobe_duration(&out, 60).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
        // 2 s tone + 2 s kept silence (+0.2 s margin) ≈ 4.2 s, not 2.2 s.
        assert!(dur > 3.5, "--keep did not keep the silent range, got {dur}");
    }
}
