//! Lane A scene spec + frame check.
//!
//! Ali Studio's motion lane renders a scene as `pixels = f(frame)`: a
//! seekable HTML scene is screenshotted once per frame and muxed with
//! ffmpeg. This module enforces that contract on the spec and checks the
//! render from measured values only — never asserted.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, SceneSpec};

/// Validate a motion-design scene against the shared Lane A
/// `SceneSpec` plus this skill's own limits (size, fps, duration,
/// at most 20 animated elements). The shared `SceneSpec::validate`
/// covers the Lane A contract (seekable, no render-time fetch,
/// vendored assets); this adds the motion-design-specific checks.
/// The scene's own `SceneSpec` struct is gone (Agent T dedup) — the
/// shared one in `rust_form/mod.rs` is the only `SceneSpec`.
pub fn validate_motion_scene(spec: &SceneSpec) -> Result<()> {
    spec.validate()?;
    let (w, h) = match (spec.width, spec.height) {
        (Some(w), Some(h)) => (w, h),
        _ => {
            return Err(DriverError::Input(
                "motion scene needs width and height (use the preset size)".to_string(),
            ))
        }
    };
    if w == 0 || h == 0 {
        return Err(DriverError::Input(
            "scene width and height must be > 0".to_string(),
        ));
    }
    if spec.fps == 0 || spec.fps > 120 {
        return Err(DriverError::Input(
            "scene fps must be between 1 and 120".to_string(),
        ));
    }
    if spec.duration_ms() == 0 {
        return Err(DriverError::Input(
            "scene duration_ms must be > 0".to_string(),
        ));
    }
    if spec.animated_elements > 20 {
        return Err(DriverError::Input(
            "scene has more than 20 animated elements per viewport (quality limit)".to_string(),
        ));
    }
    Ok(())
}

/// A frame check computed from MEASURED values only (ffprobe / frame hashes
/// supplied by the caller). Nothing is asserted: without measurements the
/// check reports `NotMeasured`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrameCheck {
    /// Frames actually rendered (measured).
    pub frames_rendered: Option<u64>,
    /// Duration actually measured in the output file, in ms.
    pub measured_duration_ms: Option<u64>,
    /// Frames per second actually measured in the output file.
    pub measured_fps: Option<u32>,
    /// True when consecutive frames were verified to differ where the
    /// scene moves (measured, e.g. by frame hash).
    pub frames_differ: Option<bool>,
}

impl FrameCheck {
    pub fn new() -> Self {
        Self {
            frames_rendered: None,
            measured_duration_ms: None,
            measured_fps: None,
            frames_differ: None,
        }
    }

    /// True only when every measured value matches the spec. A missing
    /// measurement is NOT a pass — it is `NotMeasured`.
    pub fn verified(&self, spec: &SceneSpec) -> Result<bool> {
        let frames = self.frames_rendered.ok_or_else(|| {
            DriverError::NotMeasured("no frame count measured for this render".to_string())
        })?;
        let duration = self.measured_duration_ms.ok_or_else(|| {
            DriverError::NotMeasured("no output duration measured for this render".to_string())
        })?;
        let fps = self.measured_fps.ok_or_else(|| {
            DriverError::NotMeasured("no output fps measured for this render".to_string())
        })?;
        let differ = self.frames_differ.ok_or_else(|| {
            DriverError::NotMeasured(
                "frames were not compared, so motion cannot be confirmed".to_string(),
            )
        })?;
        let expected = spec.frame_count();
        let frame_ok = frames >= expected.saturating_sub(1) && frames <= expected + 1;
        let duration_ok = duration.abs_diff(spec.duration_ms()) <= 150;
        let fps_ok = fps == spec.fps;
        Ok(frame_ok && duration_ok && fps_ok && differ)
    }
}

impl Default for FrameCheck {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> SceneSpec {
        let mut s = SceneSpec::from_range("card-entrance", 0, 2000, 30).unwrap();
        s.width = Some(1920);
        s.height = Some(1080);
        s.transform_only_primary = true;
        s.reduced_motion_alternative = true;
        s.animated_elements = 3;
        s
    }

    #[test]
    fn valid_spec_passes() {
        assert!(validate_motion_scene(&spec()).is_ok());
        assert_eq!(spec().frame_count(), 60);
    }

    #[test]
    fn wall_clock_scene_is_refused() {
        let mut s = spec();
        s.seekable = false;
        assert_eq!(
            validate_motion_scene(&s).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn network_fetch_scene_is_refused() {
        let mut s = spec();
        s.fetches_at_render = true;
        assert_eq!(
            validate_motion_scene(&s).unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn too_many_animated_elements_is_refused() {
        let mut s = spec();
        s.animated_elements = 21;
        assert_eq!(validate_motion_scene(&s).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn frame_check_passes_on_matching_measurements() {
        let check = FrameCheck {
            frames_rendered: Some(60),
            measured_duration_ms: Some(2000),
            measured_fps: Some(30),
            frames_differ: Some(true),
        };
        assert_eq!(check.verified(&spec()).unwrap(), true);
    }

    #[test]
    fn frame_check_without_measurements_is_not_measured() {
        let check = FrameCheck::new();
        assert_eq!(
            check.verified(&spec()).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn frame_check_fails_on_static_frames() {
        let check = FrameCheck {
            frames_rendered: Some(60),
            measured_duration_ms: Some(2000),
            measured_fps: Some(30),
            frames_differ: Some(false),
        };
        assert_eq!(check.verified(&spec()).unwrap(), false);
    }
}
