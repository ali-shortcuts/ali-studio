//! Sync check, from measurements only.
//!
//! MuseTalk's pipeline checks lip-sync with a SyncNet (from LatentSync,
//! Apache-2.0). The check here never measures anything itself: the caller
//! supplies the measured SyncNet confidence and the measured audio/video
//! offset, and this module only judges them against the thresholds.
//! Anything unmeasured is `NotMeasured`, never guessed.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// SyncNet confidence below this is dropped (same rule LatentSync's own
/// pipeline uses: drop segments with confidence < 3).
pub const MIN_SYNC_CONFIDENCE: f32 = 3.0;
/// Audio/video offset tolerance: one frame at the 25 fps training rate.
pub const MAX_AV_OFFSET_MS: i64 = 40;

/// A sync measurement supplied by the caller.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyncMeasurement {
    /// SyncNet confidence, as measured (None = not measured).
    pub confidence: Option<f32>,
    /// Audio/video offset in ms (+ = audio late), as measured.
    pub av_offset_ms: Option<i64>,
}

/// The verdict of a sync check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncCheck {
    /// Measured and inside thresholds.
    Pass,
    /// Measured and outside thresholds — the segment must be re-done.
    Fail,
    /// Nothing measured — no verdict exists.
    NotMeasured,
}

impl SyncMeasurement {
    /// Judge the measurement. Confidence must be >= 3.0 and the offset
    /// within ±40 ms. A missing measurement is NotMeasured, not a pass.
    pub fn check(&self) -> SyncCheck {
        match (self.confidence, self.av_offset_ms) {
            (Some(c), Some(off))
                if c >= MIN_SYNC_CONFIDENCE && off.abs() <= MAX_AV_OFFSET_MS =>
            {
                SyncCheck::Pass
            }
            (Some(_), Some(_)) => SyncCheck::Fail,
            _ => SyncCheck::NotMeasured,
        }
    }

    /// A passing check is required before delivery; anything else is an
    /// error naming the exact gap.
    pub fn require_pass(&self) -> Result<()> {
        match self.check() {
            SyncCheck::Pass => Ok(()),
            SyncCheck::Fail => Err(DriverError::Input(format!(
                "sync check failed: confidence {:?} (min {MIN_SYNC_CONFIDENCE}), \
                 a/v offset {:?} ms (max ±{MAX_AV_OFFSET_MS} ms)",
                self.confidence, self.av_offset_ms
            ))),
            SyncCheck::NotMeasured => Err(DriverError::NotMeasured(
                "sync was never measured: supply a SyncNet confidence and an \
                 a/v offset before delivery"
                    .to_string(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passing_measurement() {
        let m = SyncMeasurement { confidence: Some(5.2), av_offset_ms: Some(-12) };
        assert_eq!(m.check(), SyncCheck::Pass);
        assert!(m.require_pass().is_ok());
    }

    #[test]
    fn low_confidence_fails() {
        let m = SyncMeasurement { confidence: Some(2.4), av_offset_ms: Some(0) };
        assert_eq!(m.check(), SyncCheck::Fail);
        assert!(matches!(m.require_pass(), Err(DriverError::Input(_))));
    }

    #[test]
    fn offset_beyond_one_frame_fails() {
        let m = SyncMeasurement { confidence: Some(6.0), av_offset_ms: Some(80) };
        assert_eq!(m.check(), SyncCheck::Fail);
    }

    #[test]
    fn unmeasured_is_not_measured() {
        let m = SyncMeasurement { confidence: None, av_offset_ms: None };
        assert_eq!(m.check(), SyncCheck::NotMeasured);
        assert!(matches!(
            m.require_pass(),
            Err(DriverError::NotMeasured(_))
        ));
    }

    #[test]
    fn half_measured_is_not_measured() {
        let m = SyncMeasurement { confidence: Some(5.0), av_offset_ms: None };
        assert_eq!(m.check(), SyncCheck::NotMeasured);
    }
}
