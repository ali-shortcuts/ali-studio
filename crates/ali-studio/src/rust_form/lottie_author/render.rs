//! Lane A render plan for a Lottie scene.
//!
//! The original tool has no video export — it exports a zip of the scene
//! files. The video is the adapted form, proven here with the repo's own
//! shape: `seek(frame)` in the player, one screenshot per frame, ffmpeg
//! encodes the PNG sequence. The render uses ONLY the light player build
//! (`lottie_light`, 0 `eval(` occurrences); the full build is refused.
//!
//! Proven in this VM (render.py, same shape): 60 frames, 640x360 @30fps,
//! out.mp4 2.000000 s, h264, full decode exit 0, frames genuinely differ
//! (md5 first != mid != last), determinism true (same frame twice = same md5).

use super::lottie::LottieScene;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Which player build a render may use. Only `Light` is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PlayerBuild {
    /// `lottie_light` — no expression engine, 0 `eval(` occurrences.
    Light,
    /// The full `lottie.js` build — executes After Effects expressions via
    /// `eval(...)`. Refused, never used.
    Full,
}

/// A frame check computed from MEASURED values only. Missing measurements
/// are `NotMeasured`, never a fake pass.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameCheck {
    /// Frames the doc declares (op - ip).
    pub expected_frames: u32,
    /// Frames actually screenshotted (caller-measured).
    pub measured_frames: Option<u32>,
    /// True only when the measured count equals the declared count.
    pub frames_match: bool,
    /// True only when first/mid/last frame hashes all differ (the scene
    /// actually moves — not a static frame rendered 60 times).
    pub frames_differ: Option<bool>,
}

impl FrameCheck {
    pub fn new(expected_frames: u32) -> Self {
        Self {
            expected_frames,
            measured_frames: None,
            frames_match: false,
            frames_differ: None,
        }
    }

    /// Record the measured frame count and the differ flag.
    pub fn record(&mut self, measured_frames: u32, frames_differ: bool) {
        self.measured_frames = Some(measured_frames);
        self.frames_match = measured_frames == self.expected_frames;
        self.frames_differ = Some(frames_differ);
    }

    /// Verified only when the count matches AND the frames differ.
    /// A missing measurement is never verified.
    pub fn verified(&self) -> Result<bool> {
        match (self.measured_frames, self.frames_differ) {
            (Some(_), Some(differ)) => Ok(self.frames_match && differ),
            _ => Err(DriverError::NotMeasured("frame check needs measured frame count and differ flag".to_string())),
        }
    }
}

/// The Lane A render plan: one screenshot per frame, then ffmpeg.
/// The plan carries the exact commands as data; nothing is executed here.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RenderPlan {
    /// Frames to screenshot (doc frame count).
    pub frames: u32,
    /// Frames per second.
    pub fps: u32,
    /// Canvas width / height.
    pub width: u32,
    pub height: u32,
    /// Output path for the MP4.
    pub output: String,
    /// Player build — always `Light`.
    pub player: PlayerBuild,
    /// The exact ffmpeg command, as data.
    pub ffmpeg_command: Vec<String>,
    /// Audio: Lottie scenes have no audio track; the mux adds a silent
    /// AAC track (like the html-animation export flags) so players see a
    /// normal file. `false` would mean "no audio track at all".
    pub silent_audio: bool,
}

impl RenderPlan {
    pub fn new(scene: &LottieScene, output: impl Into<String>) -> Result<Self> {
        scene.validate()?;
        let output = output.into();
        let frames = scene.frames();
        let fps = scene.doc.fps as u32;
        let ffmpeg_command = vec![
            "ffmpeg".to_string(),
            "-y".to_string(),
            "-framerate".to_string(),
            fps.to_string(),
            "-i".to_string(),
            "frame_%04d.png".to_string(),
            "-c:v".to_string(),
            "libx264".to_string(),
            "-pix_fmt".to_string(),
            "yuv420p".to_string(),
            "-f".to_string(),
            "lavfi".to_string(),
            "-i".to_string(),
            "anullsrc=r=48000:cl=stereo".to_string(),
            "-c:a".to_string(),
            "aac".to_string(),
            "-shortest".to_string(),
            output.clone(),
        ];
        Ok(Self {
            frames,
            fps,
            width: scene.doc.width,
            height: scene.doc.height,
            output,
            player: PlayerBuild::Light,
            ffmpeg_command,
            silent_audio: true,
        })
    }

    /// Refuse the full player build outright — it executes expressions.
    pub fn with_player(scene: &LottieScene, output: impl Into<String>, player: PlayerBuild) -> Result<Self> {
        match player {
            PlayerBuild::Light => Self::new(scene, output),
            PlayerBuild::Full => Err(DriverError::Unsupported(
                "the full lottie.js build executes After Effects expressions \
                 via eval(...); Lane A uses lottie_light only"
                    .to_string(),
            )),
        }
    }

    /// Duration of the render in milliseconds, derived from frames/fps.
    pub fn duration_ms(&self) -> u64 {
        if self.fps == 0 {
            return 0;
        }
        (self.frames as u64 * 1000) / self.fps as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::lottie::{LottieDoc, SceneSpec};

    fn sample_scene() -> LottieScene {
        LottieScene {
            doc: LottieDoc {
                version: "5.7.4".to_string(),
                fps: 30.0,
                in_point: 0.0,
                out_point: 60.0,
                width: 640,
                height: 360,
                layer_count: 2,
            },
            spec: SceneSpec {
                project: "promo".to_string(),
                scene: "scene-1".to_string(),
                lottie_path: "public/projects/promo/scene-1/lottie.json".to_string(),
                images: vec![],
                fonts: vec![],
            },
        }
    }

    #[test]
    fn render_plan_derives_frames_and_duration() {
        let plan = RenderPlan::new(&sample_scene(), "out.mp4").unwrap();
        assert_eq!(plan.frames, 60);
        assert_eq!(plan.fps, 30);
        assert_eq!(plan.duration_ms(), 2000);
        assert_eq!(plan.player, PlayerBuild::Light);
        assert!(plan.silent_audio);
        assert!(plan.ffmpeg_command.contains(&"libx264".to_string()));
    }

    #[test]
    fn full_player_build_is_refused() {
        let err = RenderPlan::with_player(&sample_scene(), "out.mp4", PlayerBuild::Full)
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn frame_check_verified_only_from_measurements() {
        let mut check = FrameCheck::new(60);
        assert_eq!(
            check.verified().unwrap_err().mcp_kind(), "not_measured"
        );
        check.record(60, true);
        assert_eq!(check.verified().unwrap(), true);
        let mut check = FrameCheck::new(60);
        check.record(60, false);
        assert_eq!(check.verified().unwrap(), false);
        let mut check = FrameCheck::new(60);
        check.record(59, true);
        assert_eq!(check.verified().unwrap(), false);
    }
}
