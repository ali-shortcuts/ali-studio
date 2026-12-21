//! Strips: the VSE's unit of media on the timeline.
//!
//! From the Blender Manual: "A strip is a container which carries frames
//! provided by one or more sources (input). It is defined by a Start Frame
//! and a Length, and is displayed as a colored horizontal rectangle."
//! Strip colours in the manual: Scene light green, Clip dark blue, Mask
//! red, Movie aquamarine, Image purple, Sound turquoise; each effect
//! strip has its own colour.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::{frame_to_ms, Frame};

/// Kind of strip, as listed by the Blender Manual (strip types) and the
/// VSE guide (Movie, Image, Audio, Color, Text, Scene, Meta).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StripKind {
    /// Video file. Displayed aquamarine in the manual.
    Movie,
    /// Still image or image sequence. Purple.
    Image,
    /// Audio file. Turquoise.
    Sound,
    /// A live 3D scene embedded in the edit. Light green.
    Scene,
    /// A mask data-block. Red.
    Mask,
    /// A generated solid colour background.
    Color,
    /// A generated title / text strip.
    Text,
    /// A group of several strips treated as one unit.
    Meta,
    /// An effect strip (see `super::effects::EffectKind`).
    Effect,
}

impl StripKind {
    /// The colour the Blender Manual assigns to this strip kind, for
    /// documentation / UI use. Effect strips each have their own colour,
    /// so `Effect` has no single colour here.
    pub fn manual_colour(self) -> Option<&'static str> {
        match self {
            StripKind::Scene => Some("light green"),
            StripKind::Movie => Some("aquamarine"),
            StripKind::Mask => Some("red"),
            StripKind::Image => Some("purple"),
            StripKind::Sound => Some("turquoise"),
            StripKind::Color | StripKind::Text | StripKind::Meta | StripKind::Effect => None,
        }
    }

    /// Whether this kind carries an audio stream Blender splits off as a
    /// separate sound strip when the file is dropped in.
    pub fn has_separate_audio(self) -> bool {
        matches!(self, StripKind::Movie)
    }
}

/// How a cut was made. K = soft cut, Shift-K = hard cut (Blender Manual
/// / VSE cookbook).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutKind {
    /// Soft cut (K): frames can be added or removed afterwards by
    /// grabbing the strip handles — the strip keeps a copy of its
    /// whole source.
    Soft,
    /// Hard cut (Shift-K): the cut cannot be re-adjusted; only the
    /// post-cut frames are conserved.
    Hard,
}

/// One strip on the sequencer.
///
/// `start_frame` is the 1-based frame where the strip begins on the
/// timeline; `length_frames` is how many frames it spans. `source_offset`
/// is how many frames into the source media the strip starts at (the
/// VSE's `startofs` / anim offset: sliding the video offset within its
/// handles without changing the start-end positions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strip {
    /// Caller-chosen id, unique inside one `Sequencer`.
    pub id: String,
    /// Human name, e.g. the file name.
    pub name: String,
    pub kind: StripKind,
    /// Channel, bottom to top. Higher channels are drawn on top.
    /// Blender channels start at 1.
    pub channel: u8,
    pub start_frame: Frame,
    pub length_frames: Frame,
    /// Frames into the source where this strip starts.
    pub source_offset: Frame,
    /// Total frames available in the source (for hard-cut truncation).
    pub source_length: Frame,
    /// Muted strips (H) are skipped at render time but still occupy
    /// their channel.
    pub muted: bool,
    /// Whether this strip is a still (startstill / endstill): a still
    /// image holds one frame for its whole length.
    pub still: bool,
}

impl Strip {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        kind: StripKind,
        channel: u8,
        start_frame: Frame,
        length_frames: Frame,
        source_length: Frame,
    ) -> Result<Self> {
        if channel == 0 || channel > 32 {
            return Err(DriverError::Input((format!(
                "channel {channel} is out of range 1..=32"
            )).into()));
        }
        if start_frame < 1 {
            return Err(DriverError::Input((format!(
                "start_frame {start_frame} is before frame 1"
            )).into()));
        }
        if length_frames < 1 {
            return Err(DriverError::Input((
                "length_frames must be at least 1".to_string()).into()));
        }
        if source_length < length_frames {
            return Err(DriverError::Input((format!(
                "source_length {source_length} is shorter than length_frames {length_frames}"
            )).into()));
        }
        Ok(Self {
            id: id.into(),
            name: name.into(),
            kind,
            channel,
            start_frame,
            length_frames,
            source_offset: 0,
            source_length,
            muted: false,
            still: matches!(kind, StripKind::Image),
        })
    }

    /// Last frame this strip covers (inclusive).
    pub fn end_frame(&self) -> Frame {
        self.start_frame + self.length_frames - 1
    }

    /// Whether this strip covers `frame` on the timeline.
    pub fn covers(&self, frame: Frame) -> bool {
        frame >= self.start_frame && frame <= self.end_frame()
    }

    /// Duration in milliseconds at `fps`.
    pub fn duration_ms(&self, fps: u32) -> Result<i64> {
        frame_to_ms(self.start_frame + self.length_frames, fps)
            .and_then(|end| frame_to_ms(self.start_frame, fps).map(|start| end - start))
    }

    /// Cut this strip at `frame` (K / Shift-K).
    ///
    /// Soft cut: both halves keep the full source (the right half just
    /// starts later in the source). Hard cut: the right half's source is
    /// truncated — only post-cut frames are conserved, so the left half
    /// cannot be re-extended past the cut.
    pub fn cut(&self, frame: Frame, kind: CutKind) -> Result<(Strip, Strip)> {
        if frame <= self.start_frame || frame > self.end_frame() {
            return Err(DriverError::Input((format!(
                "cut frame {frame} is outside strip {} ({}..={})",
                self.id,
                self.start_frame,
                self.end_frame()
            )).into()));
        }
        let left_len = frame - self.start_frame;
        let right_len = self.length_frames - left_len;
        let mut left = self.clone();
        left.length_frames = left_len;
        let mut right = self.clone();
        right.id = format!("{}-b", self.id);
        right.start_frame = frame;
        right.length_frames = right_len;
        right.source_offset = self.source_offset + left_len;
        if kind == CutKind::Hard {
            // Hard cut: the left half's source ends at the cut; the right
            // half keeps only its own frames.
            left.source_length = self.source_offset + left_len;
            right.source_length = right_len;
        }
        Ok((left, right))
    }

    /// Trim the left handle: move the start later by `frames`, keeping
    /// the end fixed. The source offset moves with the handle.
    pub fn trim_left(&mut self, frames: Frame) -> Result<()> {
        if frames < 0 || frames >= self.length_frames {
            return Err(DriverError::Input((format!(
                "trim_left {frames} is outside strip {} length {}",
                self.id, self.length_frames
            )).into()));
        }
        self.start_frame += frames;
        self.length_frames -= frames;
        self.source_offset += frames;
        Ok(())
    }

    /// Trim the right handle: shorten the strip by `frames`, keeping the
    /// start fixed.
    pub fn trim_right(&mut self, frames: Frame) -> Result<()> {
        if frames < 0 || frames >= self.length_frames {
            return Err(DriverError::Input((format!(
                "trim_right {frames} is outside strip {} length {}",
                self.id, self.length_frames
            )).into()));
        }
        self.length_frames -= frames;
        Ok(())
    }

    /// Slide (S in the VSE cookbook): move the video offset within the
    /// handles without changing the start-end positions on the timeline.
    pub fn slide(&mut self, frames: Frame) -> Result<()> {
        let new_offset = self.source_offset + frames;
        if new_offset < 0 || new_offset + self.length_frames > self.source_length {
            return Err(DriverError::Input((format!(
                "slide {frames} would move strip {} outside its source (offset {new_offset}, source {})",
                self.id, self.source_length
            )).into()));
        }
        self.source_offset = new_offset;
        Ok(())
    }

    /// Move the whole strip on the timeline (G grab), optionally to a new
    /// channel.
    pub fn move_to(&mut self, start_frame: Frame, channel: u8) -> Result<()> {
        if start_frame < 1 {
            return Err(DriverError::Input((format!(
                "start_frame {start_frame} is before frame 1"
            )).into()));
        }
        if channel == 0 || channel > 32 {
            return Err(DriverError::Input((format!(
                "channel {channel} is out of range 1..=32"
            )).into()));
        }
        self.start_frame = start_frame;
        self.channel = channel;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn movie() -> Strip {
        Strip::new("a", "clip.mp4", StripKind::Movie, 1, 1, 120, 300).unwrap()
    }

    #[test]
    fn strip_rejects_bad_channel_and_length() {
        assert!(Strip::new("x", "c", StripKind::Movie, 0, 1, 10, 10).is_err());
        assert!(Strip::new("x", "c", StripKind::Movie, 33, 1, 10, 10).is_err());
        assert!(Strip::new("x", "c", StripKind::Movie, 1, 0, 10, 10).is_err());
        assert!(Strip::new("x", "c", StripKind::Movie, 1, 1, 0, 10).is_err());
        assert!(Strip::new("x", "c", StripKind::Movie, 1, 1, 11, 10).is_err());
    }

    #[test]
    fn soft_cut_keeps_full_source_on_both_halves() {
        let (left, right) = movie().cut(61, CutKind::Soft).unwrap();
        assert_eq!((left.start_frame, left.length_frames), (1, 60));
        assert_eq!((right.start_frame, right.length_frames), (61, 60));
        assert_eq!(right.source_offset, 60);
        assert_eq!(left.source_length, 300);
        assert_eq!(right.source_length, 300);
    }

    #[test]
    fn hard_cut_truncates_the_source() {
        let (left, right) = movie().cut(61, CutKind::Hard).unwrap();
        assert_eq!(left.source_length, 60);
        assert_eq!(right.source_length, 60);
        assert_eq!(right.source_offset, 60);
    }

    #[test]
    fn cut_outside_the_strip_is_refused() {
        assert!(movie().cut(1, CutKind::Soft).is_err());
        assert!(movie().cut(121, CutKind::Soft).is_err());
    }

    #[test]
    fn trim_and_slide_move_handles_not_the_timeline_span() {
        let mut s = movie();
        s.trim_left(30).unwrap();
        assert_eq!((s.start_frame, s.length_frames, s.source_offset), (31, 90, 30));
        s.trim_right(10).unwrap();
        assert_eq!(s.length_frames, 80);
        s.slide(20).unwrap();
        assert_eq!(s.source_offset, 50);
        assert_eq!(s.start_frame, 31);
        assert!(s.slide(1000).is_err());
    }

    #[test]
    fn duration_ms_matches_frame_math() {
        assert_eq!(movie().duration_ms(30).unwrap(), 4000);
        assert_eq!(movie().duration_ms(25).unwrap(), 4800);
    }

    #[test]
    fn manual_colours_match_the_manual() {
        assert_eq!(StripKind::Movie.manual_colour(), Some("aquamarine"));
        assert_eq!(StripKind::Sound.manual_colour(), Some("turquoise"));
        assert_eq!(StripKind::Scene.manual_colour(), Some("light green"));
        assert_eq!(StripKind::Mask.manual_colour(), Some("red"));
        assert_eq!(StripKind::Image.manual_colour(), Some("purple"));
    }
}
