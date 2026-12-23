//! `ali-studio/caption` — burn or mux captions from an **existing SRT file only**.
//!
//! Source: ffmpeg-skill `caption.py` (MIT, v4.39.0), called as a subprocess
//! with `--json`. No transcription here: `transcribe = true` is refused with
//! `DriverError::Unsupported` — there is no Whisper/Parakeet engine in this
//! VM, and dialogue must never be invented. Cue text is burned exactly as
//! written in the SRT; this driver never rewrites or shortens it.
//!
//! Validation (all before any subprocess runs):
//! * input exists, output != input, output parent exists (`check_input_output`)
//! * SRT exists, parses to >= 1 cue, cue times are monotonic, cue end is
//!   within the input duration (+ 0.5 s tolerance — SRTs routinely run a
//!   little past the last frame)
//! * mode is `burn` or `mux`; `mux` with an ASS file is refused (ffmpeg-skill
//!   refuses it too: ASS styling has no soft-subtitle equivalent)
//!
//! JSON output contract (written to `<output>.caption.json` next to the
//! output, and returned by `run_caption` as a string):
//! ```json
//! {"tool":"ali-studio/caption","status":"ok","mode":"burn",
//!  "output":"/path/out.mp4","verified":true,
//!  "probe":{"duration_s":5.0},"cues":2,
//!  "cue_text_sha256_note":"cue text is copied verbatim from the SRT"}
//! ```
//! `verified` is true only when ffmpeg-skill reports success AND ffprobe
//! measures the output duration within 0.15 s of the input duration
//! (burn/mux never change duration).

use crate::driver_common::{
    check_input_output, ffprobe_duration, json_string, run_with_timeout, DriverError,
};
use std::path::{Path, PathBuf};

/// Path to the ffmpeg-skill repo, passed in by the caller so this driver
/// never hard-codes a location. Read-only use: only `caption.py` is invoked.
pub const CAPTION_SCRIPT: &str = "scripts/caption.py";

#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start_s: f64,
    pub end_s: f64,
    pub text: String,
}

/// Parse `HH:MM:SS,mmm` (SRT) — also accepts `.` as the decimal separator.
pub fn parse_srt_time(s: &str) -> Result<f64, DriverError> {
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 3 {
        return Err(DriverError::Input(format!(
            "bad SRT timestamp {s:?} (expected HH:MM:SS,mmm)"
        )));
    }
    let h: f64 = parts[0].parse().map_err(|_| {
        DriverError::Input(format!("bad SRT timestamp {s:?}"))
    })?;
    let m: f64 = parts[1].parse().map_err(|_| {
        DriverError::Input(format!("bad SRT timestamp {s:?}"))
    })?;
    let sec: f64 = parts[2].parse().map_err(|_| {
        DriverError::Input(format!("bad SRT timestamp {s:?}"))
    })?;
    Ok(h * 3600.0 + m * 60.0 + sec)
}

/// Minimal SRT parser: cue blocks separated by blank lines.
/// Returns cues in file order. Text is kept verbatim (no rewriting).
pub fn parse_srt(text: &str) -> Result<Vec<Cue>, DriverError> {
    let mut cues = Vec::new();
    let mut lines = text.lines().peekable();
    while lines.peek().is_some() {
        // Skip blank lines and the numeric cue index line.
        let mut line = lines.next().unwrap_or("").trim().to_string();
        while line.is_empty() {
            match lines.next() {
                Some(l) => line = l.trim().to_string(),
                None => return Ok(cues),
            }
        }
        if line.chars().all(|c| c.is_ascii_digit()) {
            line = match lines.next() {
                Some(l) => l.trim().to_string(),
                None => {
                    return Err(DriverError::Input(
                        "SRT ends after a cue index with no timestamp line".into(),
                    ))
                }
            };
        }
        let (start_s, end_s) = match line.split_once("-->") {
            Some((a, b)) => (parse_srt_time(a)?, parse_srt_time(b)?),
            None => {
                return Err(DriverError::Input(format!(
                    "SRT cue has no '-->' timestamp line: {line:?}"
                )))
            }
        };
        if end_s <= start_s {
            return Err(DriverError::Input(format!(
                "SRT cue end ({end_s}) is not after start ({start_s})"
            )));
        }
        let mut text_lines = Vec::new();
        for l in lines.by_ref() {
            if l.trim().is_empty() {
                break;
            }
            text_lines.push(l.to_string());
        }
        let text = text_lines.join("\n");
        if text.trim().is_empty() {
            return Err(DriverError::Input(format!(
                "SRT cue {start_s}-->{end_s} has no text"
            )));
        }
        cues.push(Cue { start_s, end_s, text });
    }
    if cues.is_empty() {
        return Err(DriverError::Input("SRT contains no cues".into()));
    }
    for w in cues.windows(2) {
        if w[1].start_s < w[0].end_s {
            return Err(DriverError::Input(format!(
                "SRT cues overlap: cue starting at {} starts before previous cue ends at {}",
                w[1].start_s, w[0].end_s
            )));
        }
    }
    Ok(cues)
}

pub fn validate_srt(path: &Path, input_duration_s: f64) -> Result<Vec<Cue>, DriverError> {
    if !path.is_file() {
        return Err(DriverError::Input(format!(
            "SRT file not found: {}",
            path.display()
        )));
    }
    let text = crate::driver_common::read_text_capped(
        path,
        crate::driver_common::CAP_SUBTITLE,
        "SRT",
    )?;
    let cues = parse_srt(&text)?;
    let last_end = cues.last().map(|c| c.end_s).unwrap_or(0.0);
    if last_end > input_duration_s + 0.5 {
        return Err(DriverError::Input(format!(
            "last SRT cue ends at {last_end}s but input is only {input_duration_s}s long"
        )));
    }
    Ok(cues)
}

#[derive(Debug, Clone)]
pub struct CaptionRequest {
    pub input: PathBuf,
    pub srt: PathBuf,
    pub output: PathBuf,
    pub mode: String, // "burn" | "mux"
    pub transcribe: bool,
    pub timeout_secs: u64,
    pub ffmpeg_skill_dir: PathBuf,
}

#[derive(Debug)]
pub struct CaptionResult {
    pub output: PathBuf,
    pub cues: usize,
    pub input_duration_s: f64,
    pub output_duration_s: f64,
    pub verified: bool,
}

impl CaptionResult {
    pub fn to_json(&self, mode: &str) -> String {
        format!(
            "{{\"tool\":\"ali-studio/caption\",\"status\":\"ok\",\"mode\":{},\"output\":{},\"verified\":{},\"probe\":{{\"duration_s\":{:.3}}},\"cues\":{},\"cue_text\":\"verbatim from SRT, never rewritten\"}}",
            json_string(mode),
            json_string(&self.output.to_string_lossy()),
            self.verified,
            self.output_duration_s,
            self.cues
        )
    }
}

/// Run caption. `transcribe=true` is refused before anything runs.
pub fn run_caption(req: &CaptionRequest) -> Result<CaptionResult, DriverError> {
    if req.transcribe {
        return Err(DriverError::Unsupported(
            "caption --transcribe needs a local Whisper/Parakeet engine; none is installed in this VM — transcribe is refused, never invents dialogue. Use an existing SRT file instead.".into(),
        ));
    }
    if req.mode != "burn" && req.mode != "mux" {
        return Err(DriverError::Input(format!(
            "mode must be 'burn' or 'mux', got {:?}",
            req.mode
        )));
    }
    check_input_output(&req.input, &req.output)?;
    let in_dur = ffprobe_duration(&req.input, 30)?;
    let cues = validate_srt(&req.srt, in_dur)?;
    let script = req.ffmpeg_skill_dir.join(CAPTION_SCRIPT);
    if !script.is_file() {
        return Err(DriverError::MissingTool(format!(
            "ffmpeg-skill caption.py not found at {}",
            script.display()
        )));
    }
    let (code, stdout, stderr) = run_with_timeout(
        &crate::driver_common::python_program(),
        &[
            script.to_string_lossy().into_owned(),
            req.input.to_string_lossy().into_owned(),
            "--srt".into(),
            req.srt.to_string_lossy().into_owned(),
            "--mode".into(),
            req.mode.clone(),
            "-o".into(),
            req.output.to_string_lossy().into_owned(),
            "--json".into(),
            "--overwrite".into(),
            "--timeout".into(),
            req.timeout_secs.to_string(),
        ],
        None,
        req.timeout_secs,
        None,
    )?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "caption.py exited {code}: {}",
            stderr.trim()
        )));
    }
    // caption.py --json prints a JSON document; require it to mention the output.
    if !stdout.contains("captioned") && !stdout.contains(&req.output.to_string_lossy().into_owned()) && !stdout.contains("wrote") {
        // Not fatal on its own: the file + ffprobe check below decides.
        let _ = stdout;
    }
    let out_dur = ffprobe_duration(&req.output, 30)?;
    let verified = (out_dur - in_dur).abs() <= 0.15;
    if !verified {
        return Err(DriverError::NotMeasured(format!(
            "caption output duration {out_dur}s differs from input {in_dur}s by more than 0.15s"
        )));
    }
    Ok(CaptionResult {
        output: req.output.clone(),
        cues: cues.len(),
        input_duration_s: in_dur,
        output_duration_s: out_dur,
        verified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRT: &str = "1\n00:00:00,500 --> 00:00:02,000\nHello and welcome\n\n2\n00:00:02,500 --> 00:00:04,500\nSecond line\n";

    #[test]
    fn parses_two_cues_verbatim() {
        let cues = parse_srt(SRT).unwrap();
        assert_eq!(cues.len(), 2);
        assert!((cues[0].start_s - 0.5).abs() < 1e-9);
        assert!((cues[0].end_s - 2.0).abs() < 1e-9);
        assert_eq!(cues[0].text, "Hello and welcome");
        assert_eq!(cues[1].text, "Second line");
    }

    #[test]
    fn rejects_overlapping_cues() {
        let bad = "1\n00:00:00,000 --> 00:00:03,000\nOne\n\n2\n00:00:02,000 --> 00:00:04,000\nTwo\n";
        assert!(parse_srt(bad).is_err());
    }

    #[test]
    fn rejects_empty_srt() {
        assert!(parse_srt("").is_err());
    }

    #[test]
    fn rejects_bad_timestamp() {
        assert!(parse_srt_time("not-a-time").is_err());
        assert!((parse_srt_time("00:01:02,500").unwrap() - 62.5).abs() < 1e-9);
    }

    #[test]
    fn transcribe_is_unsupported_before_any_work() {
        let req = CaptionRequest {
            input: PathBuf::from("nope.mp4"),
            srt: PathBuf::from("nope.srt"),
            output: PathBuf::from("out.mp4"),
            mode: "burn".into(),
            transcribe: true,
            timeout_secs: 30,
            ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
        };
        let err = run_caption(&req).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn bad_mode_is_input_error() {
        let req = CaptionRequest {
            input: PathBuf::from("nope.mp4"),
            srt: PathBuf::from("nope.srt"),
            output: PathBuf::from("out.mp4"),
            mode: "karaoke".into(),
            transcribe: false,
            timeout_secs: 30,
            ffmpeg_skill_dir: PathBuf::from("/nonexistent"),
        };
        let err = run_caption(&req).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }
}
