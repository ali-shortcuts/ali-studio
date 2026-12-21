//! Export: one scene rendered to a video file.
//!
//! Settings come from the scene's `diffusion.export.<id>` entry in the
//! project's `package.json`; a scene without one exports with the
//! defaults (1080p H.264 MP4, AAC audio). The output path's extension
//! picks the container, overriding the configured format; a codec the
//! container cannot hold is swapped for the container's own (Opus for
//! WebM and Ogg audio, VP9 for WebM video). One export runs at a time.
//! This module builds the plan as data — the exact ffmpeg command —
//! and never executes it.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::diffusion_editor::Outcome;
use super::outcome_to_result;

/// Container the output path picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Mp4,
    Webm,
    Ogg,
    Mov,
}

impl Container {
    pub fn from_extension(ext: &str) -> Result<Container> {
        match ext.to_ascii_lowercase().as_str() {
            "mp4" => Ok(Container::Mp4),
            "webm" => Ok(Container::Webm),
            "ogg" => Ok(Container::Ogg),
            "mov" => Ok(Container::Mov),
            _ => Err(DriverError::Input("output path must end in .mp4, .webm, .ogg or .mov".into())),
        }
    }

    /// Whether this container can hold the given video codec.
    pub fn holds_video_codec(&self, codec: VideoCodec) -> bool {
        match self {
            Container::Mp4 | Container::Mov => {
                matches!(codec, VideoCodec::Avc | VideoCodec::Hevc | VideoCodec::Vp9 | VideoCodec::Av1)
            }
            Container::Webm => matches!(codec, VideoCodec::Vp9 | VideoCodec::Vp8 | VideoCodec::Av1),
            Container::Ogg => false,
        }
    }

    /// Whether this container can hold the given audio codec.
    pub fn holds_audio_codec(&self, codec: AudioCodec) -> bool {
        match self {
            Container::Mp4 | Container::Mov => matches!(codec, AudioCodec::Aac),
            Container::Webm | Container::Ogg => matches!(codec, AudioCodec::Opus),
        }
    }
}

/// Video codecs the export settings name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    Avc,
    Hevc,
    Vp9,
    Av1,
    Vp8,
}

impl VideoCodec {
    pub fn ffmpeg_name(&self) -> &'static str {
        match self {
            VideoCodec::Avc => "libx264",
            VideoCodec::Hevc => "libx265",
            VideoCodec::Vp9 => "libvpx-vp9",
            VideoCodec::Av1 => "libsvtav1",
            VideoCodec::Vp8 => "libvpx",
        }
    }
}

/// Audio codecs the export settings name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    Aac,
    Opus,
}

impl AudioCodec {
    pub fn ffmpeg_name(&self) -> &'static str {
        match self {
            AudioCodec::Aac => "aac",
            AudioCodec::Opus => "libopus",
        }
    }
}

/// Export settings for one scene (the `diffusion.export.<id>` entry).
#[derive(Debug, Clone, PartialEq)]
pub struct ExportSettings {
    /// Shorter-side "p" number: 720 | 1080 | 1440 | 2160.
    pub resolution_p: u32,
    pub fps: u32,
    pub video_codec: VideoCodec,
    pub video_bitrate_bps: u32,
    pub audio_codec: AudioCodec,
    pub audio_sample_rate: u32,
    pub audio_bitrate_bps: u32,
    pub video_enabled: bool,
    pub audio_enabled: bool,
}

impl Default for ExportSettings {
    /// The defaults: 1080p H.264 MP4, AAC audio.
    fn default() -> Self {
        ExportSettings {
            resolution_p: 1080,
            fps: 30,
            video_codec: VideoCodec::Avc,
            video_bitrate_bps: 12_000_000,
            audio_codec: AudioCodec::Aac,
            audio_sample_rate: 48_000,
            audio_bitrate_bps: 128_000,
            video_enabled: true,
            audio_enabled: true,
        }
    }
}

impl ExportSettings {
    /// Validate the settings the way the app's export panel would.
    pub fn validate(&self) -> Outcome {
        if !matches!(self.resolution_p, 720 | 1080 | 1440 | 2160) {
            return Outcome::Input("resolution must be 720, 1080, 1440 or 2160");
        }
        if self.fps == 0 || self.fps > 120 {
            return Outcome::Input("fps must be 1..=120");
        }
        if self.video_enabled && self.video_bitrate_bps == 0 {
            return Outcome::Input("video bitrate must be positive");
        }
        if self.audio_enabled && self.audio_bitrate_bps == 0 {
            return Outcome::Input("audio bitrate must be positive");
        }
        Outcome::Ok
    }
}

/// An export plan: the resolved codecs (after the container swap) and
/// the exact ffmpeg command as data — never executed.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub scene_id: String,
    pub container: Container,
    pub video_codec: VideoCodec,
    pub audio_codec: AudioCodec,
    pub settings: ExportSettings,
    /// The exact ffmpeg command, as data.
    pub ffmpeg_command: String,
    /// Notes on what the container swap changed, if anything.
    pub swaps: Vec<String>,
}

impl ExportPlan {
    /// Build a plan for one scene. The output path's extension picks
    /// the container; a codec the container cannot hold is swapped for
    /// the container's own and the swap is recorded.
    pub fn build(scene_id: &str, output_path: &str, settings: ExportSettings) -> Result<ExportPlan> {
        let v = settings.validate();
        if let Err(e) = outcome_to_result(v) {
            return Err(e);
        }
        let ext = output_path
            .rsplit('.')
            .next()
            .filter(|e| *e != output_path)
            .ok_or_else(|| DriverError::Input("output path must end in .mp4, .webm, .ogg or .mov".into()))?;
        let container = Container::from_extension(ext)?;
        let mut swaps = Vec::new();

        let video_codec = if settings.video_enabled && !container.holds_video_codec(settings.video_codec) {
            let replacement = match container {
                Container::Webm => VideoCodec::Vp9,
                Container::Ogg => VideoCodec::Vp9,
                _ => VideoCodec::Avc,
            };
            swaps.push(format!(
                "video codec {:?} cannot be held by {:?}; using {:?}",
                settings.video_codec, container, replacement
            ));
            replacement
        } else {
            settings.video_codec
        };
        let audio_codec = if settings.audio_enabled && !container.holds_audio_codec(settings.audio_codec) {
            let replacement = match container {
                Container::Webm | Container::Ogg => AudioCodec::Opus,
                _ => AudioCodec::Aac,
            };
            swaps.push(format!(
                "audio codec {:?} cannot be held by {:?}; using {:?}",
                settings.audio_codec, container, replacement
            ));
            replacement
        } else {
            settings.audio_codec
        };

        // Ogg is audio-only: video is dropped, never silently kept.
        let video_enabled = settings.video_enabled && container != Container::Ogg;
        if settings.video_enabled && container == Container::Ogg {
            swaps.push("ogg is audio-only; video dropped".to_string());
        }

        let h = settings.resolution_p;
        let ffmpeg_command = if video_enabled {
            format!(
                "ffmpeg -y -i <scene-render> -vf scale=-2:{h} -r {} -c:v {} -b:v {} -c:a {} -ar {} -b:a {} {output_path}",
                settings.fps,
                video_codec.ffmpeg_name(),
                settings.video_bitrate_bps,
                audio_codec.ffmpeg_name(),
                settings.audio_sample_rate,
                settings.audio_bitrate_bps,
            )
        } else {
            format!(
                "ffmpeg -y -i <scene-render> -vn -c:a {} -ar {} -b:a {} {output_path}",
                audio_codec.ffmpeg_name(),
                settings.audio_sample_rate,
                settings.audio_bitrate_bps,
            )
        };

        Ok(ExportPlan {
            scene_id: scene_id.to_string(),
            container,
            video_codec,
            audio_codec,
            settings,
            ffmpeg_command,
            swaps,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_1080p_h264_aac() {
        let s = ExportSettings::default();
        assert_eq!(s.resolution_p, 1080);
        assert_eq!(s.video_codec, VideoCodec::Avc);
        assert_eq!(s.audio_codec, AudioCodec::Aac);
        assert_eq!(s.validate(), Outcome::Ok);
    }

    #[test]
    fn mp4_keeps_avc_aac_with_no_swaps() {
        let plan = ExportPlan::build("intro", "/tmp/out.mp4", ExportSettings::default()).unwrap();
        assert_eq!(plan.container, Container::Mp4);
        assert_eq!(plan.video_codec, VideoCodec::Avc);
        assert!(plan.swaps.is_empty());
        assert!(plan.ffmpeg_command.contains("libx264"));
        assert!(plan.ffmpeg_command.contains("/tmp/out.mp4"));
    }

    #[test]
    fn webm_swaps_avc_to_vp9_and_aac_to_opus() {
        let plan = ExportPlan::build("intro", "/tmp/out.webm", ExportSettings::default()).unwrap();
        assert_eq!(plan.video_codec, VideoCodec::Vp9);
        assert_eq!(plan.audio_codec, AudioCodec::Opus);
        assert_eq!(plan.swaps.len(), 2);
    }

    #[test]
    fn ogg_is_audio_only() {
        let plan = ExportPlan::build("intro", "/tmp/out.ogg", ExportSettings::default()).unwrap();
        assert_eq!(plan.container, Container::Ogg);
        assert!(plan.ffmpeg_command.contains("-vn"));
        assert!(plan.swaps.iter().any(|s| s.contains("audio-only")));
    }

    #[test]
    fn bad_extension_and_resolution_refused() {
        assert_eq!(
            ExportPlan::build("intro", "/tmp/out.avi", ExportSettings::default()),
            Err(DriverError::Input("output path must end in .mp4, .webm, .ogg or .mov".into()))
        );
        let mut s = ExportSettings::default();
        s.resolution_p = 900;
        assert_eq!(s.validate(), Outcome::Input("resolution must be 720, 1080, 1440 or 2160"));
    }
}
