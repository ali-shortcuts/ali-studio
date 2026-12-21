//! The motlab scene-page contract, as data.
//!
//! A scene page is plain HTML with a `<canvas id="c">` and three things:
//! `renderAt(t)` draws the frame at `t` seconds (and may be async),
//! `TOTAL` is the length in seconds, and `ready` is a promise that
//! resolves when fonts and assets are loaded. Everything visible is a
//! function of time, so preview, stills and render draw the same frames.
//!
//! Frame math (motlab's own rule, re-expressed here): the frame count is
//! `round(TOTAL * fps)` and frame `f` is drawn at `t = f / fps`. The
//! renderer never edits the page; a runtime drives it. This is exactly
//! Ali Studio Lane A's seek contract, which is why motlab maps onto
//! Lane A 1:1.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One scene page: a canvas page driven by `renderAt(t)`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScenePage {
    /// Path to the scene page, relative to the project folder.
    pub path: String,
    /// `TOTAL`: the scene length in seconds. Must be > 0.
    pub total_s: f64,
    /// Canvas width in pixels. All scenes in a project share one size.
    pub width: u32,
    /// Canvas height in pixels.
    pub height: u32,
}

impl ScenePage {
    pub fn new(path: impl Into<String>, total_s: f64, width: u32, height: u32) -> Self {
        Self {
            path: path.into(),
            total_s,
            width,
            height,
        }
    }

    /// Validate the page contract: positive length and a real canvas size.
    pub fn validate(&self) -> Result<()> {
        if !(self.total_s > 0.0) {
            return Err(DriverError::Input(format!(
                "scene {}: TOTAL must be > 0, got {}",
                self.path, self.total_s
            )));
        }
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input(format!(
                "scene {}: canvas size must be non-zero, got {}x{}",
                self.path, self.width, self.height
            )));
        }
        Ok(())
    }

    /// Frame count at this fps: `round(TOTAL * fps)`.
    pub fn frame_count(&self, fps: u32) -> u32 {
        (self.total_s * fps as f64).round() as u32
    }

    /// Time of frame `f` at this fps: `t = f / fps`. Refused out of range.
    pub fn time_at_frame(&self, frame: u32, fps: u32) -> Result<f64> {
        if frame >= self.frame_count(fps) {
            return Err(DriverError::Input(format!(
                "scene {}: frame {} out of range ({} frames at {} fps)",
                self.path,
                frame,
                self.frame_count(fps),
                fps
            )));
        }
        Ok(frame as f64 / fps as f64)
    }

    /// Duration in milliseconds, rounded.
    pub fn duration_ms(&self) -> u64 {
        (self.total_s * 1000.0).round() as u64
    }
}

/// A frame check: computed from MEASURED values only. A missing
/// measurement is `NotMeasured`, never a fake pass.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrameCheck {
    pub expected_frames: u32,
    pub measured_frames: Option<u32>,
    pub expected_duration_s: f64,
    pub measured_duration_s: Option<f64>,
}

impl FrameCheck {
    pub fn new(expected_frames: u32, expected_duration_s: f64) -> Self {
        Self {
            expected_frames,
            measured_frames: None,
            expected_duration_s,
            measured_duration_s: None,
        }
    }

    pub fn with_measured(mut self, frames: u32, duration_s: f64) -> Self {
        self.measured_frames = Some(frames);
        self.measured_duration_s = Some(duration_s);
        self
    }

    /// True only when both measured values match the plan (frames exact,
    /// duration within 150 ms — Ali Studio's verify tolerance).
    pub fn verified(&self) -> Result<bool> {
        let frames = self
            .measured_frames
            .ok_or_else(|| DriverError::NotMeasured("frame count not measured".to_string()))?;
        let duration = self
            .measured_duration_s
            .ok_or_else(|| DriverError::NotMeasured("duration not measured".to_string()))?;
        Ok(frames == self.expected_frames && (duration - self.expected_duration_s).abs() <= 0.15)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_count_rounds_total_times_fps() {
        let page = ScenePage::new("scenes/01.html", 3.5, 1920, 1080);
        assert_eq!(page.frame_count(30), 105);
        assert_eq!(page.frame_count(24), 84);
    }

    #[test]
    fn frame_time_is_frame_over_fps() {
        let page = ScenePage::new("scenes/01.html", 2.5, 1920, 1080);
        assert_eq!(page.time_at_frame(0, 30).unwrap(), 0.0);
        assert!((page.time_at_frame(30, 30).unwrap() - 1.0).abs() < 1e-9);
        assert!(page.time_at_frame(75, 30).is_err());
    }

    #[test]
    fn invalid_page_refused() {
        assert!(ScenePage::new("s.html", 0.0, 1920, 1080)
            .validate()
            .is_err());
        assert!(ScenePage::new("s.html", 1.0, 0, 1080).validate().is_err());
        assert!(ScenePage::new("s.html", 1.0, 1920, 1080).validate().is_ok());
    }

    #[test]
    fn frame_check_needs_measurements() {
        let check = FrameCheck::new(105, 3.5);
        assert!(check.verified().is_err());
        assert!(check.clone().with_measured(105, 3.5).verified().unwrap());
        assert!(!check.with_measured(104, 3.5).verified().unwrap());
    }
}
