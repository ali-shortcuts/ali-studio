//! Sequence + trim: ripple/roll/slip/slide as pure ms arithmetic on
//! clip boundaries. All operations are atomic: on error the track is
//! unchanged.

use super::bins::ClipId;
use crate::driver_common::DriverError;
use crate::rust_form::Result;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Normal,
    Multicam,
    NestedSequence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    CrossDissolve,
    Wipe,
    Push,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeqClip {
    pub source: ClipId,
    pub src_in_ms: u64,
    pub src_out_ms: u64,
    pub seq_start_ms: u64,
    pub seq_end_ms: u64,
    pub kind: ClipKind,
    /// Transition into the next clip on the same track, if any.
    pub transition_to_next: Option<TransitionKind>,
}

impl SeqClip {
    pub fn new(source: &str, src_in_ms: u64, src_out_ms: u64, seq_start_ms: u64) -> Result<Self> {
        if source.is_empty() {
            return Err(DriverError::Input(
                "seq clip source must be non-empty".into(),
            ));
        }
        if src_in_ms >= src_out_ms {
            return Err(DriverError::Input(format!(
                "seq clip '{source}' src_in {src_in_ms} must be < src_out {src_out_ms}"
            )));
        }
        Ok(Self {
            source: source.into(),
            src_in_ms,
            src_out_ms,
            seq_start_ms,
            seq_end_ms: seq_start_ms + (src_out_ms - src_in_ms),
            kind: ClipKind::Normal,
            transition_to_next: None,
        })
    }
    pub fn duration_ms(&self) -> u64 {
        self.seq_end_ms - self.seq_start_ms
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Track {
    pub clips: Vec<SeqClip>,
    pub enabled: bool,
}

impl Track {
    pub fn new(clips: Vec<SeqClip>) -> Self {
        Self {
            clips,
            enabled: true,
        }
    }
    pub fn validate(&self, fps: u32) -> Result<()> {
        let mut prev_end: Option<u64> = None;
        for c in &self.clips {
            if c.src_in_ms >= c.src_out_ms || c.seq_start_ms >= c.seq_end_ms {
                return Err(DriverError::Input(format!(
                    "clip '{}' has an empty range",
                    c.source
                )));
            }
            if c.src_out_ms - c.src_in_ms != c.seq_end_ms - c.seq_start_ms {
                return Err(DriverError::Input(format!(
                    "clip '{}' source duration {} != sequence duration {} (speed != 1.0 is unsupported)",
                    c.source,
                    c.src_out_ms - c.src_in_ms,
                    c.seq_end_ms - c.seq_start_ms
                )));
            }
            for (label, ms) in [
                ("src_in", c.src_in_ms),
                ("src_out", c.src_out_ms),
                ("seq_start", c.seq_start_ms),
                ("seq_end", c.seq_end_ms),
            ] {
                if !on_frame_boundary(ms, fps) {
                    return Err(DriverError::Input(format!(
                        "clip '{}' {label} {ms} ms is not on a frame boundary at {fps} fps",
                        c.source
                    )));
                }
            }
            if let Some(end) = prev_end {
                if c.seq_start_ms < end {
                    return Err(DriverError::Input(format!(
                        "clip '{}' starts at {} ms before previous clip ends at {end} ms (overlap)",
                        c.source, c.seq_start_ms
                    )));
                }
            }
            prev_end = Some(c.seq_end_ms);
        }
        Ok(())
    }
    pub fn end_ms(&self) -> u64 {
        self.clips.iter().map(|c| c.seq_end_ms).max().unwrap_or(0)
    }
}

pub fn on_frame_boundary(ms: u64, fps: u32) -> bool {
    fps > 0 && (ms as u128 * fps as u128) % 1000 == 0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    pub name: String,
    pub fps: u32,
    pub video_tracks: Vec<Track>,
    pub audio_tracks: Vec<Track>,
}

impl Sequence {
    pub fn new(name: &str, fps: u32) -> Result<Self> {
        if name.is_empty() {
            return Err(DriverError::Input("sequence name must be non-empty".into()));
        }
        if !(1..=120).contains(&fps) {
            return Err(DriverError::Input(format!("fps {fps} outside 1..=120")));
        }
        Ok(Self {
            name: name.into(),
            fps,
            video_tracks: Vec::new(),
            audio_tracks: Vec::new(),
        })
    }
    pub fn validate(&self) -> Result<()> {
        if self.video_tracks.is_empty() && self.audio_tracks.is_empty() {
            return Err(DriverError::Input(format!(
                "sequence '{}' has no tracks",
                self.name
            )));
        }
        for t in self.video_tracks.iter().chain(&self.audio_tracks) {
            t.validate(self.fps)?;
        }
        Ok(())
    }
    pub fn duration_ms(&self) -> u64 {
        self.video_tracks
            .iter()
            .chain(&self.audio_tracks)
            .map(|t| t.end_ms())
            .max()
            .unwrap_or(0)
    }
    pub fn clip_count(&self) -> usize {
        self.video_tracks
            .iter()
            .chain(&self.audio_tracks)
            .map(|t| t.clips.len())
            .sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimOp {
    /// Move clip `index`'s out point; later clips shift by the same delta.
    Ripple,
    /// Move the boundary between clip `index` and `index + 1`.
    Roll,
    /// Move clip `index`'s source window; sequence position unchanged.
    Slip,
    /// Move clip `index` in the sequence; neighbours absorb the change.
    Slide,
}

fn shift(value: u64, delta: i64, what: &str) -> Result<u64> {
    let v = value as i64 + delta;
    if v < 0 {
        return Err(DriverError::Input(format!(
            "trim would move {what} before 0 ms"
        )));
    }
    Ok(v as u64)
}

fn check_source_bounds(clip: &SeqClip, source_durations: &BTreeMap<ClipId, u64>) -> Result<()> {
    if let Some(&dur) = source_durations.get(&clip.source) {
        if clip.src_out_ms > dur {
            return Err(DriverError::Input(format!(
                "trim would extend clip '{}' src_out to {} ms past source duration {dur} ms",
                clip.source, clip.src_out_ms
            )));
        }
    }
    Ok(())
}

/// Apply one trim operation atomically. `delta_ms` may be negative.
/// `source_durations` bounds source windows where known.
pub fn apply_trim(
    track: &mut Track,
    fps: u32,
    index: usize,
    op: TrimOp,
    delta_ms: i64,
    source_durations: &BTreeMap<ClipId, u64>,
) -> Result<()> {
    if delta_ms == 0 {
        return Err(DriverError::Input("trim delta must be non-zero".into()));
    }
    if index >= track.clips.len() {
        return Err(DriverError::Input(format!(
            "trim clip index {index} out of range ({} clips)",
            track.clips.len()
        )));
    }
    if !on_frame_boundary(delta_ms.unsigned_abs(), fps) {
        return Err(DriverError::Input(format!(
            "trim delta {delta_ms} ms is not a whole number of frames at {fps} fps"
        )));
    }
    let mut clips = track.clips.clone();
    match op {
        TrimOp::Ripple => {
            let c = &mut clips[index];
            c.src_out_ms = shift(c.src_out_ms, delta_ms, "src_out")?;
            c.seq_end_ms = shift(c.seq_end_ms, delta_ms, "seq_end")?;
            for later in clips.iter_mut().skip(index + 1) {
                later.seq_start_ms = shift(later.seq_start_ms, delta_ms, "seq_start")?;
                later.seq_end_ms = shift(later.seq_end_ms, delta_ms, "seq_end")?;
            }
        }
        TrimOp::Roll => {
            if index + 1 >= clips.len() {
                return Err(DriverError::Input("roll needs a following clip".into()));
            }
            // The boundary must be a shared edit point (no gap).
            if clips[index].seq_end_ms != clips[index + 1].seq_start_ms {
                return Err(DriverError::Input(
                    "roll requires adjacent clips with no gap at the edit point".into(),
                ));
            }
            let (a, b) = clips.split_at_mut(index + 1);
            let left = &mut a[index];
            left.src_out_ms = shift(left.src_out_ms, delta_ms, "src_out")?;
            left.seq_end_ms = shift(left.seq_end_ms, delta_ms, "seq_end")?;
            let right = &mut b[0];
            right.src_in_ms = shift(right.src_in_ms, delta_ms, "src_in")?;
            right.seq_start_ms = shift(right.seq_start_ms, delta_ms, "seq_start")?;
        }
        TrimOp::Slip => {
            let c = &mut clips[index];
            c.src_in_ms = shift(c.src_in_ms, delta_ms, "src_in")?;
            c.src_out_ms = shift(c.src_out_ms, delta_ms, "src_out")?;
        }
        TrimOp::Slide => {
            if index == 0 || index + 1 >= clips.len() {
                return Err(DriverError::Input(
                    "slide needs both a previous and a following clip".into(),
                ));
            }
            if clips[index - 1].seq_end_ms != clips[index].seq_start_ms
                || clips[index].seq_end_ms != clips[index + 1].seq_start_ms
            {
                return Err(DriverError::Input(
                    "slide requires adjacent clips with no gaps".into(),
                ));
            }
            let prev = &mut clips[index - 1];
            prev.src_out_ms = shift(prev.src_out_ms, delta_ms, "prev src_out")?;
            prev.seq_end_ms = shift(prev.seq_end_ms, delta_ms, "prev seq_end")?;
            let c = &mut clips[index];
            c.seq_start_ms = shift(c.seq_start_ms, delta_ms, "seq_start")?;
            c.seq_end_ms = shift(c.seq_end_ms, delta_ms, "seq_end")?;
            let next = &mut clips[index + 1];
            next.src_in_ms = shift(next.src_in_ms, delta_ms, "next src_in")?;
            next.seq_start_ms = shift(next.seq_start_ms, delta_ms, "next seq_start")?;
        }
    }
    let candidate = Track {
        clips,
        enabled: track.enabled,
    };
    candidate.validate(fps)?;
    for c in &candidate.clips {
        check_source_bounds(c, source_durations)?;
    }
    *track = candidate;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Track {
        // 25 fps: 40 ms frames. Three 2000 ms clips back to back.
        Track::new(vec![
            SeqClip::new("a", 0, 2_000, 0).unwrap(),
            SeqClip::new("b", 4_000, 6_000, 2_000).unwrap(),
            SeqClip::new("c", 0, 2_000, 4_000).unwrap(),
        ])
    }
    fn durations() -> BTreeMap<ClipId, u64> {
        [
            ("a".into(), 10_000),
            ("b".into(), 10_000),
            ("c".into(), 10_000),
        ]
        .into()
    }

    #[test]
    fn ripple_shifts_later_clips() {
        let mut t = track();
        apply_trim(&mut t, 25, 0, TrimOp::Ripple, 400, &durations()).unwrap();
        assert_eq!(t.clips[0].seq_end_ms, 2_400);
        assert_eq!(t.clips[1].seq_start_ms, 2_400);
        assert_eq!(t.end_ms(), 6_400);
    }
    #[test]
    fn roll_moves_boundary_only() {
        let mut t = track();
        apply_trim(&mut t, 25, 0, TrimOp::Roll, -400, &durations()).unwrap();
        assert_eq!(t.clips[0].duration_ms(), 1_600);
        assert_eq!(t.clips[1].src_in_ms, 3_600);
        assert_eq!(t.clips[1].duration_ms(), 2_400);
        assert_eq!(t.end_ms(), 6_000);
    }
    #[test]
    fn slip_moves_source_window_only() {
        let mut t = track();
        apply_trim(&mut t, 25, 1, TrimOp::Slip, 400, &durations()).unwrap();
        assert_eq!(
            (t.clips[1].src_in_ms, t.clips[1].src_out_ms),
            (4_400, 6_400)
        );
        assert_eq!(
            (t.clips[1].seq_start_ms, t.clips[1].seq_end_ms),
            (2_000, 4_000)
        );
    }
    #[test]
    fn slide_moves_clip_neighbours_absorb() {
        let mut t = track();
        apply_trim(&mut t, 25, 1, TrimOp::Slide, 400, &durations()).unwrap();
        assert_eq!(t.clips[0].duration_ms(), 2_400);
        assert_eq!(
            (t.clips[1].seq_start_ms, t.clips[1].seq_end_ms),
            (2_400, 4_400)
        );
        assert_eq!(t.clips[1].src_in_ms, 4_000);
        assert_eq!(t.clips[2].duration_ms(), 1_600);
        assert_eq!(t.end_ms(), 6_000);
    }
    #[test]
    fn trim_past_source_is_input_and_atomic() {
        let mut t = track();
        let before = t.clone();
        let e = apply_trim(&mut t, 25, 1, TrimOp::Slip, 4_400, &durations()).unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
        assert_eq!(t, before);
    }
    #[test]
    fn trim_collapsing_clip_is_input_and_atomic() {
        let mut t = track();
        let before = t.clone();
        assert!(apply_trim(&mut t, 25, 0, TrimOp::Ripple, -2_000, &durations()).is_err());
        assert_eq!(t, before);
    }
    #[test]
    fn non_frame_delta_is_input() {
        let mut t = track();
        assert!(apply_trim(&mut t, 25, 0, TrimOp::Ripple, 30, &durations()).is_err());
    }
    #[test]
    fn roll_last_clip_and_slide_edge_are_input() {
        let mut t = track();
        assert!(apply_trim(&mut t, 25, 2, TrimOp::Roll, 400, &durations()).is_err());
        assert!(apply_trim(&mut t, 25, 0, TrimOp::Slide, 400, &durations()).is_err());
    }
    #[test]
    fn overlap_and_off_frame_clips_fail_validation() {
        let overlap = Track::new(vec![
            SeqClip::new("a", 0, 2_000, 0).unwrap(),
            SeqClip::new("b", 0, 2_000, 1_000).unwrap(),
        ]);
        assert!(overlap.validate(25).is_err());
        let off = Track::new(vec![SeqClip::new("a", 0, 2_030, 0).unwrap()]);
        assert!(off.validate(25).is_err());
    }
    #[test]
    fn frame_boundary_rule() {
        assert!(on_frame_boundary(40, 25));
        assert!(!on_frame_boundary(30, 25));
        assert!(!on_frame_boundary(1_001, 0));
    }
}
