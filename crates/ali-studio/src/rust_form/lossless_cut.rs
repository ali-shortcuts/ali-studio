//! Lossless-cut workflow shape: segments, keyframe snap, stream-copy plan.
//!
//! State machine: Idle -> Loaded -> SegmentsMarked -> Planned -> Exported.
//! Steps never run out of order; every transition is checked.
//!
//! Keyframe rule (LosslessCut's own documented behaviour):
//! - a stream-copy segment starts at the PREVIOUS keyframe (<= requested
//!   start); the export therefore begins early by `overshoot_ms`.
//! - a segment ends at the NEXT keyframe (>= requested end), so nothing
//!   after the requested end is silently dropped by the copy.
//! - if the start overshoot exceeds the caller's tolerance, the segment
//!   is flagged `needs_smart_cut` and smart cut is refused as
//!   `Unsupported` — LosslessCut's smart cut is experimental and Ali
//!   Studio has no driver for it. Never silently re-encode.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One marked segment on the timeline, in milliseconds.
/// `keep = true` means the segment is exported; `keep = false` means it
/// is cut away (e.g. a commercial).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Segment {
    pub name: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub keep: bool,
}

impl Segment {
    pub fn new(name: impl Into<String>, start_ms: u64, end_ms: u64, keep: bool) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(format!(
                "segment '{}' must satisfy start < end, got {}..{}",
                name.into(),
                start_ms,
                end_ms
            )));
        }
        Ok(Self {
            name: name.into(),
            start_ms,
            end_ms,
            keep,
        })
    }

    pub fn duration_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }
}

/// Caller-supplied keyframe timestamps (ms), e.g. from
/// `ffprobe -skip_frame nokey -show_frames`. Sorted ascending, deduped.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyframeIndex {
    pub keyframes_ms: Vec<u64>,
}

impl KeyframeIndex {
    pub fn new(mut keyframes_ms: Vec<u64>) -> Result<Self> {
        if keyframes_ms.is_empty() {
            return Err(DriverError::Input(
                "keyframe index is empty; stream-copy snap needs at least one keyframe".to_string(),
            ));
        }
        keyframes_ms.sort_unstable();
        keyframes_ms.dedup();
        Ok(Self { keyframes_ms })
    }

    /// Previous keyframe at or before `t` (the keyframe a stream-copy cut
    /// actually starts on). None only if `t` precedes the first keyframe.
    pub fn prev_keyframe(&self, t_ms: u64) -> Option<u64> {
        self.keyframes_ms
            .iter()
            .rev()
            .find(|&&k| k <= t_ms)
            .copied()
    }

    /// Next keyframe at or after `t` (the keyframe a stream-copy cut ends
    /// on, so nothing after the requested end is dropped).
    pub fn next_keyframe(&self, t_ms: u64) -> Option<u64> {
        self.keyframes_ms.iter().find(|&&k| k >= t_ms).copied()
    }
}

/// A validated, sorted, non-overlapping segment list for one source file.
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentList {
    pub segments: Vec<Segment>,
    pub source_duration_ms: u64,
}

impl SegmentList {
    pub fn new(mut segments: Vec<Segment>, source_duration_ms: u64) -> Result<Self> {
        segments.sort_by_key(|s| s.start_ms);
        for w in segments.windows(2) {
            if w[1].start_ms < w[0].end_ms {
                return Err(DriverError::Input(format!(
                    "segments '{}' and '{}' overlap ({}..{} vs {}..{})",
                    w[0].name, w[1].name, w[0].start_ms, w[0].end_ms, w[1].start_ms, w[1].end_ms
                )));
            }
        }
        for s in &segments {
            if s.end_ms > source_duration_ms {
                return Err(DriverError::Input(format!(
                    "segment '{}' ends at {} ms, past source duration {} ms",
                    s.name, s.end_ms, source_duration_ms
                )));
            }
        }
        Ok(Self {
            segments,
            source_duration_ms,
        })
    }

    pub fn kept(&self) -> Vec<&Segment> {
        self.segments.iter().filter(|s| s.keep).collect()
    }

    pub fn kept_duration_ms(&self) -> u64 {
        self.kept().iter().map(|s| s.duration_ms()).sum()
    }

    /// Serialise to LosslessCut-style CSV: `name,start_ms,end_ms,keep`.
    pub fn to_csv(&self) -> String {
        let mut out = String::from("name,start_ms,end_ms,keep\n");
        for s in &self.segments {
            out.push_str(&format!(
                "{},{},{},{}\n",
                s.name, s.start_ms, s.end_ms, s.keep
            ));
        }
        out
    }

    /// Parse the CSV written by `to_csv`. Malformed rows are an `Input`
    /// error, never silently skipped.
    pub fn from_csv(csv: &str, source_duration_ms: u64) -> Result<Self> {
        let mut segments = Vec::new();
        for (i, line) in csv.lines().enumerate() {
            if i == 0 {
                if line.trim() != "name,start_ms,end_ms,keep" {
                    return Err(DriverError::Input(format!(
                        "CSV header must be 'name,start_ms,end_ms,keep', got '{}'",
                        line
                    )));
                }
                continue;
            }
            if line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split(',').collect();
            if parts.len() != 4 {
                return Err(DriverError::Input(format!(
                    "CSV line {} must have 4 fields, got {}",
                    i + 1,
                    parts.len()
                )));
            }
            let start_ms: u64 = parts[1].parse().map_err(|_| {
                DriverError::Input(format!("CSV line {}: bad start_ms '{}'", i + 1, parts[1]))
            })?;
            let end_ms: u64 = parts[2].parse().map_err(|_| {
                DriverError::Input(format!("CSV line {}: bad end_ms '{}'", i + 1, parts[2]))
            })?;
            let keep: bool = parts[3].parse().map_err(|_| {
                DriverError::Input(format!("CSV line {}: bad keep '{}'", i + 1, parts[3]))
            })?;
            segments.push(Segment::new(parts[0], start_ms, end_ms, keep)?);
        }
        Self::new(segments, source_duration_ms)
    }
}

/// How a cut is performed. Only `StreamCopy` is lossless; `SmartCut`
/// (re-encode only the stretch to the next keyframe) is planned but
/// refused — LosslessCut marks it experimental and Ali Studio has no
/// smart-cut driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutMode {
    StreamCopy,
    SmartCut,
}

/// One segment's stream-copy plan: the ffmpeg command as data.
/// Nothing here is executed — execution belongs to Ali Studio's engine
/// (`CutRequest { accurate: false }` + `concat`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CutPlan {
    pub segment_name: String,
    /// Requested start; the copy actually starts here (snapped back).
    pub requested_start_ms: u64,
    pub effective_start_ms: u64,
    pub requested_end_ms: u64,
    pub effective_end_ms: u64,
    /// How much earlier than requested the copy starts (keyframe snap).
    pub overshoot_ms: u64,
    /// True when the overshoot exceeds the caller's tolerance: the
    /// segment wants a smart cut, which is refused as Unsupported.
    pub needs_smart_cut: bool,
    /// The exact ffmpeg command, as data. `-ss` before `-i` + `-c copy`.
    pub ffmpeg_args: Vec<String>,
}

impl CutPlan {
    pub fn expected_duration_ms(&self) -> u64 {
        self.effective_end_ms - self.effective_start_ms
    }
}

/// Track operation on a stream-copy export (LosslessCut: add, remove,
/// replace or extract audio/subtitle tracks). All are `-map` stream-copy
/// plans — no re-encode involved.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrackOp {
    KeepAll,
    DropAudio,
    DropSubtitles,
    ExtractAudio { stream_index: u32 },
    ExtractSubtitles { stream_index: u32 },
}

/// A remux + track plan: change container (e.g. MKV -> MP4) without
/// re-encoding, optionally dropping/extracting tracks.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TrackPlan {
    pub input: String,
    pub output_container: String,
    pub op: TrackOp,
}

impl TrackPlan {
    pub fn ffmpeg_args(&self) -> Vec<String> {
        let mut args = vec!["-y".to_string(), "-i".into(), self.input.clone()];
        match &self.op {
            TrackOp::KeepAll => {}
            TrackOp::DropAudio => args.extend(["-an".into()]),
            TrackOp::DropSubtitles => args.extend(["-sn".into()]),
            TrackOp::ExtractAudio { stream_index } => {
                args.extend([
                    "-map".into(),
                    format!("0:a:{stream_index}"),
                    "-c".into(),
                    "copy".into(),
                ]);
                return args;
            }
            TrackOp::ExtractSubtitles { stream_index } => {
                args.extend([
                    "-map".into(),
                    format!("0:s:{stream_index}"),
                    "-c".into(),
                    "copy".into(),
                ]);
                return args;
            }
        }
        args.extend(["-c".into(), "copy".into()]);
        args
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Loaded,
    SegmentsMarked,
    Planned,
    Exported,
}

/// The LosslessCut workflow as a Rust state machine.
///
/// Idle -> Loaded (source + keyframes) -> SegmentsMarked -> Planned
/// (stream-copy plans) -> Exported (verified against measured durations).
pub struct LosslessCut {
    state: State,
    source: Option<String>,
    source_duration_ms: Option<u64>,
    keyframes: Option<KeyframeIndex>,
    segments: Option<SegmentList>,
    plans: Vec<CutPlan>,
    /// Max start overshoot (ms) the caller tolerates before a segment
    /// is flagged `needs_smart_cut`. LosslessCut's own default is
    /// "keyframe cut" with no tolerance — any overshoot is accepted;
    /// callers that need frame accuracy should use re-encode instead.
    pub overshoot_tolerance_ms: u64,
}

impl LosslessCut {
    pub fn new(overshoot_tolerance_ms: u64) -> Self {
        Self {
            state: State::Idle,
            source: None,
            source_duration_ms: None,
            keyframes: None,
            segments: None,
            plans: Vec::new(),
            overshoot_tolerance_ms,
        }
    }

    fn require(&self, state: State, what: &str) -> Result<()> {
        if self.state != state {
            return Err(DriverError::Input(format!(
                "cannot {what} in state {:?} (need {:?})",
                self.state, state
            )));
        }
        Ok(())
    }

    /// Load a source file with its measured duration and keyframe index.
    pub fn load(
        &mut self,
        source: impl Into<String>,
        source_duration_ms: u64,
        keyframes: KeyframeIndex,
    ) -> Result<()> {
        self.require(State::Idle, "load a source")?;
        if source_duration_ms == 0 {
            return Err(DriverError::Input(
                "source duration must be > 0".to_string(),
            ));
        }
        self.source = Some(source.into());
        self.source_duration_ms = Some(source_duration_ms);
        self.keyframes = Some(keyframes);
        self.state = State::Loaded;
        Ok(())
    }

    /// Mark segments (keep or cut away). Validated against the source.
    pub fn mark_segments(&mut self, segments: Vec<Segment>) -> Result<()> {
        self.require(State::Loaded, "mark segments")?;
        let duration = self.source_duration_ms.expect("loaded");
        self.segments = Some(SegmentList::new(segments, duration)?);
        self.state = State::SegmentsMarked;
        Ok(())
    }

    /// Build the stream-copy plan for every kept segment.
    /// `mode` must be `StreamCopy`; `SmartCut` is refused as Unsupported.
    pub fn plan(&mut self, mode: CutMode) -> Result<&[CutPlan]> {
        self.require(State::SegmentsMarked, "plan the export")?;
        if mode == CutMode::SmartCut {
            return Err(DriverError::Unsupported("smart cut is experimental in LosslessCut and Ali Studio has no smart-cut driver; use stream copy (keyframe snap) or re-encode instead".to_string()));
        }
        let keyframes = self.keyframes.as_ref().expect("loaded");
        let source = self.source.as_ref().expect("loaded").clone();
        let segments = self.segments.as_ref().expect("marked");
        let mut plans = Vec::new();
        for seg in segments.kept() {
            let effective_start_ms = match keyframes.prev_keyframe(seg.start_ms) {
                Some(k) => k,
                None => {
                    // No keyframe at or before the requested start: the
                    // copy would have to start at 0. Refuse rather than
                    // silently include the whole head of the file.
                    return Err(DriverError::Input(format!(
                        "segment '{}' starts at {} ms but the first keyframe is later; stream copy cannot start there",
                        seg.name, seg.start_ms
                    )));
                }
            };
            let effective_end_ms = match keyframes.next_keyframe(seg.end_ms) {
                Some(k) => k,
                None => segments.source_duration_ms,
            };
            let overshoot_ms = seg.start_ms - effective_start_ms;
            let needs_smart_cut = overshoot_ms > self.overshoot_tolerance_ms;
            let start_s = (effective_start_ms as f64) / 1000.0;
            let dur_s = (effective_end_ms - effective_start_ms) as f64 / 1000.0;
            let ffmpeg_args = vec![
                "-y".to_string(),
                "-ss".into(),
                start_s.to_string(),
                "-i".into(),
                source.clone(),
                "-t".into(),
                dur_s.to_string(),
                "-c".into(),
                "copy".into(),
                format!("{}.mp4", seg.name),
            ];
            plans.push(CutPlan {
                segment_name: seg.name.clone(),
                requested_start_ms: seg.start_ms,
                effective_start_ms,
                requested_end_ms: seg.end_ms,
                effective_end_ms,
                overshoot_ms,
                needs_smart_cut,
                ffmpeg_args,
            });
        }
        self.plans = plans;
        self.state = State::Planned;
        Ok(&self.plans)
    }

    /// Merge the kept segments into one file (LosslessCut: merge cut
    /// segments losslessly). Returns the concat plan as data — the
    /// actual merge is Ali Studio's `concat` (absolute paths).
    pub fn merge_plan(&self) -> Result<Vec<String>> {
        if self.state != State::Planned && self.state != State::Exported {
            return Err(DriverError::Input(format!(
                "cannot plan a merge in state {:?} (need Planned)",
                self.state
            )));
        }
        Ok(self
            .plans
            .iter()
            .map(|p| format!("{}.mp4", p.segment_name))
            .collect())
    }

    /// Verify the export against caller-supplied measured durations
    /// (e.g. ffprobe on each output file). Tolerance is the same
    /// ±0.15 s the Ali Studio engine uses for multi-clip verify.
    /// Unmeasured outputs are `NotMeasured`, never a fake pass.
    pub fn verify(&mut self, measured_durations_ms: &[Option<u64>]) -> Result<bool> {
        if self.state != State::Planned {
            return Err(DriverError::Input(format!(
                "cannot verify in state {:?} (need Planned)",
                self.state
            )));
        }
        if measured_durations_ms.len() != self.plans.len() {
            return Err(DriverError::Input(format!(
                "verify needs one measured duration per plan ({}), got {}",
                self.plans.len(),
                measured_durations_ms.len()
            )));
        }
        for (plan, measured) in self.plans.iter().zip(measured_durations_ms) {
            let measured = match measured {
                Some(m) => *m,
                None => {
                    return Err(DriverError::NotMeasured(format!(
                        "segment '{}' has no measured duration; cannot verify",
                        plan.segment_name
                    )));
                }
            };
            let expected = plan.expected_duration_ms();
            let diff = measured.abs_diff(expected);
            if diff > 150 {
                return Ok(false);
            }
        }
        self.state = State::Exported;
        Ok(true)
    }

    /// Single-frame snapshot plan (LosslessCut: export frame as image).
    /// Returns the ffmpeg command as data; nothing is executed.
    pub fn snapshot_plan(&self, at_ms: u64, output: &str) -> Result<Vec<String>> {
        if self.state != State::Loaded
            && self.state != State::SegmentsMarked
            && self.state != State::Planned
            && self.state != State::Exported
        {
            return Err(DriverError::Input(
                "cannot snapshot before a source is loaded".to_string(),
            ));
        }
        let duration = self.source_duration_ms.expect("loaded");
        if at_ms > duration {
            return Err(DriverError::Input(format!(
                "snapshot at {} ms is past source duration {} ms",
                at_ms, duration
            )));
        }
        Ok(vec![
            "-y".to_string(),
            "-ss".into(),
            ((at_ms as f64) / 1000.0).to_string(),
            "-i".into(),
            self.source.as_ref().expect("loaded").clone(),
            "-frames:v".into(),
            "1".into(),
            output.to_string(),
        ])
    }

    /// Re-encode-only jobs (effects, transitions, overlays, resizing)
    /// are out of scope for a lossless cutter — refused, never faked.
    pub fn effect(&self, _what: &str) -> Result<()> {
        Err(DriverError::Unsupported("LosslessCut does not add effects, transitions, overlays or resizing — those need re-encoding; use Ali Studio's render instead".to_string()))
    }

    pub fn plans(&self) -> &[CutPlan] {
        &self.plans
    }

    pub fn is_exported(&self) -> bool {
        self.state == State::Exported
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyframes() -> KeyframeIndex {
        // 2 s GOP: keyframes at 0, 2000, 4000, 6000, 8000, 10000 ms.
        KeyframeIndex::new(vec![0, 2000, 4000, 6000, 8000, 10000]).unwrap()
    }

    fn loaded() -> LosslessCut {
        let mut lc = LosslessCut::new(500);
        lc.load("input.mp4", 10000, keyframes()).unwrap();
        lc
    }

    #[test]
    fn snap_start_rounds_back_to_previous_keyframe() {
        let k = keyframes();
        assert_eq!(k.prev_keyframe(3500), Some(2000));
        assert_eq!(k.prev_keyframe(2000), Some(2000));
        assert_eq!(k.prev_keyframe(0), Some(0));
    }

    #[test]
    fn snap_end_rounds_forward_to_next_keyframe() {
        let k = keyframes();
        assert_eq!(k.next_keyframe(3500), Some(4000));
        assert_eq!(k.next_keyframe(4000), Some(4000));
        assert_eq!(k.next_keyframe(10000), Some(10000));
    }

    #[test]
    fn empty_keyframe_index_is_refused() {
        assert!(KeyframeIndex::new(vec![]).is_err());
    }

    #[test]
    fn segment_must_have_positive_duration() {
        assert!(Segment::new("a", 2000, 2000, true).is_err());
        assert!(Segment::new("a", 3000, 2000, true).is_err());
    }

    #[test]
    fn overlapping_segments_are_refused() {
        let segs = vec![
            Segment::new("a", 0, 3000, true).unwrap(),
            Segment::new("b", 2000, 5000, true).unwrap(),
        ];
        assert!(SegmentList::new(segs, 10000).is_err());
    }

    #[test]
    fn segment_past_source_duration_is_refused() {
        let segs = vec![Segment::new("a", 0, 12000, true).unwrap()];
        assert!(SegmentList::new(segs, 10000).is_err());
    }

    #[test]
    fn csv_round_trip() {
        let list = SegmentList::new(
            vec![
                Segment::new("intro", 0, 2000, true).unwrap(),
                Segment::new("ad", 2000, 4000, false).unwrap(),
                Segment::new("main", 4000, 8000, true).unwrap(),
            ],
            10000,
        )
        .unwrap();
        let csv = list.to_csv();
        let back = SegmentList::from_csv(&csv, 10000).unwrap();
        assert_eq!(back, list);
        assert_eq!(back.kept_duration_ms(), 6000);
    }

    #[test]
    fn csv_malformed_row_is_refused_not_skipped() {
        let csv = "name,start_ms,end_ms,keep\nintro,0,2000\n";
        assert!(SegmentList::from_csv(csv, 10000).is_err());
    }

    #[test]
    fn plan_snaps_and_reports_overshoot() {
        let mut lc = loaded();
        lc.mark_segments(vec![Segment::new("clip", 1500, 3500, true).unwrap()])
            .unwrap();
        let plans = lc.plan(CutMode::StreamCopy).unwrap();
        assert_eq!(plans.len(), 1);
        // Start 1500 snaps back to keyframe 0 -> overshoot 1500 ms.
        assert_eq!(plans[0].effective_start_ms, 0);
        assert_eq!(plans[0].overshoot_ms, 1500);
        // End 3500 snaps forward to keyframe 4000.
        assert_eq!(plans[0].effective_end_ms, 4000);
        assert_eq!(plans[0].expected_duration_ms(), 4000);
        // 1500 ms overshoot > 500 ms tolerance -> wants smart cut.
        assert!(plans[0].needs_smart_cut);
        assert!(plans[0].ffmpeg_args.contains(&"-c".to_string()));
        assert!(plans[0].ffmpeg_args.contains(&"copy".to_string()));
    }

    #[test]
    fn plan_within_tolerance_needs_no_smart_cut() {
        let mut lc = loaded();
        lc.mark_segments(vec![Segment::new("clip", 2100, 3900, true).unwrap()])
            .unwrap();
        let plans = lc.plan(CutMode::StreamCopy).unwrap();
        assert_eq!(plans[0].effective_start_ms, 2000);
        assert_eq!(plans[0].overshoot_ms, 100);
        assert!(!plans[0].needs_smart_cut);
    }

    #[test]
    fn discarded_segments_are_not_planned() {
        let mut lc = loaded();
        lc.mark_segments(vec![
            Segment::new("keep", 0, 2000, true).unwrap(),
            Segment::new("ad", 2000, 4000, false).unwrap(),
            Segment::new("keep2", 4000, 6000, true).unwrap(),
        ])
        .unwrap();
        let plans = lc.plan(CutMode::StreamCopy).unwrap();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].segment_name, "keep");
        assert_eq!(plans[1].segment_name, "keep2");
    }

    #[test]
    fn smart_cut_is_refused() {
        let mut lc = loaded();
        lc.mark_segments(vec![Segment::new("clip", 1500, 3500, true).unwrap()])
            .unwrap();
        let err = lc.plan(CutMode::SmartCut).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn steps_cannot_run_out_of_order() {
        let mut lc = LosslessCut::new(500);
        assert!(lc
            .mark_segments(vec![Segment::new("a", 0, 1000, true).unwrap()])
            .is_err());
        assert!(lc.plan(CutMode::StreamCopy).is_err());
        assert!(lc.merge_plan().is_err());
    }

    #[test]
    fn merge_plan_lists_kept_segments_in_order() {
        let mut lc = loaded();
        lc.mark_segments(vec![
            Segment::new("a", 0, 2000, true).unwrap(),
            Segment::new("b", 4000, 6000, true).unwrap(),
        ])
        .unwrap();
        lc.plan(CutMode::StreamCopy).unwrap();
        assert_eq!(lc.merge_plan().unwrap(), vec!["a.mp4", "b.mp4"]);
    }

    #[test]
    fn verify_passes_within_tolerance_and_blocks_without_measurement() {
        let mut lc = loaded();
        lc.mark_segments(vec![Segment::new("clip", 2100, 3900, true).unwrap()])
            .unwrap();
        lc.plan(CutMode::StreamCopy).unwrap();
        // Expected 2000 ms (2000..4000 snapped).
        assert_eq!(lc.verify(&[None]).unwrap_err().mcp_kind(), "not_measured");
        assert!(lc.verify(&[Some(2050)]).unwrap());
        assert!(lc.is_exported());
    }

    #[test]
    fn verify_fails_beyond_tolerance() {
        let mut lc = loaded();
        lc.mark_segments(vec![Segment::new("clip", 2100, 3900, true).unwrap()])
            .unwrap();
        lc.plan(CutMode::StreamCopy).unwrap();
        assert!(!lc.verify(&[Some(2500)]).unwrap());
    }

    #[test]
    fn remux_plan_is_stream_copy() {
        let plan = TrackPlan {
            input: "in.mkv".into(),
            output_container: "mp4".into(),
            op: TrackOp::KeepAll,
        };
        let args = plan.ffmpeg_args();
        assert!(args.contains(&"copy".to_string()));
        assert!(!args.iter().any(|a| a == "libx264"));
    }

    #[test]
    fn snapshot_plan_refuses_past_duration() {
        let lc = loaded();
        assert!(lc.snapshot_plan(11000, "frame.png").is_err());
        let args = lc.snapshot_plan(1500, "frame.png").unwrap();
        assert!(args.contains(&"-frames:v".to_string()));
    }

    #[test]
    fn effects_are_refused() {
        let lc = loaded();
        assert_eq!(lc.effect("fade").unwrap_err().mcp_kind(), "unsupported");
    }
}

// ---------------------------------------------------------------------------
// Wrapper (Agent X, round 6): run one LosslessCut flow end to end.
// Stream copy only: `SmartCut` is refused as `Unsupported` (experimental
// in LosslessCut, no driver here). Effects are refused. Nothing here
// executes ffmpeg — every plan is a command as data.

/// One LosslessCut run. Snapshot and remux are optional sections; each
/// runs only when the request carries it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LosslessCutRequest {
    pub source: String,
    pub source_duration_ms: u64,
    pub keyframes_ms: Vec<u64>,
    pub segments: Vec<Segment>,
    pub overshoot_tolerance_ms: u64,
    pub mode: String,
    pub measured_durations_ms: Vec<Option<u64>>,
    #[serde(default)]
    pub snapshot_at_ms: Option<u64>,
    #[serde(default)]
    pub snapshot_output: Option<String>,
    #[serde(default)]
    pub remux: Option<TrackPlan>,
    #[serde(default)]
    pub effect: Option<String>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LosslessCutResult {
    pub state: String,
    pub plans: Vec<CutPlan>,
    pub merge_command: Vec<String>,
    pub verified: bool,
    #[serde(default)]
    pub snapshot_args: Option<Vec<String>>,
    #[serde(default)]
    pub remux_args: Option<Vec<String>>,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

pub fn run_lossless_cut(req: LosslessCutRequest) -> Result<LosslessCutResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    // Stream-copy only: generic render would re-encode +
    // loudnorm and break the lossless promise.
    let keep_ranges: Vec<(u64, u64)> = req
        .segments
        .iter()
        .filter(|seg| seg.keep)
        .map(|seg| (seg.start_ms, seg.end_ms))
        .collect();
    let real_output = req
        .real
        .execute_stream_copy("lossless-cut", &req.source, &keep_ranges)?;
    let mode = match req.mode.as_str() {
        "stream_copy" => CutMode::StreamCopy,
        "smart_cut" => CutMode::SmartCut,
        other => {
            return Err(DriverError::Input(format!(
                "unknown cut mode {other:?} (stream_copy/smart_cut)"
            )))
        }
    };
    let segments: Vec<Segment> = req
        .segments
        .iter()
        .map(|s| Segment::new(&s.name, s.start_ms, s.end_ms, s.keep))
        .collect::<Result<Vec<_>>>()?;
    let mut lc = LosslessCut::new(req.overshoot_tolerance_ms);
    lc.load(
        req.source,
        req.source_duration_ms,
        KeyframeIndex::new(req.keyframes_ms)?,
    )?;
    lc.mark_segments(segments)?;
    let plans = lc.plan(mode)?.to_vec();
    let merge_command = lc.merge_plan()?;
    let verified = lc.verify(&req.measured_durations_ms)?;
    let snapshot_args = match (req.snapshot_at_ms, req.snapshot_output) {
        (Some(at_ms), Some(output)) => Some(lc.snapshot_plan(at_ms, &output)?),
        (None, None) => None,
        _ => {
            return Err(DriverError::Input(
                "snapshot needs both snapshot_at_ms and snapshot_output".to_string(),
            ))
        }
    };
    let remux_args = req.remux.as_ref().map(|t| t.ffmpeg_args());
    if let Some(effect) = &req.effect {
        lc.effect(effect)?;
    }
    Ok(LosslessCutResult {
            real_output,
        state: "Exported".to_string(),
        plans,
        merge_command,
        verified,
        snapshot_args,
        remux_args,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> LosslessCutRequest {
        LosslessCutRequest {
            real: Default::default(),
            source: "clip.mp4".to_string(),
            source_duration_ms: 10_000,
            keyframes_ms: vec![0, 2_000, 4_000, 6_000, 8_000],
            segments: vec![
                Segment::new("keep1", 2_100, 3_900, true).unwrap(),
                Segment::new("drop", 3_900, 6_000, false).unwrap(),
                Segment::new("keep2", 6_000, 8_000, true).unwrap(),
            ],
            overshoot_tolerance_ms: 500,
            mode: "stream_copy".to_string(),
            measured_durations_ms: vec![Some(2_000), Some(2_000)],
            snapshot_at_ms: Some(2_500),
            snapshot_output: Some("frame.png".to_string()),
            remux: Some(TrackPlan {
                input: "clip.mkv".to_string(),
                output_container: "mp4".to_string(),
                op: TrackOp::KeepAll,
            }),
            effect: None,
        }
    }

    #[test]
    fn lossless_cut_wrapper_verifies() {
        let r = run_lossless_cut(sample_request()).unwrap();
        assert_eq!(r.state, "Exported");
        assert_eq!(r.plans.len(), 2);
        // keep1 2100..3900 snaps back to keyframe 2000: overshoot 100.
        assert_eq!(r.plans[0].effective_start_ms, 2_000);
        assert_eq!(r.plans[0].overshoot_ms, 100);
        assert!(!r.plans[0].needs_smart_cut);
        assert!(r.verified);
        assert!(r.snapshot_args.is_some());
        assert!(r.remux_args.is_some());
        assert!(!r.merge_command.is_empty());
    }

    #[test]
    fn lossless_smart_cut_is_refused() {
        let mut req = sample_request();
        req.mode = "smart_cut".to_string();
        assert_eq!(run_lossless_cut(req).unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn lossless_effect_is_refused() {
        let mut req = sample_request();
        req.effect = Some("fade".to_string());
        assert_eq!(run_lossless_cut(req).unwrap_err().mcp_kind(), "unsupported");
    }
}
