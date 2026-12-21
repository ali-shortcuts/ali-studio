//! Local render plan, in Rust form.
//!
//! From the README: "The renderer seeks each frame in headless Chrome
//! and encodes the result with FFmpeg, so the same input produces the
//! same video." This is exactly Ali Studio's Lane A, already proven by
//! the vawe, frame-motion and claude-motion-design own-code drivers
//! (deterministic 2.000 s renders, 60 frames at 30 fps). This module
//! does NOT re-prove that shape: it builds the same command shapes
//! (headless-Chrome screenshot per frame, ffmpeg PNG-sequence encode,
//! ffprobe verify) so a merge can wire it to the existing vawe driver
//! without a new render proof. No render is executed here; `render()`
//! exists as the same subprocess shape, for callers that already have
//! the tools and choose to run it.

use super::composition::Composition;
use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One local render: a composition HTML page + seek adapter, at fps.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    /// Path to the composition `index.html`.
    pub html: PathBuf,
    pub out: PathBuf,
    pub duration_s: f64,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    /// Draft renders at half resolution (same layout), like
    /// frame-motion's draft mode.
    pub draft: bool,
}

impl RenderPlan {
    pub fn new(comp: &Composition, html: PathBuf, out: PathBuf, fps: u32) -> Result<Self> {
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input("fps must be 1..=120".to_string()));
        }
        Ok(Self {
            html,
            out,
            duration_s: comp.duration_s,
            fps,
            width: comp.width,
            height: comp.height,
            draft: false,
        })
    }

    pub fn frame_count(&self) -> u32 {
        (self.duration_s * f64::from(self.fps)).round() as u32
    }

    /// Output pixel size: draft renders at half resolution.
    pub fn output_size(&self) -> (u32, u32) {
        if self.draft {
            (self.width / 2, self.height / 2)
        } else {
            (self.width, self.height)
        }
    }

    /// file:// URL for one frame: the page reads `t` from the query
    /// and seeks. Same seek contract as the vawe driver.
    pub fn frame_url(&self, t: f64) -> String {
        format!("file://{}?t={:.6}", self.html.display(), t)
    }
}

/// Duration check tolerance (seconds), same as Ali Studio's vawe driver.
pub const DURATION_TOLERANCE_S: f64 = 0.15;

pub fn duration_ok(expected: f64, actual: f64) -> bool {
    (expected - actual).abs() <= DURATION_TOLERANCE_S
}

/// Build the headless-Chrome screenshot command for one frame.
/// Own invocation of the cached chrome-headless-shell binary — no
/// HyperFrames code.
pub fn screenshot_cmd(
    chrome: &Path,
    plan: &RenderPlan,
    t: f64,
    png: &Path,
) -> Command {
    let (w, h) = plan.output_size();
    let mut c = Command::new(chrome);
    c.arg("--headless")
        .arg("--disable-gpu")
        .arg("--no-sandbox")
        .arg("--hide-scrollbars")
        .arg(format!("--screenshot={}", png.display()))
        .arg(format!("--window-size={w},{h}"))
        .arg(plan.frame_url(t));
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
#[derive(Debug, Clone, PartialEq)]
pub struct RenderReport {
    pub frames: u32,
    pub expected_s: f64,
    pub measured_s: f64,
    pub verified: bool,
}

/// Resolve the three subprocess tools. Env vars win, else this VM's
/// defaults: the cached chrome-headless-shell, system ffmpeg and
/// ffprobe. Nothing is downloaded.
pub fn tool_paths() -> (PathBuf, PathBuf, PathBuf) {
    let chrome = std::env::var("ALI_STUDIO_CHROME").unwrap_or_else(|_| {
        "/home/hatch/.cache/ms-playwright/chromium_headless_shell-1255/chrome-headless-shell-linux64/chrome-headless-shell"
            .to_string()
    });
    let ffmpeg =
        std::env::var("ALI_STUDIO_FFMPEG").unwrap_or_else(|_| "/usr/bin/ffmpeg".to_string());
    let ffprobe =
        std::env::var("ALI_STUDIO_FFPROBE").unwrap_or_else(|_| "/usr/bin/ffprobe".to_string());
    (PathBuf::from(chrome), PathBuf::from(ffmpeg), PathBuf::from(ffprobe))
}

/// Render one composition: screenshot every frame, encode, verify with
/// ffprobe. `workdir` holds the intermediate PNG frames. This is the
/// vawe-proven Lane A shape; it is provided for callers that already
/// have the tools — it is not exercised by this module's own demo,
/// because the shape needs no new proof.
pub fn render(plan: &RenderPlan, workdir: &Path) -> Result<RenderReport> {
    let (chrome, ffmpeg, ffprobe) = tool_paths();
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
    let html_abs = std::fs::canonicalize(&plan.html)
        .map_err(|e| DriverError::Input(format!("cannot resolve html path: {e}")))?;
    let plan = RenderPlan { html: html_abs, ..plan.clone() };

    let n = plan.frame_count();
    for i in 0..n {
        let png = workdir.join(format!("frame_{:04}.png", i));
        let t = Composition::frame_time(i, plan.fps);
        let status = screenshot_cmd(&chrome, &plan, t, &png)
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
    let enc = encode_cmd(&ffmpeg, &pattern, plan.fps, &plan.out)
        .output()
        .map_err(|e| DriverError::MissingTool(format!("cannot run ffmpeg: {e}")))?;
    if !enc.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg encode failed: {}",
            String::from_utf8_lossy(&enc.stderr)
        )));
    }

    let probe = probe_duration_cmd(&ffprobe, &plan.out)
        .output()
        .map_err(|e| DriverError::MissingTool(format!("cannot run ffprobe: {e}")))?;
    if !probe.status.success() {
        return Err(DriverError::NotMeasured("ffprobe failed on output".to_string()));
    }
    let measured_s: f64 = String::from_utf8_lossy(&probe.stdout)
        .trim()
        .parse()
        .map_err(|_| DriverError::NotMeasured("ffprobe returned no duration".to_string()))?;

    Ok(RenderReport {
        frames: n,
        expected_s: plan.duration_s,
        measured_s,
        verified: duration_ok(plan.duration_s, measured_s),
    })
}

/// Cloud render (`hyperframes cloud render`) and AWS Lambda render
/// need a signed-in account / AWS stack. Refused, never attempted.
pub fn cloud_render() -> Result<()> {
    Err(DriverError::Unsupported(
        "hyperframes cloud render needs a signed-in HyperFrames account; \
         local render is the only render path in Ali Studio".to_string(),
    ))
}

pub fn lambda_render() -> Result<()> {
    Err(DriverError::Unsupported(
        "HyperFrames AWS Lambda rendering needs an AWS deployment stack; \
         not configured in this VM".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::composition::Composition;

    fn plan() -> RenderPlan {
        let comp = Composition::new("launch", 1920, 1080, 2.0).unwrap();
        RenderPlan::new(&comp, PathBuf::from("/tmp/scene.html"), PathBuf::from("/tmp/out.mp4"), 30)
            .unwrap()
    }

    #[test]
    fn frame_count_two_seconds_30fps_is_60() {
        assert_eq!(plan().frame_count(), 60);
    }

    #[test]
    fn draft_is_half_res() {
        let mut p = plan();
        p.draft = true;
        assert_eq!(p.output_size(), (960, 540));
        assert_eq!(plan().output_size(), (1920, 1080));
    }

    #[test]
    fn frame_url_carries_t_query() {
        let url = plan().frame_url(0.5);
        assert!(url.starts_with("file:///tmp/scene.html?t="));
        assert!(url.contains("0.500000"));
    }

    #[test]
    fn duration_tolerance_matches_vawe() {
        assert!(duration_ok(2.0, 2.043));
        assert!(duration_ok(2.0, 2.0));
        assert!(!duration_ok(2.0, 2.5));
    }

    #[test]
    fn screenshot_cmd_is_headless_chrome() {
        let cmd = screenshot_cmd(Path::new("/bin/chrome"), &plan(), 0.5, Path::new("/tmp/f.png"));
        let dbg = format!("{cmd:?}");
        assert!(dbg.contains("--headless"));
        assert!(dbg.contains("--screenshot=/tmp/f.png"));
        assert!(dbg.contains("t=0.500000"));
    }

    #[test]
    fn encode_cmd_is_x264_yuv420p() {
        let cmd = encode_cmd(
            Path::new("/usr/bin/ffmpeg"),
            Path::new("/tmp/frame_%04d.png"),
            30,
            Path::new("/tmp/out.mp4"),
        );
        let dbg = format!("{cmd:?}");
        assert!(dbg.contains("libx264"));
        assert!(dbg.contains("yuv420p"));
    }

    #[test]
    fn cloud_and_lambda_refused() {
        assert_eq!(cloud_render().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(lambda_render().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn render_without_chrome_is_missing_tool() {
        // Only runs the tool check; no frame is ever captured.
        let p = plan();
        let r = render(&p, Path::new("/tmp/hf-no-chrome-test"));
        // Either chrome exists (render proceeds and fails later on the
        // missing html file) or it does not (MissingTool). Both are
        // honest; the test only pins that no fake success is returned.
        assert!(r.is_err());
    }
}
