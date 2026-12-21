//! The Lane A scene contract for one HTML file.
//!
//! The animation must be a pure function of time: a paused Web Animations
//! timeline with `window.__seek(t)` and `window.__duration`. No render-time
//! network fetch, no wall-clock loops, no unseeded randomness.

use super::error::{HtmlAnimError, Result};

/// One self-contained HTML scene.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SceneSpec {
    /// Short name, e.g. "wordmark".
    pub name: String,
    /// Total duration in seconds; must match `window.__duration`.
    pub duration_s: f64,
    /// Frames per second of the export.
    pub fps: u32,
    /// True when the file fetches nothing at render time (self-contained).
    #[serde(default = "default_true")]
    pub self_contained: bool,
    /// True when every animation is paused and driven only via `__seek`.
    #[serde(default = "default_true")]
    pub paused_timeline: bool,
    /// True when the file uses wall-clock timers / `Math.random()` unseeded.
    #[serde(default)]
    pub wall_clock: bool,
}

fn default_true() -> bool {
    true
}

impl SceneSpec {
    pub fn new(name: &str, duration_s: f64, fps: u32) -> Self {
        SceneSpec {
            name: name.to_string(),
            duration_s,
            fps,
            self_contained: true,
            paused_timeline: true,
            wall_clock: false,
        }
    }

    /// Enforce the Lane A contract. Any violation is an Input error, never
    /// silently accepted.
    pub fn validate(&self) -> Result<()> {
        if self.name.is_empty() {
            return Err(HtmlAnimError::Input(
                "scene name must not be empty".to_string(),
            ));
        }
        if !(self.duration_s > 0.0) || self.duration_s > 600.0 {
            return Err(HtmlAnimError::Input(format!(
                "duration {}s out of range (0, 600]",
                self.duration_s
            )));
        }
        if self.fps == 0 || self.fps > 120 {
            return Err(HtmlAnimError::Input(format!(
                "fps {} out of range 1..=120",
                self.fps
            )));
        }
        if !self.self_contained {
            return Err(HtmlAnimError::Input(
                "scene is not self-contained: render-time network fetch forbidden".to_string(),
            ));
        }
        if !self.paused_timeline {
            return Err(HtmlAnimError::Input(
                "scene has no paused timeline: seek must drive every animation".to_string(),
            ));
        }
        if self.wall_clock {
            return Err(HtmlAnimError::Input(
                "scene uses wall-clock time or unseeded randomness: preview and export would differ"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// Frame index at time `t` seconds (0-based, clamped to the last frame).
    pub fn frame_at(&self, t: f64) -> u32 {
        let total = (self.duration_s * self.fps as f64).round() as u32;
        let idx = (t * self.fps as f64).floor() as i64;
        idx.clamp(0, total.saturating_sub(1) as i64) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_scene_passes() {
        assert!(SceneSpec::new("wordmark", 2.0, 30).validate().is_ok());
    }

    #[test]
    fn network_fetch_refused() {
        let mut s = SceneSpec::new("x", 2.0, 30);
        s.self_contained = false;
        assert!(s.validate().is_err());
    }

    #[test]
    fn wall_clock_refused() {
        let mut s = SceneSpec::new("x", 2.0, 30);
        s.wall_clock = true;
        assert!(s.validate().is_err());
    }

    #[test]
    fn frame_at_clamps() {
        let s = SceneSpec::new("x", 2.0, 30);
        assert_eq!(s.frame_at(0.0), 0);
        assert_eq!(s.frame_at(0.5), 15);
        assert_eq!(s.frame_at(2.0), 59);
        assert_eq!(s.frame_at(99.0), 59);
    }
}
