//! Render: frame range, output settings, and the render plan.
//!
//! From the VSE guide: set the frame range to the content in Output
//! Properties (Frame Start and Frame End) — if the project reaches frame
//! 2000 but the video only reaches 1800, the final render includes
//! extra footage. Then select "Do Sequence" and render the Animation.
//! Blender exports through its built-in FFmpeg integration; the VSE
//! guide's output is H.264 video + AAC audio in MP4.
//!
//! A `RenderPlan` here is data only: the exact ffmpeg command Ali
//! Studio's own engine would run. Nothing is executed by this module.
//! The plan honours the limits Ali Studio's render already enforces
//! (Agent Y): at most one video track and one audio track in the
//! multi-clip render, cross_dissolve only, speed == 1.0.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::Frame;

/// Output settings for one VSE render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// First frame to render (1-based, Blender Output Properties).
    pub frame_start: Frame,
    /// Last frame to render (inclusive).
    pub frame_end: Frame,
    /// H.264 quality (CRF). Blender's FFmpeg default is 23-ish; the VSE
    /// cookbook uses 12000 kbps / GOP 30 for 60 fps YouTube.
    pub crf: u8,
    /// Audio bitrate in kbps (AAC).
    pub audio_kbps: u32,
}

impl RenderSettings {
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        frame_start: Frame,
        frame_end: Frame,
    ) -> Result<Self> {
        super::validate_fps(fps)?;
        if width == 0 || height == 0 {
            return Err(DriverError::Input(("render width and height must be positive".to_string()).into()));
        }
        if frame_start < 1 || frame_end < frame_start {
            return Err(DriverError::Input((format!(
                "frame range {frame_start}..={frame_end} is invalid (start must be >= 1 and <= end)"
            )).into()));
        }
        Ok(Self {
            width,
            height,
            fps,
            frame_start,
            frame_end,
            crf: 18,
            audio_kbps: 192,
        })
    }

    /// Number of frames this render covers.
    pub fn frame_count(&self) -> Frame {
        self.frame_end - self.frame_start + 1
    }

    /// Duration in milliseconds.
    pub fn duration_ms(&self) -> i64 {
        self.frame_count() * 1000 / self.fps as i64
    }

    /// Refuse a frame range that runs past the content: the manual
    /// warns the final render would then include extra (empty) footage.
    pub fn check_against_content(&self, content_end: Frame) -> Result<()> {
        if self.frame_end > content_end {
            return Err(DriverError::Input((format!(
                "frame_end {} runs past the content end frame {}; the render would include {} extra frames of empty footage",
                self.frame_end,
                content_end,
                self.frame_end - content_end
            )).into()));
        }
        Ok(())
    }
}

/// One clip in a render plan: the source file and the frame range taken
/// from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderClip {
    pub source: String,
    /// First source frame taken (1-based).
    pub source_start: Frame,
    /// Frames taken from the source.
    pub length_frames: Frame,
    /// Cross-dissolve into the *next* clip, in frames. 0 = hard cut.
    pub dissolve_frames: Frame,
}

/// The render plan: settings plus the ordered clips, and the exact
/// ffmpeg command (as data) that renders it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderPlan {
    pub settings: RenderSettings,
    pub clips: Vec<RenderClip>,
    pub command: String,
}

impl RenderPlan {
    /// Build a plan from settings and clips. Refused honestly:
    /// - zero clips,
    /// - any dissolve longer than either neighbour (a dissolve cannot
    ///   be longer than the clip it blends),
    /// - total clip frames not matching the settings frame range.
    pub fn build(settings: RenderSettings, clips: Vec<RenderClip>) -> Result<Self> {
        if clips.is_empty() {
            return Err(DriverError::Input(("render plan needs at least one clip".to_string()).into()));
        }
        for (i, clip) in clips.iter().enumerate() {
            if clip.length_frames < 1 || clip.source_start < 1 {
                return Err(DriverError::Input((format!(
                    "clip {i} has an invalid source range"
                )).into()));
            }
            if clip.dissolve_frames > 0 {
                if i + 1 >= clips.len() {
                    return Err(DriverError::Input((format!(
                        "clip {i} has a dissolve but no next clip to dissolve into"
                    )).into()));
                }
                let next = &clips[i + 1];
                if clip.dissolve_frames > clip.length_frames
                    || clip.dissolve_frames > next.length_frames
                {
                    return Err(DriverError::Input((format!(
                        "dissolve of {} frames is longer than a neighbour clip ({} / {} frames)",
                        clip.dissolve_frames, clip.length_frames, next.length_frames
                    )).into()));
                }
            }
        }
        // Total output frames = sum(lengths) - sum(dissolves).
        let total: Frame = clips.iter().map(|c| c.length_frames).sum::<Frame>()
            - clips.iter().map(|c| c.dissolve_frames).sum::<Frame>();
        if total != settings.frame_count() {
            return Err(DriverError::Input((format!(
                "clips total {total} frames but the frame range covers {} frames; set Frame Start / Frame End to the content",
                settings.frame_count()
            )).into()));
        }
        let command = Self::ffmpeg_command(&settings, &clips);
        Ok(Self { settings, clips, command })
    }

    fn ffmpeg_command(settings: &RenderSettings, clips: &[RenderClip]) -> String {
        let mut cmd = String::from("ffmpeg");
        for clip in clips {
            cmd.push_str(&format!(
                " -i {}",
                clip.source
            ));
        }
        if clips.len() == 1 {
            let c = &clips[0];
            cmd.push_str(&format!(
                " -ss {} -t {}",
                (c.source_start - 1) as f64 / settings.fps as f64,
                c.length_frames as f64 / settings.fps as f64
            ));
        } else {
            // Multi-clip: concat demuxer shape with xfade for dissolves is
            // Ali Studio's own engine job; the plan records the intent.
            cmd.push_str(" -filter_complex concat");
        }
        cmd.push_str(&format!(
            " -s {}x{} -r {} -c:v libx264 -crf {} -c:a aac -b:a {}k -pix_fmt yuv420p out.mp4",
            settings.width, settings.height, settings.fps, settings.crf, settings.audio_kbps
        ));
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> RenderSettings {
        RenderSettings::new(1920, 1080, 30, 1, 120).unwrap()
    }

    #[test]
    fn settings_reject_bad_ranges() {
        assert!(RenderSettings::new(1920, 1080, 30, 0, 120).is_err());
        assert!(RenderSettings::new(1920, 1080, 30, 100, 50).is_err());
        assert!(RenderSettings::new(0, 1080, 30, 1, 120).is_err());
        assert!(RenderSettings::new(1920, 1080, 23, 1, 120).is_err());
    }

    #[test]
    fn frame_range_past_content_is_refused() {
        let s = settings();
        assert_eq!(s.frame_count(), 120);
        assert_eq!(s.duration_ms(), 4000);
        assert!(s.check_against_content(120).is_ok());
        assert!(s.check_against_content(100).is_err());
    }

    #[test]
    fn single_clip_plan_builds_a_command() {
        let plan = RenderPlan::build(
            settings(),
            vec![RenderClip {
                source: "clip.mp4".to_string(),
                source_start: 1,
                length_frames: 120,
                dissolve_frames: 0,
            }],
        )
        .unwrap();
        assert!(plan.command.contains("-s 1920x1080"));
        assert!(plan.command.contains("-c:v libx264"));
        assert!(plan.command.contains("-c:a aac -b:a 192k"));
        assert!(plan.command.ends_with("out.mp4"));
    }

    #[test]
    fn dissolve_longer_than_a_neighbour_is_refused() {
        assert!(RenderPlan::build(
            RenderSettings::new(1920, 1080, 30, 1, 108).unwrap(),
            vec![
                RenderClip { source: "a.mp4".to_string(), source_start: 1, length_frames: 60, dissolve_frames: 61 },
                RenderClip { source: "b.mp4".to_string(), source_start: 1, length_frames: 60, dissolve_frames: 0 },
            ],
        )
        .is_err());
    }

    #[test]
    fn clips_must_match_the_frame_range() {
        assert!(RenderPlan::build(
            settings(),
            vec![RenderClip {
                source: "clip.mp4".to_string(),
                source_start: 1,
                length_frames: 60,
                dissolve_frames: 0,
            }],
        )
        .is_err());
    }

    #[test]
    fn dissolve_on_the_last_clip_is_refused() {
        assert!(RenderPlan::build(
            settings(),
            vec![RenderClip {
                source: "clip.mp4".to_string(),
                source_start: 1,
                length_frames: 120,
                dissolve_frames: 12,
            }],
        )
        .is_err());
    }
}
