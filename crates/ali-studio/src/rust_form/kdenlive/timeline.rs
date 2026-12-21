//! Multitrack timeline: Kdenlive's core shape.
//!
//! Kdenlive edits on virtually unlimited video and audio tracks, with
//! 3-point editing (source in/out + timeline position), split audio/video,
//! nested sequences, markers, and proxy clips (edit a light copy, render
//! the original). Ali Studio's Timeline v0.2 is the single-track subset of
//! this; this module keeps the multitrack shape as data and refuses what
//! the single-track render path cannot do.

use super::snap_to_frame;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// What a clip is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ClipKind {
    Video,
    Audio,
    Image,
    /// A solid colour clip (Kdenlive: "color clip").
    Color,
    /// A text/title clip from the title editor.
    Title,
    /// A nested sequence used as one clip.
    Sequence,
}

/// Video or audio track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
}

/// One clip placed on a track, in timeline milliseconds.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Clip {
    /// Media identifier (path or bin id) — never executed here.
    pub source: String,
    pub kind: ClipKind,
    /// Source in-point (ms into the media).
    pub source_in_ms: u32,
    /// Source out-point (ms into the media, exclusive).
    pub source_out_ms: u32,
    /// Timeline start (ms).
    pub timeline_start_ms: u32,
    /// Whether this clip is a proxy (light copy for editing).
    pub proxy: bool,
}

impl Clip {
    pub fn new(source: &str, kind: ClipKind, source_in_ms: u32, source_out_ms: u32, timeline_start_ms: u32) -> Result<Self> {
        if source.is_empty() {
            return Err(DriverError::Input("clip source must not be empty".to_string()));
        }
        if source_out_ms <= source_in_ms {
            return Err(DriverError::Input(format!(
                "clip source range must be non-empty: {source_in_ms}..{source_out_ms}"
            )));
        }
        Ok(Self { source: source.to_string(), kind, source_in_ms, source_out_ms, timeline_start_ms, proxy: false })
    }

    /// Timeline end (exclusive), derived from the source range.
    pub fn timeline_end_ms(&self) -> u32 {
        self.timeline_start_ms + (self.source_out_ms - self.source_in_ms)
    }

    /// Duration on the timeline.
    pub fn duration_ms(&self) -> u32 {
        self.source_out_ms - self.source_in_ms
    }

    /// Split the clip at a timeline position: returns (left, right).
    /// The cut must be frame-aligned and strictly inside the clip.
    pub fn split_at(&self, at_ms: u32, fps: u32) -> Result<(Clip, Clip)> {
        let snapped = snap_to_frame(at_ms, fps)?;
        if snapped <= self.timeline_start_ms || snapped >= self.timeline_end_ms() {
            return Err(DriverError::Input(format!(
                "split point {at_ms} ms (frame {snapped}) is not inside clip {}..{}",
                self.timeline_start_ms,
                self.timeline_end_ms()
            )));
        }
        let offset = snapped - self.timeline_start_ms;
        let left = Clip { source_out_ms: self.source_in_ms + offset, ..self.clone() };
        let right = Clip {
            source_in_ms: self.source_in_ms + offset,
            timeline_start_ms: snapped,
            ..self.clone()
        };
        Ok((left, right))
    }
}

/// One track holding clips in timeline order.
#[derive(Debug, Clone)]
pub struct Track {
    pub kind: TrackKind,
    pub name: String,
    pub clips: Vec<Clip>,
    /// Locked tracks refuse edits (Kdenlive: track lock).
    pub locked: bool,
}

impl Track {
    pub fn new(kind: TrackKind, name: &str) -> Self {
        Self { kind, name: name.to_string(), clips: Vec::new(), locked: false }
    }

    /// Add a clip; clips on one track must not overlap.
    pub fn add_clip(&mut self, clip: Clip) -> Result<()> {
        if self.locked {
            return Err(DriverError::Input(format!("track '{}' is locked", self.name)));
        }
        for existing in &self.clips {
            let overlap = clip.timeline_start_ms < existing.timeline_end_ms()
                && clip.timeline_end_ms() > existing.timeline_start_ms;
            if overlap {
                return Err(DriverError::Input(format!(
                    "clip {}..{} overlaps existing clip {}..{} on track '{}'",
                    clip.timeline_start_ms,
                    clip.timeline_end_ms(),
                    existing.timeline_start_ms,
                    existing.timeline_end_ms(),
                    self.name
                )));
            }
        }
        self.clips.push(clip);
        self.clips.sort_by_key(|c| c.timeline_start_ms);
        Ok(())
    }

    /// End of the last clip on this track, 0 when empty.
    pub fn end_ms(&self) -> u32 {
        self.clips.iter().map(|c| c.timeline_end_ms()).max().unwrap_or(0)
    }
}

/// 3-point edit: source in/out + timeline position, exactly as Kdenlive
/// does it (mark in/out in the clip monitor, place on the timeline).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ThreePointEdit {
    pub source: String,
    pub kind: ClipKind,
    pub source_in_ms: u32,
    pub source_out_ms: u32,
    /// Timeline insert position.
    pub timeline_at_ms: u32,
    /// When true, later clips on the track shift right (insert); when
    /// false, the clip overwrites the range (overwrite).
    pub insert: bool,
}

impl ThreePointEdit {
    pub fn validate(&self) -> Result<()> {
        if self.source.is_empty() {
            return Err(DriverError::Input("3-point edit needs a source".to_string()));
        }
        if self.source_out_ms <= self.source_in_ms {
            return Err(DriverError::Input("3-point edit source range must be non-empty".to_string()));
        }
        Ok(())
    }

    /// The clip this edit produces.
    pub fn to_clip(&self) -> Result<Clip> {
        self.validate()?;
        Clip::new(&self.source, self.kind, self.source_in_ms, self.source_out_ms, self.timeline_at_ms)
    }
}

/// The multitrack timeline. `fps` is the project frame rate; every cut
/// snaps to a frame boundary.
#[derive(Debug, Clone)]
pub struct Timeline {
    pub fps: u32,
    pub tracks: Vec<Track>,
    pub markers_ms: Vec<u32>,
}

impl Timeline {
    pub fn new(fps: u32) -> Result<Self> {
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input(format!("fps must be 1..=120, got {fps}")));
        }
        Ok(Self { fps, tracks: Vec::new(), markers_ms: Vec::new() })
    }

    pub fn add_track(&mut self, kind: TrackKind, name: &str) -> usize {
        self.tracks.push(Track::new(kind, name));
        self.tracks.len() - 1
    }

    pub fn track_mut(&mut self, index: usize) -> Result<&mut Track> {
        self.tracks.get_mut(index).ok_or_else(|| DriverError::Input(format!("no track {index}")))
    }

    /// Apply a 3-point edit to a track. Insert mode shifts later clips;
    /// overwrite mode refuses when the range is occupied.
    pub fn apply_three_point(&mut self, track_index: usize, edit: &ThreePointEdit) -> Result<()> {
        let clip = edit.to_clip()?;
        let fps = self.fps;
        let track = self.track_mut(track_index)?;
        if clip.kind == ClipKind::Audio && track.kind != TrackKind::Audio
            || clip.kind != ClipKind::Audio && track.kind != TrackKind::Video
        {
            return Err(DriverError::Input(format!(
                "clip kind {:?} does not belong on a {:?} track",
                clip.kind, track.kind
            )));
        }
        if edit.insert {
            let shift = clip.duration_ms();
            for c in track.clips.iter_mut() {
                if c.timeline_start_ms >= clip.timeline_start_ms {
                    c.timeline_start_ms += shift;
                }
            }
        }
        // Frame-align the clip start before placing it.
        let aligned = Clip { timeline_start_ms: snap_to_frame(clip.timeline_start_ms, fps)?, ..clip };
        track.add_clip(aligned)
    }

    /// Total duration: the latest clip end across all tracks.
    pub fn duration_ms(&self) -> u32 {
        self.tracks.iter().map(|t| t.end_ms()).max().unwrap_or(0)
    }

    /// Number of video and audio tracks.
    pub fn track_counts(&self) -> (usize, usize) {
        let v = self.tracks.iter().filter(|t| t.kind == TrackKind::Video).count();
        let a = self.tracks.iter().filter(|t| t.kind == TrackKind::Audio).count();
        (v, a)
    }

    /// Add a marker at a frame-aligned position.
    pub fn add_marker(&mut self, at_ms: u32) -> Result<()> {
        let snapped = snap_to_frame(at_ms, self.fps)?;
        if !self.markers_ms.contains(&snapped) {
            self.markers_ms.push(snapped);
            self.markers_ms.sort_unstable();
        }
        Ok(())
    }
}

/// A nested sequence: a whole timeline used as one clip inside another.
#[derive(Debug, Clone)]
pub struct Sequence {
    pub name: String,
    pub timeline: Timeline,
}

impl Sequence {
    pub fn new(name: &str, timeline: Timeline) -> Self {
        Self { name: name.to_string(), timeline }
    }

    pub fn duration_ms(&self) -> u32 {
        self.timeline.duration_ms()
    }
}

/// Proxy plan: edit with a light copy, render from the original.
/// Kdenlive generates proxies automatically; here it is a plan only.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProxyPlan {
    pub source: String,
    /// Proxy resolution, e.g. (640, 360).
    pub proxy_size: (u32, u32),
    /// Original resolution, e.g. (3840, 2160).
    pub original_size: (u32, u32),
}

impl ProxyPlan {
    pub fn new(source: &str, proxy_size: (u32, u32), original_size: (u32, u32)) -> Result<Self> {
        if source.is_empty() {
            return Err(DriverError::Input("proxy plan needs a source".to_string()));
        }
        if proxy_size.0 >= original_size.0 || proxy_size.1 >= original_size.1 {
            return Err(DriverError::Input("proxy must be smaller than the original".to_string()));
        }
        Ok(Self { source: source.to_string(), proxy_size, original_size })
    }

    /// The ffmpeg command shape that would build the proxy (data only,
    /// never executed by this module).
    pub fn command(&self) -> String {
        format!(
            "ffmpeg -i {} -vf scale={}:{} -c:v libx264 -preset veryfast -crf 23 {}.proxy.mp4",
            self.source, self.proxy_size.0, self.proxy_size.1, self.source
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip() -> Clip {
        Clip::new("a.mp4", ClipKind::Video, 1000, 5000, 0).unwrap()
    }

    #[test]
    fn clip_rejects_empty_range() {
        assert!(Clip::new("a.mp4", ClipKind::Video, 2000, 2000, 0).is_err());
    }

    #[test]
    fn split_inside_and_frame_aligned() {
        let (l, r) = clip().split_at(2010, 30).unwrap();
        // 2010 ms snaps down to frame 1980 ms at 30 fps (33 ms frames).
        assert_eq!(l.timeline_end_ms(), 1980);
        assert_eq!(r.timeline_start_ms, 1980);
        assert_eq!(l.source_out_ms, 2980);
        assert_eq!(r.source_in_ms, 2980);
    }

    #[test]
    fn split_outside_refused() {
        assert!(clip().split_at(0, 30).is_err());
        assert!(clip().split_at(5000, 30).is_err());
    }

    #[test]
    fn overlapping_clips_refused() {
        let mut t = Track::new(TrackKind::Video, "V1");
        t.add_clip(clip()).unwrap();
        let over = Clip::new("b.mp4", ClipKind::Video, 0, 1000, 3000).unwrap();
        assert!(t.add_clip(over).is_err());
    }

    #[test]
    fn locked_track_refuses_edits() {
        let mut t = Track::new(TrackKind::Video, "V1");
        t.locked = true;
        assert!(t.add_clip(clip()).is_err());
    }

    #[test]
    fn three_point_insert_shifts_later_clips() {
        let mut tl = Timeline::new(30).unwrap();
        let v = tl.add_track(TrackKind::Video, "V1");
        tl.apply_three_point(v, &ThreePointEdit {
            source: "a.mp4".into(), kind: ClipKind::Video,
            source_in_ms: 0, source_out_ms: 4000, timeline_at_ms: 0, insert: false,
        }).unwrap();
        tl.apply_three_point(v, &ThreePointEdit {
            source: "b.mp4".into(), kind: ClipKind::Video,
            source_in_ms: 0, source_out_ms: 2000, timeline_at_ms: 0, insert: true,
        }).unwrap();
        let track = &tl.tracks[v];
        assert_eq!(track.clips[0].source, "b.mp4");
        assert_eq!(track.clips[1].source, "a.mp4");
        assert_eq!(track.clips[1].timeline_start_ms, 2000);
        assert_eq!(tl.duration_ms(), 6000);
    }

    #[test]
    fn audio_clip_on_video_track_refused() {
        let mut tl = Timeline::new(30).unwrap();
        let v = tl.add_track(TrackKind::Video, "V1");
        let r = tl.apply_three_point(v, &ThreePointEdit {
            source: "a.wav".into(), kind: ClipKind::Audio,
            source_in_ms: 0, source_out_ms: 1000, timeline_at_ms: 0, insert: false,
        });
        assert!(r.is_err());
    }

    #[test]
    fn markers_sorted_and_deduped() {
        let mut tl = Timeline::new(30).unwrap();
        tl.add_marker(3000).unwrap();
        tl.add_marker(1000).unwrap();
        tl.add_marker(1000).unwrap();
        assert_eq!(tl.markers_ms, vec![990, 3000 - 3000 % 33]);
    }

    #[test]
    fn proxy_must_be_smaller() {
        assert!(ProxyPlan::new("a.mp4", (3840, 2160), (1920, 1080)).is_err());
        let p = ProxyPlan::new("a.mp4", (640, 360), (3840, 2160)).unwrap();
        assert!(p.command().contains("scale=640:360"));
    }

    #[test]
    fn nested_sequence_duration() {
        let mut inner = Timeline::new(30).unwrap();
        let v = inner.add_track(TrackKind::Video, "V1");
        inner.apply_three_point(v, &ThreePointEdit {
            source: "a.mp4".into(), kind: ClipKind::Video,
            source_in_ms: 0, source_out_ms: 2500, timeline_at_ms: 0, insert: false,
        }).unwrap();
        let seq = Sequence::new("intro", inner);
        assert_eq!(seq.duration_ms(), 2500);
    }
}
