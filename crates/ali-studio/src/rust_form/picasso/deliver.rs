//! Deliver page: render queue + interchange.
//!
//! Picasso Suite's Deliver page: H.264, H.265 and AV1 (8 or 10-bit), VP9,
//! ProRes, DNxHR, lossless FFV1, WAV, MP3 and PNG sequences, with a render
//! queue and Resolve's render presets. Interchange: opens DaVinci Resolve
//! `.drp` projects, `.drt` timelines, `.drb` bins and XML exports; exports
//! Final Cut Pro 7 / Premiere XML, AAF, OpenTimelineIO and EDL.
//!
//! Presets here reuse Ali Studio's export caps (reels 90 s, shorts 180 s,
//! TikTok 600 s, 1080x1920) so a queue job can only ask for what the
//! engine can actually deliver. OTIO export exists in Ali Studio (Agent Y),
//! so it is a plan; FCP XML / AAF / EDL writers do not exist yet and are
//! refused with the fix named. `.drp` import is refused: no Resolve
//! reader exists.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// A deliver preset. `max_duration_ms` enforces the Ali Studio export cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub name: String,
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub max_duration_ms: u64,
}

impl Preset {
    pub fn reels() -> Self {
        Preset {
            name: "reels".into(),
            codec: "h264".into(),
            width: 1080,
            height: 1920,
            fps: 30,
            max_duration_ms: 90_000,
        }
    }
    pub fn shorts() -> Self {
        Preset {
            name: "shorts".into(),
            codec: "h264".into(),
            width: 1080,
            height: 1920,
            fps: 30,
            max_duration_ms: 180_000,
        }
    }
    pub fn tiktok() -> Self {
        Preset {
            name: "tiktok".into(),
            codec: "h264".into(),
            width: 1080,
            height: 1920,
            fps: 30,
            max_duration_ms: 600_000,
        }
    }
    pub fn prores() -> Self {
        Preset {
            name: "prores".into(),
            codec: "prores".into(),
            width: 1920,
            height: 1080,
            fps: 30,
            max_duration_ms: 600_000,
        }
    }

    pub fn validate_duration(&self, duration_ms: u64) -> Result<()> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "render duration must be > 0 ms".to_string(),
            ));
        }
        if duration_ms > self.max_duration_ms {
            return Err(DriverError::Input(format!(
                "preset {} caps at {} ms, got {} ms",
                self.name, self.max_duration_ms, duration_ms
            )));
        }
        Ok(())
    }
}

/// One render-queue job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderJob {
    pub preset: Preset,
    pub timeline_duration_ms: u64,
    pub output: String,
}

impl RenderJob {
    pub fn new(preset: Preset, timeline_duration_ms: u64, output: &str) -> Result<Self> {
        preset.validate_duration(timeline_duration_ms)?;
        if output.is_empty() {
            return Err(DriverError::Input(
                "render output path must not be empty".to_string(),
            ));
        }
        Ok(RenderJob {
            preset,
            timeline_duration_ms,
            output: output.to_string(),
        })
    }

    /// The exact ffmpeg command as data (never executed here). The render
    /// itself belongs to the VideoEngine; this is the Deliver queue's plan.
    pub fn ffmpeg_command(&self) -> String {
        format!(
            "ffmpeg -i <timeline> -c:v {} -s {}x{} -r {} {}",
            self.preset.codec, self.preset.width, self.preset.height, self.preset.fps, self.output
        )
    }
}

/// The render queue: jobs run in order, one at a time.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RenderQueue {
    pub jobs: Vec<RenderJob>,
}

impl RenderQueue {
    pub fn new() -> Self {
        RenderQueue { jobs: Vec::new() }
    }

    pub fn enqueue(&mut self, job: RenderJob) {
        self.jobs.push(job);
    }

    pub fn total_duration_ms(&self) -> u64 {
        self.jobs.iter().map(|j| j.timeline_duration_ms).sum()
    }
}

/// Interchange formats Picasso Suite reads/writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interchange {
    Otio,
    Edl,
    FcpXml,
    Aaf,
    Drp,
}

/// Export a timeline to an interchange format. Only OTIO has a writer in
/// Ali Studio (Agent Y); the others are refused with the fix named.
/// `.drp` is an import format, not an export — refused as input.
pub fn export_interchange(format: Interchange, timeline_ms: u64) -> Result<String> {
    match format {
        Interchange::Otio => {
            if timeline_ms == 0 {
                return Err(DriverError::Input(
                    "cannot export an empty timeline".to_string(),
                ));
            }
            Ok(format!("otio export plan: timeline {timeline_ms} ms -> <out.otio.json> (Ali Studio export-otio)"))
        }
        Interchange::Edl => Err(DriverError::Unsupported(
            "EDL export: no EDL writer in Ali Studio yet".to_string(),
        )),
        Interchange::FcpXml => Err(DriverError::Unsupported(
            "FCP 7 / Premiere XML export: no XML writer in Ali Studio yet".to_string(),
        )),
        Interchange::Aaf => Err(DriverError::Unsupported(
            "AAF export: no AAF writer in Ali Studio yet".to_string(),
        )),
        Interchange::Drp => Err(DriverError::Input(
            ".drp is a Resolve import format, not an export format".to_string(),
        )),
    }
}

/// Import a DaVinci Resolve project. Refused: no `.drp`/`.drt`/`.drb`
/// reader exists in Ali Studio; Picasso Suite's reader is GPL code and
/// cannot be reused here.
pub fn import_resolve(path: &str) -> Result<()> {
    let _ = path;
    Err(DriverError::Unsupported(
        "Resolve .drp/.drt/.drb import: no Resolve reader in Ali Studio".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_common::DriverError;

    #[test]
    fn preset_caps_enforced() {
        assert!(Preset::reels().validate_duration(90_000).is_ok());
        assert!(Preset::reels().validate_duration(90_001).is_err());
        assert!(Preset::reels().validate_duration(0).is_err());
        assert!(Preset::tiktok().validate_duration(600_000).is_ok());
    }

    #[test]
    fn render_job_rejects_empty_output_and_over_cap() {
        assert!(RenderJob::new(Preset::reels(), 8000, "out.mp4").is_ok());
        assert!(RenderJob::new(Preset::reels(), 8000, "").is_err());
        assert!(RenderJob::new(Preset::reels(), 120_000, "out.mp4").is_err());
    }

    #[test]
    fn ffmpeg_command_carries_preset() {
        let job = RenderJob::new(Preset::prores(), 8000, "out.mov").unwrap();
        let cmd = job.ffmpeg_command();
        assert!(cmd.contains("prores"));
        assert!(cmd.contains("1920x1080"));
        assert!(cmd.contains("out.mov"));
    }

    #[test]
    fn queue_totals_durations_in_order() {
        let mut q = RenderQueue::new();
        q.enqueue(RenderJob::new(Preset::reels(), 8000, "a.mp4").unwrap());
        q.enqueue(RenderJob::new(Preset::shorts(), 9000, "b.mp4").unwrap());
        assert_eq!(q.total_duration_ms(), 17_000);
        assert_eq!(q.jobs[0].output, "a.mp4");
    }

    #[test]
    fn interchange_otio_ok_others_refused() {
        assert!(export_interchange(Interchange::Otio, 8000).is_ok());
        assert!(export_interchange(Interchange::Otio, 0).is_err());
        assert!(matches!(
            export_interchange(Interchange::Edl, 8000),
            Err(DriverError::Unsupported(_))
        ));
        assert!(matches!(
            export_interchange(Interchange::FcpXml, 8000),
            Err(DriverError::Unsupported(_))
        ));
        assert!(matches!(
            export_interchange(Interchange::Aaf, 8000),
            Err(DriverError::Unsupported(_))
        ));
        assert!(matches!(
            export_interchange(Interchange::Drp, 8000),
            Err(DriverError::Input(_))
        ));
    }

    #[test]
    fn resolve_import_refused() {
        assert!(matches!(
            import_resolve("project.drp"),
            Err(DriverError::Unsupported(_))
        ));
    }
}
