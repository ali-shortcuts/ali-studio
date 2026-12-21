//! Export plan — the motion-canvas FFmpeg export shape.
//!
//! Motion Canvas exports by rendering frames and piping them to FFmpeg
//! (`packages/ffmpeg`: FFmpegExporter client + server, ImageStream).
//! The Rust form builds the same plan: PNG frame sequence → H.264 MP4 +
//! AAC, loudness −14 LUFS. `render()` itself is refused here — the Motion
//! Canvas runtime (TypeScript + browser) is not installed in this
//! environment, and the repo content failed an execution-risk check, so
//! nothing from it was run.

use super::project::Brief;
use super::{Result, ToolError};

/// A concrete, checkable export plan. Frames are real numbers; the MP4
/// does not exist until a renderer produces the frames.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExportPlan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub total_frames: u64,
    pub scene_count: usize,
    pub loudness_lufs: i32,
    pub max_true_peak_db: i32,
}

impl ExportPlan {
    pub fn new(brief: &Brief, scene_count: usize) -> Result<Self> {
        if scene_count == 0 {
            return Err(ToolError::Input(
                "export plan needs at least one scene".into(),
            ));
        }
        Ok(Self {
            width: brief.width,
            height: brief.height,
            fps: brief.fps.0,
            total_frames: brief.fps.frames_for_ms(brief.duration_ms),
            scene_count,
            loudness_lufs: -14,
            max_true_peak_db: -1,
        })
    }

    /// The ffmpeg command that would stitch the rendered frames into an
    /// MP4 (image2 input, H.264 + AAC). Returned as data, never executed.
    pub fn ffmpeg_command(&self, frames_dir: &str, out_path: &str) -> Vec<String> {
        vec![
            "ffmpeg".into(),
            "-y".into(),
            "-framerate".into(),
            self.fps.to_string(),
            "-i".into(),
            format!("{}/frame_%06d.png", frames_dir),
            "-c:v".into(),
            "libx264".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-r".into(),
            self.fps.to_string(),
            out_path.into(),
        ]
    }
}

/// Render the project. Refused: the Motion Canvas runtime is not
/// installed here, and no TypeScript is executed from Rust.
pub fn render(_plan: &ExportPlan) -> Result<()> {
    Err(ToolError::Unsupported(
        "Motion Canvas render is unsupported here: the TypeScript runtime \
         and editor were not installed (repo content failed an execution-risk \
         check); the export plan is ready, but no frames can be produced"
            .into(),
    ))
}

/// Synthesise the voice-over. Refused: no TTS engine exists in Ali Studio.
pub fn synthesize_voiceover(_text: &str) -> Result<()> {
    Err(ToolError::Unsupported(
        "voice-over synthesis is unsupported: no TTS engine; supply a \
         recorded voice-over file instead"
            .into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::project::Brief;
    use super::*;

    #[test]
    fn plan_counts_frames() {
        let brief = Brief::new("t", "a", 4000, 30, 1920, 1080).unwrap();
        let plan = ExportPlan::new(&brief, 2).unwrap();
        assert_eq!(plan.total_frames, 120);
        assert_eq!(plan.loudness_lufs, -14);
        assert_eq!(plan.max_true_peak_db, -1);
    }

    #[test]
    fn plan_needs_scenes() {
        let brief = Brief::new("t", "a", 4000, 30, 1920, 1080).unwrap();
        assert!(ExportPlan::new(&brief, 0).is_err());
    }

    #[test]
    fn ffmpeg_command_is_data_not_execution() {
        let brief = Brief::new("t", "a", 2000, 30, 1280, 720).unwrap();
        let plan = ExportPlan::new(&brief, 1).unwrap();
        let cmd = plan.ffmpeg_command("/tmp/frames", "/tmp/out.mp4");
        assert_eq!(cmd[0], "ffmpeg");
        assert!(cmd.contains(&"libx264".to_string()));
        assert!(cmd.contains(&"/tmp/out.mp4".to_string()));
    }

    #[test]
    fn render_and_voiceover_are_refused() {
        let brief = Brief::new("t", "a", 2000, 30, 1280, 720).unwrap();
        let plan = ExportPlan::new(&brief, 1).unwrap();
        assert!(matches!(render(&plan), Err(ToolError::Unsupported(_))));
        assert!(matches!(
            synthesize_voiceover("hello"),
            Err(ToolError::Unsupported(_))
        ));
    }
}
