//! The sequencer: strips on channels, bottom to top.
//!
//! From the VSE guide: "Strips are arranged in numbered channels from
//! bottom to top; whatever sits on a higher channel is drawn on top.
//! That order is the key to transitions: two clips must overlap on
//! different channels for a blend to fit between them."
//!
//! A `Sequencer` is the ordered set of strips in one edit. It enforces
//! the one hard VSE layout rule: two strips on the *same* channel may
//! not overlap in frames (effect strips sit on their own channel above
//! their sources). Muted strips still occupy their channel.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

use super::strip::{CutKind, Strip};
use super::Frame;

/// The sequencer: all strips of one edit, plus the frame rate.
#[derive(Debug, Clone, Default)]
pub struct Sequencer {
    pub strips: Vec<Strip>,
    pub fps: u32,
}

impl Sequencer {
    pub fn new(fps: u32) -> Result<Self> {
        super::validate_fps(fps)?;
        Ok(Self { strips: Vec::new(), fps })
    }

    /// Add a strip. Refused if its id already exists or if it overlaps
    /// another strip on the same channel.
    pub fn add_strip(&mut self, strip: Strip) -> Result<()> {
        if self.strips.iter().any(|s| s.id == strip.id) {
            return Err(DriverError::Input((format!(
                "strip id '{}' already exists in the sequencer",
                strip.id
            )).into()));
        }
        for other in &self.strips {
            if other.channel == strip.channel
                && strip.start_frame <= other.end_frame()
                && other.start_frame <= strip.end_frame()
            {
                return Err(DriverError::Input((format!(
                    "strip '{}' overlaps strip '{}' on channel {} (frames {}..={} vs {}..={})",
                    strip.id,
                    other.id,
                    strip.channel,
                    strip.start_frame,
                    strip.end_frame(),
                    other.start_frame,
                    other.end_frame()
                )).into()));
            }
        }
        self.strips.push(strip);
        Ok(())
    }

    /// Remove a strip by id. Returns the removed strip.
    pub fn remove_strip(&mut self, id: &str) -> Result<Strip> {
        let pos = self
            .strips
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| DriverError::Input((format!("no strip with id '{id}'")).into()))?;
        Ok(self.strips.remove(pos))
    }

    /// The strip on top at `frame`: the highest channel covering the
    /// frame, skipping muted strips. `None` means the frame is empty
    /// (black / silence in the render).
    pub fn top_strip_at(&self, frame: Frame) -> Option<&Strip> {
        self.strips
            .iter()
            .filter(|s| !s.muted && s.covers(frame))
            .max_by_key(|s| s.channel)
    }

    /// All strips covering `frame`, lowest channel first.
    pub fn strips_at(&self, frame: Frame) -> Vec<&Strip> {
        let mut out: Vec<&Strip> = self
            .strips
            .iter()
            .filter(|s| !s.muted && s.covers(frame))
            .collect();
        out.sort_by_key(|s| s.channel);
        out
    }

    /// Cut the strip with `id` at `frame` (K soft / Shift-K hard). The
    /// original strip is replaced by its two halves; the right half gets
    /// id `{id}-b`.
    pub fn cut_strip(
        &mut self,
        id: &str,
        frame: Frame,
        kind: CutKind,
    ) -> Result<(Strip, Strip)> {
        let pos = self
            .strips
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| DriverError::Input((format!("no strip with id '{id}'")).into()))?;
        let (left, right) = self.strips[pos].cut(frame, kind)?;
        self.strips.remove(pos);
        self.strips.push(left.clone());
        self.strips.push(right.clone());
        Ok((left, right))
    }

    /// Mute (H) / unmute a strip.
    pub fn set_muted(&mut self, id: &str, muted: bool) -> Result<()> {
        let strip = self
            .strips
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| DriverError::Input((format!("no strip with id '{id}'")).into()))?;
        strip.muted = muted;
        Ok(())
    }

    /// The last frame of the whole sequence (0 when empty).
    pub fn end_frame(&self) -> Frame {
        self.strips.iter().map(|s| s.end_frame()).max().unwrap_or(0)
    }

    /// Total sequence duration in milliseconds at this sequencer's fps.
    pub fn duration_ms(&self) -> Result<i64> {
        if self.strips.is_empty() {
            return Ok(0);
        }
        let end = self.end_frame();
        super::frame_to_ms(end + 1, self.fps)
    }

    /// Group strips into a Meta strip: the named children are removed
    /// from the sequencer and replaced by one Meta strip spanning their
    /// union. The children are returned so the caller can keep them for
    /// ungrouping.
    pub fn group_meta(
        &mut self,
        name: impl Into<String>,
        ids: &[&str],
    ) -> Result<(Strip, Vec<Strip>)> {
        if ids.is_empty() {
            return Err(DriverError::Input(("cannot group zero strips into a Meta strip".to_string()).into()));
        }
        let mut children = Vec::new();
        for id in ids {
            children.push(self.remove_strip(id)?);
        }
        let start = children.iter().map(|s| s.start_frame).min().unwrap();
        let end = children.iter().map(|s| s.end_frame()).max().unwrap();
        let channel = children.iter().map(|s| s.channel).max().unwrap();
        let meta = Strip::new(
            format!("meta-{}", name.into()),
            format!("Meta ({})", ids.join(", ")),
            super::strip::StripKind::Meta,
            channel,
            start,
            end - start + 1,
            end - start + 1,
        )?;
        self.strips.push(meta.clone());
        Ok((meta, children))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::blender_vse::strip::StripKind;

    fn seq() -> Sequencer {
        Sequencer::new(30).unwrap()
    }

    fn movie(id: &str, channel: u8, start: Frame, len: Frame) -> Strip {
        Strip::new(id, format!("{id}.mp4"), StripKind::Movie, channel, start, len, 300).unwrap()
    }

    #[test]
    fn same_channel_overlap_is_refused() {
        let mut s = seq();
        s.add_strip(movie("a", 1, 1, 60)).unwrap();
        assert!(s.add_strip(movie("b", 1, 60, 60)).is_err());
        // Different channel may overlap.
        assert!(s.add_strip(movie("b", 2, 60, 60)).is_ok());
        // Duplicate id refused.
        assert!(s.add_strip(movie("a", 3, 200, 10)).is_err());
    }

    #[test]
    fn top_strip_is_the_highest_channel() {
        let mut s = seq();
        s.add_strip(movie("a", 1, 1, 120)).unwrap();
        s.add_strip(movie("b", 2, 61, 60)).unwrap();
        assert_eq!(s.top_strip_at(30).unwrap().id, "a");
        assert_eq!(s.top_strip_at(90).unwrap().id, "b");
        assert!(s.top_strip_at(200).is_none());
        // Muting the top strip reveals the one below.
        s.set_muted("b", true).unwrap();
        assert_eq!(s.top_strip_at(90).unwrap().id, "a");
    }

    #[test]
    fn cut_replaces_the_strip_with_two_halves() {
        let mut s = seq();
        s.add_strip(movie("a", 1, 1, 120)).unwrap();
        let (left, right) = s.cut_strip("a", 61, CutKind::Soft).unwrap();
        assert_eq!(left.length_frames, 60);
        assert_eq!(right.id, "a-b");
        assert_eq!(s.strips.len(), 2);
        assert!(s.cut_strip("missing", 10, CutKind::Soft).is_err());
    }

    #[test]
    fn duration_and_end_frame() {
        let mut s = seq();
        assert_eq!(s.duration_ms().unwrap(), 0);
        s.add_strip(movie("a", 1, 1, 60)).unwrap();
        s.add_strip(movie("b", 1, 61, 60)).unwrap();
        assert_eq!(s.end_frame(), 120);
        assert_eq!(s.duration_ms().unwrap(), 4000);
    }

    #[test]
    fn meta_groups_children_into_one_strip() {
        let mut s = seq();
        s.add_strip(movie("a", 1, 1, 60)).unwrap();
        s.add_strip(movie("b", 2, 1, 30)).unwrap();
        let (meta, children) = s.group_meta("intro", &["a", "b"]).unwrap();
        assert_eq!(meta.kind, StripKind::Meta);
        assert_eq!((meta.start_frame, meta.length_frames), (1, 60));
        assert_eq!(children.len(), 2);
        assert_eq!(s.strips.len(), 1);
    }
}
