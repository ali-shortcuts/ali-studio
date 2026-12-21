//! Render plan + frame check for the lottie-web Lane A render.
//!
//! The render itself is: headless Chrome loads a scene page that vendors
//! `lottie_light.js` locally, calls `goToAndStop(frame, true)` per output
//! frame, screenshots, and ffmpeg encodes the frames. This module builds
//! that plan as data (the exact ffmpeg command is a string, never
//! executed here) and verifies a finished render only from caller-supplied
//! measurements.

use super::doc::LottieDoc;
use crate::driver_common::DriverError;
use crate::rust_form::Result;
use super::player::{Build, Renderer};

/// A complete Lane A render plan for one Lottie document.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    /// Frames to render, in order (whole frames, `ip`-relative).
    pub frames: Vec<u32>,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub renderer: Renderer,
    /// Always a light build in this form.
    pub build: Build,
    /// ffmpeg command as data (never executed by this module).
    pub ffmpeg_command: String,
}

impl RenderPlan {
    /// Build a plan for every frame of the document at its own fps.
    ///
    /// `output_path` is the MP4 the ffmpeg command would write.
    /// `frame_pattern` is the screenshot glob, e.g. `frame_%04d.png`.
    pub fn for_document(
        doc: &LottieDoc,
        renderer: Renderer,
        output_path: &str,
        frame_pattern: &str,
    ) -> Result<RenderPlan> {
        if !doc.light_safe() {
            return Err(DriverError::Unsupported(
                "lottie document is not light-safe (expressions or remote assets); \
                 refusing a light-build render plan".to_string(),
            ));
        }
        let frames: Vec<u32> = (doc.in_point as u32..doc.out_point as u32).collect();
        if frames.is_empty() {
            return Err(DriverError::Input("lottie document has no frames to render".to_string()));
        }
        let ffmpeg_command = format!(
            "ffmpeg -y -framerate {} -i {} -c:v libx264 -pix_fmt yuv420p -r {} {}",
            doc.fps, frame_pattern, doc.fps, output_path
        );
        Ok(RenderPlan {
            frames,
            fps: doc.fps,
            width: doc.width,
            height: doc.height,
            renderer,
            build: Build::Light,
            ffmpeg_command,
        })
    }

    /// Duration in milliseconds the plan covers.
    pub fn duration_ms(&self) -> f64 {
        if self.fps <= 0.0 {
            0.0
        } else {
            self.frames.len() as f64 / self.fps * 1000.0
        }
    }
}

/// Verification of a finished render, from measurements only.
///
/// A render is `verified` only when the caller supplies a measured
/// duration (and frame count) that matches the plan within tolerance.
/// No measurement → `NotMeasured`, never a guessed pass.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameCheck {
    pub expected_frames: u32,
    pub expected_duration_ms: f64,
    pub measured_frames: Option<u32>,
    pub measured_duration_ms: Option<f64>,
    /// Tolerance for the duration comparison (Ali Studio uses 150 ms).
    pub tolerance_ms: f64,
}

impl FrameCheck {
    pub fn new(expected_frames: u32, expected_duration_ms: f64) -> FrameCheck {
        FrameCheck {
            expected_frames,
            expected_duration_ms,
            measured_frames: None,
            measured_duration_ms: None,
            tolerance_ms: 150.0,
        }
    }

    pub fn with_measurements(mut self, frames: u32, duration_ms: f64) -> FrameCheck {
        self.measured_frames = Some(frames);
        self.measured_duration_ms = Some(duration_ms);
        self
    }

    /// True only when both measurements exist and match the plan.
    pub fn verified(&self) -> Result<bool> {
        let (Some(frames), Some(duration)) = (self.measured_frames, self.measured_duration_ms)
        else {
            return Err(DriverError::NotMeasured(
                "frame check needs measured frame count and duration; none supplied".to_string(),
            ));
        };
        if frames != self.expected_frames {
            return Ok(false);
        }
        Ok((duration - self.expected_duration_ms).abs() <= self.tolerance_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::doc::LottieDoc;

    fn doc() -> LottieDoc {
        LottieDoc::parse(super::super::doc::MINIMAL_JSON).unwrap()
    }

    #[test]
    fn plan_covers_every_frame() {
        let plan =
            RenderPlan::for_document(&doc(), Renderer::Svg, "out.mp4", "frame_%04d.png").unwrap();
        assert_eq!(plan.frames.len(), 60);
        assert_eq!(plan.frames[0], 0);
        assert_eq!(plan.frames[59], 59);
        assert_eq!(plan.duration_ms(), 2000.0);
        assert!(plan.ffmpeg_command.contains("frame_%04d.png"));
        assert!(plan.ffmpeg_command.contains("out.mp4"));
    }

    #[test]
    fn plan_refuses_non_light_safe_document() {
        let json = r#"{"v": "5.7.4", "fr": 30, "ip": 0, "op": 60, "w": 640, "h": 360,
            "layers": [{"ks": {"o": {"a": 1, "k": [{"t": 0, "s": [100], "x": "effect('Slider')"}]}}}]}"#;
        let d = LottieDoc::parse(json).unwrap();
        let err = RenderPlan::for_document(&d, Renderer::Svg, "out.mp4", "f.png").unwrap_err();
        assert!(matches!(err, DriverError::Unsupported(_)));
    }

    #[test]
    fn frame_check_passes_on_matching_measurements() {
        let check = FrameCheck::new(60, 2000.0).with_measurements(60, 2000.0);
        assert_eq!(check.verified().unwrap(), true);
    }

    #[test]
    fn frame_check_fails_on_wrong_frame_count() {
        let check = FrameCheck::new(60, 2000.0).with_measurements(59, 2000.0);
        assert_eq!(check.verified().unwrap(), false);
    }

    #[test]
    fn frame_check_fails_outside_tolerance() {
        let check = FrameCheck::new(60, 2000.0).with_measurements(60, 2200.0);
        assert_eq!(check.verified().unwrap(), false);
    }

    #[test]
    fn frame_check_without_measurements_is_not_measured() {
        let check = FrameCheck::new(60, 2000.0);
        let err = check.verified().unwrap_err();
        assert!(matches!(err, DriverError::NotMeasured(_)));
    }
}
