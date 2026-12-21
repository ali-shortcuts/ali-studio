//! The OpenShot timeline: unlimited tracks / layers, clips,
//! frame-accurate cuts, transitions.
//!
//! The shape mirrors the README's feature list: unlimited tracks,
//! clip resizing / scaling / trimming / snapping / rotation /
//! cutting, video transitions with real-time previews, compositing
//! (a higher layer composites over a lower one), frame accuracy.
//!
//! Rules enforced here, matching Ali Studio's engine limits:
//! * Cuts are frame-accurate: a cut edge must sit exactly on a
//!   frame boundary (`frame = round(t * fps / 1000)`). An
//!   off-frame edge is `Input`, never silently snapped.
//! * Speed / time-mapping is refused (`Unsupported`): Ali Studio's
//!   render refuses `speed != 1.0` too, and this module never
//!   claims a slow/fast/reverse clip it cannot render.
//! * Clips on one track may not overlap; a locked track refuses
//!   edits. A transition joins two adjacent clips on one track.
//! * Only `CrossDissolve` is renderable (Agent Y's crossfade).
//!   Every other transition kind is recorded as a plan-only
//!   transition: the project keeps it, the render plan refuses it.



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// What a track holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Image,
    Title,
}

/// One timeline track. `layer` is the compositing order: a higher
/// layer draws over a lower one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: u32,
    pub kind: TrackKind,
    pub layer: u32,
    pub locked: bool,
    pub muted: bool,
}

impl Track {
    pub fn new(id: u32, kind: TrackKind, layer: u32) -> Self {
        Self {
            id,
            kind,
            layer,
            locked: false,
            muted: false,
        }
    }
}

/// One clip on a track. `source_in_ms` is where the clip starts
/// inside its source file; `start_ms`/`end_ms` are timeline times.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub id: u32,
    pub track_id: u32,
    pub source: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub source_in_ms: u64,
    /// Playback speed. Always 1.0 here: any other value is refused
    /// at construction (see `Timeline::add_clip`).
    pub speed: f64,
    /// Rotation in degrees. Any finite value is accepted as data;
    /// the render plan only supports multiples of 90.
    pub rotation_deg: f64,
    /// Scale factor. Must be > 0.
    pub scale: f64,
}

impl Clip {
    pub fn duration_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }
}

/// Transition kinds OpenShot ships. Only `CrossDissolve` renders
/// in Ali Studio; the rest are plan-only (see `Transition::renderable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    CrossDissolve,
    /// A greyscale-mask wipe (OpenShot lets any greyscale image be
    /// a transition/mask). Plan-only: no wipe driver here.
    Wipe,
    Fade,
    Iris,
    Mask,
}

/// One transition between two adjacent clips on one track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub kind: TransitionKind,
    pub from_clip_id: u32,
    pub to_clip_id: u32,
    pub duration_ms: u64,
}

impl Transition {
    /// True only for the one kind Agent Y's crossfade renders.
    pub fn renderable(&self) -> bool {
        self.kind == TransitionKind::CrossDissolve
    }
}

/// The timeline: tracks, clips, transitions at one frame rate.
#[derive(Debug, Clone)]
pub struct Timeline {
    pub fps: u32,
    pub tracks: Vec<Track>,
    pub clips: Vec<Clip>,
    pub transitions: Vec<Transition>,
    next_track_id: u32,
    next_clip_id: u32,
}

impl Timeline {
    pub fn new(fps: u32) -> Result<Self> {
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input((format!(
                "fps {fps} is outside 1..=120"
            )).into()));
        }
        Ok(Self {
            fps,
            tracks: Vec::new(),
            clips: Vec::new(),
            transitions: Vec::new(),
            next_track_id: 1,
            next_clip_id: 1,
        })
    }

    /// One frame in milliseconds, as an integer (1000 / fps).
    pub fn frame_ms(&self) -> u64 {
        1000 / u64::from(self.fps)
    }

    /// Snap `t_ms` to the nearest frame boundary. Frame `n` sits at
    /// `n * 1000 / fps` ms.
    pub fn snap_to_frame(&self, t_ms: u64) -> u64 {
        let frame = (u128::from(t_ms) * u128::from(self.fps) + 500) / 1000;
        (frame * 1000 / u128::from(self.fps)) as u64
    }

    /// True when `t_ms` sits exactly on a frame boundary.
    pub fn is_frame_aligned(&self, t_ms: u64) -> bool {
        self.snap_to_frame(t_ms) == t_ms
    }

    pub fn add_track(&mut self, kind: TrackKind, layer: u32) -> u32 {
        let id = self.next_track_id;
        self.next_track_id += 1;
        self.tracks.push(Track::new(id, kind, layer));
        id
    }

    pub fn track(&self, id: u32) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn lock_track(&mut self, id: u32, locked: bool) -> Result<()> {
        let track = self
            .tracks
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| DriverError::Input((format!("no track {id}")).into()))?;
        track.locked = locked;
        Ok(())
    }

    /// Add a clip. Refuses: unknown/locked track, an empty or
    /// reversed range, off-frame edges, `speed != 1.0`, a
    /// non-positive scale, a non-finite rotation, or an overlap
    /// with another clip on the same track.
    #[allow(clippy::too_many_arguments)]
    pub fn add_clip(
        &mut self,
        track_id: u32,
        source: impl Into<String>,
        start_ms: u64,
        end_ms: u64,
        source_in_ms: u64,
        speed: f64,
        rotation_deg: f64,
        scale: f64,
    ) -> Result<u32> {
        let track = self
            .track(track_id)
            .ok_or_else(|| DriverError::Input((format!("no track {track_id}")).into()))?;
        if track.locked {
            return Err(DriverError::Input((format!(
                "track {track_id} is locked; unlock it before editing"
            )).into()));
        }
        if end_ms <= start_ms {
            return Err(DriverError::Input((format!(
                "clip end ({end_ms}) must be after start ({start_ms})"
            )).into()));
        }
        if !self.is_frame_aligned(start_ms) || !self.is_frame_aligned(end_ms) {
            return Err(DriverError::Input((format!(
                "clip edges {start_ms}..{end_ms} ms are not frame-aligned at {} fps (frame = {} ms); snap them first",
                self.fps,
                self.frame_ms()
            )).into()));
        }
        if speed != 1.0 {
            return Err(DriverError::Unsupported((format!(
                "time-mapping / speed {speed} is unsupported; Ali Studio renders speed 1.0 only"
            )).into()));
        }
        if !(scale > 0.0) || !scale.is_finite() {
            return Err(DriverError::Input((format!(
                "clip scale {scale} must be a finite number > 0"
            )).into()));
        }
        if !rotation_deg.is_finite() {
            return Err(DriverError::Input((
                "clip rotation must be finite".to_string()).into()));
        }
        if self.clips.iter().any(|c| {
            c.track_id == track_id && start_ms < c.end_ms && c.start_ms < end_ms
        }) {
            return Err(DriverError::Input((format!(
                "clip {start_ms}..{end_ms} ms overlaps another clip on track {track_id}"
            )).into()));
        }
        let id = self.next_clip_id;
        self.next_clip_id += 1;
        self.clips.push(Clip {
            id,
            track_id,
            source: source.into(),
            start_ms,
            end_ms,
            source_in_ms,
            speed,
            rotation_deg,
            scale,
        });
        Ok(id)
    }

    pub fn clip(&self, id: u32) -> Option<&Clip> {
        self.clips.iter().find(|c| c.id == id)
    }

    /// Split a clip at a frame-aligned time strictly inside it.
    /// Returns the id of the second half. The first half keeps the
    /// original id and end; the second half's `source_in_ms` moves
    /// forward by the split offset.
    pub fn split_clip(&mut self, clip_id: u32, at_ms: u64) -> Result<u32> {
        let at = self.clips.iter().position(|c| c.id == clip_id);
        let idx = at.ok_or_else(|| DriverError::Input((format!("no clip {clip_id}")).into()))?;
        let clip = self.clips[idx].clone();
        if !self.is_frame_aligned(at_ms) {
            return Err(DriverError::Input((format!(
                "split at {at_ms} ms is not frame-aligned at {} fps",
                self.fps
            )).into()));
        }
        if at_ms <= clip.start_ms || at_ms >= clip.end_ms {
            return Err(DriverError::Input((format!(
                "split at {at_ms} ms is outside clip {} ({}..{} ms)",
                clip.id, clip.start_ms, clip.end_ms
            )).into()));
        }
        let second_id = self.next_clip_id;
        self.next_clip_id += 1;
        self.clips[idx].end_ms = at_ms;
        self.clips.push(Clip {
            id: second_id,
            track_id: clip.track_id,
            source: clip.source.clone(),
            start_ms: at_ms,
            end_ms: clip.end_ms,
            source_in_ms: clip.source_in_ms + (at_ms - clip.start_ms),
            speed: clip.speed,
            rotation_deg: clip.rotation_deg,
            scale: clip.scale,
        });
        Ok(second_id)
    }

    /// Shrink a clip's range. Growing is refused: the source's
    /// total length is not known here, so an extension would be a
    /// guess about media that was never measured.
    pub fn trim_clip(&mut self, clip_id: u32, new_start_ms: u64, new_end_ms: u64) -> Result<()> {
        let idx = self
            .clips
            .iter()
            .position(|c| c.id == clip_id)
            .ok_or_else(|| DriverError::Input((format!("no clip {clip_id}")).into()))?;
        let (old_start, old_end) = (self.clips[idx].start_ms, self.clips[idx].end_ms);
        if new_end_ms <= new_start_ms {
            return Err(DriverError::Input((format!(
                "trimmed range {new_start_ms}..{new_end_ms} ms is empty or reversed"
            )).into()));
        }
        if new_start_ms < old_start || new_end_ms > old_end {
            return Err(DriverError::Input((format!(
                "trim {new_start_ms}..{new_end_ms} ms grows clip {clip_id} ({old_start}..{old_end} ms); only shrinking is allowed"
            )).into()));
        }
        if !self.is_frame_aligned(new_start_ms) || !self.is_frame_aligned(new_end_ms) {
            return Err(DriverError::Input((format!(
                "trimmed edges {new_start_ms}..{new_end_ms} ms are not frame-aligned at {} fps",
                self.fps
            )).into()));
        }
        self.clips[idx].start_ms = new_start_ms;
        self.clips[idx].end_ms = new_end_ms;
        Ok(())
    }

    /// Add a transition between two adjacent clips on one track.
    /// The duration must fit inside both neighbours. Any kind is
    /// recorded; only `CrossDissolve` is renderable.
    pub fn add_transition(
        &mut self,
        kind: TransitionKind,
        from_clip_id: u32,
        to_clip_id: u32,
        duration_ms: u64,
    ) -> Result<()> {
        let from = self
            .clip(from_clip_id)
            .ok_or_else(|| DriverError::Input((format!("no clip {from_clip_id}")).into()))?
            .clone();
        let to = self
            .clip(to_clip_id)
            .ok_or_else(|| DriverError::Input((format!("no clip {to_clip_id}")).into()))?
            .clone();
        if from.track_id != to.track_id {
            return Err(DriverError::Input((
                "a transition joins two clips on the same track".to_string()).into()));
        }
        if from.end_ms != to.start_ms {
            return Err(DriverError::Input((format!(
                "clips {from_clip_id} and {to_clip_id} are not adjacent ({}..{} ms vs {}..{} ms)",
                from.start_ms, from.end_ms, to.start_ms, to.end_ms
            )).into()));
        }
        if duration_ms == 0 || duration_ms > from.duration_ms() || duration_ms > to.duration_ms() {
            return Err(DriverError::Input((format!(
                "transition duration {duration_ms} ms must be > 0 and fit inside both clips ({} ms, {} ms)",
                from.duration_ms(),
                to.duration_ms()
            )).into()));
        }
        self.transitions.push(Transition {
            kind,
            from_clip_id,
            to_clip_id,
            duration_ms,
        });
        Ok(())
    }

    /// Total timeline duration: the latest clip end.
    pub fn duration_ms(&self) -> u64 {
        self.clips.iter().map(|c| c.end_ms).max().unwrap_or(0)
    }

    /// Clips on one track, in timeline order.
    pub fn clips_on_track(&self, track_id: u32) -> Vec<&Clip> {
        let mut clips: Vec<&Clip> = self
            .clips
            .iter()
            .filter(|c| c.track_id == track_id)
            .collect();
        clips.sort_by_key(|c| c.start_ms);
        clips
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timeline_with_two_clips() -> Timeline {
        let mut tl = Timeline::new(30).unwrap();
        let track = tl.add_track(TrackKind::Video, 1);
        tl.add_clip(track, "a.mp4", 0, 2000, 0, 1.0, 0.0, 1.0)
            .unwrap();
        tl.add_clip(track, "b.mp4", 2000, 4000, 0, 1.0, 0.0, 1.0)
            .unwrap();
        tl
    }

    #[test]
    fn fps_is_validated() {
        assert!(Timeline::new(0).is_err());
        assert!(Timeline::new(121).is_err());
        assert!(Timeline::new(30).is_ok());
    }

    #[test]
    fn frame_boundaries_at_30fps() {
        let tl = Timeline::new(30).unwrap();
        assert_eq!(tl.frame_ms(), 33);
        assert!(tl.is_frame_aligned(0));
        assert!(tl.is_frame_aligned(1000));
        assert!(!tl.is_frame_aligned(1010));
        assert_eq!(tl.snap_to_frame(1010), 1000);
        assert_eq!(tl.snap_to_frame(1020), 1033);
    }

    #[test]
    fn off_frame_clip_edges_are_refused() {
        let mut tl = Timeline::new(30).unwrap();
        let track = tl.add_track(TrackKind::Video, 1);
        assert_eq!(
            tl.add_clip(track, "a.mp4", 0, 1010, 0, 1.0, 0.0, 1.0)
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }

    #[test]
    fn overlapping_clips_on_one_track_are_refused() {
        let mut tl = Timeline::new(30).unwrap();
        let track = tl.add_track(TrackKind::Video, 1);
        tl.add_clip(track, "a.mp4", 0, 2000, 0, 1.0, 0.0, 1.0)
            .unwrap();
        assert!(tl
            .add_clip(track, "b.mp4", 1000, 3000, 0, 1.0, 0.0, 1.0)
            .is_err());
        // The same range on a different track is fine.
        let track2 = tl.add_track(TrackKind::Video, 2);
        assert!(tl
            .add_clip(track2, "b.mp4", 1000, 3000, 0, 1.0, 0.0, 1.0)
            .is_ok());
    }

    #[test]
    fn speed_other_than_one_is_unsupported() {
        let mut tl = Timeline::new(30).unwrap();
        let track = tl.add_track(TrackKind::Video, 1);
        assert_eq!(
            tl.add_clip(track, "a.mp4", 0, 2000, 0, 0.5, 0.0, 1.0)
                .unwrap_err()
                .mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn locked_track_refuses_edits() {
        let mut tl = Timeline::new(30).unwrap();
        let track = tl.add_track(TrackKind::Video, 1);
        tl.lock_track(track, true).unwrap();
        assert!(tl
            .add_clip(track, "a.mp4", 0, 2000, 0, 1.0, 0.0, 1.0)
            .is_err());
    }

    #[test]
    fn split_moves_source_in_forward() {
        let mut tl = timeline_with_two_clips();
        let second = tl.split_clip(1, 1000).unwrap();
        assert_eq!(tl.clip(1).unwrap().end_ms, 1000);
        let half = tl.clip(second).unwrap();
        assert_eq!(half.start_ms, 1000);
        assert_eq!(half.end_ms, 2000);
        assert_eq!(half.source_in_ms, 1000);
        assert_eq!(tl.duration_ms(), 4000);
    }

    #[test]
    fn split_outside_the_clip_is_refused() {
        let mut tl = timeline_with_two_clips();
        assert!(tl.split_clip(1, 2000).is_err());
        assert!(tl.split_clip(1, 1010).is_err());
    }

    #[test]
    fn trim_only_shrinks() {
        let mut tl = timeline_with_two_clips();
        tl.trim_clip(1, 0, 1500).unwrap();
        assert_eq!(tl.clip(1).unwrap().end_ms, 1500);
        assert!(tl.trim_clip(1, 0, 2000).is_err());
    }

    #[test]
    fn cross_dissolve_is_renderable_wipe_is_not() {
        let mut tl = timeline_with_two_clips();
        tl.add_transition(TransitionKind::CrossDissolve, 1, 2, 500)
            .unwrap();
        assert!(tl.transitions[0].renderable());
        tl.add_transition(TransitionKind::Wipe, 1, 2, 500).unwrap();
        assert!(!tl.transitions[1].renderable());
    }

    #[test]
    fn transition_needs_adjacent_clips_and_a_fitting_duration() {
        let mut tl = Timeline::new(30).unwrap();
        let track = tl.add_track(TrackKind::Video, 1);
        tl.add_clip(track, "a.mp4", 0, 2000, 0, 1.0, 0.0, 1.0)
            .unwrap();
        tl.add_clip(track, "b.mp4", 3000, 5000, 0, 1.0, 0.0, 1.0)
            .unwrap();
        assert!(tl
            .add_transition(TransitionKind::CrossDissolve, 1, 2, 500)
            .is_err());
        assert!(tl
            .add_transition(TransitionKind::CrossDissolve, 1, 2, 0)
            .is_err());
    }
}
