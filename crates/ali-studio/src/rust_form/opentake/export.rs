//! Export — render + interchange export plans.
//!
//! OpenTake exports MP4 (and ProRes 4444) and interchange formats
//! (EDL / OTIO / FCPXML / XMEML). This module re-expresses that shape as
//! data: an `ExportPlan` records the format, the timeline shape, and the
//! exact ffmpeg command for the formats Ali Studio can render. Interchange
//! formats have no writer in Ali Studio yet (OTIO import exists, OTIO
//! export does not), so they are refused as `Unsupported` with the fix
//! named — never a fake file.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::timeline::Timeline;

/// Export format, as in OpenTake's export surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ExportFormat {
    Mp4H264,
    ProRes4444,
    Edl,
    Otio,
    Fcpxml,
    Xmeml,
}

impl ExportFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            ExportFormat::Mp4H264 => "mp4-h264",
            ExportFormat::ProRes4444 => "prores-4444",
            ExportFormat::Edl => "edl",
            ExportFormat::Otio => "otio",
            ExportFormat::Fcpxml => "fcpxml",
            ExportFormat::Xmeml => "xmeml",
        }
    }

    /// Whether Ali Studio can render this format today.
    pub fn renderable(&self) -> bool {
        matches!(self, ExportFormat::Mp4H264 | ExportFormat::ProRes4444)
    }

    pub fn all() -> Vec<ExportFormat> {
        vec![
            ExportFormat::Mp4H264,
            ExportFormat::ProRes4444,
            ExportFormat::Edl,
            ExportFormat::Otio,
            ExportFormat::Fcpxml,
            ExportFormat::Xmeml,
        ]
    }
}

/// A render/export plan: format + timeline shape + the exact command data.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExportPlan {
    pub format: ExportFormat,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration_ms: u64,
    pub frames: u64,
    /// The exact ffmpeg command as data (for renderable formats only).
    pub ffmpeg_command: Option<Vec<String>>,
    /// Loudness target, as in Ali Studio's loudness tool.
    pub loudness_lufs: f64,
}

impl ExportPlan {
    /// Build a plan from a timeline. Renderable formats get a real ffmpeg
    /// command; interchange formats are refused (no writer yet).
    pub fn from_timeline(
        format: ExportFormat,
        timeline: &Timeline,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(DriverError::Input(
                "ExportPlan: width and height must be non-zero".to_string(),
            ));
        }
        let duration_ms = timeline.duration_ms();
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "ExportPlan: timeline is empty".to_string(),
            ));
        }
        let frames = timeline.fps.frames_for(duration_ms);
        match format {
            ExportFormat::Mp4H264 => Ok(ExportPlan {
                format,
                width,
                height,
                fps: timeline.fps.0,
                duration_ms,
                frames,
                ffmpeg_command: Some(vec![
                    "ffmpeg".to_string(),
                    "-f".to_string(),
                    "concat".to_string(),
                    "-safe".to_string(),
                    "0".to_string(),
                    "-i".to_string(),
                    "<clips.txt>".to_string(),
                    "-c:v".to_string(),
                    "libx264".to_string(),
                    "-pix_fmt".to_string(),
                    "yuv420p".to_string(),
                    "-c:a".to_string(),
                    "aac".to_string(),
                    "-loudnorm".to_string(),
                    "I=-14:TP=-1:LRA=11".to_string(),
                    "<out.mp4>".to_string(),
                ]),
                loudness_lufs: -14.0,
            }),
            ExportFormat::ProRes4444 => Ok(ExportPlan {
                format,
                width,
                height,
                fps: timeline.fps.0,
                duration_ms,
                frames,
                ffmpeg_command: Some(vec![
                    "ffmpeg".to_string(),
                    "-f".to_string(),
                    "concat".to_string(),
                    "-safe".to_string(),
                    "0".to_string(),
                    "-i".to_string(),
                    "<clips.txt>".to_string(),
                    "-c:v".to_string(),
                    "prores_ks".to_string(),
                    "-profile:v".to_string(),
                    "4444".to_string(),
                    "-pix_fmt".to_string(),
                    "yuva444p10le".to_string(),
                    "-c:a".to_string(),
                    "pcm_s16le".to_string(),
                    "<out.mov>".to_string(),
                ]),
                loudness_lufs: -14.0,
            }),
            ExportFormat::Edl => Err(DriverError::Unsupported("EDL export: no EDL writer in Ali Studio yet (fix: write a CMX 3600 writer over Timeline v0.2)".to_string())),
            ExportFormat::Otio => Err(DriverError::Unsupported("OTIO export: Ali Studio imports OTIO JSON only; no OTIO writer yet (fix: write an OTIO JSON writer over Timeline v0.2)".to_string())),
            ExportFormat::Fcpxml => Err(DriverError::Unsupported("FCPXML export: no FCPXML writer in Ali Studio yet (fix: write an FCPXML 1.10 writer over Timeline v0.2)".to_string())),
            ExportFormat::Xmeml => Err(DriverError::Unsupported("XMEML export: no XMEML writer in Ali Studio yet (fix: write an XMEML writer over Timeline v0.2)".to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::timeline::Fps;
    use super::super::timeline::{Clip, ClipKind, Track};
    use super::*;

    fn timeline_with_clip() -> Timeline {
        let mut tl = Timeline::new(Fps::new(30.0).unwrap());
        tl.add_track(ClipKind::Video);
        let clip = Clip::new(
            "a",
            ClipKind::Video,
            "/tmp/a.mp4",
            crate::rust_form::TimeRangeMs::new(0, 2000).unwrap(),
        );
        tl.tracks[0].clips.push(clip);
        let _ = Track::new(0, ClipKind::Video);
        tl
    }

    #[test]
    fn mp4_plan() {
        let tl = timeline_with_clip();
        let plan = ExportPlan::from_timeline(ExportFormat::Mp4H264, &tl, 1920, 1080).unwrap();
        assert_eq!(plan.duration_ms, 2000);
        assert_eq!(plan.frames, 60);
        assert_eq!(plan.loudness_lufs, -14.0);
        assert!(plan.ffmpeg_command.is_some());
    }

    #[test]
    fn prores_plan() {
        let tl = timeline_with_clip();
        let plan = ExportPlan::from_timeline(ExportFormat::ProRes4444, &tl, 1920, 1080).unwrap();
        let cmd = plan.ffmpeg_command.unwrap().join(" ");
        assert!(cmd.contains("prores_ks"));
        assert!(cmd.contains("4444"));
    }

    #[test]
    fn interchange_formats_refused() {
        let tl = timeline_with_clip();
        for fmt in [
            ExportFormat::Edl,
            ExportFormat::Otio,
            ExportFormat::Fcpxml,
            ExportFormat::Xmeml,
        ] {
            let err = ExportPlan::from_timeline(fmt, &tl, 1920, 1080).unwrap_err();
            assert_eq!(err.mcp_kind(), "unsupported", "format {}", fmt.as_str());
        }
    }

    #[test]
    fn empty_timeline_refused() {
        let tl = Timeline::new(Fps::new(30.0).unwrap());
        assert!(ExportPlan::from_timeline(ExportFormat::Mp4H264, &tl, 1920, 1080).is_err());
    }

    #[test]
    fn renderable_flags() {
        assert!(ExportFormat::Mp4H264.renderable());
        assert!(ExportFormat::ProRes4444.renderable());
        assert!(!ExportFormat::Otio.renderable());
        assert_eq!(ExportFormat::all().len(), 6);
    }
}
