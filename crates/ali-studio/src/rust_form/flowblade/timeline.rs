//! Insert-editing timeline shape.
//!
//! Flowblade's workflow is film-style insert editing (Avid-like):
//! clips are generally placed tightly after other clips, then fine
//! tuned by trimming in/out points or cutting and deleting parts.
//! Six editing tools, four methods to place a clip, drag'n'drop from
//! the Clip monitor / media panel, clip parenting, audio sync, and a
//! hard limit of 21 combined video and audio tracks.



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Flowblade's hard limit: at most 21 combined video + audio tracks.
pub const MAX_TRACKS: usize = 21;

/// Milliseconds on a timeline.
pub type Ms = u64;

/// One of Flowblade's six editing tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditTool {
    /// Insert: place the clip, pushing later clips right.
    Insert,
    /// Overwrite: place the clip, replacing what is under it.
    Overwrite,
    /// One-roll trim: move one edit point, changing one clip's length.
    RollTrim,
    /// Two-roll trim: move an edit point, both neighbours change.
    TwoRollTrim,
    /// Slip trim: move the source window inside a fixed timeline span.
    SlipTrim,
    /// Slide trim: move a clip along the timeline, neighbours close up.
    SlideTrim,
}

impl EditTool {
    /// All six tools, in README order.
    pub fn all() -> [EditTool; 6] {
        [
            EditTool::Insert,
            EditTool::Overwrite,
            EditTool::RollTrim,
            EditTool::TwoRollTrim,
            EditTool::SlipTrim,
            EditTool::SlideTrim,
        ]
    }

    pub fn name(&self) -> &'static str {
        match self {
            EditTool::Insert => "insert",
            EditTool::Overwrite => "overwrite",
            EditTool::RollTrim => "roll_trim",
            EditTool::TwoRollTrim => "two_roll_trim",
            EditTool::SlipTrim => "slip_trim",
            EditTool::SlideTrim => "slide_trim",
        }
    }
}

/// One of the four methods to place a clip on the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceMethod {
    /// Insert at the playhead; later clips shift right.
    Insert,
    /// Overwrite what is under the placed range.
    Overwrite,
    /// Append at the end of the track.
    Append,
    /// Lift: place into a gap without shifting anything.
    Lift,
}

/// A source media file known to the project. `duration_ms` is measured
/// (ffprobe), never guessed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub name: String,
    pub path: String,
    pub duration_ms: Ms,
    /// "video" | "audio" | "image" | "sequence"
    pub kind: String,
}

impl Clip {
    pub fn new(name: impl Into<String>, path: impl Into<String>, duration_ms: Ms) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            duration_ms,
            kind: "video".to_string(),
        }
    }
}

/// A clip placed on a track: a source window `[in_ms, out_ms)` laid
/// at timeline position `start_ms`. Frame-accurate rule: every
/// boundary must land on a frame boundary for the project fps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedClip {
    pub clip: Clip,
    pub start_ms: Ms,
    pub in_ms: Ms,
    pub out_ms: Ms,
    /// Parent clip this clip is linked to (clip parenting: the child
    /// moves/trims with its parent). None = unparented.
    pub parent: Option<String>,
}

impl PlacedClip {
    pub fn new(clip: Clip, start_ms: Ms) -> Self {
        let out_ms = clip.duration_ms;
        Self {
            clip,
            start_ms,
            in_ms: 0,
            out_ms,
            parent: None,
        }
    }

    pub fn length_ms(&self) -> Ms {
        self.out_ms.saturating_sub(self.in_ms)
    }

    pub fn end_ms(&self) -> Ms {
        self.start_ms + self.length_ms()
    }

    /// Frame-boundary check: `ms * fps` must be divisible by 1000.
    pub fn on_frame(ms: Ms, fps: u32) -> Result<bool> {
        if fps == 0 {
            return Err(DriverError::Input(("fps must be > 0").into()));
        }
        Ok(ms.checked_mul(u64::from(fps)).ok_or_else(|| DriverError::Input(("ms * fps overflowed").into()))? % 1000 == 0)
    }

    /// Validate all boundaries against the project fps.
    pub fn validate_frames(&self, fps: u32) -> Result<()> {
        for (label, ms) in [
            ("start_ms", self.start_ms),
            ("in_ms", self.in_ms),
            ("out_ms", self.out_ms),
        ] {
            if !Self::on_frame(ms, fps)? {
                return Err(DriverError::Input((format!(
                    "{label} {ms} ms is not on a frame boundary at {fps} fps"
                )).into()));
            }
        }
        if self.out_ms > self.clip.duration_ms {
            return Err(DriverError::Input((format!(
                "out_ms {} exceeds source duration {} ms",
                self.out_ms, self.clip.duration_ms
            )).into()));
        }
        Ok(())
    }
}

/// One timeline track: video or audio, holding placed clips in
/// start order. Clips on a track never overlap (insert editing keeps
/// them tight, gaps are explicit).
#[derive(Debug, Clone, Default)]
pub struct Track {
    pub name: String,
    /// true = video track, false = audio track.
    pub is_video: bool,
    pub clips: Vec<PlacedClip>,
}

impl Track {
    pub fn new(name: impl Into<String>, is_video: bool) -> Self {
        Self {
            name: name.into(),
            is_video,
            clips: Vec::new(),
        }
    }

    pub fn end_ms(&self) -> Ms {
        self.clips.iter().map(PlacedClip::end_ms).max().unwrap_or(0)
    }

    /// Does `[start_ms, start_ms + len_ms)` overlap any clip?
    pub fn overlaps(&self, start_ms: Ms, len_ms: Ms) -> bool {
        let end = start_ms + len_ms;
        self.clips
            .iter()
            .any(|c| start_ms < c.end_ms() && c.start_ms < end)
    }

    /// Place a clip by method. Insert shifts later clips right;
    /// Overwrite removes what is under the range first; Append goes
    /// at the track end; Lift refuses when the range is occupied.
    pub fn place(&mut self, clip: PlacedClip, method: PlaceMethod) -> Result<()> {
        let len = clip.length_ms();
        match method {
            PlaceMethod::Insert => {
                for c in self.clips.iter_mut() {
                    if c.start_ms >= clip.start_ms {
                        c.start_ms += len;
                    }
                }
                self.clips.push(clip);
            }
            PlaceMethod::Overwrite => {
                let start = clip.start_ms;
                let end = clip.end_ms();
                self.clips.retain(|c| c.end_ms() <= start || c.start_ms >= end);
                self.clips.push(clip);
            }
            PlaceMethod::Append => {
                let mut clip = clip;
                clip.start_ms = self.end_ms();
                self.clips.push(clip);
            }
            PlaceMethod::Lift => {
                if self.overlaps(clip.start_ms, len) {
                    return Err(DriverError::Input((format!(
                        "lift refused: range {}..{} ms is occupied on track {}",
                        clip.start_ms,
                        clip.end_ms(),
                        self.name
                    )).into()));
                }
                self.clips.push(clip);
            }
        }
        self.clips.sort_by_key(|c| c.start_ms);
        Ok(())
    }

    /// Cut the clip covering `at_ms` into two at that point.
    /// Returns the number of clips created (0 if no clip covers it).
    pub fn cut_at(&mut self, at_ms: Ms) -> Result<usize> {
        let idx = self
            .clips
            .iter()
            .position(|c| c.start_ms < at_ms && at_ms < c.end_ms());
        let Some(idx) = idx else { return Ok(0) };
        let clip = self.clips.remove(idx);
        let offset = at_ms - clip.start_ms;
        let mut left = clip.clone();
        left.out_ms = clip.in_ms + offset;
        let mut right = clip;
        right.start_ms = at_ms;
        right.in_ms += offset;
        // Parenting follows the split: the right half keeps the parent
        // link, the left half is the parent of nothing new.
        self.clips.push(left);
        self.clips.push(right);
        self.clips.sort_by_key(|c| c.start_ms);
        Ok(2)
    }

    /// Delete the clip covering `at_ms`; later clips close the gap
    /// (ripple delete, the insert-editing default).
    pub fn ripple_delete_at(&mut self, at_ms: Ms) -> Result<bool> {
        let idx = self
            .clips
            .iter()
            .position(|c| c.start_ms <= at_ms && at_ms < c.end_ms());
        let Some(idx) = idx else { return Ok(false) };
        let removed = self.clips.remove(idx);
        let len = removed.length_ms();
        for c in self.clips.iter_mut() {
            if c.start_ms >= removed.end_ms() {
                c.start_ms -= len;
            }
        }
        Ok(true)
    }
}

/// The multitrack timeline: at most 21 combined video + audio tracks.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub tracks: Vec<Track>,
    pub fps: u32,
}

impl Timeline {
    pub fn new(fps: u32) -> Self {
        Self {
            tracks: Vec::new(),
            fps,
        }
    }

    pub fn add_track(&mut self, name: impl Into<String>, is_video: bool) -> Result<()> {
        if self.tracks.len() >= MAX_TRACKS {
            return Err(DriverError::Input((format!(
                "track limit reached: Flowblade allows at most {MAX_TRACKS} combined tracks"
            )).into()));
        }
        self.tracks.push(Track::new(name, is_video));
        Ok(())
    }

    pub fn video_tracks(&self) -> usize {
        self.tracks.iter().filter(|t| t.is_video).count()
    }

    pub fn audio_tracks(&self) -> usize {
        self.tracks.iter().filter(|t| !t.is_video).count()
    }

    pub fn duration_ms(&self) -> Ms {
        self.tracks.iter().map(Track::end_ms).max().unwrap_or(0)
    }

    /// Audio sync: given a video clip and an audio clip recorded
    /// together, the audio offset (ms) that aligns them. The offset
    /// must be measured (e.g. by waveform correlation) — a caller
    /// supplied value is trusted as measured, an absent one refuses.
    pub fn sync_audio(video_start_ms: Ms, measured_offset_ms: Option<i64>) -> Result<i64> {
        match measured_offset_ms {
            Some(off) => Ok(video_start_ms as i64 + off),
            None => Err(DriverError::NotMeasured(
                "audio sync offset not measured; run waveform correlation first".to_string(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(name: &str, dur: Ms) -> Clip {
        Clip::new(name, format!("/media/{name}.mp4"), dur)
    }

    #[test]
    fn insert_shifts_later_clips() {
        let mut t = Track::new("V1", true);
        t.place(PlacedClip::new(clip("a", 4000), 0), PlaceMethod::Append)
            .unwrap();
        t.place(PlacedClip::new(clip("b", 2000), 0), PlaceMethod::Insert)
            .unwrap();
        assert_eq!(t.clips[0].clip.name, "b");
        assert_eq!(t.clips[1].clip.name, "a");
        assert_eq!(t.clips[1].start_ms, 2000);
    }

    #[test]
    fn overwrite_removes_what_is_under() {
        let mut t = Track::new("V1", true);
        t.place(PlacedClip::new(clip("a", 4000), 0), PlaceMethod::Append)
            .unwrap();
        t.place(PlacedClip::new(clip("b", 2000), 1000), PlaceMethod::Overwrite)
            .unwrap();
        assert_eq!(t.clips.len(), 1);
        assert_eq!(t.clips[0].clip.name, "b");
    }

    #[test]
    fn lift_refuses_occupied_range() {
        let mut t = Track::new("V1", true);
        t.place(PlacedClip::new(clip("a", 4000), 0), PlaceMethod::Append)
            .unwrap();
        let err = t
            .place(PlacedClip::new(clip("b", 1000), 1000), PlaceMethod::Lift)
            .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn cut_at_splits_one_clip_into_two() {
        let mut t = Track::new("V1", true);
        t.place(PlacedClip::new(clip("a", 4000), 0), PlaceMethod::Append)
            .unwrap();
        assert_eq!(t.cut_at(1500).unwrap(), 2);
        assert_eq!(t.clips[0].length_ms(), 1500);
        assert_eq!(t.clips[1].length_ms(), 2500);
        assert_eq!(t.clips[1].in_ms, 1500);
    }

    #[test]
    fn ripple_delete_closes_gap() {
        let mut t = Track::new("V1", true);
        for (n, d) in [("a", 2000), ("b", 2000), ("c", 2000)] {
            t.place(PlacedClip::new(clip(n, d), 0), PlaceMethod::Append)
                .unwrap();
        }
        assert!(t.ripple_delete_at(2500).unwrap());
        assert_eq!(t.clips.len(), 2);
        assert_eq!(t.clips[1].clip.name, "c");
        assert_eq!(t.clips[1].start_ms, 2000);
    }

    #[test]
    fn track_limit_is_21() {
        let mut tl = Timeline::new(25);
        for i in 0..MAX_TRACKS {
            tl.add_track(format!("T{i}"), i % 2 == 0).unwrap();
        }
        assert_eq!(
            tl.add_track("T21", true).unwrap_err().mcp_kind(),
            "input"
        );
    }

    #[test]
    fn frame_boundary_rule() {
        // 25 fps: a frame is exactly 40 ms, so 1520 ms is on-frame
        // (1520/40 = 38 frames) and 1500 ms is not (37.5 frames).
        assert!(PlacedClip::on_frame(1520, 25).unwrap());
        assert!(!PlacedClip::on_frame(1500, 25).unwrap());
        // 30 fps: 1000 ms is on-frame (1000*30 % 1000 == 0).
        assert!(PlacedClip::on_frame(1000, 30).unwrap());
        // 30 fps: 33 ms is not on a frame boundary.
        assert!(!PlacedClip::on_frame(33, 30).unwrap());
        assert_eq!(PlacedClip::on_frame(100, 0).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn out_ms_past_source_refused() {
        let mut p = PlacedClip::new(clip("a", 2000), 0);
        p.out_ms = 3000;
        assert_eq!(p.validate_frames(25).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn sync_audio_needs_measured_offset() {
        assert_eq!(
            Timeline::sync_audio(1000, None).unwrap_err().mcp_kind(),
            "not_measured"
        );
        assert_eq!(Timeline::sync_audio(1000, Some(-40)).unwrap(), 960);
    }

    #[test]
    fn six_edit_tools_listed() {
        assert_eq!(EditTool::all().len(), 6);
        assert_eq!(EditTool::SlipTrim.name(), "slip_trim");
    }
}
