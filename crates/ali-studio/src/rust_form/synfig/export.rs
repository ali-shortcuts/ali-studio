//! Export as data only: a validated plan (target, resolution, fps,
//! frame range, layer/keyframe counts), never a render. Delivery
//! is verified only against a caller-supplied measured frame
//! count (see `project::SynfigProject::deliver`).
//!
//! Rust-form workflow shape only — NOT a port of Synfig Studio's
//! code (Synfig is GPL-3.0, reference only; no Synfig code, format
//! parser, asset, or documentation text is used here).
//!
//! DEDUP at merge: the work dir's `SynfigError` / `ErrorKind` are
//! dropped; the crate's single `driver_common::DriverError` is
//! used, via the crate's `rust_form::Result` alias. The export
//! target stays module-local and does NOT go through
//! `tools::export::lookup_preset`: the merge checklist for this
//! shape names video / image-sequence / Lottie targets at the
//! canvas's own resolution, while the shared presets are vertical
//! delivery caps (reels / shorts / tiktok, 1080x1920) — a
//! different contract that would mislabel a landscape canvas.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportTarget {
    Video,
    ImageSequence,
    Lottie,
}
impl ExportTarget {
    pub fn label(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::ImageSequence => "image_sequence",
            Self::Lottie => "lottie",
        }
    }

    pub fn from_label(label: &str) -> Result<Self> {
        match label {
            "video" | "Video" => Ok(Self::Video),
            "image_sequence" | "image-sequence" | "ImageSequence" => Ok(Self::ImageSequence),
            "lottie" | "Lottie" => Ok(Self::Lottie),
            other => Err(DriverError::Input(format!(
                "unknown export target {other:?} (video | image_sequence | lottie)"
            ))),
        }
    }
}

/// Export as data only — a plan, never a render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPlan {
    pub target: ExportTarget,
    pub width_px: u32,
    pub height_px: u32,
    pub fps: u32,
    pub frame_start: u32,
    pub frame_end: u32, // exclusive
    pub layer_count: usize,
    pub keyframe_count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_target_labels_round_trip() {
        for target in [
            ExportTarget::Video,
            ExportTarget::ImageSequence,
            ExportTarget::Lottie,
        ] {
            assert_eq!(ExportTarget::from_label(target.label()).unwrap(), target);
        }
        assert_eq!(
            ExportTarget::from_label("gif").unwrap_err().mcp_kind(),
            "input"
        );
    }
}
