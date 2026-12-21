//! Navigation: skim, search, zoom. The agent starts wide (contact sheets)
//! and only zooms in where the question needs it, so it opens a handful of
//! images instead of hundreds. Search covers words said AND words shown,
//! across one video or the whole library.

use super::index::VideoIndex;
use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs, Word};

/// Where a search hit came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HitKind {
    Said,
    Shown,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SearchHit {
    pub video_id: String,
    pub t_ms: u64,
    pub kind: HitKind,
    pub text: String,
}

/// Search one indexed video for a query in words said and words shown.
/// Case-insensitive substring match. Empty query is an input error.
pub fn search_video(index: &VideoIndex, query: &str) -> Result<Vec<SearchHit>> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Err(DriverError::Input("empty search query".to_string()));
    }
    if !index.is_indexed() {
        return Err(DriverError::Input("video is not indexed yet".to_string()));
    }
    let mut hits = Vec::new();
    for w in &index.words_said {
        if w.text.to_lowercase().contains(&q) {
            hits.push(SearchHit {
                video_id: index.id.clone(),
                t_ms: w.start_ms,
                kind: HitKind::Said,
                text: w.text.clone(),
            });
        }
    }
    for span in &index.words_shown {
        if span.text.to_lowercase().contains(&q) {
            hits.push(SearchHit {
                video_id: index.id.clone(),
                t_ms: span.range.start_ms,
                kind: HitKind::Shown,
                text: span.text.clone(),
            });
        }
    }
    hits.sort_by_key(|h| h.t_ms);
    Ok(hits)
}

/// Search the whole library (every indexed video).
pub fn search_library(indexes: &[VideoIndex], query: &str) -> Result<Vec<SearchHit>> {
    let mut all = Vec::new();
    for idx in indexes {
        all.extend(search_video(idx, query)?);
    }
    Ok(all)
}

/// Words said inside a time range (exact in/out points for clips).
pub fn transcript_range(index: &VideoIndex, range: TimeRangeMs) -> Result<Vec<Word>> {
    if !index.is_indexed() {
        return Err(DriverError::Input("video is not indexed yet".to_string()));
    }
    if range.end_ms > index.duration_ms {
        return Err(DriverError::Input("range end is past the video duration".to_string()));
    }
    Ok(index
        .words_said
        .iter()
        .filter(|w| w.start_ms >= range.start_ms && w.start_ms <= range.end_ms)
        .cloned()
        .collect())
}

/// A crop box as fractions of the frame: (x, y, w, h), all in [0, 1].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl CropBox {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Result<Self> {
        if !(0.0..=1.0).contains(&x)
            || !(0.0..=1.0).contains(&y)
            || w <= 0.0
            || h <= 0.0
            || x + w > 1.0
            || y + h > 1.0
        {
            return Err(DriverError::Input("crop box must be fractions of the frame with x+w<=1 and y+h<=1".to_string()));
        }
        Ok(CropBox { x, y, w, h })
    }
}

/// A frame-extraction plan (ffmpeg command as data, never executed here).
#[derive(Debug, Clone, PartialEq)]
pub struct FramePlan {
    pub t_ms: u64,
    pub command: String,
}

/// Plan for one exact frame at `t_ms` (optionally cropped).
pub fn frame_plan(source: &str, t_ms: u64, crop: Option<CropBox>) -> FramePlan {
    let vf = match crop {
        Some(b) => format!(
            "crop=iw*{:.3}:ih*{:.3}:iw*{:.3}:ih*{:.3}",
            b.w, b.h, b.x, b.y
        ),
        None => "null".to_string(),
    };
    FramePlan {
        t_ms,
        command: format!(
            "ffmpeg -ss {:.3} -i {source} -vf {vf} -frames:v 1 frame_{t_ms}.png",
            t_ms as f64 / 1000.0
        ),
    }
}

/// Burst: dense frames around one moment (default 8 frames across 1 s).
pub fn burst_plan(t_ms: u64, count: usize, span_ms: u64) -> Result<Vec<u64>> {
    if count == 0 || count > 32 {
        return Err(DriverError::Input("burst count must be 1..=32".to_string()));
    }
    if span_ms == 0 {
        return Err(DriverError::Input("burst span_ms must be > 0".to_string()));
    }
    let start = t_ms.saturating_sub(span_ms / 2);
    let step = span_ms / count as u64;
    Ok((0..count).map(|i| start + i as u64 * step).collect())
}

/// Frames across a range at a given fps (plan only).
pub fn range_plan(range: TimeRangeMs, fps: f64) -> Result<Vec<u64>> {
    if fps <= 0.0 || fps > 30.0 {
        return Err(DriverError::Input("range fps must be in (0, 30]".to_string()));
    }
    let step_ms = (1000.0 / fps).round() as u64;
    let mut times = Vec::new();
    let mut t = range.start_ms;
    while t <= range.end_ms {
        times.push(t);
        t += step_ms;
    }
    Ok(times)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::index::{SoundColor, TextSpan, VideoIndex};

    fn indexed() -> VideoIndex {
        let mut v = VideoIndex::new("draft-06");
        v.load_local("draft-06.mp4", 60_000).unwrap();
        let sc = SoundColor { loudness_lufs: -16.0, silences: vec![], beat_bpm: None, palette: vec![] };
        let said = vec![
            Word::new(15_000, 15_400, "pick").unwrap(),
            Word::new(15_400, 15_500, "a").unwrap(),
            Word::new(15_500, 16_100, "Playbook").unwrap(),
        ];
        let shown = vec![TextSpan {
            text: "02 Prompt or Playbook".into(),
            range: TimeRangeMs::new(49_000, 52_000).unwrap(),
            centre: (0.5, 0.5),
        }];
        v.index(&[], said, shown, sc).unwrap();
        v
    }

    #[test]
    fn search_finds_said_and_shown() {
        let hits = search_video(&indexed(), "playbook").unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].kind, HitKind::Said);
        assert_eq!(hits[0].t_ms, 15_500);
        assert_eq!(hits[1].kind, HitKind::Shown);
    }

    #[test]
    fn search_empty_query_rejected() {
        assert!(search_video(&indexed(), "  ").is_err());
    }

    #[test]
    fn search_library_covers_all() {
        let hits = search_library(&[indexed(), indexed()], "playbook").unwrap();
        assert_eq!(hits.len(), 4);
    }

    #[test]
    fn transcript_range_word_exact() {
        let words = transcript_range(&indexed(), TimeRangeMs::new(15_000, 16_000).unwrap()).unwrap();
        assert_eq!(words.len(), 3);
        let words = transcript_range(&indexed(), TimeRangeMs::new(20_000, 30_000).unwrap()).unwrap();
        assert!(words.is_empty());
    }

    #[test]
    fn transcript_range_past_duration_rejected() {
        assert!(transcript_range(&indexed(), TimeRangeMs::new(0, 61_000).unwrap()).is_err());
    }

    #[test]
    fn crop_box_validation() {
        assert!(CropBox::new(0.3, 0.3, 0.45, 0.4).is_ok());
        assert!(CropBox::new(0.8, 0.0, 0.5, 0.5).is_err()); // x+w > 1
        assert!(CropBox::new(0.0, 0.0, 0.0, 0.5).is_err()); // zero width
    }

    #[test]
    fn frame_plan_carries_crop() {
        let b = CropBox::new(0.0, 0.0, 0.5, 0.5).unwrap();
        let plan = frame_plan("v.mp4", 722_400, Some(b));
        assert!(plan.command.contains("crop=iw*0.500"));
        assert!(plan.command.contains("-ss 722.400"));
    }

    #[test]
    fn burst_default_shape() {
        let times = burst_plan(10_500, 8, 1000).unwrap();
        assert_eq!(times.len(), 8);
        assert_eq!(times[0], 10_000);
        assert_eq!(times[7], 10_875);
    }

    #[test]
    fn range_plan_fps() {
        let times = range_plan(TimeRangeMs::new(60_000, 62_000).unwrap(), 2.0).unwrap();
        assert_eq!(times, vec![60_000, 60_500, 61_000, 61_500, 62_000]);
    }
}
