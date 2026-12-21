//! Multitrack timeline in Ali Studio Timeline v0.2 shape.
//!
//! Picasso Suite's Edit page: media pool and bins, a multi-track timeline,
//! linked picture and sound, blade, trim, ripple, roll, slip and slide,
//! Dynamic Trim, compound clips, multicam, speed changes and ramps,
//! keyframes, transitions, titles, and undo/redo. Every change is a
//! command; the code never panics.
//!
//! This module models the edit ops as pure millisecond arithmetic over
//! tracks of clips. Speed changes are refused: Ali Studio render refuses
//! speed != 1.0, so a speed ramp here is an `Unsupported` plan, never a
//! silently wrong render. Multicam and Fusion node rendering are refused
//! the same way.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Video or audio track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
}

/// One clip on a track. `source_in_ms` is the offset into the source media;
/// `start_ms` / `duration_ms` place it on the timeline. Speed is always
/// 1.0 here — see [`Timeline::set_speed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub id: String,
    pub source: String,
    pub start_ms: u64,
    pub duration_ms: u64,
    pub source_in_ms: u64,
    /// Linked clip id (picture <-> sound), if any.
    pub linked_to: Option<String>,
}

impl Clip {
    pub fn end_ms(&self) -> u64 {
        self.start_ms + self.duration_ms
    }

    pub fn new(id: &str, source: &str, start_ms: u64, duration_ms: u64) -> Result<Self> {
        if duration_ms == 0 {
            return Err(DriverError::Input(
                "clip duration must be > 0 ms".to_string(),
            ));
        }
        Ok(Clip {
            id: id.to_string(),
            source: source.to_string(),
            start_ms,
            duration_ms,
            source_in_ms: 0,
            linked_to: None,
        })
    }
}

/// One track of clips, kept sorted by `start_ms`, never overlapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub kind: TrackKind,
    pub name: String,
    pub clips: Vec<Clip>,
}

impl Track {
    pub fn new(kind: TrackKind, name: &str) -> Self {
        Track {
            kind,
            name: name.to_string(),
            clips: Vec::new(),
        }
    }

    /// Validate ordering + non-overlap. Called after every mutation.
    pub fn validate(&self) -> Result<()> {
        let mut prev_end: Option<u64> = None;
        for clip in &self.clips {
            if clip.duration_ms == 0 {
                return Err(DriverError::Input(format!(
                    "clip {} has zero duration",
                    clip.id
                )));
            }
            if let Some(end) = prev_end {
                if clip.start_ms < end {
                    return Err(DriverError::Input(format!(
                        "clip {} overlaps the previous clip on track {}",
                        clip.id, self.name
                    )));
                }
            }
            prev_end = Some(clip.end_ms());
        }
        Ok(())
    }

    pub fn find(&self, id: &str) -> Option<usize> {
        self.clips.iter().position(|c| c.id == id)
    }
}

/// An edit command, recorded for undo. Every change to a project is a
/// command (README), so the log is the undo history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditCommand {
    AddClip {
        track: usize,
        clip_id: String,
    },
    Blade {
        track: usize,
        clip_id: String,
        at_ms: u64,
    },
    RippleDelete {
        track: usize,
        clip_id: String,
    },
    Trim {
        track: usize,
        clip_id: String,
        new_start_ms: u64,
        new_duration_ms: u64,
    },
    Slip {
        track: usize,
        clip_id: String,
        delta_ms: i64,
    },
    Slide {
        track: usize,
        clip_id: String,
        delta_ms: i64,
    },
    Roll {
        track: usize,
        clip_id: String,
        delta_ms: i64,
    },
}

/// Multitrack timeline. `fps` is the timeline frame rate; `width`/`height`
/// the timeline picture size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeline {
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub tracks: Vec<Track>,
    /// Applied commands, newest last. Undo pops one and restores the
    /// snapshot taken before it.
    pub history: Vec<EditCommand>,
    snapshots: Vec<Vec<Track>>,
}

impl Timeline {
    pub fn new(fps: u32, width: u32, height: u32) -> Result<Self> {
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input("fps must be 1..=120".to_string()));
        }
        if width == 0 || height == 0 {
            return Err(DriverError::Input(
                "timeline picture size must be > 0".to_string(),
            ));
        }
        Ok(Timeline {
            fps,
            width,
            height,
            tracks: Vec::new(),
            history: Vec::new(),
            snapshots: Vec::new(),
        })
    }

    pub fn add_track(&mut self, kind: TrackKind, name: &str) -> usize {
        self.tracks.push(Track::new(kind, name));
        self.tracks.len() - 1
    }

    fn snapshot(&mut self) {
        self.snapshots.push(self.tracks.clone());
    }

    fn record(&mut self, cmd: EditCommand) {
        self.history.push(cmd);
    }

    /// Undo the last command. Returns the undone command, or `None` when
    /// the history is empty.
    pub fn undo(&mut self) -> Option<EditCommand> {
        let cmd = self.history.pop()?;
        if let Some(tracks) = self.snapshots.pop() {
            self.tracks = tracks;
        }
        Some(cmd)
    }

    pub fn duration_ms(&self) -> u64 {
        self.tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(|c| c.end_ms()))
            .max()
            .unwrap_or(0)
    }

    pub fn add_clip(&mut self, track: usize, clip: Clip) -> Result<()> {
        let t = self
            .tracks
            .get_mut(track)
            .ok_or_else(|| DriverError::Input("unknown track index".to_string()))?;
        if t.clips.iter().any(|c| c.id == clip.id) {
            return Err(DriverError::Input(format!(
                "clip id {} already exists on track {}",
                clip.id, t.name
            )));
        }
        self.snapshot();
        let t = &mut self.tracks[track];
        t.clips.push(clip.clone());
        t.clips.sort_by_key(|c| c.start_ms);
        if let Err(e) = t.validate() {
            // Roll back the snapshot we just took: restore and drop it.
            if let Some(prev) = self.snapshots.pop() {
                self.tracks = prev;
            }
            return Err(e);
        }
        self.record(EditCommand::AddClip {
            track,
            clip_id: clip.id,
        });
        Ok(())
    }

    /// Blade: split a clip at an absolute timeline time into two clips.
    /// The second half keeps the same source with `source_in_ms` advanced.
    pub fn blade(&mut self, track: usize, clip_id: &str, at_ms: u64) -> Result<(String, String)> {
        let idx = {
            let t = self
                .tracks
                .get(track)
                .ok_or_else(|| DriverError::Input("unknown track index".to_string()))?;
            t.find(clip_id)
                .ok_or_else(|| DriverError::Input(format!("unknown clip {clip_id}")))?
        };
        let clip = self.tracks[track].clips[idx].clone();
        if at_ms <= clip.start_ms || at_ms >= clip.end_ms() {
            return Err(DriverError::Input(format!(
                "blade point {at_ms} ms is outside clip {} ({}..{} ms)",
                clip.id,
                clip.start_ms,
                clip.end_ms()
            )));
        }
        let first_len = at_ms - clip.start_ms;
        let second_len = clip.end_ms() - at_ms;
        let second_id = format!("{}-b", clip.id);
        let first = Clip {
            id: clip.id.clone(),
            source: clip.source.clone(),
            start_ms: clip.start_ms,
            duration_ms: first_len,
            source_in_ms: clip.source_in_ms,
            linked_to: clip.linked_to.clone(),
        };
        let second = Clip {
            id: second_id.clone(),
            source: clip.source.clone(),
            start_ms: at_ms,
            duration_ms: second_len,
            source_in_ms: clip.source_in_ms + first_len,
            linked_to: None,
        };
        self.snapshot();
        let t = &mut self.tracks[track];
        t.clips[idx] = first;
        t.clips.insert(idx + 1, second);
        t.validate()?;
        self.record(EditCommand::Blade {
            track,
            clip_id: clip_id.to_string(),
            at_ms,
        });
        Ok((clip_id.to_string(), second_id))
    }

    /// Ripple delete: remove the clip and close the gap, shifting every
    /// later clip on the track earlier by the removed duration.
    pub fn ripple_delete(&mut self, track: usize, clip_id: &str) -> Result<u64> {
        let idx = {
            let t = self
                .tracks
                .get(track)
                .ok_or_else(|| DriverError::Input("unknown track index".to_string()))?;
            t.find(clip_id)
                .ok_or_else(|| DriverError::Input(format!("unknown clip {clip_id}")))?
        };
        let removed = self.tracks[track].clips[idx].clone();
        self.snapshot();
        let t = &mut self.tracks[track];
        t.clips.remove(idx);
        for c in t.clips.iter_mut().skip(idx) {
            c.start_ms = c.start_ms.saturating_sub(removed.duration_ms);
        }
        t.validate()?;
        self.record(EditCommand::RippleDelete {
            track,
            clip_id: clip_id.to_string(),
        });
        Ok(removed.duration_ms)
    }

    /// Trim: change a clip's start and duration (head/tail trim). The new
    /// range must stay inside the old range and must not overlap neighbours.
    pub fn trim(
        &mut self,
        track: usize,
        clip_id: &str,
        new_start_ms: u64,
        new_duration_ms: u64,
    ) -> Result<()> {
        if new_duration_ms == 0 {
            return Err(DriverError::Input(
                "trimmed duration must be > 0 ms".to_string(),
            ));
        }
        let idx = {
            let t = self
                .tracks
                .get(track)
                .ok_or_else(|| DriverError::Input("unknown track index".to_string()))?;
            t.find(clip_id)
                .ok_or_else(|| DriverError::Input(format!("unknown clip {clip_id}")))?
        };
        let old = self.tracks[track].clips[idx].clone();
        if new_start_ms < old.start_ms || new_start_ms + new_duration_ms > old.end_ms() {
            return Err(DriverError::Input(format!(
                "trim range {new_start_ms}..{} ms leaves clip {} ({}..{} ms)",
                new_start_ms + new_duration_ms,
                old.id,
                old.start_ms,
                old.end_ms()
            )));
        }
        self.snapshot();
        let t = &mut self.tracks[track];
        let delta = new_start_ms as i64 - old.start_ms as i64;
        t.clips[idx].start_ms = new_start_ms;
        t.clips[idx].duration_ms = new_duration_ms;
        t.clips[idx].source_in_ms = (old.source_in_ms as i64 + delta).max(0) as u64;
        t.validate()?;
        self.record(EditCommand::Trim {
            track,
            clip_id: clip_id.to_string(),
            new_start_ms,
            new_duration_ms,
        });
        Ok(())
    }

    /// Slip: move the source window under a fixed timeline position.
    pub fn slip(&mut self, track: usize, clip_id: &str, delta_ms: i64) -> Result<()> {
        let idx = {
            let t = self
                .tracks
                .get(track)
                .ok_or_else(|| DriverError::Input("unknown track index".to_string()))?;
            t.find(clip_id)
                .ok_or_else(|| DriverError::Input(format!("unknown clip {clip_id}")))?
        };
        let new_in = self.tracks[track].clips[idx].source_in_ms as i64 + delta_ms;
        if new_in < 0 {
            return Err(DriverError::Input(
                "slip would move the source window before 0 ms".to_string(),
            ));
        }
        self.snapshot();
        self.tracks[track].clips[idx].source_in_ms = new_in as u64;
        self.record(EditCommand::Slip {
            track,
            clip_id: clip_id.to_string(),
            delta_ms,
        });
        Ok(())
    }

    /// Slide: move a clip along the timeline, pushing neighbours out of the
    /// way is NOT done — the move must fit in the surrounding gap.
    pub fn slide(&mut self, track: usize, clip_id: &str, delta_ms: i64) -> Result<()> {
        let idx = {
            let t = self
                .tracks
                .get(track)
                .ok_or_else(|| DriverError::Input("unknown track index".to_string()))?;
            t.find(clip_id)
                .ok_or_else(|| DriverError::Input(format!("unknown clip {clip_id}")))?
        };
        let clip = self.tracks[track].clips[idx].clone();
        let new_start = clip.start_ms as i64 + delta_ms;
        if new_start < 0 {
            return Err(DriverError::Input(
                "slide would move the clip before 0 ms".to_string(),
            ));
        }
        let new_start = new_start as u64;
        let t = &self.tracks[track];
        if idx > 0 && new_start < t.clips[idx - 1].end_ms() {
            return Err(DriverError::Input(
                "slide would overlap the previous clip".to_string(),
            ));
        }
        if idx + 1 < t.clips.len() && new_start + clip.duration_ms > t.clips[idx + 1].start_ms {
            return Err(DriverError::Input(
                "slide would overlap the next clip".to_string(),
            ));
        }
        self.snapshot();
        self.tracks[track].clips[idx].start_ms = new_start;
        self.record(EditCommand::Slide {
            track,
            clip_id: clip_id.to_string(),
            delta_ms,
        });
        Ok(())
    }

    /// Roll: move the edit point between a clip and its next neighbour —
    /// the first clip grows/shrinks and the neighbour shrinks/grows by the
    /// same amount. The shared edge must stay inside both clips.
    pub fn roll(&mut self, track: usize, clip_id: &str, delta_ms: i64) -> Result<()> {
        let idx = {
            let t = self
                .tracks
                .get(track)
                .ok_or_else(|| DriverError::Input("unknown track index".to_string()))?;
            t.find(clip_id)
                .ok_or_else(|| DriverError::Input(format!("unknown clip {clip_id}")))?
        };
        if idx + 1 >= self.tracks[track].clips.len() {
            return Err(DriverError::Input(
                "roll needs a following clip on the same track".to_string(),
            ));
        }
        let first = self.tracks[track].clips[idx].clone();
        let second = self.tracks[track].clips[idx + 1].clone();
        let new_first_len = first.duration_ms as i64 + delta_ms;
        let new_second_len = second.duration_ms as i64 - delta_ms;
        if new_first_len <= 0 || new_second_len <= 0 {
            return Err(DriverError::Input(
                "roll would collapse one of the two clips".to_string(),
            ));
        }
        self.snapshot();
        let t = &mut self.tracks[track];
        t.clips[idx].duration_ms = new_first_len as u64;
        t.clips[idx + 1].start_ms = (second.start_ms as i64 + delta_ms) as u64;
        t.clips[idx + 1].duration_ms = new_second_len as u64;
        t.clips[idx + 1].source_in_ms = (second.source_in_ms as i64 + delta_ms).max(0) as u64;
        t.validate()?;
        self.record(EditCommand::Roll {
            track,
            clip_id: clip_id.to_string(),
            delta_ms,
        });
        Ok(())
    }

    /// Speed change / ramp. Refused: Ali Studio render refuses speed != 1.0,
    /// so a speed plan here would render wrong. The fix is a render engine
    /// that supports `setpts` speed changes.
    pub fn set_speed(&self, _clip_id: &str, _speed: f64) -> Result<()> {
        Err(DriverError::Unsupported(
            "speed change / ramp: Ali Studio render refuses speed != 1.0 (setpts support missing)"
                .to_string(),
        ))
    }

    /// Multicam. Refused: no multicam angle switching in Ali Studio.
    pub fn multicam(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "multicam: no angle-switching support in Ali Studio".to_string(),
        ))
    }

    /// Compound clip: a nested timeline used as one clip. Modelled as data
    /// only — the nested timeline is validated, the parent clip is a
    /// reference to it, and rendering it is a render-engine job.
    pub fn compound_clip(&self, nested: &Timeline, id: &str) -> Result<Clip> {
        if nested.duration_ms() == 0 {
            return Err(DriverError::Input(
                "compound clip needs a non-empty nested timeline".to_string(),
            ));
        }
        Ok(Clip {
            id: id.to_string(),
            source: format!("compound:{id}"),
            start_ms: 0,
            duration_ms: nested.duration_ms(),
            source_in_ms: 0,
            linked_to: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_common::DriverError;

    fn two_clip() -> Timeline {
        let mut tl = Timeline::new(30, 1920, 1080).unwrap();
        let v = tl.add_track(TrackKind::Video, "V1");
        tl.add_clip(v, Clip::new("a", "a.mp4", 0, 4000).unwrap())
            .unwrap();
        tl.add_clip(v, Clip::new("b", "b.mp4", 4000, 4000).unwrap())
            .unwrap();
        tl
    }

    #[test]
    fn new_rejects_bad_fps_and_size() {
        assert!(Timeline::new(0, 1920, 1080).is_err());
        assert!(Timeline::new(30, 0, 1080).is_err());
    }

    #[test]
    fn add_clip_rejects_overlap_and_duplicate_id() {
        let mut tl = two_clip();
        assert!(tl
            .add_clip(0, Clip::new("c", "c.mp4", 3000, 1000).unwrap())
            .is_err());
        assert!(tl
            .add_clip(0, Clip::new("a", "a.mp4", 8000, 1000).unwrap())
            .is_err());
        assert!(tl
            .add_clip(9, Clip::new("c", "c.mp4", 8000, 1000).unwrap())
            .is_err());
    }

    #[test]
    fn duration_is_max_clip_end() {
        assert_eq!(two_clip().duration_ms(), 8000);
        assert_eq!(Timeline::new(30, 1920, 1080).unwrap().duration_ms(), 0);
    }

    #[test]
    fn blade_splits_source_window() {
        let mut tl = two_clip();
        let (first, second) = tl.blade(0, "a", 1500).unwrap();
        assert_eq!(first, "a");
        assert_eq!(second, "a-b");
        let t = &tl.tracks[0];
        assert_eq!(t.clips[0].duration_ms, 1500);
        assert_eq!(t.clips[1].start_ms, 1500);
        assert_eq!(t.clips[1].duration_ms, 2500);
        assert_eq!(t.clips[1].source_in_ms, 1500);
        assert_eq!(tl.duration_ms(), 8000);
    }

    #[test]
    fn blade_outside_clip_is_input_error() {
        let mut tl = two_clip();
        assert!(tl.blade(0, "a", 0).is_err());
        assert!(tl.blade(0, "a", 4000).is_err());
        assert!(tl.blade(0, "nope", 1500).is_err());
    }

    #[test]
    fn ripple_delete_closes_gap() {
        let mut tl = two_clip();
        let removed = tl.ripple_delete(0, "a").unwrap();
        assert_eq!(removed, 4000);
        assert_eq!(tl.tracks[0].clips[0].id, "b");
        assert_eq!(tl.tracks[0].clips[0].start_ms, 0);
        assert_eq!(tl.duration_ms(), 4000);
    }

    #[test]
    fn trim_shrinks_head_and_advances_source() {
        let mut tl = two_clip();
        tl.trim(0, "a", 1000, 2000).unwrap();
        let c = &tl.tracks[0].clips[0];
        assert_eq!(c.start_ms, 1000);
        assert_eq!(c.duration_ms, 2000);
        assert_eq!(c.source_in_ms, 1000);
        assert!(tl.trim(0, "a", 500, 2000).is_err());
        assert!(tl.trim(0, "a", 1000, 0).is_err());
    }

    #[test]
    fn slip_moves_source_window_only() {
        let mut tl = two_clip();
        tl.slip(0, "a", 500).unwrap();
        assert_eq!(tl.tracks[0].clips[0].source_in_ms, 500);
        assert_eq!(tl.tracks[0].clips[0].start_ms, 0);
        assert!(tl.slip(0, "a", -600).is_err());
    }

    #[test]
    fn slide_fits_gap_and_refuses_overlap() {
        let mut tl = Timeline::new(30, 1920, 1080).unwrap();
        let v = tl.add_track(TrackKind::Video, "V1");
        tl.add_clip(v, Clip::new("a", "a.mp4", 0, 2000).unwrap())
            .unwrap();
        tl.add_clip(v, Clip::new("b", "b.mp4", 5000, 2000).unwrap())
            .unwrap();
        tl.slide(0, "a", 1000).unwrap();
        assert_eq!(tl.tracks[0].clips[0].start_ms, 1000);
        assert!(tl.slide(0, "a", 2500).is_err());
        assert!(tl.slide(0, "a", -1500).is_err());
    }

    #[test]
    fn roll_moves_shared_edge() {
        let mut tl = two_clip();
        tl.roll(0, "a", 500).unwrap();
        assert_eq!(tl.tracks[0].clips[0].duration_ms, 4500);
        assert_eq!(tl.tracks[0].clips[1].start_ms, 4500);
        assert_eq!(tl.tracks[0].clips[1].duration_ms, 3500);
        assert_eq!(tl.tracks[0].clips[1].source_in_ms, 500);
        assert_eq!(tl.duration_ms(), 8000);
        assert!(tl.roll(0, "a", 4000).is_err());
        assert!(tl.roll(0, "b", 100).is_err());
    }

    #[test]
    fn undo_restores_previous_state() {
        let mut tl = two_clip();
        tl.blade(0, "a", 1500).unwrap();
        assert_eq!(tl.tracks[0].clips.len(), 3);
        let undone = tl.undo().unwrap();
        assert!(matches!(undone, EditCommand::Blade { .. }));
        assert_eq!(tl.tracks[0].clips.len(), 2);
        assert_eq!(tl.tracks[0].clips[0].duration_ms, 4000);
        assert!(tl.undo().is_some()); // add_clip b
        assert!(tl.undo().is_some()); // add_clip a
        assert!(tl.undo().is_none());
    }

    #[test]
    fn speed_and_multicam_refused() {
        let tl = two_clip();
        assert!(matches!(
            tl.set_speed("a", 2.0),
            Err(DriverError::Unsupported(_))
        ));
        assert!(matches!(tl.multicam(), Err(DriverError::Unsupported(_))));
    }

    #[test]
    fn compound_clip_needs_nonempty_nested() {
        let tl = two_clip();
        let empty = Timeline::new(30, 1920, 1080).unwrap();
        assert!(tl.compound_clip(&empty, "c").is_err());
        let c = tl.compound_clip(&tl, "c").unwrap();
        assert_eq!(c.duration_ms, 8000);
        assert_eq!(c.source, "compound:c");
    }
}
