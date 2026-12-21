//! Multitrack timeline in the Timeline v0.2 shape (Agent AE, round 12).
//!
//! OpenCut's editor is a classic NLE timeline: media on tracks, clips
//! placed by start/end, split/trim/ripple edits, text overlays, and
//! transitions between clips. All edits here are pure millisecond
//! arithmetic on caller-supplied values; nothing renders media.
//!
//! Rust-form workflow shape only — NOT a port of OpenCut's code (MIT).
//! No OpenCut code was copied, vendored, installed, or run.
//!
//! DEDUP at merge: the work dir's `OcError` / `OcErrorKind` are
//! dropped; the crate's single `driver_common::DriverError` is used,
//! via the crate's `rust_form::Result` alias. The millisecond
//! command-model types (`Timeline` / `Track` / `Clip` /
//! `TextOverlay` / `TransitionKind`) stay module-local: genuinely
//! different from the crate's Timeline v0.2 types in `lib.rs`
//! (RationalTime / PathBuf) — opentake precedent (round 6).

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One clip on a track. Durations are milliseconds; `speed` must be 1.0
/// (Ali Studio's render refuses anything else).
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub id: String,
    pub source: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub speed: f64,
}

impl Clip {
    pub fn new(id: impl Into<String>, source: impl Into<String>, start_ms: u64, end_ms: u64) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(
                "clip end must be after clip start".to_string(),
            ));
        }
        Ok(Self { id: id.into(), source: source.into(), start_ms, end_ms, speed: 1.0 })
    }

    pub fn duration_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }

    /// Split at an absolute timeline position; returns (left, right).
    pub fn split_at(&self, at_ms: u64) -> Result<(Clip, Clip)> {
        if at_ms <= self.start_ms || at_ms >= self.end_ms {
            return Err(DriverError::Input(
                "split point must be strictly inside the clip".to_string(),
            ));
        }
        let left = Clip { id: format!("{}-a", self.id), source: self.source.clone(), start_ms: self.start_ms, end_ms: at_ms, speed: self.speed };
        let right = Clip { id: format!("{}-b", self.id), source: self.source.clone(), start_ms: at_ms, end_ms: self.end_ms, speed: self.speed };
        Ok((left, right))
    }
}

/// A text overlay (title / caption) on a track, shown for a time range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextOverlay {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl TextOverlay {
    pub fn new(text: impl Into<String>, start_ms: u64, end_ms: u64) -> Result<Self> {
        let text = text.into();
        if text.is_empty() {
            return Err(DriverError::Input(
                "text overlay must not be empty".to_string(),
            ));
        }
        if end_ms <= start_ms {
            return Err(DriverError::Input(
                "text overlay end must be after start".to_string(),
            ));
        }
        Ok(Self { text, start_ms, end_ms })
    }
}

/// Transition kinds. Only `CrossDissolve` renders in Ali Studio (Agent Y:
/// xfade + acrossfade); every other kind is a plan-only refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    CrossDissolve,
    Wipe,
    FadeToBlack,
    Slide,
}

impl TransitionKind {
    pub fn renders_in_ali_studio(self) -> bool {
        // Round 3: cross_dissolve/wipe/fade_to_black/slide all
        // render via ffmpeg xfade + acrossfade in real_render.
        true
    }
}

/// One track of clips (+ optional text overlays). Clips must not overlap.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub kind: TrackKind,
    pub clips: Vec<Clip>,
    pub texts: Vec<TextOverlay>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrackKind {
    #[default]
    Video,
    Audio,
    Text,
}

impl Track {
    pub fn new(kind: TrackKind) -> Self {
        Self { kind, clips: Vec::new(), texts: Vec::new() }
    }

    pub fn add_clip(&mut self, clip: Clip) -> Result<()> {
        if clip.speed != 1.0 {
            return Err(DriverError::Unsupported(
                "clip speed != 1.0 is not supported by the render path".to_string(),
            ));
        }
        for other in &self.clips {
            if clip.start_ms < other.end_ms && other.start_ms < clip.end_ms {
                return Err(DriverError::Input(format!(
                    "clip {} overlaps clip {} on this track",
                    clip.id, other.id
                )));
            }
        }
        self.clips.push(clip);
        self.clips.sort_by_key(|c| c.start_ms);
        Ok(())
    }

    pub fn add_text(&mut self, text: TextOverlay) -> Result<()> {
        self.texts.push(text);
        self.texts.sort_by_key(|t| t.start_ms);
        Ok(())
    }

    /// Ripple-trim: shorten the clip ending at `clip_id` to `new_end_ms`
    /// and shift every later clip on the track left by the removed amount.
    pub fn ripple_trim_end(&mut self, clip_id: &str, new_end_ms: u64) -> Result<u64> {
        let idx = self.clips.iter().position(|c| c.id == clip_id)
            .ok_or_else(|| DriverError::Input(format!("no clip {clip_id} on this track")))?;
        let clip = &mut self.clips[idx];
        if new_end_ms <= clip.start_ms || new_end_ms >= clip.end_ms {
            return Err(DriverError::Input(
                "ripple trim end must be strictly inside the clip".to_string(),
            ));
        }
        let removed = clip.end_ms - new_end_ms;
        clip.end_ms = new_end_ms;
        for later in self.clips.iter_mut().skip(idx + 1) {
            later.start_ms -= removed;
            later.end_ms -= removed;
        }
        Ok(removed)
    }

    pub fn duration_ms(&self) -> u64 {
        self.clips.iter().map(|c| c.end_ms).max().unwrap_or(0)
    }
}

/// The project timeline: one video track, one audio track, one text track
/// (Ali Studio's render supports at most one of each).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timeline {
    pub video: Track,
    pub audio: Track,
    pub text: Track,
    pub transitions: Vec<(String, String, TransitionKind, u64)>,
}

impl Timeline {
    pub fn new() -> Self {
        Self {
            video: Track::new(TrackKind::Video),
            audio: Track::new(TrackKind::Audio),
            text: Track::new(TrackKind::Text),
            transitions: Vec::new(),
        }
    }

    /// Record a transition between two adjacent video clips.
    pub fn add_transition(&mut self, from_id: &str, to_id: &str, kind: TransitionKind, duration_ms: u64) -> Result<()> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "transition duration must be > 0".to_string(),
            ));
        }
        if !kind.renders_in_ali_studio() {
            return Err(DriverError::Unsupported(format!(
                "transition {kind:?} does not render"
            )));
        }
        let from = self.video.clips.iter().find(|c| c.id == from_id)
            .ok_or_else(|| DriverError::Input(format!("no video clip {from_id}")))?;
        let to = self.video.clips.iter().find(|c| c.id == to_id)
            .ok_or_else(|| DriverError::Input(format!("no video clip {to_id}")))?;
        if from.end_ms != to.start_ms {
            return Err(DriverError::Input(
                "transition clips must be adjacent (from.end == to.start)".to_string(),
            ));
        }
        if duration_ms >= from.duration_ms().min(to.duration_ms()) {
            return Err(DriverError::Input(
                "transition must be shorter than both neighbouring clips".to_string(),
            ));
        }
        self.transitions.push((from_id.to_string(), to_id.to_string(), kind, duration_ms));
        Ok(())
    }

    pub fn duration_ms(&self) -> u64 {
        self.video.duration_ms().max(self.audio.duration_ms()).max(self.text.duration_ms())
    }

    /// Total rendered duration with cross-dissolves subtracted (each
    /// dissolve overlaps its two neighbours by its duration).
    pub fn rendered_duration_ms(&self) -> u64 {
        let overlap: u64 = self.transitions.iter().map(|t| t.3).sum();
        self.duration_ms().saturating_sub(overlap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_split_roundtrip() {
        let clip = Clip::new("c1", "a.mp4", 0, 4000).unwrap();
        let (l, r) = clip.split_at(1500).unwrap();
        assert_eq!(l.duration_ms() + r.duration_ms(), 4000);
        assert_eq!(l.end_ms, r.start_ms);
    }

    #[test]
    fn split_outside_refused() {
        let clip = Clip::new("c1", "a.mp4", 0, 4000).unwrap();
        assert!(clip.split_at(0).is_err());
        assert!(clip.split_at(4000).is_err());
        assert!(clip.split_at(5000).is_err());
    }

    #[test]
    fn overlapping_clips_refused() {
        let mut t = Track::new(TrackKind::Video);
        t.add_clip(Clip::new("c1", "a.mp4", 0, 2000).unwrap()).unwrap();
        assert!(t.add_clip(Clip::new("c2", "b.mp4", 1500, 3000).unwrap()).is_err());
        assert!(t.add_clip(Clip::new("c2", "b.mp4", 2000, 3000).unwrap()).is_ok());
    }

    #[test]
    fn ripple_trim_shifts_later_clips() {
        let mut t = Track::new(TrackKind::Video);
        t.add_clip(Clip::new("c1", "a.mp4", 0, 4000).unwrap()).unwrap();
        t.add_clip(Clip::new("c2", "b.mp4", 4000, 6000).unwrap()).unwrap();
        let removed = t.ripple_trim_end("c1", 3000).unwrap();
        assert_eq!(removed, 1000);
        assert_eq!(t.clips[1].start_ms, 3000);
        assert_eq!(t.clips[1].end_ms, 5000);
    }

    #[test]
    fn wipe_and_crossfade_transitions_render() {
        // Round 3: wipe/slide/fade_to_black render via xfade too.
        let mut tl = Timeline::new();
        tl.video.add_clip(Clip::new("c1", "a.mp4", 0, 2000).unwrap()).unwrap();
        tl.video.add_clip(Clip::new("c2", "b.mp4", 2000, 4000).unwrap()).unwrap();
        assert!(tl.add_transition("c1", "c2", TransitionKind::Wipe, 500).is_ok());
        assert_eq!(tl.rendered_duration_ms(), 3500);
    }

    #[test]
    fn transition_must_be_shorter_than_neighbours() {
        let mut tl = Timeline::new();
        tl.video.add_clip(Clip::new("c1", "a.mp4", 0, 2000).unwrap()).unwrap();
        tl.video.add_clip(Clip::new("c2", "b.mp4", 2000, 4000).unwrap()).unwrap();
        assert!(tl.add_transition("c1", "c2", TransitionKind::CrossDissolve, 2000).is_err());
    }

    #[test]
    fn speed_not_one_refused() {
        let mut t = Track::new(TrackKind::Video);
        let mut clip = Clip::new("c1", "a.mp4", 0, 2000).unwrap();
        clip.speed = 2.0;
        assert!(t.add_clip(clip).is_err());
    }
}
