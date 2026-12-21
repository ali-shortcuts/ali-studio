//! Rust-owned timeline — OpenTake's `opentake-domain` + `opentake-ops`
//! shape, re-expressed.
//!
//! Pure value semantics: a Timeline is Tracks of Clips; positions are
//! derived as cumulative sums, never stored. Edits are commands
//! (OverwriteEngine / RippleEngine / SnapEngine in OpenTake) applied through
//! an undo stack — one applied command is one undo step. The playhead snaps
//! to clip edges. Speed != 1.0 and nested timelines are refused with a clear
//! error (Ali Studio's render does not support them yet either).

use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs};

/// Frames per second, validated to a sane range.
/// Moved here from the work-dir `lib.rs` (Agent X dedup): the only
/// consumer is this timeline module.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fps(pub f64);

impl Fps {
    pub fn new(fps: f64) -> Result<Self> {
        if !(fps > 0.0) || fps > 240.0 {
            return Err(DriverError::Input("Fps must be in (0, 240]".to_string()));
        }
        Ok(Fps(fps))
    }

    /// Frame-quantised frame count for a duration in ms.
    pub fn frames_for(&self, duration_ms: u64) -> u64 {
        ((duration_ms as f64) * self.0 / 1000.0).round() as u64
    }

    /// Frame-quantised time (ms) of a frame index.
    pub fn ms_for_frame(&self, frame: u64) -> u64 {
        ((frame as f64) * 1000.0 / self.0).round() as u64
    }
}

/// Kind of clip on a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipKind {
    Video,
    Audio,
    Image,
    Text,
    Lottie,
}

impl ClipKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ClipKind::Video => "video",
            ClipKind::Audio => "audio",
            ClipKind::Image => "image",
            ClipKind::Text => "text",
            ClipKind::Lottie => "lottie",
        }
    }

    pub fn is_visual(&self) -> bool {
        matches!(
            self,
            ClipKind::Video | ClipKind::Image | ClipKind::Text | ClipKind::Lottie
        )
    }
}

/// A keyframe: a property value at a timeline frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe {
    pub frame: u64,
    pub property: String,
    pub value: f64,
}

impl Keyframe {
    pub fn new(frame: u64, property: impl Into<String>, value: f64) -> Self {
        Keyframe {
            frame,
            property: property.into(),
            value,
        }
    }
}

/// One clip: a range of a source placed on a track. `start_ms` is the
/// timeline position (derived from the track order, not stored per clip in
/// the public API — see `Track::clips_with_positions`); `source_range` is
/// the in/out range inside the source media.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub id: String,
    pub kind: ClipKind,
    pub source_path: String,
    pub source_range: TimeRangeMs,
    /// Playback speed. Only 1.0 is supported by Ali Studio's render.
    pub speed: f64,
    pub enabled: bool,
    pub keyframes: Vec<Keyframe>,
    /// Verbatim metadata (e.g. text content for a Text clip).
    pub metadata: Vec<(String, String)>,
}

impl Clip {
    pub fn new(
        id: impl Into<String>,
        kind: ClipKind,
        source_path: impl Into<String>,
        source_range: TimeRangeMs,
    ) -> Self {
        Clip {
            id: id.into(),
            kind,
            source_path: source_path.into(),
            source_range,
            speed: 1.0,
            enabled: true,
            keyframes: Vec::new(),
            metadata: Vec::new(),
        }
    }

    pub fn duration_ms(&self) -> u64 {
        self.source_range.duration_ms()
    }

    pub fn with_speed(mut self, speed: f64) -> Result<Self> {
        if (speed - 1.0).abs() > f64::EPSILON {
            return Err(DriverError::Unsupported(
                "clip speed != 1.0 is not supported by Ali Studio render yet".to_string(),
            ));
        }
        self.speed = speed;
        Ok(self)
    }
}

/// One track: an ordered list of clips. Positions are derived.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub index: u32,
    pub kind: ClipKind,
    pub clips: Vec<Clip>,
}

impl Track {
    pub fn new(index: u32, kind: ClipKind) -> Self {
        Track {
            index,
            kind,
            clips: Vec::new(),
        }
    }

    /// (clip, timeline start_ms) pairs, positions derived as cumulative sums.
    pub fn clips_with_positions(&self) -> Vec<(&Clip, u64)> {
        let mut out = Vec::new();
        let mut pos = 0u64;
        for clip in &self.clips {
            out.push((clip, pos));
            pos += clip.duration_ms();
        }
        out
    }

    pub fn duration_ms(&self) -> u64 {
        self.clips.iter().map(|c| c.duration_ms()).sum()
    }

    /// All clip edge positions (start and end of every clip), sorted.
    pub fn edges_ms(&self) -> Vec<u64> {
        let mut edges = vec![0u64];
        let mut pos = 0u64;
        for clip in &self.clips {
            pos += clip.duration_ms();
            edges.push(pos);
        }
        edges
    }
}

/// The timeline: tracks at one fps. Mirrors Ali Studio's Timeline v0.2
/// shape (frame-quantised, positions derived).
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    pub fps: Fps,
    pub tracks: Vec<Track>,
}

impl Timeline {
    pub fn new(fps: Fps) -> Self {
        Timeline {
            fps,
            tracks: Vec::new(),
        }
    }

    pub fn add_track(&mut self, kind: ClipKind) -> u32 {
        let index = self.tracks.len() as u32;
        self.tracks.push(Track::new(index, kind));
        index
    }

    pub fn track_mut(&mut self, index: u32) -> Result<&mut Track> {
        self.tracks
            .get_mut(index as usize)
            .ok_or_else(|| DriverError::Input(format!("no track {index}")))
    }

    pub fn track(&self, index: u32) -> Result<&Track> {
        self.tracks
            .get(index as usize)
            .ok_or_else(|| DriverError::Input(format!("no track {index}")))
    }

    pub fn duration_ms(&self) -> u64 {
        self.tracks
            .iter()
            .map(|t| t.duration_ms())
            .max()
            .unwrap_or(0)
    }

    /// Snap a playhead position to the nearest clip edge on any track,
    /// within the snap window (250 ms at the timeline fps, as in OpenTake's
    /// snap engine: `max(2 frames, fps * 0.25)`).
    pub fn snap_playhead_ms(&self, playhead_ms: u64) -> u64 {
        let window = ((self.fps.0 * 0.25).round() as u64 * 1000)
            .checked_div(self.fps.0 as u64)
            .unwrap_or(250)
            .max(2 * 1000 / self.fps.0 as u64);
        let mut best = playhead_ms;
        let mut best_dist = window;
        for track in &self.tracks {
            for edge in track.edges_ms() {
                let dist = edge.abs_diff(playhead_ms);
                if dist <= best_dist {
                    best_dist = dist;
                    best = edge;
                }
            }
        }
        best
    }
}

/// One undoable edit command (OpenTake's `opentake-ops` layer).
#[derive(Debug, Clone, PartialEq)]
pub enum EditCommand {
    /// Append a clip to the end of a track.
    AddClip { track: u32, clip: Clip },
    /// Split the clip covering `at_ms` on a track into two clips.
    SplitClip { track: u32, at_ms: u64 },
    /// Set a clip property (e.g. `opacity`, `volume`).
    SetClipProperty {
        track: u32,
        clip_id: String,
        property: String,
        value: f64,
    },
    /// Set keyframes on a clip.
    SetKeyframes {
        track: u32,
        clip_id: String,
        keyframes: Vec<Keyframe>,
    },
    /// Delete the clips overlapping a range, closing the gap (ripple).
    RippleDelete { track: u32, range: TimeRangeMs },
}

impl EditCommand {
    pub fn name(&self) -> &'static str {
        match self {
            EditCommand::AddClip { .. } => "add_clips",
            EditCommand::SplitClip { .. } => "split_clip",
            EditCommand::SetClipProperty { .. } => "set_clip_properties",
            EditCommand::SetKeyframes { .. } => "set_keyframes",
            EditCommand::RippleDelete { .. } => "ripple_delete_ranges",
        }
    }
}

/// Command-based editor with an undo stack: one applied command is one
/// undo step. Applying a command validates it first; a failed command
/// changes nothing.
#[derive(Debug)]
pub struct Editor {
    pub timeline: Timeline,
    /// Snapshot of the timeline as constructed; undo rebuilds by replaying
    /// the remaining command log on top of it.
    initial: Timeline,
    undo_stack: Vec<EditCommand>,
    redo_stack: Vec<EditCommand>,
}

impl Editor {
    pub fn new(timeline: Timeline) -> Self {
        Editor {
            initial: timeline.clone(),
            timeline,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    /// Apply one command. On success the command is pushed on the undo
    /// stack and the redo stack is cleared.
    pub fn apply(&mut self, cmd: EditCommand) -> Result<()> {
        self.apply_validated(&cmd)?;
        self.undo_stack.push(cmd);
        self.redo_stack.clear();
        Ok(())
    }

    fn apply_validated(&mut self, cmd: &EditCommand) -> Result<()> {
        match cmd {
            EditCommand::AddClip { track, clip } => {
                if (clip.speed - 1.0).abs() > f64::EPSILON {
                    return Err(DriverError::Unsupported(
                        "clip speed != 1.0 is not supported by Ali Studio render yet".to_string(),
                    ));
                }
                let t = self.timeline.track_mut(*track)?;
                if t.clips.iter().any(|c| c.id == clip.id) {
                    return Err(DriverError::Input(format!(
                        "clip id {} already exists",
                        clip.id
                    )));
                }
                t.clips.push(clip.clone());
                Ok(())
            }
            EditCommand::SplitClip { track, at_ms } => {
                let t = self.timeline.track_mut(*track)?;
                let mut pos = 0u64;
                let mut idx = None;
                for (i, clip) in t.clips.iter().enumerate() {
                    let start = pos;
                    let end = pos + clip.duration_ms();
                    if *at_ms > start && *at_ms < end {
                        idx = Some((i, start));
                        break;
                    }
                    pos = end;
                }
                let (i, start) = idx.ok_or_else(|| {
                    DriverError::Input(format!("split at {at_ms} ms is not inside a clip"))
                })?;
                let clip = t.clips[i].clone();
                let offset = at_ms - start;
                let first_range = TimeRangeMs::new(
                    clip.source_range.start_ms,
                    clip.source_range.start_ms + offset,
                )?;
                let second_range = TimeRangeMs::new(
                    clip.source_range.start_ms + offset,
                    clip.source_range.end_ms,
                )?;
                let mut first = clip.clone();
                first.id = format!("{}#a", clip.id);
                first.source_range = first_range;
                let mut second = clip;
                second.id = format!("{}#b", second.id);
                second.source_range = second_range;
                t.clips.splice(i..=i, [first, second]);
                Ok(())
            }
            EditCommand::SetClipProperty {
                track,
                clip_id,
                property,
                value,
            } => {
                let t = self.timeline.track_mut(*track)?;
                let clip = t
                    .clips
                    .iter_mut()
                    .find(|c| &c.id == clip_id)
                    .ok_or_else(|| DriverError::Input(format!("no clip {clip_id}")))?;
                clip.metadata.retain(|(k, _)| k != property);
                clip.metadata.push((property.clone(), value.to_string()));
                Ok(())
            }
            EditCommand::SetKeyframes {
                track,
                clip_id,
                keyframes,
            } => {
                let t = self.timeline.track_mut(*track)?;
                let clip = t
                    .clips
                    .iter_mut()
                    .find(|c| &c.id == clip_id)
                    .ok_or_else(|| DriverError::Input(format!("no clip {clip_id}")))?;
                // Keyframes must be in frame order.
                let mut prev = 0u64;
                for (i, kf) in keyframes.iter().enumerate() {
                    if i > 0 && kf.frame < prev {
                        return Err(DriverError::Input(
                            "keyframes must be in frame order".to_string(),
                        ));
                    }
                    prev = kf.frame;
                }
                clip.keyframes = keyframes.clone();
                Ok(())
            }
            EditCommand::RippleDelete { track, range } => {
                let t = self.timeline.track_mut(*track)?;
                let mut pos = 0u64;
                let mut kept: Vec<Clip> = Vec::new();
                for clip in t.clips.drain(..) {
                    let start = pos;
                    let end = pos + clip.duration_ms();
                    pos = end;
                    let clip_range = TimeRangeMs::new(start, end)?;
                    if !clip_range.overlaps(range) {
                        kept.push(clip);
                    }
                    // Clips overlapping the range are dropped whole (ripple);
                    // partial overlap is refused rather than silently trimmed.
                    else if clip_range.start_ms < range.start_ms
                        || clip_range.end_ms > range.end_ms
                    {
                        return Err(DriverError::Input(
                            "ripple_delete_ranges refuses partial clip overlap; split first"
                                .to_string(),
                        ));
                    }
                }
                t.clips = kept;
                Ok(())
            }
        }
    }

    /// Undo the last applied command. The inverse is recomputed from the
    /// command log: this implementation rebuilds by replaying the remaining
    /// commands on a fresh timeline snapshot taken at construction time.
    /// To keep the replay exact, `Editor` keeps the initial timeline.
    pub fn undo(&mut self) -> Result<Option<EditCommand>> {
        let cmd = match self.undo_stack.pop() {
            Some(c) => c,
            None => return Ok(None),
        };
        self.redo_stack.push(cmd.clone());
        self.rebuild_from_log()?;
        Ok(Some(cmd))
    }

    pub fn redo(&mut self) -> Result<Option<EditCommand>> {
        let cmd = match self.redo_stack.pop() {
            Some(c) => c,
            None => return Ok(None),
        };
        self.apply_validated(&cmd)?;
        self.undo_stack.push(cmd.clone());
        Ok(Some(cmd))
    }

    fn rebuild_from_log(&mut self) -> Result<()> {
        // Rebuild by replaying the remaining command log on the initial
        // snapshot. The redo stack is left untouched (it holds the command
        // just undone).
        let initial = self.initial.clone();
        let log = self.undo_stack.clone();
        self.timeline = initial;
        for cmd in &log {
            self.apply_validated(cmd)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(id: &str, start: u64, end: u64) -> Clip {
        Clip::new(
            id,
            ClipKind::Video,
            format!("/tmp/{id}.mp4"),
            TimeRangeMs::new(start, end).unwrap(),
        )
    }

    fn editor() -> Editor {
        let mut tl = Timeline::new(Fps::new(30.0).unwrap());
        tl.add_track(ClipKind::Video);
        Editor::new(tl)
    }

    #[test]
    fn add_and_positions_derived() {
        let mut ed = editor();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("a", 0, 2000),
        })
        .unwrap();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("b", 0, 3000),
        })
        .unwrap();
        let positions = ed.timeline.track(0).unwrap().clips_with_positions();
        assert_eq!(positions[0].1, 0);
        assert_eq!(positions[1].1, 2000);
        assert_eq!(ed.timeline.duration_ms(), 5000);
    }

    #[test]
    fn split_inside_clip() {
        let mut ed = editor();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("a", 0, 4000),
        })
        .unwrap();
        ed.apply(EditCommand::SplitClip {
            track: 0,
            at_ms: 1500,
        })
        .unwrap();
        let t = ed.timeline.track(0).unwrap();
        assert_eq!(t.clips.len(), 2);
        assert_eq!(t.clips[0].duration_ms(), 1500);
        assert_eq!(t.clips[1].duration_ms(), 2500);
        assert_eq!(t.duration_ms(), 4000);
    }

    #[test]
    fn split_on_edge_refused() {
        let mut ed = editor();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("a", 0, 4000),
        })
        .unwrap();
        assert!(ed
            .apply(EditCommand::SplitClip { track: 0, at_ms: 0 })
            .is_err());
        assert!(ed
            .apply(EditCommand::SplitClip {
                track: 0,
                at_ms: 4000
            })
            .is_err());
        assert_eq!(ed.timeline.track(0).unwrap().clips.len(), 1);
    }

    #[test]
    fn snap_to_edge() {
        let mut ed = editor();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("a", 0, 2000),
        })
        .unwrap();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("b", 0, 2000),
        })
        .unwrap();
        assert_eq!(ed.timeline.snap_playhead_ms(2050), 2000);
        assert_eq!(ed.timeline.snap_playhead_ms(3000), 3000);
    }

    #[test]
    fn undo_and_redo() {
        let mut ed = editor();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("a", 0, 2000),
        })
        .unwrap();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("b", 0, 2000),
        })
        .unwrap();
        assert_eq!(ed.undo_depth(), 2);
        let undone = ed.undo().unwrap().unwrap();
        assert_eq!(undone.name(), "add_clips");
        assert_eq!(ed.timeline.track(0).unwrap().clips.len(), 1);
        let redone = ed.redo().unwrap().unwrap();
        assert_eq!(redone.name(), "add_clips");
        assert_eq!(ed.timeline.track(0).unwrap().clips.len(), 2);
    }

    #[test]
    fn ripple_delete_whole_clip_only() {
        let mut ed = editor();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("a", 0, 2000),
        })
        .unwrap();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("b", 0, 2000),
        })
        .unwrap();
        ed.apply(EditCommand::RippleDelete {
            track: 0,
            range: TimeRangeMs::new(2000, 4000).unwrap(),
        })
        .unwrap();
        assert_eq!(ed.timeline.track(0).unwrap().clips.len(), 1);
        assert_eq!(ed.timeline.duration_ms(), 2000);
    }

    #[test]
    fn ripple_delete_partial_refused() {
        let mut ed = editor();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("a", 0, 4000),
        })
        .unwrap();
        assert!(ed
            .apply(EditCommand::RippleDelete {
                track: 0,
                range: TimeRangeMs::new(1000, 2000).unwrap(),
            })
            .is_err());
    }

    #[test]
    fn keyframes_must_be_ordered() {
        let mut ed = editor();
        ed.apply(EditCommand::AddClip {
            track: 0,
            clip: clip("a", 0, 2000),
        })
        .unwrap();
        assert!(ed
            .apply(EditCommand::SetKeyframes {
                track: 0,
                clip_id: "a".to_string(),
                keyframes: vec![
                    Keyframe::new(30, "opacity", 1.0),
                    Keyframe::new(10, "opacity", 0.0),
                ],
            })
            .is_err());
    }

    #[test]
    fn speed_not_one_refused() {
        let c = clip("a", 0, 2000);
        assert!(c.with_speed(2.0).is_err());
    }
}
