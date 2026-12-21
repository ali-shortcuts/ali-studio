//! Shared driver plumbing for Ali Studio subprocess drivers.
//!
//! One error type for all drivers, mapped 1:1 onto the MCP error kinds
//! from `work/skills-port/mcp-tools.json`:
//! `missing_tool | input | timeout | ffmpeg_error | cancelled |
//!  not_measured | unsupported`.
//!
//! Merge note (Agent K, 2026-12-02): this file now lives in the merged
//! crate (`crates/ali-studio/src/`). `VideoError` gained dedicated
//! `Timeout` and `NotMeasured` variants, so `to_video_error()` maps
//! 1:1 with no TODOs. The MCP kind string is preserved in the message
//! for `FfmpegError`, which maps to `CutFailed` (the closest existing
//! variant for a subprocess ffmpeg failure) with an `ffmpeg_error:`
//! prefix so the kind is not lost.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The seven MCP error kinds. Every driver failure is one of these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverError {
    /// A required binary (python / scenedetect / auto-editor / ffmpeg /
    /// ffprobe) is not installed or cannot be spawned.
    MissingTool(String),
    /// Bad caller input: missing file, output == input, start past end,
    /// malformed tool output that names the input.
    Input(String),
    /// The subprocess ran longer than `timeout_secs`.
    Timeout(String),
    /// ffmpeg / ffprobe itself failed (message quoted from the tool).
    FfmpegError(String),
    /// Cancelled via the shared AtomicBool flag.
    Cancelled,
    /// A property could not be measured (e.g. scenedetect produced no
    /// scenes, VAD produced no usable output).
    NotMeasured(String),
    /// The feature is not available in this build / on this machine.
    Unsupported(String),
}

impl DriverError {
    /// The MCP `kind` string, exactly as in `mcp-tools.json`.
    pub fn mcp_kind(&self) -> &'static str {
        match self {
            DriverError::MissingTool(_) => "missing_tool",
            DriverError::Input(_) => "input",
            DriverError::Timeout(_) => "timeout",
            DriverError::FfmpegError(_) => "ffmpeg_error",
            DriverError::Cancelled => "cancelled",
            DriverError::NotMeasured(_) => "not_measured",
            DriverError::Unsupported(_) => "unsupported",
        }
    }

    pub fn message(&self) -> String {
        match self {
            DriverError::MissingTool(m)
            | DriverError::Input(m)
            | DriverError::Timeout(m)
            | DriverError::FfmpegError(m)
            | DriverError::NotMeasured(m)
            | DriverError::Unsupported(m) => m.clone(),
            DriverError::Cancelled => "job cancelled by caller".to_string(),
        }
    }

    /// One-line `kind: message` rendering for `Failed:` reports.
    pub fn report(&self) -> String {
        format!("{}: {}", self.mcp_kind(), self.message())
    }

    /// Mapping onto the merged crate's `VideoError` variants. Timeout
    /// and NotMeasured have dedicated variants (added at merge time,
    /// Agent K); every other kind maps 1:1, except `FfmpegError`,
    /// which maps to `CutFailed` with the `ffmpeg_error:` kind
    /// preserved in the message.
    pub fn to_video_error(&self) -> crate::VideoError {
        match self {
            DriverError::MissingTool(m) => crate::VideoError::MissingTool(m.clone()),
            DriverError::Input(m) => crate::VideoError::InvalidInput(m.clone()),
            DriverError::Timeout(m) => crate::VideoError::Timeout(m.clone()),
            DriverError::FfmpegError(m) => {
                crate::VideoError::CutFailed(format!("ffmpeg_error: {m}"))
            }
            DriverError::Cancelled => crate::VideoError::Cancelled,
            DriverError::NotMeasured(m) => crate::VideoError::NotMeasured(m.clone()),
            DriverError::Unsupported(m) => crate::VideoError::Unsupported(m.clone()),
        }
    }
}

impl std::fmt::Display for DriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.report())
    }
}

impl std::error::Error for DriverError {}

/// Minimal JSON string escaping (std-only; no serde in this crate).
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn json_string(s: &str) -> String {
    format!("\"{}\"", json_escape(s))
}

/// Hardening round (2026-12-16): bounded text-file read for every
/// parser input (project/batch/plugin/template/preset/settings/
/// interchange/cube/subtitle/spec). A hostile or accidental giant
/// file (or a FIFO/device that never ends) must refuse `input`
/// with the cap named instead of allocating without bound.
/// Reads at most `max_bytes + 1` bytes regardless of file size.
pub fn read_text_capped(
    path: &std::path::Path,
    max_bytes: u64,
    what: &str,
) -> Result<String, DriverError> {
    let file = std::fs::File::open(path).map_err(|e| {
        DriverError::Input(format!("cannot read {what} {}: {e}", path.display()))
    })?;
    // Fast path refusal from metadata when it is a regular file;
    // the take() below is the real bound (metadata can lie / race).
    if let Ok(meta) = file.metadata() {
        if meta.is_file() && meta.len() > max_bytes {
            return Err(DriverError::Input(format!(
                "{what} {} is {} bytes, over the {} MiB parser cap — refusing to load",
                path.display(),
                meta.len(),
                max_bytes / (1024 * 1024)
            )));
        }
    }
    let mut buf = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| {
            DriverError::Input(format!("cannot read {what} {}: {e}", path.display()))
        })?;
    if buf.len() as u64 > max_bytes {
        return Err(DriverError::Input(format!(
            "{what} {} exceeds the {} MiB parser cap — refusing to load",
            path.display(),
            max_bytes / (1024 * 1024)
        )));
    }
    String::from_utf8(buf).map_err(|_| {
        DriverError::Input(format!("{what} {} is not valid UTF-8 text", path.display()))
    })
}

pub const CAP_SMALL_JSON: u64 = 1024 * 1024; // settings, plugin manifest
pub const CAP_SPEC_JSON: u64 = 16 * 1024 * 1024; // shape/batch/preset specs
pub const CAP_PROJECT: u64 = 64 * 1024 * 1024; // .aliproject / template / interchange
pub const CAP_SUBTITLE: u64 = 16 * 1024 * 1024;
pub const CAP_CUBE: u64 = 128 * 1024 * 1024; // 256^3 rows worst case

/// Run a command with a wall-clock timeout and a cancellation flag.
///
/// * `timeout_secs == 0` means no timeout.
/// * Polls `try_wait` every 50 ms so the child can be killed promptly
///   on timeout or cancellation (std has no `Command::output` timeout).
/// * On spawn failure with `NotFound`, returns `MissingTool`.
/// * Stdout/stderr are captured; a non-zero exit is returned as
///   `Err(FfmpegError)` only when the caller says so — this helper
///   returns the raw `(code, stdout, stderr)` and lets the caller
///   decide the kind, because scenedetect/auto-editor failures are
///   not ffmpeg errors.
pub fn run_with_timeout(
    program: &str,
    args: &[String],
    cwd: Option<&std::path::Path>,
    timeout_secs: u64,
    cancel: Option<&AtomicBool>,
) -> Result<(i32, String, String), DriverError> {
    if let Some(flag) = cancel {
        if flag.load(Ordering::SeqCst) {
            return Err(DriverError::Cancelled);
        }
    }
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child: Child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            DriverError::MissingTool(format!("failed to spawn {program}: {e}"))
        } else {
            DriverError::Input(format!("failed to spawn {program}: {e}"))
        }
    })?;
    // Hardening: drain stdout/stderr on threads WHILE the child
    // runs. Reading only after exit deadlocks once a chatty child
    // fills the 64 KiB pipe buffer (it blocks writing, we block
    // waiting) until the timeout kills it. Captured output is
    // capped; excess is drained and discarded, never buffered.
    const MAX_CAPTURE: usize = 8 * 1024 * 1024;
    fn drain<R: Read + Send + 'static>(mut pipe: Option<R>) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut kept: Vec<u8> = Vec::new();
            if let Some(p) = pipe.as_mut() {
                let mut chunk = [0u8; 8192];
                loop {
                    match p.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if kept.len() < MAX_CAPTURE {
                                let take = (MAX_CAPTURE - kept.len()).min(n);
                                kept.extend_from_slice(&chunk[..take]);
                            }
                        }
                    }
                }
            }
            String::from_utf8_lossy(&kept).into_owned()
        })
    }
    let out_thread = drain(child.stdout.take());
    let err_thread = drain(child.stderr.take());
    let deadline = if timeout_secs == 0 {
        None
    } else {
        Some(Instant::now() + Duration::from_secs(timeout_secs))
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(-1);
                let stdout = out_thread.join().unwrap_or_default();
                let stderr = err_thread.join().unwrap_or_default();
                return Ok((code, stdout, stderr));
            }
            Ok(None) => {
                if let Some(flag) = cancel {
                    if flag.load(Ordering::SeqCst) {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = out_thread.join();
                        let _ = err_thread.join();
                        return Err(DriverError::Cancelled);
                    }
                }
                if let Some(d) = deadline {
                    if Instant::now() >= d {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = out_thread.join();
                        let _ = err_thread.join();
                        return Err(DriverError::Timeout(format!(
                            "{program} exceeded timeout_seconds={timeout_secs}"
                        )));
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                return Err(DriverError::Input(format!(
                    "failed waiting for {program}: {e}"
                )))
            }
        }
    }
}

/// `ffprobe -v error -show_entries format=duration -of csv=p=0 <file>`
/// Returns the duration in seconds. Failure kind is `ffmpeg_error`.
pub fn ffprobe_duration(path: &std::path::Path, timeout_secs: u64) -> Result<f64, DriverError> {
    let (code, stdout, stderr) = run_with_timeout(
        "ffprobe",
        &[
            "-v".into(),
            "error".into(),
            "-show_entries".into(),
            "format=duration".into(),
            "-of".into(),
            "csv=p=0".into(),
            path.to_string_lossy().into_owned(),
        ],
        None,
        timeout_secs,
        None,
    )?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffprobe exited {code} on {}: {}",
            path.display(),
            stderr.trim()
        )));
    }
    stdout.trim().parse::<f64>().map_err(|_| {
        DriverError::FfmpegError(format!(
            "ffprobe returned unparsable duration {:?} for {}",
            stdout.trim(),
            path.display()
        ))
    })
}

/// Shared guard: input must exist and be a file; output must differ
/// from the input and its parent directory must exist.
pub fn check_input_output(
    input: &std::path::Path,
    output: &std::path::Path,
) -> Result<(), DriverError> {
    // Leading-dash guard: a bare "-y"-style output would be parsed
    // as an ffmpeg option (positional argv), not a filename.
    for p in [input, output] {
        let s = p.to_string_lossy();
        if s.starts_with('-') && !s.contains(['/', '\\']) {
            return Err(DriverError::Input(format!(
                "path {s:?} refused: leading-dash filenames are parsed as options; prefix ./"
            )));
        }
    }
    if !input.is_file() {
        return Err(DriverError::Input(format!(
            "input not found: {}",
            input.display()
        )));
    }
    // Canonical compare: `./a.mp4`, symlinks and `dir/../a.mp4`
    // must not alias the input (lexical equality is bypassable).
    let same = input == output
        || match (std::fs::canonicalize(input), std::fs::canonicalize(output)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
    if same {
        return Err(DriverError::Input(
            "output path must differ from input path (never overwrite inputs)".into(),
        ));
    }
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err(DriverError::Input(format!(
                "output directory does not exist: {}",
                parent.display()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_kinds_map_to_mcp_strings() {
        assert_eq!(DriverError::MissingTool("x".into()).mcp_kind(), "missing_tool");
        assert_eq!(DriverError::Input("x".into()).mcp_kind(), "input");
        assert_eq!(DriverError::Timeout("x".into()).mcp_kind(), "timeout");
        assert_eq!(DriverError::FfmpegError("x".into()).mcp_kind(), "ffmpeg_error");
        assert_eq!(DriverError::Cancelled.mcp_kind(), "cancelled");
        assert_eq!(DriverError::NotMeasured("x".into()).mcp_kind(), "not_measured");
        assert_eq!(DriverError::Unsupported("x".into()).mcp_kind(), "unsupported");
    }

    #[test]
    fn timeout_kills_a_slow_child() {
        let err = run_with_timeout("sleep", &["30".into()], None, 1, None).unwrap_err();
        assert_eq!(err.mcp_kind(), "timeout");
    }

    #[test]
    fn missing_binary_is_missing_tool() {
        let err = run_with_timeout("ali-studio-no-such-binary", &[], None, 5, None).unwrap_err();
        assert_eq!(err.mcp_kind(), "missing_tool");
    }

    #[test]
    fn cancelled_before_spawn() {
        let flag = AtomicBool::new(true);
        let err = run_with_timeout("sleep", &["1".into()], None, 5, Some(&flag)).unwrap_err();
        assert_eq!(err, DriverError::Cancelled);
    }

    #[test]
    fn check_input_output_rejects_same_path() {
        let p = std::path::Path::new("test.mp4");
        assert!(check_input_output(p, p).is_err());
    }
}
