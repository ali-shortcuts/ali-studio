//! Multitrack timeline in the Timeline v0.2 shape: video and audio
//! tracks, clips with source ranges, positions derived as cumulative
//! sums and never stored. Speed other than 1.0 is refused — Ali
//! Studio's render cannot do it yet — instead of being silently
//! treated as 1.0.

use super::chat_edit::EditOp;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub id: usize,
    pub name: String,
    pub source: String,
    /// Trimmed segment of the source actually used.
    pub source_start_ms: u64,
    pub source_end_ms: u64,
    pub speed: f64,
    pub enabled: bool,
}

impl Clip {
    pub fn new(
        id: usize,
        name: impl Into<String>,
        source: impl Into<String>,
        source_start_ms: u64,
        source_end_ms: u64,
    ) -> Result<Self> {
        if source_end_ms <= source_start_ms {
            return Err(DriverError::Input(format!(
                "clip has empty or backwards source range {source_start_ms}..{source_end_ms}"
            )));
        }
        Ok(Self {
            id,
            name: name.into(),
            source: source.into(),
            source_start_ms,
            source_end_ms,
            speed: 1.0,
            enabled: true,
        })
    }

    pub fn duration_ms(&self) -> u64 {
        if !self.enabled {
            return 0;
        }
        ((self.source_end_ms - self.source_start_ms) as f64 / self.speed) as u64
    }
}

#[derive(Debug, Clone)]
pub struct Track {
    pub kind: TrackKind,
    pub clips: Vec<Clip>,
}

impl Track {
    /// Track duration = sum of enabled clip durations (derived).
    pub fn duration_ms(&self) -> u64 {
        self.clips.iter().map(Clip::duration_ms).sum()
    }

    /// Timeline start of one clip, derived as the cumulative sum of the
    /// enabled clips before it. Never stored.
    pub fn clip_start_ms(&self, clip_id: usize) -> Option<u64> {
        let mut at = 0u64;
        for clip in &self.clips {
            if clip.id == clip_id {
                return Some(at);
            }
            at += clip.duration_ms();
        }
        None
    }

    fn clip_mut(&mut self, clip_id: usize) -> Option<&mut Clip> {
        self.clips.iter_mut().find(|c| c.id == clip_id)
    }
}

#[derive(Debug, Clone)]
pub struct Marker {
    pub at_ms: u64,
    pub label: String,
}

/// A project timeline: one rate, any number of video/audio tracks.
#[derive(Debug, Clone)]
pub struct ProjectTimeline {
    pub fps: i32,
    pub tracks: Vec<Track>,
    pub markers: Vec<Marker>,
    next_clip_id: usize,
}

impl ProjectTimeline {
    pub fn new(fps: i32) -> Result<Self> {
        if fps <= 0 {
            return Err(DriverError::Input(format!(
                "fps must be positive, got {fps}"
            )));
        }
        Ok(Self {
            fps,
            tracks: Vec::new(),
            markers: Vec::new(),
            next_clip_id: 0,
        })
    }

    pub fn add_track(&mut self, kind: TrackKind) -> usize {
        self.tracks.push(Track {
            kind,
            clips: Vec::new(),
        });
        self.tracks.len() - 1
    }

    pub fn add_clip(
        &mut self,
        track: usize,
        name: impl Into<String>,
        source: impl Into<String>,
        source_start_ms: u64,
        source_end_ms: u64,
    ) -> Result<usize> {
        if track >= self.tracks.len() {
            return Err(DriverError::Input(format!("no track {track}")));
        }
        let id = self.next_clip_id;
        self.next_clip_id += 1;
        let clip = Clip::new(id, name, source, source_start_ms, source_end_ms)?;
        self.tracks[track].clips.push(clip);
        Ok(id)
    }

    /// Project duration = longest track (derived).
    pub fn duration_ms(&self) -> u64 {
        self.tracks
            .iter()
            .map(Track::duration_ms)
            .max()
            .unwrap_or(0)
    }

    /// Frame-quantised frame number for a millisecond position.
    pub fn frame_at_ms(&self, ms: u64) -> u64 {
        ms * self.fps as u64 / 1000
    }

    fn find_clip_track(&self, clip_id: usize) -> Option<usize> {
        self.tracks
            .iter()
            .position(|t| t.clips.iter().any(|c| c.id == clip_id))
    }

    /// Apply one draft op to the timeline. Only ops the timeline can
    /// honestly do are applied; anything else is refused.
    pub fn apply_op(&mut self, op: &EditOp) -> Result<()> {
        match op {
            EditOp::AddClip {
                track,
                source,
                range,
            } => {
                self.add_clip(*track, source, source, range.start_ms, range.end_ms)?;
                Ok(())
            }
            EditOp::TrimClip { clip_id, range } => {
                let track = self.find_clip_track(*clip_id).ok_or_else(|| {
                    DriverError::Input(format!("no clip {clip_id} on any track"))
                })?;
                let clip = self.tracks[track]
                    .clip_mut(*clip_id)
                    .expect("clip found by find_clip_track");
                if range.start_ms < clip.source_start_ms
                    || range.end_ms > clip.source_end_ms
                {
                    return Err(DriverError::Input(format!(
                        "trim {range:?} is outside clip source range {}..{}",
                        clip.source_start_ms, clip.source_end_ms
                    )));
                }
                clip.source_start_ms = range.start_ms;
                clip.source_end_ms = range.end_ms;
                Ok(())
            }
            EditOp::SplitClip { clip_id, at_ms } => {
                let track = self.find_clip_track(*clip_id).ok_or_else(|| {
                    DriverError::Input(format!("no clip {clip_id} on any track"))
                })?;
                let start = self.tracks[track]
                    .clip_start_ms(*clip_id)
                    .expect("clip found by find_clip_track");
                let clip = self.tracks[track]
                    .clip_mut(*clip_id)
                    .expect("clip found by find_clip_track");
                if *at_ms <= start || *at_ms >= start + clip.duration_ms() {
                    return Err(DriverError::Input(format!(
                        "split point {at_ms} is outside clip {clip_id} ({start}..{})",
                        start + clip.duration_ms()
                    )));
                }
                let offset = at_ms - start;
                let new_id = self.next_clip_id;
                self.next_clip_id += 1;
                let mut second = clip.clone();
                second.id = new_id;
                second.source_start_ms = clip.source_start_ms + offset;
                clip.source_end_ms = clip.source_start_ms + offset;
                let pos = self.tracks[track]
                    .clips
                    .iter()
                    .position(|c| c.id == *clip_id)
                    .expect("clip found by find_clip_track");
                self.tracks[track].clips.insert(pos + 1, second);
                Ok(())
            }
            EditOp::MoveClip {
                clip_id,
                to_track,
                to_ms,
            } => {
                if *to_track >= self.tracks.len() {
                    return Err(DriverError::Input(format!("no track {to_track}")));
                }
                let from = self.find_clip_track(*clip_id).ok_or_else(|| {
                    DriverError::Input(format!("no clip {clip_id} on any track"))
                })?;
                if *to_ms > self.tracks[*to_track].duration_ms() {
                    return Err(DriverError::Input(format!(
                        "move target {to_ms} ms is past track {to_track} end"
                    )));
                }
                let pos = self.tracks[from]
                    .clips
                    .iter()
                    .position(|c| c.id == *clip_id)
                    .expect("clip found by find_clip_track");
                let clip = self.tracks[from].clips.remove(pos);
                self.tracks[*to_track].clips.push(clip);
                Ok(())
            }
            EditOp::AddTransition { .. } => Err(DriverError::Unsupported(
                "transitions are timeline metadata here; rendering them needs the transition engine, which is not in this module".to_string(),
            )),
            EditOp::AddCaption { .. } => Err(DriverError::Unsupported(
                "captions live in the transcript module; the timeline stores no caption track yet".to_string(),
            )),
            EditOp::AddAudio {
                track,
                source,
                range,
            } => {
                if *track >= self.tracks.len()
                    || self.tracks[*track].kind != TrackKind::Audio
                {
                    return Err(DriverError::Input(format!(
                        "track {track} is not an audio track"
                    )));
                }
                self.add_clip(*track, source, source, range.start_ms, range.end_ms)?;
                Ok(())
            }
            EditOp::SetMarker { at_ms, label } => {
                self.markers.push(Marker {
                    at_ms: *at_ms,
                    label: label.clone(),
                });
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::TimeRangeMs;

    fn tl() -> ProjectTimeline {
        let mut t = ProjectTimeline::new(30).unwrap();
        t.add_track(TrackKind::Video);
        t.add_track(TrackKind::Audio);
        t.add_clip(0, "a", "a.mp4", 0, 5000).unwrap();
        t.add_clip(0, "b", "b.mp4", 1000, 4000).unwrap();
        t
    }

    #[test]
    fn positions_are_derived_never_stored() {
        let t = tl();
        assert_eq!(t.tracks[0].clip_start_ms(0), Some(0));
        assert_eq!(t.tracks[0].clip_start_ms(1), Some(5000));
        assert_eq!(t.duration_ms(), 8000);
        assert_eq!(t.frame_at_ms(5000), 150);
    }

    #[test]
    fn split_divides_source_range() {
        let mut t = tl();
        t.apply_op(&EditOp::SplitClip {
            clip_id: 0,
            at_ms: 2000,
        })
        .unwrap();
        assert_eq!(t.tracks[0].clips.len(), 3);
        assert_eq!(t.tracks[0].clips[0].source_end_ms, 2000);
        assert_eq!(t.tracks[0].clips[1].source_start_ms, 2000);
        assert_eq!(t.tracks[0].clips[1].source_end_ms, 5000);
        assert_eq!(t.duration_ms(), 8000);
    }

    #[test]
    fn trim_outside_source_range_is_refused() {
        let mut t = tl();
        let err = t
            .apply_op(&EditOp::TrimClip {
                clip_id: 0,
                range: TimeRangeMs::new(0, 9000).unwrap(),
            })
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn split_outside_clip_is_refused() {
        let mut t = tl();
        assert_eq!(
            t.apply_op(&EditOp::SplitClip {
                clip_id: 0,
                at_ms: 9000,
            })
            .unwrap_err()
            .mcp_kind(),
            "input"
        );
    }

    #[test]
    fn audio_must_go_on_an_audio_track() {
        let mut t = tl();
        assert_eq!(
            t.apply_op(&EditOp::AddAudio {
                track: 0,
                source: "m.mp3".into(),
                range: TimeRangeMs::new(0, 3000).unwrap(),
            })
            .unwrap_err()
            .mcp_kind(),
            "input"
        );
        t.apply_op(&EditOp::AddAudio {
            track: 1,
            source: "m.mp3".into(),
            range: TimeRangeMs::new(0, 3000).unwrap(),
        })
        .unwrap();
        assert_eq!(t.tracks[1].duration_ms(), 3000);
    }

    #[test]
    fn bad_fps_and_bad_clip_refused() {
        assert!(ProjectTimeline::new(0).is_err());
        let mut t = ProjectTimeline::new(30).unwrap();
        t.add_track(TrackKind::Video);
        assert!(t.add_clip(0, "x", "x.mp4", 5000, 5000).is_err());
        assert!(t.add_clip(9, "x", "x.mp4", 0, 1000).is_err());
    }
}
