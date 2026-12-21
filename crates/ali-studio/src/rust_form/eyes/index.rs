//! Indexing: build the five tracks of a video once, from caller-supplied
//! measurements. Eyes' five tracks are pictures (sampled frames / contact
//! sheets), cuts, words said (transcript), words shown (on-screen text), and
//! sound + colour (loudness curve, silences, beat estimate, palette).
//!
//! The cut detector's shape is Eyes' documented rule: a cut is a
//! frame-difference score above a global threshold, OR a local spike — above
//! a soft floor and several times the median of its neighbours — which is
//! what catches jump cuts in talking heads that a fixed threshold misses.
//! Soft dissolves are a known miss (roadmap item), so a dissolve is never
//! reported as a cut here.

use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs, Word};

/// One of the five index tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    Pictures,
    Cuts,
    WordsSaid,
    WordsShown,
    SoundColor,
}

/// A shot between two cuts.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Shot {
    pub index: usize,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl Shot {
    pub fn len_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }
}

/// One sampled frame (a plan entry; no file is read or written here).
#[derive(Debug, Clone, PartialEq)]
pub struct FrameSample {
    pub t_ms: u64,
    /// Label carried on the contact-sheet tile, e.g. `0:12.4`.
    pub label: String,
}

/// On-screen text span with timing and position (fractions of the frame).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TextSpan {
    pub text: String,
    pub range: TimeRangeMs,
    /// Centre of the text box, fractions (x, y) of the frame.
    pub centre: (f64, f64),
}

/// Sound + colour summary (all values caller-supplied measurements).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SoundColor {
    /// Integrated loudness in LUFS.
    pub loudness_lufs: f64,
    /// Silent intervals.
    pub silences: Vec<TimeRangeMs>,
    /// Beat estimate in BPM, if measured.
    pub beat_bpm: Option<f64>,
    /// Dominant palette as hex colours.
    pub palette: Vec<String>,
}

/// Sampling rate in frames per second for a video of the given duration.
/// Eyes samples 0.5–4 fps: denser for short videos, sparser for long ones.
pub fn sample_rate_hz(duration_s: f64) -> f64 {
    if duration_s <= 60.0 {
        4.0
    } else if duration_s <= 300.0 {
        2.0
    } else if duration_s <= 1200.0 {
        1.0
    } else {
        0.5
    }
}

/// Pick cut times (ms) from per-frame picture-change scores.
///
/// A cut is a score `>= threshold`, or a local spike: score `>= soft` and
/// `>= spike` times the median of its neighbours within `window_ms`.
/// Scores are `(t_ms, score)` sorted by time. Returns cut times in ms.
pub fn pick_cuts(
    scores: &[(u64, f64)],
    duration_ms: u64,
    threshold: f64,
    soft: f64,
    spike: f64,
    window_ms: u64,
) -> Vec<u64> {
    let mut cuts = Vec::new();
    for (i, &(t, score)) in scores.iter().enumerate() {
        if t == 0 || t >= duration_ms {
            continue;
        }
        if score >= threshold {
            cuts.push(t);
            continue;
        }
        if score < soft {
            continue;
        }
        let neighbours: Vec<f64> = scores
            .iter()
            .enumerate()
            .filter(|(j, &(nt, _))| {
                *j != i && nt.abs_diff(t) <= window_ms
            })
            .map(|(_, &(_, s))| s)
            .collect();
        if neighbours.is_empty() {
            continue;
        }
        let mut sorted = neighbours.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median = sorted[sorted.len() / 2];
        if median > 0.0 && score >= spike * median {
            cuts.push(t);
        }
    }
    cuts
}

/// Shots from cut times: bounds are 0, each cut, duration.
pub fn shots_from_cuts(cuts: &[u64], duration_ms: u64) -> Vec<Shot> {
    let mut bounds = vec![0u64];
    bounds.extend_from_slice(cuts);
    bounds.push(duration_ms);
    bounds
        .windows(2)
        .enumerate()
        .map(|(i, w)| Shot { index: i, start_ms: w[0], end_ms: w[1] })
        .collect()
}

/// Contact-sheet layout: tiles per sheet (Eyes' sheets carry 18 tiles).
pub const TILES_PER_SHEET: usize = 18;

/// Build the frame-sample plan for a video: one sample per `1/rate` seconds.
pub fn sample_plan(duration_ms: u64) -> Vec<FrameSample> {
    let rate = sample_rate_hz(duration_ms as f64 / 1000.0);
    let step_ms = (1000.0 / rate).round() as u64;
    let mut samples = Vec::new();
    let mut t = 0u64;
    while t < duration_ms {
        samples.push(FrameSample { t_ms: t, label: super::fmt_ms(t) });
        t += step_ms;
    }
    samples
}

/// Lifecycle of one indexed video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStage {
    Idle,
    MediaLoaded,
    Indexed,
}

/// One indexed video: the five tracks, built from measurements only.
#[derive(Debug, Clone)]
pub struct VideoIndex {
    pub id: String,
    pub source_path: String,
    pub duration_ms: u64,
    pub stage: IndexStage,
    pub shots: Vec<Shot>,
    pub words_said: Vec<Word>,
    pub words_shown: Vec<TextSpan>,
    pub sound_color: Option<SoundColor>,
    pub frames: Vec<FrameSample>,
}

impl VideoIndex {
    pub fn new(id: impl Into<String>) -> Self {
        VideoIndex {
            id: id.into(),
            source_path: String::new(),
            duration_ms: 0,
            stage: IndexStage::Idle,
            shots: Vec::new(),
            words_said: Vec::new(),
            words_shown: Vec::new(),
            sound_color: None,
            frames: Vec::new(),
        }
    }

    /// Load a LOCAL file. URLs are refused: downloading needs yt-dlp, which
    /// is invoke-only pending legal review in Ali Studio.
    pub fn load_local(&mut self, path: impl Into<String>, duration_ms: u64) -> Result<()> {
        let path = path.into();
        if path.trim().is_empty() {
            return Err(DriverError::Input("empty media path".to_string()));
        }
        if path.starts_with("http://") || path.starts_with("https://") {
            return Err(DriverError::Unsupported("URL indexing needs yt-dlp download (invoke-only, legal review pending)".to_string()));
        }
        if duration_ms == 0 {
            return Err(DriverError::Input("duration_ms is 0".to_string()));
        }
        self.source_path = path;
        self.duration_ms = duration_ms;
        self.stage = IndexStage::MediaLoaded;
        Ok(())
    }

    /// Build all five tracks from caller-supplied measurements.
    /// `scene_scores` are (t_ms, score) pairs for `pick_cuts`.
    pub fn index(
        &mut self,
        scene_scores: &[(u64, f64)],
        words_said: Vec<Word>,
        words_shown: Vec<TextSpan>,
        sound_color: SoundColor,
    ) -> Result<()> {
        if self.stage != IndexStage::MediaLoaded {
            return Err(DriverError::Input("load a local file before indexing".to_string()));
        }
        let cuts = pick_cuts(scene_scores, self.duration_ms, 0.3, 0.04, 5.0, 400);
        self.shots = shots_from_cuts(&cuts, self.duration_ms);
        self.words_said = words_said;
        self.words_shown = words_shown;
        self.sound_color = Some(sound_color);
        self.frames = sample_plan(self.duration_ms);
        self.stage = IndexStage::Indexed;
        Ok(())
    }

    /// Transcribe: refused — no Whisper/whisper.cpp weights in this VM.
    pub fn transcribe(&self) -> Result<Vec<Word>> {
        Err(DriverError::Unsupported("transcribe needs a Whisper speech model (no weights downloaded)".to_string()))
    }

    /// OCR: refused — no OCR engine (Apple Vision / RapidOCR) here.
    pub fn ocr(&self) -> Result<Vec<TextSpan>> {
        Err(DriverError::Unsupported("OCR needs an on-screen-text engine (none installed)".to_string()))
    }

    pub fn is_indexed(&self) -> bool {
        self.stage == IndexStage::Indexed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_rate_bands() {
        assert_eq!(sample_rate_hz(30.0), 4.0);
        assert_eq!(sample_rate_hz(120.0), 2.0);
        assert_eq!(sample_rate_hz(600.0), 1.0);
        assert_eq!(sample_rate_hz(3600.0), 0.5);
    }

    #[test]
    fn pick_cuts_threshold_and_spike() {
        // Scores every 100 ms: a big jump at 2000 (threshold), a small spike
        // at 5000 (0.10 vs neighbours ~0.01 -> 10x median, above soft 0.04),
        // and a plain 0.02 wiggle at 8000 (below soft).
        let scores = vec![
            (0, 0.01), (100, 0.01), (200, 0.01), (300, 0.01), (400, 0.01),
            (500, 0.01), (600, 0.01), (700, 0.01), (800, 0.01), (900, 0.01),
            (1000, 0.01), (1100, 0.01), (1200, 0.01), (1300, 0.01), (1400, 0.01),
            (1500, 0.01), (1600, 0.01), (1700, 0.01), (1800, 0.01), (1900, 0.01),
            (2000, 0.9), (2100, 0.01), (2200, 0.01), (2300, 0.01), (2400, 0.01),
            (2500, 0.01), (2600, 0.01), (2700, 0.01), (2800, 0.01), (2900, 0.01),
            (3000, 0.01), (3100, 0.01), (3200, 0.01), (3300, 0.01), (3400, 0.01),
            (3500, 0.01), (3600, 0.01), (3700, 0.01), (3800, 0.01), (3900, 0.01),
            (4000, 0.01), (4100, 0.01), (4200, 0.01), (4300, 0.01), (4400, 0.01),
            (4500, 0.01), (4600, 0.01), (4700, 0.01), (4800, 0.01), (4900, 0.01),
            (5000, 0.10), (5100, 0.01), (5200, 0.01), (5300, 0.01), (5400, 0.01),
            (5500, 0.01), (5600, 0.01), (5700, 0.01), (5800, 0.01), (5900, 0.01),
            (6000, 0.01), (6100, 0.01), (6200, 0.01), (6300, 0.01), (6400, 0.01),
            (6500, 0.01), (6600, 0.01), (6700, 0.01), (6800, 0.01), (6900, 0.01),
            (7000, 0.01), (7100, 0.01), (7200, 0.01), (7300, 0.01), (7400, 0.01),
            (7500, 0.01), (7600, 0.01), (7700, 0.01), (7800, 0.01), (7900, 0.01),
            (8000, 0.02), (8100, 0.01), (8200, 0.01), (8300, 0.01), (8400, 0.01),
            (8500, 0.01), (8600, 0.01), (8700, 0.01), (8800, 0.01), (8900, 0.01),
            (9000, 0.01),
        ];
        let cuts = pick_cuts(&scores, 10_000, 0.3, 0.04, 5.0, 400);
        assert_eq!(cuts, vec![2000, 5000]);
    }

    #[test]
    fn pick_cuts_ignores_edges() {
        let scores = vec![(0, 0.9), (5000, 0.9), (10_000, 0.9)];
        assert_eq!(pick_cuts(&scores, 10_000, 0.3, 0.04, 5.0, 400), vec![5000]);
    }

    #[test]
    fn shots_from_cuts_bounds() {
        let shots = shots_from_cuts(&[2000, 5000], 10_000);
        assert_eq!(shots.len(), 3);
        assert_eq!((shots[0].start_ms, shots[0].end_ms), (0, 2000));
        assert_eq!((shots[2].start_ms, shots[2].end_ms), (5000, 10_000));
    }

    #[test]
    fn sample_plan_counts() {
        // 60 s at 4 fps -> 240 samples; 1200 s at 1 fps -> 1200.
        assert_eq!(sample_plan(60_000).len(), 240);
        assert_eq!(sample_plan(1_200_000).len(), 1200);
    }

    #[test]
    fn url_load_refused() {
        let mut v = VideoIndex::new("x");
        let err = v.load_local("https://youtube.com/watch?v=abc", 60_000).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
    }

    #[test]
    fn index_requires_load_first() {
        let mut v = VideoIndex::new("x");
        let sc = SoundColor { loudness_lufs: -16.0, silences: vec![], beat_bpm: None, palette: vec![] };
        assert!(v.index(&[], vec![], vec![], sc).is_err());
    }

    #[test]
    fn full_index_flow() {
        let mut v = VideoIndex::new("short");
        v.load_local("short.mp4", 10_000).unwrap();
        let scores = vec![(0, 0.01), (2000, 0.9), (5000, 0.01), (9000, 0.01)];
        let sc = SoundColor {
            loudness_lufs: -16.6,
            silences: vec![TimeRangeMs::new(8000, 8500).unwrap()],
            beat_bpm: Some(120.0),
            palette: vec!["#1a1a1a".into()],
        };
        v.index(&scores, vec![Word::new(100, 500, "hello").unwrap()], vec![], sc).unwrap();
        assert!(v.is_indexed());
        assert_eq!(v.shots.len(), 2);
        assert_eq!(v.frames.len(), 40); // 10 s at 4 fps
        assert!(v.transcribe().is_err());
        assert!(v.ocr().is_err());
    }
}
