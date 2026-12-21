//! Verify by measuring: frame checks computed from measured values only.
//!
//! The skill's habit: eyeballing lies, so every claim is a number. A check
//! with no measurement reports `NotMeasured`, never a fake pass.

use super::error::{not_measured, HtmlAnimError, Result};

/// One measured frame comparison.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrameCheck {
    /// Expected frame count from duration * fps.
    pub expected_frames: u32,
    /// Measured frame count from ffprobe, if measured.
    #[serde(default)]
    pub measured_frames: Option<u32>,
    /// Measured duration in seconds from ffprobe, if measured.
    #[serde(default)]
    pub measured_duration_s: Option<f64>,
    /// True when two renders of the same instant produced identical pixels.
    #[serde(default)]
    pub deterministic: Option<bool>,
    /// Worst element overflow in pixels (0 = inside the canvas), if measured.
    #[serde(default)]
    pub worst_overflow_px: Option<f64>,
}

impl FrameCheck {
    pub fn new(expected_frames: u32) -> Self {
        FrameCheck {
            expected_frames,
            measured_frames: None,
            measured_duration_s: None,
            deterministic: None,
            worst_overflow_px: None,
        }
    }

    /// Computed from measured values only. Any missing measurement is
    /// `NotMeasured` — a check must never claim a pass it did not measure.
    pub fn verified(&self) -> Result<VerifyReport> {
        let frames = self
            .measured_frames
            .ok_or_else(|| not_measured("frame count not measured"))?;
        let duration = self
            .measured_duration_s
            .ok_or_else(|| not_measured("duration not measured"))?;
        let deterministic = self
            .deterministic
            .ok_or_else(|| not_measured("determinism not measured"))?;
        let overflow = self
            .worst_overflow_px
            .ok_or_else(|| not_measured("overflow not measured"))?;

        let mut failures: Vec<String> = Vec::new();
        if frames != self.expected_frames {
            failures.push(format!(
                "frame count {frames} != expected {}",
                self.expected_frames
            ));
        }
        let expected_s = self.expected_frames as f64 / 30.0;
        if (duration - expected_s).abs() > 0.15 {
            failures.push(format!(
                "duration {duration:.3}s != expected {expected_s:.3}s (tol 0.15s)"
            ));
        }
        if !deterministic {
            failures.push("same instant rendered different pixels twice".to_string());
        }
        if overflow > 0.0 {
            failures.push(format!("element overflows canvas by {overflow:.1}px"));
        }
        Ok(VerifyReport {
            passed: failures.is_empty(),
            failures,
        })
    }
}

/// The outcome of `FrameCheck::verified()`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct VerifyReport {
    pub passed: bool,
    pub failures: Vec<String>,
}

impl VerifyReport {
    pub fn require_pass(&self) -> Result<()> {
        if self.passed {
            Ok(())
        } else {
            Err(HtmlAnimError::Input(format!(
                "frame check failed: {}",
                self.failures.join("; ")
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked() -> FrameCheck {
        let mut c = FrameCheck::new(60);
        c.measured_frames = Some(60);
        c.measured_duration_s = Some(2.0);
        c.deterministic = Some(true);
        c.worst_overflow_px = Some(0.0);
        c
    }

    #[test]
    fn measured_pass_verifies() {
        let r = checked().verified().unwrap();
        assert!(r.passed);
        assert!(r.require_pass().is_ok());
    }

    #[test]
    fn missing_measurement_is_not_measured() {
        let c = FrameCheck::new(60);
        let err = c.verified().unwrap_err();
        assert!(matches!(err, HtmlAnimError::NotMeasured(_)));
    }

    #[test]
    fn wrong_frame_count_fails() {
        let mut c = checked();
        c.measured_frames = Some(59);
        let r = c.verified().unwrap();
        assert!(!r.passed);
        assert!(r.require_pass().is_err());
    }

    #[test]
    fn nondeterministic_fails() {
        let mut c = checked();
        c.deterministic = Some(false);
        assert!(!c.verified().unwrap().passed);
    }
}
