//! The Lane A scene contract for a GSAP-shaped motion plan.
//!
//! A scene is a timeline + frame rate + dimensions. It is seekable by
//! construction: every animated value is a pure function of frame. The
//! same limits as the rest of Ali Studio's Lane A apply: at most 20
//! animated elements, no render-time network fetch, assets vendored.

use super::timeline::Timeline;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One GSAP-shaped scene, ready for Ali Studio's Lane A driver
/// (seek + screenshot + ffmpeg).
#[derive(Debug, Clone)]
pub struct GsapSceneSpec {
    pub timeline: Timeline,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    /// Number of animated elements (tweens) in the scene.
    pub animated_elements: usize,
    /// True when the scene fetches anything at render time — forbidden.
    pub fetches_at_render: bool,
}

impl GsapSceneSpec {
    pub fn new(timeline: Timeline, fps: f64, width: u32, height: u32) -> Self {
        let animated_elements = timeline
            .children
            .iter()
            .filter(|c| matches!(c, super::timeline::TimelineChild::Tween(_)))
            .count();
        GsapSceneSpec {
            timeline,
            fps,
            width,
            height,
            animated_elements,
            fetches_at_render: false,
        }
    }

    /// Total frames of the scene.
    pub fn total_frames(&self) -> u32 {
        (self.timeline.total_duration_ms() / 1000.0 * self.fps).round() as u32
    }

    /// Enforce the Lane A contract. Any violation is an `Input` error.
    pub fn validate(&self) -> Result<()> {
        if !(self.fps > 0.0) || !self.fps.is_finite() {
            return Err(DriverError::Input(format!(
                "fps must be > 0, got {}",
                self.fps
            )));
        }
        if self.width == 0 || self.height == 0 {
            return Err(DriverError::Input(
                "scene dimensions must be non-zero".to_string(),
            ));
        }
        if self.timeline.total_duration_ms() <= 0.0 {
            return Err(DriverError::Input("scene timeline is empty".to_string()));
        }
        if self.animated_elements > 20 {
            return Err(DriverError::Input(format!(
                "Lane A allows at most 20 animated elements, got {}",
                self.animated_elements
            )));
        }
        if self.fetches_at_render {
            return Err(DriverError::Input(
                "Lane A forbids render-time network fetches; vendor assets locally".to_string(),
            ));
        }
        Ok(())
    }

    /// Value of a property at a frame — the seek contract itself.
    pub fn value_at_frame(&self, property: &str, frame: u32) -> Result<f64> {
        self.timeline.value_at_frame(property, frame, self.fps)
    }
}

/// A frame check, verified only from measured values.
#[derive(Debug, Clone, PartialEq)]
pub struct GsapFrameCheck {
    pub frame: u32,
    pub expected_frames: u32,
    pub measured_frames: Option<u32>,
}

impl GsapFrameCheck {
    /// Verified only when a measurement exists and matches. Missing
    /// measurement is `NotMeasured`, never a fake pass.
    pub fn verified(&self) -> Result<bool> {
        match self.measured_frames {
            Some(m) => Ok(m == self.expected_frames),
            None => Err(DriverError::NotMeasured(format!(
                "frame {} has no measured frame count",
                self.frame
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ease::Ease;
    use super::super::timeline::Position;
    use super::super::tween::Tween;
    use super::*;

    fn scene() -> GsapSceneSpec {
        let mut tl = Timeline::new();
        tl.add(
            Tween::new("x", 0.0, 100.0, 1000.0, Ease::None).unwrap(),
            Position::At(0.0),
        )
        .unwrap();
        GsapSceneSpec::new(tl, 30.0, 1920, 1080)
    }

    #[test]
    fn valid_scene() {
        let s = scene();
        assert!(s.validate().is_ok());
        assert_eq!(s.total_frames(), 30);
        assert!((s.value_at_frame("x", 15).unwrap() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn limits_enforced() {
        let mut s = scene();
        s.fps = 0.0;
        assert!(s.validate().is_err());
        let mut s = scene();
        s.width = 0;
        assert!(s.validate().is_err());
        let mut s = scene();
        s.animated_elements = 21;
        assert!(s.validate().is_err());
        let mut s = scene();
        s.fetches_at_render = true;
        assert!(s.validate().is_err());
    }

    #[test]
    fn frame_check_needs_measurement() {
        let c = GsapFrameCheck {
            frame: 0,
            expected_frames: 30,
            measured_frames: None,
        };
        assert!(c.verified().is_err());
        let c = GsapFrameCheck {
            frame: 0,
            expected_frames: 30,
            measured_frames: Some(30),
        };
        assert_eq!(c.verified().unwrap(), true);
        let c = GsapFrameCheck {
            frame: 0,
            expected_frames: 30,
            measured_frames: Some(29),
        };
        assert_eq!(c.verified().unwrap(), false);
    }
}
