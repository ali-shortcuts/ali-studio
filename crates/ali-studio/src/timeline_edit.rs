//! Timeline edit operations: trim / split / delete (lane A2 prototype).
//!
//! COPY-PASTE NOTE: this file is written to drop into the core crate as
//! `crates/ali-studio/src/timeline_edit.rs` (+ `pub mod timeline_edit;`
//! in lib.rs). The only change needed is the import line below:
//! `use crate::{...}` becomes `use crate::{...}`. Nothing else in
//! the file references the scratch crate.
//!
//! Model facts these functions rely on (lib.rs, Timeline v0.2):
//! - A clip's timeline position is DERIVED (sum of preceding item
//!   durations on its track, `Track::item_position_frames`), never
//!   stored. Consequence: trim and delete-ripple shift every following
//!   item automatically; there is no position field to fix up, and a
//!   trim cannot "leave a gap" unless a `Gap` item is inserted
//!   explicitly (see `DeleteMode::LeaveGap`).
//! - All math is integer frames at the timeline rate. A clip whose
//!   `source_range` rate != `timeline.fps` is refused, never silently
//!   rescaled (same honesty rule as OTIO import/export).
//! - `Clip::duration_frames()` is `source_range.duration.value`; the
//!   model does not scale by `speed`. These ops therefore work in
//!   source-frame space and copy `speed` verbatim. (Render retimes speed 0.1..=10.)
//! - Clips have no stable ID in the model, so ops address a clip by
//!   `(track_index, item_index)` — the same addressing the GUI
//!   selection already has. If stable IDs land later, only the lookup
//!   helper changes.
//!
//! All functions are pure: no I/O, no ffmpeg, no probing. Extension
//! beyond known source media is refused rather than guessed.

use crate::{Clip, Project, RationalTime, TimeRange, TimelineItem, VideoError};

/// How `delete_clip` treats the space the clip occupied.
///
/// CHOICE (documented, lane A2): both modes exist; the plain
/// `delete_clip` convenience defaults to `Ripple`.
/// - `Ripple`: following items on the track shift earlier; track (and
///   usually timeline) duration shrinks by the clip duration. This is
///   the expected behaviour for the single-track reels workflow and
///   matches silence-trim. Risk: on a multi-track project it desyncs
///   this track from the others.
/// - `LeaveGap`: the clip is replaced by a `Gap` of the same duration;
///   track duration and sync with other tracks (e.g. a music track)
///   are preserved. This is what multi-track editors call "lift".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteMode {
    Ripple,
    LeaveGap,
}

fn invalid(msg: String) -> VideoError {
    VideoError::InvalidInput(msg)
}

/// Resolve `(track, item)` to a clip, with errors that name what was
/// actually there. Returns the clip's `(start_frame, duration_frames)`.
fn clip_range(project: &Project, track: usize, item: usize) -> Result<(i64, i64), VideoError> {
    let t = project.timeline.tracks.get(track).ok_or_else(|| {
        invalid(format!(
            "track index {track} out of bounds ({} track(s))",
            project.timeline.tracks.len()
        ))
    })?;
    if t.locked {
        return Err(invalid(format!(
            "track {track} ({:?}) is locked — unlock it before editing",
            t.name
        )));
    }
    let it = t.items.get(item).ok_or_else(|| {
        invalid(format!(
            "item index {item} out of bounds on track {track} ({} item(s))",
            t.items.len()
        ))
    })?;
    match it {
        TimelineItem::Clip(c) => {
            if c.source_range.start.rate != project.timeline.fps
                || c.source_range.duration.rate != project.timeline.fps
            {
                return Err(invalid(format!(
                    "clip {:?} source_range rate {} != timeline fps {}; rescale on import, edits never rescale silently",
                    c.name, c.source_range.start.rate, project.timeline.fps
                )));
            }
            Ok((c.source_range.start.value, c.source_range.duration.value))
        }
        TimelineItem::Gap { .. } => Err(invalid(format!(
            "track {track} item {item} is a Gap, not a Clip"
        ))),
        TimelineItem::Transition(tr) => Err(invalid(format!(
            "track {track} item {item} is a Transition ({:?}), not a Clip",
            tr.kind
        ))),
    }
}

fn clip_mut(project: &mut Project, track: usize, item: usize) -> &mut Clip {
    match &mut project.timeline.tracks[track].items[item] {
        TimelineItem::Clip(c) => c,
        _ => unreachable!("clip_range validated this item is a Clip"),
    }
}

// ---- marker ripple (mixer/keyframe round) ----
// Markers are timeline-anchored. A ripple edit that shifts content
// shifts the markers sitting on that content; markers inside
// removed content are removed with it. Non-ripple edits
// (LeaveGap delete, Overwrite move, gap-leaving trim) preserve
// sync and leave markers alone, except markers inside a moved
// clip, which travel with the clip. Multi-track note: ripple on
// one track desyncs other tracks by design (see DeleteMode);
// markers follow the edited track's ripple.

/// Shift every marker at or after `from_frame` by `delta` frames.
fn shift_markers_from(project: &mut Project, from_frame: i64, delta: i64) {
    if delta == 0 {
        return;
    }
    for m in &mut project.timeline.markers {
        if m.time.value >= from_frame {
            m.time.value = (m.time.value + delta).max(0);
        }
    }
    project.timeline.markers.sort_by_key(|m| m.time.value);
}

/// Remove markers in [start, end) — content they marked is gone.
fn remove_markers_in(project: &mut Project, start: i64, end: i64) {
    project
        .timeline
        .markers
        .retain(|m| m.time.value < start || m.time.value >= end);
}

fn set_source_range(clip: &mut Clip, start: i64, duration: i64, fps: i32) -> Result<(), VideoError> {
    clip.source_range = TimeRange::new(
        RationalTime::new(start, fps)?,
        RationalTime::new(duration, fps)?,
    )?;
    Ok(())
}

/// Split the clip at `(track, item)` into two adjacent clips.
///
/// `at_frames` is the offset from the clip's start, in frames, and must
/// satisfy `0 < at_frames < duration`. The left half keeps
/// `[start, start+at)`, the right half `[start+at, start+duration)`;
/// total track duration is preserved exactly (integer frames, no
/// rounding). Both halves keep name/source/available_range/speed/
/// enabled/effects/metadata verbatim (editor convention: a split does
/// not rename). A neighbouring `Transition` stays attached to the outer
/// edge it already touched. Returns the item index of the right half.
pub fn split_clip(
    project: &mut Project,
    track: usize,
    item: usize,
    at_frames: i64,
) -> Result<usize, VideoError> {
    let (start, duration) = clip_range(project, track, item)?;
    if at_frames <= 0 || at_frames >= duration {
        return Err(invalid(format!(
            "split offset {at_frames} must be inside the clip (0 < offset < {duration} frames)"
        )));
    }
    let fps = project.timeline.fps;
    let mut right = clip_mut(project, track, item).clone();
    set_source_range(&mut right, start + at_frames, duration - at_frames, fps)?;
    let left = clip_mut(project, track, item);
    set_source_range(left, start, at_frames, fps)?;
    project.timeline.tracks[track]
        .items
        .insert(item + 1, TimelineItem::Clip(right));
    Ok(item + 1)
}

/// Trim the clip at `(track, item)` by moving its head and/or tail.
///
/// `head_frames > 0` cuts frames off the head (source start moves
/// later); `head_frames < 0` extends the head earlier into the source.
/// `tail_frames > 0` cuts frames off the tail; `tail_frames < 0`
/// extends the tail later into the source. The resulting duration must
/// stay >= 1 frame.
///
/// Extension bounds (refused, never guessed):
/// - head extension cannot go before source frame 0, nor before
///   `available_range.start` when known;
/// - tail extension requires a known `available_range` (probe first —
///   `available_range: None` means the source length is unknown) and
///   cannot pass `available_range` end.
///
/// Because position is derived, a shrinking trim ripples following
/// items earlier automatically; the track duration changes by exactly
/// `-(head_frames + tail_frames)`.
pub fn trim_clip(
    project: &mut Project,
    track: usize,
    item: usize,
    head_frames: i64,
    tail_frames: i64,
) -> Result<(), VideoError> {
    trim_clip_inner(project, track, item, head_frames, tail_frames, true)
}

/// `shift_markers=false` is for gap-leaving trim, where following
/// content keeps its position and markers must not move.
fn trim_clip_inner(
    project: &mut Project,
    track: usize,
    item: usize,
    head_frames: i64,
    tail_frames: i64,
    shift_markers: bool,
) -> Result<(), VideoError> {
    let (start, duration) = clip_range(project, track, item)?;
    let fps = project.timeline.fps;
    let available = clip_mut(project, track, item).available_range;
    // Marker-ripple geometry, captured before the edit.
    let pos = project.timeline.tracks[track].item_position_frames(item);
    let eff_dur = project.timeline.tracks[track].items[item].duration_frames();
    let speed = match &project.timeline.tracks[track].items[item] {
        TimelineItem::Clip(c) if c.speed.is_finite() && c.speed > 0.0 => c.speed,
        _ => 1.0,
    };
    let head_eff = (head_frames as f64 / speed).round() as i64;
    let tail_eff = (tail_frames as f64 / speed).round() as i64;

    let new_start = start + head_frames;
    let new_duration = duration - head_frames - tail_frames;
    if new_duration < 1 {
        return Err(invalid(format!(
            "trim head={head_frames} tail={tail_frames} would leave duration {new_duration} frames (minimum 1)"
        )));
    }
    if head_frames < 0 {
        let floor = available.map(|a| a.start.value).unwrap_or(0).max(0);
        if new_start < floor {
            return Err(invalid(format!(
                "head extension to source frame {new_start} is before available start {floor}"
            )));
        }
    }
    if tail_frames < 0 {
        let new_end = new_start + new_duration;
        match available {
            None => {
                return Err(invalid(
                    "tail extension refused: available_range is unknown (probe the source first); source length is never guessed"
                        .to_string(),
                ));
            }
            Some(a) if new_end > a.end().value => {
                return Err(invalid(format!(
                    "tail extension to source frame {new_end} passes available end {}",
                    a.end().value
                )));
            }
            Some(_) => {}
        }
    }
    let clip = clip_mut(project, track, item);
    set_source_range(clip, new_start, new_duration, fps)?;
    if shift_markers {
        // Head first, then tail in post-head coordinates.
        if head_eff > 0 {
            remove_markers_in(project, pos, pos + head_eff);
            shift_markers_from(project, pos + head_eff, -head_eff);
        } else if head_eff < 0 {
            shift_markers_from(project, pos, -head_eff);
        }
        let end = pos + eff_dur - head_eff;
        if tail_eff > 0 {
            remove_markers_in(project, end - tail_eff, end);
            shift_markers_from(project, end, -tail_eff);
        } else if tail_eff < 0 {
            shift_markers_from(project, end, -tail_eff);
        }
    }
    Ok(())
}

/// Delete the clip at `(track, item)`; see `DeleteMode` for the
/// ripple vs leave-gap choice. Returns the removed duration in frames.
///
/// Transition cleanup: a `Transition` immediately before or after the
/// deleted clip referenced that clip, so it is removed too (an orphaned
/// transition at a track edge or next to a gap would be refused or
/// misrendered later). In `LeaveGap` mode the replacement gap is
/// coalesced with an adjacent `Gap` item if one exists, so repeated
/// lifts do not accumulate gap fragments.
pub fn delete_clip_mode(
    project: &mut Project,
    track: usize,
    item: usize,
    mode: DeleteMode,
) -> Result<i64, VideoError> {
    let (_, duration) = clip_range(project, track, item)?;
    let fps = project.timeline.fps;
    // Marker ripple geometry (effective frames on the timeline).
    let pos = project.timeline.tracks[track].item_position_frames(item);
    let eff_dur = project.timeline.tracks[track].items[item].duration_frames();
    if mode == DeleteMode::Ripple {
        remove_markers_in(project, pos, pos + eff_dur);
        shift_markers_from(project, pos + eff_dur, -eff_dur);
    }
    let items = &mut project.timeline.tracks[track].items;

    // Remove an orphaned transition after, then before (order keeps
    // indices valid), remembering where the clip sat.
    let mut at = item;
    if matches!(items.get(at + 1), Some(TimelineItem::Transition(_))) {
        items.remove(at + 1);
    }
    if at > 0 && matches!(items.get(at - 1), Some(TimelineItem::Transition(_))) {
        items.remove(at - 1);
        at -= 1;
    }
    items.remove(at);

    if mode == DeleteMode::LeaveGap {
        // Coalesce with a neighbouring gap if present.
        let mut total = duration;
        if matches!(items.get(at), Some(TimelineItem::Gap { .. })) {
            if let TimelineItem::Gap { duration: d } = items.remove(at) {
                total += d.value;
            }
        }
        if at > 0 {
            if let Some(TimelineItem::Gap { duration: d }) = items.get_mut(at - 1) {
                d.value += total;
                return Ok(duration);
            }
        }
        items.insert(
            at,
            TimelineItem::Gap {
                duration: RationalTime::new(total, fps)?,
            },
        );
    }
    Ok(duration)
}

/// Delete with the default mode (`Ripple` — see `DeleteMode` docs for
/// when to prefer `LeaveGap`).
pub fn delete_clip(project: &mut Project, track: usize, item: usize) -> Result<i64, VideoError> {
    delete_clip_mode(project, track, item, DeleteMode::Ripple)
}


// ---- timeline-ux round: move / snap / multi-select / groups / sequences ----

/// How `move_clip` lands a clip at its target frame.
///
/// Position is derived in this model (see module docs), so a move is
/// extract + insert, with two honest landing semantics:
/// - `Insert` (the GUI "ripple" toggle ON): the clip is removed
///   rippling its old track, then inserted at the target frame,
///   splitting a clip/gap that straddles the target and shifting
///   everything after it later. Track duration is preserved when
///   moving within one track.
/// - `Overwrite` (ripple OFF): the old spot becomes a `Gap` (sync
///   preserved) and the clip may only land in free space — inside a
///   gap at least as long as the clip, or past the track end (a gap
///   is added to reach the target). Landing on existing clips is
///   refused, never silently overwritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveMode {
    Insert,
    Overwrite,
}

/// Frames a drag can snap to: 0, the playhead, every marker, and
/// every item edge on every track. Sorted, deduplicated.
pub fn snap_points(project: &Project, playhead_frame: i64) -> Vec<i64> {
    let mut pts = vec![0, playhead_frame.max(0)];
    for m in &project.timeline.markers {
        pts.push(m.time.value.max(0));
    }
    for track in &project.timeline.tracks {
        let mut pos = 0i64;
        for item in &track.items {
            pts.push(pos);
            pos += item.duration_frames();
            pts.push(pos);
        }
    }
    pts.sort_unstable();
    pts.dedup();
    pts
}

/// Snap `candidate` to the nearest point within `threshold` frames
/// (inclusive); otherwise return it unchanged. Ties go to the
/// earlier point.
pub fn snap_frame(candidate: i64, points: &[i64], threshold: i64) -> i64 {
    let mut best: Option<(i64, i64)> = None; // (distance, point)
    for &p in points {
        let d = (p - candidate).abs();
        if d <= threshold && best.map(|(bd, _)| d < bd).unwrap_or(true) {
            best = Some((d, p));
        }
    }
    best.map(|(_, p)| p).unwrap_or(candidate)
}

/// Extract the clip at `(track, item)`, removing orphaned neighbouring
/// transitions. `leave_gap` replaces it with a same-duration `Gap`
/// (coalesced); otherwise the track ripples closed.
fn extract_clip(
    project: &mut Project,
    track: usize,
    item: usize,
    leave_gap: bool,
) -> Result<Clip, VideoError> {
    let (_, duration) = clip_range(project, track, item)?;
    let fps = project.timeline.fps;
    let items = &mut project.timeline.tracks[track].items;
    let clip = match items[item].clone() {
        TimelineItem::Clip(c) => c,
        _ => unreachable!("clip_range validated this item is a Clip"),
    };
    let mut at = item;
    if matches!(items.get(at + 1), Some(TimelineItem::Transition(_))) {
        items.remove(at + 1);
    }
    if at > 0 && matches!(items.get(at - 1), Some(TimelineItem::Transition(_))) {
        items.remove(at - 1);
        at -= 1;
    }
    items.remove(at);
    if leave_gap {
        let mut total = duration;
        if matches!(items.get(at), Some(TimelineItem::Gap { .. })) {
            if let TimelineItem::Gap { duration: d } = items.remove(at) {
                total += d.value;
            }
        }
        if at > 0 {
            if let Some(TimelineItem::Gap { duration: d }) = items.get_mut(at - 1) {
                d.value += total;
                return Ok(clip);
            }
        }
        items.insert(
            at,
            TimelineItem::Gap { duration: RationalTime::new(total, fps)? },
        );
    }
    Ok(clip)
}

/// Insert `clip` into `track` at `target_frame` (Insert semantics):
/// splits a straddling clip/gap, appends with a leading gap past the
/// end. Returns the new item index.
fn insert_clip_at(
    project: &mut Project,
    track: usize,
    clip: Clip,
    target_frame: i64,
) -> Result<usize, VideoError> {
    let fps = project.timeline.fps;
    let dur = clip.duration_frames();
    let mut pos = 0i64;
    let mut idx = 0usize;
    loop {
        let items_len = project.timeline.tracks[track].items.len();
        if idx >= items_len {
            // Past the end: pad with a gap so the clip starts exactly
            // at the target frame.
            if target_frame > pos {
                project.timeline.tracks[track].items.push(TimelineItem::Gap {
                    duration: RationalTime::new(target_frame - pos, fps)?,
                });
                idx += 1;
            }
            project.timeline.tracks[track]
                .items
                .insert(idx, TimelineItem::Clip(clip));
            return Ok(idx);
        }
        let (item_dur, is_transition) = {
            let it = &project.timeline.tracks[track].items[idx];
            (it.duration_frames(), matches!(it, TimelineItem::Transition(_)))
        };
        if target_frame <= pos {
            // Land before this item; a transition stays attached to
            // the clip it preceded, so insert before it too.
            project.timeline.tracks[track]
                .items
                .insert(idx, TimelineItem::Clip(clip));
            return Ok(idx);
        }
        if target_frame < pos + item_dur {
            // Straddles this item: split it, insert between halves.
            let off = target_frame - pos;
            match project.timeline.tracks[track].items[idx].clone() {
                TimelineItem::Gap { duration: g } => {
                    let items = &mut project.timeline.tracks[track].items;
                    items[idx] = TimelineItem::Gap {
                        duration: RationalTime::new(off, fps)?,
                    };
                    items.insert(idx + 1, TimelineItem::Clip(clip));
                    items.insert(
                        idx + 2,
                        TimelineItem::Gap {
                            duration: RationalTime::new(g.value - off, fps)?,
                        },
                    );
                    return Ok(idx + 1);
                }
                TimelineItem::Clip(c) => {
                    // split_clip works in source frames.
                    let src_off = (off as f64 * c.speed).round() as i64;
                    split_clip(project, track, idx, src_off)?;
                    project.timeline.tracks[track]
                        .items
                        .insert(idx + 1, TimelineItem::Clip(clip));
                    return Ok(idx + 1);
                }
                TimelineItem::Transition(_) => unreachable!("transitions have 0 duration"),
            }
        }
        let _ = (dur, is_transition);
        pos += item_dur;
        idx += 1;
    }
}

/// Land `clip` in free space at `target_frame` (Overwrite semantics):
/// carve it out of a covering gap, or append past the end with a
/// padding gap. Refuses when the span overlaps existing items.
fn overwrite_clip_at(
    project: &mut Project,
    track: usize,
    clip: Clip,
    target_frame: i64,
) -> Result<usize, VideoError> {
    let fps = project.timeline.fps;
    let dur = clip.duration_frames();
    let end = target_frame + dur;
    let mut pos = 0i64;
    let mut idx = 0usize;
    loop {
        let items_len = project.timeline.tracks[track].items.len();
        if idx >= items_len {
            if target_frame > pos {
                project.timeline.tracks[track].items.push(TimelineItem::Gap {
                    duration: RationalTime::new(target_frame - pos, fps)?,
                });
                idx += 1;
            }
            project.timeline.tracks[track]
                .items
                .insert(idx, TimelineItem::Clip(clip));
            return Ok(idx);
        }
        let item = project.timeline.tracks[track].items[idx].clone();
        let item_dur = item.duration_frames();
        if pos + item_dur <= target_frame {
            pos += item_dur;
            idx += 1;
            continue;
        }
        match item {
            TimelineItem::Gap { duration: g } if pos <= target_frame && end <= pos + g.value => {
                let items = &mut project.timeline.tracks[track].items;
                let left = target_frame - pos;
                let right = pos + g.value - end;
                items.remove(idx);
                let mut at = idx;
                if left > 0 {
                    items.insert(at, TimelineItem::Gap {
                        duration: RationalTime::new(left, fps)?,
                    });
                    at += 1;
                }
                items.insert(at, TimelineItem::Clip(clip));
                if right > 0 {
                    items.insert(at + 1, TimelineItem::Gap {
                        duration: RationalTime::new(right, fps)?,
                    });
                }
                return Ok(at);
            }
            _ => {
                return Err(invalid(format!(
                    "overwrite move to frame {target_frame} overlaps existing item at frame {pos} on track {track}; use Insert (ripple) or land in a gap"
                )));
            }
        }
    }
}

/// Move the clip at `(from_track, item)` so it starts at
/// `target_frame` on `to_track`. See `MoveMode`. Atomic: on refusal
/// the project is unchanged. Returns the new `(track, item)`.
/// Track kinds must match (a video clip never lands on an audio
/// track); locked source/destination tracks refuse.
pub fn move_clip(
    project: &mut Project,
    from_track: usize,
    item: usize,
    to_track: usize,
    target_frame: i64,
    mode: MoveMode,
) -> Result<(usize, usize), VideoError> {
    if target_frame < 0 {
        return Err(invalid(format!("move target frame {target_frame} is negative")));
    }
    let _ = clip_range(project, from_track, item)?;
    let dest = project.timeline.tracks.get(to_track).ok_or_else(|| {
        invalid(format!(
            "destination track {to_track} out of bounds ({} track(s))",
            project.timeline.tracks.len()
        ))
    })?;
    if dest.locked {
        return Err(invalid(format!(
            "destination track {to_track} ({:?}) is locked — unlock it before editing",
            dest.name
        )));
    }
    if dest.kind != project.timeline.tracks[from_track].kind {
        return Err(invalid(format!(
            "cannot move a {:?} clip onto {:?} track {to_track}",
            project.timeline.tracks[from_track].kind, dest.kind
        )));
    }
    // No-op: dropping a clip back onto its own start.
    let own_start = project.timeline.tracks[from_track].item_position_frames(item);
    let own_dur = project.timeline.tracks[from_track].items[item].duration_frames();
    if from_track == to_track && target_frame == own_start {
        return Ok((from_track, item));
    }
    let backup = project.clone();
    let result = (|| {
        let clip = extract_clip(project, from_track, item, mode == MoveMode::Overwrite)?;
        // Insert mode on the same track: extraction rippled the
        // track closed, so a target after the old position shifts
        // earlier by the clip duration to land where the user
        // dropped it in the pre-move layout.
        let mut target = target_frame;
        if mode == MoveMode::Insert && from_track == to_track && target_frame > own_start {
            target = (target_frame - own_dur).max(0);
        }
        let idx = match mode {
            MoveMode::Insert => insert_clip_at(project, to_track, clip, target)?,
            MoveMode::Overwrite => overwrite_clip_at(project, to_track, clip, target)?,
        };
        Ok((to_track, idx))
    })();
    if result.is_err() {
        *project = backup;
    } else {
        // Markers: those inside the moved clip travel with it.
        // Same-track Insert also ripples markers on the content
        // the extraction/insertion shifted (delete+insert
        // transform). Overwrite and cross-track moves preserve
        // other content's position, so only in-clip markers move.
        let target_adj = if mode == MoveMode::Insert
            && from_track == to_track
            && target_frame > own_start
        {
            (target_frame - own_dur).max(0)
        } else {
            target_frame
        };
        // Final clip start: same-track Insert lands at the
        // extraction-adjusted target; other modes at target_frame.
        let final_start = if mode == MoveMode::Insert && from_track == to_track {
            target_adj
        } else {
            target_frame
        };
        for m in &mut project.timeline.markers {
            let v = m.time.value;
            if v >= own_start && v < own_start + own_dur {
                m.time.value = (v + final_start - own_start).max(0);
            } else if mode == MoveMode::Insert && from_track == to_track {
                let mut nv = v;
                if nv >= own_start + own_dur {
                    nv -= own_dur;
                }
                if nv >= target_adj {
                    nv += own_dur;
                }
                m.time.value = nv.max(0);
            }
        }
        project.timeline.markers.sort_by_key(|m| m.time.value);
    }
    result
}

/// Delete several clips at once (multi-select). Atomic; locked
/// tracks refuse. Returns total removed frames.
pub fn delete_clips(
    project: &mut Project,
    selection: &[(usize, usize)],
    mode: DeleteMode,
) -> Result<i64, VideoError> {
    if selection.is_empty() {
        return Err(invalid("delete: empty selection".to_string()));
    }
    let mut sorted: Vec<(usize, usize)> = selection.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    for &(t, i) in &sorted {
        let _ = clip_range(project, t, i)?;
    }
    let backup = project.clone();
    let mut total = 0i64;
    // Descending item order per track keeps indices valid.
    for &(t, i) in sorted.iter().rev() {
        match delete_clip_mode(project, t, i, mode) {
            Ok(d) => total += d,
            Err(e) => {
                *project = backup;
                return Err(e);
            }
        }
    }
    Ok(total)
}

/// Move several clips by the same frame delta (group / multi-select
/// drag), each on its own track. Atomic. Positions are captured
/// first; clips are moved in an order that avoids self-collision
/// (descending start for positive delta, ascending for negative).
/// Returns the new positions in selection order (best-effort item
/// indices when several selected clips share a track).
pub fn move_clips(
    project: &mut Project,
    selection: &[(usize, usize)],
    delta_frames: i64,
    mode: MoveMode,
) -> Result<Vec<(usize, usize)>, VideoError> {
    if selection.is_empty() {
        return Err(invalid("move: empty selection".to_string()));
    }
    if delta_frames == 0 {
        return Ok(selection.to_vec());
    }
    let mut starts: Vec<(usize, usize, i64)> = Vec::new();
    for &(t, i) in selection {
        let _ = clip_range(project, t, i)?;
        starts.push((t, i, project.timeline.tracks[t].item_position_frames(i)));
    }
    if starts.iter().any(|&(_, _, s)| s + delta_frames < 0) {
        return Err(invalid(format!(
            "group move by {delta_frames} frames would start before frame 0"
        )));
    }
    // Track clip identity by (track, start, name, duration) so item
    // indices can be re-found after earlier moves shift them.
    let mut work: Vec<(usize, usize, i64, String, i64)> = starts
        .iter()
        .map(|&(t, i, s)| {
            let c = match &project.timeline.tracks[t].items[i] {
                TimelineItem::Clip(c) => c,
                _ => unreachable!(),
            };
            (t, i, s, c.name.clone(), c.duration_frames())
        })
        .collect();
    work.sort_by_key(|w| if delta_frames > 0 { -w.2 } else { w.2 });
    let backup = project.clone();
    let mut results: Vec<(usize, usize)> = vec![(0, 0); selection.len()];
    for (t, _i, start, name, dur) in work {
        // Re-find the clip at its captured start on its track.
        let mut pos = 0i64;
        let mut found = None;
        for (idx, item) in project.timeline.tracks[t].items.iter().enumerate() {
            if pos == start {
                if let TimelineItem::Clip(c) = item {
                    if c.name == name && c.duration_frames() == dur {
                        found = Some(idx);
                        break;
                    }
                }
            }
            pos += item.duration_frames();
        }
        let Some(idx) = found else {
            *project = backup;
            return Err(invalid(format!(
                "group move lost clip {name:?} at frame {start} on track {t}; nothing moved"
            )));
        };
        match move_clip(project, t, idx, t, start + delta_frames, mode) {
            Ok(new_pos) => {
                if let Some(slot) = selection
                    .iter()
                    .position(|&s| s == (t, _i))
                {
                    results[slot] = new_pos;
                }
            }
            Err(e) => {
                *project = backup;
                return Err(e);
            }
        }
    }
    Ok(results)
}

/// Assign a group name to every selected clip (GUI group button).
pub fn group_clips(
    project: &mut Project,
    selection: &[(usize, usize)],
    name: &str,
) -> Result<(), VideoError> {
    if selection.len() < 2 {
        return Err(invalid("group needs at least 2 clips".to_string()));
    }
    if name.trim().is_empty() {
        return Err(invalid("group name is empty".to_string()));
    }
    for &(t, i) in selection {
        let _ = clip_range(project, t, i)?;
    }
    for &(t, i) in selection {
        clip_mut(project, t, i).group = Some(name.to_string());
    }
    Ok(())
}

/// Remove grouping from every selected clip.
pub fn ungroup_clips(
    project: &mut Project,
    selection: &[(usize, usize)],
) -> Result<(), VideoError> {
    for &(t, i) in selection {
        let _ = clip_range(project, t, i)?;
    }
    for &(t, i) in selection {
        clip_mut(project, t, i).group = None;
    }
    Ok(())
}

/// All clips sharing the group of the clip at `(track, item)`
/// (including itself); just itself when ungrouped.
pub fn group_members(project: &Project, track: usize, item: usize) -> Vec<(usize, usize)> {
    let group = match project
        .timeline
        .tracks
        .get(track)
        .and_then(|t| t.items.get(item))
    {
        Some(TimelineItem::Clip(c)) => c.group.clone(),
        _ => None,
    };
    let Some(group) = group else {
        return vec![(track, item)];
    };
    let mut out = Vec::new();
    for (t, track_) in project.timeline.tracks.iter().enumerate() {
        for (i, it) in track_.items.iter().enumerate() {
            if let TimelineItem::Clip(c) = it {
                if c.group.as_deref() == Some(group.as_str()) {
                    out.push((t, i));
                }
            }
        }
    }
    out
}

/// One level of sequence editing: the sequence being edited and the
/// parent timeline it was opened from. While a session is active,
/// `project.timeline` IS the sequence timeline (swap model), so all
/// existing edit ops work unchanged; `project_snapshot` reconstructs
/// the true main project for save/render.
#[derive(Debug, Clone)]
pub struct SequenceSession {
    pub name: String,
    pub parent: crate::Timeline,
}

/// Open sequence `name` for editing (swap model, see above).
pub fn enter_sequence(
    project: &mut Project,
    name: &str,
) -> Result<SequenceSession, VideoError> {
    let seq = project.sequences.remove(name).ok_or_else(|| {
        invalid(format!(
            "no sequence named {name:?} (have: {})",
            project.sequences.keys().cloned().collect::<Vec<_>>().join(", ")
        ))
    })?;
    let parent = std::mem::replace(&mut project.timeline, seq);
    Ok(SequenceSession { name: name.to_string(), parent })
}

/// Close the innermost sequence session, restoring the parent
/// timeline and storing the edited sequence back.
pub fn exit_sequence(project: &mut Project, session: SequenceSession) {
    let edited = std::mem::replace(&mut project.timeline, session.parent);
    project.sequences.insert(session.name, edited);
}

/// The true main project while sequence sessions are open (for
/// save/autosave/render): folds the stack back innermost-first.
pub fn project_snapshot(project: &Project, stack: &[SequenceSession]) -> Project {
    let mut snap = project.clone();
    for session in stack.iter().rev() {
        let current = std::mem::replace(&mut snap.timeline, session.parent.clone());
        snap.sequences.insert(session.name.clone(), current);
    }
    snap
}


/// Trim with ripple choice (timeline-ux drag edges). Ripple ON is
/// plain `trim_clip` (following items shift). Ripple OFF: shrinking
/// leaves a gap where the trimmed frames were (head shrink -> gap
/// before, tail shrink -> gap after, coalesced with neighbours), so
/// every other clip keeps its position/sync. Extending (negative
/// head/tail) always ripples — there is no free space to grow into
/// in this derived-position model, and that is stated, not faked.
pub fn trim_clip_mode(
    project: &mut Project,
    track: usize,
    item: usize,
    head_frames: i64,
    tail_frames: i64,
    ripple: bool,
) -> Result<(), VideoError> {
    if ripple || head_frames < 0 || tail_frames < 0 {
        return trim_clip(project, track, item, head_frames, tail_frames);
    }
    // Gap sizes are effective frames; head/tail are source frames.
    let speed = match project.timeline.tracks[track].items.get(item) {
        Some(TimelineItem::Clip(c)) if c.speed.is_finite() && c.speed > 0.0 => c.speed,
        _ => 1.0,
    };
    let head_gap = (head_frames as f64 / speed).round() as i64;
    let tail_gap = (tail_frames as f64 / speed).round() as i64;
    let backup = project.clone();
    let result = (|| {
        // Gap-leaving: positions are restored by the gaps below,
        // so markers must not ripple.
        trim_clip_inner(project, track, item, head_frames, tail_frames, false)?;
        let fps = project.timeline.fps;
        let items = &mut project.timeline.tracks[track].items;
        if tail_frames > 0 {
            // Gap after the clip (coalesce with following gap).
            if matches!(items.get(item + 1), Some(TimelineItem::Gap { .. })) {
                if let TimelineItem::Gap { duration: d } = &mut items[item + 1] {
                    d.value += tail_gap;
                }
            } else {
                items.insert(item + 1, TimelineItem::Gap {
                    duration: RationalTime::new(tail_gap, fps)?,
                });
            }
        }
        if head_frames > 0 {
            if item > 0 && matches!(items.get(item - 1), Some(TimelineItem::Gap { .. })) {
                if let TimelineItem::Gap { duration: d } = &mut items[item - 1] {
                    d.value += head_gap;
                }
            } else {
                items.insert(item, TimelineItem::Gap {
                    duration: RationalTime::new(head_gap, fps)?,
                });
            }
        }
        Ok(())
    })();
    if result.is_err() {
        *project = backup;
    }
    result
}

/// Roll edit: move the edit point between clip `(track, item)` and
/// the next clip on the same track by `delta_frames` (effective
/// timeline frames). Positive delta: left clip grows, right clip
/// head is cut. Negative: left tail cut, right head extends.
/// Total track duration and every other clip position are
/// unchanged; markers do not move. A Transition between the clips
/// is skipped over (its offsets are untouched). Both clips must
/// share speed (source-frame conversion would otherwise drift the
/// edit point) and stay >= 1 frame; extensions obey the same
/// available_range bounds as trim. Atomic on refusal.
pub fn roll_trim(
    project: &mut Project,
    track: usize,
    item: usize,
    delta_frames: i64,
) -> Result<(), VideoError> {
    if delta_frames == 0 {
        return Ok(());
    }
    let _ = clip_range(project, track, item)?;
    // Next clip after `item`, skipping at most one transition.
    let items = &project.timeline.tracks[track].items;
    let mut next = item + 1;
    if matches!(items.get(next), Some(TimelineItem::Transition(_))) {
        next += 1;
    }
    match items.get(next) {
        Some(TimelineItem::Clip(_)) => {}
        _ => {
            return Err(invalid(format!(
                "roll: clip at track {track} item {item} has no following clip to roll against"
            )))
        }
    }
    let _ = clip_range(project, track, next)?;
    let (left_speed, right_speed) = match (
        &project.timeline.tracks[track].items[item],
        &project.timeline.tracks[track].items[next],
    ) {
        (TimelineItem::Clip(a), TimelineItem::Clip(b)) => (a.speed, b.speed),
        _ => unreachable!(),
    };
    if (left_speed - right_speed).abs() > 1e-9 {
        return Err(invalid(format!(
            "roll: neighbouring clips have different speeds ({left_speed} vs {right_speed}); roll would drift the edit point"
        )));
    }
    let speed = if left_speed.is_finite() && left_speed > 0.0 {
        left_speed
    } else {
        1.0
    };
    let src_delta = (delta_frames as f64 * speed).round() as i64;
    if src_delta == 0 {
        return Err(invalid(format!(
            "roll delta {delta_frames} frames rounds to 0 source frames at speed {speed}"
        )));
    }
    let backup = project.clone();
    // Left tail: tail_frames = -src_delta (extend when positive).
    // Right head: head_frames = src_delta (cut when positive).
    // trim_clip_inner without marker shift: positions don't move.
    let result = trim_clip_inner(project, track, item, 0, -src_delta, false)
        .and_then(|_| trim_clip_inner(project, track, next, src_delta, 0, false));
    if result.is_err() {
        *project = backup;
    }
    result
}

/// Slip edit: shift the clip's source window by `delta_frames`
/// (source frames) without changing its timeline position or
/// duration. Positive slips later into the source. Bounds: never
/// before available start / frame 0; slipping later requires a
/// known available_range (source length is never guessed).
/// Markers do not move.
pub fn slip_clip(
    project: &mut Project,
    track: usize,
    item: usize,
    delta_frames: i64,
) -> Result<(), VideoError> {
    if delta_frames == 0 {
        return Ok(());
    }
    let (start, duration) = clip_range(project, track, item)?;
    let fps = project.timeline.fps;
    let available = clip_mut(project, track, item).available_range;
    let new_start = start + delta_frames;
    let floor = available.map(|a| a.start.value).unwrap_or(0).max(0);
    if new_start < floor {
        return Err(invalid(format!(
            "slip to source frame {new_start} is before available start {floor}"
        )));
    }
    if delta_frames > 0 {
        match available {
            None => {
                return Err(invalid(
                    "slip later refused: available_range is unknown (probe the source first); source length is never guessed"
                        .to_string(),
                ))
            }
            Some(a) if new_start + duration > a.end().value => {
                return Err(invalid(format!(
                    "slip to source [{new_start}, {}) passes available end {}",
                    new_start + duration,
                    a.end().value
                )))
            }
            Some(_) => {}
        }
    }
    let clip = clip_mut(project, track, item);
    set_source_range(clip, new_start, duration, fps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Timeline, Track, TrackKind, Transition};
    use std::path::PathBuf;

    const FPS: i32 = 30;

    fn clip(name: &str, start: i64, duration: i64, available: Option<(i64, i64)>) -> Clip {
        Clip {
            name: name.to_string(),
            source: PathBuf::from(format!("{name}.mp4")),
            source_range: TimeRange::new(
                RationalTime::new(start, FPS).unwrap(),
                RationalTime::new(duration, FPS).unwrap(),
            )
            .unwrap(),
            available_range: available.map(|(s, d)| {
                TimeRange::new(
                    RationalTime::new(s, FPS).unwrap(),
                    RationalTime::new(d, FPS).unwrap(),
                )
                .unwrap()
            }),
            speed: 1.0,
            enabled: true,
            effects: Vec::new(),
            metadata: Default::default(),
         ..Default::default() }
    }

    fn project(items: Vec<TimelineItem>) -> Project {
        Project {
            name: "test".to_string(),
            timeline: Timeline {
                fps: FPS,
                tracks: vec![Track {
                    kind: TrackKind::Video,
                    name: "V1".to_string(),
                    items,
                 ..Default::default() }],
                markers: Vec::new(),
            },
            ..Default::default()
        }
    }

    fn two_clips() -> Project {
        // A: source [30, 120) = 90f; B: source [0, 60) = 60f. Track = 150f.
        project(vec![
            TimelineItem::Clip(clip("a", 30, 90, Some((0, 300)))),
            TimelineItem::Clip(clip("b", 0, 60, Some((0, 300)))),
        ])
    }

    #[test]
    fn split_at_midpoint_preserves_total_duration() {
        let mut p = two_clips();
        let before = p.timeline.duration_frames();
        let right = split_clip(&mut p, 0, 0, 45).unwrap();
        assert_eq!(right, 1);
        assert_eq!(p.timeline.duration_frames(), before);
        assert_eq!(p.timeline.clip_count(), 3);
        // Halves are contiguous in the source: [30,75) + [75,120).
        let items = &p.timeline.tracks[0].items;
        let (l, r) = match (&items[0], &items[1]) {
            (TimelineItem::Clip(l), TimelineItem::Clip(r)) => (l, r),
            _ => panic!("expected two clips"),
        };
        assert_eq!((l.source_range.start.value, l.duration_frames()), (30, 45));
        assert_eq!((r.source_range.start.value, r.duration_frames()), (75, 45));
        assert_eq!(r.name, "a");
        // Following clip position unchanged.
        assert_eq!(p.timeline.tracks[0].item_position_frames(2), 90);
    }

    #[test]
    fn split_at_edges_and_on_non_clip_refused() {
        let mut p = two_clips();
        assert!(matches!(split_clip(&mut p, 0, 0, 0), Err(VideoError::InvalidInput(_))));
        assert!(matches!(split_clip(&mut p, 0, 0, 90), Err(VideoError::InvalidInput(_))));
        assert!(matches!(split_clip(&mut p, 0, 9, 10), Err(VideoError::InvalidInput(_))));
        assert!(matches!(split_clip(&mut p, 9, 0, 10), Err(VideoError::InvalidInput(_))));
        let mut g = project(vec![TimelineItem::Gap {
            duration: RationalTime::new(30, FPS).unwrap(),
        }]);
        assert!(matches!(split_clip(&mut g, 0, 0, 10), Err(VideoError::InvalidInput(_))));
        // Refusals changed nothing.
        assert_eq!(p.timeline.duration_frames(), 150);
    }

    #[test]
    fn trim_shrinks_and_ripples_following_clip() {
        let mut p = two_clips();
        trim_clip(&mut p, 0, 0, 15, 15).unwrap(); // A: [45,105) = 60f
        assert_eq!(p.timeline.duration_frames(), 120);
        assert_eq!(p.timeline.tracks[0].item_position_frames(1), 60);
        match &p.timeline.tracks[0].items[0] {
            TimelineItem::Clip(c) => {
                assert_eq!((c.source_range.start.value, c.duration_frames()), (45, 60))
            }
            _ => panic!("expected clip"),
        }
    }

    #[test]
    fn trim_extends_within_available_range() {
        let mut p = two_clips();
        trim_clip(&mut p, 0, 0, -30, -60).unwrap(); // A: [0,180) = 180f
        assert_eq!(p.timeline.duration_frames(), 240);
    }

    #[test]
    fn trim_extension_beyond_source_refused() {
        let mut p = two_clips();
        // Head before frame 0.
        assert!(trim_clip(&mut p, 0, 0, -31, 0).is_err());
        // Tail past available end (300): A end 120 + 181 = 301.
        assert!(trim_clip(&mut p, 0, 0, 0, -181).is_err());
        // Unknown available_range: tail extension never guessed.
        let mut q = project(vec![TimelineItem::Clip(clip("x", 0, 60, None))]);
        assert!(trim_clip(&mut q, 0, 0, 0, -1).is_err());
        // ...but shrinking it is fine.
        trim_clip(&mut q, 0, 0, 10, 10).unwrap();
        assert_eq!(q.timeline.duration_frames(), 40);
    }

    #[test]
    fn trim_to_zero_or_negative_refused() {
        let mut p = two_clips();
        assert!(trim_clip(&mut p, 0, 1, 30, 30).is_err());
        assert!(trim_clip(&mut p, 0, 1, 0, 61).is_err());
        assert_eq!(p.timeline.duration_frames(), 150);
    }

    #[test]
    fn delete_ripple_shrinks_track() {
        let mut p = two_clips();
        let removed = delete_clip(&mut p, 0, 0).unwrap();
        assert_eq!(removed, 90);
        assert_eq!(p.timeline.duration_frames(), 60);
        assert_eq!(p.timeline.tracks[0].item_position_frames(0), 0);
    }

    #[test]
    fn delete_leave_gap_preserves_duration_and_sync() {
        let mut p = two_clips();
        let removed = delete_clip_mode(&mut p, 0, 0, DeleteMode::LeaveGap).unwrap();
        assert_eq!(removed, 90);
        assert_eq!(p.timeline.duration_frames(), 150);
        // B still starts at frame 90: sync with other tracks preserved.
        assert_eq!(p.timeline.tracks[0].item_position_frames(1), 90);
        assert!(matches!(
            p.timeline.tracks[0].items[0],
            TimelineItem::Gap { duration } if duration.value == 90
        ));
    }

    #[test]
    fn delete_leave_gap_coalesces_adjacent_gap() {
        let mut p = project(vec![
            TimelineItem::Gap { duration: RationalTime::new(30, FPS).unwrap() },
            TimelineItem::Clip(clip("a", 0, 60, Some((0, 300)))),
            TimelineItem::Clip(clip("b", 0, 60, Some((0, 300)))),
        ]);
        delete_clip_mode(&mut p, 0, 1, DeleteMode::LeaveGap).unwrap();
        let items = &p.timeline.tracks[0].items;
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0], TimelineItem::Gap { duration } if duration.value == 90));
    }

    #[test]
    fn delete_removes_orphaned_transition() {
        let tr = || {
            TimelineItem::Transition(Transition {
                kind: "cross_dissolve".to_string(),
                in_offset: RationalTime::new(15, FPS).unwrap(),
                out_offset: RationalTime::new(15, FPS).unwrap(),
            })
        };
        let mut p = project(vec![
            TimelineItem::Clip(clip("a", 0, 90, Some((0, 300)))),
            tr(),
            TimelineItem::Clip(clip("b", 0, 60, Some((0, 300)))),
        ]);
        delete_clip(&mut p, 0, 2).unwrap(); // delete B; transition orphaned
        assert_eq!(p.timeline.tracks[0].items.len(), 1);
        assert_eq!(p.timeline.duration_frames(), 90);
    }

    fn names(p: &Project, track: usize) -> Vec<String> {
        p.timeline.tracks[track].items.iter().map(|i| match i {
            TimelineItem::Clip(c) => c.name.clone(),
            TimelineItem::Gap { duration } => format!("gap{}", duration.value),
            TimelineItem::Transition(_) => "tr".into(),
        }).collect()
    }

    #[test]
    fn snap_to_playhead_marker_and_edges() {
        let mut p = two_clips();
        p.timeline.markers.push(crate::Marker {
            time: RationalTime::new(45, FPS).unwrap(), comment: "m".into(),
        });
        let pts = snap_points(&p, 100);
        assert!(pts.contains(&0) && pts.contains(&45) && pts.contains(&90)
            && pts.contains(&100) && pts.contains(&150));
        assert_eq!(snap_frame(93, &pts, 5), 90);
        assert_eq!(snap_frame(97, &pts, 5), 100);
        assert_eq!(snap_frame(70, &pts, 5), 70);
    }

    #[test]
    fn move_insert_reorders_and_preserves_duration() {
        let mut p = two_clips(); // A 90f, B 60f
        let (t, i) = move_clip(&mut p, 0, 1, 0, 0, MoveMode::Insert).unwrap();
        assert_eq!((t, i), (0, 0));
        assert_eq!(names(&p, 0), ["b", "a"]);
        assert_eq!(p.timeline.duration_frames(), 150);
        // Drop A (now item 1, start 60) back at frame 150 (end).
        move_clip(&mut p, 0, 1, 0, 150, MoveMode::Insert).unwrap();
        assert_eq!(names(&p, 0), ["b", "a"]);
        // Insert inside a clip splits it.
        let mut q = two_clips();
        move_clip(&mut q, 0, 1, 0, 30, MoveMode::Insert).unwrap();
        assert_eq!(names(&q, 0), ["a", "b", "a"]);
        assert_eq!(q.timeline.duration_frames(), 150);
    }

    #[test]
    fn move_overwrite_lands_in_gap_and_refuses_overlap_atomically() {
        let mut p = project(vec![
            TimelineItem::Clip(clip("a", 0, 60, Some((0, 300)))),
            TimelineItem::Gap { duration: RationalTime::new(90, FPS).unwrap() },
            TimelineItem::Clip(clip("b", 0, 60, Some((0, 300)))),
        ]);
        // Move B into the gap at frame 75: gap30 B gap15, old spot gap.
        move_clip(&mut p, 0, 2, 0, 75, MoveMode::Overwrite).unwrap();
        assert_eq!(names(&p, 0), ["a", "gap15", "b", "gap75"]);
        assert_eq!(p.timeline.duration_frames(), 210);
        // Overlap refusal leaves project unchanged.
        let before = names(&p, 0);
        assert!(move_clip(&mut p, 0, 2, 0, 10, MoveMode::Overwrite).is_err());
        assert_eq!(names(&p, 0), before);
        // Past the end pads a gap.
        move_clip(&mut p, 0, 0, 0, 300, MoveMode::Overwrite).unwrap();
        assert_eq!(p.timeline.tracks[0].item_position_frames(
            p.timeline.tracks[0].items.len() - 1), 300);
    }

    #[test]
    fn move_refuses_locked_and_kind_mismatch() {
        let mut p = two_clips();
        p.timeline.tracks.push(Track {
            kind: TrackKind::Audio, name: "A1".into(), items: vec![],
            ..Default::default()
        });
        assert!(move_clip(&mut p, 0, 0, 1, 0, MoveMode::Insert).is_err());
        p.timeline.tracks[0].locked = true;
        assert!(move_clip(&mut p, 0, 0, 0, 90, MoveMode::Insert).is_err());
    }

    #[test]
    fn trim_non_ripple_leaves_gaps_and_keeps_sync() {
        let mut p = two_clips(); // A 90 B 60
        trim_clip_mode(&mut p, 0, 0, 30, 30, false).unwrap();
        assert_eq!(names(&p, 0), ["gap30", "a", "gap30", "b"]);
        assert_eq!(p.timeline.duration_frames(), 150);
        assert_eq!(p.timeline.tracks[0].item_position_frames(3), 90);
    }

    #[test]
    fn multi_delete_group_and_group_move() {
        let mut p = project(vec![
            TimelineItem::Clip(clip("a", 0, 60, Some((0, 300)))),
            TimelineItem::Gap { duration: RationalTime::new(60, FPS).unwrap() },
            TimelineItem::Clip(clip("b", 0, 60, Some((0, 300)))),
        ]);
        p.timeline.tracks.push(Track {
            kind: TrackKind::Audio, name: "A1".into(),
            items: vec![
                TimelineItem::Clip(clip("music", 0, 60, Some((0, 300)))),
                TimelineItem::Gap { duration: RationalTime::new(120, FPS).unwrap() },
            ],
            ..Default::default()
        });
        group_clips(&mut p, &[(0, 0), (1, 0)], "av").unwrap();
        assert_eq!(group_members(&p, 0, 0), vec![(0, 0), (1, 0)]);
        // Group move +30 overwrite: both land after a 30f gap.
        let pos = move_clips(&mut p, &[(0, 0), (1, 0)], 30, MoveMode::Overwrite).unwrap();
        assert_eq!(pos.len(), 2);
        assert_eq!(names(&p, 0)[0], "gap30");
        assert_eq!(names(&p, 1)[0], "gap30");
        // Multi-delete ripple.
        let mut q = two_clips();
        assert_eq!(delete_clips(&mut q, &[(0, 0), (0, 1)], DeleteMode::Ripple).unwrap(), 150);
        assert_eq!(q.timeline.duration_frames(), 0);
        // Atomic refusal: locked track.
        let mut r = two_clips();
        r.timeline.tracks[0].locked = true;
        assert!(delete_clips(&mut r, &[(0, 0)], DeleteMode::Ripple).is_err());
        assert_eq!(r.timeline.duration_frames(), 150);
    }

    #[test]
    fn sequence_enter_edit_exit_and_snapshot() {
        let mut p = two_clips();
        let mut seq = Timeline { fps: FPS, tracks: vec![Track {
            kind: TrackKind::Video, name: "V1".into(),
            items: vec![TimelineItem::Clip(clip("inner", 0, 30, Some((0, 300))))],
            ..Default::default()
        }], markers: vec![] };
        seq.tracks[0].items.push(TimelineItem::Clip(clip("inner2", 0, 30, Some((0, 300)))));
        p.sequences.insert("intro".into(), seq);
        assert!(enter_sequence(&mut p, "nope").is_err());
        let session = enter_sequence(&mut p, "intro").unwrap();
        assert_eq!(p.timeline.duration_frames(), 60);
        trim_clip(&mut p, 0, 0, 10, 0).unwrap();
        // Snapshot while inside: main restored, edited seq stored.
        let snap = project_snapshot(&p, std::slice::from_ref(&session));
        assert_eq!(snap.timeline.duration_frames(), 150);
        assert_eq!(snap.sequences["intro"].duration_frames(), 50);
        exit_sequence(&mut p, session);
        assert_eq!(p.timeline.duration_frames(), 150);
        assert_eq!(p.sequences["intro"].duration_frames(), 50);
    }

    fn marker_frames(p: &Project) -> Vec<i64> {
        p.timeline.markers.iter().map(|m| m.time.value).collect()
    }
    fn add_markers(p: &mut Project, frames: &[i64]) {
        for &f in frames {
            p.timeline.markers.push(crate::Marker {
                time: RationalTime::new(f, FPS).unwrap(),
                comment: format!("m{f}"),
            });
        }
    }

    #[test]
    fn roll_moves_edit_point_keeps_total_and_markers() {
        // A [30,120) 90f, B [60,120) 60f — both have handles.
        let mut p = project(vec![
            TimelineItem::Clip(clip("a", 30, 90, Some((0, 300)))),
            TimelineItem::Clip(clip("b", 60, 60, Some((0, 300)))),
        ]);
        add_markers(&mut p, &[90, 120]);
        roll_trim(&mut p, 0, 0, 30).unwrap();
        assert_eq!(p.timeline.duration_frames(), 150);
        assert_eq!(p.timeline.tracks[0].item_position_frames(1), 120);
        match &p.timeline.tracks[0].items[1] {
            TimelineItem::Clip(c) => {
                assert_eq!((c.source_range.start.value, c.duration_frames()), (90, 30))
            }
            _ => panic!("clip"),
        }
        assert_eq!(marker_frames(&p), [90, 120]);
        // Roll back past B's head availability / A duration refuses atomically.
        assert!(roll_trim(&mut p, 0, 0, 31).is_err()); // B would be -1
        assert_eq!(p.timeline.tracks[0].item_position_frames(1), 120);
        roll_trim(&mut p, 0, 0, -60).unwrap();
        assert_eq!(p.timeline.tracks[0].item_position_frames(1), 60);
        // No following clip.
        assert!(roll_trim(&mut p, 0, 1, 10).is_err());
    }

    #[test]
    fn slip_shifts_source_window_only() {
        let mut p = two_clips();
        slip_clip(&mut p, 0, 0, 60).unwrap(); // A [90,180)
        match &p.timeline.tracks[0].items[0] {
            TimelineItem::Clip(c) => {
                assert_eq!((c.source_range.start.value, c.duration_frames()), (90, 90))
            }
            _ => panic!("clip"),
        }
        assert_eq!(p.timeline.duration_frames(), 150);
        assert!(slip_clip(&mut p, 0, 0, 121).is_err()); // past 300
        assert!(slip_clip(&mut p, 0, 0, -91).is_err()); // before 0
        let mut q = project(vec![TimelineItem::Clip(clip("x", 30, 60, None))]);
        assert!(slip_clip(&mut q, 0, 0, 1).is_err()); // unknown length
        slip_clip(&mut q, 0, 0, -30).unwrap(); // earlier is knowable
    }

    #[test]
    fn markers_ripple_with_delete_trim_and_move() {
        // Ripple delete: inside removed, after shifts.
        let mut p = two_clips(); // A 0..90, B 90..150
        add_markers(&mut p, &[10, 90, 120]);
        delete_clip(&mut p, 0, 0).unwrap();
        assert_eq!(marker_frames(&p), [0, 30]);
        // LeaveGap: markers untouched.
        let mut p = two_clips();
        add_markers(&mut p, &[10, 120]);
        delete_clip_mode(&mut p, 0, 0, DeleteMode::LeaveGap).unwrap();
        assert_eq!(marker_frames(&p), [10, 120]);
        // Ripple trim head: removed-head marker gone, rest shift.
        let mut p = two_clips();
        add_markers(&mut p, &[10, 45, 120]);
        trim_clip(&mut p, 0, 0, 30, 0).unwrap();
        assert_eq!(marker_frames(&p), [15, 90]);
        // Gap-leaving trim: markers untouched.
        let mut p = two_clips();
        add_markers(&mut p, &[10, 120]);
        trim_clip_mode(&mut p, 0, 0, 30, 0, false).unwrap();
        assert_eq!(marker_frames(&p), [10, 120]);
        // Insert move B to front: B's marker travels, A's shift later.
        let mut p = two_clips();
        add_markers(&mut p, &[10, 100]);
        move_clip(&mut p, 0, 1, 0, 0, MoveMode::Insert).unwrap();
        assert_eq!(marker_frames(&p), [10, 70]);
        // Insert move A to end: A's marker travels to final start.
        let mut p = two_clips();
        add_markers(&mut p, &[10, 100]);
        move_clip(&mut p, 0, 0, 0, 150, MoveMode::Insert).unwrap();
        assert_eq!(marker_frames(&p), [10, 70]);
    }
}
