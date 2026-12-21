//! Export plan: frames → ffmpeg MP4, as data.
//!
//! Mirrors oxframe-export's shape: frames are piped to ffmpeg
//! (mp4/webm/ProRes, audio muxing, waveform) and the project loudness
//! target is −14 LUFS, the same target Ali Studio uses everywhere.
//! The plan carries the exact ffmpeg command as data; it never runs it.
//! Voice synthesis, 3D/GPU rendering and the MCP server are refused as
//! `Unsupported` — they need the real oxframe runtime or a TTS provider.

use super::project::OxSceneSpec;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Loudness target, shared with the rest of Ali Studio.
pub const TARGET_LUFS: f64 = -14.0;
pub const TARGET_TP_DB: f64 = -1.0;

/// One render command, as data. `frames` are the frame numbers to
/// render; the renderer (oxframe runtime or a Lane A driver) produces
/// one PNG per frame, and ffmpeg muxes them.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RenderCommand {
    pub ffmpeg_args: Vec<String>,
    pub frames: u32,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExportPlan {
    pub name: String,
    pub total_frames: u32,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub duration_s: f64,
    pub loudness_lufs: f64,
    pub commands: Vec<RenderCommand>,
}

impl ExportPlan {
    pub fn from_scenes(name: &str, scenes: &[OxSceneSpec]) -> Result<Self> {
        if scenes.is_empty() {
            return Err(DriverError::Input(
                "cannot export a project with no scenes".into(),
            ));
        }
        let fps = scenes[0].fps;
        let (width, height) = (scenes[0].width, scenes[0].height);
        if scenes
            .iter()
            .any(|s| s.fps != fps || s.width != width || s.height != height)
        {
            return Err(DriverError::Input(
                "all scenes in one export must share size and fps".into(),
            ));
        }
        let total_frames: u32 = scenes.iter().map(OxSceneSpec::total_frames).sum();
        let commands = scenes
            .iter()
            .map(|s| RenderCommand {
                ffmpeg_args: vec![
                    "ffmpeg".into(),
                    "-framerate".into(),
                    fps.to_string(),
                    "-i".into(),
                    "frame_%04d.png".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                    "-r".into(),
                    fps.to_string(),
                    format!("{name}.mp4"),
                ],
                frames: s.total_frames(),
                fps,
                width,
                height,
            })
            .collect();
        Ok(Self {
            name: name.into(),
            total_frames,
            fps,
            width,
            height,
            duration_s: total_frames as f64 / fps as f64,
            loudness_lufs: TARGET_LUFS,
            commands,
        })
    }
}

/// Refusals, kept explicit so nothing is faked:
/// - voice synthesis needs a caller-supplied TTS provider (oxframe
///   calls no speech service itself)
/// - 3D and GPU rendering need the oxframe runtime with those features
/// - the MCP server (`oxframe mcp`) is a separate service, not a render
pub fn refuse_voice_synthesis() -> DriverError {
    DriverError::Unsupported(
        "voice synthesis needs a caller-supplied TtsProvider; oxframe calls no speech service"
            .into(),
    )
}

pub fn refuse_gpu_render() -> DriverError {
    DriverError::Unsupported("GPU/3D render needs the oxframe runtime with the gpu/3d features; only the CPU frame plan is modelled here".into())
}

pub fn refuse_mcp() -> DriverError {
    DriverError::Unsupported("oxframe mcp is a separate preview/MCP service, not a render".into())
}

#[cfg(test)]
mod tests {
    use super::super::project::{OxSceneSpec, Step};
    use super::*;

    fn scene(frames: u32) -> OxSceneSpec {
        OxSceneSpec::new(1920, 1080, 60)
            .unwrap()
            .add_step(Step::Wait { frames })
    }

    #[test]
    fn plan_derives_duration_and_command() {
        let p = ExportPlan::from_scenes("demo", &[scene(61)]).unwrap();
        assert_eq!(p.total_frames, 61);
        assert!((p.duration_s - 61.0 / 60.0).abs() < 1e-9);
        assert_eq!(p.loudness_lufs, -14.0);
        assert_eq!(p.commands.len(), 1);
        assert!(p.commands[0].ffmpeg_args.contains(&"libx264".to_string()));
    }

    #[test]
    fn mixed_fps_is_refused() {
        let a = scene(30);
        let b = OxSceneSpec::new(1920, 1080, 30)
            .unwrap()
            .add_step(Step::Wait { frames: 30 });
        assert!(ExportPlan::from_scenes("demo", &[a, b]).is_err());
    }

    #[test]
    fn empty_export_is_refused() {
        assert!(ExportPlan::from_scenes("demo", &[]).is_err());
    }
}
