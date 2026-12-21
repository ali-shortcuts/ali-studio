//! Render queue: Kdenlive's export shape.
//!
//! Kdenlive renders non-blocking (editing continues while a job runs),
//! supports batch/multi-format rendering, and exports to any FFmpeg
//! format. This module keeps the job/queue/plan shape as data; the actual
//! encode is Ali Studio's `render` (single video track, single audio
//! track, cross_dissolve only, speed 1.0), and anything beyond that is
//! refused at plan time with the exact gap named.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Ali Studio export presets (shared with the crate's `tools::export`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportPreset {
    /// 1080x1920, max 90 s.
    Reels,
    /// 1080x1920, max 180 s.
    Shorts,
    /// 1080x1920, max 600 s.
    TikTok,
    /// Uncapped custom export (width x height, any duration).
    Custom,
}

impl ExportPreset {
    pub fn max_duration_ms(&self) -> Option<u32> {
        match self {
            ExportPreset::Reels => Some(90_000),
            ExportPreset::Shorts => Some(180_000),
            ExportPreset::TikTok => Some(600_000),
            ExportPreset::Custom => None,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            ExportPreset::Reels | ExportPreset::Shorts | ExportPreset::TikTok => (1080, 1920),
            ExportPreset::Custom => (1920, 1080),
        }
    }
}

/// One render job in the queue.
#[derive(Debug, Clone)]
pub struct RenderJob {
    pub name: String,
    pub preset: ExportPreset,
    /// Timeline duration in ms.
    pub duration_ms: u32,
    pub video_tracks: usize,
    pub audio_tracks: usize,
    /// Number of non-cross_dissolve transitions.
    pub other_transitions: usize,
    /// Number of non-renderable effects on the timeline.
    pub non_renderable_effects: usize,
    /// Speed != 1.0 anywhere on the timeline.
    pub speed_changed: bool,
}

impl RenderJob {
    pub fn new(name: &str, preset: ExportPreset, duration_ms: u32) -> Result<Self> {
        if name.is_empty() {
            return Err(DriverError::Input("render job needs a name".to_string()));
        }
        if duration_ms == 0 {
            return Err(DriverError::Input("render job duration must be > 0".to_string()));
        }
        Ok(Self {
            name: name.to_string(),
            preset,
            duration_ms,
            video_tracks: 1,
            audio_tracks: 0,
            other_transitions: 0,
            non_renderable_effects: 0,
            speed_changed: false,
        })
    }

    /// Validate the job against Ali Studio's render limits. Returns the
    /// first honest refusal, naming every gap in one message.
    pub fn check(&self) -> Result<()> {
        let mut gaps: Vec<String> = Vec::new();
        if let Some(max) = self.preset.max_duration_ms() {
            if self.duration_ms > max {
                gaps.push(format!("duration {} ms exceeds preset cap {} ms", self.duration_ms, max));
            }
        }
        if self.video_tracks > 1 {
            gaps.push(format!("{} video tracks; render supports 1", self.video_tracks));
        }
        if self.audio_tracks > 1 {
            gaps.push(format!("{} audio tracks; render supports 1", self.audio_tracks));
        }
        if self.other_transitions > 0 {
            gaps.push(format!("{} non-cross_dissolve transitions", self.other_transitions));
        }
        if self.non_renderable_effects > 0 {
            gaps.push(format!("{} non-renderable effects", self.non_renderable_effects));
        }
        if self.speed_changed {
            gaps.push("speed != 1.0".to_string());
        }
        if gaps.is_empty() {
            Ok(())
        } else {
            Err(DriverError::Unsupported(format!(
                "render job '{}' cannot render: {}",
                self.name,
                gaps.join("; ")
            )))
        }
    }

    /// The ffmpeg command shape for the job (data only, never executed).
    pub fn command(&self) -> String {
        let (w, h) = self.preset.size();
        format!(
            "ffmpeg -i <timeline> -vf scale={w}:{h} -c:v libx264 -pix_fmt yuv420p -c:a aac -b:a 128k {}.mp4",
            self.name
        )
    }
}

/// A render plan: the exact ffmpeg command as data, plus the checks.
#[derive(Debug, Clone)]
pub struct RenderPlan {
    pub job: RenderJob,
    /// Loudness target, LUFS (Ali Studio default -14).
    pub loudness_lufs: f64,
}

impl RenderPlan {
    pub fn new(job: RenderJob) -> Result<Self> {
        job.check()?;
        Ok(Self { job, loudness_lufs: -14.0 })
    }
}

/// The render queue: jobs wait, one renders at a time (non-blocking for
/// the editor — here just a FIFO of plans).
#[derive(Debug, Default)]
pub struct RenderQueue {
    pub jobs: Vec<RenderJob>,
}

impl RenderQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&mut self, job: RenderJob) -> Result<()> {
        job.check()?;
        self.jobs.push(job);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.jobs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_job_passes_check() {
        let job = RenderJob::new("cut", ExportPreset::Reels, 60_000).unwrap();
        assert!(job.check().is_ok());
        let plan = RenderPlan::new(job).unwrap();
        assert_eq!(plan.loudness_lufs, -14.0);
    }

    #[test]
    fn over_cap_refused() {
        let job = RenderJob::new("long", ExportPreset::Reels, 120_000).unwrap();
        assert!(job.check().is_err());
    }

    #[test]
    fn all_gaps_listed_in_one_error() {
        let mut job = RenderJob::new("bad", ExportPreset::Shorts, 10_000).unwrap();
        job.video_tracks = 2;
        job.audio_tracks = 2;
        job.other_transitions = 1;
        job.speed_changed = true;
        let err = job.check().unwrap_err().to_string();
        assert!(err.contains("2 video tracks"));
        assert!(err.contains("2 audio tracks"));
        assert!(err.contains("non-cross_dissolve"));
        assert!(err.contains("speed != 1.0"));
    }

    #[test]
    fn queue_rejects_bad_job() {
        let mut q = RenderQueue::new();
        let mut job = RenderJob::new("bad", ExportPreset::Reels, 10_000).unwrap();
        job.video_tracks = 3;
        assert!(q.enqueue(job).is_err());
        assert!(q.is_empty());
        q.enqueue(RenderJob::new("good", ExportPreset::Reels, 10_000).unwrap()).unwrap();
        assert_eq!(q.len(), 1);
    }

    #[test]
    fn command_shape() {
        let job = RenderJob::new("cut", ExportPreset::Shorts, 10_000).unwrap();
        assert!(job.command().contains("scale=1080:1920"));
    }
}
