//! A HyperFrames composition, in Rust form.
//!
//! From the README's "How It Works" example: a video is one HTML element
//! with `data-composition-id`, `data-start`, `data-width`, `data-height`,
//! holding timed elements (`<video>`, `<h1>`, `<audio>`, ...) each with
//! `data-start`, `data-duration`, `data-track-index` (and `data-volume`
//! for audio). No React, no build step, no proprietary timeline format.
//! This module is the *shape* of that document — it never parses HTML
//! here (no HTML parser is vendored); the caller supplies the elements
//! as data, exactly as Ali Studio's other Rust-form modules do.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Kind of element inside a composition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ClipKind {
    /// A `<video>` element (footage).
    Video,
    /// A text / heading / overlay element.
    Text,
    /// An `<audio>` element.
    Audio,
    /// An `<img>` / still element.
    Image,
}

/// One timed element of a composition, from its `data-*` attributes.
/// Times are seconds (the README example uses seconds: data-start="1",
/// data-duration="4"); milliseconds are derived, never guessed.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Clip {
    pub kind: ClipKind,
    /// Element id (`id="title"`), when present.
    pub id: Option<String>,
    /// Source path for video/audio/image clips; None for text.
    pub src: Option<String>,
    pub start_s: f64,
    pub duration_s: f64,
    /// `data-track-index`: elements on different tracks may overlap.
    pub track_index: u32,
    /// `data-volume` for audio (0.0..=1.0); None means full volume.
    pub volume: Option<f64>,
    /// `muted` / `playsinline` for video; meaningless for other kinds.
    pub muted: bool,
}

impl Clip {
    pub fn new(kind: ClipKind, start_s: f64, duration_s: f64, track_index: u32) -> Result<Self> {
        if !(start_s >= 0.0) {
            return Err(DriverError::Input(format!(
                "clip start {start_s} must be >= 0"
            )));
        }
        if !(duration_s > 0.0) {
            return Err(DriverError::Input(format!(
                "clip duration {duration_s} must be > 0"
            )));
        }
        Ok(Self {
            kind,
            id: None,
            src: None,
            start_s,
            duration_s,
            track_index,
            volume: None,
            muted: false,
        })
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn with_src(mut self, src: impl Into<String>) -> Self {
        self.src = Some(src.into());
        self
    }

    pub fn with_volume(mut self, volume: f64) -> Result<Self> {
        if !(0.0..=1.0).contains(&volume) {
            return Err(DriverError::Input(format!(
                "clip volume {volume} must be 0.0..=1.0"
            )));
        }
        self.volume = Some(volume);
        Ok(self)
    }

    pub fn end_s(&self) -> f64 {
        self.start_s + self.duration_s
    }

    pub fn start_ms(&self) -> u64 {
        (self.start_s * 1000.0).round() as u64
    }

    pub fn end_ms(&self) -> u64 {
        (self.end_s() * 1000.0).round() as u64
    }
}

/// One HyperFrames composition: the `<div id="stage">` of the README.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Composition {
    /// `data-composition-id` — required, non-empty.
    pub id: String,
    pub width: u32,
    pub height: u32,
    /// Composition duration in seconds; must cover every clip's end.
    pub duration_s: f64,
    pub clips: Vec<Clip>,
}

impl Composition {
    pub fn new(id: impl Into<String>, width: u32, height: u32, duration_s: f64) -> Result<Self> {
        let id = id.into();
        if id.trim().is_empty() {
            return Err(DriverError::Input(
                "data-composition-id must not be empty".to_string(),
            ));
        }
        if width == 0 || height == 0 {
            return Err(DriverError::Input(
                "composition width/height must be > 0".to_string(),
            ));
        }
        if !(duration_s > 0.0) {
            return Err(DriverError::Input("composition duration must be > 0".to_string()));
        }
        Ok(Self {
            id,
            width,
            height,
            duration_s,
            clips: Vec::new(),
        })
    }

    pub fn add_clip(&mut self, clip: Clip) -> Result<()> {
        if clip.end_s() > self.duration_s + 1e-9 {
            return Err(DriverError::Input(format!(
                "clip '{}' ends at {:.3}s, past composition end {:.3}s",
                clip.id.as_deref().unwrap_or("unnamed"),
                clip.end_s(),
                self.duration_s
            )));
        }
        // Two clips on the SAME track must not overlap: that is what
        // tracks mean in the HyperFrames model (README: data-track-index).
        for other in &self.clips {
            if other.track_index == clip.track_index
                && other.start_s < clip.end_s()
                && clip.start_s < other.end_s()
            {
                return Err(DriverError::Input(format!(
                    "clip '{}' overlaps '{}' on track {}",
                    clip.id.as_deref().unwrap_or("unnamed"),
                    other.id.as_deref().unwrap_or("unnamed"),
                    clip.track_index
                )));
            }
        }
        self.clips.push(clip);
        Ok(())
    }

    /// Frame count at `fps` (rounded, same rule as Ali Studio's vawe driver).
    pub fn frame_count(&self, fps: u32) -> Result<u32> {
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input("fps must be 1..=120".to_string()));
        }
        Ok((self.duration_s * f64::from(fps)).round() as u32)
    }

    /// Time in seconds of frame `i` at `fps`.
    pub fn frame_time(i: u32, fps: u32) -> f64 {
        f64::from(i) / f64::from(fps)
    }

    /// Clips active at time `t` (start <= t < end), any track.
    pub fn active_at(&self, t: f64) -> Vec<&Clip> {
        self.clips
            .iter()
            .filter(|c| c.start_s <= t && t < c.end_s())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp() -> Composition {
        Composition::new("launch", 1920, 1080, 6.0).unwrap()
    }

    #[test]
    fn readme_example_shape() {
        // The README's own example: 6 s video on track 0, 4 s title
        // from 1 s on track 1, 6 s audio at 0.5 on track 2.
        let mut c = comp();
        c.add_clip(
            Clip::new(ClipKind::Video, 0.0, 6.0, 0)
                .unwrap()
                .with_id("intro")
                .with_src("intro.mp4"),
        )
        .unwrap();
        c.add_clip(Clip::new(ClipKind::Text, 1.0, 4.0, 1).unwrap().with_id("title"))
            .unwrap();
        c.add_clip(
            Clip::new(ClipKind::Audio, 0.0, 6.0, 2)
                .unwrap()
                .with_src("music.wav")
                .with_volume(0.5)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(c.clips.len(), 3);
        assert_eq!(c.frame_count(30).unwrap(), 180);
        assert_eq!(c.active_at(2.0).len(), 3);
        assert_eq!(c.active_at(5.5).len(), 2); // title ended at 5 s
    }

    #[test]
    fn composition_id_required() {
        assert!(Composition::new("", 1920, 1080, 6.0).is_err());
        assert!(Composition::new("  ", 1920, 1080, 6.0).is_err());
    }

    #[test]
    fn clip_past_end_refused() {
        let mut c = comp();
        let r = c.add_clip(Clip::new(ClipKind::Text, 5.0, 2.0, 0).unwrap());
        assert_eq!(r.unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn same_track_overlap_refused() {
        let mut c = comp();
        c.add_clip(Clip::new(ClipKind::Video, 0.0, 3.0, 0).unwrap())
            .unwrap();
        let r = c.add_clip(Clip::new(ClipKind::Video, 2.0, 3.0, 0).unwrap());
        assert_eq!(r.unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn different_tracks_may_overlap() {
        let mut c = comp();
        c.add_clip(Clip::new(ClipKind::Video, 0.0, 3.0, 0).unwrap())
            .unwrap();
        assert!(c
            .add_clip(Clip::new(ClipKind::Text, 2.0, 3.0, 1).unwrap())
            .is_ok());
    }

    #[test]
    fn volume_out_of_range_refused() {
        assert!(Clip::new(ClipKind::Audio, 0.0, 1.0, 0)
            .unwrap()
            .with_volume(1.5)
            .is_err());
    }

    #[test]
    fn frame_time_is_exact() {
        assert!((Composition::frame_time(30, 30) - 1.0).abs() < 1e-9);
        assert!((Composition::frame_time(0, 30) - 0.0).abs() < 1e-9);
    }
}
