//! Render plan and export presets.
//!
//! MuseTalk's own advice: generate only the **first frame** first, tune
//! the lip-sync parameters (bbox_shift) on it, and only then run the full
//! render — this avoids facial artefacts and wasted GPU time. That
//! first-frame tuning step is a plan here, not a render.
//!
//! Delivery uses Ali Studio's caps (reels 90 s / shorts 180 s / TikTok
//! 600 s) and the -14 LUFS loudness target.

use super::{LOUDNESS_LUFS, TRAINING_FPS};
use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::Preset;


/// The render plan for one lip-synced clip: first-frame tuning, then the
/// full pass, then delivery. All numbers are data; nothing renders here.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    /// Duration of the clip in ms.
    pub duration_ms: u64,
    pub preset: Preset,
    /// True once the first frame was checked and the parameters tuned.
    pub first_frame_checked: bool,
}

impl RenderPlan {
    pub fn new(duration_ms: u64, preset: Preset) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "duration must be a measured value, not zero".to_string(),
            ));
        }
        if duration_ms > (preset.duration_cap_s * 1000.0) as u64 {
            return Err(DriverError::Input(format!(
                "duration {} ms exceeds {:?} cap of {} s",
                duration_ms,
                preset.name,
                preset.duration_cap_s
            )));
        }
        Ok(Self { duration_ms, preset, first_frame_checked: false })
    }

    /// Number of frames at the 25 fps training rate.
    pub fn frame_count(&self) -> u64 {
        self.duration_ms * u64::from(TRAINING_FPS) / 1000
    }

    /// Record the first-frame tuning step (README: generate only the first
    /// frame, tune parameters, then run the full render).
    pub fn mark_first_frame_checked(&mut self) {
        self.first_frame_checked = true;
    }

    /// The full render. Refused: no weights, no GPU. The first-frame
    /// tuning step must come first — a full render without it is refused
    /// as input, because that is exactly the waste the README warns about.
    pub fn render(&self) -> Result<()> {
        if !self.first_frame_checked {
            return Err(DriverError::Input(
                "full render refused: check the first frame and tune \
                 bbox_shift first (MuseTalk's own first-frame tuning step)"
                    .to_string(),
            ));
        }
        Err(DriverError::Unsupported(
            "lip-sync inference needs the MuseTalk v1.5 weights \
             (musetalkV15/unet.pth, sd-vae, whisper-tiny) and a GPU; \
             no weights are downloaded here"
                .to_string(),
        ))
    }
}

/// The delivery record for a finished lip-sync job.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub preset: Preset,
    pub duration_ms: u64,
    pub loudness_lufs: f32,
    /// True only when the sync check passed on real measurements.
    pub sync_verified: bool,
}

impl ExportPlan {
    pub fn new(
        preset: Preset,
        duration_ms: u64,
        loudness_lufs: f32,
        sync_verified: bool,
    ) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "duration must be a measured value, not zero".to_string(),
            ));
        }
        if !sync_verified {
            return Err(DriverError::NotMeasured(
                "delivery refused: sync was not verified on real measurements".to_string(),
            ));
        }
        Ok(Self { preset, duration_ms, loudness_lufs, sync_verified })
    }

    /// True when the delivered audio sits on the Ali Studio target.
    pub fn loudness_on_target(&self) -> bool {
        (self.loudness_lufs - LOUDNESS_LUFS).abs() <= 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::export::lookup_preset;

    #[test]
    fn frame_count_at_25fps() {
        let p = RenderPlan::new(8000, lookup_preset("reels").unwrap()).unwrap();
        assert_eq!(p.frame_count(), 200);
        assert_eq!((p.preset.width, p.preset.height), (1080, 1920));
    }

    #[test]
    fn over_cap_refused() {
        assert!(matches!(
            RenderPlan::new(91_000, lookup_preset("reels").unwrap()),
            Err(DriverError::Input(_))
        ));
        assert!(RenderPlan::new(600_000, lookup_preset("tiktok").unwrap()).is_ok());
    }

    #[test]
    fn full_render_without_first_frame_refused() {
        let p = RenderPlan::new(8000, lookup_preset("reels").unwrap()).unwrap();
        assert!(matches!(p.render(), Err(DriverError::Input(_))));
    }

    #[test]
    fn full_render_after_first_frame_is_unsupported() {
        let mut p = RenderPlan::new(8000, lookup_preset("reels").unwrap()).unwrap();
        p.mark_first_frame_checked();
        assert!(matches!(p.render(), Err(DriverError::Unsupported(_))));
    }

    #[test]
    fn delivery_needs_verified_sync() {
        assert!(matches!(
            ExportPlan::new(lookup_preset("reels").unwrap(), 8000, -14.0, false),
            Err(DriverError::NotMeasured(_))
        ));
        let e = ExportPlan::new(lookup_preset("reels").unwrap(), 8000, -14.0, true).unwrap();
        assert!(e.loudness_on_target());
        assert!(!ExportPlan::new(lookup_preset("reels").unwrap(), 8000, -20.0, true)
            .unwrap()
            .loudness_on_target());
    }
}
