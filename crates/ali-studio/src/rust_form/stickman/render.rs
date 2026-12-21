//! Lane A render plan for the Code Engine: a seekable scene is rendered
//! frame by frame (`pixels = f(frame)`) and muxed with ffmpeg. The plan is
//! data only — nothing is executed here.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Output aspect ratio. Both engines support 16:9 landscape and 9:16
/// portrait; each ratio is composed natively (SKILL.md dual-format gate).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AspectRatio {
    Landscape,
    Portrait,
}

impl AspectRatio {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "16:9" | "landscape" => Ok(Self::Landscape),
            "9:16" | "portrait" => Ok(Self::Portrait),
            other => Err(DriverError::Input(format!(
                "unknown aspect {other:?} (16:9 or 9:16)"
            ))),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Landscape => "16:9",
            Self::Portrait => "9:16",
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Landscape => (1920, 1080),
            Self::Portrait => (1080, 1920),
        }
    }
}

/// Exact frame count for a duration at an fps (rounded, like the other
/// Ali Studio Lane A drivers).
pub fn frame_count(duration_ms: u64, fps: u32) -> u64 {
    (duration_ms * u64::from(fps) + 500) / 1000
}

/// Time in seconds of a frame index (0-based).
pub fn t_at_frame(frame: u64, fps: u32) -> f64 {
    frame as f64 / fps as f64
}

/// The ffmpeg render plan for one stickman film (Code Engine only).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u64,
    pub duration_ms: u64,
    /// Ali Studio loudness target: -14 LUFS, peak <= -1 dBTP.
    pub loudness_lufs: f64,
    pub peak_db: f64,
    /// The exact ffmpeg command, as data. Never executed by this module.
    pub command: String,
}

impl RenderPlan {
    pub fn new(aspect: AspectRatio, duration_ms: u64, fps: u32) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "cannot render a zero-length film".to_string(),
            ));
        }
        if !matches!(fps, 24 | 25 | 30 | 60) {
            return Err(DriverError::Input(format!(
                "unsupported fps {fps} (24, 25, 30, 60)"
            )));
        }
        let (width, height) = aspect.dimensions();
        let frames = frame_count(duration_ms, fps);
        Ok(Self {
            width,
            height,
            fps,
            frames,
            duration_ms,
            loudness_lufs: -14.0,
            peak_db: -1.0,
            command: format!(
                "ffmpeg -framerate {fps} -i frames/frame_%04d.png -i audio.wav -c:v libx264 -pix_fmt yuv420p -r {fps} -c:a aac -loudnorm=I=-14:TP=-1:LRA=11 -movflags +faststart out.mp4"
            ),
        })
    }
}

/// Frame-count check against measured values. A missing measurement is
/// `NotMeasured`, never a fake pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameCheck {
    pub expected_frames: u64,
    pub measured_frames: Option<u64>,
}

impl FrameCheck {
    pub fn verified(&self) -> Result<bool> {
        match self.measured_frames {
            None => Err(DriverError::NotMeasured(
                "no measured frame count supplied".to_string(),
            )),
            Some(m) => Ok(m == self.expected_frames),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_math() {
        assert_eq!(frame_count(2000, 30), 60);
        assert_eq!(frame_count(60_000, 30), 1800);
        assert_eq!(frame_count(1000, 60), 60);
        assert!((t_at_frame(30, 30) - 1.0).abs() < 1e-9);
        assert!((t_at_frame(0, 30) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn aspect_dimensions() {
        assert_eq!(AspectRatio::Landscape.dimensions(), (1920, 1080));
        assert_eq!(AspectRatio::Portrait.dimensions(), (1080, 1920));
        assert_eq!(AspectRatio::parse("9:16").unwrap(), AspectRatio::Portrait);
        assert!(AspectRatio::parse("1:1").is_err());
    }

    #[test]
    fn render_plan_rejects_bad_input() {
        assert!(RenderPlan::new(AspectRatio::Landscape, 0, 30).is_err());
        assert!(RenderPlan::new(AspectRatio::Landscape, 2000, 29).is_err());
        let plan = RenderPlan::new(AspectRatio::Portrait, 2000, 30).unwrap();
        assert_eq!((plan.width, plan.height), (1080, 1920));
        assert_eq!(plan.frames, 60);
        assert_eq!(plan.loudness_lufs, -14.0);
        assert!(plan.command.contains("loudnorm=I=-14:TP=-1"));
    }

    #[test]
    fn frame_check_never_fakes_a_pass() {
        let check = FrameCheck {
            expected_frames: 60,
            measured_frames: None,
        };
        assert!(matches!(
            check.verified(),
            Err(DriverError::NotMeasured(_))
        ));
        let ok = FrameCheck {
            expected_frames: 60,
            measured_frames: Some(60),
        };
        assert_eq!(ok.verified().unwrap(), true);
        let bad = FrameCheck {
            expected_frames: 60,
            measured_frames: Some(59),
        };
        assert_eq!(bad.verified().unwrap(), false);
    }
}
