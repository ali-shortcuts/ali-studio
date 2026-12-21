//! Render Animation plan as data: PNG sequence first, then encode.
//! This shape produces no media; encoding happens only via the
//! existing Ali Studio engine on caller-supplied frames.
//!
//! Rust-form workflow shape only — NOT a port of Krita's code
//! (GPL-3.0-only, reference only).
//!
//! DEDUP at merge: the work dir's local `Error` / `Result` are
//! dropped for `driver_common::DriverError` via
//! `crate::rust_form::Result`. No `lookup_preset`: the merge
//! checklist names no export preset for this shape — the plan's
//! own video caps (<=1920px / <=30fps, transparent video refused)
//! are the contract, not the reels/shorts/tiktok presets.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFormat {
    Gif,
    Mp4,
    Mkv,
    WebM,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Bicubic,
    NearestNeighbour,
}

/// Render Animation plan as data: PNG sequence first, then encode.
/// This shape produces no media; encoding happens only via the existing
/// Ali Studio engine on caller-supplied frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderPlan {
    pub first_frame: u32,
    pub last_frame: u32,
    pub width_px: u32,
    pub height_px: u32,
    pub fps: u32,
    pub sequence_only: bool,
    pub only_unique_frames: bool,
    pub video_format: VideoFormat,
    pub scaling_filter: Filter,
    pub include_audio: bool,
    pub delete_sequence_after: bool,
    pub transparent_video: bool,
}

impl RenderPlan {
    pub fn validate(&self) -> Result<()> {
        if self.last_frame < self.first_frame {
            return Err(DriverError::Input(
                "render plan last_frame < first_frame".to_string(),
            ));
        }
        if self.width_px == 0 || self.height_px == 0 || self.fps == 0 {
            return Err(DriverError::Input(
                "render plan dimensions/fps must be > 0".to_string(),
            ));
        }
        if self.transparent_video && !self.sequence_only {
            return Err(DriverError::Input(
                "transparent video renders black; export PNG sequence and composite elsewhere"
                    .to_string(),
            ));
        }
        if !self.sequence_only {
            // Manual support warning: >1920px / >30fps video is fragile.
            // Refused as Input, never silently downgraded.
            if self.width_px > 1920 || self.height_px > 1920 {
                return Err(DriverError::Input(
                    "video width/height above 1920px not supported; use sequence_only".to_string(),
                ));
            }
            if self.fps > 30 {
                return Err(DriverError::Input(
                    "video fps above 30 not supported; use sequence_only".to_string(),
                ));
            }
        }
        Ok(())
    }

    pub fn frame_count(&self) -> u32 {
        self.last_frame - self.first_frame + 1
    }

    pub fn duration_ms(&self) -> u64 {
        self.frame_count() as u64 * 1000 / self.fps as u64
    }

    /// Plan-level memory guard: frames × W × H × 4 × layers.
    pub fn estimate_ram_bytes(&self, layers: u32) -> u64 {
        self.frame_count() as u64
            * self.width_px as u64
            * self.height_px as u64
            * 4
            * layers.max(1) as u64
    }

    pub fn check_memory(&self, layers: u32, budget_bytes: Option<u64>) -> Result<u64> {
        let est = self.estimate_ram_bytes(layers);
        match budget_bytes {
            None => Err(DriverError::NotMeasured(format!(
                "memory estimate {est} bytes is NotMeasured until a caller budget is supplied"
            ))),
            Some(b) if est > b => Err(DriverError::Input(format!(
                "estimated RAM {est} bytes exceeds budget {b}; mitigations: merge layers, crop to canvas, grayscale B/W layers, work smaller"
            ))),
            Some(_) => Ok(est),
        }
    }

    pub fn encode(&self) -> Result<()> {
        Err(DriverError::Unsupported("no frames exist in this shape; encode only via existing engine on caller-supplied media".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> RenderPlan {
        RenderPlan {
            first_frame: 0,
            last_frame: 119,
            width_px: 1280,
            height_px: 720,
            fps: 12,
            sequence_only: false,
            only_unique_frames: false,
            video_format: VideoFormat::Mp4,
            scaling_filter: Filter::Bicubic,
            include_audio: false,
            delete_sequence_after: false,
            transparent_video: false,
        }
    }

    #[test]
    fn valid_plan_duration_and_memory() {
        let p = plan();
        p.validate().unwrap();
        assert_eq!(p.frame_count(), 120);
        assert_eq!(p.duration_ms(), 10_000);
        assert_eq!(p.estimate_ram_bytes(2), 120 * 1280 * 720 * 4 * 2);
        assert!(p.check_memory(2, Some(u64::MAX)).is_ok());
        assert_eq!(p.check_memory(2, Some(1)).unwrap_err().mcp_kind(), "input");
        assert_eq!(
            p.check_memory(2, None).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn refuses_oversize_video_and_transparent_video() {
        let mut p = plan();
        p.width_px = 3840;
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
        p.sequence_only = true;
        p.validate().unwrap(); // sequence may exceed video caps
        let mut q = plan();
        q.transparent_video = true;
        assert!(q.validate().is_err());
        assert_eq!(plan().encode().unwrap_err().mcp_kind(), "unsupported");
    }
}
