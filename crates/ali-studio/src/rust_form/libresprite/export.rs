//! Export plans as data (merge round 13 prep): a vertical-preset
//! Lane A plan (exact ffmpeg command, never executed) and a
//! sprite-sheet plan (columns/rows/sheet size + data file name).
//! No GIF encoder, no `.ase` writer, no pixel drawing.
//!
//! Rust-form workflow shape only — NOT a port of LibreSprite's
//! code (GPL-2.0-only, reference only).
//!
//! DEDUP at merge: the work dir's local `ExportPreset` enum
//! (reels/shorts/tiktok with its own caps) is dropped; export
//! plans carry the crate's single `tools::export::Preset`,
//! resolved by the wrapper via `tools::export::lookup_preset`
//! (reels 90 s / shorts 180 s / tiktok 600 s, all 1080x1920).
//! The work dir already refused an unknown preset as
//! `Unsupported`, matching `lookup_preset` — no kind change.
//! The caller-chosen integer upscale is recorded, never invented.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::Preset;

use super::project::SpriteProject;

/// A validated export plan: preset + exact ffmpeg command as data.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: Preset,
    pub width: u32,
    pub height: u32,
    pub loudness_lufs: f32,
    pub duration_ms: u64,
    pub frame_count: usize,
    /// Caller-chosen integer upscale of the sprite canvas,
    /// recorded, never invented.
    pub upscale: u32,
    /// Lane A render command as data; never executed by this module.
    /// Nearest-neighbour scaling keeps pixel art crisp.
    pub ffmpeg_command: String,
}

/// Sprite-sheet layout as data only; no sheet is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpriteSheetPlan {
    pub columns: usize,
    pub rows: usize,
    pub sheet_width: u32,
    pub sheet_height: u32,
    pub frame_count: usize,
    /// Data file describing the sheet, as a plan only.
    pub data_file: String,
}

impl SpriteProject {
    pub fn export_plan(&self, preset: Preset, upscale: u32) -> Result<ExportPlan> {
        self.validate()?;
        if upscale == 0 {
            return Err(DriverError::Input("upscale must be >= 1".to_string()));
        }
        let duration_ms = self.total_duration_ms();
        let cap_ms = (preset.duration_cap_s * 1000.0) as u64;
        if duration_ms > cap_ms {
            return Err(DriverError::Input(format!(
                "sprite duration {duration_ms} ms exceeds the {} cap of {cap_ms} ms",
                preset.name
            )));
        }
        Ok(ExportPlan {
            preset,
            width: preset.width,
            height: preset.height,
            loudness_lufs: -14.0,
            duration_ms,
            frame_count: self.frames.len(),
            upscale,
            ffmpeg_command: format!(
                "ffmpeg -framerate {} -i frame_%04d.png -vf scale={}:{}:flags=neighbor -c:v libx264 -pix_fmt yuv420p out.mp4",
                self.fps_hint, preset.width, preset.height
            ),
        })
    }

    pub fn sprite_sheet_plan(&self, columns: usize) -> Result<SpriteSheetPlan> {
        self.validate()?;
        if columns == 0 || columns > self.frames.len() {
            return Err(DriverError::Input(format!(
                "sprite sheet columns must be in 1..={}",
                self.frames.len()
            )));
        }
        let rows = self.frames.len().div_ceil(columns);
        Ok(SpriteSheetPlan {
            columns,
            rows,
            sheet_width: self.canvas.width * columns as u32,
            sheet_height: self.canvas.height * rows as u32,
            frame_count: self.frames.len(),
            data_file: "spritesheet.json".to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::rust_form::libresprite::project::{test_dir, test_project};
    use crate::tools::export::lookup_preset;

    #[test]
    fn export_and_sheet_plans() {
        let dir = test_dir("export");
        let p = test_project(&dir);
        let plan = p.export_plan(lookup_preset("reels").unwrap(), 4).unwrap();
        assert_eq!(plan.duration_ms, 900);
        assert_eq!((plan.width, plan.height), (1080, 1920));
        assert_eq!(plan.preset.name, "reels");
        assert_eq!(plan.upscale, 4);
        assert!(plan.ffmpeg_command.contains("flags=neighbor"));
        assert_eq!(
            p.export_plan(lookup_preset("reels").unwrap(), 0)
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
        // lookup_preset refuses an unknown preset as Unsupported,
        // exactly as the work dir's ExportPreset::parse did.
        assert_eq!(
            lookup_preset("prores").unwrap_err().mcp_kind(),
            "unsupported"
        );
        let sheet = p.sprite_sheet_plan(2).unwrap();
        assert_eq!((sheet.columns, sheet.rows), (2, 2));
        assert_eq!((sheet.sheet_width, sheet.sheet_height), (64, 64));
        assert_eq!(p.sprite_sheet_plan(5).unwrap_err().mcp_kind(), "input");
        assert_eq!(p.sprite_sheet_plan(0).unwrap_err().mcp_kind(), "input");
    }
}
