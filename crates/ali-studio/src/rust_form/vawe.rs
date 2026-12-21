//! Rust-form driver for the vawe HTML-to-MP4 shape.
//!
//! vawe's contract, re-expressed in Rust (not a port of vawe's code — the
//! vawe checkout itself was never run in this VM):
//!   1. A film is one HTML page with `<meta name="duration">`.
//!   2. Time is the seek, never the clock: the page exposes `window.seek(t)`
//!      as a pure function of t, or reads t from the URL (`?t=...`).
//!   3. The renderer screenshots the page frame by frame in headless Chrome.
//!   4. ffmpeg encodes the PNG frames into one deterministic MP4.
//!
//! This driver does exactly that with two subprocesses (headless Chrome +
//! system ffmpeg) behind the same 7 MCP error kinds Ali Studio uses.
//! Audio (`<audio>` tags, `data-synth`, offline mix) is NOT implemented here
//! — it is refused as `Unsupported`, never faked as silent audio.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One HTML film to render.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RenderSpec {
    pub html: PathBuf,
    pub out: PathBuf,
    pub duration_s: f64,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
}

impl RenderSpec {
    pub fn validate(&self) -> Result<()> {
        if !self.html.is_file() {
            return Err(DriverError::Input(format!(
                "html page not found: {}",
                self.html.display()
            )));
        }
        if !(self.duration_s > 0.0) {
            return Err(DriverError::Input("duration must be > 0".to_string()));
        }
        if self.fps == 0 || self.fps > 120 {
            return Err(DriverError::Input("fps must be 1..=120".to_string()));
        }
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input("width/height must be > 0".to_string()));
        }
        Ok(())
    }
}

/// Number of frames for a film of `duration_s` at `fps` (rounded).
pub fn frame_count(duration_s: f64, fps: u32) -> u32 {
    (duration_s * fps as f64).round() as u32
}

/// Time in seconds of frame `i` at `fps`.
pub fn frame_time(i: u32, fps: u32) -> f64 {
    i as f64 / fps as f64
}

/// file:// URL for one frame: the page reads `t` from the query and seeks.
/// This is the seek contract — no wall-clock play, no timers.
pub fn frame_url(html: &Path, t: f64) -> String {
    format!("file://{}?t={:.6}", html.display(), t)
}

/// Duration check tolerance (seconds), same as Ali Studio's multi-clip verify.
pub const DURATION_TOLERANCE_S: f64 = 0.15;

pub fn duration_ok(expected: f64, actual: f64) -> bool {
    (expected - actual).abs() <= DURATION_TOLERANCE_S
}

/// Build the headless-Chrome screenshot command for one frame.
/// Own invocation of the cached chrome-headless-shell binary — no vawe code.
pub fn screenshot_cmd(
    chrome: &Path,
    html: &Path,
    t: f64,
    png: &Path,
    width: u32,
    height: u32,
) -> Command {
    let mut c = Command::new(chrome);
    c.arg("--headless")
        .arg("--disable-gpu")
        .arg("--no-sandbox")
        .arg("--hide-scrollbars")
        .arg(format!("--screenshot={}", png.display()))
        .arg(format!("--window-size={},{}", width, height))
        .arg(frame_url(html, t));
    c
}

/// Build the ffmpeg encode command: PNG frame sequence -> H.264 MP4.
pub fn encode_cmd(ffmpeg: &Path, frames_pattern: &Path, fps: u32, out: &Path) -> Command {
    let mut c = Command::new(ffmpeg);
    c.arg("-y")
        .arg("-framerate")
        .arg(fps.to_string())
        .arg("-i")
        .arg(frames_pattern)
        .arg("-c:v")
        .arg("libx264")
        .arg("-pix_fmt")
        .arg("yuv420p")
        .arg(out);
    c
}

/// Build the ffprobe duration command (prints one number, seconds).
pub fn probe_duration_cmd(ffprobe: &Path, out: &Path) -> Command {
    let mut c = Command::new(ffprobe);
    c.arg("-v")
        .arg("error")
        .arg("-show_entries")
        .arg("format=duration")
        .arg("-of")
        .arg("default=noprint_wrappers=1:nokey=1")
        .arg(out);
    c
}

/// Outcome of a render, with measured values (never asserted).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RenderReport {
    pub frames: u32,
    pub expected_s: f64,
    pub measured_s: f64,
    pub verified: bool,
}

/// Render one film: screenshot every frame, encode, verify with ffprobe.
/// `workdir` holds the intermediate PNG frames.
pub fn render(
    spec: &RenderSpec,
    chrome: &Path,
    ffmpeg: &Path,
    ffprobe: &Path,
    workdir: &Path,
) -> Result<RenderReport> {
    spec.validate()?;
    if !chrome.is_file() {
        return Err(DriverError::MissingTool(format!(
            "chrome-headless-shell not found: {}",
            chrome.display()
        )));
    }
    if !ffmpeg.is_file() {
        return Err(DriverError::MissingTool(format!(
            "ffmpeg not found: {}",
            ffmpeg.display()
        )));
    }
    if !ffprobe.is_file() {
        return Err(DriverError::MissingTool(format!(
            "ffprobe not found: {}",
            ffprobe.display()
        )));
    }
    std::fs::create_dir_all(workdir)
        .map_err(|e| DriverError::Input(format!("cannot create workdir: {e}")))?;
    let html_abs = std::fs::canonicalize(&spec.html)
        .map_err(|e| DriverError::Input(format!("cannot resolve html path: {e}")))?;

    let n = frame_count(spec.duration_s, spec.fps);
    for i in 0..n {
        let png = workdir.join(format!("frame_{:04}.png", i));
        let t = frame_time(i, spec.fps);
        let status = screenshot_cmd(chrome, &html_abs, t, &png, spec.width, spec.height)
            .output()
            .map_err(|e| DriverError::MissingTool(format!("cannot run chrome: {e}")))?;
        if !status.status.success() {
            return Err(DriverError::FfmpegError(format!(
                "chrome screenshot failed at frame {i} (t={t:.3}): {}",
                String::from_utf8_lossy(&status.stderr)
            )));
        }
        if !png.is_file() {
            return Err(DriverError::NotMeasured(format!(
                "chrome produced no PNG for frame {i}"
            )));
        }
    }

    let pattern = workdir.join("frame_%04d.png");
    let enc = encode_cmd(ffmpeg, &pattern, spec.fps, &spec.out)
        .output()
        .map_err(|e| DriverError::MissingTool(format!("cannot run ffmpeg: {e}")))?;
    if !enc.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg encode failed: {}",
            String::from_utf8_lossy(&enc.stderr)
        )));
    }

    let probe = probe_duration_cmd(ffprobe, &spec.out)
        .output()
        .map_err(|e| DriverError::MissingTool(format!("cannot run ffprobe: {e}")))?;
    if !probe.status.success() {
        return Err(DriverError::NotMeasured(
            "ffprobe failed on output".to_string(),
        ));
    }
    let measured_s: f64 = String::from_utf8_lossy(&probe.stdout)
        .trim()
        .parse()
        .map_err(|_| DriverError::NotMeasured("ffprobe returned no duration".to_string()))?;

    Ok(RenderReport {
        frames: n,
        expected_s: spec.duration_s,
        measured_s,
        verified: duration_ok(spec.duration_s, measured_s),
    })
}

/// vawe audio (`<audio>` tags, `data-synth`, offline mix) is NOT implemented
/// in this driver. Callers must refuse it, never fake it.
pub fn audio_mix() -> Result<()> {
    Err(DriverError::Unsupported(
        "vawe <audio> offline mix is not implemented in this Rust-form driver".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_count_two_seconds_30fps_is_60() {
        assert_eq!(frame_count(2.0, 30), 60);
    }

    #[test]
    fn frame_time_is_exact() {
        assert!((frame_time(30, 30) - 1.0).abs() < 1e-9);
        assert!((frame_time(0, 30) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn frame_url_carries_t_query() {
        let url = frame_url(Path::new("/tmp/scene.html"), 0.5);
        assert!(url.starts_with("file:///tmp/scene.html?t="));
        assert!(url.contains("0.500000"));
    }

    #[test]
    fn duration_tolerance_matches_ali_studio() {
        assert!(duration_ok(2.0, 2.043)); // known concat/encode offset
        assert!(duration_ok(2.0, 2.0));
        assert!(!duration_ok(2.0, 2.5));
    }

    #[test]
    fn spec_validation_rejects_bad_input() {
        let bad = RenderSpec {
            html: PathBuf::from("/no/such/page.html"),
            out: PathBuf::from("/tmp/out.mp4"),
            duration_s: 2.0,
            fps: 30,
            width: 640,
            height: 360,
        };
        assert!(matches!(bad.validate(), Err(DriverError::Input(_))));
        let bad_fps = RenderSpec {
            html: PathBuf::from("/tmp/scene.html"),
            out: PathBuf::from("/tmp/out.mp4"),
            duration_s: 2.0,
            fps: 0,
            width: 640,
            height: 360,
        };
        assert!(matches!(bad_fps.validate(), Err(DriverError::Input(_))));
    }

    #[test]
    fn audio_mix_is_unsupported_not_faked() {
        assert!(matches!(audio_mix(), Err(DriverError::Unsupported(_))));
    }
}

/// Request for a one-shot vawe render (CLI / VideoEngine wrapper).
/// The HTML page must expose `seek(t)` (or read `t` from the URL);
/// the renderer screenshots it frame by frame in headless Chrome
/// and encodes with ffmpeg. Audio is refused `Unsupported`.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct VaweRequest {
    pub html: PathBuf,
    pub out: PathBuf,
    pub duration_s: f64,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
}

fn default_fps() -> u32 {
    30
}

fn default_width() -> u32 {
    640
}

fn default_height() -> u32 {
    360
}

/// Resolve the three subprocess tools. Env vars win, else this
/// VM's defaults: the cached chrome-headless-shell, system ffmpeg
/// and ffprobe. Nothing is downloaded.
pub fn tool_paths() -> (PathBuf, PathBuf, PathBuf) {
    let chrome = std::env::var("ALI_STUDIO_CHROME").unwrap_or_else(|_| {
        "/home/hatch/.cache/ms-playwright/chromium_headless_shell-1255/chrome-headless-shell-linux64/chrome-headless-shell"
            .to_string()
    });
    let ffmpeg =
        std::env::var("ALI_STUDIO_FFMPEG").unwrap_or_else(|_| "/usr/bin/ffmpeg".to_string());
    let ffprobe =
        std::env::var("ALI_STUDIO_FFPROBE").unwrap_or_else(|_| "/usr/bin/ffprobe".to_string());
    (
        PathBuf::from(chrome),
        PathBuf::from(ffmpeg),
        PathBuf::from(ffprobe),
    )
}

/// Run one vawe render end-to-end (blocking): screenshots every
/// frame, encodes, verifies with ffprobe. Frames go into
/// `<out-parent>/frames` next to the output.
pub fn run_vawe_render(req: VaweRequest) -> Result<RenderReport> {
    let spec = RenderSpec {
        html: req.html,
        out: req.out,
        duration_s: req.duration_s,
        fps: req.fps,
        width: req.width,
        height: req.height,
    };
    let (chrome, ffmpeg, ffprobe) = tool_paths();
    let workdir = spec
        .out
        .parent()
        .map(|p| p.join("frames"))
        .unwrap_or_else(|| PathBuf::from("frames"));
    render(&spec, &chrome, &ffmpeg, &ffprobe, &workdir)
}
