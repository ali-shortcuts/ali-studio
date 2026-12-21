//! Render configuration: Manim's quality flags and defaults, as data.
//! Manim's `default.cfg` ships 1920x1080 at 60 fps; the `-q` flags pick
//! lower presets. The OpenGL renderer is a separate path and is refused
//! (no GPU here); only the Cairo (default) renderer shape is modelled.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::manim::{Fps};

/// A render quality preset, matching Manim's `-q` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    /// `-ql`: 854x480, 15 fps.
    Low,
    /// `-qm`: 1280x720, 30 fps.
    Medium,
    /// `-qh`: 1920x1080, 60 fps (also Manim's default.cfg).
    High,
    /// `-qk`: 3840x2160, 60 fps.
    Production,
    /// Custom width/height/fps.
    Custom { width: u32, height: u32, fps: Fps },
}

impl Quality {
    /// (width, height, fps) for the preset.
    pub fn dimensions(&self) -> (u32, u32, Fps) {
        match self {
            Quality::Low => (854, 480, Fps::new(15).unwrap()),
            Quality::Medium => (1280, 720, Fps::new(30).unwrap()),
            Quality::High => (1920, 1080, Fps::new(60).unwrap()),
            Quality::Production => (3840, 2160, Fps::new(60).unwrap()),
            Quality::Custom { width, height, fps } => (*width, *height, *fps),
        }
    }

    /// Parse a Manim quality flag (`-ql`, `-qm`, `-qh`, `-qk`).
    pub fn parse_flag(flag: &str) -> Option<Self> {
        Some(match flag {
            "-ql" | "l" => Quality::Low,
            "-qm" | "m" => Quality::Medium,
            "-qh" | "h" => Quality::High,
            "-qk" | "k" => Quality::Production,
            _ => return None,
        })
    }
}

/// Full render configuration for one scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderConfig {
    pub quality: Quality,
    /// Output container Manim writes via ffmpeg (always mp4 here).
    pub format: OutputFormat,
    /// Whether the Cairo renderer (default) or OpenGL is requested.
    /// OpenGL is refused at plan time.
    pub renderer: Renderer,
    /// Loudness target for any voiceover track mixed in by Ali Studio
    /// (Manim itself has no audio; the value is Ali Studio's -14 LUFS).
    pub loudness_lufs: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Mp4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    /// Default Cairo renderer — CPU, frame-by-frame, seekable.
    Cairo,
    /// OpenGL renderer — needs a GPU. Refused.
    OpenGl,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            quality: Quality::High,
            format: OutputFormat::Mp4,
            renderer: Renderer::Cairo,
            loudness_lufs: -14.0,
        }
    }
}

impl RenderConfig {
    pub fn validate(&self) -> Result<()> {
        if let Renderer::OpenGl = self.renderer {
            return Err(DriverError::Unsupported(
                "OpenGL renderer needs a GPU; this VM has none".into(),
            ));
        }
        let (w, h, _) = self.quality.dimensions();
        if w == 0 || h == 0 {
            return Err(DriverError::Input("render dimensions must be > 0".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_1080p60() {
        let c = RenderConfig::default();
        assert_eq!(c.quality.dimensions(), (1920, 1080, Fps::new(60).unwrap()));
    }

    #[test]
    fn quality_flags_parse() {
        assert_eq!(Quality::parse_flag("-ql"), Some(Quality::Low));
        assert_eq!(Quality::parse_flag("-qm"), Some(Quality::Medium));
        assert_eq!(Quality::parse_flag("-qh"), Some(Quality::High));
        assert_eq!(Quality::parse_flag("-qk"), Some(Quality::Production));
        assert_eq!(Quality::parse_flag("-qz"), None);
    }

    #[test]
    fn low_preset_dimensions() {
        assert_eq!(Quality::Low.dimensions(), (854, 480, Fps::new(15).unwrap()));
    }

    #[test]
    fn opengl_refused() {
        let mut c = RenderConfig::default();
        c.renderer = Renderer::OpenGl;
        assert!(matches!(c.validate(), Err(DriverError::Unsupported(_))));
    }
}
