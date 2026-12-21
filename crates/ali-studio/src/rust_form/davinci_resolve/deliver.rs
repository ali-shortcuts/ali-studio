//! DEDUP at merge: local error dropped for `DriverError`; reels/
//! shorts/tiktok specs come from crate `tools::export::lookup_preset`
//! (single preset table). `Master`/`Custom` stay local: the shared
//! table has no UHD-master or custom-cap shape. Unknown preset via
//! `lookup_preset` is `Unsupported`.
//! Deliver page shape: presets and a render queue as data, with a
//! receipt verified only from a caller-supplied measured duration.
//! Nothing renders and nothing uploads here.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::tools::export::lookup_preset;

/// Free-edition caps; anything above them is Studio-only and refused.
pub const MAX_WIDTH: u32 = 3840;
pub const MAX_HEIGHT: u32 = 2160;
pub const MAX_FPS: u32 = 60;
/// Receipt tolerance for a measured duration, in milliseconds.
pub const VERIFY_TOLERANCE_MS: u64 = 150;

#[derive(Debug, Clone, PartialEq)]
pub enum DeliverPreset {
    Reels,
    Shorts,
    Tiktok,
    /// UHD 3840x2160 at 60 fps — the Free edition's cap.
    Master,
    Custom { width: u32, height: u32, fps: u32, hdr: bool, format: String },
}

impl DeliverPreset {
    pub fn as_str(&self) -> &str {
        match self {
            DeliverPreset::Reels => "reels",
            DeliverPreset::Shorts => "shorts",
            DeliverPreset::Tiktok => "tiktok",
            DeliverPreset::Master => "master",
            DeliverPreset::Custom { .. } => "custom",
        }
    }

    /// `(width, height, fps, duration_cap_ms)`; `None` cap = uncapped.
    /// Reels/shorts/tiktok dimensions and caps come from the crate's
    /// single preset table (`lookup_preset`); fps 30 is this shape's
    /// deliver-page rate (the shared `Preset` carries no fps).
    pub fn spec(&self) -> (u32, u32, u32, Option<u64>) {
        match self {
            DeliverPreset::Reels | DeliverPreset::Shorts | DeliverPreset::Tiktok => {
                let preset = lookup_preset(self.as_str())
                    .expect("reels/shorts/tiktok are in the shared preset table");
                (
                    preset.width,
                    preset.height,
                    30,
                    Some((preset.duration_cap_s * 1000.0) as u64),
                )
            }
            DeliverPreset::Master => (MAX_WIDTH, MAX_HEIGHT, MAX_FPS, None),
            DeliverPreset::Custom { width, height, fps, .. } => (*width, *height, *fps, None),
        }
    }

    fn validate(&self) -> Result<()> {
        if let DeliverPreset::Custom { width, height, fps, hdr, format } = self {
            if *width == 0 || *height == 0 || *fps == 0 {
                return Err(DriverError::Input("custom preset width/height/fps must be non-zero".to_string()));
            }
            if *width > MAX_WIDTH || *height > MAX_HEIGHT {
                return Err(DriverError::Unsupported(format!(
                    "export at {width}x{height} is above the UHD {MAX_WIDTH}x{MAX_HEIGHT} cap and Studio-only"
                )));
            }
            if *fps > MAX_FPS {
                return Err(DriverError::Unsupported(format!(
                    "export at {fps} fps is above the {MAX_FPS} fps cap and Studio-only"
                )));
            }
            if *hdr {
                return Err(DriverError::Unsupported(
                    "HDR delivery (Dolby Vision / HDR10+) is Studio-only; Ali Studio is SDR".to_string(),
                ));
            }
            let fmt = format.to_ascii_lowercase();
            for refused in ["imf", "dcp", "h.266", "h266", "vvc"] {
                if fmt.contains(refused) {
                    return Err(DriverError::Unsupported(format!(
                        "delivery format '{format}' is Studio-only packaging and unsupported"
                    )));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeliverJob {
    pub preset: DeliverPreset,
    pub output: String,
    pub expected_duration_ms: u64,
    /// Caller-supplied measurement (e.g. from ffprobe); never guessed.
    pub measured_duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DeliverQueue {
    pub jobs: Vec<DeliverJob>,
}

impl DeliverQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_job(&mut self, job: DeliverJob) -> Result<usize> {
        if job.output.trim().is_empty() {
            return Err(DriverError::Input("deliver job output path is empty".to_string()));
        }
        if job.expected_duration_ms == 0 {
            return Err(DriverError::Input("deliver job expected duration must be non-zero".to_string()));
        }
        job.preset.validate()?;
        if let Some(cap) = job.preset.spec().3 {
            if job.expected_duration_ms > cap {
                return Err(DriverError::Input(format!(
                    "expected duration {} ms exceeds the {} preset cap of {} ms",
                    job.expected_duration_ms,
                    job.preset.as_str(),
                    cap
                )));
            }
        }
        self.jobs.push(job);
        Ok(self.jobs.len() - 1)
    }

    /// Verify one job from its measured duration; returns a receipt line.
    pub fn verify_job(&self, index: usize) -> Result<String> {
        let job = self
            .jobs
            .get(index)
            .ok_or_else(|| DriverError::Input(format!("no deliver job at index {index}")))?;
        let measured = job.measured_duration_ms.ok_or_else(|| {
            DriverError::NotMeasured(format!(
                "deliver job '{}' has no caller-supplied measured duration; delivery is not claimed",
                job.output
            ))
        })?;
        let diff = measured.abs_diff(job.expected_duration_ms);
        if diff > VERIFY_TOLERANCE_MS {
            return Err(DriverError::Input(format!(
                "deliver job '{}' measured {} ms vs expected {} ms (diff {} ms > {} ms tolerance)",
                job.output, measured, job.expected_duration_ms, diff, VERIFY_TOLERANCE_MS
            )));
        }
        let (w, h, fps, _) = job.preset.spec();
        Ok(format!(
            "{}: {} {}x{}@{} measured {} ms (expected {} ms)",
            job.output,
            job.preset.as_str(),
            w,
            h,
            fps,
            measured,
            job.expected_duration_ms
        ))
    }

    pub fn verify_all(&self) -> Result<Vec<String>> {
        if self.jobs.is_empty() {
            return Err(DriverError::Input("deliver queue is empty; at least one job is required".to_string()));
        }
        (0..self.jobs.len()).map(|i| self.verify_job(i)).collect()
    }

    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "rendering from the deliver queue is unsupported here: this is a plan/receipt shape".to_string(),
        ))
    }

    pub fn upload(&self, destination: &str) -> Result<()> {
        Err(DriverError::Unsupported(format!(
            "direct upload to '{destination}' is unsupported: no account or network delivery exists in Ali Studio"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(preset: DeliverPreset, expected: u64, measured: Option<u64>) -> DeliverJob {
        DeliverJob {
            preset,
            output: "out.mp4".to_string(),
            expected_duration_ms: expected,
            measured_duration_ms: measured,
        }
    }

    #[test]
    fn preset_caps_are_enforced() {
        let mut q = DeliverQueue::new();
        assert_eq!(
            q.add_job(job(DeliverPreset::Reels, 91_000, None)).unwrap_err().mcp_kind(),
            "input"
        );
        assert!(q.add_job(job(DeliverPreset::Reels, 90_000, Some(90_000))).is_ok());
        assert!(q.add_job(job(DeliverPreset::Master, 3_600_000, Some(3_600_000))).is_ok());
    }

    #[test]
    fn above_free_caps_is_unsupported() {
        let mut q = DeliverQueue::new();
        for preset in [
            DeliverPreset::Custom { width: 7680, height: 4320, fps: 30, hdr: false, format: "mp4".into() },
            DeliverPreset::Custom { width: 1920, height: 1080, fps: 120, hdr: false, format: "mp4".into() },
            DeliverPreset::Custom { width: 1920, height: 1080, fps: 30, hdr: true, format: "mp4".into() },
            DeliverPreset::Custom { width: 1920, height: 1080, fps: 30, hdr: false, format: "DCP".into() },
        ] {
            assert_eq!(q.add_job(job(preset, 10_000, None)).unwrap_err().mcp_kind(), "unsupported");
        }
    }

    #[test]
    fn unmeasured_job_is_not_measured() {
        let mut q = DeliverQueue::new();
        q.add_job(job(DeliverPreset::Shorts, 60_000, None)).unwrap();
        assert_eq!(q.verify_job(0).unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn measured_within_tolerance_verifies() {
        let mut q = DeliverQueue::new();
        q.add_job(job(DeliverPreset::Shorts, 60_000, Some(60_043))).unwrap();
        assert!(q.verify_job(0).unwrap().contains("60043 ms"));
        let mut q = DeliverQueue::new();
        q.add_job(job(DeliverPreset::Shorts, 60_000, Some(61_000))).unwrap();
        assert_eq!(q.verify_job(0).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn render_and_upload_are_unsupported() {
        let q = DeliverQueue::new();
        assert_eq!(q.render().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(q.upload("youtube").unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(q.verify_all().unwrap_err().mcp_kind(), "input");
    }
}
