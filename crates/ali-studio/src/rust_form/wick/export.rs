//! Export plan for the Wick-shaped workflow (merge round 13 prep).
//!
//! A validated plan only: preset + exact ffmpeg command as data,
//! never executed by this shape. Delivery is verified only from a
//! caller-supplied measured duration.
//!
//! DEDUP at merge: the work dir's local `ExportPreset` is dropped;
//! plans carry the crate's single `tools::export::Preset`
//! (`lookup_preset`; reels 90 s / shorts 180 s / tiktok 600 s).
//! Note the kind change: the work dir's unknown-preset error was
//! `Input`; `lookup_preset` refuses an unknown preset as
//! `Unsupported`, and the wrapper keeps that.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::Preset;

/// A validated export plan: the exact ffmpeg command as data.
#[derive(Debug, Clone, PartialEq)]
pub struct WickExportPlan {
    pub preset: Preset,
    pub fps: u32,
    pub frames: u32,
    pub duration_ms: u64,
    pub loudness_lufs: f64,
    /// Exact ffmpeg command as data; never executed by this shape.
    pub ffmpeg_command: String,
}

impl WickExportPlan {
    pub fn new(preset: Preset, fps: u32, frames: u32, duration_ms: u64) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::NotMeasured(
                "project duration is zero frames".to_string(),
            ));
        }
        let cap_ms = (preset.duration_cap_s * 1000.0) as u64;
        if duration_ms > cap_ms {
            return Err(DriverError::Input(format!(
                "duration {duration_ms} ms exceeds {:?} cap of {cap_ms} ms",
                preset.name
            )));
        }
        let (w, h) = (preset.width, preset.height);
        let ffmpeg_command = format!(
            "ffmpeg -framerate {fps} -i frame_%05d.png -vf scale={w}:{h} \
             -af loudnorm=I=-14:TP=-1:LRA=11 -c:v libx264 -pix_fmt yuv420p out.mp4"
        );
        Ok(Self {
            preset,
            fps,
            frames,
            duration_ms,
            loudness_lufs: -14.0,
            ffmpeg_command,
        })
    }

    /// Verify against a caller-supplied measured duration (±150 ms).
    /// `None` means unmeasured -> `NotMeasured`, never guessed; a
    /// measurement that disagrees is also `NotMeasured` (work-dir
    /// semantics preserved).
    pub fn verify(&self, measured_ms: Option<u64>) -> Result<()> {
        let measured = measured_ms.ok_or_else(|| {
            DriverError::NotMeasured(
                "delivery needs a measured duration; none supplied".to_string(),
            )
        })?;
        if measured.abs_diff(self.duration_ms) > 150 {
            return Err(DriverError::NotMeasured(format!(
                "measured {measured} ms differs from planned {} ms by more than 150 ms",
                self.duration_ms
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::export::lookup_preset;

    #[test]
    fn plan_caps_and_command() {
        let plan = WickExportPlan::new(lookup_preset("reels").unwrap(), 12, 12, 1000).unwrap();
        assert_eq!((plan.preset.width, plan.preset.height), (1080, 1920));
        assert_eq!(plan.loudness_lufs, -14.0);
        assert!(plan.ffmpeg_command.contains("loudnorm=I=-14"));
        assert!(plan.verify(Some(1000)).is_ok());
        assert_eq!(plan.verify(None).unwrap_err().mcp_kind(), "not_measured");
        assert_eq!(plan.verify(Some(5000)).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn over_cap_and_zero_duration_refused() {
        let reels = lookup_preset("reels").unwrap();
        assert_eq!(
            WickExportPlan::new(reels, 12, 2000, 90_001).unwrap_err().mcp_kind(),
            "input"
        );
        assert_eq!(
            WickExportPlan::new(reels, 12, 0, 0).unwrap_err().mcp_kind(),
            "not_measured"
        );
        assert_eq!(lookup_preset("prores").unwrap_err().mcp_kind(), "unsupported");
    }
}
