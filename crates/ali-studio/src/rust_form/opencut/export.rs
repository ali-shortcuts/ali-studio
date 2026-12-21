//! Export plans with Ali Studio's caps (Agent AE, round 12).
//!
//! OpenCut exports to web/desktop/mobile from one codebase. Here export
//! is a validated plan (preset + exact ffmpeg command as data, never
//! executed) plus a delivery receipt verified only from caller-supplied
//! measured durations.
//!
//! Rust-form workflow shape only — NOT a port of OpenCut's code (MIT).
//!
//! DEDUP at merge: the work dir's local `ExportPreset` is dropped;
//! export plans carry the crate's single `tools::export::Preset`
//! (`lookup_preset`; reels 90 s / shorts 180 s / tiktok 600 s). Note
//! the kind change: the work dir's unknown-preset error was `Input`;
//! `lookup_preset` refuses an unknown preset as `Unsupported` (its
//! message names the implemented presets), and the wrapper keeps that.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::Preset;

/// A validated export plan: the exact ffmpeg command as data.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: Preset,
    pub duration_ms: u64,
    pub ffmpeg_command: String,
}

impl ExportPlan {
    pub fn new(preset: Preset, sources: &[String], duration_ms: u64) -> Result<Self> {
        if sources.is_empty() {
            return Err(DriverError::Input(
                "export needs at least one source clip".to_string(),
            ));
        }
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "export duration must be > 0".to_string(),
            ));
        }
        let cap_ms = (preset.duration_cap_s * 1000.0) as u64;
        if duration_ms > cap_ms {
            return Err(DriverError::Input(format!(
                "duration {} ms exceeds {:?} cap of {} ms",
                duration_ms, preset.name, cap_ms
            )));
        }
        let (w, h) = (preset.width, preset.height);
        let inputs: Vec<String> = sources.iter().map(|s| format!("-i {s}")).collect();
        let ffmpeg_command = format!(
            "ffmpeg {} -filter_complex \"[0:v]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}[v]\" -map \"[v]\" -c:v libx264 -pix_fmt yuv420p -r 30 -c:a aac -b:a 128k -ar 44100 -ac 2 -af loudnorm=I=-14:TP=-1:LRA=11 out.mp4",
            inputs.join(" ")
        );
        Ok(Self { preset, duration_ms, ffmpeg_command })
    }

    /// Verify against a caller-supplied measured duration (±150 ms).
    /// `None` means unmeasured -> `NotMeasured`, never guessed.
    pub fn verify(&self, measured_ms: Option<u64>) -> Result<bool> {
        let measured = measured_ms
            .ok_or_else(|| DriverError::NotMeasured(
                "no measured duration supplied; verify needs a real measurement".to_string(),
            ))?;
        let diff = self.duration_ms.abs_diff(measured);
        Ok(diff <= 150)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::export::lookup_preset;

    #[test]
    fn reels_cap_enforced() {
        let reels = lookup_preset("reels").unwrap();
        assert!(ExportPlan::new(reels, &["a.mp4".to_string()], 90_000).is_ok());
        assert!(ExportPlan::new(reels, &["a.mp4".to_string()], 90_001).is_err());
    }

    #[test]
    fn unknown_preset_refused() {
        // lookup_preset refuses an unknown preset as Unsupported (see
        // the module doc note); the plan itself never sees one.
        assert_eq!(lookup_preset("4k").unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(lookup_preset("shorts").unwrap().name, "shorts");
    }

    #[test]
    fn verify_needs_measurement() {
        let shorts = lookup_preset("shorts").unwrap();
        let plan = ExportPlan::new(shorts, &["a.mp4".to_string()], 4000).unwrap();
        assert!(plan.verify(None).is_err());
        assert!(plan.verify(Some(4050)).unwrap());
        assert!(!plan.verify(Some(5000)).unwrap());
        assert!(plan.ffmpeg_command.contains("loudnorm=I=-14"));
    }
}
