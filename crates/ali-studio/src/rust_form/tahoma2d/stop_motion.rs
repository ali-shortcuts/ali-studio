//! Stop-motion plan — Tahoma2D delta over the shared OpenToonz
//! xsheet core (`crate::rust_form::opentoonz`). Capture itself is
//! refused: no camera control (libgphoto2 / Canon EDSDK not present).
//! Captured stills enter only as caller-supplied, ordered image paths.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopMotionPlan {
    /// Caller-supplied camera label (data only, never opened).
    pub camera_label: String,
    pub interval_ms: u32,
    pub frames: u32,
    pub onion_skin: bool,
    /// Caller-supplied captured stills, in capture order. May be shorter
    /// than `frames` while shooting; completeness is checked, not assumed.
    pub stills: Vec<String>,
}

impl StopMotionPlan {
    pub fn new(
        camera_label: impl Into<String>,
        interval_ms: u32,
        frames: u32,
        onion_skin: bool,
        stills: Vec<String>,
    ) -> Result<Self> {
        let plan = Self {
            camera_label: camera_label.into(),
            interval_ms,
            frames,
            onion_skin,
            stills,
        };
        plan.validate()?;
        Ok(plan)
    }

    pub fn validate(&self) -> Result<()> {
        if self.camera_label.trim().is_empty() {
            return Err(DriverError::Input("camera label must not be empty".into()));
        }
        if self.interval_ms < 100 {
            return Err(DriverError::Input(format!(
                "stop-motion interval_ms {} < 100",
                self.interval_ms
            )));
        }
        if self.frames == 0 {
            return Err(DriverError::Input("stop-motion frames must be >= 1".into()));
        }
        if self.stills.len() > self.frames as usize {
            return Err(DriverError::Input(format!(
                "{} stills supplied for a {}-frame plan",
                self.stills.len(),
                self.frames
            )));
        }
        if self.stills.iter().any(|s| s.trim().is_empty()) {
            return Err(DriverError::Input("still path must not be empty".into()));
        }
        Ok(())
    }

    /// Pure function: wall-clock offset of capture `index` in the plan.
    pub fn capture_time_ms(&self, index: u32) -> Option<u64> {
        (index < self.frames).then(|| u64::from(index) * u64::from(self.interval_ms))
    }

    /// Capture span: offset of the last planned capture (0 for 1 frame).
    pub fn capture_span_ms(&self) -> u64 {
        self.capture_time_ms(self.frames - 1).unwrap_or(0)
    }

    /// Playback duration of the captured sequence at `fps`.
    pub fn playback_ms(&self, fps: u32) -> Result<u64> {
        if !(1..=120).contains(&fps) {
            return Err(DriverError::Input(format!("fps {fps} outside 1..=120")));
        }
        Ok(u64::from(self.frames) * 1000 / u64::from(fps))
    }

    /// Still shown at `frame`, if already captured. Pure function of frame.
    pub fn still_at(&self, frame: u32) -> Option<&str> {
        self.stills.get(frame as usize).map(String::as_str)
    }

    pub fn missing_stills(&self) -> u32 {
        self.frames - self.stills.len() as u32
    }

    /// Complete only when every planned still was caller-supplied.
    pub fn check_complete(&self) -> Result<()> {
        let missing = self.missing_stills();
        if missing > 0 {
            return Err(DriverError::NotMeasured(format!(
                "stop-motion plan incomplete: {missing} of {} stills not supplied",
                self.frames
            )));
        }
        Ok(())
    }

    pub fn capture(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "stop-motion capture refused: no camera control (libgphoto2/EDSDK not present); supply captured stills".into(),
        ))
    }

    pub fn calibrate(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "camera calibration refused: no camera control in Ali Studio".into(),
        ))
    }

    pub fn live_view(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "live view refused: no camera control in Ali Studio".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> StopMotionPlan {
        StopMotionPlan::new(
            "caller camera",
            500,
            48,
            true,
            (0..48).map(|i| format!("still-{i:03}.png")).collect(),
        )
        .unwrap()
    }

    #[test]
    fn schedule_playback_and_lookup_are_pure() {
        let p = plan();
        assert_eq!(p.capture_time_ms(0), Some(0));
        assert_eq!(p.capture_time_ms(47), Some(23_500));
        assert_eq!(p.capture_span_ms(), 23_500);
        assert_eq!(p.capture_time_ms(48), None);
        assert_eq!(p.playback_ms(24).unwrap(), 2000);
        assert_eq!(p.still_at(3), Some("still-003.png"));
        assert_eq!(p.still_at(48), None);
        assert_eq!(p.missing_stills(), 0);
        p.check_complete().unwrap();
    }

    #[test]
    fn incomplete_plan_is_not_measured_not_faked() {
        let p = StopMotionPlan::new("cam", 250, 10, false, vec!["a.png".into()]).unwrap();
        assert_eq!(p.missing_stills(), 9);
        assert_eq!(p.check_complete().unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn validation_and_capture_refusals() {
        assert!(StopMotionPlan::new("cam", 99, 10, false, vec![]).is_err());
        assert!(StopMotionPlan::new("cam", 500, 0, false, vec![]).is_err());
        assert!(StopMotionPlan::new(" ", 500, 10, false, vec![]).is_err());
        assert!(StopMotionPlan::new("cam", 500, 1, false, vec!["a".into(), "b".into()]).is_err());
        let p = plan();
        for r in [p.capture(), p.calibrate(), p.live_view()] {
            assert_eq!(r.unwrap_err().mcp_kind(), "unsupported");
        }
    }
}
