//! Multitrack timeline in the Timeline v0.2 shape.
//!
//! Olive's editing tools, re-expressed as pure millisecond arithmetic:
//! Razor (split a clip), Ripple (delete a range and close the gap), Slide
//! (move a clip, dragging its neighbours' edges), Slip (change which part
//! of the source a clip shows, keeping its timeline position).



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// A half-open millisecond range `[start_ms, end_ms)` — the crate's
/// shared `rust_form::TimeRangeMs` (dedup: Olive's own copy dropped).
pub use crate::rust_form::TimeRangeMs;

/// Video or audio track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
}

/// One track of a timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: u32,
    pub kind: TrackKind,
    /// Lower index = lower in the stack (video track 0 is the bottom layer).
    pub index: u32,
}

/// One clip on a track: a window into a source file placed on the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub id: u32,
    pub track_id: u32,
    /// Source media identifier (path or media-pool id, caller-supplied).
    pub source: String,
    /// Source in/out points, in source milliseconds.
    pub source_range: TimeRangeMs,
    /// Timeline placement, in timeline milliseconds.
    pub timeline_range: TimeRangeMs,
    /// Playback speed. Only 1.0 is supported by Ali Studio's render path.
    pub speed: f32,
}

impl Clip {
    pub fn new(
        id: u32,
        track_id: u32,
        source: impl Into<String>,
        source_range: TimeRangeMs,
        timeline_range: TimeRangeMs,
    ) -> Result<Self> {
        if source_range.duration_ms() != timeline_range.duration_ms() {
            return Err(DriverError::Input(
                "source range and timeline range durations must match at speed 1.0".into(),
            ));
        }
        Ok(Self {
            id,
            track_id,
            source: source.into(),
            source_range,
            timeline_range,
            speed: 1.0,
        })
    }

    pub fn duration_ms(&self) -> u64 {
        self.timeline_range.duration_ms()
    }
}

/// A multitrack timeline: tracks plus the clips on them.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub tracks: Vec<Track>,
    pub clips: Vec<Clip>,
    next_clip_id: u32,
}

impl Timeline {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_track(&mut self, kind: TrackKind) -> u32 {
        let id = self.tracks.len() as u32;
        let index = self
            .tracks
            .iter()
            .filter(|t| t.kind == kind)
            .count() as u32;
        self.tracks.push(Track { id, kind, index });
        id
    }

    fn track_kind(&self, track_id: u32) -> Result<TrackKind> {
        self.tracks
            .iter()
            .find(|t| t.id == track_id)
            .map(|t| t.kind)
            .ok_or_else(|| DriverError::Input(format!("no track {track_id}")))
    }

    /// Place a clip. Clips on the same track must not overlap.
    pub fn add_clip(&mut self, mut clip: Clip) -> Result<u32> {
        self.track_kind(clip.track_id)?;
        if clip.speed != 1.0 {
            return Err(DriverError::Unsupported(
                "speed != 1.0 is refused by Ali Studio's render path".into(),
            ));
        }
        if self
            .clips
            .iter()
            .any(|c| c.track_id == clip.track_id && c.timeline_range.overlaps(&clip.timeline_range))
        {
            return Err(DriverError::Input(
                "clip overlaps an existing clip on the same track".into(),
            ));
        }
        let id = self.next_clip_id;
        self.next_clip_id += 1;
        clip.id = id;
        self.clips.push(clip);
        Ok(id)
    }

    pub fn clip(&self, id: u32) -> Result<&Clip> {
        self.clips
            .iter()
            .find(|c| c.id == id)
            .ok_or_else(|| DriverError::Input(format!("no clip {id}")))
    }

    fn clip_mut(&mut self, id: u32) -> Result<&mut Clip> {
        self.clips
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or_else(|| DriverError::Input(format!("no clip {id}")))
    }

    /// Razor: split a clip at `at_ms` (timeline time) into two clips.
    /// Returns the id of the new (right-hand) clip.
    pub fn razor(&mut self, clip_id: u32, at_ms: u64) -> Result<u32> {
        let clip = self.clip(clip_id)?.clone();
        if !clip.timeline_range.contains_ms(at_ms) || at_ms == clip.timeline_range.start_ms {
            return Err(DriverError::Input(format!(
                "razor point {at_ms} is not strictly inside clip {} ({}..{})",
                clip.id, clip.timeline_range.start_ms, clip.timeline_range.end_ms
            )));
        }
        let offset = at_ms - clip.timeline_range.start_ms;
        let left = Clip {
            id: clip.id,
            track_id: clip.track_id,
            source: clip.source.clone(),
            source_range: TimeRangeMs::new(
                clip.source_range.start_ms,
                clip.source_range.start_ms + offset,
            )?,
            timeline_range: TimeRangeMs::new(clip.timeline_range.start_ms, at_ms)?,
            speed: 1.0,
        };
        let right = Clip {
            id: 0, // assigned by add_clip
            track_id: clip.track_id,
            source: clip.source.clone(),
            source_range: TimeRangeMs::new(
                clip.source_range.start_ms + offset,
                clip.source_range.end_ms,
            )?,
            timeline_range: TimeRangeMs::new(at_ms, clip.timeline_range.end_ms)?,
            speed: 1.0,
        };
        *self.clip_mut(clip_id)? = left;
        self.add_clip(right)
    }

    /// Ripple delete: remove `[start_ms, end_ms)` from a track and shift all
    /// later clips on that track earlier to close the gap.
    pub fn ripple_delete(&mut self, track_id: u32, range: TimeRangeMs) -> Result<u64> {
        self.track_kind(track_id)?;
        let gap = range.duration_ms();
        let mut removed_ms = 0u64;
        let mut kept: Vec<Clip> = Vec::new();
        for clip in self.clips.drain(..) {
            if clip.track_id != track_id {
                kept.push(clip);
                continue;
            }
            if clip.timeline_range.end_ms <= range.start_ms {
                kept.push(clip);
            } else if clip.timeline_range.start_ms >= range.end_ms {
                let mut c = clip;
                c.timeline_range.start_ms -= gap;
                c.timeline_range.end_ms -= gap;
                kept.push(c);
            } else if range.start_ms <= clip.timeline_range.start_ms
                && clip.timeline_range.end_ms <= range.end_ms
            {
                removed_ms += clip.duration_ms();
            } else {
                // Partial overlap: trim the clip to the part outside the range.
                let mut c = clip;
                if c.timeline_range.start_ms < range.start_ms {
                    let keep = range.start_ms - c.timeline_range.start_ms;
                    c.timeline_range.end_ms = range.start_ms;
                    c.source_range.end_ms = c.source_range.start_ms + keep;
                    removed_ms += gap.min(c.duration_ms());
                    kept.push(c);
                } else {
                    let keep = c.timeline_range.end_ms - range.end_ms;
                    c.source_range.start_ms = c.source_range.end_ms - keep;
                    c.timeline_range.start_ms = range.start_ms;
                    c.timeline_range.end_ms = range.start_ms + keep;
                    removed_ms += gap.min(c.duration_ms());
                    kept.push(c);
                }
            }
        }
        self.clips = kept;
        Ok(removed_ms)
    }

    /// Slide: move a clip by `delta_ms` (negative = earlier). Neighbouring
    /// clips on the same track are NOT moved; the move is refused if it
    /// would overlap one.
    pub fn slide(&mut self, clip_id: u32, delta_ms: i64) -> Result<()> {
        let clip = self.clip(clip_id)?.clone();
        let new_start = clip.timeline_range.start_ms as i64 + delta_ms;
        if new_start < 0 {
            return Err(DriverError::Input("slide would move the clip before 0".into()));
        }
        let new_range = TimeRangeMs::new(
            new_start as u64,
            (clip.timeline_range.end_ms as i64 + delta_ms) as u64,
        )?;
        if self.clips.iter().any(|c| {
            c.id != clip_id && c.track_id == clip.track_id && c.timeline_range.overlaps(&new_range)
        }) {
            return Err(DriverError::Input(
                "slide would overlap a neighbouring clip".into(),
            ));
        }
        let c = self.clip_mut(clip_id)?;
        c.timeline_range = new_range;
        Ok(())
    }

    /// Slip: shift the source window by `delta_ms` (positive = later source
    /// material) while the timeline placement stays fixed. Refused if the
    /// shifted window would run past the source bounds, which the caller
    /// supplies as `source_duration_ms`.
    pub fn slip(&mut self, clip_id: u32, delta_ms: i64, source_duration_ms: u64) -> Result<()> {
        let clip = self.clip(clip_id)?.clone();
        let new_in = clip.source_range.start_ms as i64 + delta_ms;
        let new_out = clip.source_range.end_ms as i64 + delta_ms;
        if new_in < 0 || new_out as u64 > source_duration_ms {
            return Err(DriverError::Input(
                "slip would move the source window outside the source media".into(),
            ));
        }
        let c = self.clip_mut(clip_id)?;
        c.source_range = TimeRangeMs::new(new_in as u64, new_out as u64)?;
        Ok(())
    }

    /// Total timeline duration: the latest clip end across all tracks.
    pub fn duration_ms(&self) -> u64 {
        self.clips
            .iter()
            .map(|c| c.timeline_range.end_ms)
            .max()
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_clip_timeline() -> Timeline {
        let mut tl = Timeline::new();
        let v = tl.add_track(TrackKind::Video);
        tl.add_clip(Clip::new(
            0,
            v,
            "a.mp4",
            TimeRangeMs::new(0, 4000).unwrap(),
            TimeRangeMs::new(0, 4000).unwrap(),
        )
        .unwrap())
        .unwrap();
        tl.add_clip(Clip::new(
            0,
            v,
            "b.mp4",
            TimeRangeMs::new(0, 4000).unwrap(),
            TimeRangeMs::new(4000, 8000).unwrap(),
        )
        .unwrap())
        .unwrap();
        tl
    }

    #[test]
    fn range_rejects_empty() {
        assert!(TimeRangeMs::new(100, 100).is_err());
        assert!(TimeRangeMs::new(200, 100).is_err());
    }

    #[test]
    fn razor_splits_source_and_timeline() {
        let mut tl = two_clip_timeline();
        let right = tl.razor(0, 1500).unwrap();
        let left = tl.clip(0).unwrap();
        assert_eq!(left.timeline_range, TimeRangeMs::new(0, 1500).unwrap());
        assert_eq!(left.source_range, TimeRangeMs::new(0, 1500).unwrap());
        let r = tl.clip(right).unwrap();
        assert_eq!(r.timeline_range, TimeRangeMs::new(1500, 4000).unwrap());
        assert_eq!(r.source_range, TimeRangeMs::new(1500, 4000).unwrap());
        assert_eq!(tl.clips.len(), 3);
    }

    #[test]
    fn razor_outside_refused() {
        let mut tl = two_clip_timeline();
        assert!(tl.razor(0, 0).is_err());
        assert!(tl.razor(0, 4000).is_err());
        assert!(tl.razor(0, 9000).is_err());
        assert!(tl.razor(99, 1000).is_err());
    }

    #[test]
    fn ripple_delete_closes_gap() {
        let mut tl = two_clip_timeline();
        let removed = tl
            .ripple_delete(0, TimeRangeMs::new(4000, 6000).unwrap())
            .unwrap();
        assert_eq!(removed, 2000);
        // Second clip was trimmed to 6000..8000 then shifted to 4000..6000.
        let c = tl.clip(1).unwrap();
        assert_eq!(c.timeline_range, TimeRangeMs::new(4000, 6000).unwrap());
        assert_eq!(tl.duration_ms(), 6000);
    }

    #[test]
    fn ripple_delete_whole_clip() {
        let mut tl = two_clip_timeline();
        tl.ripple_delete(0, TimeRangeMs::new(0, 4000).unwrap())
            .unwrap();
        assert_eq!(tl.clips.len(), 1);
        assert_eq!(tl.clip(1).unwrap().timeline_range.start_ms, 0);
    }

    #[test]
    fn slide_moves_and_refuses_overlap() {
        let mut tl = two_clip_timeline();
        assert!(tl.slide(0, 500).is_err()); // would overlap clip 1
        tl.slide(1, 500).unwrap();
        assert_eq!(
            tl.clip(1).unwrap().timeline_range,
            TimeRangeMs::new(4500, 8500).unwrap()
        );
        assert!(tl.slide(1, -5000).is_err()); // before 0
    }

    #[test]
    fn slip_keeps_timeline_moves_source() {
        let mut tl = two_clip_timeline();
        tl.slip(0, 500, 10_000).unwrap();
        let c = tl.clip(0).unwrap();
        assert_eq!(c.source_range, TimeRangeMs::new(500, 4500).unwrap());
        assert_eq!(c.timeline_range, TimeRangeMs::new(0, 4000).unwrap());
        assert!(tl.slip(0, 6000, 10_000).is_err()); // past source end
        assert!(tl.slip(0, -600, 10_000).is_err()); // before source start
    }

    #[test]
    fn overlapping_add_refused() {
        let mut tl = two_clip_timeline();
        let v = 0;
        let bad = Clip::new(
            0,
            v,
            "c.mp4",
            TimeRangeMs::new(0, 1000).unwrap(),
            TimeRangeMs::new(3000, 4000).unwrap(),
        )
        .unwrap();
        assert!(tl.add_clip(bad).is_err());
    }

    #[test]
    fn speed_not_one_refused() {
        let mut tl = Timeline::new();
        let v = tl.add_track(TrackKind::Video);
        let mut clip = Clip::new(
            0,
            v,
            "a.mp4",
            TimeRangeMs::new(0, 4000).unwrap(),
            TimeRangeMs::new(0, 4000).unwrap(),
        )
        .unwrap();
        clip.speed = 2.0;
        assert!(tl.add_clip(clip).is_err());
    }
}
